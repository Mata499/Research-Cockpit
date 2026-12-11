use crate::{
    db::DbPool,
    models::FileVersion,
    services::{diagnostics, storage},
};
use rusqlite::{params, params_from_iter, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{BufReader, Read},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};
use uuid::Uuid;

pub const INDEPENDENT_FILE_VERSION_RETENTION: i64 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndependentFileKind {
    Personal,
    CompetitionCode,
}

#[derive(Debug)]
struct FileHistoryRecord {
    relative_path: String,
    current_hash: String,
    size_bytes: i64,
    observed_mtime_ns: Option<i64>,
    competition_id: Option<String>,
}

struct RestoreRequest<'a> {
    kind: IndependentFileKind,
    file_id: &'a str,
    target: &'a Path,
    source: &'a Path,
    old_hash: &'a str,
    new_hash: &'a str,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RestoreJournal {
    operation_id: String,
    kind: String,
    file_id: String,
    target_relative: String,
    staged_relative: String,
    rollback_relative: String,
    old_hash: String,
    new_hash: String,
}

pub fn sync_personal_scope(root: &Path, pool: &DbPool, folder_id: Option<&str>) {
    let ids = match file_ids_for_scope(pool, IndependentFileKind::Personal, None, folder_id) {
        Ok(ids) => ids,
        Err(error) => {
            record_sync_warning(pool, "个人文件历史版本扫描失败", None, &error);
            return;
        }
    };
    for id in ids {
        if let Err(error) =
            ensure_current_snapshot(root, pool, IndependentFileKind::Personal, &id, false)
        {
            record_sync_warning(pool, "个人文件历史版本更新失败", Some(&id), &error);
        }
    }
}

pub fn sync_competition_code_scope(
    root: &Path,
    pool: &DbPool,
    competition_id: &str,
    folder_id: Option<&str>,
) {
    let ids = match file_ids_for_scope(
        pool,
        IndependentFileKind::CompetitionCode,
        Some(competition_id),
        folder_id,
    ) {
        Ok(ids) => ids,
        Err(error) => {
            record_sync_warning(pool, "竞赛代码历史版本扫描失败", None, &error);
            return;
        }
    };
    for id in ids {
        if let Err(error) =
            ensure_current_snapshot(root, pool, IndependentFileKind::CompetitionCode, &id, false)
        {
            record_sync_warning(pool, "竞赛代码历史版本更新失败", Some(&id), &error);
        }
    }
}

pub fn prepare_open(
    root: &Path,
    pool: &DbPool,
    kind: IndependentFileKind,
    file_id: &str,
) -> Result<(), String> {
    ensure_current_snapshot(root, pool, kind, file_id, true)
}

pub fn list_versions(
    root: &Path,
    pool: &DbPool,
    kind: IndependentFileKind,
    file_id: &str,
) -> Result<Vec<FileVersion>, String> {
    ensure_current_snapshot(root, pool, kind, file_id, true)?;
    let connection = pool.get().map_err(|error| error.to_string())?;
    let sql = format!(
        "SELECT id,file_id,version_no,hash,size_bytes,created_at FROM {} WHERE file_id=?1 ORDER BY version_no DESC",
        versions_table(kind)
    );
    let mut statement = connection
        .prepare(&sql)
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map(params![file_id], |row| {
            Ok(FileVersion {
                id: row.get(0)?,
                file_id: row.get(1)?,
                version_no: row.get(2)?,
                hash: row.get(3)?,
                size_bytes: row.get(4)?,
                created_at: row.get(5)?,
            })
        })
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())
}

pub fn restore_version(
    root: &Path,
    pool: &DbPool,
    kind: IndependentFileKind,
    version_id: &str,
) -> Result<(), String> {
    let (file_id, version_relative, expected_hash) = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let sql = format!(
            "SELECT file_id,relative_path,hash FROM {} WHERE id=?1",
            versions_table(kind)
        );
        connection
            .query_row(&sql, params![version_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .optional()
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "历史版本不存在".to_string())?
    };

    ensure_current_snapshot_with_pin(root, pool, kind, &file_id, true, Some(version_id))?;
    let record = load_record(pool, kind, &file_id)?;
    let source = storage::resolve_relative(root, &version_relative)?;
    let target = storage::resolve_relative(root, &record.relative_path)?;
    if !source.is_file() || !target.is_file() {
        return Err("当前文件或历史版本路径失效".into());
    }
    let actual_hash = sha256_file(&source)?;
    if actual_hash != expected_hash {
        return Err("历史版本文件校验失败，已拒绝恢复".into());
    }
    replace_current_with_journal(
        root,
        pool,
        RestoreRequest {
            kind,
            file_id: &file_id,
            target: &target,
            source: &source,
            old_hash: &record.current_hash,
            new_hash: &expected_hash,
        },
    )?;
    prune_versions(root, pool, kind, &file_id, None)
}

pub fn recover_pending(root: &Path, pool: &DbPool) -> Result<usize, String> {
    let directory = journal_directory(root);
    if !directory.exists() {
        cleanup_missing_version_rows(root, pool)?;
        cleanup_orphan_version_files(root, pool)?;
        return Ok(0);
    }
    let mut recovered = 0usize;
    for entry in fs::read_dir(&directory).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        if path.extension().and_then(|value| value.to_str()) != Some("json") {
            continue;
        }
        let journal: RestoreJournal = match storage::read_json(&path) {
            Ok(journal) => journal,
            Err(error) => {
                diagnostics::record_log(
                    pool,
                    "error",
                    "independent_file_history",
                    "独立文件历史恢复日志无法读取",
                    serde_json::json!({"journal": path.to_string_lossy(), "error": error}),
                );
                continue;
            }
        };
        match recover_restore_journal(root, pool, &journal) {
            Ok(()) => recovered += 1,
            Err(error) => diagnostics::record_log(
                pool,
                "error",
                "independent_file_history",
                "独立文件历史恢复操作自动修复失败",
                serde_json::json!({
                    "operationId": journal.operation_id.as_str(),
                    "fileId": journal.file_id.as_str(),
                    "error": error,
                }),
            ),
        }
    }
    cleanup_missing_version_rows(root, pool)?;
    cleanup_orphan_version_files(root, pool)?;
    Ok(recovered)
}

pub fn version_rows_for_files(
    connection: &rusqlite::Connection,
    kind: IndependentFileKind,
    file_ids: &[String],
) -> Result<Vec<serde_json::Value>, String> {
    if file_ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut rows = Vec::new();
    for chunk in file_ids.chunks(400) {
        let placeholders = (1..=chunk.len())
            .map(|index| format!("?{index}"))
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT * FROM {} WHERE file_id IN ({placeholders}) ORDER BY file_id,version_no",
            versions_table(kind)
        );
        let mut statement = connection
            .prepare(&sql)
            .map_err(|error| error.to_string())?;
        let names = statement
            .column_names()
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>();
        let mapped = statement
            .query_map(params_from_iter(chunk.iter()), |row| {
                let mut object = serde_json::Map::new();
                for (index, name) in names.iter().enumerate() {
                    let value = row.get_ref(index)?;
                    let json = match value {
                        rusqlite::types::ValueRef::Null => serde_json::Value::Null,
                        rusqlite::types::ValueRef::Integer(value) => serde_json::json!(value),
                        rusqlite::types::ValueRef::Real(value) => serde_json::json!(value),
                        rusqlite::types::ValueRef::Text(value) => {
                            serde_json::Value::String(String::from_utf8_lossy(value).into_owned())
                        }
                        rusqlite::types::ValueRef::Blob(_) => serde_json::Value::Null,
                    };
                    object.insert(name.clone(), json);
                }
                Ok(serde_json::Value::Object(object))
            })
            .map_err(|error| error.to_string())?;
        rows.extend(
            mapped
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| error.to_string())?,
        );
    }
    Ok(rows)
}

pub fn version_storage_relatives(rows: &[serde_json::Value]) -> Vec<String> {
    rows.iter()
        .filter_map(|row| row.get("relative_path").and_then(serde_json::Value::as_str))
        .map(str::to_string)
        .collect()
}

fn file_ids_for_scope(
    pool: &DbPool,
    kind: IndependentFileKind,
    competition_id: Option<&str>,
    folder_id: Option<&str>,
) -> Result<Vec<String>, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    match kind {
        IndependentFileKind::Personal => {
            let mut statement = connection
                .prepare("SELECT id FROM personal_files WHERE folder_id IS ?1 ORDER BY id")
                .map_err(|error| error.to_string())?;
            let rows = statement
                .query_map(params![folder_id], |row| row.get::<_, String>(0))
                .map_err(|error| error.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|error| error.to_string())
        }
        IndependentFileKind::CompetitionCode => {
            let competition_id =
                competition_id.ok_or_else(|| "竞赛代码历史扫描缺少竞赛项目标识".to_string())?;
            let mut statement = connection
                .prepare(
                    "SELECT id FROM competition_files
                     WHERE competition_id=?1 AND file_role='code' AND folder_id IS ?2
                     ORDER BY id",
                )
                .map_err(|error| error.to_string())?;
            let rows = statement
                .query_map(params![competition_id, folder_id], |row| {
                    row.get::<_, String>(0)
                })
                .map_err(|error| error.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|error| error.to_string())
        }
    }
}

fn ensure_current_snapshot(
    root: &Path,
    pool: &DbPool,
    kind: IndependentFileKind,
    file_id: &str,
    force_hash: bool,
) -> Result<(), String> {
    ensure_current_snapshot_with_pin(root, pool, kind, file_id, force_hash, None)
}

fn ensure_current_snapshot_with_pin(
    root: &Path,
    pool: &DbPool,
    kind: IndependentFileKind,
    file_id: &str,
    force_hash: bool,
    pinned_version_id: Option<&str>,
) -> Result<(), String> {
    static SNAPSHOT_LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    let _guard = SNAPSHOT_LOCK
        .get_or_init(|| std::sync::Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let record = load_record(pool, kind, file_id)?;
    let current = storage::resolve_relative(root, &record.relative_path)?;
    let metadata = fs::metadata(&current).map_err(|error| format!("文件路径失效：{error}"))?;
    if !metadata.is_file() {
        return Err("文件路径失效".into());
    }
    let actual_size = metadata.len().min(i64::MAX as u64) as i64;
    let actual_mtime_ns = file_mtime_ns(&metadata);
    let observation_matches = actual_size == record.size_bytes
        && actual_mtime_ns.is_some()
        && actual_mtime_ns == record.observed_mtime_ns;

    let version_exists = !record.current_hash.is_empty()
        && version_hash_exists(pool, kind, file_id, &record.current_hash)?;
    if !force_hash && observation_matches && version_exists {
        return Ok(());
    }

    let actual_hash = if observation_matches && !record.current_hash.is_empty() && !force_hash {
        record.current_hash.clone()
    } else {
        sha256_file(&current)?
    };
    let actual_version_exists = version_hash_exists(pool, kind, file_id, &actual_hash)?;
    let prepared = if actual_version_exists {
        None
    } else {
        let version_no = next_version_number(pool, kind, file_id)?;
        let target = version_target(root, kind, file_id, &record, &current, version_no)?;
        let relative_path = storage::relative_string(root, &target)?;
        storage::copy_file_atomic(&current, &target)?;
        Some((
            Uuid::new_v4().to_string(),
            version_no,
            relative_path,
            target,
        ))
    };

    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = match connection.transaction() {
        Ok(transaction) => transaction,
        Err(error) => {
            if let Some((_, _, _, path)) = &prepared {
                let _ = storage::remove_path(path);
            }
            return Err(error.to_string());
        }
    };
    let changed = !record.current_hash.is_empty() && actual_hash != record.current_hash;
    let database_result = (|| -> Result<(), String> {
        if let Some((version_id, version_no, relative_path, _)) = &prepared {
            let sql = format!(
                "INSERT INTO {}(id,file_id,version_no,relative_path,hash,size_bytes) VALUES(?1,?2,?3,?4,?5,?6)",
                versions_table(kind)
            );
            transaction
                .execute(
                    &sql,
                    params![
                        version_id,
                        file_id,
                        version_no,
                        relative_path,
                        &actual_hash,
                        actual_size
                    ],
                )
                .map_err(|error| error.to_string())?;
        }
        let sql = if changed {
            format!(
                "UPDATE {} SET current_hash=?2,size_bytes=?3,observed_mtime_ns=?4,modified_at=datetime('now'),updated_at=datetime('now') WHERE id=?1",
                files_table(kind)
            )
        } else {
            format!(
                "UPDATE {} SET current_hash=?2,size_bytes=?3,observed_mtime_ns=?4,updated_at=datetime('now') WHERE id=?1",
                files_table(kind)
            )
        };
        transaction
            .execute(
                &sql,
                params![file_id, &actual_hash, actual_size, actual_mtime_ns],
            )
            .map_err(|error| error.to_string())?;
        transaction.commit().map_err(|error| error.to_string())
    })();
    if let Err(error) = database_result {
        if let Some((_, _, _, path)) = &prepared {
            let _ = storage::remove_path(path);
        }
        return Err(error);
    }
    prune_versions(root, pool, kind, file_id, pinned_version_id)
}

fn load_record(
    pool: &DbPool,
    kind: IndependentFileKind,
    file_id: &str,
) -> Result<FileHistoryRecord, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    match kind {
        IndependentFileKind::Personal => connection
            .query_row(
                "SELECT relative_path,current_hash,size_bytes,observed_mtime_ns FROM personal_files WHERE id=?1",
                params![file_id],
                |row| {
                    Ok(FileHistoryRecord {
                        relative_path: row.get(0)?,
                        current_hash: row.get(1)?,
                        size_bytes: row.get(2)?,
                        observed_mtime_ns: row.get(3)?,
                        competition_id: None,
                    })
                },
            )
            .optional()
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "个人文件不存在".to_string()),
        IndependentFileKind::CompetitionCode => connection
            .query_row(
                "SELECT relative_path,current_hash,size_bytes,observed_mtime_ns,competition_id,file_role FROM competition_files WHERE id=?1",
                params![file_id],
                |row| {
                    Ok((
                        FileHistoryRecord {
                            relative_path: row.get(0)?,
                            current_hash: row.get(1)?,
                            size_bytes: row.get(2)?,
                            observed_mtime_ns: row.get(3)?,
                            competition_id: Some(row.get(4)?),
                        },
                        row.get::<_, String>(5)?,
                    ))
                },
            )
            .optional()
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "竞赛文件不存在".to_string())
            .and_then(|(record, role)| {
                if role == "code" {
                    Ok(record)
                } else {
                    Err("获奖证书不建立历史版本".into())
                }
            }),
    }
}

fn version_hash_exists(
    pool: &DbPool,
    kind: IndependentFileKind,
    file_id: &str,
    hash: &str,
) -> Result<bool, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    let sql = format!(
        "SELECT EXISTS(SELECT 1 FROM {} WHERE file_id=?1 AND hash=?2)",
        versions_table(kind)
    );
    connection
        .query_row(&sql, params![file_id, hash], |row| row.get(0))
        .map_err(|error| error.to_string())
}

fn next_version_number(
    pool: &DbPool,
    kind: IndependentFileKind,
    file_id: &str,
) -> Result<i64, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    let sql = format!(
        "SELECT COALESCE(MAX(version_no),0)+1 FROM {} WHERE file_id=?1",
        versions_table(kind)
    );
    connection
        .query_row(&sql, params![file_id], |row| row.get(0))
        .map_err(|error| error.to_string())
}

fn version_target(
    root: &Path,
    kind: IndependentFileKind,
    file_id: &str,
    record: &FileHistoryRecord,
    current: &Path,
    version_no: i64,
) -> Result<PathBuf, String> {
    let extension = current
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("bin");
    let base = match kind {
        IndependentFileKind::Personal => root.join("personal-files").join(".versions"),
        IndependentFileKind::CompetitionCode => root
            .join("competition-files")
            .join(
                record
                    .competition_id
                    .as_deref()
                    .ok_or_else(|| "竞赛代码文件缺少竞赛项目标识".to_string())?,
            )
            .join(".versions"),
    };
    Ok(base
        .join(file_id)
        .join(format!("v{version_no:04}-{}.{}", Uuid::new_v4(), extension)))
}

fn prune_versions(
    root: &Path,
    pool: &DbPool,
    kind: IndependentFileKind,
    file_id: &str,
    pinned_version_id: Option<&str>,
) -> Result<(), String> {
    let old_versions = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let count_sql = format!(
            "SELECT COUNT(*) FROM {} WHERE file_id=?1",
            versions_table(kind)
        );
        let count: i64 = connection
            .query_row(&count_sql, params![file_id], |row| row.get(0))
            .map_err(|error| error.to_string())?;
        let excess = (count - INDEPENDENT_FILE_VERSION_RETENTION).max(0);
        if excess == 0 {
            update_version_count(&connection, kind, file_id, count)?;
            return Ok(());
        }
        let (sql, pinned) = if let Some(pinned_version_id) = pinned_version_id {
            (
                format!(
                    "SELECT id,relative_path FROM {} WHERE file_id=?1 AND id<>?2 ORDER BY version_no ASC LIMIT ?3",
                    versions_table(kind)
                ),
                Some(pinned_version_id),
            )
        } else {
            (
                format!(
                    "SELECT id,relative_path FROM {} WHERE file_id=?1 ORDER BY version_no ASC LIMIT ?2",
                    versions_table(kind)
                ),
                None,
            )
        };
        let mut statement = connection
            .prepare(&sql)
            .map_err(|error| error.to_string())?;
        if let Some(pinned_version_id) = pinned {
            statement
                .query_map(params![file_id, pinned_version_id, excess], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(|error| error.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| error.to_string())?
        } else {
            statement
                .query_map(params![file_id, excess], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(|error| error.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| error.to_string())?
        }
    };

    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    for (id, _) in &old_versions {
        let sql = format!("DELETE FROM {} WHERE id=?1", versions_table(kind));
        transaction
            .execute(&sql, params![id])
            .map_err(|error| error.to_string())?;
    }
    let count_sql = format!(
        "SELECT COUNT(*) FROM {} WHERE file_id=?1",
        versions_table(kind)
    );
    let count: i64 = transaction
        .query_row(&count_sql, params![file_id], |row| row.get(0))
        .map_err(|error| error.to_string())?;
    update_version_count(&transaction, kind, file_id, count)?;
    transaction.commit().map_err(|error| error.to_string())?;
    for (_, relative) in old_versions {
        if let Ok(path) = storage::resolve_relative(root, &relative) {
            let _ = storage::remove_path(&path);
        }
    }
    Ok(())
}

fn update_version_count(
    connection: &rusqlite::Connection,
    kind: IndependentFileKind,
    file_id: &str,
    count: i64,
) -> Result<(), String> {
    let sql = format!(
        "UPDATE {} SET version_count=?2 WHERE id=?1",
        files_table(kind)
    );
    connection
        .execute(&sql, params![file_id, count])
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn replace_current_with_journal(
    root: &Path,
    pool: &DbPool,
    request: RestoreRequest<'_>,
) -> Result<(), String> {
    let RestoreRequest {
        kind,
        file_id,
        target,
        source,
        old_hash,
        new_hash,
    } = request;
    let operation_id = Uuid::new_v4().to_string();
    let parent = target
        .parent()
        .ok_or_else(|| "当前文件缺少父目录".to_string())?;
    let staged = parent.join(format!(".history-restore-{operation_id}.staged"));
    let rollback = parent.join(format!(".history-restore-{operation_id}.rollback"));
    storage::copy_file_atomic(source, &staged)?;
    let journal = RestoreJournal {
        operation_id: operation_id.clone(),
        kind: kind_name(kind).to_string(),
        file_id: file_id.to_string(),
        target_relative: storage::relative_string(root, target)?,
        staged_relative: storage::relative_string(root, &staged)?,
        rollback_relative: storage::relative_string(root, &rollback)?,
        old_hash: old_hash.to_string(),
        new_hash: new_hash.to_string(),
    };
    write_restore_journal(root, &journal)?;
    if let Err(error) = storage::move_path(target, &rollback) {
        let _ = storage::remove_path(&staged);
        let _ = remove_restore_journal(root, &operation_id);
        return Err(format!("准备历史版本恢复失败：{error}"));
    }
    if let Err(error) = storage::move_path(&staged, target) {
        let _ = storage::move_path(&rollback, target);
        return Err(format!("提交历史版本恢复失败：{error}"));
    }

    let update_result = (|| -> Result<(), String> {
        let metadata = fs::metadata(target).map_err(|error| error.to_string())?;
        let size = metadata.len().min(i64::MAX as u64) as i64;
        let mtime = file_mtime_ns(&metadata);
        let connection = pool.get().map_err(|error| error.to_string())?;
        let sql = format!(
            "UPDATE {} SET current_hash=?2,size_bytes=?3,observed_mtime_ns=?4,modified_at=datetime('now'),updated_at=datetime('now') WHERE id=?1",
            files_table(kind)
        );
        connection
            .execute(&sql, params![file_id, new_hash, size, mtime])
            .map_err(|error| format!("保存历史版本恢复状态失败：{error}"))?;
        Ok(())
    })();
    if let Err(error) = update_result {
        let _ = storage::remove_path(target);
        if storage::move_path(&rollback, target).is_ok() {
            let _ = remove_restore_journal(root, &operation_id);
        }
        return Err(error);
    }
    storage::remove_path(&rollback)?;
    remove_restore_journal(root, &operation_id)
}

fn recover_restore_journal(
    root: &Path,
    pool: &DbPool,
    journal: &RestoreJournal,
) -> Result<(), String> {
    let kind = parse_kind(&journal.kind)?;
    let target = storage::resolve_relative(root, &journal.target_relative)?;
    let staged = storage::resolve_relative(root, &journal.staged_relative)?;
    let rollback = storage::resolve_relative(root, &journal.rollback_relative)?;
    let database_hash = load_record(pool, kind, &journal.file_id)
        .map(|record| record.current_hash)
        .unwrap_or_default();
    if database_hash == journal.new_hash {
        let _ = storage::remove_path(&staged);
        let _ = storage::remove_path(&rollback);
        return remove_restore_journal(root, &journal.operation_id);
    }
    if database_hash != journal.old_hash {
        return Err("历史版本恢复日志与当前数据库状态不一致，已停止自动覆盖文件".into());
    }

    if rollback.exists() {
        let _ = storage::remove_path(&target);
        storage::move_path(&rollback, &target)?;
    }
    let _ = storage::remove_path(&staged);
    remove_restore_journal(root, &journal.operation_id)
}

fn cleanup_missing_version_rows(root: &Path, pool: &DbPool) -> Result<(), String> {
    for kind in [
        IndependentFileKind::Personal,
        IndependentFileKind::CompetitionCode,
    ] {
        let rows = {
            let connection = pool.get().map_err(|error| error.to_string())?;
            let sql = format!(
                "SELECT id,file_id,relative_path FROM {}",
                versions_table(kind)
            );
            let mut statement = connection
                .prepare(&sql)
                .map_err(|error| error.to_string())?;
            let mapped = statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })
                .map_err(|error| error.to_string())?;
            mapped
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| error.to_string())?
        };
        let missing = rows
            .into_iter()
            .filter(|(_, _, relative)| {
                storage::resolve_relative(root, relative)
                    .map(|path| !path.is_file())
                    .unwrap_or(true)
            })
            .collect::<Vec<_>>();
        if missing.is_empty() {
            continue;
        }
        let mut affected = HashSet::new();
        let mut connection = pool.get().map_err(|error| error.to_string())?;
        let transaction = connection
            .transaction()
            .map_err(|error| error.to_string())?;
        for (id, file_id, _) in missing {
            affected.insert(file_id);
            let sql = format!("DELETE FROM {} WHERE id=?1", versions_table(kind));
            transaction
                .execute(&sql, params![id])
                .map_err(|error| error.to_string())?;
        }
        for file_id in affected {
            let count_sql = format!(
                "SELECT COUNT(*) FROM {} WHERE file_id=?1",
                versions_table(kind)
            );
            let count: i64 = transaction
                .query_row(&count_sql, params![&file_id], |row| row.get(0))
                .map_err(|error| error.to_string())?;
            update_version_count(&transaction, kind, &file_id, count)?;
        }
        transaction.commit().map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn cleanup_orphan_version_files(root: &Path, pool: &DbPool) -> Result<(), String> {
    let referenced = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let mut values = HashSet::new();
        for table in ["personal_file_versions", "competition_file_versions"] {
            let sql = format!("SELECT relative_path FROM {table}");
            let mut statement = connection
                .prepare(&sql)
                .map_err(|error| error.to_string())?;
            let rows = statement
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|error| error.to_string())?;
            values.extend(
                rows.collect::<Result<Vec<_>, _>>()
                    .map_err(|error| error.to_string())?,
            );
        }

        let mut trash_statement = connection
            .prepare(
                "SELECT payload_json FROM trash_items
                 WHERE entity_type IN (
                   'personal_file','personal_folder',
                   'competition_file','competition_folder','competition_project'
                 )",
            )
            .map_err(|error| error.to_string())?;
        let trash_payloads = trash_statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        for payload in trash_payloads {
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&payload) else {
                continue;
            };
            for key in ["personalFileVersions", "competitionFileVersions"] {
                let Some(rows) = value.get(key).and_then(serde_json::Value::as_array) else {
                    continue;
                };
                values.extend(version_storage_relatives(rows));
            }
        }
        values
    };
    let roots = [
        root.join("personal-files").join(".versions"),
        root.join("competition-files"),
    ];
    for scan_root in roots {
        if !scan_root.exists() {
            continue;
        }
        for entry in walkdir::WalkDir::new(&scan_root).follow_links(false) {
            let entry = entry.map_err(|error| error.to_string())?;
            if !entry.file_type().is_file() {
                continue;
            }
            if !entry
                .path()
                .components()
                .any(|component| component.as_os_str() == std::ffi::OsStr::new(".versions"))
            {
                continue;
            }
            let relative = storage::relative_string(root, entry.path())?;
            if !referenced.contains(&relative) {
                let _ = storage::remove_path(entry.path());
            }
        }
    }
    Ok(())
}

fn record_sync_warning(pool: &DbPool, title: &str, file_id: Option<&str>, error: &str) {
    diagnostics::record_log(
        pool,
        "warning",
        "independent_file_history",
        title,
        serde_json::json!({"fileId": file_id, "error": error}),
    );
}

fn file_mtime_ns(metadata: &fs::Metadata) -> Option<i64> {
    let duration = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    let nanos = duration.as_nanos();
    i64::try_from(nanos).ok()
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let mut reader = BufReader::new(file);
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = reader
            .read(&mut buffer)
            .map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Ok(format!("{:x}", digest.finalize()))
}

fn versions_table(kind: IndependentFileKind) -> &'static str {
    match kind {
        IndependentFileKind::Personal => "personal_file_versions",
        IndependentFileKind::CompetitionCode => "competition_file_versions",
    }
}

fn files_table(kind: IndependentFileKind) -> &'static str {
    match kind {
        IndependentFileKind::Personal => "personal_files",
        IndependentFileKind::CompetitionCode => "competition_files",
    }
}

fn kind_name(kind: IndependentFileKind) -> &'static str {
    match kind {
        IndependentFileKind::Personal => "personal",
        IndependentFileKind::CompetitionCode => "competition_code",
    }
}

fn parse_kind(value: &str) -> Result<IndependentFileKind, String> {
    match value {
        "personal" => Ok(IndependentFileKind::Personal),
        "competition_code" => Ok(IndependentFileKind::CompetitionCode),
        _ => Err(format!("未知独立文件历史类型：{value}")),
    }
}

fn write_restore_journal(root: &Path, journal: &RestoreJournal) -> Result<(), String> {
    storage::atomic_write_json(&journal_path(root, &journal.operation_id), journal)
}

fn remove_restore_journal(root: &Path, operation_id: &str) -> Result<(), String> {
    storage::remove_path(&journal_path(root, operation_id))
}

fn journal_path(root: &Path, operation_id: &str) -> PathBuf {
    journal_directory(root).join(format!("{operation_id}.json"))
}

fn journal_directory(root: &Path) -> PathBuf {
    root.join("cache").join("independent-file-history")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::create_pool;

    fn insert_personal_file(
        root: &Path,
        pool: &DbPool,
        id: &str,
        name: &str,
        data: &[u8],
    ) -> PathBuf {
        let path = root.join("personal-files").join(name);
        fs::create_dir_all(path.parent().expect("parent")).expect("create parent");
        fs::write(&path, data).expect("write file");
        let relative = storage::relative_string(root, &path).expect("relative path");
        let connection = pool.get().expect("database connection");
        connection
            .execute(
                "INSERT INTO personal_files(
                   id,display_name,relative_path,extension,size_bytes,modified_at
                 ) VALUES(?1,?2,?3,'txt',?4,'2000-01-01 00:00:00')",
                params![id, name, relative, data.len() as i64],
            )
            .expect("insert personal file");
        path
    }

    #[test]
    fn personal_history_keeps_latest_three_versions() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path();
        let pool = create_pool(root).expect("database pool");
        let path = insert_personal_file(root, &pool, "personal-1", "notes.txt", b"one");

        for content in [b"one".as_slice(), b"two", b"three", b"four"] {
            fs::write(&path, content).expect("write content");
            ensure_current_snapshot(
                root,
                &pool,
                IndependentFileKind::Personal,
                "personal-1",
                true,
            )
            .expect("snapshot");
        }

        let versions = list_versions(root, &pool, IndependentFileKind::Personal, "personal-1")
            .expect("versions");
        assert_eq!(versions.len(), INDEPENDENT_FILE_VERSION_RETENTION as usize);
        assert_eq!(versions[0].version_no, 4);
        assert_eq!(versions[2].version_no, 2);
    }

    #[test]
    fn initial_history_baseline_preserves_existing_modified_time() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path();
        let pool = create_pool(root).expect("database pool");
        insert_personal_file(
            root,
            &pool,
            "personal-baseline",
            "baseline.txt",
            b"baseline",
        );

        ensure_current_snapshot(
            root,
            &pool,
            IndependentFileKind::Personal,
            "personal-baseline",
            true,
        )
        .expect("initial snapshot");

        let connection = pool.get().expect("database connection");
        let modified_at: String = connection
            .query_row(
                "SELECT modified_at FROM personal_files WHERE id='personal-baseline'",
                [],
                |row| row.get(0),
            )
            .expect("modified time");
        assert_eq!(modified_at, "2000-01-01 00:00:00");
    }

    #[test]
    fn restoring_personal_version_recovers_content() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path();
        let pool = create_pool(root).expect("database pool");
        let path = insert_personal_file(root, &pool, "personal-2", "restore.txt", b"first");
        ensure_current_snapshot(
            root,
            &pool,
            IndependentFileKind::Personal,
            "personal-2",
            true,
        )
        .expect("first snapshot");
        fs::write(&path, b"second").expect("write second");
        let versions = list_versions(root, &pool, IndependentFileKind::Personal, "personal-2")
            .expect("versions");
        let first = versions.last().expect("first version");
        restore_version(root, &pool, IndependentFileKind::Personal, &first.id)
            .expect("restore version");
        assert_eq!(fs::read(&path).expect("read restored"), b"first");
    }

    #[test]
    fn competition_certificate_does_not_create_history() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path();
        let pool = create_pool(root).expect("database pool");
        let certificate = root
            .join("competition-files")
            .join("competition-cert")
            .join("certificate")
            .join("award.pdf");
        fs::create_dir_all(certificate.parent().expect("certificate parent"))
            .expect("create certificate directory");
        fs::write(&certificate, b"certificate").expect("write certificate");
        let relative = storage::relative_string(root, &certificate).expect("relative path");
        let connection = pool.get().expect("database connection");
        connection
            .execute(
                "INSERT INTO project_competitions(id,name) VALUES('competition-cert','Certificate')",
                [],
            )
            .expect("insert competition");
        connection
            .execute(
                "INSERT INTO competition_files(
                   id,competition_id,file_role,display_name,relative_path,extension,size_bytes
                 ) VALUES('certificate-1','competition-cert','certificate','award.pdf',?1,'pdf',11)",
                params![relative],
            )
            .expect("insert certificate");
        drop(connection);

        let error = list_versions(
            root,
            &pool,
            IndependentFileKind::CompetitionCode,
            "certificate-1",
        )
        .expect_err("certificate history must be rejected");
        assert!(error.contains("获奖证书"));
    }

    #[test]
    fn trash_payload_protects_detached_version_snapshots_from_startup_cleanup() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path();
        let pool = create_pool(root).expect("database pool");
        insert_personal_file(root, &pool, "personal-trash", "trash.txt", b"saved");
        ensure_current_snapshot(
            root,
            &pool,
            IndependentFileKind::Personal,
            "personal-trash",
            true,
        )
        .expect("snapshot");

        let connection = pool.get().expect("database connection");
        let version_relative: String = connection
            .query_row(
                "SELECT relative_path FROM personal_file_versions WHERE file_id='personal-trash'",
                [],
                |row| row.get(0),
            )
            .expect("version relative path");
        let payload = serde_json::json!({
            "personalFileVersions": [{"relative_path": version_relative}]
        });
        connection
            .execute(
                "INSERT INTO trash_items(
                   id,entity_type,entity_id,title,original_location,payload_json,purge_at
                 ) VALUES(
                   'trash-history','personal_file','personal-trash','trash.txt','个人文件',?1,
                   datetime('now','+10 days')
                 )",
                params![payload.to_string()],
            )
            .expect("insert trash payload");
        connection
            .execute("DELETE FROM personal_files WHERE id='personal-trash'", [])
            .expect("delete file row");
        drop(connection);

        cleanup_orphan_version_files(root, &pool).expect("cleanup orphan versions");
        let protected = storage::resolve_relative(
            root,
            payload["personalFileVersions"][0]["relative_path"]
                .as_str()
                .expect("payload path"),
        )
        .expect("resolve protected version");
        assert!(protected.is_file());
    }

    #[test]
    fn restoring_oldest_version_keeps_selected_snapshot_during_pruning() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path();
        let pool = create_pool(root).expect("database pool");
        let path = insert_personal_file(root, &pool, "personal-3", "pinned.txt", b"one");
        for content in [b"one".as_slice(), b"two", b"three"] {
            fs::write(&path, content).expect("write version content");
            ensure_current_snapshot(
                root,
                &pool,
                IndependentFileKind::Personal,
                "personal-3",
                true,
            )
            .expect("snapshot");
        }
        let versions = list_versions(root, &pool, IndependentFileKind::Personal, "personal-3")
            .expect("versions");
        let oldest = versions.last().expect("oldest version").id.clone();

        fs::write(&path, b"four").expect("write fourth content");
        restore_version(root, &pool, IndependentFileKind::Personal, &oldest)
            .expect("restore pinned oldest version");

        assert_eq!(fs::read(&path).expect("read restored"), b"one");
        let remaining = list_versions(root, &pool, IndependentFileKind::Personal, "personal-3")
            .expect("remaining versions");
        assert_eq!(remaining.len(), INDEPENDENT_FILE_VERSION_RETENTION as usize);
        assert!(remaining.iter().any(|version| version.id == oldest));
    }
}
