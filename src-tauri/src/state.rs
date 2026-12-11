use crate::{
    commands::{competitions, files, knowledge, projects},
    config::{recommended_data_root, BootstrapConfig},
    db::{create_pool, database_path, DbPool},
    models::BootstrapState,
    services::{
        backup, data_reset, diagnostics, import_operation, independent_file_history,
        mail_action_worker, mail_sync, path_operation,
        pdf_document_session::PdfDocumentSessionCache, storage, task_control::TaskCoordinator,
        timezone, trash,
    },
};
use parking_lot::{Mutex, MutexGuard, RwLock};
use rusqlite::{params, OptionalExtension};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use tauri::{AppHandle, Manager};
use uuid::Uuid;

#[derive(Clone)]
pub struct AppState {
    inner: Arc<RwLock<AppContext>>,
    config_path: PathBuf,
    app_version: String,
    operation_lock: Arc<Mutex<()>>,
    task_coordinator: Arc<TaskCoordinator>,
    pdf_documents: Arc<PdfDocumentSessionCache>,
}

pub struct AppContext {
    pub configured: bool,
    pub data_root: PathBuf,
    pub pool: DbPool,
}

impl AppState {
    pub fn initialize(app: &AppHandle) -> Result<Self, String> {
        let config_dir = app
            .path()
            .app_config_dir()
            .map_err(|error| error.to_string())?;
        let config_path = config_dir.join("bootstrap.json");
        let config = BootstrapConfig::load(&config_path, recommended_data_root())?;
        backup::apply_pending_restore(&config.data_root)?;
        let pool = create_pool(&config.data_root)?;
        if let Err(error) = projects::repair_cached_project_progress(&pool) {
            record_startup_warning(&pool, "项目进度缓存修复失败", &error);
        }
        if let Err(error) = diagnostics::prune_operation_logs(&pool) {
            record_startup_warning(&pool, "运行日志清理失败", &error);
        }
        if let Err(error) = mail_sync::cleanup_stale_spool(&config.data_root) {
            record_startup_warning(&pool, "邮件同步临时目录清理失败", &error);
        }
        backup::recover_interrupted_records(&pool)?;
        // "清空全部数据"可能在搬文件与清空数据库之间被打断，这里按标记做回滚或收尾。
        if let Err(error) = data_reset::recover_pending(&config.data_root, &pool) {
            record_startup_warning(&pool, "未完成的清空数据操作处理失败", &error);
        }
        trash::recover_pending_operations(&config.data_root, &pool)?;
        import_operation::recover_pending(&config.data_root, &pool)?;
        independent_file_history::recover_pending(&config.data_root, &pool)?;
        path_operation::recover_pending(&config.data_root, &pool)?;
        files::recover_pending_operations(&config.data_root, &pool)?;
        if let Err(error) = competitions::migrate_legacy_attachments(&config.data_root, &pool) {
            record_startup_warning(&pool, "旧竞赛附件独立化迁移未完成", &error);
        }
        files::migrate_legacy_experiment_record_files(&config.data_root, &pool)?;
        files::reconcile_managed_file_categories(&config.data_root, &pool, None)?;
        knowledge::normalize_literature_paths(&config.data_root, &pool)?;
        if let Err(error) = trash::purge_expired(&config.data_root, &pool) {
            record_startup_warning(&pool, "回收站自动清理未完成", &error);
        }
        if let Err(error) = trash::ensure_notifications(&pool) {
            record_startup_warning(&pool, "回收站提醒更新失败", &error);
        }
        if let Err(error) = mail_action_worker::resume_pending(pool.clone()) {
            record_startup_warning(&pool, "邮件待同步状态恢复失败", &error);
        }
        Ok(Self {
            inner: Arc::new(RwLock::new(AppContext {
                configured: config.configured,
                data_root: config.data_root,
                pool,
            })),
            config_path,
            app_version: app.package_info().version.to_string(),
            operation_lock: Arc::new(Mutex::new(())),
            task_coordinator: TaskCoordinator::shared(),
            pdf_documents: PdfDocumentSessionCache::shared(),
        })
    }

    pub fn pool(&self) -> DbPool {
        self.inner.read().pool.clone()
    }

    pub fn data_root(&self) -> PathBuf {
        self.inner.read().data_root.clone()
    }

    pub fn workspace_snapshot(&self) -> (PathBuf, DbPool) {
        let inner = self.inner.read();
        (inner.data_root.clone(), inner.pool.clone())
    }

    pub fn operation_guard(&self) -> MutexGuard<'_, ()> {
        self.operation_lock.lock()
    }

    pub fn task_coordinator(&self) -> Arc<TaskCoordinator> {
        self.task_coordinator.clone()
    }

    pub fn pdf_documents(&self) -> Arc<PdfDocumentSessionCache> {
        self.pdf_documents.clone()
    }

    pub fn bootstrap(&self) -> BootstrapState {
        let inner = self.inner.read();
        BootstrapState {
            configured: inner.configured,
            data_root: inner.data_root.to_string_lossy().to_string(),
            database_path: database_path(&inner.data_root)
                .to_string_lossy()
                .to_string(),
            app_version: self.app_version.clone(),
        }
    }

    pub fn set_data_root(&self, root: PathBuf) -> Result<BootstrapState, String> {
        if self.inner.read().configured {
            return self.migrate_data_root(root);
        }
        let _operation = self.operation_guard();
        if self.inner.read().configured {
            drop(_operation);
            return self.migrate_data_root(root);
        }
        validate_data_root(&root)?;
        let pool = create_pool(&root)?;
        let config = BootstrapConfig {
            configured: true,
            data_root: root.clone(),
        };
        config.save(&self.config_path)?;
        {
            let mut inner = self.inner.write();
            inner.pool = pool;
            inner.data_root = root;
            inner.configured = true;
        }
        self.pdf_documents.clear();
        Ok(self.bootstrap())
    }

    pub fn migrate_data_root(&self, target: PathBuf) -> Result<BootstrapState, String> {
        let _operation = self.operation_guard();
        let (source, source_pool) = {
            let inner = self.inner.read();
            (inner.data_root.clone(), inner.pool.clone())
        };
        validate_data_root(&target)?;
        if source == target {
            return Ok(self.bootstrap());
        }
        if storage::is_same_or_nested(&source, &target)
            || storage::is_same_or_nested(&target, &source)
        {
            return Err("新旧数据目录不能互相包含".into());
        }
        storage::ensure_empty_directory(&target)?;

        let migration_marker = target.join(format!(".migration-{}.json", Uuid::new_v4()));
        storage::atomic_write_json(
            &migration_marker,
            &serde_json::json!({
                "source": source.to_string_lossy(),
                "target": target.to_string_lossy(),
                "startedAt": timezone::rfc3339()
            }),
        )?;

        let result = (|| -> Result<DbPool, String> {
            crate::db::ensure_data_directories(&target)?;
            let target_database = database_path(&target);
            {
                let connection = source_pool.get().map_err(|error| error.to_string())?;
                connection
                    .execute(
                        "VACUUM INTO ?1",
                        params![target_database.to_string_lossy().to_string()],
                    )
                    .map_err(|error| format!("迁移数据库失败：{error}"))?;
            }
            for directory in [
                "projects",
                "knowledge",
                "personal-files",
                "competition-files",
                "mail",
                "trash",
                "backups",
                "exports",
            ] {
                let source_directory = source.join(directory);
                let target_directory = target.join(directory);
                if source_directory.exists() {
                    storage::remove_path(&target_directory)?;
                    storage::copy_tree(&source_directory, &target_directory)?;
                }
            }
            let pool = create_pool(&target)?;
            competitions::migrate_legacy_attachments(&target, &pool)?;
            files::migrate_legacy_experiment_record_files(&target, &pool)?;
            files::reconcile_managed_file_categories(&target, &pool, None)?;
            rewrite_migrated_paths(&pool, &source, &target)?;
            knowledge::normalize_literature_paths(&target, &pool)?;
            validate_migrated_database(&pool)?;
            Ok(pool)
        })();

        let pool = match result {
            Ok(pool) => pool,
            Err(error) => {
                let _ = storage::remove_path(&target);
                let _ = fs::create_dir_all(&target);
                return Err(format!("数据目录迁移失败，原目录未改动：{error}"));
            }
        };

        let config = BootstrapConfig {
            configured: true,
            data_root: target.clone(),
        };
        if let Err(error) = config.save(&self.config_path) {
            drop(pool);
            let _ = storage::remove_path(&target);
            let _ = fs::create_dir_all(&target);
            return Err(format!(
                "数据目录切换配置失败，已清理新目录并继续使用原目录：{error}"
            ));
        }
        let _ = storage::remove_path(&migration_marker);
        {
            let mut inner = self.inner.write();
            inner.pool = pool;
            inner.data_root = target;
            inner.configured = true;
        }
        self.pdf_documents.clear();
        let migrated_pool = self.pool();
        if let Err(error) = mail_action_worker::resume_pending(migrated_pool.clone()) {
            record_startup_warning(&migrated_pool, "邮件待同步状态恢复失败", &error);
        }
        Ok(self.bootstrap())
    }
}

fn rewrite_migrated_paths(pool: &DbPool, source: &Path, target: &Path) -> Result<(), String> {
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let backup_location: Option<String> = connection
        .query_row(
            "SELECT value FROM app_settings WHERE key='backup_location'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    if let Some(location) = backup_location {
        if let Some(migrated) = rebase_migrated_path(Path::new(&location), source, target) {
            connection
                .execute(
                    "UPDATE app_settings SET value=?1,updated_at=datetime('now')\
                     WHERE key='backup_location'",
                    params![migrated.to_string_lossy()],
                )
                .map_err(|error| error.to_string())?;
        }
    }

    let mut statement = connection
        .prepare("SELECT id,file_path FROM backup_records")
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|error| error.to_string())?;
    let records = rows
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    drop(statement);
    // Rewrite every record in one transaction so a crash cannot leave backup
    // paths half-migrated between the old and new data roots.
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    for (id, path) in records {
        if let Some(migrated) = rebase_migrated_path(Path::new(&path), source, target) {
            transaction
                .execute(
                    "UPDATE backup_records SET file_path=?2 WHERE id=?1",
                    params![id, migrated.to_string_lossy()],
                )
                .map_err(|error| error.to_string())?;
        }
    }
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(())
}

fn rebase_migrated_path(path: &Path, source: &Path, target: &Path) -> Option<PathBuf> {
    path.strip_prefix(source)
        .ok()
        .map(|relative| target.join(relative))
}

fn validate_data_root(path: &Path) -> Result<(), String> {
    if path.as_os_str().is_empty() {
        return Err("数据目录不能为空".into());
    }
    if !path.is_absolute() {
        return Err("数据目录必须使用绝对路径".into());
    }
    fs::create_dir_all(path).map_err(|error| format!("无法创建数据目录：{error}"))?;
    let probe = path.join(format!(".g-research-write-test-{}", Uuid::new_v4()));
    fs::write(&probe, b"ok").map_err(|error| format!("数据目录不可写：{error}"))?;
    fs::remove_file(probe).map_err(|error| error.to_string())?;
    Ok(())
}

fn validate_migrated_database(pool: &DbPool) -> Result<(), String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    let integrity: String = connection
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .map_err(|error| error.to_string())?;
    if integrity != "ok" {
        return Err(format!("迁移后的数据库完整性检查失败：{integrity}"));
    }
    let mut statement = connection
        .prepare("PRAGMA foreign_key_check")
        .map_err(|error| error.to_string())?;
    let mut rows = statement.query([]).map_err(|error| error.to_string())?;
    if rows.next().map_err(|error| error.to_string())?.is_some() {
        return Err("迁移后的数据库存在无效外键关系".into());
    }
    Ok(())
}

fn record_startup_warning(pool: &DbPool, title: &str, body: &str) {
    if let Ok(connection) = pool.get() {
        let _ = connection.execute(
            "INSERT INTO notifications(id,title,body,category)\
             VALUES(?1,?2,?3,'system_error')",
            params![Uuid::new_v4().to_string(), title, body],
        );
    }
}
