use crate::{
    db::DbPool,
    services::{
        independent_file_history::{self, IndependentFileKind},
        storage, workspace,
    },
};
use chrono::{Duration, Utc};
use rusqlite::{params, params_from_iter, types::Value as SqlValue, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::{collections::HashSet, fs, path::Path};
use uuid::Uuid;

const SNAPSHOT_VERSION: i64 = 2;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TrashMoveJournal {
    operation_id: String,
    direction: String,
    trash_id: String,
    project_id: String,
    file_ids: Vec<String>,
    #[serde(default)]
    project_relative: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManagedFileTrashJournal {
    operation_id: String,
    direction: String,
    trash_id: String,
    file_id: String,
    original_relative: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LiteratureTrashJournal {
    operation_id: String,
    direction: String,
    trash_id: String,
    literature_id: String,
    original_relative: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResourceTrashMove {
    original_relative: String,
    trash_relative: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResourceTrashJournal {
    operation_id: String,
    direction: String,
    trash_id: String,
    entity_type: String,
    entity_id: String,
    original_relative: String,
    trash_relative: String,
    #[serde(default)]
    related_moves: Vec<ResourceTrashMove>,
}

pub fn delete_project(root: &Path, pool: &DbPool, project_id: &str) -> Result<(), String> {
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let snapshot = build_project_snapshot(&connection, project_id)?;
    let title = snapshot["title"].as_str().unwrap_or("科研项目").to_string();
    let file_ids = snapshot["fileIds"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|value| value.as_str().map(ToOwned::to_owned))
        .collect::<Vec<_>>();
    let project_relative = snapshot["projectStorageRelative"]
        .as_str()
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("projects/{project_id}"));
    let trash_id = Uuid::new_v4().to_string();
    let storage_relative = format!("trash/projects/{trash_id}");
    let mut payload = snapshot;
    payload["storageRelative"] = Value::String(storage_relative.clone());

    let journal = TrashMoveJournal {
        operation_id: Uuid::new_v4().to_string(),
        direction: "delete".into(),
        trash_id: trash_id.clone(),
        project_id: project_id.to_string(),
        file_ids: file_ids.clone(),
        project_relative: Some(project_relative.clone()),
    };
    let journal_path = journal_path(root, &journal.operation_id);
    storage::atomic_write_json(&journal_path, &journal)?;

    if let Err(error) = move_project_to_trash(root, &project_relative, &trash_id, &file_ids) {
        return Err(rollback_delete_move(root, &journal, error));
    }

    let transaction = match connection.transaction() {
        Ok(transaction) => transaction,
        Err(error) => {
            return Err(rollback_delete_move(
                root,
                &journal,
                format!("创建项目删除事务失败：{error}"),
            ));
        }
    };
    let purge_at = (Utc::now() + Duration::days(10))
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    let database_result = (|| -> Result<(), String> {
        transaction
            .execute(
                "INSERT INTO trash_items(\
                   id,entity_type,entity_id,title,original_location,payload_json,purge_at\
                 ) VALUES(?1,'project',?2,?3,'科研项目',?4,?5)",
                params![trash_id, project_id, title, payload.to_string(), purge_at],
            )
            .map_err(|error| error.to_string())?;
        let deleted = transaction
            .execute("DELETE FROM projects WHERE id=?1", params![project_id])
            .map_err(|error| error.to_string())?;
        if deleted != 1 {
            return Err("项目不存在或已被删除".into());
        }
        transaction.commit().map_err(|error| error.to_string())?;
        Ok(())
    })();

    if let Err(error) = database_result {
        return Err(rollback_delete_move(root, &journal, error));
    }

    storage::remove_path(&journal_path)?;
    Ok(())
}

pub fn delete_managed_file(root: &Path, pool: &DbPool, file_id: &str) -> Result<(), String> {
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let managed_file = query_rows(
        &connection,
        "SELECT * FROM managed_files WHERE id=?1",
        file_id,
    )?
    .into_iter()
    .next()
    .ok_or_else(|| "文件不存在或已被删除".to_string())?;
    let project_id = managed_file["project_id"]
        .as_str()
        .ok_or_else(|| "受管文件项目标识损坏".to_string())?
        .to_string();
    let title = managed_file["display_name"]
        .as_str()
        .unwrap_or("项目文件")
        .to_string();
    let original_relative = managed_file["relative_path"]
        .as_str()
        .ok_or_else(|| "受管文件路径损坏".to_string())?
        .to_string();
    let category_snapshot = if let Some(category) = managed_file["category"]
        .as_str()
        .filter(|category| *category != "literature")
    {
        query_rows_with_two_params(
            &connection,
            "SELECT * FROM project_file_categories WHERE project_id=?1 AND category_key=?2",
            &project_id,
            category,
        )?
        .pop()
    } else {
        None
    };
    let versions = query_rows(
        &connection,
        "SELECT * FROM file_versions WHERE file_id=?1 ORDER BY version_no",
        file_id,
    )?;
    let experiment_files = query_rows(
        &connection,
        "SELECT * FROM experiment_files WHERE managed_file_id=?1",
        file_id,
    )?;
    let competition_files = query_rows(
        &connection,
        "SELECT * FROM project_competition_files WHERE managed_file_id=?1",
        file_id,
    )?;
    let trash_id = Uuid::new_v4().to_string();
    let storage_relative = format!("trash/files/{trash_id}");
    let payload = json!({
        "version": 1,
        "fileId": file_id,
        "projectId": project_id.clone(),
        "title": title.clone(),
        "originalRelative": original_relative.clone(),
        "storageRelative": storage_relative,
        "managedFile": managed_file,
        "categorySnapshot": category_snapshot,
        "fileVersions": versions,
        "experimentFiles": experiment_files,
        "competitionFiles": competition_files,
    });

    let journal = ManagedFileTrashJournal {
        operation_id: Uuid::new_v4().to_string(),
        direction: "delete".into(),
        trash_id: trash_id.clone(),
        file_id: file_id.to_string(),
        original_relative: original_relative.clone(),
    };
    let journal_path = file_journal_path(root, &journal.operation_id);
    storage::atomic_write_json(&journal_path, &journal)?;
    if let Err(error) = move_managed_file_to_trash(root, &original_relative, file_id, &trash_id) {
        return Err(rollback_file_delete_move(root, &journal, error));
    }

    let transaction = match connection.transaction() {
        Ok(transaction) => transaction,
        Err(error) => {
            return Err(rollback_file_delete_move(
                root,
                &journal,
                format!("创建文件删除事务失败：{error}"),
            ));
        }
    };
    let purge_at = (Utc::now() + Duration::days(10))
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    let database_result = (|| -> Result<(), String> {
        transaction
            .execute(
                "INSERT INTO trash_items(\
                   id,entity_type,entity_id,title,original_location,payload_json,purge_at\
                 ) VALUES(?1,'managed_file',?2,?3,?4,?5,?6)",
                params![
                    trash_id,
                    file_id,
                    title,
                    original_relative,
                    payload.to_string(),
                    purge_at
                ],
            )
            .map_err(|error| error.to_string())?;
        let deleted = transaction
            .execute("DELETE FROM managed_files WHERE id=?1", params![file_id])
            .map_err(|error| error.to_string())?;
        if deleted != 1 {
            return Err("文件不存在或已被删除".into());
        }
        transaction.commit().map_err(|error| error.to_string())?;
        Ok(())
    })();

    if let Err(error) = database_result {
        return Err(rollback_file_delete_move(root, &journal, error));
    }
    storage::remove_path(&journal_path)?;
    Ok(())
}

pub fn delete_literature(root: &Path, pool: &DbPool, literature_id: &str) -> Result<(), String> {
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let literature = query_rows(
        &connection,
        "SELECT * FROM literature WHERE id=?1",
        literature_id,
    )?
    .into_iter()
    .next()
    .ok_or_else(|| "PDF 文献不存在或已被删除".to_string())?;
    let title = literature["title"]
        .as_str()
        .unwrap_or("PDF 文献")
        .to_string();
    let original_relative = literature["file_path"]
        .as_str()
        .filter(|value| !value.trim().is_empty())
        .map(ToOwned::to_owned);
    let literature_tags = query_rows(
        &connection,
        "SELECT * FROM literature_tags WHERE literature_id=?1",
        literature_id,
    )?;
    let literature_projects = query_rows(
        &connection,
        "SELECT * FROM literature_projects WHERE literature_id=?1",
        literature_id,
    )?;
    let knowledge_card_ids = query_rows(
        &connection,
        "SELECT id FROM knowledge_cards WHERE source_literature_id=?1",
        literature_id,
    )?
    .into_iter()
    .filter_map(|row| row["id"].as_str().map(ToOwned::to_owned))
    .collect::<Vec<_>>();

    let trash_id = Uuid::new_v4().to_string();
    let storage_relative = format!("trash/literature/{trash_id}");
    let payload = json!({
        "version": 1,
        "literatureId": literature_id,
        "title": title.clone(),
        "originalRelative": original_relative.clone(),
        "storageRelative": storage_relative,
        "literature": literature,
        "literatureTags": literature_tags,
        "literatureProjects": literature_projects,
        "knowledgeCardIds": knowledge_card_ids,
    });

    let journal = LiteratureTrashJournal {
        operation_id: Uuid::new_v4().to_string(),
        direction: "delete".into(),
        trash_id: trash_id.clone(),
        literature_id: literature_id.to_string(),
        original_relative: original_relative.clone(),
    };
    let journal_path = literature_journal_path(root, &journal.operation_id);
    storage::atomic_write_json(&journal_path, &journal)?;
    if let Err(error) = move_literature_to_trash(root, original_relative.as_deref(), &trash_id) {
        return Err(rollback_literature_delete_move(root, &journal, error));
    }

    let transaction = match connection.transaction() {
        Ok(transaction) => transaction,
        Err(error) => {
            return Err(rollback_literature_delete_move(
                root,
                &journal,
                format!("创建文献删除事务失败：{error}"),
            ));
        }
    };
    let purge_at = (Utc::now() + Duration::days(10))
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    let database_result = (|| -> Result<(), String> {
        transaction
            .execute(
                "INSERT INTO trash_items(\
                   id,entity_type,entity_id,title,original_location,payload_json,purge_at\
                 ) VALUES(?1,'literature',?2,?3,'知识库 / 文献',?4,?5)",
                params![
                    trash_id,
                    literature_id,
                    title,
                    payload.to_string(),
                    purge_at
                ],
            )
            .map_err(|error| error.to_string())?;
        let deleted = transaction
            .execute("DELETE FROM literature WHERE id=?1", params![literature_id])
            .map_err(|error| error.to_string())?;
        if deleted != 1 {
            return Err("PDF 文献不存在或已被删除".into());
        }
        transaction.commit().map_err(|error| error.to_string())?;
        Ok(())
    })();
    if let Err(error) = database_result {
        return Err(rollback_literature_delete_move(root, &journal, error));
    }
    storage::remove_path(&journal_path)?;
    Ok(())
}

pub fn delete_quick_capture(pool: &DbPool, capture_id: &str) -> Result<(), String> {
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let capture = query_rows(
        &connection,
        "SELECT * FROM quick_captures WHERE id=?1",
        capture_id,
    )?
    .into_iter()
    .next()
    .ok_or_else(|| "快速记录不存在或已被删除".to_string())?;
    let content = capture["content"].as_str().unwrap_or("快速记录");
    let title = quick_capture_snapshot_title(content);
    let trash_id = Uuid::new_v4().to_string();
    let payload = json!({
        "version": 1,
        "quickCaptureId": capture_id,
        "title": title.clone(),
        "quickCapture": capture,
    });
    let purge_at = (Utc::now() + Duration::days(10))
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    transaction
        .execute(
            "INSERT INTO trash_items(\
               id,entity_type,entity_id,title,original_location,payload_json,purge_at\
             ) VALUES(?1,'quick_capture',?2,?3,'快速记录',?4,?5)",
            params![trash_id, capture_id, title, payload.to_string(), purge_at],
        )
        .map_err(|error| error.to_string())?;
    let deleted = transaction
        .execute(
            "DELETE FROM quick_captures WHERE id=?1",
            params![capture_id],
        )
        .map_err(|error| error.to_string())?;
    if deleted != 1 {
        return Err("快速记录不存在或已被删除".into());
    }
    transaction.commit().map_err(|error| error.to_string())
}

fn project_folder_path_for_trash(
    connection: &Connection,
    root: &Path,
    project_id: &str,
    category: &str,
    folder_id: &str,
) -> Result<std::path::PathBuf, String> {
    let storage_name = workspace::project_storage_name_from_db(connection, project_id)?;
    let mut path =
        workspace::project_category_dir(connection, root, &storage_name, project_id, category)?;
    let mut chain = Vec::<String>::new();
    let mut cursor = Some(folder_id.to_string());
    let mut depth = 0usize;
    while let Some(id) = cursor {
        depth += 1;
        if depth > 32 {
            return Err("项目文件夹层级超过 32 层或存在循环".into());
        }
        let row: Option<(String, Option<String>, String, String)> = connection
            .query_row(
                "SELECT name,parent_id,project_id,category FROM project_file_folders WHERE id=?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        let (name, parent_id, owner, folder_category) =
            row.ok_or_else(|| "项目文件夹不存在".to_string())?;
        if owner != project_id || folder_category != category {
            return Err("项目文件夹归属异常".into());
        }
        chain.push(workspace::validate_component(&name, "文件夹名称")?);
        cursor = parent_id;
    }
    chain.reverse();
    for part in chain {
        path.push(part);
    }
    Ok(path)
}

fn personal_folder_path_for_trash(
    connection: &Connection,
    root: &Path,
    folder_id: Option<&str>,
) -> Result<std::path::PathBuf, String> {
    let Some(folder_id) = folder_id else {
        return Ok(root.join("personal-files"));
    };
    let mut chain = Vec::<String>::new();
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
        let (parent_id, storage_name) = row.ok_or_else(|| "个人文件夹不存在".to_string())?;
        chain.push(workspace::validate_component(
            &storage_name,
            "个人文件夹存储名称",
        )?);
        cursor = parent_id;
    }
    chain.reverse();
    let mut path = root.join("personal-files");
    for part in chain {
        path.push(part);
    }
    Ok(path)
}

fn competition_folder_path_for_trash(
    connection: &Connection,
    root: &Path,
    competition_id: &str,
    folder_id: Option<&str>,
) -> Result<std::path::PathBuf, String> {
    let mut path = root
        .join("competition-files")
        .join(competition_id)
        .join("code");
    let Some(folder_id) = folder_id else {
        return Ok(path);
    };
    let mut chain = Vec::<String>::new();
    let mut cursor = Some(folder_id.to_string());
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
        let (owner, parent_id, storage_name) =
            row.ok_or_else(|| "竞赛代码文件夹不存在".to_string())?;
        if owner != competition_id {
            return Err("竞赛代码文件夹归属异常".into());
        }
        chain.push(workspace::validate_component(
            &storage_name,
            "竞赛文件夹存储名称",
        )?);
        cursor = parent_id;
    }
    chain.reverse();
    for part in chain {
        path.push(part);
    }
    Ok(path)
}

fn move_resource_to_trash(root: &Path, source: &Path, relative: &str) -> Result<(), String> {
    let target = storage::resolve_relative(root, relative)?;
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let outcome = storage::move_path_atomic(source, &target)?;
    if outcome.source_retained && source.exists() {
        storage::remove_path(source)?;
    }
    Ok(())
}

struct ResourceTrashJournalSpec<'a> {
    direction: &'a str,
    trash_id: &'a str,
    entity_type: &'a str,
    entity_id: &'a str,
    original_relative: &'a str,
    trash_relative: &'a str,
}

fn prepare_resource_trash_journal(
    root: &Path,
    direction: &str,
    trash_id: &str,
    entity_type: &str,
    entity_id: &str,
    original_relative: &str,
    trash_relative: &str,
) -> Result<ResourceTrashJournal, String> {
    prepare_resource_trash_journal_with_related(
        root,
        ResourceTrashJournalSpec {
            direction,
            trash_id,
            entity_type,
            entity_id,
            original_relative,
            trash_relative,
        },
        Vec::new(),
    )
}

fn prepare_resource_trash_journal_with_related(
    root: &Path,
    spec: ResourceTrashJournalSpec<'_>,
    related_moves: Vec<ResourceTrashMove>,
) -> Result<ResourceTrashJournal, String> {
    let journal = ResourceTrashJournal {
        operation_id: Uuid::new_v4().to_string(),
        direction: spec.direction.to_string(),
        trash_id: spec.trash_id.to_string(),
        entity_type: spec.entity_type.to_string(),
        entity_id: spec.entity_id.to_string(),
        original_relative: spec.original_relative.to_string(),
        trash_relative: spec.trash_relative.to_string(),
        related_moves,
    };
    storage::atomic_write_json(
        &resource_journal_path(root, &journal.operation_id),
        &journal,
    )?;
    Ok(journal)
}

fn remove_resource_trash_journal(
    root: &Path,
    journal: &ResourceTrashJournal,
) -> Result<(), String> {
    storage::remove_path(&resource_journal_path(root, &journal.operation_id))
}

fn rollback_resource_delete(root: &Path, journal: &ResourceTrashJournal, error: String) -> String {
    let mut rollback_errors = Vec::new();
    if let Err(rollback_error) =
        restore_resource_path(root, &journal.trash_relative, &journal.original_relative)
    {
        rollback_errors.push(rollback_error);
    }
    for related in journal.related_moves.iter().rev() {
        if let Err(rollback_error) =
            restore_resource_path(root, &related.trash_relative, &related.original_relative)
        {
            rollback_errors.push(rollback_error);
        }
    }
    if rollback_errors.is_empty() {
        let _ = remove_resource_trash_journal(root, journal);
        format!("{error}；物理文件已恢复原位置")
    } else {
        format!(
            "{error}；物理文件自动回滚失败：{}。操作日志已保留，应用下次启动时会再次恢复",
            rollback_errors.join("；")
        )
    }
}

fn rollback_resource_restore(root: &Path, journal: &ResourceTrashJournal, error: String) -> String {
    let mut rollback_errors = Vec::new();
    if let Err(rollback_error) =
        restore_resource_path(root, &journal.original_relative, &journal.trash_relative)
    {
        rollback_errors.push(rollback_error);
    }
    for related in journal.related_moves.iter().rev() {
        if let Err(rollback_error) =
            restore_resource_path(root, &related.original_relative, &related.trash_relative)
        {
            rollback_errors.push(rollback_error);
        }
    }
    if rollback_errors.is_empty() {
        let _ = remove_resource_trash_journal(root, journal);
        format!("{error}；物理文件已退回回收站")
    } else {
        format!(
            "{error}；物理文件退回回收站失败：{}。操作日志已保留，应用下次启动时会再次恢复",
            rollback_errors.join("；")
        )
    }
}

pub fn delete_personal_file(root: &Path, pool: &DbPool, file_id: &str) -> Result<(), String> {
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let row = query_rows(
        &connection,
        "SELECT * FROM personal_files WHERE id=?1",
        file_id,
    )?
    .into_iter()
    .next()
    .ok_or_else(|| "个人文件不存在或已被删除".to_string())?;
    let title = row["display_name"]
        .as_str()
        .unwrap_or("个人文件")
        .to_string();
    let personal_file_versions = independent_file_history::version_rows_for_files(
        &connection,
        IndependentFileKind::Personal,
        &[file_id.to_string()],
    )?;
    let original_relative = row["relative_path"]
        .as_str()
        .ok_or_else(|| "个人文件路径损坏".to_string())?
        .to_string();
    let source = storage::resolve_relative(root, &original_relative)?;
    if !source.is_file() {
        return Err("个人文件在磁盘中不存在".into());
    }
    let trash_id = Uuid::new_v4().to_string();
    let trash_relative = format!("trash/personal-files/{trash_id}/{title}");
    let journal = prepare_resource_trash_journal(
        root,
        "delete",
        &trash_id,
        "personal_file",
        file_id,
        &original_relative,
        &trash_relative,
    )?;
    if let Err(error) = move_resource_to_trash(root, &source, &trash_relative) {
        let _ = remove_resource_trash_journal(root, &journal);
        return Err(error);
    }
    let payload = json!({
        "version": 1,
        "storageRelative": trash_relative,
        "originalRelative": original_relative,
        "personalFile": row,
        "personalFileVersions": personal_file_versions,
    });
    let transaction = match connection.transaction() {
        Ok(transaction) => transaction,
        Err(error) => {
            return Err(rollback_resource_delete(
                root,
                &journal,
                format!("创建个人文件删除事务失败：{error}"),
            ));
        }
    };
    let purge_at = (Utc::now() + Duration::days(10))
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    let result = (|| -> Result<(), String> {
        transaction.execute(
            "INSERT INTO trash_items(id,entity_type,entity_id,title,original_location,payload_json,purge_at)
             VALUES(?1,'personal_file',?2,?3,'个人文件',?4,?5)",
            params![&trash_id, file_id, &title, payload.to_string(), &purge_at],
        ).map_err(|error| error.to_string())?;
        let deleted = transaction
            .execute("DELETE FROM personal_files WHERE id=?1", params![file_id])
            .map_err(|error| error.to_string())?;
        if deleted != 1 {
            return Err("个人文件不存在或已被删除".into());
        }
        transaction.commit().map_err(|error| error.to_string())?;
        Ok(())
    })();
    if let Err(error) = result {
        return Err(rollback_resource_delete(root, &journal, error));
    }
    let _ = remove_resource_trash_journal(root, &journal);
    Ok(())
}

pub fn delete_project_folder(root: &Path, pool: &DbPool, folder_id: &str) -> Result<(), String> {
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let folder_rows = query_rows(
        &connection,
        "WITH RECURSIVE tree(id,depth) AS (
           SELECT id,0 FROM project_file_folders WHERE id=?1
           UNION ALL
           SELECT f.id,t.depth+1
           FROM project_file_folders f JOIN tree t ON f.parent_id=t.id
         )
         SELECT f.*
         FROM project_file_folders f JOIN tree t ON t.id=f.id
         ORDER BY t.depth,f.position,f.name COLLATE NOCASE",
        folder_id,
    )?;
    let root_row = folder_rows
        .first()
        .ok_or_else(|| "项目文件夹不存在".to_string())?;
    let project_id = root_row["project_id"]
        .as_str()
        .ok_or_else(|| "项目文件夹项目标识损坏".to_string())?
        .to_string();
    let category = root_row["category"]
        .as_str()
        .ok_or_else(|| "项目文件夹分类损坏".to_string())?
        .to_string();
    if category == "literature" {
        return Err("文献资料文件夹请在知识库中管理".into());
    }
    let title = root_row["name"]
        .as_str()
        .unwrap_or("项目文件夹")
        .to_string();
    let source =
        project_folder_path_for_trash(&connection, root, &project_id, &category, folder_id)?;
    if !source.is_dir() {
        return Err("项目文件夹在磁盘中不存在".into());
    }
    let file_rows = query_rows(
        &connection,
        "WITH RECURSIVE tree(id) AS (
           SELECT id FROM project_file_folders WHERE id=?1
           UNION ALL
           SELECT f.id FROM project_file_folders f JOIN tree t ON f.parent_id=t.id
         )
         SELECT m.*
         FROM managed_files m JOIN tree t ON m.folder_id=t.id
         ORDER BY m.display_name COLLATE NOCASE",
        folder_id,
    )?;
    let version_rows = query_rows(
        &connection,
        "WITH RECURSIVE tree(id) AS (
           SELECT id FROM project_file_folders WHERE id=?1
           UNION ALL
           SELECT f.id FROM project_file_folders f JOIN tree t ON f.parent_id=t.id
         )
         SELECT v.*
         FROM file_versions v
         JOIN managed_files m ON m.id=v.file_id
         JOIN tree t ON m.folder_id=t.id
         ORDER BY v.file_id,v.version_no",
        folder_id,
    )?;
    let experiment_files = query_rows(
        &connection,
        "WITH RECURSIVE tree(id) AS (
           SELECT id FROM project_file_folders WHERE id=?1
           UNION ALL
           SELECT f.id FROM project_file_folders f JOIN tree t ON f.parent_id=t.id
         )
         SELECT r.*
         FROM experiment_files r
         JOIN managed_files m ON m.id=r.managed_file_id
         JOIN tree t ON m.folder_id=t.id",
        folder_id,
    )?;
    let competition_files = query_rows(
        &connection,
        "WITH RECURSIVE tree(id) AS (
           SELECT id FROM project_file_folders WHERE id=?1
           UNION ALL
           SELECT f.id FROM project_file_folders f JOIN tree t ON f.parent_id=t.id
         )
         SELECT r.*
         FROM project_competition_files r
         JOIN managed_files m ON m.id=r.managed_file_id
         JOIN tree t ON m.folder_id=t.id",
        folder_id,
    )?;
    let category_snapshot = query_rows_with_two_params(
        &connection,
        "SELECT * FROM project_file_categories WHERE project_id=?1 AND category_key=?2",
        &project_id,
        &category,
    )?
    .pop();

    let trash_id = Uuid::new_v4().to_string();
    let archive_relative = format!("trash/project-folders/{trash_id}");
    let trash_relative = format!("{archive_relative}/content");
    let original_relative = storage::relative_string(root, &source)?;
    let mut related_moves = Vec::new();
    for file in &file_rows {
        let Some(file_id) = file["id"].as_str() else {
            continue;
        };
        let Some(file_relative) = file["relative_path"].as_str() else {
            continue;
        };
        let modern = managed_file_modern_versions_directory(root, file_relative, file_id)?;
        if modern.exists() {
            related_moves.push(ResourceTrashMove {
                original_relative: storage::relative_string(root, &modern)?,
                trash_relative: format!("{archive_relative}/versions/{file_id}/modern"),
            });
        }
        let legacy = managed_file_legacy_versions_directory(root, file_id);
        if legacy.exists() {
            related_moves.push(ResourceTrashMove {
                original_relative: storage::relative_string(root, &legacy)?,
                trash_relative: format!("{archive_relative}/versions/{file_id}/legacy"),
            });
        }
    }

    let journal = prepare_resource_trash_journal_with_related(
        root,
        ResourceTrashJournalSpec {
            direction: "delete",
            trash_id: &trash_id,
            entity_type: "project_folder",
            entity_id: folder_id,
            original_relative: &original_relative,
            trash_relative: &trash_relative,
        },
        related_moves.clone(),
    )?;
    if let Err(error) = move_resource_to_trash(root, &source, &trash_relative) {
        let _ = remove_resource_trash_journal(root, &journal);
        return Err(error);
    }
    for related in &related_moves {
        let source = storage::resolve_relative(root, &related.original_relative)?;
        if let Err(error) = move_resource_to_trash(root, &source, &related.trash_relative) {
            return Err(rollback_resource_delete(root, &journal, error));
        }
    }

    let payload = json!({
        "version": 1,
        "storageRelative": archive_relative,
        "contentRelative": trash_relative,
        "originalRelative": original_relative,
        "rootFolderId": folder_id,
        "projectId": project_id,
        "category": category,
        "categorySnapshot": category_snapshot,
        "projectFolders": folder_rows,
        "managedFiles": file_rows,
        "fileVersions": version_rows,
        "experimentFiles": experiment_files,
        "competitionFiles": competition_files,
        "versionMoves": related_moves,
    });
    let transaction = match connection.transaction() {
        Ok(transaction) => transaction,
        Err(error) => {
            return Err(rollback_resource_delete(
                root,
                &journal,
                format!("创建项目文件夹删除事务失败：{error}"),
            ));
        }
    };
    let purge_at = (Utc::now() + Duration::days(10))
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    let result = (|| -> Result<(), String> {
        transaction
            .execute(
                "INSERT INTO trash_items(
                   id,entity_type,entity_id,title,original_location,payload_json,purge_at
                 ) VALUES(?1,'project_folder',?2,?3,?4,?5,?6)",
                params![
                    &trash_id,
                    folder_id,
                    &title,
                    &original_relative,
                    payload.to_string(),
                    &purge_at,
                ],
            )
            .map_err(|error| error.to_string())?;
        transaction
            .execute(
                "DELETE FROM managed_files
                 WHERE folder_id IN (
                   WITH RECURSIVE tree(id) AS (
                     SELECT id FROM project_file_folders WHERE id=?1
                     UNION ALL
                     SELECT f.id FROM project_file_folders f JOIN tree t ON f.parent_id=t.id
                   ) SELECT id FROM tree
                 )",
                params![folder_id],
            )
            .map_err(|error| error.to_string())?;
        let deleted = transaction
            .execute(
                "DELETE FROM project_file_folders WHERE id=?1",
                params![folder_id],
            )
            .map_err(|error| error.to_string())?;
        if deleted != 1 {
            return Err("项目文件夹不存在或已被删除".into());
        }
        transaction.commit().map_err(|error| error.to_string())?;
        Ok(())
    })();
    if let Err(error) = result {
        return Err(rollback_resource_delete(root, &journal, error));
    }
    let _ = remove_resource_trash_journal(root, &journal);
    Ok(())
}

pub fn delete_personal_folder(root: &Path, pool: &DbPool, folder_id: &str) -> Result<(), String> {
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let folder_rows = query_rows(
        &connection,
        "WITH RECURSIVE tree(id,depth) AS (
           SELECT id,0 FROM personal_file_folders WHERE id=?1
           UNION ALL SELECT f.id,t.depth+1 FROM personal_file_folders f JOIN tree t ON f.parent_id=t.id
         ) SELECT f.* FROM personal_file_folders f JOIN tree t ON t.id=f.id ORDER BY t.depth,f.name COLLATE NOCASE",
        folder_id,
    )?;
    let root_row = folder_rows
        .first()
        .ok_or_else(|| "个人文件夹不存在".to_string())?;
    let title = root_row["name"]
        .as_str()
        .unwrap_or("个人文件夹")
        .to_string();
    let source = personal_folder_path_for_trash(&connection, root, Some(folder_id))?;
    if !source.is_dir() {
        return Err("个人文件夹在磁盘中不存在".into());
    }
    let file_rows = query_rows(
        &connection,
        "WITH RECURSIVE tree(id) AS (
           SELECT id FROM personal_file_folders WHERE id=?1
           UNION ALL SELECT f.id FROM personal_file_folders f JOIN tree t ON f.parent_id=t.id
         ) SELECT p.* FROM personal_files p JOIN tree t ON p.folder_id=t.id ORDER BY p.display_name COLLATE NOCASE",
        folder_id,
    )?;
    let personal_file_ids = file_rows
        .iter()
        .filter_map(|row| row.get("id").and_then(Value::as_str))
        .map(str::to_string)
        .collect::<Vec<_>>();
    let personal_file_versions = independent_file_history::version_rows_for_files(
        &connection,
        IndependentFileKind::Personal,
        &personal_file_ids,
    )?;
    let original_relative = storage::relative_string(root, &source)?;
    let trash_id = Uuid::new_v4().to_string();
    let storage_name = root_row["storage_name"].as_str().unwrap_or(folder_id);
    let trash_relative = format!("trash/personal-folders/{trash_id}/{storage_name}");
    let journal = prepare_resource_trash_journal(
        root,
        "delete",
        &trash_id,
        "personal_folder",
        folder_id,
        &original_relative,
        &trash_relative,
    )?;
    if let Err(error) = move_resource_to_trash(root, &source, &trash_relative) {
        let _ = remove_resource_trash_journal(root, &journal);
        return Err(error);
    }
    let payload = json!({
        "version": 1,
        "storageRelative": trash_relative,
        "originalRelative": original_relative,
        "rootFolderId": folder_id,
        "personalFolders": folder_rows,
        "personalFiles": file_rows,
        "personalFileVersions": personal_file_versions,
    });
    let transaction = match connection.transaction() {
        Ok(transaction) => transaction,
        Err(error) => {
            return Err(rollback_resource_delete(
                root,
                &journal,
                format!("创建个人文件夹删除事务失败：{error}"),
            ));
        }
    };
    let purge_at = (Utc::now() + Duration::days(10))
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    let result = (|| -> Result<(), String> {
        transaction.execute(
            "INSERT INTO trash_items(id,entity_type,entity_id,title,original_location,payload_json,purge_at)
             VALUES(?1,'personal_folder',?2,?3,'个人文件',?4,?5)",
            params![&trash_id, folder_id, &title, payload.to_string(), &purge_at],
        ).map_err(|error| error.to_string())?;
        transaction
            .execute(
                "DELETE FROM personal_files WHERE folder_id IN (
               WITH RECURSIVE tree(id) AS (
                 SELECT id FROM personal_file_folders WHERE id=?1
                 UNION ALL SELECT f.id FROM personal_file_folders f JOIN tree t ON f.parent_id=t.id
               ) SELECT id FROM tree
             )",
                params![folder_id],
            )
            .map_err(|error| error.to_string())?;
        let deleted = transaction
            .execute(
                "DELETE FROM personal_file_folders WHERE id=?1",
                params![folder_id],
            )
            .map_err(|error| error.to_string())?;
        if deleted != 1 {
            return Err("个人文件夹不存在或已被删除".into());
        }
        transaction.commit().map_err(|error| error.to_string())?;
        Ok(())
    })();
    if let Err(error) = result {
        return Err(rollback_resource_delete(root, &journal, error));
    }
    let _ = remove_resource_trash_journal(root, &journal);
    Ok(())
}

pub fn delete_competition_file(root: &Path, pool: &DbPool, file_id: &str) -> Result<(), String> {
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let row = query_rows(
        &connection,
        "SELECT * FROM competition_files WHERE id=?1",
        file_id,
    )?
    .into_iter()
    .next()
    .ok_or_else(|| "竞赛文件不存在或已被删除".to_string())?;
    let title = row["display_name"]
        .as_str()
        .unwrap_or("竞赛文件")
        .to_string();
    let competition_file_versions = independent_file_history::version_rows_for_files(
        &connection,
        IndependentFileKind::CompetitionCode,
        &[file_id.to_string()],
    )?;
    let original_relative = row["relative_path"]
        .as_str()
        .ok_or_else(|| "竞赛文件路径损坏".to_string())?
        .to_string();
    let source = storage::resolve_relative(root, &original_relative)?;
    if !source.is_file() {
        return Err("竞赛文件在磁盘中不存在".into());
    }

    let trash_id = Uuid::new_v4().to_string();
    let trash_relative = format!("trash/competition-files/{trash_id}/{title}");
    let journal = prepare_resource_trash_journal(
        root,
        "delete",
        &trash_id,
        "competition_file",
        file_id,
        &original_relative,
        &trash_relative,
    )?;
    if let Err(error) = move_resource_to_trash(root, &source, &trash_relative) {
        let _ = remove_resource_trash_journal(root, &journal);
        return Err(error);
    }
    let payload = json!({
        "version": 1,
        "storageRelative": trash_relative,
        "originalRelative": original_relative,
        "competitionFile": row,
        "competitionFileVersions": competition_file_versions,
    });

    let transaction = match connection.transaction() {
        Ok(transaction) => transaction,
        Err(error) => {
            return Err(rollback_resource_delete(
                root,
                &journal,
                format!("创建竞赛文件删除事务失败：{error}"),
            ));
        }
    };
    let purge_at = (Utc::now() + Duration::days(10))
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    let result = (|| -> Result<(), String> {
        transaction
            .execute(
                "INSERT INTO trash_items(
                   id,entity_type,entity_id,title,original_location,payload_json,purge_at
                 ) VALUES(?1,'competition_file',?2,?3,'竞赛项目',?4,?5)",
                params![&trash_id, file_id, &title, payload.to_string(), &purge_at,],
            )
            .map_err(|error| error.to_string())?;
        let deleted = transaction
            .execute(
                "DELETE FROM competition_files WHERE id=?1",
                params![file_id],
            )
            .map_err(|error| error.to_string())?;
        if deleted != 1 {
            return Err("竞赛文件不存在或已被删除".into());
        }
        transaction.commit().map_err(|error| error.to_string())?;
        Ok(())
    })();
    if let Err(error) = result {
        return Err(rollback_resource_delete(root, &journal, error));
    }
    let _ = remove_resource_trash_journal(root, &journal);
    Ok(())
}

pub fn delete_competition_folder(
    root: &Path,
    pool: &DbPool,
    folder_id: &str,
) -> Result<(), String> {
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let folder_rows = query_rows(
        &connection,
        "WITH RECURSIVE tree(id,depth) AS (
           SELECT id,0 FROM competition_file_folders WHERE id=?1
           UNION ALL
           SELECT f.id,t.depth+1
           FROM competition_file_folders f JOIN tree t ON f.parent_id=t.id
         )
         SELECT f.*
         FROM competition_file_folders f JOIN tree t ON t.id=f.id
         ORDER BY t.depth,f.name COLLATE NOCASE",
        folder_id,
    )?;
    let root_row = folder_rows
        .first()
        .ok_or_else(|| "竞赛代码文件夹不存在".to_string())?;
    let competition_id = root_row["competition_id"]
        .as_str()
        .ok_or_else(|| "竞赛代码文件夹归属损坏".to_string())?
        .to_string();
    let title = root_row["name"]
        .as_str()
        .unwrap_or("代码文件夹")
        .to_string();
    let source =
        competition_folder_path_for_trash(&connection, root, &competition_id, Some(folder_id))?;
    if !source.is_dir() {
        return Err("竞赛代码文件夹在磁盘中不存在".into());
    }
    let file_rows = query_rows(
        &connection,
        "WITH RECURSIVE tree(id) AS (
           SELECT id FROM competition_file_folders WHERE id=?1
           UNION ALL
           SELECT f.id FROM competition_file_folders f JOIN tree t ON f.parent_id=t.id
         )
         SELECT p.*
         FROM competition_files p JOIN tree t ON p.folder_id=t.id
         ORDER BY p.display_name COLLATE NOCASE",
        folder_id,
    )?;
    let competition_file_ids = file_rows
        .iter()
        .filter_map(|row| row.get("id").and_then(Value::as_str))
        .map(str::to_string)
        .collect::<Vec<_>>();
    let competition_file_versions = independent_file_history::version_rows_for_files(
        &connection,
        IndependentFileKind::CompetitionCode,
        &competition_file_ids,
    )?;
    let original_relative = storage::relative_string(root, &source)?;
    let trash_id = Uuid::new_v4().to_string();
    let storage_name = root_row["storage_name"].as_str().unwrap_or(folder_id);
    let trash_relative = format!("trash/competition-folders/{trash_id}/{storage_name}");
    let journal = prepare_resource_trash_journal(
        root,
        "delete",
        &trash_id,
        "competition_folder",
        folder_id,
        &original_relative,
        &trash_relative,
    )?;
    if let Err(error) = move_resource_to_trash(root, &source, &trash_relative) {
        let _ = remove_resource_trash_journal(root, &journal);
        return Err(error);
    }
    let payload = json!({
        "version": 1,
        "storageRelative": trash_relative,
        "originalRelative": original_relative,
        "rootFolderId": folder_id,
        "competitionId": competition_id,
        "competitionFolders": folder_rows,
        "competitionFiles": file_rows,
        "competitionFileVersions": competition_file_versions,
    });

    let transaction = match connection.transaction() {
        Ok(transaction) => transaction,
        Err(error) => {
            return Err(rollback_resource_delete(
                root,
                &journal,
                format!("创建代码文件夹删除事务失败：{error}"),
            ));
        }
    };
    let purge_at = (Utc::now() + Duration::days(10))
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    let result = (|| -> Result<(), String> {
        transaction
            .execute(
                "INSERT INTO trash_items(
                   id,entity_type,entity_id,title,original_location,payload_json,purge_at
                 ) VALUES(?1,'competition_folder',?2,?3,'竞赛项目',?4,?5)",
                params![&trash_id, folder_id, &title, payload.to_string(), &purge_at,],
            )
            .map_err(|error| error.to_string())?;
        transaction
            .execute(
                "DELETE FROM competition_files
                 WHERE folder_id IN (
                   WITH RECURSIVE tree(id) AS (
                     SELECT id FROM competition_file_folders WHERE id=?1
                     UNION ALL
                     SELECT f.id
                     FROM competition_file_folders f JOIN tree t ON f.parent_id=t.id
                   ) SELECT id FROM tree
                 )",
                params![folder_id],
            )
            .map_err(|error| error.to_string())?;
        let deleted = transaction
            .execute(
                "DELETE FROM competition_file_folders WHERE id=?1",
                params![folder_id],
            )
            .map_err(|error| error.to_string())?;
        if deleted != 1 {
            return Err("竞赛代码文件夹不存在或已被删除".into());
        }
        transaction.commit().map_err(|error| error.to_string())?;
        Ok(())
    })();
    if let Err(error) = result {
        return Err(rollback_resource_delete(root, &journal, error));
    }
    let _ = remove_resource_trash_journal(root, &journal);
    Ok(())
}

pub fn delete_competition_project(
    root: &Path,
    pool: &DbPool,
    competition_id: &str,
) -> Result<(), String> {
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let project = query_rows(
        &connection,
        "SELECT * FROM project_competitions WHERE id=?1",
        competition_id,
    )?
    .into_iter()
    .next()
    .ok_or_else(|| "竞赛项目不存在或已被删除".to_string())?;
    let folders = query_rows(
        &connection,
        "SELECT * FROM competition_file_folders
         WHERE competition_id=?1 ORDER BY created_at,id",
        competition_id,
    )?;
    let files = query_rows(
        &connection,
        "SELECT * FROM competition_files
         WHERE competition_id=?1 ORDER BY file_role,display_name COLLATE NOCASE,id",
        competition_id,
    )?;
    let competition_file_ids = files
        .iter()
        .filter_map(|row| row.get("id").and_then(Value::as_str))
        .map(str::to_string)
        .collect::<Vec<_>>();
    let competition_file_versions = independent_file_history::version_rows_for_files(
        &connection,
        IndependentFileKind::CompetitionCode,
        &competition_file_ids,
    )?;
    let title = project["name"].as_str().unwrap_or("竞赛项目").to_string();
    let source = root.join("competition-files").join(competition_id);
    fs::create_dir_all(&source).map_err(|error| error.to_string())?;
    let trash_id = Uuid::new_v4().to_string();
    let trash_relative = format!("trash/competition-projects/{trash_id}/{competition_id}");
    let original_relative = format!("competition-files/{competition_id}");
    let journal = prepare_resource_trash_journal(
        root,
        "delete",
        &trash_id,
        "competition_project",
        competition_id,
        &original_relative,
        &trash_relative,
    )?;
    if let Err(error) = move_resource_to_trash(root, &source, &trash_relative) {
        let _ = remove_resource_trash_journal(root, &journal);
        return Err(error);
    }
    let payload = json!({
        "version": 1,
        "storageRelative": trash_relative,
        "originalRelative": original_relative,
        "competitionProject": project,
        "competitionFolders": folders,
        "competitionFiles": files,
        "competitionFileVersions": competition_file_versions,
    });

    let transaction = match connection.transaction() {
        Ok(transaction) => transaction,
        Err(error) => {
            return Err(rollback_resource_delete(
                root,
                &journal,
                format!("创建竞赛项目删除事务失败：{error}"),
            ));
        }
    };
    let purge_at = (Utc::now() + Duration::days(10))
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    let result = (|| -> Result<(), String> {
        transaction
            .execute(
                "INSERT INTO trash_items(
                   id,entity_type,entity_id,title,original_location,payload_json,purge_at
                 ) VALUES(?1,'competition_project',?2,?3,'竞赛项目',?4,?5)",
                params![
                    &trash_id,
                    competition_id,
                    &title,
                    payload.to_string(),
                    &purge_at,
                ],
            )
            .map_err(|error| error.to_string())?;
        let deleted = transaction
            .execute(
                "DELETE FROM project_competitions WHERE id=?1",
                params![competition_id],
            )
            .map_err(|error| error.to_string())?;
        if deleted != 1 {
            return Err("竞赛项目不存在或已被删除".into());
        }
        transaction.commit().map_err(|error| error.to_string())?;
        Ok(())
    })();
    if let Err(error) = result {
        return Err(rollback_resource_delete(root, &journal, error));
    }
    let _ = remove_resource_trash_journal(root, &journal);
    Ok(())
}

pub fn restore_many(root: &Path, pool: &DbPool, ids: &[String]) -> Result<(), String> {
    let mut ordered = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let mut items = Vec::with_capacity(ids.len());
        for id in ids {
            let entity_type: Option<String> = connection
                .query_row(
                    "SELECT entity_type FROM trash_items WHERE id=?1",
                    params![id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|error| error.to_string())?;
            if let Some(entity_type) = entity_type {
                items.push((id.clone(), entity_type));
            }
        }
        items
    };
    ordered.sort_by_key(|(_, entity_type)| match entity_type.as_str() {
        "project" | "competition_project" => 0,
        "project_folder" | "personal_folder" | "competition_folder" => 1,
        _ => 2,
    });
    for (id, _) in ordered {
        restore_one(root, pool, &id)?;
    }
    Ok(())
}

pub fn purge_many(root: &Path, pool: &DbPool, ids: &[String]) -> Result<(), String> {
    struct PendingPurge {
        id: String,
        paths: Vec<String>,
    }

    let mut pending = Vec::new();
    {
        let connection = pool.get().map_err(|error| error.to_string())?;
        for id in ids {
            let payload: Option<String> = connection
                .query_row(
                    "SELECT payload_json FROM trash_items WHERE id=?1",
                    params![id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|error| error.to_string())?;
            let mut paths = Vec::new();
            if let Some(payload) = payload {
                if let Ok(value) = serde_json::from_str::<Value>(&payload) {
                    if let Some(relative) = value["storageRelative"].as_str() {
                        paths.push(relative.to_string());
                    }
                    for key in ["personalFileVersions", "competitionFileVersions"] {
                        if let Some(rows) = value[key].as_array() {
                            paths.extend(independent_file_history::version_storage_relatives(rows));
                        }
                    }
                }
            }
            pending.push(PendingPurge {
                id: id.clone(),
                paths,
            });
        }
    }

    // 先删物理文件，只有文件确实清理干净的条目才删除数据库记录。
    // 反过来做会出现"提示永久删除成功、文件被占用还留在磁盘、记录却已消失"的状态：
    // 用户既看不到它，也无法重试。
    let mut purged_ids = Vec::new();
    let mut cleanup_errors = Vec::new();
    for item in pending {
        let mut failed = false;
        for relative in &item.paths {
            match storage::resolve_relative(root, relative) {
                Ok(path) => {
                    if let Err(error) = storage::remove_path(&path) {
                        cleanup_errors.push(format!("{}：{error}", path.display()));
                        failed = true;
                    }
                }
                Err(error) => {
                    cleanup_errors.push(error);
                    failed = true;
                }
            }
        }
        if !failed {
            purged_ids.push(item.id);
        }
    }

    if !purged_ids.is_empty() {
        let mut connection = pool.get().map_err(|error| error.to_string())?;
        let transaction = connection
            .transaction()
            .map_err(|error| error.to_string())?;
        for id in &purged_ids {
            transaction
                .execute("DELETE FROM trash_items WHERE id=?1", params![id])
                .map_err(|error| error.to_string())?;
            transaction
                .execute(
                    "DELETE FROM notifications WHERE category=?1",
                    params![format!("trash-{id}")],
                )
                .map_err(|error| error.to_string())?;
        }
        transaction.commit().map_err(|error| error.to_string())?;
    }

    if !cleanup_errors.is_empty() {
        let connection = pool.get().map_err(|error| error.to_string())?;
        // 清理失败时记录会留在回收站，维护线程每分钟重试一次；已有未读提醒时
        // 不再重复插入，否则用户会被同一条通知刷屏。
        let pending_notices: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM notifications WHERE category='trash_cleanup' AND is_read=0",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);
        if pending_notices == 0 {
            let _ = connection.execute(
                "INSERT INTO notifications(id,title,body,category)\
                 VALUES(?1,'回收站文件清理未完成',?2,'trash_cleanup')",
                params![
                    Uuid::new_v4().to_string(),
                    format!(
                        "{}\n\n未清理干净的记录仍保留在回收站中，关闭占用该文件的程序后可以重试。",
                        cleanup_errors.join("\n")
                    )
                ],
            );
        }
    }
    Ok(())
}

pub fn purge_expired(root: &Path, pool: &DbPool) -> Result<usize, String> {
    let ids = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let mut statement = connection
            .prepare("SELECT id FROM trash_items WHERE purge_at<=datetime('now')")
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?
    };
    let count = ids.len();
    purge_many(root, pool, &ids)?;
    cleanup_orphan_storage(root, pool)?;
    Ok(count)
}

pub fn ensure_notifications(pool: &DbPool) -> Result<(), String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            "SELECT id,title,\
               CAST(julianday(date(purge_at,'+8 hours'))-julianday(date('now','+8 hours')) AS INTEGER)\
             FROM trash_items\
             WHERE purge_at>datetime('now')\
               AND purge_at<=datetime('now','+3 days')",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .map_err(|error| error.to_string())?;
    let items = rows
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    drop(statement);

    for (id, title, days) in items {
        let marker = format!("trash-{id}");
        let exists: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM notifications WHERE category=?1",
                params![marker],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if exists == 0 {
            connection
                .execute(
                    "INSERT INTO notifications(id,title,body,category)\
                     VALUES(?1,'回收站内容即将清理',?2,?3)",
                    params![
                        Uuid::new_v4().to_string(),
                        format!("“{title}”将在 {days} 天后自动删除"),
                        marker
                    ],
                )
                .map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

pub fn recover_pending_operations(root: &Path, pool: &DbPool) -> Result<(), String> {
    let operations_dir = root.join("trash").join(".operations");
    if !operations_dir.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(&operations_dir).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        if path.extension().and_then(|value| value.to_str()) != Some("json") {
            continue;
        }
        let file_name = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or_default();
        if file_name.ends_with(".resource.json") {
            let journal: ResourceTrashJournal = storage::read_json(&path)?;
            let connection = pool.get().map_err(|error| error.to_string())?;
            let trash_exists: bool = connection
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM trash_items WHERE id=?1)",
                    params![&journal.trash_id],
                    |row| row.get(0),
                )
                .map_err(|error| error.to_string())?;
            let entity_exists =
                resource_entity_exists(&connection, &journal.entity_type, &journal.entity_id)?;
            drop(connection);
            match journal.direction.as_str() {
                "delete" if !trash_exists => {
                    recover_resource_path(
                        root,
                        &journal.trash_relative,
                        &journal.original_relative,
                    )?;
                    for related in journal.related_moves.iter().rev() {
                        recover_resource_path(
                            root,
                            &related.trash_relative,
                            &related.original_relative,
                        )?;
                    }
                }
                "restore" if !entity_exists => {
                    recover_resource_path(
                        root,
                        &journal.original_relative,
                        &journal.trash_relative,
                    )?;
                    for related in journal.related_moves.iter().rev() {
                        recover_resource_path(
                            root,
                            &related.original_relative,
                            &related.trash_relative,
                        )?;
                    }
                }
                _ => {}
            }
            storage::remove_path(&path)?;
            continue;
        }
        if file_name.ends_with(".literature.json") {
            let journal: LiteratureTrashJournal = storage::read_json(&path)?;
            let connection = pool.get().map_err(|error| error.to_string())?;
            let trash_exists: i64 = connection
                .query_row(
                    "SELECT COUNT(*) FROM trash_items WHERE id=?1",
                    params![journal.trash_id],
                    |row| row.get(0),
                )
                .map_err(|error| error.to_string())?;
            let literature_exists: i64 = connection
                .query_row(
                    "SELECT COUNT(*) FROM literature WHERE id=?1",
                    params![journal.literature_id],
                    |row| row.get(0),
                )
                .map_err(|error| error.to_string())?;
            drop(connection);
            match journal.direction.as_str() {
                "delete" if trash_exists == 0 => move_literature_from_trash(
                    root,
                    journal.original_relative.as_deref(),
                    &journal.trash_id,
                )?,
                "restore" if literature_exists == 0 => move_literature_to_trash(
                    root,
                    journal.original_relative.as_deref(),
                    &journal.trash_id,
                )?,
                _ => {}
            }
            storage::remove_path(&path)?;
            continue;
        }
        if file_name.ends_with(".file.json") {
            let journal: ManagedFileTrashJournal = storage::read_json(&path)?;
            let connection = pool.get().map_err(|error| error.to_string())?;
            let trash_exists: i64 = connection
                .query_row(
                    "SELECT COUNT(*) FROM trash_items WHERE id=?1",
                    params![journal.trash_id],
                    |row| row.get(0),
                )
                .map_err(|error| error.to_string())?;
            let file_exists: i64 = connection
                .query_row(
                    "SELECT COUNT(*) FROM managed_files WHERE id=?1",
                    params![journal.file_id],
                    |row| row.get(0),
                )
                .map_err(|error| error.to_string())?;
            drop(connection);
            match journal.direction.as_str() {
                "delete" if trash_exists == 0 => move_managed_file_from_trash(
                    root,
                    &journal.original_relative,
                    &journal.file_id,
                    &journal.trash_id,
                )?,
                "restore" if file_exists == 0 => move_managed_file_to_trash(
                    root,
                    &journal.original_relative,
                    &journal.file_id,
                    &journal.trash_id,
                )?,
                _ => {}
            }
            storage::remove_path(&path)?;
            continue;
        }

        let journal: TrashMoveJournal = storage::read_json(&path)?;
        let connection = pool.get().map_err(|error| error.to_string())?;
        let trash_exists: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM trash_items WHERE id=?1",
                params![journal.trash_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        let project_exists: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM projects WHERE id=?1",
                params![journal.project_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        drop(connection);

        match journal.direction.as_str() {
            "delete" if trash_exists == 0 => move_project_from_trash(
                root,
                &project_relative_from_journal(&journal),
                &journal.trash_id,
                &journal.file_ids,
            )?,
            "restore" if project_exists == 0 => move_project_to_trash(
                root,
                &project_relative_from_journal(&journal),
                &journal.trash_id,
                &journal.file_ids,
            )?,
            _ => {}
        }
        storage::remove_path(&path)?;
    }
    cleanup_orphan_storage(root, pool)
}

fn resource_entity_exists(
    connection: &Connection,
    entity_type: &str,
    entity_id: &str,
) -> Result<bool, String> {
    let sql = match entity_type {
        "project_folder" => "SELECT EXISTS(SELECT 1 FROM project_file_folders WHERE id=?1)",
        "personal_file" => "SELECT EXISTS(SELECT 1 FROM personal_files WHERE id=?1)",
        "personal_folder" => "SELECT EXISTS(SELECT 1 FROM personal_file_folders WHERE id=?1)",
        "competition_file" => "SELECT EXISTS(SELECT 1 FROM competition_files WHERE id=?1)",
        "competition_folder" => "SELECT EXISTS(SELECT 1 FROM competition_file_folders WHERE id=?1)",
        "competition_project" => "SELECT EXISTS(SELECT 1 FROM project_competitions WHERE id=?1)",
        _ => return Err(format!("未知回收站资源类型：{entity_type}")),
    };
    connection
        .query_row(sql, params![entity_id], |row| row.get(0))
        .map_err(|error| error.to_string())
}

fn recover_resource_path(
    root: &Path,
    source_relative: &str,
    target_relative: &str,
) -> Result<(), String> {
    let source = storage::resolve_relative(root, source_relative)?;
    let target = storage::resolve_relative(root, target_relative)?;
    match (source.exists(), target.exists()) {
        (true, false) => restore_resource_path(root, source_relative, target_relative),
        (false, true) => Ok(()),
        (false, false) => Err(format!(
            "恢复资源失败：源路径和目标路径均不存在（{} → {}）",
            source.display(),
            target.display()
        )),
        (true, true) => Err(format!(
            "恢复资源失败：源路径和目标路径同时存在，已保留两份等待人工处理（{} / {}）",
            source.display(),
            target.display()
        )),
    }
}

fn restore_resource_path(
    root: &Path,
    trash_relative: &str,
    original_relative: &str,
) -> Result<(), String> {
    let source = storage::resolve_relative(root, trash_relative)?;
    let target = storage::resolve_relative(root, original_relative)?;
    if target.exists() {
        return Err(format!(
            "原位置已经存在同名文件或文件夹：{}",
            target.display()
        ));
    }
    if !source.exists() {
        return Err("回收站物理文件不存在，无法恢复".into());
    }
    let outcome = storage::move_path_atomic(&source, &target)?;
    if outcome.source_retained && source.exists() {
        storage::remove_path(&source)?;
    }
    Ok(())
}

fn finish_simple_restore_transaction(
    transaction: &rusqlite::Transaction<'_>,
    trash_id: &str,
) -> Result<(), String> {
    transaction
        .execute("DELETE FROM trash_items WHERE id=?1", params![trash_id])
        .map_err(|error| error.to_string())?;
    transaction
        .execute(
            "DELETE FROM notifications WHERE category=?1",
            params![format!("trash-{trash_id}")],
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn restore_personal_file(
    root: &Path,
    pool: &DbPool,
    trash_id: &str,
    payload: &str,
) -> Result<(), String> {
    let value: Value = serde_json::from_str(payload).map_err(|error| error.to_string())?;
    let row = value["personalFile"].clone();
    let versions = value["personalFileVersions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if let Some(folder_id) = row["folder_id"].as_str() {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let exists: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM personal_file_folders WHERE id=?1)",
                params![folder_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if !exists {
            return Err("原个人文件夹已经不存在，请先恢复对应文件夹".into());
        }
    }
    let trash_relative = value["storageRelative"]
        .as_str()
        .ok_or_else(|| "回收站个人文件路径损坏".to_string())?;
    let original_relative = value["originalRelative"]
        .as_str()
        .ok_or_else(|| "个人文件原路径损坏".to_string())?;
    let entity_id = row["id"]
        .as_str()
        .ok_or_else(|| "个人文件回收站快照缺少文件标识".to_string())?;
    let journal = prepare_resource_trash_journal(
        root,
        "restore",
        trash_id,
        "personal_file",
        entity_id,
        original_relative,
        trash_relative,
    )?;
    if let Err(error) = restore_resource_path(root, trash_relative, original_relative) {
        let _ = remove_resource_trash_journal(root, &journal);
        return Err(error);
    }
    let mut connection = match pool.get() {
        Ok(connection) => connection,
        Err(error) => {
            return Err(rollback_resource_restore(
                root,
                &journal,
                format!("获取个人文件恢复数据库连接失败：{error}"),
            ));
        }
    };
    let transaction = match connection.transaction() {
        Ok(transaction) => transaction,
        Err(error) => {
            return Err(rollback_resource_restore(
                root,
                &journal,
                format!("创建个人文件恢复事务失败：{error}"),
            ));
        }
    };
    let result = (|| -> Result<(), String> {
        insert_rows(&transaction, "personal_files", &[row])?;
        insert_rows(&transaction, "personal_file_versions", &versions)?;
        finish_simple_restore_transaction(&transaction, trash_id)?;
        transaction.commit().map_err(|error| error.to_string())?;
        Ok(())
    })();
    if let Err(error) = result {
        return Err(rollback_resource_restore(root, &journal, error));
    }
    let _ = remove_resource_trash_journal(root, &journal);
    Ok(())
}

fn restore_project_folder(
    root: &Path,
    pool: &DbPool,
    trash_id: &str,
    payload: &str,
) -> Result<(), String> {
    let value: Value = serde_json::from_str(payload).map_err(|error| error.to_string())?;
    let folders = value["projectFolders"]
        .as_array()
        .cloned()
        .ok_or_else(|| "项目文件夹回收站快照损坏".to_string())?;
    let files = value["managedFiles"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let versions = value["fileVersions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let experiment_files = value["experimentFiles"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let competition_files = value["competitionFiles"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let root_row = folders
        .first()
        .and_then(Value::as_object)
        .ok_or_else(|| "项目文件夹回收站快照为空".to_string())?;
    let project_id = root_row
        .get("project_id")
        .and_then(Value::as_str)
        .ok_or_else(|| "项目文件夹回收站快照缺少项目标识".to_string())?;
    let category = root_row
        .get("category")
        .and_then(Value::as_str)
        .ok_or_else(|| "项目文件夹回收站快照缺少分类".to_string())?;
    let entity_id = root_row
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| "项目文件夹回收站快照缺少文件夹标识".to_string())?;
    {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let project_exists: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
                params![project_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if !project_exists {
            return Err("原科研项目已不存在，请先恢复项目".into());
        }
        if let Some(parent_id) = root_row.get("parent_id").and_then(Value::as_str) {
            let parent_exists: bool = connection
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM project_file_folders WHERE id=?1)",
                    params![parent_id],
                    |row| row.get(0),
                )
                .map_err(|error| error.to_string())?;
            if !parent_exists {
                return Err("原项目文件夹的上级目录已经不存在，请先恢复上级文件夹".into());
            }
        }
    }

    let archive_relative = value["storageRelative"]
        .as_str()
        .ok_or_else(|| "项目文件夹回收站路径损坏".to_string())?;
    let trash_relative = value["contentRelative"]
        .as_str()
        .ok_or_else(|| "项目文件夹回收站内容路径损坏".to_string())?;
    let original_relative = value["originalRelative"]
        .as_str()
        .ok_or_else(|| "项目文件夹原路径损坏".to_string())?;
    let related_moves =
        serde_json::from_value::<Vec<ResourceTrashMove>>(value["versionMoves"].clone())
            .unwrap_or_default();
    let target = storage::resolve_relative(root, original_relative)?;
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("创建项目文件夹父目录失败：{error}"))?;
    }
    let journal = prepare_resource_trash_journal_with_related(
        root,
        ResourceTrashJournalSpec {
            direction: "restore",
            trash_id,
            entity_type: "project_folder",
            entity_id,
            original_relative,
            trash_relative,
        },
        related_moves.clone(),
    )?;
    if let Err(error) = restore_resource_path(root, trash_relative, original_relative) {
        let _ = remove_resource_trash_journal(root, &journal);
        return Err(error);
    }
    for related in &related_moves {
        if let Err(error) =
            restore_resource_path(root, &related.trash_relative, &related.original_relative)
        {
            return Err(rollback_resource_restore(root, &journal, error));
        }
    }

    let mut connection = match pool.get() {
        Ok(connection) => connection,
        Err(error) => {
            return Err(rollback_resource_restore(
                root,
                &journal,
                format!("获取项目文件夹恢复数据库连接失败：{error}"),
            ));
        }
    };
    let transaction = match connection.transaction() {
        Ok(transaction) => transaction,
        Err(error) => {
            return Err(rollback_resource_restore(
                root,
                &journal,
                format!("创建项目文件夹恢复事务失败：{error}"),
            ));
        }
    };
    let result = (|| -> Result<(), String> {
        transaction
            .execute_batch("PRAGMA defer_foreign_keys=ON;")
            .map_err(|error| error.to_string())?;
        let category_exists: bool = transaction
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM project_file_categories WHERE project_id=?1 AND category_key=?2)",
                params![project_id, category],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if !category_exists {
            let category_snapshot = value["categorySnapshot"]
                .as_object()
                .cloned()
                .map(Value::Object)
                .ok_or_else(|| "原项目文件分类已删除，且回收站缺少分类快照".to_string())?;
            insert_rows(
                &transaction,
                "project_file_categories",
                &[category_snapshot],
            )?;
        }
        insert_rows(&transaction, "project_file_folders", &folders)?;
        insert_rows(&transaction, "managed_files", &files)?;
        insert_rows(&transaction, "file_versions", &versions)?;
        for relation in experiment_files {
            let Some(experiment_id) = relation["experiment_id"].as_str() else {
                continue;
            };
            let exists: bool = transaction
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM experiments WHERE id=?1)",
                    params![experiment_id],
                    |row| row.get(0),
                )
                .map_err(|error| error.to_string())?;
            if exists {
                insert_rows(&transaction, "experiment_files", &[relation])?;
            }
        }
        for relation in competition_files {
            let Some(competition_id) = relation["competition_id"].as_str() else {
                continue;
            };
            let exists: bool = transaction
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM project_competitions WHERE id=?1)",
                    params![competition_id],
                    |row| row.get(0),
                )
                .map_err(|error| error.to_string())?;
            if exists {
                insert_rows(&transaction, "project_competition_files", &[relation])?;
            }
        }
        finish_simple_restore_transaction(&transaction, trash_id)?;
        transaction.commit().map_err(|error| error.to_string())?;
        Ok(())
    })();
    if let Err(error) = result {
        return Err(rollback_resource_restore(root, &journal, error));
    }
    let _ = storage::remove_path(&storage::resolve_relative(root, archive_relative)?);
    let _ = remove_resource_trash_journal(root, &journal);
    Ok(())
}

fn restore_personal_folder(
    root: &Path,
    pool: &DbPool,
    trash_id: &str,
    payload: &str,
) -> Result<(), String> {
    let value: Value = serde_json::from_str(payload).map_err(|error| error.to_string())?;
    let folders = value["personalFolders"]
        .as_array()
        .cloned()
        .ok_or_else(|| "个人文件夹回收站快照损坏".to_string())?;
    let files = value["personalFiles"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let versions = value["personalFileVersions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let root_row = folders
        .first()
        .and_then(Value::as_object)
        .ok_or_else(|| "个人文件夹回收站快照为空".to_string())?;
    if let Some(parent_id) = root_row.get("parent_id").and_then(Value::as_str) {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let exists: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM personal_file_folders WHERE id=?1)",
                params![parent_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if !exists {
            return Err("原个人文件夹的上级目录已经不存在，请先恢复上级文件夹".into());
        }
    }
    let trash_relative = value["storageRelative"]
        .as_str()
        .ok_or_else(|| "回收站个人文件夹路径损坏".to_string())?;
    let original_relative = value["originalRelative"]
        .as_str()
        .ok_or_else(|| "个人文件夹原路径损坏".to_string())?;
    let entity_id = root_row
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| "个人文件夹回收站快照缺少文件夹标识".to_string())?;
    let journal = prepare_resource_trash_journal(
        root,
        "restore",
        trash_id,
        "personal_folder",
        entity_id,
        original_relative,
        trash_relative,
    )?;
    if let Err(error) = restore_resource_path(root, trash_relative, original_relative) {
        let _ = remove_resource_trash_journal(root, &journal);
        return Err(error);
    }

    let mut connection = match pool.get() {
        Ok(connection) => connection,
        Err(error) => {
            return Err(rollback_resource_restore(
                root,
                &journal,
                format!("获取个人文件夹恢复数据库连接失败：{error}"),
            ));
        }
    };
    let transaction = match connection.transaction() {
        Ok(transaction) => transaction,
        Err(error) => {
            return Err(rollback_resource_restore(
                root,
                &journal,
                format!("创建个人文件夹恢复事务失败：{error}"),
            ));
        }
    };
    let result = (|| -> Result<(), String> {
        insert_rows(&transaction, "personal_file_folders", &folders)?;
        insert_rows(&transaction, "personal_files", &files)?;
        insert_rows(&transaction, "personal_file_versions", &versions)?;
        finish_simple_restore_transaction(&transaction, trash_id)?;
        transaction.commit().map_err(|error| error.to_string())?;
        Ok(())
    })();
    if let Err(error) = result {
        return Err(rollback_resource_restore(root, &journal, error));
    }
    let _ = remove_resource_trash_journal(root, &journal);
    Ok(())
}

fn restore_competition_file(
    root: &Path,
    pool: &DbPool,
    trash_id: &str,
    payload: &str,
) -> Result<(), String> {
    let value: Value = serde_json::from_str(payload).map_err(|error| error.to_string())?;
    let row = value["competitionFile"].clone();
    let versions = value["competitionFileVersions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let competition_id = row["competition_id"]
        .as_str()
        .ok_or_else(|| "竞赛文件归属损坏".to_string())?;
    let connection = pool.get().map_err(|error| error.to_string())?;
    let competition_exists: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM project_competitions WHERE id=?1)",
            params![competition_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if !competition_exists {
        return Err("原竞赛项目已经不存在，请先恢复竞赛项目".into());
    }
    if let Some(folder_id) = row["folder_id"].as_str() {
        let folder_exists: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM competition_file_folders WHERE id=?1)",
                params![folder_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if !folder_exists {
            return Err("原代码文件夹已经不存在，请先恢复对应文件夹".into());
        }
    }
    drop(connection);

    let trash_relative = value["storageRelative"]
        .as_str()
        .ok_or_else(|| "回收站竞赛文件路径损坏".to_string())?;
    let original_relative = value["originalRelative"]
        .as_str()
        .ok_or_else(|| "竞赛文件原路径损坏".to_string())?;
    let entity_id = row["id"]
        .as_str()
        .ok_or_else(|| "竞赛文件回收站快照缺少文件标识".to_string())?;
    let journal = prepare_resource_trash_journal(
        root,
        "restore",
        trash_id,
        "competition_file",
        entity_id,
        original_relative,
        trash_relative,
    )?;
    if let Err(error) = restore_resource_path(root, trash_relative, original_relative) {
        let _ = remove_resource_trash_journal(root, &journal);
        return Err(error);
    }
    let mut connection = match pool.get() {
        Ok(connection) => connection,
        Err(error) => {
            return Err(rollback_resource_restore(
                root,
                &journal,
                format!("获取竞赛文件恢复数据库连接失败：{error}"),
            ));
        }
    };
    let transaction = match connection.transaction() {
        Ok(transaction) => transaction,
        Err(error) => {
            return Err(rollback_resource_restore(
                root,
                &journal,
                format!("创建竞赛文件恢复事务失败：{error}"),
            ));
        }
    };
    let result = (|| -> Result<(), String> {
        insert_rows(&transaction, "competition_files", &[row])?;
        insert_rows(&transaction, "competition_file_versions", &versions)?;
        finish_simple_restore_transaction(&transaction, trash_id)?;
        transaction.commit().map_err(|error| error.to_string())?;
        Ok(())
    })();
    if let Err(error) = result {
        return Err(rollback_resource_restore(root, &journal, error));
    }
    let _ = remove_resource_trash_journal(root, &journal);
    Ok(())
}

fn restore_competition_folder(
    root: &Path,
    pool: &DbPool,
    trash_id: &str,
    payload: &str,
) -> Result<(), String> {
    let value: Value = serde_json::from_str(payload).map_err(|error| error.to_string())?;
    let folders = value["competitionFolders"]
        .as_array()
        .cloned()
        .ok_or_else(|| "竞赛文件夹回收站快照损坏".to_string())?;
    let files = value["competitionFiles"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let versions = value["competitionFileVersions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let competition_id = value["competitionId"]
        .as_str()
        .ok_or_else(|| "竞赛文件夹归属损坏".to_string())?;
    let connection = pool.get().map_err(|error| error.to_string())?;
    let competition_exists: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM project_competitions WHERE id=?1)",
            params![competition_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if !competition_exists {
        return Err("原竞赛项目已经不存在，请先恢复竞赛项目".into());
    }
    if let Some(parent_id) = folders
        .first()
        .and_then(Value::as_object)
        .and_then(|row| row.get("parent_id"))
        .and_then(Value::as_str)
    {
        let parent_exists: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM competition_file_folders WHERE id=?1)",
                params![parent_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if !parent_exists {
            return Err("原代码文件夹的上级目录已经不存在，请先恢复上级文件夹".into());
        }
    }
    drop(connection);

    let trash_relative = value["storageRelative"]
        .as_str()
        .ok_or_else(|| "回收站竞赛文件夹路径损坏".to_string())?;
    let original_relative = value["originalRelative"]
        .as_str()
        .ok_or_else(|| "竞赛文件夹原路径损坏".to_string())?;
    let entity_id = folders
        .first()
        .and_then(Value::as_object)
        .and_then(|row| row.get("id"))
        .and_then(Value::as_str)
        .ok_or_else(|| "竞赛文件夹回收站快照缺少文件夹标识".to_string())?;
    let journal = prepare_resource_trash_journal(
        root,
        "restore",
        trash_id,
        "competition_folder",
        entity_id,
        original_relative,
        trash_relative,
    )?;
    if let Err(error) = restore_resource_path(root, trash_relative, original_relative) {
        let _ = remove_resource_trash_journal(root, &journal);
        return Err(error);
    }
    let mut connection = match pool.get() {
        Ok(connection) => connection,
        Err(error) => {
            return Err(rollback_resource_restore(
                root,
                &journal,
                format!("获取代码文件夹恢复数据库连接失败：{error}"),
            ));
        }
    };
    let transaction = match connection.transaction() {
        Ok(transaction) => transaction,
        Err(error) => {
            return Err(rollback_resource_restore(
                root,
                &journal,
                format!("创建代码文件夹恢复事务失败：{error}"),
            ));
        }
    };
    let result = (|| -> Result<(), String> {
        insert_rows(&transaction, "competition_file_folders", &folders)?;
        insert_rows(&transaction, "competition_files", &files)?;
        insert_rows(&transaction, "competition_file_versions", &versions)?;
        finish_simple_restore_transaction(&transaction, trash_id)?;
        transaction.commit().map_err(|error| error.to_string())?;
        Ok(())
    })();
    if let Err(error) = result {
        return Err(rollback_resource_restore(root, &journal, error));
    }
    let _ = remove_resource_trash_journal(root, &journal);
    Ok(())
}

fn restore_competition_project(
    root: &Path,
    pool: &DbPool,
    trash_id: &str,
    payload: &str,
) -> Result<(), String> {
    let value: Value = serde_json::from_str(payload).map_err(|error| error.to_string())?;
    let mut project = value["competitionProject"].clone();
    if let Value::Object(object) = &mut project {
        object.remove("project_id");
    }
    let competition_id = project["id"]
        .as_str()
        .ok_or_else(|| "竞赛项目回收站快照损坏".to_string())?;
    let connection = pool.get().map_err(|error| error.to_string())?;
    let exists: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM project_competitions WHERE id=?1)",
            params![competition_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if exists {
        return Err("同 ID 的竞赛项目已经存在，无法恢复".into());
    }
    drop(connection);

    let trash_relative = value["storageRelative"]
        .as_str()
        .ok_or_else(|| "回收站竞赛项目路径损坏".to_string())?;
    let original_relative = value["originalRelative"]
        .as_str()
        .ok_or_else(|| "竞赛项目原路径损坏".to_string())?;
    let journal = prepare_resource_trash_journal(
        root,
        "restore",
        trash_id,
        "competition_project",
        competition_id,
        original_relative,
        trash_relative,
    )?;
    if let Err(error) = restore_resource_path(root, trash_relative, original_relative) {
        let _ = remove_resource_trash_journal(root, &journal);
        return Err(error);
    }
    let folders = value["competitionFolders"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let files = value["competitionFiles"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let versions = value["competitionFileVersions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut connection = match pool.get() {
        Ok(connection) => connection,
        Err(error) => {
            return Err(rollback_resource_restore(
                root,
                &journal,
                format!("获取竞赛项目恢复数据库连接失败：{error}"),
            ));
        }
    };
    let transaction = match connection.transaction() {
        Ok(transaction) => transaction,
        Err(error) => {
            return Err(rollback_resource_restore(
                root,
                &journal,
                format!("创建竞赛项目恢复事务失败：{error}"),
            ));
        }
    };
    let result = (|| -> Result<(), String> {
        insert_rows(&transaction, "project_competitions", &[project])?;
        insert_rows(&transaction, "competition_file_folders", &folders)?;
        insert_rows(&transaction, "competition_files", &files)?;
        insert_rows(&transaction, "competition_file_versions", &versions)?;
        finish_simple_restore_transaction(&transaction, trash_id)?;
        transaction.commit().map_err(|error| error.to_string())?;
        Ok(())
    })();
    if let Err(error) = result {
        return Err(rollback_resource_restore(root, &journal, error));
    }
    let _ = remove_resource_trash_journal(root, &journal);
    Ok(())
}

fn restore_one(root: &Path, pool: &DbPool, trash_id: &str) -> Result<(), String> {
    let (entity_type, payload) = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        connection
            .query_row(
                "SELECT entity_type,payload_json FROM trash_items WHERE id=?1",
                params![trash_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "回收站内容不存在".to_string())?
    };
    if entity_type == "managed_file" {
        return restore_managed_file(root, pool, trash_id, &payload);
    }
    if entity_type == "literature" {
        return restore_literature(root, pool, trash_id, &payload);
    }
    if entity_type == "quick_capture" {
        return restore_quick_capture(pool, trash_id, &payload);
    }
    if entity_type == "personal_file" {
        return restore_personal_file(root, pool, trash_id, &payload);
    }
    if entity_type == "project_folder" {
        return restore_project_folder(root, pool, trash_id, &payload);
    }
    if entity_type == "personal_folder" {
        return restore_personal_folder(root, pool, trash_id, &payload);
    }
    if entity_type == "competition_file" {
        return restore_competition_file(root, pool, trash_id, &payload);
    }
    if entity_type == "competition_folder" {
        return restore_competition_folder(root, pool, trash_id, &payload);
    }
    if entity_type == "competition_project" {
        return restore_competition_project(root, pool, trash_id, &payload);
    }
    if entity_type != "project" {
        return Err(format!("暂不支持恢复类型：{entity_type}"));
    }

    let snapshot: Value = serde_json::from_str(&payload).map_err(|error| error.to_string())?;
    if snapshot["version"].as_i64().unwrap_or(1) < SNAPSHOT_VERSION {
        return restore_legacy_project(pool, trash_id, &snapshot);
    }
    let project_id = snapshot["projectId"]
        .as_str()
        .ok_or_else(|| "回收站项目快照损坏".to_string())?
        .to_string();
    let file_ids = snapshot["fileIds"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|value| value.as_str().map(ToOwned::to_owned))
        .collect::<Vec<_>>();
    let project_relative = snapshot["projectStorageRelative"]
        .as_str()
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("projects/{project_id}"));

    {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let exists: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM projects WHERE id=?1",
                params![project_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if exists > 0 {
            return Err("原项目 ID 已被占用，无法安全恢复".into());
        }
    }

    let journal = TrashMoveJournal {
        operation_id: Uuid::new_v4().to_string(),
        direction: "restore".into(),
        trash_id: trash_id.to_string(),
        project_id: project_id.clone(),
        file_ids: file_ids.clone(),
        project_relative: Some(project_relative.clone()),
    };
    let journal_path = journal_path(root, &journal.operation_id);
    storage::atomic_write_json(&journal_path, &journal)?;
    if let Err(error) = move_project_from_trash(root, &project_relative, trash_id, &file_ids) {
        return Err(rollback_restore_move(root, &journal, error));
    }

    let mut connection = match pool.get() {
        Ok(connection) => connection,
        Err(error) => {
            return Err(rollback_restore_move(
                root,
                &journal,
                format!("获取数据库连接失败：{error}"),
            ));
        }
    };
    let transaction = match connection.transaction() {
        Ok(transaction) => transaction,
        Err(error) => {
            return Err(rollback_restore_move(
                root,
                &journal,
                format!("创建项目恢复事务失败：{error}"),
            ));
        }
    };
    let database_result = (|| -> Result<(), String> {
        transaction
            .execute_batch("PRAGMA defer_foreign_keys=ON;")
            .map_err(|error| error.to_string())?;
        let tables = snapshot["tables"]
            .as_object()
            .ok_or_else(|| "回收站项目快照缺少表数据".to_string())?;
        for table in restore_order() {
            if let Some(rows) = tables.get(table).and_then(Value::as_array) {
                insert_rows(&transaction, table, rows)?;
            }
        }
        if let Some(rows) = tables.get("project_competitions").and_then(Value::as_array) {
            let competitions = without_object_field(rows, "project_id");
            insert_rows(&transaction, "project_competitions", &competitions)?;
        }
        if let Some(rows) = tables
            .get("project_competition_files")
            .and_then(Value::as_array)
        {
            insert_rows(&transaction, "project_competition_files", rows)?;
        }
        if let Some(ids) = snapshot["achievementIds"].as_array() {
            for achievement_id in ids.iter().filter_map(Value::as_str) {
                transaction
                    .execute(
                        "UPDATE achievements SET project_id=?2 WHERE id=?1",
                        params![achievement_id, project_id],
                    )
                    .map_err(|error| error.to_string())?;
            }
        }
        transaction
            .execute("DELETE FROM trash_items WHERE id=?1", params![trash_id])
            .map_err(|error| error.to_string())?;
        transaction
            .execute(
                "DELETE FROM notifications WHERE category=?1",
                params![format!("trash-{trash_id}")],
            )
            .map_err(|error| error.to_string())?;
        transaction.commit().map_err(|error| error.to_string())?;
        Ok(())
    })();

    if let Err(error) = database_result {
        return Err(rollback_restore_move(root, &journal, error));
    }

    let archive = root.join("trash").join("projects").join(trash_id);
    let _ = storage::remove_path(&archive);
    storage::remove_path(&journal_path)?;
    Ok(())
}

fn restore_managed_file(
    root: &Path,
    pool: &DbPool,
    trash_id: &str,
    payload: &str,
) -> Result<(), String> {
    let snapshot: Value = serde_json::from_str(payload).map_err(|error| error.to_string())?;
    let file_id = snapshot["fileId"]
        .as_str()
        .ok_or_else(|| "回收站文件快照缺少文件标识".to_string())?
        .to_string();
    let project_id = snapshot["projectId"]
        .as_str()
        .ok_or_else(|| "回收站文件快照缺少项目标识".to_string())?
        .to_string();
    let mut original_relative = snapshot["originalRelative"]
        .as_str()
        .ok_or_else(|| "回收站文件快照缺少原始路径".to_string())?
        .to_string();
    let mut managed_file = snapshot["managedFile"]
        .as_object()
        .cloned()
        .map(Value::Object)
        .ok_or_else(|| "回收站文件快照缺少受管文件记录".to_string())?;
    let versions = snapshot["fileVersions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let experiment_files = snapshot["experimentFiles"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let competition_files = snapshot["competitionFiles"]
        .as_array()
        .cloned()
        .unwrap_or_default();

    {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let project_exists: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM projects WHERE id=?1",
                params![project_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if project_exists != 1 {
            return Err("原项目已不存在，无法恢复该文件".into());
        }
        let file_exists: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM managed_files WHERE id=?1",
                params![file_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if file_exists > 0 {
            return Err("原文件 ID 已被占用，无法安全恢复".into());
        }

        let category = managed_file["category"]
            .as_str()
            .ok_or_else(|| "回收站文件快照缺少分类".to_string())?;
        if category != "literature" {
            let category_exists: i64 = connection
                .query_row(
                    "SELECT COUNT(*) FROM project_file_categories
                     WHERE project_id=?1 AND category_key=?2",
                    params![project_id, category],
                    |row| row.get(0),
                )
                .map_err(|error| error.to_string())?;
            if category_exists == 0 {
                let snapshot = snapshot["categorySnapshot"]
                    .as_object()
                    .ok_or_else(|| "原文件分类已经删除，且回收站缺少分类恢复信息".to_string())?;
                let display_name = snapshot
                    .get("display_name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "回收站分类快照缺少名称".to_string())?;
                let storage_name = snapshot
                    .get("storage_name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "回收站分类快照缺少存储目录".to_string())?;
                let position = snapshot
                    .get("position")
                    .and_then(Value::as_i64)
                    .unwrap_or(100);
                let is_hidden = snapshot
                    .get("is_hidden")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                connection
                    .execute(
                        "INSERT INTO project_file_categories(
                           project_id,category_key,display_name,storage_name,position,is_hidden,
                           created_at,updated_at
                         ) VALUES(?1,?2,?3,?4,?5,?6,datetime('now'),datetime('now'))",
                        params![
                            project_id,
                            category,
                            display_name,
                            storage_name,
                            position,
                            is_hidden
                        ],
                    )
                    .map_err(|error| {
                        format!("恢复文件分类失败，可能存在同名分类或目录冲突：{error}")
                    })?;
                let project_storage: String = connection
                    .query_row(
                        "SELECT storage_name FROM projects WHERE id=?1",
                        params![project_id],
                        |row| row.get(0),
                    )
                    .map_err(|error| error.to_string())?;
                let directory = workspace::project_category_dir(
                    &connection,
                    root,
                    &project_storage,
                    &project_id,
                    category,
                )?;
                fs::create_dir_all(&directory)
                    .map_err(|error| format!("恢复分类目录失败：{error}"))?;
            }
        }

        if let Some(folder_id) = managed_file["folder_id"].as_str() {
            let folder_exists: i64 = connection
                .query_row(
                    "SELECT COUNT(*) FROM project_file_folders WHERE id=?1 AND project_id=?2",
                    params![folder_id, project_id],
                    |row| row.get(0),
                )
                .map_err(|error| error.to_string())?;
            if folder_exists == 0 {
                let category = managed_file["category"]
                    .as_str()
                    .ok_or_else(|| "回收站文件快照缺少分类".to_string())?;
                let display_name = managed_file["display_name"]
                    .as_str()
                    .ok_or_else(|| "回收站文件快照缺少文件名".to_string())?;
                let storage_name: String = connection
                    .query_row(
                        "SELECT storage_name FROM projects WHERE id=?1",
                        params![project_id],
                        |row| row.get(0),
                    )
                    .map_err(|error| error.to_string())?;
                let fallback = workspace::project_category_dir(
                    &connection,
                    root,
                    &storage_name,
                    &project_id,
                    category,
                )?
                .join(display_name);
                original_relative = storage::relative_string(root, &fallback)?;
                let record = managed_file
                    .as_object_mut()
                    .ok_or_else(|| "回收站文件记录格式损坏".to_string())?;
                record.insert("folder_id".into(), Value::Null);
                record.insert(
                    "relative_path".into(),
                    Value::String(original_relative.clone()),
                );
            }
        }
    }
    let active_path = storage::resolve_relative(root, &original_relative)?;
    if active_path.exists() {
        return Err("原分类中已有同名文件，请先重命名或移动该文件后再恢复".into());
    }

    let journal = ManagedFileTrashJournal {
        operation_id: Uuid::new_v4().to_string(),
        direction: "restore".into(),
        trash_id: trash_id.to_string(),
        file_id: file_id.clone(),
        original_relative: original_relative.clone(),
    };
    let journal_path = file_journal_path(root, &journal.operation_id);
    storage::atomic_write_json(&journal_path, &journal)?;
    if let Err(error) = move_managed_file_from_trash(root, &original_relative, &file_id, trash_id) {
        return Err(rollback_file_restore_move(root, &journal, error));
    }

    let mut connection = match pool.get() {
        Ok(connection) => connection,
        Err(error) => {
            return Err(rollback_file_restore_move(
                root,
                &journal,
                format!("获取数据库连接失败：{error}"),
            ));
        }
    };
    let transaction = match connection.transaction() {
        Ok(transaction) => transaction,
        Err(error) => {
            return Err(rollback_file_restore_move(
                root,
                &journal,
                format!("创建文件恢复事务失败：{error}"),
            ));
        }
    };
    let database_result = (|| -> Result<(), String> {
        transaction
            .execute_batch("PRAGMA defer_foreign_keys=ON;")
            .map_err(|error| error.to_string())?;
        insert_rows(&transaction, "managed_files", &[managed_file])?;
        insert_rows(&transaction, "file_versions", &versions)?;
        for relation in experiment_files {
            let Some(experiment_id) = relation["experiment_id"].as_str() else {
                continue;
            };
            let exists: i64 = transaction
                .query_row(
                    "SELECT COUNT(*) FROM experiments WHERE id=?1",
                    params![experiment_id],
                    |row| row.get(0),
                )
                .map_err(|error| error.to_string())?;
            if exists == 1 {
                insert_rows(&transaction, "experiment_files", &[relation])?;
            }
        }
        for relation in competition_files {
            let Some(competition_id) = relation["competition_id"].as_str() else {
                continue;
            };
            let exists: i64 = transaction
                .query_row(
                    "SELECT COUNT(*) FROM project_competitions WHERE id=?1",
                    params![competition_id],
                    |row| row.get(0),
                )
                .map_err(|error| error.to_string())?;
            if exists == 1 {
                insert_rows(&transaction, "project_competition_files", &[relation])?;
            }
        }
        transaction
            .execute("DELETE FROM trash_items WHERE id=?1", params![trash_id])
            .map_err(|error| error.to_string())?;
        transaction
            .execute(
                "DELETE FROM notifications WHERE category=?1",
                params![format!("trash-{trash_id}")],
            )
            .map_err(|error| error.to_string())?;
        transaction.commit().map_err(|error| error.to_string())?;
        Ok(())
    })();
    if let Err(error) = database_result {
        return Err(rollback_file_restore_move(root, &journal, error));
    }

    let archive = root.join("trash").join("files").join(trash_id);
    let _ = storage::remove_path(&archive);
    storage::remove_path(&journal_path)?;
    Ok(())
}

fn restore_literature(
    root: &Path,
    pool: &DbPool,
    trash_id: &str,
    payload: &str,
) -> Result<(), String> {
    let snapshot: Value = serde_json::from_str(payload).map_err(|error| error.to_string())?;
    let literature_id = snapshot["literatureId"]
        .as_str()
        .ok_or_else(|| "回收站文献快照缺少文献标识".to_string())?
        .to_string();
    let original_relative = snapshot["originalRelative"].as_str().map(ToOwned::to_owned);
    let mut literature = snapshot["literature"]
        .as_object()
        .cloned()
        .map(Value::Object)
        .ok_or_else(|| "回收站文献快照缺少文献记录".to_string())?;
    let literature_tags = snapshot["literatureTags"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let literature_projects = snapshot["literatureProjects"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let knowledge_card_ids = snapshot["knowledgeCardIds"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|value| value.as_str().map(ToOwned::to_owned))
        .collect::<Vec<_>>();

    {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let exists: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM literature WHERE id=?1",
                params![literature_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if exists > 0 {
            return Err("原文献 ID 已被占用，无法安全恢复".into());
        }
        if let Some(folder_id) = literature["folder_id"].as_str() {
            let folder_exists: i64 = connection
                .query_row(
                    "SELECT COUNT(*) FROM literature_folders WHERE id=?1",
                    params![folder_id],
                    |row| row.get(0),
                )
                .map_err(|error| error.to_string())?;
            if folder_exists == 0 {
                if let Some(object) = literature.as_object_mut() {
                    object.insert("folder_id".to_string(), Value::Null);
                }
            }
        }
    }
    if let Some(relative) = &original_relative {
        let active_path = storage::resolve_relative(root, relative)?;
        if active_path.exists() {
            return Err("原文献目录中已有同名 PDF，请先移走该文件后再恢复".into());
        }
    }

    let journal = LiteratureTrashJournal {
        operation_id: Uuid::new_v4().to_string(),
        direction: "restore".into(),
        trash_id: trash_id.to_string(),
        literature_id: literature_id.clone(),
        original_relative: original_relative.clone(),
    };
    let journal_path = literature_journal_path(root, &journal.operation_id);
    storage::atomic_write_json(&journal_path, &journal)?;
    if let Err(error) = move_literature_from_trash(root, original_relative.as_deref(), trash_id) {
        return Err(rollback_literature_restore_move(root, &journal, error));
    }

    let mut connection = match pool.get() {
        Ok(connection) => connection,
        Err(error) => {
            return Err(rollback_literature_restore_move(
                root,
                &journal,
                format!("获取数据库连接失败：{error}"),
            ));
        }
    };
    let transaction = match connection.transaction() {
        Ok(transaction) => transaction,
        Err(error) => {
            return Err(rollback_literature_restore_move(
                root,
                &journal,
                format!("创建文献恢复事务失败：{error}"),
            ));
        }
    };
    let database_result = (|| -> Result<(), String> {
        transaction
            .execute_batch("PRAGMA defer_foreign_keys=ON;")
            .map_err(|error| error.to_string())?;
        insert_rows(&transaction, "literature", &[literature])?;
        for relation in literature_tags {
            let Some(tag_id) = relation["tag_id"].as_str() else {
                continue;
            };
            let exists: i64 = transaction
                .query_row(
                    "SELECT COUNT(*) FROM tags WHERE id=?1",
                    params![tag_id],
                    |row| row.get(0),
                )
                .map_err(|error| error.to_string())?;
            if exists == 1 {
                insert_rows(&transaction, "literature_tags", &[relation])?;
            }
        }
        for relation in literature_projects {
            let Some(project_id) = relation["project_id"].as_str() else {
                continue;
            };
            let exists: i64 = transaction
                .query_row(
                    "SELECT COUNT(*) FROM projects WHERE id=?1",
                    params![project_id],
                    |row| row.get(0),
                )
                .map_err(|error| error.to_string())?;
            if exists == 1 {
                insert_rows(&transaction, "literature_projects", &[relation])?;
            }
        }
        for card_id in knowledge_card_ids {
            transaction
                .execute(
                    "UPDATE knowledge_cards SET source_literature_id=?2 WHERE id=?1",
                    params![card_id, literature_id],
                )
                .map_err(|error| error.to_string())?;
        }
        transaction
            .execute("DELETE FROM trash_items WHERE id=?1", params![trash_id])
            .map_err(|error| error.to_string())?;
        transaction
            .execute(
                "DELETE FROM notifications WHERE category=?1",
                params![format!("trash-{trash_id}")],
            )
            .map_err(|error| error.to_string())?;
        transaction.commit().map_err(|error| error.to_string())?;
        Ok(())
    })();
    if let Err(error) = database_result {
        return Err(rollback_literature_restore_move(root, &journal, error));
    }

    let archive = root.join("trash").join("literature").join(trash_id);
    let _ = storage::remove_path(&archive);
    storage::remove_path(&journal_path)?;
    Ok(())
}

fn restore_quick_capture(pool: &DbPool, trash_id: &str, payload: &str) -> Result<(), String> {
    let snapshot: Value = serde_json::from_str(payload).map_err(|error| error.to_string())?;
    let capture = snapshot["quickCapture"]
        .as_object()
        .cloned()
        .map(Value::Object)
        .ok_or_else(|| "回收站快速记录快照损坏".to_string())?;
    let capture_id = snapshot["quickCaptureId"]
        .as_str()
        .or_else(|| capture["id"].as_str())
        .ok_or_else(|| "回收站快速记录缺少标识".to_string())?;

    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let exists: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM quick_captures WHERE id=?1",
            params![capture_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if exists > 0 {
        return Err("原快速记录 ID 已被占用，无法安全恢复".into());
    }
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    insert_rows(&transaction, "quick_captures", &[capture])?;
    transaction
        .execute("DELETE FROM trash_items WHERE id=?1", params![trash_id])
        .map_err(|error| error.to_string())?;
    transaction
        .execute(
            "DELETE FROM notifications WHERE category=?1",
            params![format!("trash-{trash_id}")],
        )
        .map_err(|error| error.to_string())?;
    transaction.commit().map_err(|error| error.to_string())
}

fn quick_capture_snapshot_title(content: &str) -> String {
    let line = content
        .lines()
        .map(str::trim)
        .find(|value| !value.is_empty())
        .unwrap_or("快速记录");
    let cleaned = line
        .trim_start_matches(|character: char| {
            matches!(character, '#' | '-' | '*' | '+' | '>' | '`') || character.is_whitespace()
        })
        .trim();
    let title = cleaned.chars().take(80).collect::<String>();
    if title.is_empty() {
        "快速记录".into()
    } else {
        title
    }
}

fn build_project_snapshot(connection: &Connection, project_id: &str) -> Result<Value, String> {
    let project_rows = query_rows(connection, "SELECT * FROM projects WHERE id=?1", project_id)?;
    let project = project_rows
        .first()
        .ok_or_else(|| "项目不存在".to_string())?;
    let title = project["name"].as_str().unwrap_or("科研项目");

    let mut tables = Map::new();
    for (table, sql) in snapshot_queries() {
        tables.insert(
            table.into(),
            Value::Array(query_rows(connection, sql, project_id)?),
        );
    }
    let file_ids = tables
        .get("managed_files")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|row| row["id"].as_str().map(ToOwned::to_owned))
        .map(Value::String)
        .collect::<Vec<_>>();
    let achievement_ids = query_rows(
        connection,
        "SELECT id FROM achievements WHERE project_id=?1",
        project_id,
    )?
    .into_iter()
    .filter_map(|row| row["id"].as_str().map(ToOwned::to_owned))
    .map(Value::String)
    .collect::<Vec<_>>();

    let storage_name = project["storage_name"]
        .as_str()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(project_id);
    Ok(json!({
        "version": SNAPSHOT_VERSION,
        "projectId": project_id,
        "projectStorageRelative": format!("projects/{storage_name}"),
        "title": title,
        "fileIds": file_ids,
        "achievementIds": achievement_ids,
        "tables": Value::Object(tables)
    }))
}

/// 项目快照必须覆盖"随项目被外键级联删除"的全部子表。
///
/// 删除项目只执行 `DELETE FROM projects`，其余表靠 `ON DELETE CASCADE` 消失；
/// 恢复时只会回插这里列出的表。少一张表，就意味着"删除 → 回收站恢复"会
/// 静默丢掉一类关联数据。新增带级联外键的表时，请同时更新本列表，
/// `project_snapshot_covers_every_cascading_child_table` 测试会守住这个不变量。
fn snapshot_queries() -> [(&'static str, &'static str); 18] {
    [
        ("projects", "SELECT * FROM projects WHERE id=?1"),
        (
            "project_zotero_items",
            "SELECT * FROM project_zotero_items WHERE project_id=?1",
        ),
        (
            "project_stages",
            "SELECT * FROM project_stages WHERE project_id=?1 ORDER BY position",
        ),
        ("tasks", "SELECT * FROM tasks WHERE project_id=?1"),
        (
            "daily_focus_tasks",
            "SELECT f.* FROM daily_focus_tasks f JOIN tasks t ON t.id=f.task_id WHERE t.project_id=?1",
        ),
        (
            "task_dependencies",
            "SELECT d.* FROM task_dependencies d JOIN tasks t ON t.id=d.task_id WHERE t.project_id=?1",
        ),
        ("experiments", "SELECT * FROM experiments WHERE project_id=?1"),
        (
            "paper_chapters",
            "SELECT * FROM paper_chapters WHERE project_id=?1 ORDER BY position",
        ),
        (
            "project_file_categories",
            "SELECT * FROM project_file_categories WHERE project_id=?1
             ORDER BY position,display_name COLLATE NOCASE,category_key",
        ),
        (
            "project_file_folders",
            "SELECT * FROM project_file_folders WHERE project_id=?1 ORDER BY category,parent_id,position",
        ),
        ("managed_files", "SELECT * FROM managed_files WHERE project_id=?1"),
        (
            "experiment_files",
            "SELECT ef.* FROM experiment_files ef JOIN experiments e ON e.id=ef.experiment_id WHERE e.project_id=?1",
        ),
        (
            "file_versions",
            "SELECT v.* FROM file_versions v JOIN managed_files f ON f.id=v.file_id WHERE f.project_id=?1",
        ),
        ("paper_figures", "SELECT * FROM paper_figures WHERE project_id=?1"),
        (
            "paper_submissions",
            "SELECT * FROM paper_submissions WHERE project_id=?1",
        ),
        (
            "paper_revisions",
            "SELECT * FROM paper_revisions WHERE project_id=?1",
        ),
        (
            "literature_projects",
            "SELECT * FROM literature_projects WHERE project_id=?1",
        ),
        (
            "knowledge_card_projects",
            "SELECT * FROM knowledge_card_projects WHERE project_id=?1",
        ),
    ]
}

fn restore_order() -> [&'static str; 18] {
    [
        "projects",
        "project_zotero_items",
        "project_stages",
        "tasks",
        "daily_focus_tasks",
        "task_dependencies",
        "experiments",
        "paper_chapters",
        "project_file_categories",
        "project_file_folders",
        "managed_files",
        "experiment_files",
        "file_versions",
        "paper_figures",
        "paper_submissions",
        "paper_revisions",
        "literature_projects",
        "knowledge_card_projects",
    ]
}

fn query_rows_with_two_params(
    connection: &Connection,
    sql: &str,
    first: &str,
    second: &str,
) -> Result<Vec<Value>, String> {
    let mut statement = connection.prepare(sql).map_err(|error| error.to_string())?;
    let column_names = statement
        .column_names()
        .iter()
        .map(|value| value.to_string())
        .collect::<Vec<_>>();
    let rows = statement
        .query_map(params![first, second], |row| {
            let mut object = Map::new();
            for (index, name) in column_names.iter().enumerate() {
                let value = match row.get_ref(index)? {
                    rusqlite::types::ValueRef::Null => Value::Null,
                    rusqlite::types::ValueRef::Integer(value) => Value::from(value),
                    rusqlite::types::ValueRef::Real(value) => Value::from(value),
                    rusqlite::types::ValueRef::Text(value) => {
                        Value::String(String::from_utf8_lossy(value).to_string())
                    }
                    rusqlite::types::ValueRef::Blob(_) => {
                        return Err(rusqlite::Error::InvalidColumnType(
                            index,
                            name.clone(),
                            rusqlite::types::Type::Blob,
                        ));
                    }
                };
                object.insert(name.clone(), value);
            }
            Ok(Value::Object(object))
        })
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())
}

fn query_rows(connection: &Connection, sql: &str, project_id: &str) -> Result<Vec<Value>, String> {
    let mut statement = connection.prepare(sql).map_err(|error| error.to_string())?;
    let column_names = statement
        .column_names()
        .iter()
        .map(|value| value.to_string())
        .collect::<Vec<_>>();
    let rows = statement
        .query_map(params![project_id], |row| {
            let mut object = Map::new();
            for (index, name) in column_names.iter().enumerate() {
                let value = match row.get_ref(index)? {
                    rusqlite::types::ValueRef::Null => Value::Null,
                    rusqlite::types::ValueRef::Integer(value) => Value::from(value),
                    rusqlite::types::ValueRef::Real(value) => Value::from(value),
                    rusqlite::types::ValueRef::Text(value) => {
                        Value::String(String::from_utf8_lossy(value).to_string())
                    }
                    rusqlite::types::ValueRef::Blob(_) => {
                        return Err(rusqlite::Error::InvalidColumnType(
                            index,
                            name.clone(),
                            rusqlite::types::Type::Blob,
                        ));
                    }
                };
                object.insert(name.clone(), value);
            }
            Ok(Value::Object(object))
        })
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())
}

fn without_object_field(rows: &[Value], field: &str) -> Vec<Value> {
    rows.iter()
        .cloned()
        .map(|mut row| {
            if let Value::Object(object) = &mut row {
                object.remove(field);
            }
            row
        })
        .collect()
}

fn insert_rows(connection: &Connection, table: &str, rows: &[Value]) -> Result<(), String> {
    for row in rows {
        let object = row
            .as_object()
            .ok_or_else(|| format!("{table} 快照行格式无效"))?;
        if object.is_empty() {
            continue;
        }
        let columns = object.keys().cloned().collect::<Vec<_>>();
        let quoted_columns = columns
            .iter()
            .map(|column| format!("\"{}\"", column.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(",");
        let placeholders = (1..=columns.len())
            .map(|index| format!("?{index}"))
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!("INSERT INTO \"{table}\"({quoted_columns}) VALUES({placeholders})");
        let values = columns
            .iter()
            .map(|column| json_to_sql(&object[column]))
            .collect::<Result<Vec<_>, _>>()?;
        connection
            .execute(&sql, params_from_iter(values))
            .map_err(|error| format!("恢复表 {table} 失败：{error}"))?;
    }
    Ok(())
}

fn json_to_sql(value: &Value) -> Result<SqlValue, String> {
    match value {
        Value::Null => Ok(SqlValue::Null),
        Value::Bool(value) => Ok(SqlValue::Integer(i64::from(*value))),
        Value::Number(value) => {
            if let Some(integer) = value.as_i64() {
                Ok(SqlValue::Integer(integer))
            } else if let Some(real) = value.as_f64() {
                Ok(SqlValue::Real(real))
            } else {
                Err("快照包含不受支持的数字".into())
            }
        }
        Value::String(value) => Ok(SqlValue::Text(value.clone())),
        Value::Array(_) | Value::Object(_) => Err("快照字段包含不受支持的复合值".into()),
    }
}

fn rollback_literature_delete_move(
    root: &Path,
    journal: &LiteratureTrashJournal,
    original_error: String,
) -> String {
    match move_literature_from_trash(
        root,
        journal.original_relative.as_deref(),
        &journal.trash_id,
    ) {
        Ok(()) => {
            if let Err(cleanup_error) = storage::remove_path(&literature_journal_path(
                root,
                &journal.operation_id,
            )) {
                format!("{original_error}；PDF 已回滚，但操作日志清理失败：{cleanup_error}")
            } else {
                format!("{original_error}；PDF 已自动恢复到原位置")
            }
        }
        Err(rollback_error) => format!(
            "{original_error}；PDF 自动回滚失败：{rollback_error}。操作日志已保留，应用下次启动时会再次尝试恢复"
        ),
    }
}

fn rollback_literature_restore_move(
    root: &Path,
    journal: &LiteratureTrashJournal,
    original_error: String,
) -> String {
    match move_literature_to_trash(
        root,
        journal.original_relative.as_deref(),
        &journal.trash_id,
    ) {
        Ok(()) => {
            if let Err(cleanup_error) = storage::remove_path(&literature_journal_path(
                root,
                &journal.operation_id,
            )) {
                format!("{original_error}；PDF 已退回回收站，但操作日志清理失败：{cleanup_error}")
            } else {
                format!("{original_error}；PDF 已自动退回回收站")
            }
        }
        Err(rollback_error) => format!(
            "{original_error}；PDF 退回回收站失败：{rollback_error}。操作日志已保留，应用下次启动时会再次尝试恢复"
        ),
    }
}

fn move_literature_to_trash(
    root: &Path,
    original_relative: Option<&str>,
    trash_id: &str,
) -> Result<(), String> {
    let archive = root.join("trash").join("literature").join(trash_id);
    fs::create_dir_all(&archive).map_err(|error| error.to_string())?;
    let Some(relative) = original_relative else {
        return Ok(());
    };
    let active_file = storage::resolve_relative(root, relative)?;
    let archived_file = archive.join("document.pdf");
    if active_file.exists() {
        storage::move_path(&active_file, &archived_file)?;
    }
    Ok(())
}

fn move_literature_from_trash(
    root: &Path,
    original_relative: Option<&str>,
    trash_id: &str,
) -> Result<(), String> {
    let Some(relative) = original_relative else {
        return Ok(());
    };
    let archive = root.join("trash").join("literature").join(trash_id);
    let archived_file = archive.join("document.pdf");
    if !archived_file.exists() {
        return Ok(());
    }
    let active_file = storage::resolve_relative(root, relative)?;
    if let Some(parent) = active_file.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    storage::move_path(&archived_file, &active_file)
}

fn rollback_file_delete_move(
    root: &Path,
    journal: &ManagedFileTrashJournal,
    original_error: String,
) -> String {
    match move_managed_file_from_trash(
        root,
        &journal.original_relative,
        &journal.file_id,
        &journal.trash_id,
    ) {
        Ok(()) => {
            if let Err(cleanup_error) = storage::remove_path(&file_journal_path(root, &journal.operation_id)) {
                format!("{original_error}；文件已回滚，但操作日志清理失败：{cleanup_error}")
            } else {
                format!("{original_error}；文件已自动恢复到原位置")
            }
        }
        Err(rollback_error) => format!(
            "{original_error}；文件自动回滚失败：{rollback_error}。操作日志已保留，应用下次启动时会再次尝试恢复"
        ),
    }
}

fn rollback_file_restore_move(
    root: &Path,
    journal: &ManagedFileTrashJournal,
    original_error: String,
) -> String {
    match move_managed_file_to_trash(
        root,
        &journal.original_relative,
        &journal.file_id,
        &journal.trash_id,
    ) {
        Ok(()) => {
            if let Err(cleanup_error) = storage::remove_path(&file_journal_path(root, &journal.operation_id)) {
                format!("{original_error}；文件已退回回收站，但操作日志清理失败：{cleanup_error}")
            } else {
                format!("{original_error}；文件已自动退回回收站")
            }
        }
        Err(rollback_error) => format!(
            "{original_error}；文件退回回收站失败：{rollback_error}。操作日志已保留，应用下次启动时会再次尝试恢复"
        ),
    }
}

fn move_managed_file_to_trash(
    root: &Path,
    original_relative: &str,
    file_id: &str,
    trash_id: &str,
) -> Result<(), String> {
    let archive = root.join("trash").join("files").join(trash_id);
    fs::create_dir_all(&archive).map_err(|error| error.to_string())?;
    let active_file = storage::resolve_relative(root, original_relative)?;
    let archived_file = archive.join("file");
    if active_file.exists() {
        storage::move_path(&active_file, &archived_file)?;
    }

    let modern_versions = managed_file_modern_versions_directory(root, original_relative, file_id)?;
    let archived_modern_versions = archive.join("versions");
    if modern_versions.exists() {
        storage::move_path(&modern_versions, &archived_modern_versions)?;
    }

    let legacy_versions = managed_file_legacy_versions_directory(root, file_id);
    let archived_legacy_versions = archive.join("legacy-versions");
    if legacy_versions.exists() {
        storage::move_path(&legacy_versions, &archived_legacy_versions)?;
    }
    Ok(())
}

fn move_managed_file_from_trash(
    root: &Path,
    original_relative: &str,
    file_id: &str,
    trash_id: &str,
) -> Result<(), String> {
    let archive = root.join("trash").join("files").join(trash_id);
    let archived_file = archive.join("file");
    let active_file = storage::resolve_relative(root, original_relative)?;
    if archived_file.exists() {
        if let Some(parent) = active_file.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        storage::move_path(&archived_file, &active_file)?;
    }

    let archived_modern_versions = archive.join("versions");
    let modern_versions = managed_file_modern_versions_directory(root, original_relative, file_id)?;
    if archived_modern_versions.exists() {
        storage::move_path(&archived_modern_versions, &modern_versions)?;
    }

    let archived_legacy_versions = archive.join("legacy-versions");
    let legacy_versions = managed_file_legacy_versions_directory(root, file_id);
    if archived_legacy_versions.exists() {
        storage::move_path(&archived_legacy_versions, &legacy_versions)?;
    }
    Ok(())
}

fn managed_file_modern_versions_directory(
    root: &Path,
    original_relative: &str,
    file_id: &str,
) -> Result<std::path::PathBuf, String> {
    let active_file = storage::resolve_relative(root, original_relative)?;
    let projects_root = root.join("projects");
    let project_root = active_file
        .ancestors()
        .find(|path| path.starts_with(&projects_root) && path.join(".g-research").is_dir())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| projects_root.join(".legacy"));
    Ok(project_root
        .join(".g-research")
        .join("versions")
        .join(file_id))
}

fn managed_file_legacy_versions_directory(root: &Path, file_id: &str) -> std::path::PathBuf {
    root.join("projects").join(".versions").join(file_id)
}

fn rollback_delete_move(root: &Path, journal: &TrashMoveJournal, original_error: String) -> String {
    match move_project_from_trash(
        root,
        project_relative_from_journal(journal).as_str(),
        &journal.trash_id,
        &journal.file_ids,
    ) {
        Ok(()) => {
            if let Err(cleanup_error) = storage::remove_path(&journal_path(root, &journal.operation_id)) {
                format!(
                    "{original_error}；项目文件已回滚，但操作日志清理失败：{cleanup_error}"
                )
            } else {
                format!("{original_error}；项目文件已自动恢复到原位置")
            }
        }
        Err(rollback_error) => format!(
            "{original_error}；项目文件自动回滚失败：{rollback_error}。操作日志已保留，应用下次启动时会再次尝试恢复"
        ),
    }
}

fn rollback_restore_move(
    root: &Path,
    journal: &TrashMoveJournal,
    original_error: String,
) -> String {
    match move_project_to_trash(
        root,
        project_relative_from_journal(journal).as_str(),
        &journal.trash_id,
        &journal.file_ids,
    ) {
        Ok(()) => {
            if let Err(cleanup_error) = storage::remove_path(&journal_path(root, &journal.operation_id)) {
                format!(
                    "{original_error}；项目文件已退回回收站，但操作日志清理失败：{cleanup_error}"
                )
            } else {
                format!("{original_error}；项目文件已自动退回回收站")
            }
        }
        Err(rollback_error) => format!(
            "{original_error}；项目文件退回回收站失败：{rollback_error}。操作日志已保留，应用下次启动时会再次尝试恢复"
        ),
    }
}

fn project_relative_from_journal(journal: &TrashMoveJournal) -> String {
    journal
        .project_relative
        .clone()
        .unwrap_or_else(|| format!("projects/{}", journal.project_id))
}

fn move_project_to_trash(
    root: &Path,
    project_relative: &str,
    trash_id: &str,
    file_ids: &[String],
) -> Result<(), String> {
    let archive = root.join("trash").join("projects").join(trash_id);
    fs::create_dir_all(archive.join("versions")).map_err(|error| error.to_string())?;
    let active_project = storage::resolve_relative(root, project_relative)?;
    let archived_project = archive.join("project");
    if active_project.exists() {
        storage::move_path(&active_project, &archived_project)?;
    }
    // 兼容旧版位于 projects/.versions 的历史版本。
    for file_id in file_ids {
        let active = root.join("projects").join(".versions").join(file_id);
        let archived = archive.join("versions").join(file_id);
        if active.exists() {
            storage::move_path(&active, &archived)?;
        }
    }
    Ok(())
}

fn move_project_from_trash(
    root: &Path,
    project_relative: &str,
    trash_id: &str,
    file_ids: &[String],
) -> Result<(), String> {
    let archive = root.join("trash").join("projects").join(trash_id);
    let archived_project = archive.join("project");
    let active_project = storage::resolve_relative(root, project_relative)?;
    if archived_project.exists() {
        storage::move_path(&archived_project, &active_project)?;
    }
    for file_id in file_ids {
        let archived = archive.join("versions").join(file_id);
        let active = root.join("projects").join(".versions").join(file_id);
        if archived.exists() {
            storage::move_path(&archived, &active)?;
        }
    }
    Ok(())
}

fn restore_legacy_project(pool: &DbPool, trash_id: &str, value: &Value) -> Result<(), String> {
    let project = &value["project"];
    let id = project["id"]
        .as_str()
        .ok_or_else(|| "旧版回收站数据损坏".to_string())?;
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    transaction
        .execute(
            "INSERT INTO projects(\
               id,name,goal,description,status,priority,pinned,start_date,planned_end_date\
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![
                id,
                project["name"].as_str().unwrap_or("恢复项目"),
                project["goal"].as_str().unwrap_or(""),
                project["description"].as_str().unwrap_or(""),
                project["status"].as_str().unwrap_or("active"),
                project["priority"].as_i64().unwrap_or(3),
                project["pinned"].as_i64().unwrap_or(0),
                project["startDate"].as_str(),
                project["plannedEndDate"].as_str()
            ],
        )
        .map_err(|error| error.to_string())?;
    transaction
        .execute("DELETE FROM trash_items WHERE id=?1", params![trash_id])
        .map_err(|error| error.to_string())?;
    transaction
        .execute(
            "DELETE FROM notifications WHERE category=?1",
            params![format!("trash-{trash_id}")],
        )
        .map_err(|error| error.to_string())?;
    transaction.commit().map_err(|error| error.to_string())
}

fn cleanup_orphan_storage(root: &Path, pool: &DbPool) -> Result<(), String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare("SELECT id FROM trash_items")
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|error| error.to_string())?;
    let valid = rows
        .collect::<Result<HashSet<_>, _>>()
        .map_err(|error| error.to_string())?;
    drop(statement);
    drop(connection);

    for kind in [
        "projects",
        "files",
        "literature",
        "project-folders",
        "personal-folders",
        "competition-folders",
    ] {
        let base = root.join("trash").join(kind);
        if !base.exists() {
            continue;
        }
        for entry in fs::read_dir(&base).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            let id = entry.file_name().to_string_lossy().to_string();
            if !valid.contains(&id) {
                let _ = storage::remove_path(&entry.path());
            }
        }
    }
    Ok(())
}

fn literature_journal_path(root: &Path, operation_id: &str) -> std::path::PathBuf {
    root.join("trash")
        .join(".operations")
        .join(format!("{operation_id}.literature.json"))
}

fn file_journal_path(root: &Path, operation_id: &str) -> std::path::PathBuf {
    root.join("trash")
        .join(".operations")
        .join(format!("{operation_id}.file.json"))
}

fn resource_journal_path(root: &Path, operation_id: &str) -> std::path::PathBuf {
    root.join("trash")
        .join(".operations")
        .join(format!("{operation_id}.resource.json"))
}

fn journal_path(root: &Path, operation_id: &str) -> std::path::PathBuf {
    root.join("trash")
        .join(".operations")
        .join(format!("{operation_id}.json"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::create_pool;

    #[test]
    fn project_trash_round_trip_restores_relations_and_files() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path();
        let pool = create_pool(root).expect("database pool");
        let connection = pool.get().expect("database connection");
        connection
            .execute(
                "INSERT INTO projects(id,name,goal,description,status,priority)\
                 VALUES('p1','Demo','Goal','Description','active',3)",
                [],
            )
            .expect("insert project");
        connection
            .execute(
                "INSERT INTO project_stages(id,project_id,name,weight,position)\
                 VALUES('s1','p1','Stage',100,0)",
                [],
            )
            .expect("insert stage");
        connection
            .execute(
                "INSERT INTO tasks(id,project_id,stage_id,title)\
                 VALUES('t1','p1','s1','Task')",
                [],
            )
            .expect("insert task");
        connection
            .execute(
                "INSERT INTO tasks(id,project_id,parent_id,stage_id,title)\
                 VALUES('t2','p1','t1','s1','Child task')",
                [],
            )
            .expect("insert child task");
        connection
            .execute(
                "INSERT INTO task_dependencies(task_id,depends_on_task_id)\
                 VALUES('t2','t1')",
                [],
            )
            .expect("insert task dependency");
        let active_file = root
            .join("projects")
            .join("p1")
            .join("project_materials")
            .join("demo.txt");
        fs::create_dir_all(active_file.parent().expect("active parent"))
            .expect("create active directory");
        fs::write(&active_file, b"current").expect("write active file");
        connection
            .execute(
                "INSERT INTO managed_files(\
                   id,project_id,category,display_name,relative_path,extension,size_bytes,current_hash\
                 ) VALUES('f1','p1','project_materials','demo.txt',\
                   'projects/p1/project_materials/demo.txt','txt',7,'hash-current')",
                [],
            )
            .expect("insert managed file");
        let version_file = root
            .join("projects")
            .join(".versions")
            .join("f1")
            .join("v0001.txt");
        fs::create_dir_all(version_file.parent().expect("version parent"))
            .expect("create version directory");
        fs::write(&version_file, b"old").expect("write version file");
        connection
            .execute(
                "INSERT INTO file_versions(\
                   id,file_id,version_no,relative_path,hash,size_bytes\
                 ) VALUES('v1','f1',1,'projects/.versions/f1/v0001.txt','hash-old',3)",
                [],
            )
            .expect("insert version");
        drop(connection);

        delete_project(root, &pool, "p1").expect("delete project");
        let connection = pool.get().expect("connection after delete");
        let project_count: i64 = connection
            .query_row("SELECT COUNT(*) FROM projects WHERE id='p1'", [], |row| {
                row.get(0)
            })
            .expect("project count");
        let trash_id: String = connection
            .query_row(
                "SELECT id FROM trash_items WHERE entity_id='p1'",
                [],
                |row| row.get(0),
            )
            .expect("trash id");
        assert_eq!(project_count, 0);
        assert!(!active_file.exists());
        drop(connection);

        restore_many(root, &pool, &[trash_id]).expect("restore project");
        let connection = pool.get().expect("connection after restore");
        let task_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM tasks WHERE project_id='p1'",
                [],
                |row| row.get(0),
            )
            .expect("task count");
        let file_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM managed_files WHERE project_id='p1'",
                [],
                |row| row.get(0),
            )
            .expect("file count");
        let dependency_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM task_dependencies WHERE task_id='t2'",
                [],
                |row| row.get(0),
            )
            .expect("dependency count");
        assert_eq!(task_count, 2);
        assert_eq!(dependency_count, 1);
        assert_eq!(file_count, 1);
        assert_eq!(fs::read(active_file).expect("restored file"), b"current");
        assert_eq!(fs::read(version_file).expect("restored version"), b"old");
    }

    #[test]
    fn project_folder_trash_round_trip_restores_nested_files_versions_and_unmanaged_content() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path();
        let pool = create_pool(root).expect("database pool");
        let connection = pool.get().expect("database connection");
        connection
            .execute(
                "INSERT INTO projects(id,name,goal,description,status,priority,storage_name)\
                 VALUES('p-folder','Demo','Goal','Description','active',3,'p-folder')",
                [],
            )
            .expect("insert project");
        connection
            .execute(
                "INSERT INTO project_file_categories(\
                   project_id,category_key,display_name,storage_name,position,is_hidden\
                 ) VALUES('p-folder','experiment_data','实验数据','experiment_data',1,0)",
                [],
            )
            .expect("insert category");
        connection
            .execute(
                "INSERT INTO experiments(id,project_id,title)\
                 VALUES('e-folder','p-folder','Experiment')",
                [],
            )
            .expect("insert experiment");
        connection
            .execute(
                "INSERT INTO project_file_folders(\
                   id,project_id,category,name,parent_id,position\
                 ) VALUES('folder-root','p-folder','experiment_data','Bundle',NULL,0)",
                [],
            )
            .expect("insert root folder");
        connection
            .execute(
                "INSERT INTO project_file_folders(\
                   id,project_id,category,name,parent_id,position\
                 ) VALUES('folder-child','p-folder','experiment_data','Nested','folder-root',0)",
                [],
            )
            .expect("insert child folder");
        let active_folder = root
            .join("projects")
            .join("p-folder")
            .join("experiment_data")
            .join("Bundle");
        let active_file = active_folder.join("Nested").join("result.txt");
        let unmanaged_file = active_folder.join("external.bin");
        fs::create_dir_all(active_file.parent().expect("active parent"))
            .expect("create active directory");
        fs::write(&active_file, b"current-data").expect("write active file");
        fs::write(&unmanaged_file, b"external-data").expect("write unmanaged file");
        connection
            .execute(
                "INSERT INTO managed_files(\
                   id,project_id,category,folder_id,display_name,relative_path,extension,size_bytes,current_hash\
                 ) VALUES('f-folder','p-folder','experiment_data','folder-child','result.txt',\
                   'projects/p-folder/experiment_data/Bundle/Nested/result.txt','txt',12,'hash-current')",
                [],
            )
            .expect("insert managed file");
        let version_file = root
            .join("projects")
            .join(".versions")
            .join("f-folder")
            .join("v0001.txt");
        fs::create_dir_all(version_file.parent().expect("version parent"))
            .expect("create version directory");
        fs::write(&version_file, b"old-data").expect("write version file");
        connection
            .execute(
                "INSERT INTO file_versions(\
                   id,file_id,version_no,relative_path,hash,size_bytes\
                 ) VALUES('v-folder','f-folder',1,\
                   'projects/.versions/f-folder/v0001.txt','hash-old',8)",
                [],
            )
            .expect("insert version");
        connection
            .execute(
                "INSERT INTO experiment_files(experiment_id,managed_file_id)\
                 VALUES('e-folder','f-folder')",
                [],
            )
            .expect("insert experiment relation");
        drop(connection);

        delete_project_folder(root, &pool, "folder-root").expect("delete project folder");
        let connection = pool.get().expect("connection after delete");
        let folder_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM project_file_folders WHERE project_id='p-folder'",
                [],
                |row| row.get(0),
            )
            .expect("folder count");
        let file_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM managed_files WHERE id='f-folder'",
                [],
                |row| row.get(0),
            )
            .expect("file count");
        let relation_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM experiment_files WHERE managed_file_id='f-folder'",
                [],
                |row| row.get(0),
            )
            .expect("relation count");
        let trash_id: String = connection
            .query_row(
                "SELECT id FROM trash_items WHERE entity_type='project_folder' AND entity_id='folder-root'",
                [],
                |row| row.get(0),
            )
            .expect("trash id");
        assert_eq!(folder_count, 0);
        assert_eq!(file_count, 0);
        assert_eq!(relation_count, 0);
        assert!(!active_folder.exists());
        assert!(!version_file.exists());
        drop(connection);

        restore_many(root, &pool, &[trash_id]).expect("restore project folder");
        let connection = pool.get().expect("connection after restore");
        let folder_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM project_file_folders WHERE project_id='p-folder'",
                [],
                |row| row.get(0),
            )
            .expect("restored folder count");
        let file_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM managed_files WHERE id='f-folder'",
                [],
                |row| row.get(0),
            )
            .expect("restored file count");
        let version_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM file_versions WHERE file_id='f-folder'",
                [],
                |row| row.get(0),
            )
            .expect("restored version count");
        let relation_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM experiment_files WHERE managed_file_id='f-folder'",
                [],
                |row| row.get(0),
            )
            .expect("restored relation count");
        assert_eq!(folder_count, 2);
        assert_eq!(file_count, 1);
        assert_eq!(version_count, 1);
        assert_eq!(relation_count, 1);
        assert_eq!(
            fs::read(&active_file).expect("restored file"),
            b"current-data"
        );
        assert_eq!(
            fs::read(&unmanaged_file).expect("restored unmanaged file"),
            b"external-data"
        );
        assert_eq!(
            fs::read(&version_file).expect("restored version"),
            b"old-data"
        );
    }

    #[test]
    fn managed_file_trash_round_trip_restores_versions_and_experiment_links() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path();
        let pool = create_pool(root).expect("database pool");
        let connection = pool.get().expect("database connection");
        connection
            .execute(
                "INSERT INTO projects(id,name,goal,description,status,priority,storage_name)\
                 VALUES('p-file','Demo','Goal','Description','active',3,'p-file')",
                [],
            )
            .expect("insert project");
        connection
            .execute(
                "INSERT INTO project_file_categories(\
                   project_id,category_key,display_name,storage_name,position,is_hidden\
                 ) VALUES('p-file','experiment_data','实验数据','experiment_data',1,0)",
                [],
            )
            .expect("insert experiment data category");
        connection
            .execute(
                "INSERT INTO experiments(id,project_id,title)\
                 VALUES('e-file','p-file','Experiment')",
                [],
            )
            .expect("insert experiment");
        let active_file = root
            .join("projects")
            .join("p-file")
            .join("experiment_data")
            .join("result.csv");
        fs::create_dir_all(active_file.parent().expect("active parent"))
            .expect("create active directory");
        fs::write(&active_file, b"current-data").expect("write active file");
        connection
            .execute(
                "INSERT INTO managed_files(\
                   id,project_id,category,display_name,relative_path,extension,size_bytes,current_hash\
                 ) VALUES('f-file','p-file','experiment_data','result.csv',\
                   'projects/p-file/experiment_data/result.csv','csv',12,'hash-current')",
                [],
            )
            .expect("insert managed file");
        let version_file = root
            .join("projects")
            .join(".versions")
            .join("f-file")
            .join("v0001.csv");
        fs::create_dir_all(version_file.parent().expect("version parent"))
            .expect("create version directory");
        fs::write(&version_file, b"old-data").expect("write version file");
        connection
            .execute(
                "INSERT INTO file_versions(\
                   id,file_id,version_no,relative_path,hash,size_bytes\
                 ) VALUES('v-file','f-file',1,\
                   'projects/.versions/f-file/v0001.csv','hash-old',8)",
                [],
            )
            .expect("insert version");
        connection
            .execute(
                "INSERT INTO experiment_files(experiment_id,managed_file_id)\
                 VALUES('e-file','f-file')",
                [],
            )
            .expect("insert experiment file relation");
        drop(connection);

        delete_managed_file(root, &pool, "f-file").expect("delete managed file");
        let connection = pool.get().expect("connection after delete");
        let file_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM managed_files WHERE id='f-file'",
                [],
                |row| row.get(0),
            )
            .expect("file count");
        let relation_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM experiment_files WHERE managed_file_id='f-file'",
                [],
                |row| row.get(0),
            )
            .expect("relation count");
        let trash_id: String = connection
            .query_row(
                "SELECT id FROM trash_items WHERE entity_type='managed_file' AND entity_id='f-file'",
                [],
                |row| row.get(0),
            )
            .expect("trash id");
        assert_eq!(file_count, 0);
        assert_eq!(relation_count, 0);
        assert!(!active_file.exists());
        assert!(!version_file.exists());
        drop(connection);

        restore_many(root, &pool, &[trash_id]).expect("restore managed file");
        let connection = pool.get().expect("connection after restore");
        let file_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM managed_files WHERE id='f-file'",
                [],
                |row| row.get(0),
            )
            .expect("restored file count");
        let version_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM file_versions WHERE file_id='f-file'",
                [],
                |row| row.get(0),
            )
            .expect("restored version count");
        let relation_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM experiment_files WHERE managed_file_id='f-file'",
                [],
                |row| row.get(0),
            )
            .expect("restored relation count");
        assert_eq!(file_count, 1);
        assert_eq!(version_count, 1);
        assert_eq!(relation_count, 1);
        assert_eq!(
            fs::read(active_file).expect("restored file"),
            b"current-data"
        );
        assert_eq!(
            fs::read(version_file).expect("restored version"),
            b"old-data"
        );
    }

    #[test]
    fn quick_capture_trash_round_trip_preserves_text_and_status() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path();
        let pool = create_pool(root).expect("database pool");
        let connection = pool.get().expect("database connection");
        connection
            .execute(
                "INSERT INTO quick_captures(\
                   id,content,category,processed,processed_at,updated_at\
                 ) VALUES('capture-1','实验灵感\n检查湿度响应','experiment',1,datetime('now'),datetime('now'))",
                [],
            )
            .expect("insert quick capture");
        drop(connection);

        delete_quick_capture(&pool, "capture-1").expect("delete quick capture");
        let connection = pool.get().expect("connection after delete");
        let capture_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM quick_captures WHERE id='capture-1'",
                [],
                |row| row.get(0),
            )
            .expect("capture count");
        let trash_id: String = connection
            .query_row(
                "SELECT id FROM trash_items WHERE entity_type='quick_capture' AND entity_id='capture-1'",
                [],
                |row| row.get(0),
            )
            .expect("trash id");
        assert_eq!(capture_count, 0);
        drop(connection);

        restore_many(root, &pool, &[trash_id]).expect("restore quick capture");
        let connection = pool.get().expect("connection after restore");
        let restored: (String, String, i64) = connection
            .query_row(
                "SELECT content,category,processed FROM quick_captures WHERE id='capture-1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("restored quick capture");
        assert_eq!(restored.0, "实验灵感\n检查湿度响应");
        assert_eq!(restored.1, "experiment");
        assert_eq!(restored.2, 1);
    }

    #[test]
    fn literature_trash_round_trip_restores_pdf_and_relations() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path();
        let pool = create_pool(root).expect("database pool");
        let connection = pool.get().expect("database connection");
        connection
            .execute(
                "INSERT INTO projects(id,name,goal,description,status,priority)\
                 VALUES('p-lit','Demo','Goal','Description','active',3)",
                [],
            )
            .expect("insert project");
        connection
            .execute("INSERT INTO tags(id,name) VALUES('tag-lit','sensor')", [])
            .expect("insert tag");
        connection
            .execute(
                "INSERT INTO literature_folders(id,name,parent_id,position)\
                 VALUES('folder-lit','Demo Folder',NULL,0)",
                [],
            )
            .expect("insert literature folder");
        let pdf_path = root.join("knowledge").join("literature").join("demo.pdf");
        fs::create_dir_all(pdf_path.parent().expect("pdf parent"))
            .expect("create literature directory");
        fs::write(&pdf_path, b"%PDF-1.4 demo").expect("write pdf");
        connection
            .execute(
                "INSERT INTO literature(id,title,first_author,file_path,folder_id)\
                 VALUES('lit-1','Demo Paper','Alice','knowledge/literature/demo.pdf','folder-lit')",
                [],
            )
            .expect("insert literature");
        connection
            .execute(
                "INSERT INTO literature_tags(literature_id,tag_id) VALUES('lit-1','tag-lit')",
                [],
            )
            .expect("insert literature tag");
        connection
            .execute(
                "INSERT INTO literature_projects(literature_id,project_id) VALUES('lit-1','p-lit')",
                [],
            )
            .expect("insert literature project");
        connection
            .execute(
                "INSERT INTO knowledge_cards(id,title,source_literature_id)\
                 VALUES('card-lit','Card','lit-1')",
                [],
            )
            .expect("insert knowledge card");
        drop(connection);

        delete_literature(root, &pool, "lit-1").expect("delete literature");
        let connection = pool.get().expect("connection after delete");
        let literature_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM literature WHERE id='lit-1'",
                [],
                |row| row.get(0),
            )
            .expect("literature count");
        let card_source: Option<String> = connection
            .query_row(
                "SELECT source_literature_id FROM knowledge_cards WHERE id='card-lit'",
                [],
                |row| row.get(0),
            )
            .expect("knowledge card source");
        let trash_id: String = connection
            .query_row(
                "SELECT id FROM trash_items WHERE entity_type='literature' AND entity_id='lit-1'",
                [],
                |row| row.get(0),
            )
            .expect("trash id");
        assert_eq!(literature_count, 0);
        assert!(card_source.is_none());
        assert!(!pdf_path.exists());
        connection
            .execute("DELETE FROM literature_folders WHERE id='folder-lit'", [])
            .expect("delete original literature folder");
        drop(connection);

        restore_many(root, &pool, &[trash_id]).expect("restore literature");
        let connection = pool.get().expect("connection after restore");
        let literature_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM literature WHERE id='lit-1'",
                [],
                |row| row.get(0),
            )
            .expect("restored literature count");
        let tag_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM literature_tags WHERE literature_id='lit-1'",
                [],
                |row| row.get(0),
            )
            .expect("restored tag relation");
        let project_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM literature_projects WHERE literature_id='lit-1'",
                [],
                |row| row.get(0),
            )
            .expect("restored project relation");
        let card_source: Option<String> = connection
            .query_row(
                "SELECT source_literature_id FROM knowledge_cards WHERE id='card-lit'",
                [],
                |row| row.get(0),
            )
            .expect("restored knowledge card source");
        let folder_id: Option<String> = connection
            .query_row(
                "SELECT folder_id FROM literature WHERE id='lit-1'",
                [],
                |row| row.get(0),
            )
            .expect("restored literature folder");
        assert_eq!(literature_count, 1);
        assert_eq!(tag_count, 1);
        assert_eq!(project_count, 1);
        assert_eq!(card_source.as_deref(), Some("lit-1"));
        assert!(folder_id.is_none());
        assert_eq!(fs::read(pdf_path).expect("restored pdf"), b"%PDF-1.4 demo");
    }

    /// 项目快照必须覆盖所有"随项目被级联删除"的子表。
    ///
    /// 断言从真实 schema 反推，而不是依赖另一份手写清单：以后新增一张
    /// `ON DELETE CASCADE` 指向项目侧表的表却忘记加进快照时，失败信息会直接
    /// 点名是哪张表，而不是等用户"删除项目 → 回收站恢复"之后才发现关联数据没了。
    #[test]
    fn project_snapshot_covers_every_cascading_child_table() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let pool = create_pool(directory.path()).expect("database pool");
        let connection = pool.get().expect("database connection");

        // 迁移 024 之后竞赛已与项目解耦：`project_competition_files` 退化为只读的
        // 历史数据源（内容已迁入 competition_files），不再随项目删除，故豁免。
        const LEGACY_FROZEN_TABLES: [&str; 1] = ["project_competition_files"];

        let queries = snapshot_queries();
        let snapshotted = queries
            .iter()
            .map(|(table, _)| *table)
            .collect::<std::collections::HashSet<_>>();
        let restored = restore_order()
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(
            snapshotted, restored,
            "项目快照表与恢复顺序表必须一一对应，否则会出现\"快照了却没有回插\""
        );

        let tables = {
            let mut statement = connection
                .prepare(
                    "SELECT name FROM sqlite_master \
                     WHERE type='table' AND name NOT LIKE 'sqlite_%' \
                       AND name <> 'schema_migrations'",
                )
                .expect("prepare table list");
            statement
                .query_map([], |row| row.get::<_, String>(0))
                .expect("query table list")
                .collect::<Result<Vec<_>, _>>()
                .expect("collect table list")
        };

        let mut missing = Vec::new();
        for table in &tables {
            let pragma = format!(
                "PRAGMA foreign_key_list(\"{}\")",
                table.replace('"', "\"\"")
            );
            let mut statement = connection.prepare(&pragma).expect("prepare foreign keys");
            let mut rows = statement.query([]).expect("query foreign keys");
            while let Some(row) = rows.next().expect("read foreign key") {
                // 列序：id, seq, table, from, to, on_update, on_delete, match
                let parent: String = row.get(2).expect("parent table");
                let on_delete: String = row.get(6).expect("on delete action");
                if on_delete.eq_ignore_ascii_case("CASCADE")
                    && snapshotted.contains(parent.as_str())
                    && !snapshotted.contains(table.as_str())
                    && !LEGACY_FROZEN_TABLES.contains(&table.as_str())
                {
                    missing.push(format!("{table} -> {parent}"));
                }
            }
        }
        missing.sort();
        missing.dedup();
        assert!(
            missing.is_empty(),
            "以下级联子表未纳入项目回收站快照，删除项目后恢复会丢失它们：{missing:?}"
        );
    }
}
