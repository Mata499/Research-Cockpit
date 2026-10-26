use crate::{
    db::DbPool,
    services::{credential_store, storage},
};
use rusqlite::params;
use std::{
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

const MANAGED_DIRECTORIES: [&str; 8] = [
    "projects",
    "knowledge",
    "personal-files",
    "competition-files",
    "mail",
    "trash",
    "exports",
    "cache",
];

#[derive(Debug, Clone)]
struct MailCredentialBackup {
    target: String,
    username: String,
    secret: Option<String>,
}

fn load_mail_credentials(pool: &DbPool) -> Result<Vec<MailCredentialBackup>, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    let table_exists: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='mail_accounts'",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if table_exists == 0 {
        return Ok(Vec::new());
    }
    let mut statement = connection
        .prepare("SELECT credential_target,username FROM mail_accounts")
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    rows.into_iter()
        .map(|(target, username)| {
            Ok(MailCredentialBackup {
                secret: credential_store::read(&target)?,
                target,
                username,
            })
        })
        .collect()
}

fn load_calendar_credentials(pool: &DbPool) -> Result<Vec<MailCredentialBackup>, String> {
    let connection = pool.get().map_err(|e| e.to_string())?;
    let mut statement = connection
        .prepare("SELECT credential_target,email FROM caldav_accounts")
        .map_err(|e| e.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    rows.into_iter()
        .map(|(target, username)| {
            Ok(MailCredentialBackup {
                secret: credential_store::read(&target)?,
                target,
                username,
            })
        })
        .collect()
}

fn delete_mail_credentials(credentials: &[MailCredentialBackup]) -> Result<(), String> {
    let mut deleted: Vec<MailCredentialBackup> = Vec::new();
    for credential in credentials {
        if let Err(error) = credential_store::delete(&credential.target) {
            for previous in deleted.into_iter().rev() {
                if let Some(secret) = previous.secret.as_deref() {
                    let _ = credential_store::write(&previous.target, &previous.username, secret);
                }
            }
            return Err(format!("清理邮箱安全凭据失败：{error}"));
        }
        deleted.push(credential.clone());
    }
    Ok(())
}

fn restore_mail_credentials(credentials: &[MailCredentialBackup]) {
    for credential in credentials {
        if let Some(secret) = credential.secret.as_deref() {
            let _ = credential_store::write(&credential.target, &credential.username, secret);
        }
    }
}

/// 清空数据时写下的恢复标记。写在数据根目录下（不在 `cache/` 里，因为 `cache`
/// 本身也会被搬进暂存区），崩溃后由启动恢复读取。
const DATA_RESET_MARKER: &str = ".data-reset-pending.json";

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct DataResetMarker {
    staging: String,
    /// "moving"：文件正在搬入暂存区，崩溃应回滚；"completed"：数据库已清空，
    /// 崩溃应收尾删除暂存区。
    phase: String,
}

pub fn delete_all_data(root: &Path, pool: &DbPool) -> Result<(), String> {
    let mail_credentials = load_mail_credentials(pool)?;
    let calendar_credentials = load_calendar_credentials(pool)?;
    delete_mail_credentials(&mail_credentials)?;
    if let Err(e) = delete_mail_credentials(&calendar_credentials) {
        restore_mail_credentials(&mail_credentials);
        restore_mail_credentials(&calendar_credentials);
        return Err(e);
    }
    let staging = root.join(format!(".data-reset-{}", Uuid::new_v4()));
    if let Err(error) = fs::create_dir_all(&staging) {
        restore_mail_credentials(&mail_credentials);
        restore_mail_credentials(&calendar_credentials);
        return Err(error.to_string());
    }
    let marker_path = root.join(DATA_RESET_MARKER);
    let write_marker = |phase: &str| -> Result<(), String> {
        storage::atomic_write_json(
            &marker_path,
            &DataResetMarker {
                staging: storage::relative_string(root, &staging)?,
                phase: phase.to_string(),
            },
        )
    };
    if let Err(error) = write_marker("moving") {
        let _ = storage::remove_path(&staging);
        restore_mail_credentials(&mail_credentials);
        restore_mail_credentials(&calendar_credentials);
        return Err(format!("写入清空数据标记失败，操作未开始：{error}"));
    }

    let mut moved = Vec::new();
    for directory in MANAGED_DIRECTORIES {
        let source = root.join(directory);
        if !source.exists() {
            continue;
        }
        let target = staging.join(directory);
        if let Err(error) = storage::move_path(&source, &target) {
            let rollback_error = rollback_directories(&moved, root).err();
            let _ = storage::remove_path(&staging);
            let _ = storage::remove_path(&marker_path);
            restore_mail_credentials(&mail_credentials);
            restore_mail_credentials(&calendar_credentials);
            return Err(match rollback_error {
                Some(rollback) => format!(
                    "移动数据目录失败：{error}；回滚也失败：{rollback}。请不要继续操作，并检查 {}",
                    staging.display()
                ),
                None => format!("移动数据目录失败，已回滚：{error}"),
            });
        }
        moved.push((source, target));
    }

    if let Err(error) = reset_database(pool) {
        let rollback_error = rollback_directories(&moved, root).err();
        let _ = storage::remove_path(&staging);
        let _ = storage::remove_path(&marker_path);
        restore_mail_credentials(&mail_credentials);
        restore_mail_credentials(&calendar_credentials);
        return Err(match rollback_error {
            Some(rollback) => format!(
                "数据库清空失败：{error}；文件目录回滚失败：{rollback}。请从删除前备份恢复。"
            ),
            None => format!("数据库清空失败，文件目录已回滚：{error}"),
        });
    }

    // 数据库已经清空，先把阶段推进到 completed：万一接下来崩溃，启动时应当删除
    // 暂存区而不是把文件回滚回来（那会留下"空数据库 + 一堆孤儿文件"）。
    let _ = write_marker("completed");

    crate::db::ensure_data_directories(root)?;
    if let Err(error) = storage::remove_path(&staging) {
        return Err(format!(
            "数据库与工作区数据已经清空，但临时目录删除失败：{error}。请手动删除 {}",
            staging.display()
        ));
    }
    let _ = storage::remove_path(&marker_path);
    Ok(())
}

/// 启动时处理上次未完成的"清空全部数据"。
pub fn recover_pending(root: &Path, pool: &DbPool) -> Result<(), String> {
    let marker_path = root.join(DATA_RESET_MARKER);
    if !marker_path.exists() {
        return Ok(());
    }
    let marker: DataResetMarker = storage::read_json(&marker_path)?;
    let staging = storage::resolve_relative(root, &marker.staging)?;
    if !staging.exists() {
        let _ = storage::remove_path(&marker_path);
        return Ok(());
    }
    if marker.phase == "completed" {
        let _ = storage::remove_path(&staging);
        let _ = storage::remove_path(&marker_path);
        return Ok(());
    }

    // 阶段为 moving：数据库尚未清空，把已经搬走的目录放回原位。
    let mut conflicts = Vec::new();
    for directory in MANAGED_DIRECTORIES {
        let staged = staging.join(directory);
        if !staged.exists() {
            continue;
        }
        let target = root.join(directory);
        if target.exists() {
            conflicts.push(directory);
            continue;
        }
        storage::move_path(&staged, &target)?;
    }
    if conflicts.is_empty() {
        let _ = storage::remove_path(&staging);
    } else {
        // 极少见：暂存区与原位置同时存在。保留整份暂存内容并改名，绝不删除。
        let recovered = root.join(format!(".data-reset-recovered-{}", Uuid::new_v4()));
        storage::move_path(&staging, &recovered)?;
        if let Ok(connection) = pool.get() {
            let _ = connection.execute(
                "INSERT INTO notifications(id,title,body,category)\
                 VALUES(?1,'清空数据的回滚需要人工确认',?2,'system_error')",
                params![
                    Uuid::new_v4().to_string(),
                    format!(
                        "以下目录在暂存区与原位置同时存在，已把暂存内容保留在 {}：{}",
                        recovered.display(),
                        conflicts.join("、")
                    )
                ],
            );
        }
    }
    storage::remove_path(&marker_path)?;
    Ok(())
}

fn reset_database(pool: &DbPool) -> Result<(), String> {
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;

    // Child/standalone tables first. Projects and literature then cascade the remaining links.
    for table in [
        "project_zotero_items",
        "zotero_cache",
        "zotero_library_identity",
        "daily_focus_tasks",
        "task_dependencies",
        "experiment_files",
        "file_versions",
        "personal_file_versions",
        "competition_file_versions",
        "literature_tags",
        "literature_projects",
        "knowledge_card_tags",
        "mail_message_attachments",
        "mail_action_queue",
        "mail_sync_runs",
        "mail_messages",
        "mail_folders",
        "literature_annotations",
        "literature_bookmarks",
        "literature_reading_states",
        "mail_attachments",
        "knowledge_card_projects",
        "quick_capture_conversions",
        "paper_revisions",
        "paper_submissions",
        "paper_figures",
        "paper_chapters",
        "tasks",
        "experiments",
        "competition_files",
        "competition_file_folders",
        "project_competition_files",
        "project_competitions",
        "personal_files",
        "personal_file_folders",
        "managed_files",
        "project_stages",
        "achievements",
        "growth_events",
        "projects",
        "knowledge_cards",
        "mail_records",
        "mail_templates",
        "mail_accounts",
        "literature",
        "literature_folders",
        "tags",
        "caldav_events",
        "caldav_collections",
        "caldav_accounts",
        "calendar_events",
        "todos",
        "daily_reviews",
        "countdowns",
        "quick_captures",
        "notifications",
        "trash_items",
        "export_records",
        "operation_logs",
    ] {
        transaction
            .execute(&format!("DELETE FROM {}", quote_identifier(table)), [])
            .map_err(|error| format!("清空数据表 {table} 失败：{error}"))?;
    }

    transaction
        .execute("DELETE FROM global_search", [])
        .map_err(|error| format!("清空搜索索引失败：{error}"))?;
    transaction
        .execute("DELETE FROM global_search_v2", [])
        .map_err(|error| format!("清空全局搜索索引失败：{error}"))?;
    transaction
        .execute_batch("PRAGMA optimize;")
        .map_err(|error| error.to_string())?;
    transaction.commit().map_err(|error| error.to_string())
}

fn quote_identifier(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

fn rollback_directories(moved: &[(PathBuf, PathBuf)], root: &Path) -> Result<(), String> {
    let mut failures = Vec::new();
    for (source, target) in moved.iter().rev() {
        if !target.exists() {
            continue;
        }
        if source.exists() {
            if let Err(error) = storage::remove_path(source) {
                failures.push(format!("清理回滚目标 {} 失败：{error}", source.display()));
                continue;
            }
        }
        if let Err(error) = storage::move_path(target, source) {
            failures.push(format!(
                "恢复 {} 到 {} 失败：{error}",
                target.display(),
                source.display()
            ));
        }
    }
    let _ = crate::db::ensure_data_directories(root);
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("；"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::create_pool;

    #[test]
    fn reset_removes_zotero_metadata_links_and_calendar_selections() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let pool = create_pool(directory.path()).expect("database pool");
        let connection = pool.get().expect("connection");
        connection.execute_batch(
            "INSERT INTO projects(id,name,status,storage_name) VALUES('p','P','active','p');
             INSERT INTO zotero_cache VALUES(1,'server','[]','[]','2026-10-18');
             INSERT INTO zotero_library_identity VALUES(1,'library');
             INSERT INTO project_zotero_items(project_id,library_id,item_key) VALUES('p','library','AAAABBBB');
             INSERT INTO caldav_accounts(id,email,credential_target) VALUES('a','sample@qq.com','audit-only-target');
             INSERT INTO caldav_collections(account_id,calendar_url,display_name,enabled,is_present)
             VALUES('a','https://dav.qq.com/calendar/a/','Selected',1,1);"
        ).expect("seed newly added data");
        drop(connection);

        // Exercise the SQL against a temporary DB without touching Windows credentials.
        reset_database(&pool).expect("reset database");
        let connection = pool.get().expect("connection");
        for table in [
            "project_zotero_items",
            "zotero_cache",
            "zotero_library_identity",
            "caldav_collections",
            "caldav_accounts",
        ] {
            let count: i64 = connection
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .expect("remaining rows");
            assert_eq!(count, 0, "{table} must be empty after reset");
        }
        let version: i64 = connection
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .expect("schema version");
        assert_eq!(version, crate::db::LATEST_SCHEMA_VERSION);
    }

    #[test]
    fn reset_preserves_settings_and_backup_records() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path();
        let pool = create_pool(root).expect("database pool");
        let connection = pool.get().expect("connection");
        connection
            .execute(
                "INSERT INTO projects(id,name,status,storage_name) VALUES('p','P','active','p')",
                [],
            )
            .expect("project");
        connection
            .execute(
                "INSERT INTO backup_records(id,backup_kind,label,file_path,status) VALUES('b','manual','B','backup.zip','completed')",
                [],
            )
            .expect("backup record");
        drop(connection);

        delete_all_data(root, &pool).expect("reset data");
        let connection = pool.get().expect("connection");
        let projects: i64 = connection
            .query_row("SELECT COUNT(*) FROM projects", [], |row| row.get(0))
            .expect("project count");
        let settings: i64 = connection
            .query_row("SELECT COUNT(*) FROM app_settings", [], |row| row.get(0))
            .expect("settings count");
        let backups: i64 = connection
            .query_row("SELECT COUNT(*) FROM backup_records", [], |row| row.get(0))
            .expect("backup count");
        assert_eq!(projects, 0);
        assert!(settings > 0);
        assert_eq!(backups, 1);
    }

    #[test]
    fn recovery_rolls_back_a_half_moved_reset() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path();
        let pool = create_pool(root).expect("database pool");
        // 模拟"文件已搬入暂存区、数据库尚未清空"时崩溃。
        storage::remove_path(&root.join("projects")).expect("remove projects dir");
        let staging = root.join(".data-reset-test");
        fs::create_dir_all(staging.join("projects")).expect("create staging projects");
        fs::write(staging.join("projects").join("a.txt"), b"keep").expect("write staged file");
        storage::atomic_write_json(
            &root.join(DATA_RESET_MARKER),
            &serde_json::json!({ "staging": ".data-reset-test", "phase": "moving" }),
        )
        .expect("write marker");

        recover_pending(root, &pool).expect("recover pending reset");

        assert!(
            root.join("projects").join("a.txt").exists(),
            "未清空数据库时应把文件放回原位"
        );
        assert!(!staging.exists(), "回滚后暂存区应被清理");
        assert!(!root.join(DATA_RESET_MARKER).exists(), "标记应被清理");
    }

    #[test]
    fn recovery_finishes_a_completed_reset() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path();
        let pool = create_pool(root).expect("database pool");
        let staging = root.join(".data-reset-test");
        fs::create_dir_all(staging.join("projects")).expect("create staging projects");
        fs::write(staging.join("projects").join("a.txt"), b"stale").expect("write staged file");
        storage::atomic_write_json(
            &root.join(DATA_RESET_MARKER),
            &serde_json::json!({ "staging": ".data-reset-test", "phase": "completed" }),
        )
        .expect("write marker");

        recover_pending(root, &pool).expect("recover pending reset");

        assert!(
            !staging.exists(),
            "数据库已清空时应删除暂存区而不是把文件放回来"
        );
        assert!(!root.join("projects").join("a.txt").exists());
        assert!(!root.join(DATA_RESET_MARKER).exists());
    }
}
