use crate::{
    db::DbPool,
    services::{diagnostics, storage},
};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportEntityKind {
    PersonalFile,
    PersonalFolder,
    CompetitionFile,
    CompetitionFolder,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPlannedEntity {
    pub entity_kind: ImportEntityKind,
    pub entity_id: String,
    pub relative_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportOperationJournal {
    pub operation_id: String,
    #[serde(default)]
    pub committed: bool,
    pub entities: Vec<ImportPlannedEntity>,
}

pub fn begin(root: &Path) -> Result<ImportOperationJournal, String> {
    let journal = ImportOperationJournal {
        operation_id: Uuid::new_v4().to_string(),
        committed: false,
        entities: Vec::new(),
    };
    write(root, &journal)?;
    Ok(journal)
}

pub fn plan(
    root: &Path,
    journal: &mut ImportOperationJournal,
    entity_kind: ImportEntityKind,
    entity_id: &str,
    target: &Path,
) -> Result<(), String> {
    if target.exists() {
        return Err(format!("导入目标已经存在：{}", target.display()));
    }
    journal.entities.push(ImportPlannedEntity {
        entity_kind,
        entity_id: entity_id.to_string(),
        relative_path: storage::relative_string(root, target)?,
    });
    write(root, journal)
}

pub fn mark_committed(root: &Path, journal: &mut ImportOperationJournal) -> Result<(), String> {
    journal.committed = true;
    write(root, journal)
}

pub fn finalize(root: &Path, journal: &ImportOperationJournal) -> Result<(), String> {
    remove(root, &journal.operation_id)
}

pub fn rollback(
    root: &Path,
    pool: &DbPool,
    journal: &ImportOperationJournal,
) -> Result<(), String> {
    remove_database_entities(pool, journal)?;
    remove_physical_entities(root, journal)?;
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
        let journal: ImportOperationJournal = match storage::read_json(&path) {
            Ok(journal) => journal,
            Err(error) => {
                diagnostics::record_log(
                    pool,
                    "error",
                    "import_operation",
                    "导入操作日志无法读取",
                    serde_json::json!({"journal": path.to_string_lossy(), "error": error}),
                );
                continue;
            }
        };

        let result = if journal.committed {
            finalize(root, &journal)
        } else {
            rollback(root, pool, &journal)
        };
        match result {
            Ok(()) => recovered += 1,
            Err(error) => diagnostics::record_log(
                pool,
                "error",
                "import_operation",
                if journal.committed {
                    "已提交导入的操作日志清理失败"
                } else {
                    "未完成导入自动回滚失败"
                },
                serde_json::json!({
                    "operationId": journal.operation_id.as_str(),
                    "error": error,
                }),
            ),
        }
    }
    Ok(recovered)
}

fn remove_database_entities(pool: &DbPool, journal: &ImportOperationJournal) -> Result<(), String> {
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;

    for entity in journal.entities.iter().rev() {
        let sql = match entity.entity_kind {
            ImportEntityKind::PersonalFile => "DELETE FROM personal_files WHERE id=?1",
            ImportEntityKind::PersonalFolder => "DELETE FROM personal_file_folders WHERE id=?1",
            ImportEntityKind::CompetitionFile => "DELETE FROM competition_files WHERE id=?1",
            ImportEntityKind::CompetitionFolder => {
                "DELETE FROM competition_file_folders WHERE id=?1"
            }
        };
        transaction
            .execute(sql, params![&entity.entity_id])
            .map_err(|error| error.to_string())?;
    }

    transaction.commit().map_err(|error| error.to_string())
}

fn remove_physical_entities(root: &Path, journal: &ImportOperationJournal) -> Result<(), String> {
    for entity in journal.entities.iter().rev() {
        let path = storage::resolve_relative(root, &entity.relative_path)?;
        storage::remove_path(&path)?;
    }
    Ok(())
}

fn write(root: &Path, journal: &ImportOperationJournal) -> Result<(), String> {
    storage::atomic_write_json(&journal_path(root, &journal.operation_id), journal)
}

fn remove(root: &Path, operation_id: &str) -> Result<(), String> {
    storage::remove_path(&journal_path(root, operation_id))
}

fn journal_path(root: &Path, operation_id: &str) -> std::path::PathBuf {
    journal_directory(root).join(format!("{operation_id}.json"))
}

fn journal_directory(root: &Path) -> std::path::PathBuf {
    root.join("cache").join("import-operations")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::create_pool;

    #[test]
    fn pending_import_is_removed_during_startup_recovery() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path();
        let pool = create_pool(root).expect("database pool");
        let target = root.join("personal-files").join("pending.txt");
        fs::create_dir_all(target.parent().expect("target parent")).expect("create target parent");

        let mut journal = begin(root).expect("begin import journal");
        plan(
            root,
            &mut journal,
            ImportEntityKind::PersonalFile,
            "pending-file",
            &target,
        )
        .expect("plan import");
        fs::write(&target, b"pending").expect("write pending file");

        assert_eq!(recover_pending(root, &pool).expect("recover pending"), 1);
        assert!(!target.exists());
        assert!(!journal_path(root, &journal.operation_id).exists());
    }

    #[test]
    fn committed_import_survives_startup_journal_cleanup() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path();
        let pool = create_pool(root).expect("database pool");
        let target = root.join("personal-files").join("committed.txt");
        fs::create_dir_all(target.parent().expect("target parent")).expect("create target parent");

        let mut journal = begin(root).expect("begin import journal");
        plan(
            root,
            &mut journal,
            ImportEntityKind::PersonalFile,
            "committed-file",
            &target,
        )
        .expect("plan import");
        fs::write(&target, b"committed").expect("write committed file");
        mark_committed(root, &mut journal).expect("mark committed");

        assert_eq!(recover_pending(root, &pool).expect("recover committed"), 1);
        assert!(target.is_file());
        assert!(!journal_path(root, &journal.operation_id).exists());
    }
}
