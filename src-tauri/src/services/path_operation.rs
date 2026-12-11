use crate::{
    db::DbPool,
    services::{diagnostics, storage, workspace},
};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathEntityKind {
    ManagedFile,
    Literature,
    PersonalFile,
    PersonalFolder,
    CompetitionFile,
    CompetitionFolder,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PathOperationJournal {
    pub operation_id: String,
    pub entity_kind: PathEntityKind,
    pub entity_id: String,
    pub source_relative: String,
    pub target_relative: String,
    pub phase: String,
    pub source_retained: bool,
}

pub fn prepare(
    root: &Path,
    entity_kind: PathEntityKind,
    entity_id: &str,
    source: &Path,
    target: &Path,
) -> Result<PathOperationJournal, String> {
    let journal = PathOperationJournal {
        operation_id: Uuid::new_v4().to_string(),
        entity_kind,
        entity_id: entity_id.to_string(),
        source_relative: storage::relative_string(root, source)?,
        target_relative: storage::relative_string(root, target)?,
        phase: "prepared".into(),
        source_retained: false,
    };
    write(root, &journal)?;
    Ok(journal)
}

pub fn commit_move(root: &Path, journal: &mut PathOperationJournal) -> Result<(), String> {
    let source = storage::resolve_relative(root, &journal.source_relative)?;
    let target = storage::resolve_relative(root, &journal.target_relative)?;
    let outcome = storage::move_path_atomic(&source, &target)?;
    journal.phase = "moved".into();
    journal.source_retained = outcome.source_retained;
    write(root, journal)?;
    Ok(())
}

pub fn finalize(root: &Path, journal: &PathOperationJournal) -> Result<(), String> {
    let source = storage::resolve_relative(root, &journal.source_relative)?;
    let target = storage::resolve_relative(root, &journal.target_relative)?;
    if !target.exists() {
        return Err("目标文件不存在，无法完成路径操作".into());
    }
    if journal.source_retained && source.exists() {
        storage::remove_path(&source)?;
    }
    remove(root, &journal.operation_id)
}

pub fn rollback(root: &Path, journal: &PathOperationJournal) -> Result<(), String> {
    let source = storage::resolve_relative(root, &journal.source_relative)?;
    let target = storage::resolve_relative(root, &journal.target_relative)?;
    if storage::is_case_only_rename(&source, &target) {
        if target.exists() {
            let _ = storage::move_path_atomic(&target, &source)?;
        }
        return remove(root, &journal.operation_id);
    }
    if source.exists() {
        if target.exists() {
            if journal.source_retained {
                storage::remove_path(&target)?;
            } else {
                return Err(
                    "源路径和目标路径同时存在，无法确认哪一份是最新文件；已保留两份等待人工处理"
                        .into(),
                );
            }
        }
    } else if target.exists() {
        let outcome = storage::move_path_atomic(&target, &source)?;
        if outcome.source_retained && target.exists() {
            storage::remove_path(&target)?;
        }
    } else {
        return Err("源路径和目标路径均不存在，无法自动恢复".into());
    }
    remove(root, &journal.operation_id)
}

pub fn recover_pending(root: &Path, pool: &DbPool) -> Result<usize, String> {
    let directory = journal_directory(root);
    if !directory.exists() {
        return Ok(0);
    }
    let mut recovered = 0usize;
    for entry in fs::read_dir(&directory).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        if path.extension().and_then(|value| value.to_str()) != Some("json") {
            continue;
        }
        let journal: PathOperationJournal = match storage::read_json(&path) {
            Ok(journal) => journal,
            Err(error) => {
                diagnostics::record_log(
                    pool,
                    "error",
                    "path_operation",
                    "路径操作日志无法读取",
                    serde_json::json!({"error": error}),
                );
                continue;
            }
        };
        let database_path = match current_database_path(pool, &journal) {
            Ok(path) => path,
            Err(error) => {
                diagnostics::record_log(
                    pool,
                    "error",
                    "path_operation",
                    "路径操作恢复时读取数据库状态失败",
                    serde_json::json!({
                        "operationId": journal.operation_id.as_str(),
                        "entityId": journal.entity_id.as_str(),
                        "error": error,
                    }),
                );
                continue;
            }
        };
        let result = if database_path.as_deref() == Some(journal.target_relative.as_str()) {
            finalize(root, &journal)
        } else {
            rollback(root, &journal)
        };
        match result {
            Ok(()) => recovered += 1,
            Err(error) => diagnostics::record_log(
                pool,
                "error",
                "path_operation",
                "路径操作自动恢复失败",
                serde_json::json!({
                    "operationId": journal.operation_id.as_str(),
                    "entityId": journal.entity_id.as_str(),
                    "phase": journal.phase.as_str(),
                    "error": error,
                }),
            ),
        }
    }
    Ok(recovered)
}

fn current_database_path(
    pool: &DbPool,
    journal: &PathOperationJournal,
) -> Result<Option<String>, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    match journal.entity_kind {
        PathEntityKind::ManagedFile => connection
            .query_row(
                "SELECT relative_path FROM managed_files WHERE id=?1",
                params![&journal.entity_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| error.to_string()),
        PathEntityKind::Literature => connection
            .query_row(
                "SELECT file_path FROM literature WHERE id=?1",
                params![&journal.entity_id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()
            .map(|value| value.flatten())
            .map_err(|error| error.to_string()),
        PathEntityKind::PersonalFile => connection
            .query_row(
                "SELECT relative_path FROM personal_files WHERE id=?1",
                params![&journal.entity_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| error.to_string()),
        PathEntityKind::PersonalFolder => {
            personal_folder_database_path(&connection, &journal.entity_id)
        }
        PathEntityKind::CompetitionFile => connection
            .query_row(
                "SELECT relative_path FROM competition_files WHERE id=?1",
                params![&journal.entity_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| error.to_string()),
        PathEntityKind::CompetitionFolder => {
            competition_folder_database_path(&connection, &journal.entity_id)
        }
    }
}

fn personal_folder_database_path(
    connection: &rusqlite::Connection,
    folder_id: &str,
) -> Result<Option<String>, String> {
    let mut chain = Vec::new();
    let mut cursor = Some(folder_id.to_string());
    let mut depth = 0usize;
    while let Some(id) = cursor {
        depth += 1;
        if depth > 32 {
            return Err("个人文件夹层级超过 32 层或存在循环".into());
        }
        let row: Option<(Option<String>, String)> = connection
            .query_row(
                "SELECT parent_id,storage_name FROM personal_file_folders WHERE id=?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        let Some((parent_id, storage_name)) = row else {
            return Ok(None);
        };
        chain.push(workspace::validate_component(
            &storage_name,
            "个人文件夹存储名称",
        )?);
        cursor = parent_id;
    }
    chain.reverse();
    let mut relative = PathBuf::from("personal-files");
    for segment in chain {
        relative.push(segment);
    }
    Ok(Some(relative.to_string_lossy().replace('\\', "/")))
}

fn competition_folder_database_path(
    connection: &rusqlite::Connection,
    folder_id: &str,
) -> Result<Option<String>, String> {
    let mut chain = Vec::new();
    let mut cursor = Some(folder_id.to_string());
    let mut competition_id = None::<String>;
    let mut depth = 0usize;
    while let Some(id) = cursor {
        depth += 1;
        if depth > 32 {
            return Err("竞赛代码文件夹层级超过 32 层或存在循环".into());
        }
        let row: Option<(String, Option<String>, String)> = connection
            .query_row(
                "SELECT competition_id,parent_id,storage_name FROM competition_file_folders WHERE id=?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        let Some((owner, parent_id, storage_name)) = row else {
            return Ok(None);
        };
        if let Some(expected) = competition_id.as_deref() {
            if expected != owner {
                return Err("竞赛代码文件夹层级归属不一致".into());
            }
        } else {
            competition_id = Some(owner.clone());
        }
        chain.push(workspace::validate_component(
            &storage_name,
            "竞赛文件夹存储名称",
        )?);
        cursor = parent_id;
    }
    chain.reverse();
    let Some(competition_id) = competition_id else {
        return Ok(None);
    };
    let mut relative = PathBuf::from("competition-files");
    relative.push(workspace::validate_component(
        &competition_id,
        "竞赛项目标识",
    )?);
    relative.push("code");
    for segment in chain {
        relative.push(segment);
    }
    Ok(Some(relative.to_string_lossy().replace('\\', "/")))
}

fn write(root: &Path, journal: &PathOperationJournal) -> Result<(), String> {
    storage::atomic_write_json(&journal_path(root, &journal.operation_id), journal)
}

fn remove(root: &Path, operation_id: &str) -> Result<(), String> {
    storage::remove_path(&journal_path(root, operation_id))
}

fn journal_path(root: &Path, operation_id: &str) -> PathBuf {
    journal_directory(root).join(format!("{operation_id}.json"))
}

fn journal_directory(root: &Path) -> PathBuf {
    root.join("cache").join("path-operations")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn rollback_restores_source_before_database_commit() {
        let directory = tempdir().expect("tempdir");
        let root = directory.path();
        let source = root.join("source.txt");
        let target = root.join("folder").join("target.txt");
        fs::write(&source, b"data").expect("write source");
        let mut journal = prepare(
            root,
            PathEntityKind::ManagedFile,
            "file-1",
            &source,
            &target,
        )
        .expect("prepare");
        commit_move(root, &mut journal).expect("move");
        rollback(root, &journal).expect("rollback");
        assert!(source.is_file());
        assert!(!target.exists());
    }
}
