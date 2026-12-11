use crate::{
    db::DbPool,
    services::{diagnostics, import_tree, independent_file_history, storage, timezone, workspace},
};
use rusqlite::{params, ToSql};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};
use uuid::Uuid;
use walkdir::WalkDir;

#[derive(Debug, Default, Clone, Copy)]
pub struct WorkspaceSyncReport {
    pub added_files: usize,
    pub added_folders: usize,
    pub removed_transient_files: usize,
    pub changed_files: usize,
    pub skipped_entries: usize,
}

impl WorkspaceSyncReport {
    pub fn total_changes(self) -> i64 {
        (self.added_files + self.added_folders + self.removed_transient_files + self.changed_files)
            as i64
    }

    fn merge(&mut self, other: Self) {
        self.added_files += other.added_files;
        self.added_folders += other.added_folders;
        self.removed_transient_files += other.removed_transient_files;
        self.changed_files += other.changed_files;
        self.skipped_entries += other.skipped_entries;
    }
}

#[derive(Debug)]
struct FolderPlan {
    id: String,
    parent_id: Option<String>,
    name: String,
    storage_name: String,
}

#[derive(Debug)]
struct FilePlan {
    id: String,
    folder_id: Option<String>,
    display_name: String,
    relative_path: String,
    extension: String,
    size_bytes: i64,
    observed_mtime_ns: Option<i64>,
}

fn is_transient_file_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    name.starts_with("~$")
        || (lower.starts_with("~wr") && lower.ends_with(".tmp"))
        || (lower.starts_with(".~lock.") && name.ends_with('#'))
        || matches!(lower.as_str(), "thumbs.db" | "desktop.ini" | ".ds_store")
}

fn file_mtime_ns(metadata: &fs::Metadata) -> Option<i64> {
    let duration = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    let nanos = duration.as_nanos();
    Some(nanos.min(i64::MAX as u128) as i64)
}

fn normalized_name(value: &str) -> String {
    value.to_lowercase()
}

fn unique_display_name(
    used_names: &mut HashSet<(Option<String>, String)>,
    parent_id: Option<&str>,
    base: &str,
) -> Result<String, String> {
    let parent = parent_id.map(str::to_string);
    for index in 0..10_000 {
        let candidate = import_tree::numbered_component(base, index)?;
        let key = (parent.clone(), normalized_name(&candidate));
        if used_names.insert(key) {
            return Ok(candidate);
        }
    }
    Err("无法为外部文件夹生成不冲突的显示名称".into())
}

fn purge_transient_rows(
    root: &Path,
    pool: &DbPool,
    file_table: &str,
    version_table: Option<&str>,
    where_sql: &str,
    where_params: &[&dyn ToSql],
) -> Result<usize, String> {
    let transient_ids = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let sql = format!("SELECT id,display_name FROM {file_table} WHERE {where_sql}");
        let mut statement = connection
            .prepare(&sql)
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map(where_params, |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| error.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?
            .into_iter()
            .filter(|(_, name)| is_transient_file_name(name))
            .map(|(id, _)| id)
            .collect::<Vec<_>>()
    };
    if transient_ids.is_empty() {
        return Ok(0);
    }

    let mut version_paths = Vec::new();
    if let Some(version_table) = version_table {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let sql = format!("SELECT relative_path FROM {version_table} WHERE file_id=?1");
        for id in &transient_ids {
            let mut statement = connection
                .prepare(&sql)
                .map_err(|error| error.to_string())?;
            let paths = statement
                .query_map(params![id], |row| row.get::<_, String>(0))
                .map_err(|error| error.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| error.to_string())?;
            version_paths.extend(paths);
        }
    }

    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    let delete_sql = format!("DELETE FROM {file_table} WHERE id=?1");
    for id in &transient_ids {
        transaction
            .execute(&delete_sql, params![id])
            .map_err(|error| error.to_string())?;
    }
    transaction.commit().map_err(|error| error.to_string())?;

    for relative in version_paths {
        if let Ok(path) = storage::resolve_relative(root, &relative) {
            let _ = storage::remove_path(&path);
        }
    }
    Ok(transient_ids.len())
}

fn count_changed_observations(
    root: &Path,
    pool: &DbPool,
    sql: &str,
    sql_params: &[&dyn ToSql],
) -> Result<usize, String> {
    let records = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let mut statement = connection.prepare(sql).map_err(|error| error.to_string())?;
        let rows = statement
            .query_map(sql_params, |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                ))
            })
            .map_err(|error| error.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?
    };

    let mut changed = 0usize;
    for (relative_path, stored_size, stored_mtime) in records {
        let path = storage::resolve_relative(root, &relative_path)?;
        let Ok(metadata) = fs::metadata(path) else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let size = metadata.len().min(i64::MAX as u64) as i64;
        let mtime = file_mtime_ns(&metadata);
        if size != stored_size || (mtime.is_some() && mtime != stored_mtime) {
            changed += 1;
        }
    }
    Ok(changed)
}

fn sync_all_personal_history(root: &Path, pool: &DbPool) -> Result<(), String> {
    let scopes = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let mut statement = connection
            .prepare("SELECT DISTINCT folder_id FROM personal_files ORDER BY folder_id")
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map([], |row| row.get::<_, Option<String>>(0))
            .map_err(|error| error.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?
    };
    if scopes.is_empty() {
        independent_file_history::sync_personal_scope(root, pool, None);
    } else {
        for folder_id in scopes {
            independent_file_history::sync_personal_scope(root, pool, folder_id.as_deref());
        }
    }
    Ok(())
}

fn sync_all_competition_code_history(
    root: &Path,
    pool: &DbPool,
    competition_id: &str,
) -> Result<(), String> {
    let scopes = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let mut statement = connection
            .prepare(
                "SELECT DISTINCT folder_id FROM competition_files
                 WHERE competition_id=?1 AND file_role='code'
                 ORDER BY folder_id",
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map(params![competition_id], |row| {
                row.get::<_, Option<String>>(0)
            })
            .map_err(|error| error.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?
    };
    if scopes.is_empty() {
        independent_file_history::sync_competition_code_scope(root, pool, competition_id, None);
    } else {
        for folder_id in scopes {
            independent_file_history::sync_competition_code_scope(
                root,
                pool,
                competition_id,
                folder_id.as_deref(),
            );
        }
    }
    Ok(())
}

fn discover_personal_entries(root: &Path, pool: &DbPool) -> Result<WorkspaceSyncReport, String> {
    let personal_root = root.join("personal-files");
    fs::create_dir_all(&personal_root).map_err(|error| error.to_string())?;

    let (mut folder_by_storage, mut used_names, mut used_storage_names, mut tracked_paths) = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let mut folder_statement = connection
            .prepare("SELECT id,parent_id,name,storage_name FROM personal_file_folders")
            .map_err(|error| error.to_string())?;
        let folders = folder_statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        let mut file_statement = connection
            .prepare("SELECT relative_path FROM personal_files")
            .map_err(|error| error.to_string())?;
        let tracked = file_statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?
            .collect::<Result<HashSet<_>, _>>()
            .map_err(|error| error.to_string())?;

        let mut by_storage = HashMap::new();
        let mut names = HashSet::new();
        let mut storage_names = HashSet::new();
        for (id, parent_id, name, storage_name) in folders {
            by_storage.insert(
                (parent_id.clone(), normalized_name(&storage_name)),
                id.clone(),
            );
            names.insert((parent_id, normalized_name(&name)));
            storage_names.insert(normalized_name(&storage_name));
        }
        (by_storage, names, storage_names, tracked)
    };

    let mut report = WorkspaceSyncReport::default();
    let mut folder_plans = Vec::<FolderPlan>::new();
    let mut file_plans = Vec::<FilePlan>::new();
    let mut folder_id_by_relative = HashMap::<PathBuf, Option<String>>::new();
    folder_id_by_relative.insert(PathBuf::new(), None);

    let entries = WalkDir::new(&personal_root)
        .min_depth(1)
        .max_depth(import_tree::MAX_MANAGED_FOLDER_DEPTH + 1)
        .follow_links(false)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|entry| {
            entry.depth() == 0 || entry.file_name().to_str() != Some(".versions")
        });

    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                report.skipped_entries += 1;
                diagnostics::record_log(
                    pool,
                    "warning",
                    "file_watch",
                    "扫描个人文件外部变更时跳过不可读取路径",
                    serde_json::json!({"error": error.to_string()}),
                );
                continue;
            }
        };
        if entry.file_type().is_symlink() || storage::is_link_like(entry.path()) {
            report.skipped_entries += 1;
            continue;
        }
        let path = entry.path();
        let relative = match path.strip_prefix(&personal_root) {
            Ok(relative) => relative,
            Err(_) => {
                report.skipped_entries += 1;
                continue;
            }
        };
        let parent_relative = relative.parent().unwrap_or_else(|| Path::new(""));
        let Some(parent_id) = folder_id_by_relative.get(parent_relative).cloned() else {
            report.skipped_entries += 1;
            continue;
        };

        if entry.file_type().is_dir() {
            if entry.depth() > import_tree::MAX_MANAGED_FOLDER_DEPTH {
                report.skipped_entries += 1;
                continue;
            }
            let Some(raw_name) = path.file_name().and_then(|value| value.to_str()) else {
                report.skipped_entries += 1;
                continue;
            };
            let storage_name = match workspace::validate_component(raw_name, "外部个人文件夹名称")
            {
                Ok(name) => name,
                Err(_) => {
                    report.skipped_entries += 1;
                    continue;
                }
            };
            let key = (parent_id.clone(), normalized_name(&storage_name));
            let folder_id = if let Some(id) = folder_by_storage.get(&key) {
                id.clone()
            } else {
                let storage_key = normalized_name(&storage_name);
                if used_storage_names.contains(&storage_key) {
                    report.skipped_entries += 1;
                    continue;
                }
                let name = unique_display_name(&mut used_names, parent_id.as_deref(), raw_name)?;
                let id = Uuid::new_v4().to_string();
                used_storage_names.insert(storage_key);
                folder_by_storage.insert(key, id.clone());
                folder_plans.push(FolderPlan {
                    id: id.clone(),
                    parent_id: parent_id.clone(),
                    name,
                    storage_name,
                });
                report.added_folders += 1;
                id
            };
            folder_id_by_relative.insert(relative.to_path_buf(), Some(folder_id));
            continue;
        }

        if !entry.file_type().is_file() {
            report.skipped_entries += 1;
            continue;
        }
        let Some(file_name) = path.file_name().and_then(|value| value.to_str()) else {
            report.skipped_entries += 1;
            continue;
        };
        if is_transient_file_name(file_name) {
            report.skipped_entries += 1;
            continue;
        }
        let display_name = match import_tree::validate_file(path) {
            Ok(name) => name,
            Err(_) => {
                report.skipped_entries += 1;
                continue;
            }
        };
        let relative_path = storage::relative_string(root, path)?;
        if tracked_paths.contains(&relative_path) {
            continue;
        }
        let metadata = fs::metadata(path).map_err(|error| {
            format!("读取外部个人文件元数据失败（{}）：{error}", path.display())
        })?;
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        file_plans.push(FilePlan {
            id: Uuid::new_v4().to_string(),
            folder_id: parent_id,
            display_name,
            relative_path: relative_path.clone(),
            extension,
            size_bytes: metadata.len().min(i64::MAX as u64) as i64,
            observed_mtime_ns: file_mtime_ns(&metadata),
        });
        tracked_paths.insert(relative_path);
        report.added_files += 1;
    }

    if folder_plans.is_empty() && file_plans.is_empty() {
        return Ok(report);
    }

    let now = timezone::rfc3339();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    for folder in &folder_plans {
        transaction
            .execute(
                "INSERT INTO personal_file_folders(id,parent_id,name,storage_name,created_at,updated_at)
                 VALUES(?1,?2,?3,?4,?5,?5)",
                params![
                    &folder.id,
                    folder.parent_id.as_deref(),
                    &folder.name,
                    &folder.storage_name,
                    &now,
                ],
            )
            .map_err(|error| error.to_string())?;
    }
    for file in &file_plans {
        transaction
            .execute(
                "INSERT INTO personal_files(
                   id,folder_id,display_name,relative_path,extension,size_bytes,observed_mtime_ns,
                   modified_at,created_at,updated_at
                 ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?8,?8)",
                params![
                    &file.id,
                    file.folder_id.as_deref(),
                    &file.display_name,
                    &file.relative_path,
                    &file.extension,
                    file.size_bytes,
                    file.observed_mtime_ns,
                    &now,
                ],
            )
            .map_err(|error| error.to_string())?;
    }
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(report)
}

pub fn sync_personal_workspace(root: &Path, pool: &DbPool) -> Result<WorkspaceSyncReport, String> {
    let removed_transient_files = purge_transient_rows(
        root,
        pool,
        "personal_files",
        Some("personal_file_versions"),
        "1=1",
        &[],
    )?;
    let changed_files = count_changed_observations(
        root,
        pool,
        "SELECT relative_path,size_bytes,observed_mtime_ns FROM personal_files",
        &[],
    )?;
    let mut report = discover_personal_entries(root, pool)?;
    report.removed_transient_files += removed_transient_files;
    report.changed_files += changed_files;
    sync_all_personal_history(root, pool)?;

    if report.total_changes() > 0 || report.skipped_entries > 0 {
        diagnostics::record_log(
            pool,
            "info",
            "file_watch",
            "个人文件外部变更扫描完成",
            serde_json::json!({
                "addedFiles": report.added_files,
                "addedFolders": report.added_folders,
                "changedFiles": report.changed_files,
                "removedTransientFiles": report.removed_transient_files,
                "skippedEntries": report.skipped_entries,
            }),
        );
    }
    Ok(report)
}

fn discover_competition_entries(
    root: &Path,
    pool: &DbPool,
    competition_id: &str,
) -> Result<WorkspaceSyncReport, String> {
    let competition_root = root.join("competition-files").join(competition_id);
    let code_root = competition_root.join("code");
    let certificate_root = competition_root.join("certificates");
    fs::create_dir_all(&code_root).map_err(|error| error.to_string())?;
    fs::create_dir_all(&certificate_root).map_err(|error| error.to_string())?;

    let (mut folder_by_storage, mut used_names, mut tracked_code, mut tracked_certificates) = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let exists: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM project_competitions WHERE id=?1)",
                params![competition_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if !exists {
            return Err("竞赛项目不存在".into());
        }
        let mut folder_statement = connection
            .prepare(
                "SELECT id,parent_id,name,storage_name
                 FROM competition_file_folders WHERE competition_id=?1",
            )
            .map_err(|error| error.to_string())?;
        let folders = folder_statement
            .query_map(params![competition_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        let mut file_statement = connection
            .prepare(
                "SELECT relative_path,file_role FROM competition_files WHERE competition_id=?1",
            )
            .map_err(|error| error.to_string())?;
        let files = file_statement
            .query_map(params![competition_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;

        let mut by_storage = HashMap::new();
        let mut names = HashSet::new();
        for (id, parent_id, name, storage_name) in folders {
            by_storage.insert(
                (parent_id.clone(), normalized_name(&storage_name)),
                id.clone(),
            );
            names.insert((parent_id, normalized_name(&name)));
        }
        let mut code = HashSet::new();
        let mut certificates = HashSet::new();
        for (relative, role) in files {
            if role == "code" {
                code.insert(relative);
            } else if role == "certificate" {
                certificates.insert(relative);
            }
        }
        (by_storage, names, code, certificates)
    };

    let mut report = WorkspaceSyncReport::default();
    let mut folder_plans = Vec::<FolderPlan>::new();
    let mut code_file_plans = Vec::<FilePlan>::new();
    let mut certificate_plans = Vec::<FilePlan>::new();
    let mut folder_id_by_relative = HashMap::<PathBuf, Option<String>>::new();
    folder_id_by_relative.insert(PathBuf::new(), None);

    for entry in WalkDir::new(&code_root)
        .min_depth(1)
        .max_depth(import_tree::MAX_MANAGED_FOLDER_DEPTH + 1)
        .follow_links(false)
        .sort_by_file_name()
    {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                report.skipped_entries += 1;
                diagnostics::record_log(
                    pool,
                    "warning",
                    "file_watch",
                    "扫描竞赛代码外部变更时跳过不可读取路径",
                    serde_json::json!({
                        "competitionId": competition_id,
                        "error": error.to_string(),
                    }),
                );
                continue;
            }
        };
        if entry.file_type().is_symlink() || storage::is_link_like(entry.path()) {
            report.skipped_entries += 1;
            continue;
        }
        let path = entry.path();
        let relative = match path.strip_prefix(&code_root) {
            Ok(relative) => relative,
            Err(_) => {
                report.skipped_entries += 1;
                continue;
            }
        };
        let parent_relative = relative.parent().unwrap_or_else(|| Path::new(""));
        let Some(parent_id) = folder_id_by_relative.get(parent_relative).cloned() else {
            report.skipped_entries += 1;
            continue;
        };

        if entry.file_type().is_dir() {
            if entry.depth() > import_tree::MAX_MANAGED_FOLDER_DEPTH {
                report.skipped_entries += 1;
                continue;
            }
            let Some(raw_name) = path.file_name().and_then(|value| value.to_str()) else {
                report.skipped_entries += 1;
                continue;
            };
            let storage_name =
                match workspace::validate_component(raw_name, "外部竞赛代码文件夹名称") {
                    Ok(name) => name,
                    Err(_) => {
                        report.skipped_entries += 1;
                        continue;
                    }
                };
            let key = (parent_id.clone(), normalized_name(&storage_name));
            let folder_id = if let Some(id) = folder_by_storage.get(&key) {
                id.clone()
            } else {
                let name = unique_display_name(&mut used_names, parent_id.as_deref(), raw_name)?;
                let id = Uuid::new_v4().to_string();
                folder_by_storage.insert(key, id.clone());
                folder_plans.push(FolderPlan {
                    id: id.clone(),
                    parent_id: parent_id.clone(),
                    name,
                    storage_name,
                });
                report.added_folders += 1;
                id
            };
            folder_id_by_relative.insert(relative.to_path_buf(), Some(folder_id));
            continue;
        }

        if !entry.file_type().is_file() {
            report.skipped_entries += 1;
            continue;
        }
        let Some(file_name) = path.file_name().and_then(|value| value.to_str()) else {
            report.skipped_entries += 1;
            continue;
        };
        if is_transient_file_name(file_name) {
            report.skipped_entries += 1;
            continue;
        }
        let display_name = match import_tree::validate_file(path) {
            Ok(name) => name,
            Err(_) => {
                report.skipped_entries += 1;
                continue;
            }
        };
        let relative_path = storage::relative_string(root, path)?;
        if tracked_code.contains(&relative_path) {
            continue;
        }
        let metadata = fs::metadata(path).map_err(|error| {
            format!(
                "读取外部竞赛代码文件元数据失败（{}）：{error}",
                path.display()
            )
        })?;
        code_file_plans.push(FilePlan {
            id: Uuid::new_v4().to_string(),
            folder_id: parent_id,
            display_name,
            relative_path: relative_path.clone(),
            extension: path
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase(),
            size_bytes: metadata.len().min(i64::MAX as u64) as i64,
            observed_mtime_ns: file_mtime_ns(&metadata),
        });
        tracked_code.insert(relative_path);
        report.added_files += 1;
    }

    for entry in WalkDir::new(&certificate_root)
        .min_depth(1)
        .max_depth(1)
        .follow_links(false)
        .sort_by_file_name()
    {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                report.skipped_entries += 1;
                diagnostics::record_log(
                    pool,
                    "warning",
                    "file_watch",
                    "扫描竞赛证书外部变更时跳过不可读取路径",
                    serde_json::json!({
                        "competitionId": competition_id,
                        "error": error.to_string(),
                    }),
                );
                continue;
            }
        };
        if entry.file_type().is_symlink()
            || storage::is_link_like(entry.path())
            || !entry.file_type().is_file()
        {
            report.skipped_entries += 1;
            continue;
        }
        let path = entry.path();
        let Some(file_name) = path.file_name().and_then(|value| value.to_str()) else {
            report.skipped_entries += 1;
            continue;
        };
        if is_transient_file_name(file_name) {
            report.skipped_entries += 1;
            continue;
        }
        let display_name = match import_tree::validate_file(path) {
            Ok(name) => name,
            Err(_) => {
                report.skipped_entries += 1;
                continue;
            }
        };
        let relative_path = storage::relative_string(root, path)?;
        if tracked_certificates.contains(&relative_path) {
            continue;
        }
        let metadata = fs::metadata(path).map_err(|error| {
            format!("读取外部竞赛证书元数据失败（{}）：{error}", path.display())
        })?;
        certificate_plans.push(FilePlan {
            id: Uuid::new_v4().to_string(),
            folder_id: None,
            display_name,
            relative_path: relative_path.clone(),
            extension: path
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase(),
            size_bytes: metadata.len().min(i64::MAX as u64) as i64,
            observed_mtime_ns: file_mtime_ns(&metadata),
        });
        tracked_certificates.insert(relative_path);
        report.added_files += 1;
    }

    if folder_plans.is_empty() && code_file_plans.is_empty() && certificate_plans.is_empty() {
        return Ok(report);
    }

    let now = timezone::rfc3339();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    for folder in &folder_plans {
        transaction
            .execute(
                "INSERT INTO competition_file_folders(
                   id,competition_id,parent_id,name,storage_name,created_at,updated_at
                 ) VALUES(?1,?2,?3,?4,?5,?6,?6)",
                params![
                    &folder.id,
                    competition_id,
                    folder.parent_id.as_deref(),
                    &folder.name,
                    &folder.storage_name,
                    &now,
                ],
            )
            .map_err(|error| error.to_string())?;
    }
    for file in &code_file_plans {
        transaction
            .execute(
                "INSERT INTO competition_files(
                   id,competition_id,folder_id,file_role,display_name,relative_path,extension,size_bytes,
                   observed_mtime_ns,modified_at,created_at,updated_at
                 ) VALUES(?1,?2,?3,'code',?4,?5,?6,?7,?8,?9,?9,?9)",
                params![
                    &file.id,
                    competition_id,
                    file.folder_id.as_deref(),
                    &file.display_name,
                    &file.relative_path,
                    &file.extension,
                    file.size_bytes,
                    file.observed_mtime_ns,
                    &now,
                ],
            )
            .map_err(|error| error.to_string())?;
    }
    for file in &certificate_plans {
        transaction
            .execute(
                "INSERT INTO competition_files(
                   id,competition_id,folder_id,file_role,display_name,relative_path,extension,size_bytes,
                   observed_mtime_ns,modified_at,created_at,updated_at
                 ) VALUES(?1,?2,NULL,'certificate',?3,?4,?5,?6,?7,?8,?8,?8)",
                params![
                    &file.id,
                    competition_id,
                    &file.display_name,
                    &file.relative_path,
                    &file.extension,
                    file.size_bytes,
                    file.observed_mtime_ns,
                    &now,
                ],
            )
            .map_err(|error| error.to_string())?;
    }
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(report)
}

fn sync_certificate_observations(
    root: &Path,
    pool: &DbPool,
    competition_id: &str,
) -> Result<usize, String> {
    let records = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let mut statement = connection
            .prepare(
                "SELECT id,relative_path,size_bytes,observed_mtime_ns
                 FROM competition_files
                 WHERE competition_id=?1 AND file_role='certificate'",
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map(params![competition_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                ))
            })
            .map_err(|error| error.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?
    };

    let mut updates = Vec::new();
    for (id, relative_path, stored_size, stored_mtime) in records {
        let path = storage::resolve_relative(root, &relative_path)?;
        let Ok(metadata) = fs::metadata(path) else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let size = metadata.len().min(i64::MAX as u64) as i64;
        let mtime = file_mtime_ns(&metadata);
        if size != stored_size || (mtime.is_some() && mtime != stored_mtime) {
            updates.push((id, size, mtime));
        }
    }
    if updates.is_empty() {
        return Ok(0);
    }

    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    for (id, size, mtime) in &updates {
        transaction
            .execute(
                "UPDATE competition_files
                 SET size_bytes=?2,observed_mtime_ns=?3,modified_at=datetime('now'),updated_at=datetime('now')
                 WHERE id=?1",
                params![id, size, mtime],
            )
            .map_err(|error| error.to_string())?;
    }
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(updates.len())
}

pub fn sync_competition_workspace(
    root: &Path,
    pool: &DbPool,
    competition_id: &str,
) -> Result<WorkspaceSyncReport, String> {
    let competition_id_param: &dyn ToSql = &competition_id;
    let removed_transient_files = purge_transient_rows(
        root,
        pool,
        "competition_files",
        Some("competition_file_versions"),
        "competition_id=?1",
        &[competition_id_param],
    )?;
    let changed_code_files = count_changed_observations(
        root,
        pool,
        "SELECT relative_path,size_bytes,observed_mtime_ns
         FROM competition_files
         WHERE competition_id=?1 AND file_role='code'",
        &[competition_id_param],
    )?;
    let mut report = discover_competition_entries(root, pool, competition_id)?;
    let changed_certificates = sync_certificate_observations(root, pool, competition_id)?;
    report.removed_transient_files += removed_transient_files;
    report.changed_files += changed_code_files + changed_certificates;
    sync_all_competition_code_history(root, pool, competition_id)?;

    if report.total_changes() > 0 || report.skipped_entries > 0 {
        diagnostics::record_log(
            pool,
            "info",
            "file_watch",
            "竞赛文件外部变更扫描完成",
            serde_json::json!({
                "competitionId": competition_id,
                "addedFiles": report.added_files,
                "addedFolders": report.added_folders,
                "changedFiles": report.changed_files,
                "removedTransientFiles": report.removed_transient_files,
                "skippedEntries": report.skipped_entries,
            }),
        );
    }
    Ok(report)
}

pub fn sync_all_competition_workspaces(root: &Path, pool: &DbPool) -> Result<i64, String> {
    let competition_ids = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let mut statement = connection
            .prepare("SELECT id FROM project_competitions ORDER BY id")
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?
    };

    let mut combined = WorkspaceSyncReport::default();
    for competition_id in competition_ids {
        match sync_competition_workspace(root, pool, &competition_id) {
            Ok(report) => combined.merge(report),
            Err(error) => diagnostics::record_log(
                pool,
                "warning",
                "file_watch",
                "竞赛文件外部变更扫描失败",
                serde_json::json!({
                    "competitionId": competition_id,
                    "error": error,
                }),
            ),
        }
    }
    Ok(combined.total_changes())
}

#[cfg(test)]
mod tests {
    use super::is_transient_file_name;

    #[test]
    fn transient_file_filter_matches_office_and_common_cache_files() {
        assert!(is_transient_file_name("~$draft.docx"));
        assert!(is_transient_file_name("~WRL1234.tmp"));
        assert!(is_transient_file_name(".~lock.notes.odt#"));
        assert!(is_transient_file_name("Thumbs.db"));
        assert!(is_transient_file_name("desktop.ini"));
        assert!(is_transient_file_name(".DS_Store"));
        assert!(!is_transient_file_name("draft.docx"));
        assert!(!is_transient_file_name("source.tmp"));
    }
}
