use crate::error::{err, AppResult};
use r2d2::Pool;
use r2d2_sqlite::SqliteConnectionManager;
use rusqlite::Connection;
use std::{
    fs,
    path::{Path, PathBuf},
};

pub type DbPool = Pool<SqliteConnectionManager>;

/// Current application schema version, shared by runtime health checks and release tools.
pub const LATEST_SCHEMA_VERSION: i64 = 40;

const MIGRATION_001: &str = include_str!("../../migrations/001_initial.sql");
const MIGRATION_002: &str = include_str!("../../migrations/002_search_trigram.sql");
const MIGRATION_003: &str = include_str!("../../migrations/003_data_safety.sql");
const MIGRATION_004: &str = include_str!("../../migrations/004_core_workflow.sql");
const MIGRATION_005: &str = include_str!("../../migrations/005_literature_metadata.sql");
const MIGRATION_006: &str = include_str!("../../migrations/006_literature_folders.sql");
const MIGRATION_007: &str = include_str!("../../migrations/007_literature_authors.sql");
const MIGRATION_008: &str = include_str!("../../migrations/008_quick_capture_inbox.sql");
const MIGRATION_009: &str = include_str!("../../migrations/009_unified_todo_list.sql");
const MIGRATION_010: &str =
    include_str!("../../migrations/010_physical_storage_and_capture_conversions.sql");
const MIGRATION_011: &str = include_str!("../../migrations/011_stage_bcd_completion.sql");
const MIGRATION_012: &str = include_str!("../../migrations/012_mail_manager.sql");
const MIGRATION_013: &str = include_str!("../../migrations/013_mail_receive_foundation.sql");
const MIGRATION_014: &str = include_str!("../../migrations/014_mail_sync_runtime.sql");
const MIGRATION_015: &str = include_str!("../../migrations/015_pdf_reader.sql");
const MIGRATION_016: &str = include_str!("../../migrations/016_project_file_folders.sql");
const MIGRATION_017: &str = include_str!("../../migrations/017_ep_file_list_index.sql");
const MIGRATION_018: &str = include_str!("../../migrations/018_ep_file_observation.sql");
const MIGRATION_019: &str = include_str!("../../migrations/019_ep_pdf_cache.sql");
const MIGRATION_020: &str = include_str!("../../migrations/020_ep_file_name_order.sql");
const MIGRATION_021: &str = include_str!("../../migrations/021_project_competitions.sql");
const MIGRATION_022: &str =
    include_str!("../../migrations/022_dynamic_project_file_categories.sql");
const MIGRATION_023: &str = include_str!("../../migrations/023_personal_files.sql");
const MIGRATION_024: &str = include_str!("../../migrations/024_independent_competition_files.sql");
const MIGRATION_025: &str = include_str!("../../migrations/025_independent_file_versions.sql");
const MIGRATION_026: &str = include_str!("../../migrations/026_query_plan_indexes.sql");
const MIGRATION_027: &str = include_str!("../../migrations/027_global_search_v2.sql");
const MIGRATION_028: &str = include_str!("../../migrations/028_pdf_annotation_bookmark_state.sql");
const MIGRATION_029: &str = include_str!("../../migrations/029_mail_attachment_personal_files.sql");
const MIGRATION_030: &str = include_str!("../../migrations/030_mail_compose_smtp.sql");
const MIGRATION_031: &str = include_str!("../../migrations/031_mail_compose_rich_text.sql");
const MIGRATION_032: &str = include_str!("../../migrations/032_mail_persistent_action_queue.sql");
const MIGRATION_033: &str = include_str!("../../migrations/033_mail_search_advanced.sql");
const MIGRATION_034: &str = include_str!("../../migrations/034_qq_calendar.sql");
const MIGRATION_035: &str = include_str!("../../migrations/035_qq_calendar_collections.sql");
const MIGRATION_036: &str = include_str!("../../migrations/036_qq_calendar_writes.sql");
const MIGRATION_037: &str = include_str!("../../migrations/037_zotero_cache.sql");
const MIGRATION_038: &str = include_str!("../../migrations/038_project_zotero_links.sql");
const MIGRATION_039: &str = include_str!("../../migrations/039_qq_todo_mirror.sql");
const MIGRATION_040: &str = include_str!("../../migrations/040_qq_todo_write_confirmation.sql");

pub fn ensure_data_directories(root: &Path) -> AppResult<()> {
    let directories = [
        "database",
        "projects",
        "knowledge/literature",
        "knowledge/attachments",
        "mail/attachments",
        "mail/raw",
        "mail/drafts",
        "backups",
        "exports",
        "trash",
        "cache",
        "personal-files",
        "competition-files",
    ];
    fs::create_dir_all(root).map_err(err)?;
    for relative in directories {
        fs::create_dir_all(root.join(relative)).map_err(err)?;
    }
    Ok(())
}

pub fn database_path(root: &Path) -> PathBuf {
    root.join("database").join("g_research_cockpit.db")
}

pub fn create_pool(root: &Path) -> AppResult<DbPool> {
    ensure_data_directories(root)?;
    let path = database_path(root);
    let manager = SqliteConnectionManager::file(&path).with_init(initialize_connection);
    let pool = Pool::builder()
        .max_size(8)
        .min_idle(Some(1))
        .connection_timeout(std::time::Duration::from_secs(5))
        .build(manager)
        .map_err(err)?;
    {
        let mut connection = pool.get().map_err(err)?;
        run_migrations(&mut connection)?;
    }
    Ok(pool)
}

fn initialize_connection(connection: &mut Connection) -> rusqlite::Result<()> {
    connection.execute_batch(
        "PRAGMA foreign_keys = ON;\n\
         PRAGMA journal_mode = WAL;\n\
         PRAGMA synchronous = NORMAL;\n\
         PRAGMA temp_store = MEMORY;\n\
         PRAGMA cache_size = -20000;\n\
         PRAGMA mmap_size = 268435456;\n\
         PRAGMA busy_timeout = 5000;",
    )
}

fn migration_table_exists(connection: &Connection) -> AppResult<bool> {
    let count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='schema_migrations'",
            [],
            |row| row.get(0),
        )
        .map_err(err)?;
    Ok(count > 0)
}

fn migration_applied(connection: &Connection, version: i64) -> AppResult<bool> {
    let count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM schema_migrations WHERE version=?1",
            [version],
            |row| row.get(0),
        )
        .map_err(err)?;
    Ok(count > 0)
}

fn run_migration_tx(connection: &mut Connection, sql: &str) -> AppResult<()> {
    let transaction = connection.transaction().map_err(err)?;
    transaction.execute_batch(sql).map_err(err)?;
    transaction.commit().map_err(err)?;
    Ok(())
}

fn run_migrations(connection: &mut Connection) -> AppResult<()> {
    if !migration_table_exists(connection)? {
        run_migration_tx(connection, MIGRATION_001)?;
    } else if !migration_applied(connection, 1)? {
        return Err(
            "数据库迁移记录缺少初始版本 1。为避免覆盖现有数据，应用已停止自动迁移。请先备份数据库后再修复。"
                .to_string(),
        );
    }

    // 只允许向前迁移：如果这份数据库来自更新版本的应用，继续运行会让旧代码
    // 在已变更的表结构上读写，出问题时往往已经写坏了数据。
    let current_version: i64 = connection
        .query_row(
            "SELECT COALESCE(MAX(version),0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )
        .map_err(err)?;
    if current_version > LATEST_SCHEMA_VERSION {
        return Err(format!(
            "这份数据由更新版本的 G Research Cockpit 创建（schema {current_version}，当前应用仅支持到 {LATEST_SCHEMA_VERSION}）。请升级应用后再打开，以免损坏数据。"
        ));
    }

    let has_search_v2: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM schema_migrations WHERE version=2",
            [],
            |row| row.get(0),
        )
        .map_err(err)?;
    if has_search_v2 == 0 {
        run_migration_tx(connection, MIGRATION_002)?;
    }
    let has_data_safety_v3: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM schema_migrations WHERE version=3",
            [],
            |row| row.get(0),
        )
        .map_err(err)?;
    if has_data_safety_v3 == 0 {
        run_migration_tx(connection, MIGRATION_003)?;
    }
    let has_core_workflow_v4: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM schema_migrations WHERE version=4",
            [],
            |row| row.get(0),
        )
        .map_err(err)?;
    if has_core_workflow_v4 == 0 {
        run_migration_tx(connection, MIGRATION_004)?;
    }
    let has_literature_metadata_v5: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM schema_migrations WHERE version=5",
            [],
            |row| row.get(0),
        )
        .map_err(err)?;
    if has_literature_metadata_v5 == 0 {
        run_migration_tx(connection, MIGRATION_005)?;
    }
    let has_literature_folders_v6: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM schema_migrations WHERE version=6",
            [],
            |row| row.get(0),
        )
        .map_err(err)?;
    if has_literature_folders_v6 == 0 {
        run_migration_tx(connection, MIGRATION_006)?;
    }
    let has_literature_authors_v7: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM schema_migrations WHERE version=7",
            [],
            |row| row.get(0),
        )
        .map_err(err)?;
    if has_literature_authors_v7 == 0 {
        run_migration_tx(connection, MIGRATION_007)?;
    }
    let has_quick_capture_inbox_v8: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM schema_migrations WHERE version=8",
            [],
            |row| row.get(0),
        )
        .map_err(err)?;
    if has_quick_capture_inbox_v8 == 0 {
        connection.execute_batch(MIGRATION_008).map_err(err)?;
    }
    let has_unified_todo_v9: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM schema_migrations WHERE version=9",
            [],
            |row| row.get(0),
        )
        .map_err(err)?;
    if has_unified_todo_v9 == 0 {
        connection.execute_batch(MIGRATION_009).map_err(err)?;
    }
    let has_physical_storage_v10: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM schema_migrations WHERE version=10",
            [],
            |row| row.get(0),
        )
        .map_err(err)?;
    if has_physical_storage_v10 == 0 {
        connection.execute_batch(MIGRATION_010).map_err(err)?;
    }
    let has_stage_bcd_v11: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM schema_migrations WHERE version=11",
            [],
            |row| row.get(0),
        )
        .map_err(err)?;
    if has_stage_bcd_v11 == 0 {
        connection.execute_batch(MIGRATION_011).map_err(err)?;
    }
    let has_mail_manager_v12: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM schema_migrations WHERE version=12",
            [],
            |row| row.get(0),
        )
        .map_err(err)?;
    if has_mail_manager_v12 == 0 {
        connection.execute_batch(MIGRATION_012).map_err(err)?;
    }
    let has_mail_receive_v13: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM schema_migrations WHERE version=13",
            [],
            |row| row.get(0),
        )
        .map_err(err)?;
    if has_mail_receive_v13 == 0 {
        connection.execute_batch(MIGRATION_013).map_err(err)?;
    }
    let has_mail_sync_v14: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM schema_migrations WHERE version=14",
            [],
            |row| row.get(0),
        )
        .map_err(err)?;
    if has_mail_sync_v14 == 0 {
        connection.execute_batch(MIGRATION_014).map_err(err)?;
    }
    let has_pdf_reader_v15: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM schema_migrations WHERE version=15",
            [],
            |row| row.get(0),
        )
        .map_err(err)?;
    if has_pdf_reader_v15 == 0 {
        connection.execute_batch(MIGRATION_015).map_err(err)?;
    }
    let has_project_file_folders_v16: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM schema_migrations WHERE version=16",
            [],
            |row| row.get(0),
        )
        .map_err(err)?;
    if has_project_file_folders_v16 == 0 {
        run_migration_tx(connection, MIGRATION_016)?;
    }
    for (version, migration) in [
        (17, MIGRATION_017),
        (18, MIGRATION_018),
        (19, MIGRATION_019),
        (20, MIGRATION_020),
        (21, MIGRATION_021),
        (22, MIGRATION_022),
        (23, MIGRATION_023),
        (24, MIGRATION_024),
        (25, MIGRATION_025),
        (26, MIGRATION_026),
        (27, MIGRATION_027),
        (28, MIGRATION_028),
        (29, MIGRATION_029),
        (30, MIGRATION_030),
        (31, MIGRATION_031),
        (32, MIGRATION_032),
        (33, MIGRATION_033),
        (34, MIGRATION_034),
        (35, MIGRATION_035),
        (36, MIGRATION_036),
        (37, MIGRATION_037),
        (38, MIGRATION_038),
        (39, MIGRATION_039),
        (40, MIGRATION_040),
    ] {
        if !migration_applied(connection, version)? {
            if version == 24 {
                connection.execute_batch(migration).map_err(err)?;
            } else {
                let transaction = connection.transaction().map_err(err)?;
                transaction.execute_batch(migration).map_err(err)?;
                transaction.commit().map_err(err)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applies_all_migrations() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let pool = create_pool(directory.path()).expect("database pool");
        let connection = pool.get().expect("database connection");
        let version: i64 = connection
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .expect("migration version");
        let competition_projects: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='project_competitions'",
                [],
                |row| row.get(0),
            )
            .expect("project competitions table");
        let competition_files: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='project_competition_files'",
                [],
                |row| row.get(0),
            )
            .expect("project competition files table");
        let independent_competition_files: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='competition_files'",
                [],
                |row| row.get(0),
            )
            .expect("independent competition files table");
        let competition_folders: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='competition_file_folders'",
                [],
                |row| row.get(0),
            )
            .expect("competition file folders table");
        let backup_records: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='backup_records'",
                [],
                |row| row.get(0),
            )
            .expect("backup records table");
        let experiment_files: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='experiment_files'",
                [],
                |row| row.get(0),
            )
            .expect("experiment files table");
        let literature_columns: Vec<String> = connection
            .prepare("PRAGMA table_info(literature)")
            .expect("literature columns")
            .query_map([], |row| row.get(1))
            .expect("literature column rows")
            .collect::<Result<Vec<_>, _>>()
            .expect("literature column collection");
        let literature_folders: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='literature_folders'",
                [],
                |row| row.get(0),
            )
            .expect("literature folders table");
        let mail_records: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='mail_records'",
                [],
                |row| row.get(0),
            )
            .expect("mail records table");
        let mail_templates: i64 = connection
            .query_row("SELECT COUNT(*) FROM mail_templates", [], |row| row.get(0))
            .expect("mail templates");
        let mail_accounts: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='mail_accounts'",
                [],
                |row| row.get(0),
            )
            .expect("mail accounts table");
        let mail_messages: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='mail_messages'",
                [],
                |row| row.get(0),
            )
            .expect("mail messages table");
        let mail_attachment_columns: Vec<String> = connection
            .prepare("PRAGMA table_info(mail_message_attachments)")
            .expect("mail attachment columns")
            .query_map([], |row| row.get(1))
            .expect("mail attachment column rows")
            .collect::<Result<Vec<_>, _>>()
            .expect("mail attachment column collection");
        let project_file_folders: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='project_file_folders'",
                [],
                |row| row.get(0),
            )
            .expect("project file folders table");
        let annotation_columns: Vec<String> = connection
            .prepare("PRAGMA table_info(literature_annotations)")
            .expect("annotation columns")
            .query_map([], |row| row.get(1))
            .expect("annotation column rows")
            .collect::<Result<Vec<_>, _>>()
            .expect("annotation column collection");
        assert_eq!(version, LATEST_SCHEMA_VERSION);
        assert!(literature_columns.contains(&"doi".to_string()));
        assert!(literature_columns.contains(&"recognition_metadata".to_string()));
        assert!(literature_columns.contains(&"folder_id".to_string()));
        assert!(literature_columns.contains(&"author_details".to_string()));
        let quick_capture_columns: Vec<String> = connection
            .prepare("PRAGMA table_info(quick_captures)")
            .expect("quick capture columns")
            .query_map([], |row| row.get(1))
            .expect("quick capture column rows")
            .collect::<Result<Vec<_>, _>>()
            .expect("quick capture column collection");
        assert!(quick_capture_columns.contains(&"updated_at".to_string()));
        assert!(quick_capture_columns.contains(&"processed_at".to_string()));
        let todo_columns: Vec<String> = connection
            .prepare("PRAGMA table_info(todos)")
            .expect("todo columns")
            .query_map([], |row| row.get(1))
            .expect("todo column rows")
            .collect::<Result<Vec<_>, _>>()
            .expect("todo column collection");
        assert!(!todo_columns.contains(&"source".to_string()));
        assert!(!todo_columns.contains(&"plan_date".to_string()));
        assert!(todo_columns.contains(&"updated_at".to_string()));
        let project_columns: Vec<String> = connection
            .prepare("PRAGMA table_info(projects)")
            .expect("project columns")
            .query_map([], |row| row.get(1))
            .expect("project column rows")
            .collect::<Result<Vec<_>, _>>()
            .expect("project column collection");
        let folder_columns: Vec<String> = connection
            .prepare("PRAGMA table_info(literature_folders)")
            .expect("folder columns")
            .query_map([], |row| row.get(1))
            .expect("folder column rows")
            .collect::<Result<Vec<_>, _>>()
            .expect("folder column collection");
        assert!(project_columns.contains(&"storage_name".to_string()));
        assert!(folder_columns.contains(&"storage_name".to_string()));
        assert!(annotation_columns.contains(&"bookmarked".to_string()));
        assert!(mail_attachment_columns.contains(&"personal_file_id".to_string()));
        let mail_account_columns: Vec<String> = connection
            .prepare("PRAGMA table_info(mail_accounts)")
            .expect("mail account columns")
            .query_map([], |row| row.get(1))
            .expect("mail account column rows")
            .collect::<Result<Vec<_>, _>>()
            .expect("mail account column collection");
        assert!(mail_account_columns.contains(&"smtp_host".to_string()));
        assert!(mail_account_columns.contains(&"smtp_port".to_string()));
        let compose_drafts: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='mail_compose_drafts'",
                [],
                |row| row.get(0),
            )
            .expect("mail compose drafts table");
        assert_eq!(compose_drafts, 1);
        assert_eq!(literature_folders, 1);
        assert_eq!(mail_records, 1);
        assert_eq!(mail_templates, 3);
        assert_eq!(mail_accounts, 1);
        assert_eq!(mail_messages, 1);
        assert_eq!(project_file_folders, 1);
        assert_eq!(competition_projects, 1);
        assert_eq!(competition_files, 1);
        assert_eq!(independent_competition_files, 1);
        assert_eq!(competition_folders, 1);
        assert_eq!(backup_records, 1);
        assert_eq!(experiment_files, 1);
    }

    #[test]
    fn reopens_database_after_unified_todo_migration() {
        let directory = tempfile::tempdir().expect("temporary directory");
        {
            let pool = create_pool(directory.path()).expect("initial database pool");
            let connection = pool.get().expect("initial database connection");
            connection
                .execute(
                    "INSERT INTO todos(id,title,pinned,completed) VALUES(?1,?2,1,0)",
                    ["todo-reopen", "验证数据库重启"],
                )
                .expect("insert todo");
        }

        let reopened_pool = create_pool(directory.path()).expect("reopened database pool");
        let connection = reopened_pool.get().expect("reopened database connection");
        let count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM todos WHERE id='todo-reopen'",
                [],
                |row| row.get(0),
            )
            .expect("preserved todo");
        let todo_columns: Vec<String> = connection
            .prepare("PRAGMA table_info(todos)")
            .expect("todo columns")
            .query_map([], |row| row.get(1))
            .expect("todo column rows")
            .collect::<Result<Vec<_>, _>>()
            .expect("todo column collection");

        assert_eq!(count, 1);
        assert!(!todo_columns.contains(&"source".to_string()));
        assert!(!todo_columns.contains(&"plan_date".to_string()));
        assert!(todo_columns.contains(&"updated_at".to_string()));
    }
}
