use crate::{
    db::DbPool,
    models::*,
    services::{
        archive, diagnostics, import_tree,
        path_operation::{self, PathEntityKind},
        storage,
        task_control::TaskLease,
        trash, workspace,
    },
    state::AppState,
};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    time::{Instant, UNIX_EPOCH},
};
use tauri::{AppHandle, Emitter, State};
use uuid::Uuid;
use walkdir::WalkDir;

const FILE_VERSION_RETENTION: i64 = 3;
const DEFAULT_FILE_PAGE_SIZE: i64 = 50;
const MAX_FILE_PAGE_SIZE: i64 = 200;

fn is_transient_project_file_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    name.starts_with("~$")
        || (lower.starts_with("~wr") && lower.ends_with(".tmp"))
        || (lower.starts_with(".~lock.") && name.ends_with('#'))
        || matches!(lower.as_str(), "thumbs.db" | "desktop.ini" | ".ds_store")
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileOperationJournal {
    operation_id: String,
    file_id: String,
    target_relative: String,
    staged_relative: String,
    rollback_relative: Option<String>,
    new_hash: String,
    created_version_relatives: Vec<String>,
}

struct FileReplacement<'a> {
    file_id: &'a str,
    source: &'a Path,
    target: &'a Path,
    old_hash: &'a str,
    new_hash: &'a str,
    create_new_version: bool,
}

struct VersionCandidate {
    path: PathBuf,
    hash: String,
    size: i64,
}

struct PreparedVersion {
    id: String,
    file_id: String,
    version_no: i64,
    relative_path: String,
    hash: String,
    size: i64,
}

fn map_file(row: &rusqlite::Row<'_>) -> rusqlite::Result<ManagedFile> {
    Ok(ManagedFile {
        id: row.get(0)?,
        project_id: row.get(1)?,
        category: row.get(2)?,
        folder_id: row.get(3)?,
        display_name: row.get(4)?,
        relative_path: row.get(5)?,
        extension: row.get(6)?,
        size_bytes: row.get(7)?,
        version_count: row.get(8)?,
        current_hash: row.get(9)?,
        modified_at: row.get(10)?,
        created_at: row.get(11)?,
    })
}

fn map_file_list_item(row: &rusqlite::Row<'_>) -> rusqlite::Result<ManagedFileListItem> {
    Ok(ManagedFileListItem {
        id: row.get(0)?,
        category: row.get(1)?,
        folder_id: row.get(2)?,
        display_name: row.get(3)?,
        extension: row.get(4)?,
        size_bytes: row.get(5)?,
        version_count: row.get(6)?,
        modified_at: row.get(7)?,
    })
}

fn normalize_file_page(offset: Option<i64>, limit: Option<i64>) -> Result<(i64, i64), String> {
    let offset = offset.unwrap_or(0);
    let limit = limit.unwrap_or(DEFAULT_FILE_PAGE_SIZE);
    if offset < 0 {
        return Err("文件列表 offset 不能小于 0".into());
    }
    if !(1..=MAX_FILE_PAGE_SIZE).contains(&limit) {
        return Err(format!(
            "文件列表 limit 必须在 1 到 {MAX_FILE_PAGE_SIZE} 之间"
        ));
    }
    Ok((offset, limit))
}

#[tauri::command]
pub fn managed_files_list(
    state: State<'_, AppState>,
    project_id: String,
    category: String,
) -> Result<Vec<ManagedFile>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    validate_project(&connection, &project_id)?;
    if !category.is_empty() {
        validate_category(&connection, &project_id, &category)?;
    }
    let mut statement = connection
        .prepare(
            "SELECT id,project_id,category,folder_id,display_name,relative_path,extension,
                    size_bytes,version_count,current_hash,modified_at,created_at
             FROM managed_files
             WHERE project_id=?1 AND (?2='' OR category=?2)
             ORDER BY display_name COLLATE NOCASE,id",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map(params![project_id, category], map_file)
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn managed_files_folder_list(
    state: State<'_, AppState>,
    project_id: String,
    category: String,
    folder_id: Option<String>,
) -> Result<Vec<ManagedFile>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    validate_project(&connection, &project_id)?;
    validate_category(&connection, &project_id, &category)?;
    if category == "literature" && folder_id.is_some() {
        return Err("文献分类使用知识库文件夹层级，不能创建项目文件夹".into());
    }
    validate_project_folder_context(&connection, &project_id, &category, folder_id.as_deref())?;
    let mut statement = connection
        .prepare(
            "SELECT id,project_id,category,folder_id,display_name,relative_path,extension,
                    size_bytes,version_count,current_hash,modified_at,created_at
             FROM managed_files
             WHERE project_id=?1 AND category=?2 AND folder_id IS ?3
             ORDER BY display_name COLLATE NOCASE,id",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map(params![project_id, category, folder_id], map_file)
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn managed_files_folder_page(
    state: State<'_, AppState>,
    project_id: String,
    category: String,
    folder_id: Option<String>,
    offset: Option<i64>,
    limit: Option<i64>,
) -> Result<ManagedFilePage, String> {
    let started = Instant::now();
    let (offset, limit) = normalize_file_page(offset, limit)?;
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    validate_project(&connection, &project_id)?;
    validate_category(&connection, &project_id, &category)?;
    if category == "literature" && folder_id.is_some() {
        return Err("文献分类使用知识库文件夹层级，不能创建项目文件夹".into());
    }
    validate_project_folder_context(&connection, &project_id, &category, folder_id.as_deref())?;

    let total: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM managed_files
             WHERE project_id=?1 AND category=?2 AND folder_id IS ?3",
            params![project_id, category, folder_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            "SELECT id,category,folder_id,display_name,extension,size_bytes,version_count,modified_at
             FROM managed_files
             WHERE project_id=?1 AND category=?2 AND folder_id IS ?3
             ORDER BY display_name COLLATE NOCASE,id
             LIMIT ?4 OFFSET ?5",
        )
        .map_err(|error| error.to_string())?;
    let items = statement
        .query_map(
            params![project_id, category, folder_id, limit, offset],
            map_file_list_item,
        )
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    let returned = items.len() as i64;
    drop(statement);
    drop(connection);
    let elapsed_ms = started.elapsed().as_millis();
    if elapsed_ms >= 250 {
        diagnostics::record_log(
            &pool,
            "warn",
            "performance",
            "项目文件分页查询耗时偏高",
            serde_json::json!({
                "command": "managed_files_folder_page",
                "offset": offset,
                "limit": limit,
                "returned": returned,
                "total": total,
                "elapsedMs": elapsed_ms,
            }),
        );
    }
    Ok(ManagedFilePage {
        items,
        total,
        offset,
        limit,
        has_more: offset.saturating_add(returned) < total,
    })
}

#[tauri::command]
pub fn managed_file_get(state: State<'_, AppState>, id: String) -> Result<ManagedFile, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    query_file(&connection, &id)
}

#[tauri::command]
pub fn project_file_categories_list(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Vec<ProjectFileCategory>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    validate_project(&connection, &project_id)?;

    let literature_file_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM managed_files WHERE project_id=?1 AND category='literature'",
            params![project_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    let mut categories = vec![ProjectFileCategory {
        project_id: project_id.clone(),
        category_key: "literature".into(),
        display_name: "文献资料".into(),
        is_system: true,
        file_count: literature_file_count,
        folder_count: 0,
        created_at: String::new(),
        updated_at: String::new(),
    }];

    let mut statement = connection
        .prepare(
            "SELECT c.project_id,c.category_key,c.display_name,
                    (SELECT COUNT(*) FROM managed_files m
                     WHERE m.project_id=c.project_id AND m.category=c.category_key),
                    (SELECT COUNT(*) FROM project_file_folders f
                     WHERE f.project_id=c.project_id AND f.category=c.category_key),
                    c.created_at,c.updated_at
             FROM project_file_categories c
             WHERE c.project_id=?1 AND c.is_hidden=0
             ORDER BY c.display_name COLLATE NOCASE,c.category_key",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map(params![project_id], |row| {
            Ok(ProjectFileCategory {
                project_id: row.get(0)?,
                category_key: row.get(1)?,
                display_name: row.get(2)?,
                is_system: false,
                file_count: row.get(3)?,
                folder_count: row.get(4)?,
                created_at: row.get(5)?,
                updated_at: row.get(6)?,
            })
        })
        .map_err(|error| error.to_string())?;
    categories.extend(
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?,
    );
    Ok(categories)
}

#[tauri::command]
pub fn project_file_category_create(
    state: State<'_, AppState>,
    input: ProjectFileCategoryCreateInput,
) -> Result<ProjectFileCategory, String> {
    let _operation = state.operation_guard();
    let name = workspace::validate_component(&input.name, "分类名称")?;
    if name.eq_ignore_ascii_case("literature") || name == "文献资料" {
        return Err("“文献资料”是系统固定分类，不能重复创建".into());
    }
    let root = state.data_root();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    validate_project(&connection, &input.project_id)?;
    let duplicate: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM project_file_categories
             WHERE project_id=?1 AND display_name=?2 COLLATE NOCASE",
            params![input.project_id, name],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if duplicate > 0 {
        return Err("当前项目中已经存在同名分类".into());
    }

    let category_key = format!("custom_{}", Uuid::new_v4().simple());
    let short = category_key
        .strip_prefix("custom_")
        .unwrap_or(&category_key)
        .chars()
        .take(8)
        .collect::<String>();
    let suffix = format!(" [{short}]");
    let max_units = 96usize.saturating_sub(suffix.encode_utf16().count());
    let mut clipped = String::new();
    let mut units = 0usize;
    for ch in name.chars() {
        let next = ch.len_utf16();
        if units + next > max_units {
            break;
        }
        clipped.push(ch);
        units += next;
    }
    let storage_name = format!("{}{suffix}", clipped.trim_end_matches([' ', '.']));
    let storage_name = workspace::validate_component(&storage_name, "分类存储目录")?;
    let project_storage = workspace::project_storage_name_from_db(&connection, &input.project_id)?;
    let target = workspace::project_root(&root, &project_storage).join(&storage_name);
    if target.exists() {
        return Err("分类存储目录已经存在，请重试".into());
    }
    fs::create_dir_all(&target).map_err(|error| format!("创建分类目录失败：{error}"))?;
    let position: i64 = connection
        .query_row(
            "SELECT COALESCE(MAX(position),0)+1
             FROM project_file_categories
             WHERE project_id=?1 AND is_hidden=0",
            params![input.project_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if let Err(error) = connection.execute(
        "INSERT INTO project_file_categories(
           project_id,category_key,display_name,storage_name,position
         ) VALUES(?1,?2,?3,?4,?5)",
        params![input.project_id, category_key, name, storage_name, position],
    ) {
        let _ = fs::remove_dir(&target);
        return Err(format!("保存分类失败：{error}"));
    }
    query_project_file_category(&connection, &input.project_id, &category_key)
}

fn category_storage_name_for_display(category_key: &str, name: &str) -> Result<String, String> {
    let suffix = category_key
        .strip_prefix("custom_")
        .map(|value| value.chars().take(8).collect::<String>())
        .filter(|value| !value.is_empty())
        .map(|short| format!(" [{short}]"))
        .unwrap_or_default();
    let max_units = 96usize.saturating_sub(suffix.encode_utf16().count());
    let mut clipped = String::new();
    let mut units = 0usize;
    for ch in name.chars() {
        let next = ch.len_utf16();
        if units + next > max_units {
            break;
        }
        clipped.push(ch);
        units += next;
    }
    let storage_name = format!("{}{suffix}", clipped.trim_end_matches([' ', '.']));
    workspace::validate_component(&storage_name, "分类存储目录")
}

fn rename_project_file_category(
    root: &Path,
    pool: &DbPool,
    project_id: &str,
    category_key: &str,
    requested_name: &str,
) -> Result<ProjectFileCategory, String> {
    if category_key == "literature" {
        return Err("“文献资料”是系统固定分类，不能重命名".into());
    }
    let name = workspace::validate_component(requested_name, "分类名称")?;
    if name == "文献资料" || name.eq_ignore_ascii_case("literature") {
        return Err("分类名称不能与系统“文献资料”重复".into());
    }

    let mut connection = pool.get().map_err(|error| error.to_string())?;
    validate_project(&connection, project_id)?;
    validate_category(&connection, project_id, category_key)?;
    let (current_display_name, current_storage_name): (String, String) = connection
        .query_row(
            "SELECT display_name,storage_name FROM project_file_categories
             WHERE project_id=?1 AND category_key=?2 AND is_hidden=0",
            params![project_id, category_key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|error| error.to_string())?;
    if current_display_name == name {
        return query_project_file_category(&connection, project_id, category_key);
    }

    let duplicate_name: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM project_file_categories
             WHERE project_id=?1 AND category_key<>?2
               AND display_name=?3 COLLATE NOCASE",
            params![project_id, category_key, name],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if duplicate_name > 0 {
        return Err("当前项目中已经存在同名分类".into());
    }

    let new_storage_name = category_storage_name_for_display(category_key, &name)?;
    let duplicate_storage: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM project_file_categories
             WHERE project_id=?1 AND category_key<>?2
               AND storage_name=?3 COLLATE NOCASE",
            params![project_id, category_key, new_storage_name],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if duplicate_storage > 0 {
        return Err("新的分类存储目录与现有分类冲突，请换一个名称".into());
    }

    let project_storage = workspace::project_storage_name_from_db(&connection, project_id)?;
    let project_root = workspace::project_root(root, &project_storage);
    let source = project_root.join(&current_storage_name);
    let target = project_root.join(&new_storage_name);
    if !source.is_dir() {
        return Err(format!(
            "分类物理目录不存在，无法重命名：{}",
            source.display()
        ));
    }
    let path_changed = source != target;
    if path_changed && target.exists() {
        return Err(format!(
            "项目物理目录中已经存在“{}”，请先处理该目录",
            target.display()
        ));
    }

    let old_relative = storage::relative_string(root, &source)?;
    let new_relative = storage::relative_string(root, &target)?;
    if path_changed {
        storage::move_path(&source, &target)?;
    }

    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    let database_result = (|| -> Result<(), String> {
        let changed = transaction
            .execute(
                "UPDATE project_file_categories
                 SET display_name=?3,storage_name=?4,updated_at=datetime('now')
                 WHERE project_id=?1 AND category_key=?2 AND is_hidden=0",
                params![project_id, category_key, name, new_storage_name],
            )
            .map_err(|error| {
                if error.to_string().contains("UNIQUE") {
                    "当前项目中已经存在同名分类或存储目录".to_string()
                } else {
                    error.to_string()
                }
            })?;
        if changed != 1 {
            return Err("系统内部分类不能重命名".into());
        }

        let affected = {
            let mut statement = transaction
                .prepare(
                    "SELECT id,relative_path FROM managed_files
                     WHERE project_id=?1 AND category=?2",
                )
                .map_err(|error| error.to_string())?;
            let rows = statement
                .query_map(params![project_id, category_key], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(|error| error.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| error.to_string())?;
            drop(statement);
            rows
        };
        for (file_id, relative_path) in affected {
            let suffix = relative_path
                .strip_prefix(&old_relative)
                .ok_or_else(|| format!("受管文件路径不在当前分类目录中：{relative_path}"))?;
            let updated = format!("{new_relative}{suffix}");
            transaction
                .execute(
                    "UPDATE managed_files
                     SET relative_path=?2,updated_at=datetime('now')
                     WHERE id=?1",
                    params![file_id, updated],
                )
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    })();

    if let Err(error) = database_result {
        let _ = transaction.rollback();
        if path_changed {
            let rollback = storage::move_path(&target, &source);
            return Err(match rollback {
                Ok(()) => format!("重命名分类记录失败，物理目录已恢复：{error}"),
                Err(rollback_error) => {
                    format!("重命名分类记录失败：{error}；目录回滚失败：{rollback_error}")
                }
            });
        }
        return Err(error);
    }

    if let Err(error) = transaction.commit() {
        if path_changed {
            let rollback = storage::move_path(&target, &source);
            return Err(match rollback {
                Ok(()) => format!("提交分类重命名失败，物理目录已恢复：{error}"),
                Err(rollback_error) => {
                    format!("提交分类重命名失败：{error}；目录回滚失败：{rollback_error}")
                }
            });
        }
        return Err(error.to_string());
    }
    query_project_file_category(&connection, project_id, category_key)
}

#[tauri::command]
pub fn project_file_category_rename(
    state: State<'_, AppState>,
    input: ProjectFileCategoryRenameInput,
) -> Result<ProjectFileCategory, String> {
    let _operation = state.operation_guard();
    let root = state.data_root();
    let pool = state.pool();
    rename_project_file_category(
        &root,
        &pool,
        &input.project_id,
        &input.category_key,
        &input.name,
    )
}

#[tauri::command]
pub fn project_file_category_delete(
    state: State<'_, AppState>,
    project_id: String,
    category_key: String,
) -> Result<i64, String> {
    if category_key == "literature" {
        return Err("“文献资料”是系统固定分类，不能删除".into());
    }
    let _operation = state.operation_guard();
    let root = state.data_root();
    let pool = state.pool();
    let (storage_name, category_root, file_ids) = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        validate_project(&connection, &project_id)?;
        validate_category(&connection, &project_id, &category_key)?;
        let storage_name: String = connection
            .query_row(
                "SELECT storage_name FROM project_file_categories
                 WHERE project_id=?1 AND category_key=?2 AND is_hidden=0",
                params![project_id, category_key],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        let project_storage = workspace::project_storage_name_from_db(&connection, &project_id)?;
        let category_root = workspace::project_root(&root, &project_storage).join(&storage_name);
        let mut statement = connection
            .prepare(
                "SELECT id FROM managed_files
                 WHERE project_id=?1 AND category=?2
                 ORDER BY display_name COLLATE NOCASE,id",
            )
            .map_err(|error| error.to_string())?;
        let file_ids = statement
            .query_map(params![project_id, category_key], |row| {
                row.get::<_, String>(0)
            })
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        (storage_name, category_root, file_ids)
    };

    ensure_category_has_no_unmanaged_files(
        &pool,
        &root,
        &project_id,
        &category_key,
        &category_root,
    )?;

    let mut deleted = 0i64;
    for file_id in &file_ids {
        trash::delete_managed_file(&root, &pool, file_id)?;
        deleted += 1;
    }

    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    transaction
        .execute(
            "DELETE FROM project_file_folders WHERE project_id=?1 AND category=?2",
            params![project_id, category_key],
        )
        .map_err(|error| error.to_string())?;
    let removed = transaction
        .execute(
            "DELETE FROM project_file_categories WHERE project_id=?1 AND category_key=?2",
            params![project_id, category_key],
        )
        .map_err(|error| error.to_string())?;
    if removed != 1 {
        return Err("分类不存在或已经被删除".into());
    }
    if category_key == "code_models" {
        transaction
            .execute(
                "INSERT OR IGNORE INTO project_file_categories(
                   project_id,category_key,display_name,storage_name,position,is_hidden
                 ) VALUES(?1,'code_models','__竞赛代码附件','竞赛代码附件',900,1)",
                params![project_id],
            )
            .map_err(|error| error.to_string())?;
    } else if category_key == "project_materials" {
        transaction
            .execute(
                "INSERT OR IGNORE INTO project_file_categories(
                   project_id,category_key,display_name,storage_name,position,is_hidden
                 ) VALUES(?1,'project_materials','__竞赛证书附件','竞赛证书附件',910,1)",
                params![project_id],
            )
            .map_err(|error| error.to_string())?;
    }
    transaction.commit().map_err(|error| error.to_string())?;
    if category_root.exists() {
        // 逐个文件入回收站需要几秒，期间可能有外部进程（资源管理器、同步盘、Office
        // 自动保存）把新文件写进这个目录。删除目录前重新校验一次，避免把刚出现的
        // 未登记文件一起删掉；复查失败时保留目录，并让用户在通知里看到原因。
        match ensure_category_has_no_unmanaged_files(
            &pool,
            &root,
            &project_id,
            &category_key,
            &category_root,
        ) {
            Ok(()) => {
                if let Err(error) = fs::remove_dir_all(&category_root) {
                    diagnostics::record_log(
                        &pool,
                        "warn",
                        "managed_files",
                        "文件分类已删除，但空目录清理失败",
                        serde_json::json!({
                            "projectId": project_id,
                            "category": category_key,
                            "storageName": storage_name,
                            "error": error.to_string(),
                        }),
                    );
                }
            }
            Err(error) => {
                diagnostics::record_log(
                    &pool,
                    "warn",
                    "managed_files",
                    "文件分类已删除，但目录复查未通过，已保留目录",
                    serde_json::json!({
                        "projectId": project_id,
                        "category": category_key,
                        "storageName": storage_name,
                        "reason": error,
                    }),
                );
                if let Ok(connection) = pool.get() {
                    let _ = connection.execute(
                        "INSERT INTO notifications(id,title,body,category)\
                         VALUES(?1,'分类目录已保留',?2,'managed_files_cleanup')",
                        params![Uuid::new_v4().to_string(), error],
                    );
                }
            }
        }
    }
    Ok(deleted)
}

fn query_project_file_category(
    connection: &rusqlite::Connection,
    project_id: &str,
    category_key: &str,
) -> Result<ProjectFileCategory, String> {
    connection
        .query_row(
            "SELECT c.project_id,c.category_key,c.display_name,
                    (SELECT COUNT(*) FROM managed_files m
                     WHERE m.project_id=c.project_id AND m.category=c.category_key),
                    (SELECT COUNT(*) FROM project_file_folders f
                     WHERE f.project_id=c.project_id AND f.category=c.category_key),
                    c.created_at,c.updated_at
             FROM project_file_categories c
             WHERE c.project_id=?1 AND c.category_key=?2",
            params![project_id, category_key],
            |row| {
                Ok(ProjectFileCategory {
                    project_id: row.get(0)?,
                    category_key: row.get(1)?,
                    display_name: row.get(2)?,
                    is_system: false,
                    file_count: row.get(3)?,
                    folder_count: row.get(4)?,
                    created_at: row.get(5)?,
                    updated_at: row.get(6)?,
                })
            },
        )
        .map_err(|error| error.to_string())
}

fn ensure_category_has_no_unmanaged_files(
    pool: &DbPool,
    root: &Path,
    project_id: &str,
    category: &str,
    category_root: &Path,
) -> Result<(), String> {
    if !category_root.exists() {
        return Ok(());
    }
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare("SELECT relative_path FROM managed_files WHERE project_id=?1 AND category=?2")
        .map_err(|error| error.to_string())?;
    let tracked = statement
        .query_map(params![project_id, category], |row| row.get::<_, String>(0))
        .map_err(|error| error.to_string())?
        .map(|item| {
            item.map_err(|error| error.to_string())
                .and_then(|relative| storage::resolve_relative(root, &relative))
        })
        .collect::<Result<HashSet<_>, _>>()?;
    for entry in WalkDir::new(category_root).min_depth(1).follow_links(false) {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry.file_type().is_file() && !tracked.contains(entry.path()) {
            return Err(format!(
                "分类目录中存在未被应用管理的本地文件“{}”，为防止误删已中止删除。请先处理该文件。",
                entry.path().display()
            ));
        }
        if entry.file_type().is_symlink() {
            return Err(format!(
                "分类目录中存在符号链接“{}”，为防止误删已中止删除。",
                entry.path().display()
            ));
        }
    }
    Ok(())
}

#[tauri::command]
pub fn project_file_folders_list(
    state: State<'_, AppState>,
    project_id: String,
    category: String,
) -> Result<Vec<ProjectFileFolder>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    validate_project(&connection, &project_id)?;
    validate_project_folder_category(&connection, &project_id, &category)?;
    let mut statement = connection
        .prepare(
            "SELECT f.id,f.project_id,f.category,f.name,f.parent_id,f.position,
                    COALESCE(m.direct_count,0),f.created_at,f.updated_at
             FROM project_file_folders f
             LEFT JOIN (
               SELECT project_id,category,folder_id,COUNT(*) AS direct_count
               FROM managed_files
               WHERE project_id=?1 AND category=?2 AND folder_id IS NOT NULL
               GROUP BY project_id,category,folder_id
             ) m ON m.folder_id=f.id AND m.project_id=f.project_id AND m.category=f.category
             WHERE f.project_id=?1 AND f.category=?2
             ORDER BY f.parent_id,f.name COLLATE NOCASE,f.id",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map(params![project_id, category], |row| {
            Ok(ProjectFileFolder {
                id: row.get(0)?,
                project_id: row.get(1)?,
                category: row.get(2)?,
                name: row.get(3)?,
                parent_id: row.get(4)?,
                position: row.get(5)?,
                direct_file_count: row.get(6)?,
                total_file_count: 0,
                child_count: 0,
                created_at: row.get(7)?,
                updated_at: row.get(8)?,
            })
        })
        .map_err(|error| error.to_string())?;
    let mut folders = rows
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    drop(statement);

    let direct_counts = folders
        .iter()
        .map(|folder| (folder.id.clone(), folder.direct_file_count))
        .collect::<HashMap<_, _>>();
    let mut children: HashMap<String, Vec<String>> = HashMap::new();
    for folder in &folders {
        if let Some(parent_id) = &folder.parent_id {
            children
                .entry(parent_id.clone())
                .or_default()
                .push(folder.id.clone());
        }
    }
    let mut memo = HashMap::new();
    for folder in &mut folders {
        folder.child_count = children
            .get(&folder.id)
            .map_or(0, |items| items.len() as i64);
        folder.total_file_count = project_folder_total_count(
            &folder.id,
            &direct_counts,
            &children,
            &mut memo,
            &mut HashSet::new(),
        );
    }
    Ok(folders)
}

#[tauri::command]
pub fn project_file_folder_create(
    state: State<'_, AppState>,
    project_id: String,
    category: String,
    parent_id: Option<String>,
    name: String,
) -> Result<ProjectFileFolder, String> {
    let _operation = state.operation_guard();
    let name = workspace::validate_component(&name, "文件夹名称")?;
    let root = state.data_root();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    validate_project(&connection, &project_id)?;
    validate_project_folder_category(&connection, &project_id, &category)?;
    validate_project_folder_context(&connection, &project_id, &category, parent_id.as_deref())?;

    let storage_name = workspace::project_storage_name_from_db(&connection, &project_id)?;
    let parent_path = project_folder_path(
        &connection,
        &root,
        &storage_name,
        &project_id,
        &category,
        parent_id.as_deref(),
    )?;
    let target = parent_path.join(&name);
    if target.exists() {
        return Err(format!("当前目录中已存在名为“{name}”的文件夹或文件"));
    }
    fs::create_dir_all(&target).map_err(|error| format!("创建文件夹失败：{error}"))?;

    let id = Uuid::new_v4().to_string();
    let position: i64 = connection
        .query_row(
            "SELECT COALESCE(MAX(position),-1)+1
             FROM project_file_folders
             WHERE project_id=?1 AND category=?2 AND parent_id IS ?3",
            params![project_id, category, parent_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if let Err(error) = connection.execute(
        "INSERT INTO project_file_folders(
           id,project_id,category,name,parent_id,position
         ) VALUES(?1,?2,?3,?4,?5,?6)",
        params![id, project_id, category, name, parent_id, position],
    ) {
        let _ = fs::remove_dir(&target);
        return Err(format!("保存文件夹记录失败：{error}"));
    }
    query_project_folder(&connection, &id)
}

#[tauri::command]
pub fn project_file_folder_reveal(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let root = state.data_root();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let (project_id, category): (String, String) = connection
        .query_row(
            "SELECT project_id,category FROM project_file_folders WHERE id=?1",
            params![&id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "项目文件夹不存在".to_string())?;
    let storage_name = workspace::project_storage_name_from_db(&connection, &project_id)?;
    let path = project_folder_path(
        &connection,
        &root,
        &storage_name,
        &project_id,
        &category,
        Some(&id),
    )?;
    reveal_existing_path(&path)
}

#[tauri::command]
pub fn project_file_folder_rename(
    state: State<'_, AppState>,
    id: String,
    name: String,
) -> Result<ProjectFileFolder, String> {
    let _operation = state.operation_guard();
    let name = workspace::validate_component(&name, "文件夹名称")?;
    let root = state.data_root();
    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let folder = query_project_folder(&connection, &id)?;
    if folder.name == name {
        return Ok(folder);
    }
    let storage_name = workspace::project_storage_name_from_db(&connection, &folder.project_id)?;
    let source = project_folder_path(
        &connection,
        &root,
        &storage_name,
        &folder.project_id,
        &folder.category,
        Some(&folder.id),
    )?;
    if !source.is_dir() {
        return Err("文件夹物理路径不存在，无法重命名".into());
    }
    let parent = source
        .parent()
        .ok_or_else(|| "文件夹父目录无效".to_string())?;
    let target = parent.join(&name);
    if target.exists() {
        return Err(format!("当前目录中已存在名为“{name}”的文件夹或文件"));
    }
    storage::move_path(&source, &target)?;
    let old_relative = storage::relative_string(&root, &source)?;
    let new_relative = storage::relative_string(&root, &target)?;

    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    let database_result = (|| -> Result<(), String> {
        transaction
            .execute(
                "UPDATE project_file_folders
                 SET name=?2,updated_at=datetime('now')
                 WHERE id=?1",
                params![id, name],
            )
            .map_err(|error| error.to_string())?;

        let affected = {
            let mut statement = transaction
                .prepare(
                    "SELECT id,relative_path FROM managed_files
                     WHERE project_id=?1 AND category=?2
                       AND (relative_path=?3
                            OR substr(relative_path,1,length(?3)+1)=?3 || '/')",
                )
                .map_err(|error| error.to_string())?;
            let rows = statement
                .query_map(
                    params![folder.project_id, folder.category, old_relative],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                )
                .map_err(|error| error.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| error.to_string())?;
            drop(statement);
            rows
        };
        for (file_id, relative_path) in affected {
            let suffix = relative_path
                .strip_prefix(&old_relative)
                .ok_or_else(|| "文件路径前缀更新失败".to_string())?;
            let updated = format!("{new_relative}{suffix}");
            transaction
                .execute(
                    "UPDATE managed_files
                     SET relative_path=?2,updated_at=datetime('now')
                     WHERE id=?1",
                    params![file_id, updated],
                )
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    })();
    if let Err(error) = database_result {
        let _ = transaction.rollback();
        let rollback = storage::move_path(&target, &source);
        return Err(match rollback {
            Ok(()) => format!("重命名文件夹记录失败，物理目录已恢复：{error}"),
            Err(rollback_error) => {
                format!("重命名文件夹记录失败：{error}；目录回滚失败：{rollback_error}")
            }
        });
    }
    transaction.commit().map_err(|error| error.to_string())?;
    query_project_folder(&connection, &id)
}

#[tauri::command]
pub fn project_file_folder_delete(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let _operation = state.operation_guard();
    let root = state.data_root();
    let pool = state.pool();
    trash::delete_project_folder(&root, &pool, &id)
}

#[tauri::command]
pub fn project_file_folder_trash(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let _operation = state.operation_guard();
    let root = state.data_root();
    let pool = state.pool();
    trash::delete_project_folder(&root, &pool, &id)
}

#[tauri::command]
pub fn managed_files_find_conflicts(
    state: State<'_, AppState>,
    project_id: String,
    category: String,
    folder_id: Option<String>,
    paths: Vec<String>,
) -> Result<Vec<String>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    validate_project(&connection, &project_id)?;
    validate_category(&connection, &project_id, &category)?;
    if category == "literature" {
        return Err("文献请统一在知识库中导入和管理".into());
    }
    validate_project_folder_context(&connection, &project_id, &category, folder_id.as_deref())?;
    let storage_name = workspace::project_storage_name_from_db(&connection, &project_id)?;
    let target_dir = project_folder_path(
        &connection,
        &state.data_root(),
        &storage_name,
        &project_id,
        &category,
        folder_id.as_deref(),
    )?;
    let mut conflicts = Vec::new();
    for raw in paths {
        let source = PathBuf::from(raw);
        let Some(name) = source.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        if target_dir.join(name).exists() {
            conflicts.push(name.to_string());
        }
    }
    conflicts.sort();
    conflicts.dedup();
    Ok(conflicts)
}

#[tauri::command]
pub async fn managed_files_import(
    app: AppHandle,
    state: State<'_, AppState>,
    input: ManagedFilesImportInput,
) -> Result<Vec<ManagedFile>, String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || managed_files_import_blocking(&app, &state, input))
        .await
        .map_err(|error| format!("文件导入后台任务异常：{error}"))?
}

#[tauri::command]
pub fn managed_file_blank_create(
    state: State<'_, AppState>,
    project_id: String,
    category: String,
    folder_id: Option<String>,
    file_kind: String,
) -> Result<ManagedFile, String> {
    if category == "literature" {
        return Err("文献目录只管理知识库 PDF，不能新建普通文件".into());
    }
    let source = import_tree::TemporaryBlankFile::create(&file_kind)?;
    let _operation = state.operation_guard();
    let root = state.data_root();
    let pool = state.pool();
    import_one(
        &root,
        &pool,
        &project_id,
        &category,
        folder_id.as_deref(),
        source.path(),
        "keep_both",
    )?
    .ok_or_else(|| "新建空白项目文件失败".to_string())
}

fn managed_files_import_blocking(
    app: &AppHandle,
    state: &AppState,
    input: ManagedFilesImportInput,
) -> Result<Vec<ManagedFile>, String> {
    if !matches!(
        input.conflict_mode.as_str(),
        "replace" | "keep_both" | "cancel"
    ) {
        return Err("同名文件处理方式无效".into());
    }
    if input.category == "literature" {
        return Err("文献请统一在知识库中导入和管理".into());
    }
    if input.paths.is_empty() {
        return Ok(Vec::new());
    }

    let root = state.data_root();
    let pool = state.pool();
    {
        let connection = pool.get().map_err(|error| error.to_string())?;
        validate_project(&connection, &input.project_id)?;
        validate_category(&connection, &input.project_id, &input.category)?;
        validate_project_folder_context(
            &connection,
            &input.project_id,
            &input.category,
            input.folder_id.as_deref(),
        )?;
    }

    let sources = input.paths.iter().map(PathBuf::from).collect::<Vec<_>>();
    for source in &sources {
        if !source.is_file() {
            return Err(format!("文件不存在：{}", source.display()));
        }
    }

    let coordinator = state.task_coordinator();
    let lease = coordinator.begin(
        input.task_id.clone(),
        "文件导入",
        format!("managed-files:{}", input.project_id),
    )?;
    let total = sources.len();
    emit_long_task_progress(app, &lease, "running", 0, total, "正在准备导入文件");

    let mut output = Vec::with_capacity(total);
    for (index, source) in sources.into_iter().enumerate() {
        if lease.is_cancelled() {
            emit_long_task_progress(
                app,
                &lease,
                "cancelled",
                index,
                total,
                "导入已取消，已完成的文件保持不变",
            );
            return Ok(output);
        }
        let display_name = source
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("文件");
        emit_long_task_progress(
            app,
            &lease,
            "running",
            index,
            total,
            &format!("正在导入：{display_name}"),
        );
        let imported = {
            let _operation = state.operation_guard();
            import_one(
                &root,
                &pool,
                &input.project_id,
                &input.category,
                input.folder_id.as_deref(),
                &source,
                &input.conflict_mode,
            )
        };
        match imported {
            Ok(Some(file)) => output.push(file),
            Ok(None) => {}
            Err(error) => {
                emit_long_task_progress(
                    app,
                    &lease,
                    "failed",
                    index,
                    total,
                    "文件导入失败，当前文件已自动回滚",
                );
                return Err(error);
            }
        }
        emit_long_task_progress(
            app,
            &lease,
            "running",
            index + 1,
            total,
            "当前文件已安全提交",
        );
    }
    emit_long_task_progress(app, &lease, "completed", total, total, "文件导入完成");
    Ok(output)
}

fn emit_long_task_progress(
    app: &AppHandle,
    lease: &TaskLease,
    status: &str,
    current: usize,
    total: usize,
    message: &str,
) {
    let _ = app.emit(
        "long-task-progress",
        LongTaskProgress {
            task_id: lease.id().to_string(),
            task_kind: "managed_files_import".into(),
            status: status.to_string(),
            current,
            total,
            message: message.to_string(),
        },
    );
}

#[tauri::command]
pub async fn managed_file_duplicate(
    state: State<'_, AppState>,
    id: String,
) -> Result<ManagedFile, String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = state.operation_guard();
        let root = state.data_root();
        let pool = state.pool();
        duplicate_managed_file(&root, &pool, &id)
    })
    .await
    .map_err(|error| format!("复制文件副本后台任务异常：{error}"))?
}

fn duplicate_managed_file(root: &Path, pool: &DbPool, id: &str) -> Result<ManagedFile, String> {
    let file = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        query_file(&connection, id)?
    };
    let source = storage::resolve_relative(root, &file.relative_path)?;
    if !source.is_file() {
        return Err("受管文件路径失效，无法复制副本".into());
    }
    import_one(
        root,
        pool,
        &file.project_id,
        &file.category,
        file.folder_id.as_deref(),
        &source,
        "keep_both",
    )?
    .ok_or_else(|| "复制文件副本失败".to_string())
}

#[tauri::command]
pub fn managed_file_rename(
    state: State<'_, AppState>,
    input: ManagedFileRenameInput,
) -> Result<ManagedFile, String> {
    let _operation = state.operation_guard();
    let new_base_name = validate_file_base_name(&input.new_base_name)?;
    let root = state.data_root();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let file = query_file(&connection, &input.id)?;
    let source = storage::resolve_relative(&root, &file.relative_path)?;
    if !source.is_file() {
        return Err("受管文件路径失效，无法重命名".into());
    }
    let extension = source
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    let new_name = if extension.is_empty() {
        new_base_name
    } else {
        format!("{new_base_name}.{extension}")
    };
    if new_name == file.display_name {
        return Ok(file);
    }
    let parent = source
        .parent()
        .ok_or_else(|| "受管文件目录无效".to_string())?;
    let target = parent.join(&new_name);
    if target.exists() {
        return Err(format!("当前分类中已存在同名文件：{new_name}"));
    }
    let mut journal = path_operation::prepare(
        &root,
        PathEntityKind::ManagedFile,
        &input.id,
        &source,
        &target,
    )?;
    if let Err(error) = path_operation::commit_move(&root, &mut journal) {
        let rollback = path_operation::rollback(&root, &journal);
        return Err(combine_path_operation_error(
            "重命名文件失败",
            error,
            rollback,
        ));
    }
    let target_relative = journal.target_relative.clone();
    let database_result = connection
        .execute(
            "UPDATE managed_files
             SET display_name=?2,relative_path=?3,extension=?4,
                 modified_at=datetime('now'),updated_at=datetime('now')
             WHERE id=?1",
            params![
                input.id,
                new_name,
                target_relative,
                extension.to_lowercase()
            ],
        )
        .map_err(|error| error.to_string());
    if let Err(error) = database_result {
        let rollback = path_operation::rollback(&root, &journal);
        return Err(combine_path_operation_error(
            "重命名数据库记录失败",
            error,
            rollback,
        ));
    }
    finish_path_operation(&pool, &root, &journal);
    query_file(&connection, &input.id)
}

#[tauri::command]
pub async fn managed_file_move(
    state: State<'_, AppState>,
    input: ManagedFileMoveInput,
) -> Result<ManagedFile, String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = state.operation_guard();
        let root = state.data_root();
        let pool = state.pool();
        let connection = pool.get().map_err(|error| error.to_string())?;
        let file = query_file(&connection, &input.id)?;
        validate_category(&connection, &file.project_id, &input.target_category)?;
        if input.target_category == "literature" && file.category != "literature" {
            return Err("文献分类只显示知识库关联文献，不能把普通项目文件移动到此分类".into());
        }
        validate_project_folder_context(
            &connection,
            &file.project_id,
            &input.target_category,
            input.target_folder_id.as_deref(),
        )?;
        if file.category == input.target_category && file.folder_id == input.target_folder_id {
            return Ok(file);
        }

        let source = storage::resolve_relative(&root, &file.relative_path)?;
        if !source.is_file() {
            return Err("受管文件路径失效，无法移动".into());
        }
        let storage_name = workspace::project_storage_name_from_db(&connection, &file.project_id)?;
        let target_directory = project_folder_path(
            &connection,
            &root,
            &storage_name,
            &file.project_id,
            &input.target_category,
            input.target_folder_id.as_deref(),
        )?;
        fs::create_dir_all(&target_directory).map_err(|error| error.to_string())?;
        let mut target = target_directory.join(&file.display_name);
        if target == source {
            return Ok(file);
        }
        if target.exists() {
            if input.keep_both {
                target = next_available_path(&target);
            } else {
                return Err(format!("目标目录中已存在同名文件：{}", file.display_name));
            }
        }
        let mut journal = path_operation::prepare(
            &root,
            PathEntityKind::ManagedFile,
            &input.id,
            &source,
            &target,
        )?;
        if let Err(error) = path_operation::commit_move(&root, &mut journal) {
            let rollback = path_operation::rollback(&root, &journal);
            return Err(combine_path_operation_error(
                "移动文件失败",
                error,
                rollback,
            ));
        }
        let target_relative = journal.target_relative.clone();
        let final_name = target
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or_else(|| "移动后的文件名无效".to_string())?
            .to_string();
        let extension = target
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("")
            .to_lowercase();
        let database_result = connection
            .execute(
                "UPDATE managed_files
             SET category=?2,folder_id=?3,display_name=?4,relative_path=?5,extension=?6,
                 modified_at=datetime('now'),updated_at=datetime('now')
             WHERE id=?1",
                params![
                    input.id,
                    input.target_category,
                    input.target_folder_id,
                    final_name,
                    target_relative,
                    extension
                ],
            )
            .map_err(|error| error.to_string());
        if let Err(error) = database_result {
            let rollback = path_operation::rollback(&root, &journal);
            return Err(combine_path_operation_error(
                "移动数据库记录失败",
                error,
                rollback,
            ));
        }
        finish_path_operation(&pool, &root, &journal);
        query_file(&connection, &input.id)
    })
    .await
    .map_err(|error| format!("文件移动后台任务异常：{error}"))?
}

#[tauri::command]
pub async fn managed_file_delete(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = state.operation_guard();
        let root = state.data_root();
        let pool = state.pool();
        trash::delete_managed_file(&root, &pool, &id)
    })
    .await
    .map_err(|error| format!("文件删除后台任务异常：{error}"))?
}

#[tauri::command]
pub fn managed_file_absolute_path(
    state: State<'_, AppState>,
    id: String,
) -> Result<String, String> {
    let root = state.data_root();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let relative: String = connection
        .query_row(
            "SELECT relative_path FROM managed_files WHERE id=?1",
            params![id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "文件不存在".to_string())?;
    let path = storage::resolve_relative(&root, &relative)?;
    if !path.exists() {
        return Err("受管文件路径失效".into());
    }
    Ok(path.to_string_lossy().to_string())
}

#[tauri::command]
pub fn managed_files_reconcile_project(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<i64, String> {
    let _operation = state.operation_guard();
    let root = state.data_root();
    let pool = state.pool();
    {
        let connection = pool.get().map_err(|error| error.to_string())?;
        validate_project(&connection, &project_id)?;
    }
    reconcile_managed_file_categories(&root, &pool, Some(&project_id)).map(|count| count as i64)
}

#[tauri::command]
pub async fn managed_file_prepare_open(
    state: State<'_, AppState>,
    id: String,
) -> Result<String, String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || managed_file_prepare_open_blocking(&state, &id))
        .await
        .map_err(|error| format!("文件打开准备后台任务异常：{error}"))?
}

fn managed_file_prepare_open_blocking(state: &AppState, id: &str) -> Result<String, String> {
    let _operation = state.operation_guard();
    let root = state.data_root();
    let pool = state.pool();
    let (relative, current_hash, stored_size, observed_mtime_ns, snapshot_exists): (
        String,
        String,
        i64,
        Option<i64>,
        bool,
    ) = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        connection
            .query_row(
                "SELECT m.relative_path,m.current_hash,m.size_bytes,m.observed_mtime_ns,
                        EXISTS(SELECT 1 FROM file_versions v
                               WHERE v.file_id=m.id AND v.hash=m.current_hash)
                 FROM managed_files m WHERE m.id=?1",
                params![id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "文件不存在".to_string())?
    };
    let path = storage::resolve_relative(&root, &relative)?;
    let metadata = fs::metadata(&path).map_err(|error| format!("受管文件路径失效：{error}"))?;
    let actual_size = metadata.len() as i64;
    let actual_mtime_ns = file_mtime_ns(&metadata);
    let observation_matches = actual_size == stored_size
        && actual_mtime_ns.is_some()
        && actual_mtime_ns == observed_mtime_ns;
    if observation_matches && snapshot_exists {
        return Ok(path.to_string_lossy().to_string());
    }

    let actual_hash = if observation_matches {
        current_hash.clone()
    } else {
        sha256_file(&path)?
    };
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let prepared = prepare_versions(
        &connection,
        &root,
        id,
        &[VersionCandidate {
            path: path.clone(),
            hash: actual_hash.clone(),
            size: actual_size,
        }],
        None,
    )?;
    let transaction = match connection.transaction() {
        Ok(transaction) => transaction,
        Err(error) => {
            cleanup_prepared_versions(&root, &prepared);
            return Err(error.to_string());
        }
    };
    let database_result = (|| -> Result<(), String> {
        insert_prepared_versions(&transaction, &prepared)?;
        if actual_hash != current_hash {
            transaction
                .execute(
                    "UPDATE managed_files SET current_hash=?2,size_bytes=?3,observed_mtime_ns=?4,
                       modified_at=datetime('now'),updated_at=datetime('now') WHERE id=?1",
                    params![id, actual_hash, actual_size, actual_mtime_ns],
                )
                .map_err(|error| error.to_string())?;
        } else if !observation_matches {
            transaction
                .execute(
                    "UPDATE managed_files SET size_bytes=?2,observed_mtime_ns=?3,
                       updated_at=datetime('now') WHERE id=?1",
                    params![id, actual_size, actual_mtime_ns],
                )
                .map_err(|error| error.to_string())?;
        }
        transaction.commit().map_err(|error| error.to_string())
    })();
    if let Err(error) = database_result {
        cleanup_prepared_versions(&root, &prepared);
        return Err(error);
    }
    if !prepared.is_empty() {
        prune_versions(&pool, &root, id, FILE_VERSION_RETENTION)?;
    }
    Ok(path.to_string_lossy().to_string())
}

#[tauri::command]
pub async fn managed_files_sync(
    state: State<'_, AppState>,
    project_id: String,
    force_hash: Option<bool>,
) -> Result<i64, String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = state.operation_guard();
        sync_project_external_changes(
            &state.data_root(),
            &state.pool(),
            &project_id,
            force_hash.unwrap_or(false),
        )
    })
    .await
    .map_err(|error| format!("文件同步后台任务异常：{error}"))?
}

pub fn sync_all_external_changes(root: &Path, pool: &DbPool) -> Result<i64, String> {
    let project_ids = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let mut statement = connection
            .prepare("SELECT id FROM projects WHERE status IN ('active','paused') ORDER BY id")
            .map_err(|error| error.to_string())?;
        let ids = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        ids
    };
    let mut changed = 0i64;
    let mut failures = Vec::new();
    for project_id in project_ids {
        match sync_project_external_changes(root, pool, &project_id, false) {
            Ok(count) => changed += count,
            Err(error) => failures.push(format!("{project_id}: {error}")),
        }
    }
    if !failures.is_empty() {
        return Err(format!("部分项目文件同步失败：{}", failures.join("；")));
    }
    Ok(changed)
}

#[derive(Default)]
struct ProjectExternalDiscovery {
    added_files: Vec<String>,
    added_folders: usize,
    skipped_entries: usize,
}

fn purge_transient_project_file_records(
    root: &Path,
    pool: &DbPool,
    project_id: &str,
) -> Result<usize, String> {
    let transient_files = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let mut statement = connection
            .prepare(
                "SELECT id,display_name
                 FROM managed_files
                 WHERE project_id=?1 AND category!='literature'",
            )
            .map_err(|error| error.to_string())?;
        let files = statement
            .query_map(params![project_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        files
            .into_iter()
            .filter(|(_, name)| is_transient_project_file_name(name))
            .collect::<Vec<_>>()
    };
    if transient_files.is_empty() {
        return Ok(0);
    }

    let mut version_paths = Vec::new();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    for (id, _) in &transient_files {
        let mut statement = connection
            .prepare("SELECT relative_path FROM file_versions WHERE file_id=?1")
            .map_err(|error| error.to_string())?;
        let paths = statement
            .query_map(params![id], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        version_paths.extend(paths);
    }

    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    for (id, _) in &transient_files {
        transaction
            .execute("DELETE FROM managed_files WHERE id=?1", params![id])
            .map_err(|error| error.to_string())?;
    }
    transaction.commit().map_err(|error| error.to_string())?;

    for relative in version_paths {
        if let Ok(path) = storage::resolve_relative(root, &relative) {
            let _ = storage::remove_path(&path);
        }
    }
    diagnostics::record_log(
        pool,
        "info",
        "file_watch",
        "已清理项目文件列表中的临时文件记录",
        serde_json::json!({
            "projectId": project_id,
            "removedTransientFiles": transient_files.len(),
        }),
    );
    Ok(transient_files.len())
}

fn discover_unmanaged_project_entries(
    root: &Path,
    pool: &DbPool,
    project_id: &str,
) -> Result<ProjectExternalDiscovery, String> {
    struct FolderPlan {
        id: String,
        category: String,
        name: String,
        parent_id: Option<String>,
    }

    struct FilePlan {
        id: String,
        category: String,
        folder_id: Option<String>,
        display_name: String,
        relative_path: String,
        extension: String,
        size: i64,
        hash: String,
        mtime_ns: Option<i64>,
        path: PathBuf,
    }

    let (storage_name, categories, tracked_paths) = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        validate_project(&connection, project_id)?;
        let storage_name = workspace::project_storage_name_from_db(&connection, project_id)?;
        let mut category_statement = connection
            .prepare(
                "SELECT category_key,storage_name
                 FROM project_file_categories
                 WHERE project_id=?1 AND is_hidden=0
                 ORDER BY position,display_name COLLATE NOCASE,category_key",
            )
            .map_err(|error| error.to_string())?;
        let categories = category_statement
            .query_map(params![project_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        let mut file_statement = connection
            .prepare("SELECT relative_path FROM managed_files WHERE project_id=?1")
            .map_err(|error| error.to_string())?;
        let tracked_paths = file_statement
            .query_map(params![project_id], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?
            .collect::<Result<HashSet<_>, _>>()
            .map_err(|error| error.to_string())?;
        (storage_name, categories, tracked_paths)
    };

    workspace::ensure_project_layout(root, &storage_name)?;
    let project_root = workspace::project_root(root, &storage_name);
    let mut discovery = ProjectExternalDiscovery::default();
    let mut folder_plans = Vec::<FolderPlan>::new();
    let mut file_plans = Vec::<FilePlan>::new();
    let mut tracked_paths = tracked_paths;

    for (category, category_storage_name) in categories {
        let category_root = project_root.join(&category_storage_name);
        if !category_root.is_dir() {
            continue;
        }

        let existing_folders = {
            let connection = pool.get().map_err(|error| error.to_string())?;
            let mut statement = connection
                .prepare(
                    "SELECT id,name,parent_id
                     FROM project_file_folders
                     WHERE project_id=?1 AND category=?2",
                )
                .map_err(|error| error.to_string())?;
            let rows = statement
                .query_map(params![project_id, &category], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                })
                .map_err(|error| error.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|error| error.to_string())?
        };
        let mut folder_by_key = existing_folders
            .into_iter()
            .map(|(id, name, parent_id)| ((parent_id, name.to_lowercase()), id))
            .collect::<HashMap<_, _>>();
        let mut folder_id_by_relative = HashMap::<PathBuf, Option<String>>::new();
        folder_id_by_relative.insert(PathBuf::new(), None);

        for entry in WalkDir::new(&category_root)
            .min_depth(1)
            .max_depth(import_tree::MAX_MANAGED_FOLDER_DEPTH + 1)
            .follow_links(false)
            .sort_by_file_name()
        {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    discovery.skipped_entries += 1;
                    diagnostics::record_log(
                        pool,
                        "warn",
                        "file_watch",
                        "扫描外部新增项目文件时跳过不可读取路径",
                        serde_json::json!({
                            "projectId": project_id,
                            "category": category.as_str(),
                            "error": error.to_string(),
                        }),
                    );
                    continue;
                }
            };
            if entry.file_type().is_symlink() {
                discovery.skipped_entries += 1;
                continue;
            }
            let path = entry.path();
            let relative = match path.strip_prefix(&category_root) {
                Ok(relative) => relative,
                Err(_) => {
                    discovery.skipped_entries += 1;
                    continue;
                }
            };
            let parent_relative = relative.parent().unwrap_or_else(|| Path::new(""));
            let Some(parent_folder_id) = folder_id_by_relative.get(parent_relative).cloned() else {
                discovery.skipped_entries += 1;
                continue;
            };

            if entry.file_type().is_dir() {
                if entry.depth() > import_tree::MAX_MANAGED_FOLDER_DEPTH {
                    discovery.skipped_entries += 1;
                    continue;
                }
                let Some(raw_name) = path.file_name().and_then(|value| value.to_str()) else {
                    discovery.skipped_entries += 1;
                    continue;
                };
                let name = match workspace::validate_component(raw_name, "外部文件夹名称") {
                    Ok(name) => name,
                    Err(_) => {
                        discovery.skipped_entries += 1;
                        continue;
                    }
                };
                let key = (parent_folder_id.clone(), name.to_lowercase());
                let folder_id = if let Some(id) = folder_by_key.get(&key) {
                    id.clone()
                } else {
                    let id = Uuid::new_v4().to_string();
                    folder_by_key.insert(key, id.clone());
                    folder_plans.push(FolderPlan {
                        id: id.clone(),
                        category: category.clone(),
                        name,
                        parent_id: parent_folder_id.clone(),
                    });
                    discovery.added_folders += 1;
                    id
                };
                folder_id_by_relative.insert(relative.to_path_buf(), Some(folder_id));
                continue;
            }

            if !entry.file_type().is_file() {
                discovery.skipped_entries += 1;
                continue;
            }
            if path
                .file_name()
                .and_then(|value| value.to_str())
                .is_some_and(is_transient_project_file_name)
            {
                discovery.skipped_entries += 1;
                continue;
            }
            let display_name = match import_tree::validate_file(path) {
                Ok(name) => name,
                Err(_) => {
                    discovery.skipped_entries += 1;
                    continue;
                }
            };
            let relative_path = storage::relative_string(root, path)?;
            if tracked_paths.contains(&relative_path) {
                continue;
            }
            let metadata = fs::metadata(path).map_err(|error| {
                format!("读取外部新增文件元数据失败（{}）：{error}", path.display())
            })?;
            let size = metadata.len().min(i64::MAX as u64) as i64;
            let hash = sha256_file(path)?;
            let extension = path
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            let id = Uuid::new_v4().to_string();
            file_plans.push(FilePlan {
                id: id.clone(),
                category: category.clone(),
                folder_id: parent_folder_id,
                display_name,
                relative_path: relative_path.clone(),
                extension,
                size,
                hash,
                mtime_ns: file_mtime_ns(&metadata),
                path: path.to_path_buf(),
            });
            tracked_paths.insert(relative_path);
            discovery.added_files.push(id);
        }
    }

    if folder_plans.is_empty() && file_plans.is_empty() {
        return Ok(discovery);
    }

    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let mut prepared_versions = Vec::new();
    for file in &file_plans {
        match prepare_versions(
            &connection,
            root,
            &file.id,
            &[VersionCandidate {
                path: file.path.clone(),
                hash: file.hash.clone(),
                size: file.size,
            }],
            None,
        ) {
            Ok(mut prepared) => prepared_versions.append(&mut prepared),
            Err(error) => {
                cleanup_prepared_versions(root, &prepared_versions);
                return Err(error);
            }
        }
    }

    let transaction = match connection.transaction() {
        Ok(transaction) => transaction,
        Err(error) => {
            cleanup_prepared_versions(root, &prepared_versions);
            return Err(error.to_string());
        }
    };
    let database_result = (|| -> Result<(), String> {
        for folder in &folder_plans {
            transaction
                .execute(
                    "INSERT INTO project_file_folders(
                       id,project_id,category,name,parent_id,position
                     ) VALUES(?1,?2,?3,?4,?5,0)",
                    params![
                        &folder.id,
                        project_id,
                        &folder.category,
                        &folder.name,
                        folder.parent_id.as_deref()
                    ],
                )
                .map_err(|error| error.to_string())?;
        }
        for file in &file_plans {
            transaction
                .execute(
                    "INSERT INTO managed_files(
                       id,project_id,category,folder_id,display_name,relative_path,extension,
                       size_bytes,current_hash,observed_mtime_ns
                     ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                    params![
                        &file.id,
                        project_id,
                        &file.category,
                        file.folder_id.as_deref(),
                        &file.display_name,
                        &file.relative_path,
                        &file.extension,
                        file.size,
                        &file.hash,
                        file.mtime_ns
                    ],
                )
                .map_err(|error| error.to_string())?;
        }
        insert_prepared_versions(&transaction, &prepared_versions)?;
        transaction.commit().map_err(|error| error.to_string())
    })();
    if let Err(error) = database_result {
        cleanup_prepared_versions(root, &prepared_versions);
        return Err(error);
    }

    for file in &file_plans {
        prune_versions(pool, root, &file.id, FILE_VERSION_RETENTION)?;
    }
    diagnostics::record_log(
        pool,
        "info",
        "file_watch",
        "已登记从项目物理目录直接加入的文件",
        serde_json::json!({
            "projectId": project_id,
            "addedFiles": file_plans.len(),
            "addedFolders": folder_plans.len(),
            "skippedEntries": discovery.skipped_entries,
        }),
    );
    Ok(discovery)
}

fn sync_project_external_changes(
    root: &Path,
    pool: &DbPool,
    project_id: &str,
    force_hash: bool,
) -> Result<i64, String> {
    let started = Instant::now();
    let removed_transient_files = purge_transient_project_file_records(root, pool, project_id)?;
    let discovery = discover_unmanaged_project_entries(root, pool, project_id)?;
    let files = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        validate_project(&connection, project_id)?;
        let mut statement = connection
            .prepare(
                "SELECT id,relative_path,current_hash,size_bytes,observed_mtime_ns
                 FROM managed_files WHERE project_id=?1",
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map(params![project_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                ))
            })
            .map_err(|error| error.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?
    };

    struct ObservedFile {
        id: String,
        path: PathBuf,
        old_hash: String,
        new_hash: String,
        size: i64,
        mtime_ns: Option<i64>,
    }

    let scanned = files.len();
    let mut hashed = 0usize;
    let mut initialized_observations = 0usize;
    let mut observed_files = Vec::new();
    let mut missing_paths = Vec::new();
    for (id, relative, old_hash, stored_size, observed_mtime_ns) in files {
        let path = storage::resolve_relative(root, &relative)?;
        let metadata = match fs::metadata(&path) {
            Ok(metadata) if metadata.is_file() => metadata,
            _ => {
                missing_paths.push(relative);
                continue;
            }
        };
        let size = metadata.len() as i64;
        let mtime_ns = file_mtime_ns(&metadata);
        if !force_hash && size == stored_size && mtime_ns.is_some() && mtime_ns == observed_mtime_ns
        {
            continue;
        }
        if !force_hash && observed_mtime_ns.is_none() && mtime_ns.is_some() && size == stored_size {
            initialized_observations += 1;
            observed_files.push(ObservedFile {
                id,
                path,
                old_hash: old_hash.clone(),
                new_hash: old_hash,
                size,
                mtime_ns,
            });
            continue;
        }
        let new_hash = sha256_file(&path)?;
        hashed += 1;
        observed_files.push(ObservedFile {
            id,
            path,
            old_hash,
            new_hash,
            size,
            mtime_ns,
        });
    }

    let mut changed_ids = Vec::new();
    let mut prepared_versions = Vec::new();
    if !observed_files.is_empty() {
        let mut connection = pool.get().map_err(|error| error.to_string())?;
        for file in &observed_files {
            if file.new_hash == file.old_hash {
                continue;
            }
            match prepare_versions(
                &connection,
                root,
                &file.id,
                &[VersionCandidate {
                    path: file.path.clone(),
                    hash: file.new_hash.clone(),
                    size: file.size,
                }],
                None,
            ) {
                Ok(mut prepared) => prepared_versions.append(&mut prepared),
                Err(error) => {
                    cleanup_prepared_versions(root, &prepared_versions);
                    return Err(error);
                }
            }
        }
        let transaction = match connection.transaction() {
            Ok(transaction) => transaction,
            Err(error) => {
                cleanup_prepared_versions(root, &prepared_versions);
                return Err(error.to_string());
            }
        };
        let sync_result = (|| -> Result<(), String> {
            insert_prepared_versions(&transaction, &prepared_versions)?;
            for file in observed_files {
                if file.new_hash == file.old_hash {
                    transaction
                        .execute(
                            "UPDATE managed_files SET size_bytes=?2,observed_mtime_ns=?3,
                               updated_at=datetime('now') WHERE id=?1",
                            params![file.id, file.size, file.mtime_ns],
                        )
                        .map_err(|error| error.to_string())?;
                    continue;
                }
                transaction
                    .execute(
                        "UPDATE managed_files SET current_hash=?2,size_bytes=?3,observed_mtime_ns=?4,
                           modified_at=datetime('now'),updated_at=datetime('now') WHERE id=?1",
                        params![file.id, file.new_hash, file.size, file.mtime_ns],
                    )
                    .map_err(|error| error.to_string())?;
                changed_ids.push(file.id);
            }
            transaction.commit().map_err(|error| error.to_string())
        })();

        if let Err(error) = sync_result {
            cleanup_prepared_versions(root, &prepared_versions);
            return Err(error);
        }
    }

    for id in &changed_ids {
        prune_versions(pool, root, id, FILE_VERSION_RETENTION)?;
    }
    update_missing_file_notification(pool, project_id, &missing_paths)?;
    if !discovery.added_files.is_empty() || discovery.added_folders > 0 {
        let connection = pool.get().map_err(|error| error.to_string())?;
        connection
            .execute(
                "INSERT INTO notifications(
                   id,title,body,category,entity_type,entity_id,action_path
                 ) VALUES(?1,'检测到外部新增项目文件',?2,'file_change','project',?3,?4)",
                params![
                    Uuid::new_v4().to_string(),
                    format!(
                        "已自动登记 {} 个文件、{} 个文件夹。",
                        discovery.added_files.len(),
                        discovery.added_folders
                    ),
                    project_id,
                    format!("/projects/{project_id}?tab=files"),
                ],
            )
            .map_err(|error| error.to_string())?;
    }
    if !changed_ids.is_empty() {
        let connection = pool.get().map_err(|error| error.to_string())?;
        connection
            .execute(
                "INSERT INTO notifications(
                   id,title,body,category,entity_type,entity_id,action_path
                 ) VALUES(?1,'检测到外部文件修改',?2,'file_change','project',?3,?4)",
                params![
                    Uuid::new_v4().to_string(),
                    format!("已同步 {} 个文件并创建历史版本。", changed_ids.len()),
                    project_id,
                    format!("/projects/{project_id}"),
                ],
            )
            .map_err(|error| error.to_string())?;
    }
    let elapsed_ms = started.elapsed().as_millis();
    if elapsed_ms >= 1_000
        || hashed > 0
        || initialized_observations > 0
        || !discovery.added_files.is_empty()
        || discovery.added_folders > 0
        || removed_transient_files > 0
        || !missing_paths.is_empty()
    {
        diagnostics::record_log(
            pool,
            if elapsed_ms >= 5_000 { "warn" } else { "info" },
            "performance",
            "受管文件外部修改扫描完成",
            serde_json::json!({
                "scanned": scanned,
                "hashed": hashed,
                "initializedObservations": initialized_observations,
                "changed": changed_ids.len(),
                "addedFiles": discovery.added_files.len(),
                "addedFolders": discovery.added_folders,
                "removedTransientFiles": removed_transient_files,
                "skippedEntries": discovery.skipped_entries,
                "missing": missing_paths.len(),
                "forceHash": force_hash,
                "elapsedMs": elapsed_ms,
            }),
        );
    }
    Ok((changed_ids.len()
        + discovery.added_files.len()
        + discovery.added_folders
        + removed_transient_files) as i64)
}

#[tauri::command]
pub fn file_versions_list(
    state: State<'_, AppState>,
    file_id: String,
) -> Result<Vec<FileVersion>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            "SELECT id,file_id,version_no,hash,size_bytes,created_at
             FROM file_versions WHERE file_id=?1 ORDER BY version_no DESC",
        )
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

#[tauri::command]
pub async fn file_version_restore(
    state: State<'_, AppState>,
    version_id: String,
) -> Result<(), String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || file_version_restore_blocking(&state, &version_id))
        .await
        .map_err(|error| format!("历史版本恢复后台任务异常：{error}"))?
}

fn file_version_restore_blocking(state: &AppState, version_id: &str) -> Result<(), String> {
    let _operation = state.operation_guard();
    let root = state.data_root();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let (file_id, version_relative, restored_hash): (String, String, String) = connection
        .query_row(
            "SELECT file_id,relative_path,hash FROM file_versions WHERE id=?1",
            params![version_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "历史版本不存在".to_string())?;
    let current_relative: String = connection
        .query_row(
            "SELECT relative_path FROM managed_files WHERE id=?1",
            params![file_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    drop(connection);

    let source = storage::resolve_relative(&root, &version_relative)?;
    let current = storage::resolve_relative(&root, &current_relative)?;
    if !source.is_file() || !current.is_file() {
        return Err("当前文件或历史版本路径失效".into());
    }
    let actual_restored_hash = sha256_file(&source)?;
    if actual_restored_hash != restored_hash {
        return Err("历史版本文件校验失败，已拒绝恢复".into());
    }
    let actual_current_hash = sha256_file(&current)?;
    replace_with_journal(
        &root,
        &pool,
        FileReplacement {
            file_id: &file_id,
            source: &source,
            target: &current,
            old_hash: &actual_current_hash,
            new_hash: &restored_hash,
            create_new_version: false,
        },
    )?;
    prune_versions(&pool, &root, &file_id, FILE_VERSION_RETENTION)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveExtractInput {
    pub archive_path: String,
    pub destination_dir: String,
}

#[tauri::command]
pub async fn archive_extract(
    state: State<'_, AppState>,
    input: ArchiveExtractInput,
) -> Result<archive::ArchiveExtractReport, String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = state.operation_guard();
        archive::extract_archive(
            Path::new(input.archive_path.trim()),
            Path::new(input.destination_dir.trim()),
        )
    })
    .await
    .map_err(|error| format!("压缩文件解压后台任务异常：{error}"))?
}

#[tauri::command]
pub async fn archive_extract_zip(
    state: State<'_, AppState>,
    input: ArchiveExtractInput,
) -> Result<archive::ArchiveExtractReport, String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = state.operation_guard();
        archive::extract_archive(
            Path::new(input.archive_path.trim()),
            Path::new(input.destination_dir.trim()),
        )
    })
    .await
    .map_err(|error| format!("压缩文件解压后台任务异常：{error}"))?
}

#[tauri::command]
pub fn open_external_path(path: String) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("要打开的文件路径为空".into());
    }
    // 这个命令直接交给 ShellExecute，因此只接受本地绝对路径：
    // 不放过 URL（http/https/file/smb 等 scheme 会把内容交给别的处理器），
    // 也不允许相对路径（会按进程当前目录解析，行为不可预测）。
    if trimmed.contains("://") {
        return Err("只允许打开本地文件路径".into());
    }
    let candidate = Path::new(trimmed);
    if !candidate.is_absolute() {
        return Err("要打开的文件路径必须是绝对路径".into());
    }
    if !candidate.exists() {
        return Err(format!("要打开的文件不存在：{}", candidate.display()));
    }
    open::that(candidate).map_err(|error| error.to_string())
}

#[tauri::command]
pub fn reveal_external_path(path: String) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("要定位的文件或文件夹路径为空".into());
    }
    reveal_existing_path(Path::new(trimmed))
}

pub(crate) fn reveal_existing_path(target: &Path) -> Result<(), String> {
    if !target.exists() {
        return Err(format!("要定位的文件或文件夹不存在：{}", target.display()));
    }

    #[cfg(windows)]
    {
        windows_explorer::reveal(target)
    }
    #[cfg(not(windows))]
    {
        open::that(containing_folder(target)?).map_err(|error| error.to_string())
    }
}

#[cfg(windows)]
mod windows_explorer {
    use std::{
        ffi::OsString,
        fs,
        os::windows::process::CommandExt,
        path::{Path, PathBuf},
        process::Command,
    };

    pub fn reveal(target: &Path) -> Result<(), String> {
        let target = explorer_compatible_path(target)?;
        let mut command = Command::new("explorer.exe");
        if target.is_file() {
            command.raw_arg(select_argument(&target));
        } else {
            command.arg(&target);
        }
        command
            .spawn()
            .map(|_| ())
            .map_err(|error| format!("无法启动 Windows 资源管理器：{error}"))
    }

    fn explorer_compatible_path(target: &Path) -> Result<PathBuf, String> {
        let canonical = fs::canonicalize(target)
            .map_err(|error| format!("无法解析目标路径“{}”：{error}", target.display()))?;
        Ok(strip_extended_length_prefix(&canonical))
    }

    fn strip_extended_length_prefix(path: &Path) -> PathBuf {
        let text = path.as_os_str().to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
        path.to_path_buf()
    }

    fn select_argument(target: &Path) -> OsString {
        let mut argument = OsString::from("/select,\"");
        argument.push(target.as_os_str());
        argument.push("\"");
        argument
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn removes_drive_extended_length_prefix() {
            assert_eq!(
                strip_extended_length_prefix(Path::new(r"\\?\E:\G research\knowledge\a.pdf")),
                PathBuf::from(r"E:\G research\knowledge\a.pdf")
            );
        }

        #[test]
        fn removes_unc_extended_length_prefix() {
            assert_eq!(
                strip_extended_length_prefix(Path::new(r"\\?\UNC\server\share\a.pdf")),
                PathBuf::from(r"\\server\share\a.pdf")
            );
        }

        #[test]
        fn explorer_select_argument_preserves_unicode_path() {
            assert_eq!(
                select_argument(Path::new(r"E:\G research\knowledge\文献\论文.pdf")),
                OsString::from(r#"/select,"E:\G research\knowledge\文献\论文.pdf""#)
            );
        }
    }
}

#[cfg(any(not(windows), test))]
fn containing_folder(target: &Path) -> Result<PathBuf, String> {
    if !target.exists() {
        return Err("要定位的文件或文件夹不存在".into());
    }
    if target.is_dir() {
        return Ok(target.to_path_buf());
    }
    target
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| "无法确定目标文件所在文件夹".to_string())
}

#[tauri::command]
pub fn project_storage_root(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<String, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let storage_name = workspace::project_storage_name_from_db(&connection, &project_id)?;
    let path = workspace::ensure_project_layout(&state.data_root(), &storage_name)?;
    Ok(path.to_string_lossy().to_string())
}

fn combine_path_operation_error(
    action: &str,
    error: String,
    rollback: Result<(), String>,
) -> String {
    match rollback {
        Ok(()) => format!("{action}：{error}；文件已恢复原位置"),
        Err(rollback_error) => format!(
            "{action}：{error}；自动回滚失败：{rollback_error}。操作日志已保留，应用下次启动时会再次恢复"
        ),
    }
}

fn finish_path_operation(
    pool: &DbPool,
    root: &Path,
    journal: &path_operation::PathOperationJournal,
) {
    if let Err(error) = path_operation::finalize(root, journal) {
        diagnostics::record_log(
            pool,
            "warning",
            "path_operation",
            "文件路径操作已提交，但清理将在下次启动继续",
            serde_json::json!({
                "operationId": journal.operation_id.as_str(),
                "fileId": journal.entity_id.as_str(),
                "error": error,
            }),
        );
    }
}

pub fn recover_pending_operations(root: &Path, pool: &DbPool) -> Result<(), String> {
    let directory = operation_directory(root);
    let mut recovery_failed = false;
    if directory.exists() {
        for entry in fs::read_dir(&directory).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            let path = entry.path();
            if path.extension().and_then(|value| value.to_str()) != Some("json") {
                continue;
            }
            let journal: FileOperationJournal = match storage::read_json(&path) {
                Ok(journal) => journal,
                Err(error) => {
                    recovery_failed = true;
                    diagnostics::record_log(
                        pool,
                        "error",
                        "file_operation",
                        "文件操作日志无法读取，已保留待人工检查",
                        serde_json::json!({
                            "journal": path.to_string_lossy(),
                            "error": error,
                        }),
                    );
                    continue;
                }
            };
            match recover_operation(root, pool, &journal) {
                Ok(()) => {
                    if let Err(error) = storage::remove_path(&path) {
                        recovery_failed = true;
                        diagnostics::record_log(
                            pool,
                            "warning",
                            "file_operation",
                            "文件操作已恢复，但日志清理失败",
                            serde_json::json!({
                                "operationId": journal.operation_id.as_str(),
                                "error": error,
                            }),
                        );
                    }
                }
                Err(error) => {
                    recovery_failed = true;
                    diagnostics::record_log(
                        pool,
                        "error",
                        "file_operation",
                        "文件操作自动恢复失败，日志已保留",
                        serde_json::json!({
                            "operationId": journal.operation_id.as_str(),
                            "fileId": journal.file_id.as_str(),
                            "error": error,
                        }),
                    );
                }
            }
        }
        cleanup_orphan_operation_files(root)?;
    }
    if recovery_failed {
        diagnostics::record_log(
            pool,
            "warning",
            "file_operation",
            "存在未完成的文件恢复操作，本次启动跳过版本目录清理",
            serde_json::json!({}),
        );
        return Ok(());
    }
    cleanup_orphan_versions(root, pool)?;
    enforce_version_retention(root, pool)
}

fn cleanup_orphan_operation_files(root: &Path) -> Result<usize, String> {
    let directory = operation_directory(root);
    if !directory.exists() {
        return Ok(0);
    }
    let mut removed = 0usize;
    for entry in fs::read_dir(&directory).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        let file_name = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or_default();
        if file_name.contains(".copying-") {
            storage::remove_path(&path)?;
            removed += 1;
            continue;
        }
        let extension = path.extension().and_then(|value| value.to_str());
        if !matches!(extension, Some("staged" | "rollback")) {
            continue;
        }
        let Some(operation_id) = path.file_stem().and_then(|value| value.to_str()) else {
            continue;
        };
        if directory.join(format!("{operation_id}.json")).exists() {
            continue;
        }
        storage::remove_path(&path)?;
        removed += 1;
    }
    Ok(removed)
}

fn enforce_version_retention(root: &Path, pool: &DbPool) -> Result<(), String> {
    let file_ids = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let mut statement = connection
            .prepare("SELECT id FROM managed_files ORDER BY id")
            .map_err(|error| error.to_string())?;
        let file_ids = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        file_ids
    };
    for file_id in file_ids {
        prune_versions(pool, root, &file_id, FILE_VERSION_RETENTION)?;
    }
    Ok(())
}

pub fn migrate_legacy_experiment_record_files(root: &Path, pool: &DbPool) -> Result<usize, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            "SELECT id,project_id,relative_path,display_name
             FROM managed_files
             WHERE category='experiment_records'",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .map_err(|error| error.to_string())?;
    let records = rows
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    drop(statement);

    let mut migrated = 0;
    for (file_id, project_id, relative_path, display_name) in records {
        let source = storage::resolve_relative(root, &relative_path)?;
        let target_directory = root
            .join("projects")
            .join(&project_id)
            .join("experiment_data");
        fs::create_dir_all(&target_directory).map_err(|error| error.to_string())?;
        let mut target = target_directory.join(&display_name);
        if target.exists() && target != source {
            target = next_available_path(&target);
        }

        let moved = source.exists() && source != target;
        if moved {
            storage::move_path(&source, &target)?;
        }
        let target_relative = storage::relative_string(root, &target)?;
        if let Err(error) = connection.execute(
            "UPDATE managed_files
             SET category='experiment_data',relative_path=?2,updated_at=datetime('now')
             WHERE id=?1",
            params![file_id, target_relative],
        ) {
            if moved {
                let _ = storage::move_path(&target, &source);
            }
            return Err(error.to_string());
        }
        migrated += 1;
    }
    Ok(migrated)
}

pub fn reconcile_managed_file_categories(
    root: &Path,
    pool: &DbPool,
    project_id: Option<&str>,
) -> Result<usize, String> {
    let records = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let (sql, parameter) = if let Some(project_id) = project_id {
            (
                "SELECT id,project_id,category,folder_id,relative_path,display_name
                 FROM managed_files WHERE project_id=?1",
                Some(project_id),
            )
        } else {
            (
                "SELECT id,project_id,category,folder_id,relative_path,display_name
                 FROM managed_files",
                None,
            )
        };
        let mut statement = connection.prepare(sql).map_err(|error| error.to_string())?;
        if let Some(project_id) = parameter {
            statement
                .query_map(params![project_id], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                    ))
                })
                .map_err(|error| error.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| error.to_string())?
        } else {
            statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                    ))
                })
                .map_err(|error| error.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| error.to_string())?
        }
    };

    let mut repaired = 0;
    for (id, project_id, stored_category, stored_folder_id, relative_path, display_name) in records
    {
        let source = storage::resolve_relative(root, &relative_path)?;
        if !source.is_file() {
            continue;
        }
        let connection = pool.get().map_err(|error| error.to_string())?;
        if validate_category(&connection, &project_id, &stored_category).is_err() {
            diagnostics::record_log(
                pool,
                "warn",
                "managed_files",
                "跳过未注册的项目文件分类",
                serde_json::json!({
                    "projectId": project_id,
                    "category": stored_category,
                    "fileId": id,
                }),
            );
            continue;
        }
        let category = stored_category.clone();
        let storage_name = workspace::project_storage_name_from_db(&connection, &project_id)?;
        workspace::ensure_project_layout(root, &storage_name)?;
        let folder_id = if category == "literature" {
            None
        } else if validate_project_folder_context(
            &connection,
            &project_id,
            &category,
            stored_folder_id.as_deref(),
        )
        .is_ok()
        {
            stored_folder_id.clone()
        } else {
            None
        };
        let target_directory = project_folder_path(
            &connection,
            root,
            &storage_name,
            &project_id,
            &category,
            folder_id.as_deref(),
        )?;
        fs::create_dir_all(&target_directory).map_err(|error| error.to_string())?;
        let expected = target_directory.join(&display_name);
        let mut target = expected.clone();
        if source != expected && expected.exists() {
            target = next_available_path(&expected);
        }
        let moved = source != target;
        if moved {
            storage::move_path(&source, &target)?;
        }
        let target_relative = storage::relative_string(root, &target)?;
        let final_name = target
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or_else(|| "修复后的文件名无效".to_string())?
            .to_string();
        let extension = target
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("")
            .to_lowercase();
        if !moved
            && stored_category == category
            && stored_folder_id == folder_id
            && relative_path.replace('\\', "/") == target_relative
            && display_name == final_name
        {
            continue;
        }
        let update = connection
            .execute(
                "UPDATE managed_files
                 SET category=?2,folder_id=?3,display_name=?4,relative_path=?5,extension=?6,
                     updated_at=datetime('now') WHERE id=?1",
                params![
                    id,
                    category,
                    folder_id,
                    final_name,
                    target_relative,
                    extension
                ],
            )
            .map_err(|error| error.to_string());
        if let Err(error) = update {
            if moved {
                let _ = storage::move_path(&target, &source);
            }
            return Err(format!("修复文件分类失败：{error}"));
        }
        repaired += 1;
    }
    Ok(repaired)
}

#[tauri::command]
pub fn project_storage_reconcile(state: State<'_, AppState>) -> Result<i64, String> {
    let _operation = state.operation_guard();
    reconcile_all_project_storage(&state.data_root(), &state.pool()).map(|count| count as i64)
}

pub fn reconcile_all_project_storage(root: &Path, pool: &DbPool) -> Result<usize, String> {
    workspace::initialize_storage_names(root, pool)?;
    let mut changed = reconcile_managed_file_categories(root, pool, None)?;
    let projects = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let mut statement = connection
            .prepare("SELECT id,storage_name FROM projects")
            .map_err(|error| error.to_string())?;
        let projects = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        projects
    };
    for (_, storage_name) in &projects {
        workspace::ensure_project_layout(root, storage_name)?;
    }

    let versions = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let mut statement = connection
            .prepare(
                "SELECT v.id,v.file_id,v.relative_path,m.project_id,m.display_name,p.storage_name                  FROM file_versions v                  JOIN managed_files m ON m.id=v.file_id                  JOIN projects p ON p.id=m.project_id",
            )
            .map_err(|error| error.to_string())?;
        let versions = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                ))
            })
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        versions
    };
    for (version_id, file_id, relative, _project_id, display_name, storage_name) in versions {
        let source = storage::resolve_relative(root, &relative)?;
        if !source.is_file() {
            continue;
        }
        let file_name = source
            .file_name()
            .and_then(|value| value.to_str())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("{}-{}", display_name, version_id));
        let target_dir = workspace::project_root(root, &storage_name)
            .join(".g-research")
            .join("versions")
            .join(&file_id);
        fs::create_dir_all(&target_dir).map_err(|error| error.to_string())?;
        let target = target_dir.join(file_name);
        if source == target {
            continue;
        }
        let target = if target.exists() {
            next_available_path(&target)
        } else {
            target
        };
        storage::move_path(&source, &target)?;
        let target_relative = storage::relative_string(root, &target)?;
        let connection = pool.get().map_err(|error| error.to_string())?;
        if let Err(error) = connection.execute(
            "UPDATE file_versions SET relative_path=?2 WHERE id=?1",
            params![version_id, target_relative],
        ) {
            let _ = storage::move_path(&target, &source);
            return Err(format!("迁移文件历史版本失败：{error}"));
        }
        changed += 1;
    }

    for (project_id, storage_name) in projects {
        let legacy = root.join("projects").join(&project_id);
        let active = workspace::project_root(root, &storage_name);
        if legacy != active && legacy.exists() {
            remove_empty_tree(&legacy)?;
        }
    }
    let legacy_versions = root.join("projects").join(".versions");
    if legacy_versions.exists() {
        remove_empty_tree(&legacy_versions)?;
    }
    let connection = pool.get().map_err(|error| error.to_string())?;
    connection
        .execute(
            "INSERT INTO app_settings(key,value,updated_at) VALUES('physical_storage_layout_version','1',datetime('now'))              ON CONFLICT(key) DO UPDATE SET value='1',updated_at=datetime('now')",
            [],
        )
        .map_err(|error| error.to_string())?;
    Ok(changed)
}

fn remove_empty_tree(path: &Path) -> Result<(), String> {
    if !path.is_dir() {
        return Ok(());
    }
    let mut directories = WalkDir::new(path)
        .min_depth(1)
        .contents_first(true)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_dir())
        .map(|entry| entry.path().to_path_buf())
        .collect::<Vec<_>>();
    directories.push(path.to_path_buf());
    for directory in directories {
        if directory.exists()
            && fs::read_dir(&directory)
                .map_err(|error| error.to_string())?
                .next()
                .is_none()
        {
            fs::remove_dir(&directory).map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

fn import_one(
    root: &Path,
    pool: &DbPool,
    project_id: &str,
    category: &str,
    folder_id: Option<&str>,
    source: &Path,
    conflict_mode: &str,
) -> Result<Option<ManagedFile>, String> {
    let display_name = source
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| "文件名无效".to_string())?
        .to_string();
    let target_dir = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let storage_name = workspace::project_storage_name_from_db(&connection, project_id)?;
        workspace::ensure_project_layout(root, &storage_name)?;
        project_folder_path(
            &connection,
            root,
            &storage_name,
            project_id,
            category,
            folder_id,
        )?
    };
    fs::create_dir_all(&target_dir).map_err(|error| error.to_string())?;
    let mut target = target_dir.join(&display_name);
    if target.exists() {
        match conflict_mode {
            "replace" => {}
            "keep_both" => target = next_available_path(&target),
            "cancel" => return Ok(None),
            _ => return Err("同名文件处理方式无效".into()),
        }
    }
    if same_file(source, &target) {
        return Ok(None);
    }

    let target_relative = storage::relative_string(root, &target)?;
    let existing = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        connection
            .query_row(
                "SELECT id,current_hash FROM managed_files WHERE project_id=?1 AND relative_path=?2",
                params![project_id, target_relative],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|error| error.to_string())?
    };
    if existing.is_some() && conflict_mode != "replace" {
        return Err(format!("文件记录已存在：{display_name}"));
    }

    let file_id = existing
        .as_ref()
        .map(|value| value.0.clone())
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let operation_id = Uuid::new_v4().to_string();
    let staged = operation_directory(root).join(format!("{operation_id}.staged"));
    storage::copy_file_atomic(source, &staged)?;
    let new_hash = sha256_file(&staged)?;
    let rollback = operation_directory(root).join(format!("{operation_id}.rollback"));
    let rollback_relative = target
        .exists()
        .then(|| storage::relative_string(root, &rollback))
        .transpose()?;
    let mut journal = FileOperationJournal {
        operation_id: operation_id.clone(),
        file_id: file_id.clone(),
        target_relative: target_relative.clone(),
        staged_relative: storage::relative_string(root, &staged)?,
        rollback_relative,
        new_hash: new_hash.clone(),
        created_version_relatives: Vec::new(),
    };
    write_operation_journal(root, &journal)?;

    if target.exists() {
        if let Err(error) = storage::move_path(&target, &rollback) {
            let _ = cleanup_operation_files(root, &journal, true);
            let _ = remove_operation_journal(root, &operation_id);
            return Err(error);
        }
    }
    if let Err(error) = storage::move_path(&staged, &target) {
        return Err(rollback_file_operation(
            root,
            &journal,
            format!("替换受管文件失败：{error}"),
        ));
    }
    let mut connection = match pool.get() {
        Ok(connection) => connection,
        Err(error) => {
            return Err(rollback_file_operation(
                root,
                &journal,
                format!("获取数据库连接失败：{error}"),
            ));
        }
    };
    let metadata = match fs::metadata(&target) {
        Ok(metadata) => metadata,
        Err(error) => {
            return Err(rollback_file_operation(root, &journal, error.to_string()));
        }
    };
    let observed_mtime_ns = file_mtime_ns(&metadata);
    let extension = target
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_lowercase();
    let final_name = target
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or(&display_name)
        .to_string();
    let mut candidates = Vec::with_capacity(2);
    if rollback.exists() {
        // 必须实测被替换文件的内容：DB 里的 current_hash 只由文件监控或"打开文件"
        // 刷新，用户刚在外部编辑器里保存过时它是陈旧的。用陈旧哈希登记旧版本会让
        // 内容既带着错误哈希入库（日后恢复会被哈希校验拒绝），又可能因撞上已有
        // 哈希被 prepare_versions 跳过复制，随后 rollback 被删除 → 内容彻底丢失。
        let rollback_hash = match sha256_file(&rollback) {
            Ok(hash) => hash,
            Err(error) => return Err(rollback_file_operation(root, &journal, error)),
        };
        let rollback_size = match fs::metadata(&rollback) {
            Ok(metadata) => metadata.len() as i64,
            Err(error) => {
                return Err(rollback_file_operation(root, &journal, error.to_string()));
            }
        };
        candidates.push(VersionCandidate {
            path: rollback.clone(),
            hash: rollback_hash,
            size: rollback_size,
        });
    }
    candidates.push(VersionCandidate {
        path: target.clone(),
        hash: new_hash.clone(),
        size: metadata.len() as i64,
    });
    let prepared =
        match prepare_versions(&connection, root, &file_id, &candidates, Some(&mut journal)) {
            Ok(prepared) => prepared,
            Err(error) => return Err(rollback_file_operation(root, &journal, error)),
        };
    let transaction = match connection.transaction() {
        Ok(transaction) => transaction,
        Err(error) => {
            return Err(rollback_file_operation(
                root,
                &journal,
                format!("创建数据库事务失败：{error}"),
            ));
        }
    };
    let database_result = (|| -> Result<(), String> {
        if existing.is_some() {
            transaction
                .execute(
                    "UPDATE managed_files SET display_name=?2,category=?3,folder_id=?4,relative_path=?5,
                       extension=?6,size_bytes=?7,current_hash=?8,observed_mtime_ns=?9,
                       modified_at=datetime('now'),updated_at=datetime('now') WHERE id=?1",
                    params![
                        &file_id,
                        &final_name,
                        category,
                        folder_id,
                        &target_relative,
                        &extension,
                        metadata.len() as i64,
                        &new_hash,
                        observed_mtime_ns
                    ],
                )
                .map_err(|error| error.to_string())?;
        } else {
            transaction
                .execute(
                    "INSERT INTO managed_files(
                       id,project_id,category,folder_id,display_name,relative_path,extension,
                       size_bytes,current_hash,observed_mtime_ns
                     ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                    params![
                        &file_id,
                        project_id,
                        category,
                        folder_id,
                        &final_name,
                        &target_relative,
                        &extension,
                        metadata.len() as i64,
                        &new_hash,
                        observed_mtime_ns
                    ],
                )
                .map_err(|error| error.to_string())?;
        }
        insert_prepared_versions(&transaction, &prepared)?;
        transaction.commit().map_err(|error| error.to_string())
    })();

    match database_result {
        Ok(()) => {
            cleanup_operation_files(root, &journal, false)?;
            remove_operation_journal(root, &operation_id)?;
            prune_versions(pool, root, &file_id, FILE_VERSION_RETENTION)?;
            let connection = pool.get().map_err(|error| error.to_string())?;
            Ok(Some(query_file(&connection, &file_id)?))
        }
        Err(error) => Err(rollback_file_operation(root, &journal, error)),
    }
}

fn replace_with_journal(
    root: &Path,
    pool: &DbPool,
    replacement: FileReplacement<'_>,
) -> Result<(), String> {
    let FileReplacement {
        file_id,
        source,
        target,
        old_hash,
        new_hash,
        create_new_version,
    } = replacement;
    let operation_id = Uuid::new_v4().to_string();
    let staged = operation_directory(root).join(format!("{operation_id}.staged"));
    let rollback = operation_directory(root).join(format!("{operation_id}.rollback"));
    storage::copy_file_atomic(source, &staged)?;
    let mut journal = FileOperationJournal {
        operation_id: operation_id.clone(),
        file_id: file_id.to_string(),
        target_relative: storage::relative_string(root, target)?,
        staged_relative: storage::relative_string(root, &staged)?,
        rollback_relative: Some(storage::relative_string(root, &rollback)?),
        new_hash: new_hash.to_string(),
        created_version_relatives: Vec::new(),
    };
    write_operation_journal(root, &journal)?;
    if let Err(error) = storage::move_path(target, &rollback) {
        let _ = cleanup_operation_files(root, &journal, true);
        let _ = remove_operation_journal(root, &operation_id);
        return Err(error);
    }
    if let Err(error) = storage::move_path(&staged, target) {
        return Err(rollback_file_operation(
            root,
            &journal,
            format!("恢复历史版本时替换文件失败：{error}"),
        ));
    }
    let mut connection = match pool.get() {
        Ok(connection) => connection,
        Err(error) => {
            return Err(rollback_file_operation(
                root,
                &journal,
                format!("获取数据库连接失败：{error}"),
            ));
        }
    };
    let old_size = match fs::metadata(&rollback) {
        Ok(metadata) => metadata.len() as i64,
        Err(error) => return Err(rollback_file_operation(root, &journal, error.to_string())),
    };
    let size = match fs::metadata(target) {
        Ok(metadata) => metadata.len() as i64,
        Err(error) => return Err(rollback_file_operation(root, &journal, error.to_string())),
    };
    let mut candidates = vec![VersionCandidate {
        path: rollback.clone(),
        hash: old_hash.to_string(),
        size: old_size,
    }];
    if create_new_version {
        candidates.push(VersionCandidate {
            path: target.to_path_buf(),
            hash: new_hash.to_string(),
            size,
        });
    }
    let prepared =
        match prepare_versions(&connection, root, file_id, &candidates, Some(&mut journal)) {
            Ok(prepared) => prepared,
            Err(error) => return Err(rollback_file_operation(root, &journal, error)),
        };
    let transaction = match connection.transaction() {
        Ok(transaction) => transaction,
        Err(error) => {
            return Err(rollback_file_operation(
                root,
                &journal,
                format!("创建数据库事务失败：{error}"),
            ));
        }
    };
    let database_result = (|| -> Result<(), String> {
        transaction
            .execute(
                "UPDATE managed_files SET current_hash=?2,size_bytes=?3,
                   modified_at=datetime('now'),updated_at=datetime('now') WHERE id=?1",
                params![file_id, new_hash, size],
            )
            .map_err(|error| error.to_string())?;
        insert_prepared_versions(&transaction, &prepared)?;
        transaction.commit().map_err(|error| error.to_string())
    })();

    match database_result {
        Ok(()) => {
            cleanup_operation_files(root, &journal, false)?;
            remove_operation_journal(root, &operation_id)
        }
        Err(error) => Err(rollback_file_operation(root, &journal, error)),
    }
}

fn recover_operation(
    root: &Path,
    pool: &DbPool,
    journal: &FileOperationJournal,
) -> Result<(), String> {
    let current_hash = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        connection
            .query_row(
                "SELECT current_hash FROM managed_files WHERE id=?1",
                params![journal.file_id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|error| error.to_string())?
    };
    if current_hash.as_deref() == Some(journal.new_hash.as_str()) {
        cleanup_operation_files(root, journal, false)?;
    } else {
        let staged = storage::resolve_relative(root, &journal.staged_relative)?;
        let rollback_exists = journal
            .rollback_relative
            .as_deref()
            .map(|relative| storage::resolve_relative(root, relative))
            .transpose()?
            .is_some_and(|path| path.exists());
        if staged.exists() && !rollback_exists {
            cleanup_operation_files(root, journal, true)?;
        } else {
            rollback_operation(root, journal)?;
        }
    }
    Ok(())
}

fn rollback_file_operation(
    root: &Path,
    journal: &FileOperationJournal,
    original_error: String,
) -> String {
    match rollback_operation(root, journal) {
        Ok(()) => {
            if let Err(cleanup_error) = remove_operation_journal(root, &journal.operation_id) {
                format!(
                    "{original_error}；文件内容已回滚，但操作日志清理失败：{cleanup_error}"
                )
            } else {
                format!("{original_error}；文件内容已自动回滚")
            }
        }
        Err(rollback_error) => format!(
            "{original_error}；自动回滚失败：{rollback_error}。操作日志已保留，应用下次启动时会再次尝试恢复"
        ),
    }
}

fn rollback_operation(root: &Path, journal: &FileOperationJournal) -> Result<(), String> {
    let target = storage::resolve_relative(root, &journal.target_relative)?;
    let _ = storage::remove_path(&target);
    if let Some(relative) = &journal.rollback_relative {
        let rollback = storage::resolve_relative(root, relative)?;
        if rollback.exists() {
            storage::move_path(&rollback, &target)?;
        }
    }
    cleanup_operation_files(root, journal, true)
}

fn cleanup_operation_files(
    root: &Path,
    journal: &FileOperationJournal,
    remove_created_versions: bool,
) -> Result<(), String> {
    let staged = storage::resolve_relative(root, &journal.staged_relative)?;
    let _ = storage::remove_path(&staged);
    if let Some(relative) = &journal.rollback_relative {
        let rollback = storage::resolve_relative(root, relative)?;
        let _ = storage::remove_path(&rollback);
    }
    if remove_created_versions {
        for relative in &journal.created_version_relatives {
            let path = storage::resolve_relative(root, relative)?;
            let _ = storage::remove_path(&path);
        }
    }
    Ok(())
}

fn prepare_versions(
    connection: &rusqlite::Connection,
    root: &Path,
    file_id: &str,
    candidates: &[VersionCandidate],
    mut journal: Option<&mut FileOperationJournal>,
) -> Result<Vec<PreparedVersion>, String> {
    let tracked = journal.is_some();
    let mut existing_hashes = {
        let mut statement = connection
            .prepare("SELECT hash FROM file_versions WHERE file_id=?1")
            .map_err(|error| error.to_string())?;
        let hashes = statement
            .query_map(params![file_id], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?
            .collect::<Result<HashSet<_>, _>>()
            .map_err(|error| error.to_string())?;
        hashes
    };
    let mut next = next_version_number(connection, file_id)?;
    let mut prepared = Vec::new();

    for candidate in candidates {
        if existing_hashes.contains(&candidate.hash) {
            continue;
        }
        let expected_size =
            u64::try_from(candidate.size).map_err(|_| "历史版本文件大小无效".to_string())?;
        let target = version_target(root, file_id, &candidate.path, next);
        let relative_path = storage::relative_string(root, &target)?;
        if let Some(operation) = journal.as_deref_mut() {
            operation
                .created_version_relatives
                .push(relative_path.clone());
            write_operation_journal(root, operation)?;
        }
        let copied = match storage::copy_file_atomic(&candidate.path, &target) {
            Ok(copied) => copied,
            Err(error) => {
                if !tracked {
                    cleanup_prepared_versions(root, &prepared);
                }
                return Err(format!("创建文件历史版本失败：{error}"));
            }
        };
        if copied != expected_size {
            let _ = storage::remove_path(&target);
            if !tracked {
                cleanup_prepared_versions(root, &prepared);
            }
            return Err(format!(
                "历史版本大小校验失败：预期 {} 字节，实际 {copied} 字节",
                candidate.size
            ));
        }
        prepared.push(PreparedVersion {
            id: Uuid::new_v4().to_string(),
            file_id: file_id.to_string(),
            version_no: next,
            relative_path,
            hash: candidate.hash.clone(),
            size: candidate.size,
        });
        existing_hashes.insert(candidate.hash.clone());
        next += 1;
    }
    Ok(prepared)
}

fn insert_prepared_versions(
    connection: &rusqlite::Connection,
    prepared: &[PreparedVersion],
) -> Result<(), String> {
    for version in prepared {
        connection
            .execute(
                "INSERT INTO file_versions(id,file_id,version_no,relative_path,hash,size_bytes)
                 VALUES(?1,?2,?3,?4,?5,?6)",
                params![
                    &version.id,
                    &version.file_id,
                    version.version_no,
                    &version.relative_path,
                    &version.hash,
                    version.size
                ],
            )
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn cleanup_prepared_versions(root: &Path, prepared: &[PreparedVersion]) {
    for version in prepared {
        if let Ok(path) = storage::resolve_relative(root, &version.relative_path) {
            let _ = storage::remove_path(&path);
        }
    }
}

fn next_version_number(connection: &rusqlite::Connection, file_id: &str) -> Result<i64, String> {
    connection
        .query_row(
            "SELECT COALESCE(MAX(version_no),0)+1 FROM file_versions WHERE file_id=?1",
            params![file_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())
}

fn version_target(root: &Path, file_id: &str, current: &Path, version_no: i64) -> PathBuf {
    let extension = current
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("bin");
    let projects_root = root.join("projects");
    let project_root = current
        .ancestors()
        .find(|path| path.starts_with(&projects_root) && path.join(".g-research").is_dir())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| projects_root.join(".legacy"));
    project_root
        .join(".g-research")
        .join("versions")
        .join(file_id)
        .join(format!("v{version_no:04}-{}.{}", Uuid::new_v4(), extension))
}

fn prune_versions(pool: &DbPool, root: &Path, file_id: &str, keep: i64) -> Result<(), String> {
    let old_versions = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM file_versions WHERE file_id=?1",
                params![file_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        let excess = (count - keep).max(0);
        if excess == 0 {
            connection
                .execute(
                    "UPDATE managed_files SET version_count=?2 WHERE id=?1",
                    params![file_id, count],
                )
                .map_err(|error| error.to_string())?;
            return Ok(());
        }
        let mut statement = connection
            .prepare(
                "SELECT id,relative_path FROM file_versions
                 WHERE file_id=?1 ORDER BY version_no ASC LIMIT ?2",
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map(params![file_id, excess], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| error.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?
    };

    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    for (id, _) in &old_versions {
        transaction
            .execute("DELETE FROM file_versions WHERE id=?1", params![id])
            .map_err(|error| error.to_string())?;
    }
    transaction
        .execute(
            "UPDATE managed_files SET version_count=(
               SELECT COUNT(*) FROM file_versions WHERE file_id=?1
             ) WHERE id=?1",
            params![file_id],
        )
        .map_err(|error| error.to_string())?;
    transaction.commit().map_err(|error| error.to_string())?;
    for (_, relative) in old_versions {
        let path = storage::resolve_relative(root, &relative)?;
        let _ = storage::remove_path(&path);
    }
    Ok(())
}

fn project_folder_total_count(
    folder_id: &str,
    direct_counts: &HashMap<String, i64>,
    children: &HashMap<String, Vec<String>>,
    memo: &mut HashMap<String, i64>,
    visiting: &mut HashSet<String>,
) -> i64 {
    if let Some(value) = memo.get(folder_id) {
        return *value;
    }
    if !visiting.insert(folder_id.to_string()) {
        return *direct_counts.get(folder_id).unwrap_or(&0);
    }
    let descendants = children
        .get(folder_id)
        .map(|items| {
            items
                .iter()
                .map(|child| {
                    project_folder_total_count(child, direct_counts, children, memo, visiting)
                })
                .sum::<i64>()
        })
        .unwrap_or(0);
    visiting.remove(folder_id);
    let total = direct_counts.get(folder_id).copied().unwrap_or(0) + descendants;
    memo.insert(folder_id.to_string(), total);
    total
}

fn validate_project_folder_category(
    connection: &rusqlite::Connection,
    project_id: &str,
    category: &str,
) -> Result<(), String> {
    validate_category(connection, project_id, category)?;
    if category == "literature" {
        Err("文献分类直接使用知识库文件夹层级，不能建立项目文件夹".into())
    } else {
        Ok(())
    }
}

fn validate_project_folder_context(
    connection: &rusqlite::Connection,
    project_id: &str,
    category: &str,
    folder_id: Option<&str>,
) -> Result<(), String> {
    if category == "literature" {
        return if folder_id.is_none() {
            Ok(())
        } else {
            Err("文献分类直接使用知识库文件夹层级，不能指定项目文件夹".into())
        };
    }
    let Some(folder_id) = folder_id else {
        return Ok(());
    };
    let row: Option<(String, String)> = connection
        .query_row(
            "SELECT project_id,category FROM project_file_folders WHERE id=?1",
            params![folder_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let (folder_project_id, folder_category) = row.ok_or_else(|| "目标文件夹不存在".to_string())?;
    if folder_project_id != project_id || folder_category != category {
        return Err("目标文件夹不属于当前项目或分类".into());
    }
    Ok(())
}

fn project_folder_path(
    connection: &rusqlite::Connection,
    root: &Path,
    storage_name: &str,
    project_id: &str,
    category: &str,
    folder_id: Option<&str>,
) -> Result<PathBuf, String> {
    let mut path =
        workspace::project_category_dir(connection, root, storage_name, project_id, category)?;
    let Some(folder_id) = folder_id else {
        return Ok(path);
    };
    validate_project_folder_category(connection, project_id, category)?;
    let mut chain = Vec::new();
    let mut cursor = Some(folder_id.to_string());
    let mut depth = 0;
    while let Some(id) = cursor {
        depth += 1;
        if depth > 32 {
            return Err("项目文件夹层级超过 32 层或存在循环".into());
        }
        let row: Option<(String, Option<String>, String, String)> = connection
            .query_row(
                "SELECT name,parent_id,project_id,category
                 FROM project_file_folders WHERE id=?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        let (name, parent_id, folder_project_id, folder_category) =
            row.ok_or_else(|| "项目文件夹不存在".to_string())?;
        if folder_project_id != project_id || folder_category != category {
            return Err("项目文件夹层级与当前项目或分类不一致".into());
        }
        chain.push(workspace::validate_component(&name, "文件夹名称")?);
        cursor = parent_id;
    }
    chain.reverse();
    for component in chain {
        path = path.join(component);
    }
    Ok(path)
}

fn query_project_folder(
    connection: &rusqlite::Connection,
    id: &str,
) -> Result<ProjectFileFolder, String> {
    let mut folder: ProjectFileFolder = connection
        .query_row(
            "SELECT f.id,f.project_id,f.category,f.name,f.parent_id,f.position,
                    (SELECT COUNT(*) FROM managed_files m WHERE m.folder_id=f.id),
                    (SELECT COUNT(*) FROM project_file_folders c WHERE c.parent_id=f.id),
                    f.created_at,f.updated_at
             FROM project_file_folders f WHERE f.id=?1",
            params![id],
            |row| {
                Ok(ProjectFileFolder {
                    id: row.get(0)?,
                    project_id: row.get(1)?,
                    category: row.get(2)?,
                    name: row.get(3)?,
                    parent_id: row.get(4)?,
                    position: row.get(5)?,
                    direct_file_count: row.get(6)?,
                    total_file_count: 0,
                    child_count: row.get(7)?,
                    created_at: row.get(8)?,
                    updated_at: row.get(9)?,
                })
            },
        )
        .map_err(|error| error.to_string())?;
    folder.total_file_count = connection
        .query_row(
            "WITH RECURSIVE subtree(id) AS (
               SELECT id FROM project_file_folders WHERE id=?1
               UNION ALL
               SELECT f.id FROM project_file_folders f JOIN subtree s ON f.parent_id=s.id
             )
             SELECT COUNT(*) FROM managed_files WHERE folder_id IN (SELECT id FROM subtree)",
            params![id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    Ok(folder)
}

fn query_file(connection: &rusqlite::Connection, id: &str) -> Result<ManagedFile, String> {
    connection
        .query_row(
            "SELECT id,project_id,category,folder_id,display_name,relative_path,extension,
                    size_bytes,version_count,current_hash,modified_at,created_at
             FROM managed_files WHERE id=?1",
            params![id],
            map_file,
        )
        .map_err(|error| error.to_string())
}

fn validate_project(connection: &rusqlite::Connection, project_id: &str) -> Result<(), String> {
    if project_id.trim().is_empty()
        || project_id.contains('/')
        || project_id.contains('\\')
        || project_id.contains("..")
    {
        return Err("项目 ID 无效".into());
    }
    let exists: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM projects WHERE id=?1",
            params![project_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if exists != 1 {
        return Err("项目不存在".into());
    }
    Ok(())
}

fn validate_file_base_name(value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err("文件名不能为空".into());
    }
    if trimmed == "." || trimmed == ".." {
        return Err("文件名无效".into());
    }
    if trimmed.len() > 180 {
        return Err("文件名过长，请控制在 180 个字符以内".into());
    }
    if trimmed.ends_with('.') || trimmed.ends_with(' ') {
        return Err("文件名不能以句点或空格结尾".into());
    }
    if trimmed.chars().any(|character| {
        character.is_control()
            || matches!(
                character,
                '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
            )
    }) {
        return Err("文件名包含 Windows 不允许的字符".into());
    }
    let upper = trimmed.to_ascii_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && matches!(upper.as_bytes()[3], b'1'..=b'9'));
    if reserved {
        return Err("该名称是 Windows 保留名称，请使用其他文件名".into());
    }
    Ok(trimmed.to_string())
}

fn validate_category(
    connection: &rusqlite::Connection,
    project_id: &str,
    category: &str,
) -> Result<(), String> {
    if category == "literature" {
        return Ok(());
    }
    let exists: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM project_file_categories WHERE project_id=?1 AND category_key=?2",
            params![project_id, category],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if exists == 1 {
        Ok(())
    } else {
        Err("文件分类不存在或已被删除".into())
    }
}

fn update_missing_file_notification(
    pool: &DbPool,
    project_id: &str,
    missing_paths: &[String],
) -> Result<(), String> {
    let marker = format!("managed_file_missing:{project_id}");
    let connection = pool.get().map_err(|error| error.to_string())?;
    connection
        .execute(
            "DELETE FROM notifications WHERE category=?1",
            params![marker],
        )
        .map_err(|error| error.to_string())?;
    if missing_paths.is_empty() {
        return Ok(());
    }
    let preview = missing_paths
        .iter()
        .take(5)
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    let suffix = if missing_paths.len() > 5 {
        format!("\n另有 {} 个路径失效", missing_paths.len() - 5)
    } else {
        String::new()
    };
    connection
        .execute(
            "INSERT INTO notifications(id,title,body,category)
             VALUES(?1,'受管文件路径失效',?2,?3)",
            params![
                Uuid::new_v4().to_string(),
                format!("{preview}{suffix}"),
                marker
            ],
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn cleanup_orphan_versions(root: &Path, pool: &DbPool) -> Result<(), String> {
    let versions_root = root.join("projects").join(".versions");
    let mut referenced = HashSet::new();
    let mut missing_rows = Vec::new();
    {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let mut statement = connection
            .prepare("SELECT id,relative_path FROM file_versions")
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| error.to_string())?;
        for row in rows {
            let (id, relative) = row.map_err(|error| error.to_string())?;
            let path = storage::resolve_relative(root, &relative)?;
            if path.is_file() {
                referenced.insert(relative.replace('\\', "/"));
            } else {
                missing_rows.push(id);
            }
        }
    }

    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    for id in missing_rows {
        transaction
            .execute("DELETE FROM file_versions WHERE id=?1", params![id])
            .map_err(|error| error.to_string())?;
    }
    transaction
        .execute(
            "UPDATE managed_files SET version_count=(
               SELECT COUNT(*) FROM file_versions WHERE file_id=managed_files.id
             )",
            [],
        )
        .map_err(|error| error.to_string())?;
    transaction.commit().map_err(|error| error.to_string())?;

    if !versions_root.exists() {
        return Ok(());
    }
    let mut directories = Vec::new();
    for entry in WalkDir::new(&versions_root).follow_links(false) {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry.file_type().is_symlink() {
            return Err(format!(
                "历史版本目录中不允许符号链接：{}",
                entry.path().display()
            ));
        }
        if entry.file_type().is_dir() {
            directories.push(entry.path().to_path_buf());
            continue;
        }
        if entry.file_type().is_file() {
            let relative = storage::relative_string(root, entry.path())?;
            if !referenced.contains(&relative) {
                storage::remove_path(entry.path())?;
            }
        }
    }
    directories.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
    for directory in directories {
        if directory != versions_root
            && fs::read_dir(&directory)
                .map_err(|error| error.to_string())?
                .next()
                .is_none()
        {
            fs::remove_dir(&directory).map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

fn write_operation_journal(root: &Path, journal: &FileOperationJournal) -> Result<(), String> {
    storage::atomic_write_json(
        &operation_directory(root).join(format!("{}.json", journal.operation_id)),
        journal,
    )
}

fn remove_operation_journal(root: &Path, operation_id: &str) -> Result<(), String> {
    storage::remove_path(&operation_directory(root).join(format!("{operation_id}.json")))
}

fn operation_directory(root: &Path) -> PathBuf {
    root.join("cache").join("file-operations")
}

fn file_mtime_ns(metadata: &fs::Metadata) -> Option<i64> {
    let nanos = metadata
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_nanos();
    i64::try_from(nanos).ok()
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|error| error.to_string())?;
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; 128 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Ok(format!("{:x}", digest.finalize()))
}

fn next_available_path(path: &Path) -> PathBuf {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("file");
    let extension = path.extension().and_then(|value| value.to_str());
    for index in 1..10_000 {
        let name = match extension {
            Some(extension) => format!("{stem} ({index}).{extension}"),
            None => format!("{stem} ({index})"),
        };
        let candidate = parent.join(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    path.to_path_buf()
}

fn same_file(left: &Path, right: &Path) -> bool {
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::create_pool;

    fn insert_project(pool: &DbPool) {
        let connection = pool.get().expect("database connection");
        connection
            .execute(
                "INSERT INTO projects(
                   id,name,goal,description,status,priority,storage_name
                 ) VALUES('p1','Demo','Goal','Description','active',3,'p1')",
                [],
            )
            .expect("insert project");
        connection
            .execute(
                "INSERT INTO project_file_categories(
                   project_id,category_key,display_name,storage_name,position,is_hidden
                 ) VALUES('p1','project_materials','__竞赛证书附件','竞赛证书附件',910,1)",
                [],
            )
            .expect("insert hidden project material category");
        connection
            .execute(
                "INSERT INTO project_file_categories(
                   project_id,category_key,display_name,storage_name,position,is_hidden
                 ) VALUES('p1','code_models','__竞赛代码附件','竞赛代码附件',900,1)",
                [],
            )
            .expect("insert hidden code category");
    }

    #[test]
    fn file_page_parameters_are_bounded() {
        assert_eq!(
            normalize_file_page(None, None),
            Ok((0, DEFAULT_FILE_PAGE_SIZE))
        );
        assert_eq!(normalize_file_page(Some(10), Some(100)), Ok((10, 100)));
        assert!(normalize_file_page(Some(-1), Some(50)).is_err());
        assert!(normalize_file_page(Some(0), Some(0)).is_err());
        assert!(normalize_file_page(Some(0), Some(MAX_FILE_PAGE_SIZE + 1)).is_err());
    }

    #[test]
    fn category_rename_moves_physical_directory_and_updates_managed_paths() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path().join("data");
        let pool = create_pool(&root).expect("database pool");
        insert_project(&pool);
        let category_key = "custom_1234567890abcdef";
        let old_storage = "原始分类 [12345678]";
        let old_file = root
            .join("projects")
            .join("p1")
            .join(old_storage)
            .join("子目录")
            .join("资料.txt");
        fs::create_dir_all(old_file.parent().expect("old file parent"))
            .expect("create category directory");
        fs::write(&old_file, b"category-data").expect("write managed file");
        let old_relative = storage::relative_string(&root, &old_file).expect("old relative path");
        {
            let connection = pool.get().expect("database connection");
            connection
                .execute(
                    "INSERT INTO project_file_categories(
                       project_id,category_key,display_name,storage_name,position,is_hidden
                     ) VALUES('p1',?1,'原始分类',?2,10,0)",
                    params![category_key, old_storage],
                )
                .expect("insert visible category");
            connection
                .execute(
                    "INSERT INTO managed_files(
                       id,project_id,category,display_name,relative_path,extension,size_bytes,current_hash
                     ) VALUES('category-file','p1',?1,'资料.txt',?2,'txt',13,'hash')",
                    params![category_key, old_relative],
                )
                .expect("insert managed file");
        }

        let renamed =
            rename_project_file_category(&root, &pool, "p1", category_key, "重新命名分类")
                .expect("rename category");
        assert_eq!(renamed.display_name, "重新命名分类");

        let new_storage = "重新命名分类 [12345678]";
        let new_file = root
            .join("projects")
            .join("p1")
            .join(new_storage)
            .join("子目录")
            .join("资料.txt");
        assert!(!root.join("projects").join("p1").join(old_storage).exists());
        assert_eq!(fs::read(&new_file).expect("renamed file"), b"category-data");

        let connection = pool.get().expect("database connection");
        let stored_storage: String = connection
            .query_row(
                "SELECT storage_name FROM project_file_categories
                 WHERE project_id='p1' AND category_key=?1",
                params![category_key],
                |row| row.get(0),
            )
            .expect("stored category path");
        assert_eq!(stored_storage, new_storage);
        let stored_relative: String = connection
            .query_row(
                "SELECT relative_path FROM managed_files WHERE id='category-file'",
                [],
                |row| row.get(0),
            )
            .expect("stored managed path");
        assert_eq!(
            stored_relative,
            storage::relative_string(&root, &new_file).expect("new relative path")
        );
    }

    #[test]
    fn discovers_files_and_folders_copied_directly_into_project_storage() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path().join("data");
        let pool = create_pool(&root).expect("database pool");
        insert_project(&pool);
        {
            let connection = pool.get().expect("database connection");
            connection
                .execute(
                    "INSERT INTO project_file_categories(
                       project_id,category_key,display_name,storage_name,position,is_hidden
                     ) VALUES('p1','custom_docs','资料','资料',10,0)",
                    [],
                )
                .expect("insert visible category");
            let category_root =
                workspace::project_category_dir(&connection, &root, "p1", "p1", "custom_docs")
                    .expect("category root");
            fs::create_dir_all(category_root.join("外部子目录")).expect("create external folder");
            fs::write(category_root.join("根目录.txt"), b"root file")
                .expect("write external root file");
            fs::write(
                category_root.join("外部子目录").join("子文件.txt"),
                b"nested file",
            )
            .expect("write external nested file");
        }

        assert_eq!(
            sync_project_external_changes(&root, &pool, "p1", false)
                .expect("discover external entries"),
            3
        );
        let connection = pool.get().expect("database connection");
        let folder_id: String = connection
            .query_row(
                "SELECT id FROM project_file_folders
                 WHERE project_id='p1' AND category='custom_docs' AND name='外部子目录'",
                [],
                |row| row.get(0),
            )
            .expect("external folder registered");
        let root_file_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM managed_files
                 WHERE project_id='p1' AND category='custom_docs' AND folder_id IS NULL
                   AND display_name='根目录.txt'",
                [],
                |row| row.get(0),
            )
            .expect("root file count");
        let nested_file_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM managed_files
                 WHERE project_id='p1' AND category='custom_docs' AND folder_id=?1
                   AND display_name='子文件.txt'",
                params![folder_id],
                |row| row.get(0),
            )
            .expect("nested file count");
        let version_count: i64 = connection
            .query_row(
                "SELECT COALESCE(SUM(version_count),0) FROM managed_files
                 WHERE project_id='p1' AND category='custom_docs'",
                [],
                |row| row.get(0),
            )
            .expect("version count");
        assert_eq!(root_file_count, 1);
        assert_eq!(nested_file_count, 1);
        assert_eq!(version_count, 2);
        drop(connection);

        assert_eq!(
            sync_project_external_changes(&root, &pool, "p1", false)
                .expect("repeat discovery is idempotent"),
            0
        );
    }

    #[test]
    fn ignores_office_lock_files_and_cleans_legacy_transient_records() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path().join("data");
        let pool = create_pool(&root).expect("database pool");
        insert_project(&pool);
        let category_root = {
            let connection = pool.get().expect("database connection");
            connection
                .execute(
                    "INSERT INTO project_file_categories(
                       project_id,category_key,display_name,storage_name,position,is_hidden
                     ) VALUES('p1','custom_docs','资料','资料',10,0)",
                    [],
                )
                .expect("insert visible category");
            workspace::project_category_dir(&connection, &root, "p1", "p1", "custom_docs")
                .expect("category root")
        };
        fs::create_dir_all(&category_root).expect("create category root");
        let lock_file = category_root.join("~$论文初稿.docx");
        fs::write(&lock_file, b"office-lock").expect("write office lock file");

        assert_eq!(
            sync_project_external_changes(&root, &pool, "p1", false)
                .expect("ignore office lock file"),
            0
        );
        {
            let connection = pool.get().expect("database connection");
            let count: i64 = connection
                .query_row(
                    "SELECT COUNT(*) FROM managed_files WHERE project_id='p1'",
                    [],
                    |row| row.get(0),
                )
                .expect("managed file count");
            assert_eq!(count, 0);
        }

        let lock_relative =
            storage::relative_string(&root, &lock_file).expect("lock relative path");
        let version_path = workspace::project_root(&root, "p1")
            .join(".g-research")
            .join("versions")
            .join("ghost-lock")
            .join("v0001-test.docx");
        fs::create_dir_all(version_path.parent().expect("version parent"))
            .expect("create version directory");
        fs::write(&version_path, b"snapshot").expect("write version snapshot");
        let version_relative =
            storage::relative_string(&root, &version_path).expect("version relative path");
        {
            let connection = pool.get().expect("database connection");
            connection
                .execute(
                    "INSERT INTO managed_files(
                       id,project_id,category,display_name,relative_path,extension,
                       size_bytes,current_hash,version_count
                     ) VALUES('ghost-lock','p1','custom_docs','~$论文初稿.docx',?1,'docx',
                       11,'ghost',1)",
                    params![lock_relative],
                )
                .expect("insert legacy transient managed file");
            connection
                .execute(
                    "INSERT INTO file_versions(
                       id,file_id,version_no,relative_path,hash,size_bytes
                     ) VALUES('ghost-version','ghost-lock',1,?1,'ghost',8)",
                    params![version_relative],
                )
                .expect("insert legacy transient version");
        }

        assert_eq!(
            sync_project_external_changes(&root, &pool, "p1", false)
                .expect("clean legacy transient record"),
            1
        );
        let connection = pool.get().expect("database connection");
        let managed_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM managed_files WHERE id='ghost-lock'",
                [],
                |row| row.get(0),
            )
            .expect("legacy managed record count");
        let version_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM file_versions WHERE id='ghost-version'",
                [],
                |row| row.get(0),
            )
            .expect("legacy version record count");
        assert_eq!(managed_count, 0);
        assert_eq!(version_count, 0);
        assert!(
            lock_file.is_file(),
            "must not delete Office's live lock file"
        );
        assert!(
            !version_path.exists(),
            "stale internal snapshot should be removed"
        );
    }

    #[test]
    fn metadata_observation_skips_unchanged_files_and_detects_size_changes() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path().join("data");
        let source_directory = directory.path().join("source");
        fs::create_dir_all(&source_directory).expect("create source directory");
        let source = source_directory.join("observed.txt");
        let pool = create_pool(&root).expect("database pool");
        insert_project(&pool);

        fs::write(&source, b"first").expect("write source");
        let imported = import_one(
            &root,
            &pool,
            "p1",
            "project_materials",
            None,
            &source,
            "replace",
        )
        .expect("import file")
        .expect("managed file");

        {
            let connection = pool.get().expect("database connection");
            connection
                .execute(
                    "UPDATE managed_files SET observed_mtime_ns=NULL WHERE id=?1",
                    params![imported.id],
                )
                .expect("simulate pre-migration observation state");
        }
        assert_eq!(
            sync_project_external_changes(&root, &pool, "p1", false)
                .expect("initialize unchanged file observation"),
            0
        );
        let initialized_observation: Option<i64> = pool
            .get()
            .expect("database connection")
            .query_row(
                "SELECT observed_mtime_ns FROM managed_files WHERE id=?1",
                params![imported.id],
                |row| row.get(0),
            )
            .expect("initialized observation");
        assert!(initialized_observation.is_some());

        let target =
            storage::resolve_relative(&root, &imported.relative_path).expect("managed target");
        fs::write(&target, b"second revision with a different size")
            .expect("modify managed target");
        assert_eq!(
            sync_project_external_changes(&root, &pool, "p1", false).expect("scan changed file"),
            1
        );

        let connection = pool.get().expect("database connection");
        let (size_bytes, observed_mtime_ns, version_count, current_hash): (
            i64,
            Option<i64>,
            i64,
            String,
        ) = connection
            .query_row(
                "SELECT size_bytes,observed_mtime_ns,version_count,current_hash
                 FROM managed_files WHERE id=?1",
                params![imported.id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .expect("observed file state");
        assert_eq!(size_bytes, 37);
        assert!(observed_mtime_ns.is_some());
        // This scenario creates the initial snapshot plus one externally modified revision.
        // Retention is tested separately by replacing the file more than three times.
        assert_eq!(version_count, 2);
        assert_eq!(current_hash, sha256_file(&target).expect("current hash"));
    }

    #[test]
    fn duplicate_managed_file_creates_an_independent_copy() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path().join("data");
        let source_directory = directory.path().join("source");
        fs::create_dir_all(&source_directory).expect("create source directory");
        let source = source_directory.join("duplicate.txt");
        let pool = create_pool(&root).expect("database pool");
        insert_project(&pool);

        fs::write(&source, b"duplicate content").expect("write source");
        let original = import_one(
            &root,
            &pool,
            "p1",
            "project_materials",
            None,
            &source,
            "replace",
        )
        .expect("import original")
        .expect("original file");

        let duplicate =
            duplicate_managed_file(&root, &pool, &original.id).expect("duplicate managed file");

        assert_ne!(original.id, duplicate.id);
        assert_ne!(original.relative_path, duplicate.relative_path);
        assert_eq!(original.project_id, duplicate.project_id);
        assert_eq!(original.category, duplicate.category);
        assert_eq!(original.folder_id, duplicate.folder_id);
        assert_eq!(original.current_hash, duplicate.current_hash);
        assert_eq!(duplicate.version_count, 1);
        assert!(duplicate.display_name.starts_with("duplicate ("));

        let original_path =
            storage::resolve_relative(&root, &original.relative_path).expect("original path");
        let duplicate_path =
            storage::resolve_relative(&root, &duplicate.relative_path).expect("duplicate path");
        assert_eq!(
            fs::read(original_path).expect("read original"),
            fs::read(duplicate_path).expect("read duplicate")
        );

        let count: i64 = pool
            .get()
            .expect("database connection")
            .query_row(
                "SELECT COUNT(*) FROM managed_files WHERE project_id='p1'",
                [],
                |row| row.get(0),
            )
            .expect("managed file count");
        assert_eq!(count, 2);
    }

    #[test]
    fn replacing_a_managed_file_preserves_versions() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path().join("data");
        let source_directory = directory.path().join("source");
        fs::create_dir_all(&source_directory).expect("create source directory");
        let source = source_directory.join("demo.txt");
        let pool = create_pool(&root).expect("database pool");
        insert_project(&pool);

        fs::write(&source, b"first").expect("write first source");
        let first = import_one(
            &root,
            &pool,
            "p1",
            "project_materials",
            None,
            &source,
            "replace",
        )
        .expect("first import")
        .expect("first file");

        fs::write(&source, b"second").expect("write second source");
        let second = import_one(
            &root,
            &pool,
            "p1",
            "project_materials",
            None,
            &source,
            "replace",
        )
        .expect("replacement import")
        .expect("replacement file");

        fs::write(&source, b"third").expect("write third source");
        let third = import_one(
            &root,
            &pool,
            "p1",
            "project_materials",
            None,
            &source,
            "replace",
        )
        .expect("third import")
        .expect("third file");

        fs::write(&source, b"fourth").expect("write fourth source");
        let fourth = import_one(
            &root,
            &pool,
            "p1",
            "project_materials",
            None,
            &source,
            "replace",
        )
        .expect("fourth import")
        .expect("fourth file");

        assert_eq!(first.id, second.id);
        assert_eq!(second.id, third.id);
        assert_eq!(third.id, fourth.id);
        assert_eq!(
            fs::read(storage::resolve_relative(&root, &fourth.relative_path).expect("target path"))
                .expect("read current file"),
            b"fourth"
        );
        let connection = pool.get().expect("database connection");
        let (versions, version_count): (i64, i64) = connection
            .query_row(
                "SELECT (SELECT COUNT(*) FROM file_versions WHERE file_id=?1),version_count
                 FROM managed_files WHERE id=?1",
                params![fourth.id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("version counts");
        assert_eq!(versions, FILE_VERSION_RETENTION);
        assert_eq!(version_count, FILE_VERSION_RETENTION);
    }

    #[test]
    fn recovers_a_swap_that_crashed_before_database_commit() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path().join("data");
        let pool = create_pool(&root).expect("database pool");
        insert_project(&pool);
        let target = root
            .join("projects")
            .join("p1")
            .join("project_materials")
            .join("demo.txt");
        fs::create_dir_all(target.parent().expect("target parent"))
            .expect("create target directory");
        fs::write(&target, b"old").expect("write old target");
        let old_hash = sha256_file(&target).expect("old hash");
        let connection = pool.get().expect("database connection");
        connection
            .execute(
                "INSERT INTO managed_files(
                   id,project_id,category,display_name,relative_path,extension,size_bytes,current_hash
                 ) VALUES('f1','p1','project_materials','demo.txt',
                   'projects/p1/project_materials/demo.txt','txt',3,?1)",
                params![old_hash],
            )
            .expect("insert managed file");
        drop(connection);

        let operation_id = Uuid::new_v4().to_string();
        let staged = operation_directory(&root).join(format!("{operation_id}.staged"));
        let rollback = operation_directory(&root).join(format!("{operation_id}.rollback"));
        fs::create_dir_all(operation_directory(&root)).expect("create operation directory");
        fs::write(&staged, b"new").expect("write staged file");
        let journal = FileOperationJournal {
            operation_id,
            file_id: "f1".into(),
            target_relative: storage::relative_string(&root, &target).expect("target relative"),
            staged_relative: storage::relative_string(&root, &staged).expect("staged relative"),
            rollback_relative: Some(
                storage::relative_string(&root, &rollback).expect("rollback relative"),
            ),
            new_hash: sha256_file(&staged).expect("new hash"),
            created_version_relatives: Vec::new(),
        };
        storage::move_path(&target, &rollback).expect("move target to rollback");
        storage::move_path(&staged, &target).expect("move staged to target");

        recover_operation(&root, &pool, &journal).expect("recover operation");
        assert_eq!(fs::read(&target).expect("read recovered target"), b"old");
        assert!(!rollback.exists());
    }

    #[test]
    fn prepares_version_file_before_database_insert() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path().join("data");
        let pool = create_pool(&root).expect("database pool");
        insert_project(&pool);
        let project_root =
            workspace::ensure_project_layout(&root, "p1").expect("create project layout");
        let current = project_root.join("project_materials").join("demo.txt");
        fs::create_dir_all(current.parent().expect("current parent"))
            .expect("create current parent");
        fs::write(&current, b"version-data").expect("write current file");
        let hash = sha256_file(&current).expect("hash current file");
        let relative = storage::relative_string(&root, &current).expect("current relative");
        let mut connection = pool.get().expect("database connection");
        connection
            .execute(
                "INSERT INTO managed_files(
                   id,project_id,category,display_name,relative_path,extension,size_bytes,current_hash
                 ) VALUES('f1','p1','project_materials','demo.txt',?1,'txt',12,?2)",
                params![&relative, &hash],
            )
            .expect("insert managed file");

        let prepared = prepare_versions(
            &connection,
            &root,
            "f1",
            &[VersionCandidate {
                path: current,
                hash,
                size: 12,
            }],
            None,
        )
        .expect("prepare version");
        assert_eq!(prepared.len(), 1);
        assert!(storage::resolve_relative(&root, &prepared[0].relative_path)
            .expect("prepared path")
            .is_file());
        let before: i64 = connection
            .query_row("SELECT COUNT(*) FROM file_versions", [], |row| row.get(0))
            .expect("count before insert");
        assert_eq!(before, 0);

        let transaction = connection.transaction().expect("version transaction");
        insert_prepared_versions(&transaction, &prepared).expect("insert prepared version");
        transaction.commit().expect("commit prepared version");
        let after: i64 = connection
            .query_row("SELECT COUNT(*) FROM file_versions", [], |row| row.get(0))
            .expect("count after insert");
        assert_eq!(after, 1);
    }

    #[test]
    fn cleans_only_operation_artifacts_without_a_journal() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path().join("data");
        let operations = operation_directory(&root);
        fs::create_dir_all(&operations).expect("create operation directory");
        let orphan_staged = operations.join("orphan.staged");
        let orphan_rollback = operations.join("orphan.rollback");
        let interrupted_copy = operations.join(".orphan.staged.copying-test");
        let protected_staged = operations.join("protected.staged");
        let protected_journal = operations.join("protected.json");
        fs::write(&orphan_staged, b"staged").expect("write orphan staged");
        fs::write(&orphan_rollback, b"rollback").expect("write orphan rollback");
        fs::write(&interrupted_copy, b"partial").expect("write interrupted copy");
        fs::write(&protected_staged, b"protected").expect("write protected staged");
        fs::write(&protected_journal, b"{}").expect("write protected journal");

        let removed = cleanup_orphan_operation_files(&root).expect("cleanup orphan operations");
        assert_eq!(removed, 3);
        assert!(!orphan_staged.exists());
        assert!(!orphan_rollback.exists());
        assert!(!interrupted_copy.exists());
        assert!(protected_staged.exists());
        assert!(protected_journal.exists());
    }

    #[test]
    fn reconciles_database_category_with_managed_storage_path() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path().join("data");
        let pool = create_pool(&root).expect("database pool");
        insert_project(&pool);
        let wrong_path = root
            .join("projects")
            .join("p1")
            .join("other")
            .join("paper.docx");
        fs::create_dir_all(wrong_path.parent().expect("wrong path parent"))
            .expect("create wrong category");
        fs::write(&wrong_path, b"document").expect("write managed file");
        let connection = pool.get().expect("database connection");
        connection
            .execute(
                "INSERT INTO project_file_categories(
                   project_id,category_key,display_name,storage_name,position
                 ) VALUES('p1','manuscripts','论文','论文',1)",
                [],
            )
            .expect("insert manuscript category");
        connection
            .execute(
                "INSERT INTO managed_files(
                   id,project_id,category,display_name,relative_path,extension,size_bytes,current_hash
                 ) VALUES('f-reconcile','p1','manuscripts','paper.docx',
                   'projects/p1/other/paper.docx','docx',8,'hash')",
                [],
            )
            .expect("insert mismatched file");
        drop(connection);

        let repaired = reconcile_managed_file_categories(&root, &pool, Some("p1"))
            .expect("reconcile categories");
        assert_eq!(repaired, 1);
        let connection = pool.get().expect("database connection");
        let expected =
            workspace::project_category_dir(&connection, &root, "p1", "p1", "manuscripts")
                .expect("manuscript directory")
                .join("paper.docx");
        drop(connection);
        let expected_relative =
            storage::relative_string(&root, &expected).expect("expected relative path");
        assert!(expected.is_file());
        assert!(!wrong_path.exists());
        let connection = pool.get().expect("database connection");
        let (category, relative): (String, String) = connection
            .query_row(
                "SELECT category,relative_path FROM managed_files WHERE id='f-reconcile'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("query repaired file");
        assert_eq!(category, "manuscripts");
        assert_eq!(relative, expected_relative);
    }

    #[test]
    fn rejects_windows_invalid_file_names() {
        assert!(validate_file_base_name("valid name").is_ok());
        assert!(validate_file_base_name("bad:name").is_err());
        assert!(validate_file_base_name("trailing.").is_err());
        assert!(validate_file_base_name("CON").is_err());
        assert!(validate_file_base_name("../escape").is_err());
    }

    #[test]
    fn containing_folder_accepts_unicode_file_and_directory_paths() {
        let root = tempfile::tempdir().expect("temporary directory");
        let folder = root.path().join("柔性文献");
        fs::create_dir_all(&folder).expect("create unicode directory");
        let file = folder.join("测试论文.pdf");
        fs::write(&file, b"pdf").expect("create unicode file");

        assert_eq!(
            containing_folder(&file).expect("resolve file folder"),
            folder
        );
        assert_eq!(containing_folder(&folder).expect("resolve folder"), folder);
    }

    #[test]
    fn containing_folder_rejects_missing_path() {
        let root = tempfile::tempdir().expect("temporary directory");
        let missing = root.path().join("missing.pdf");
        assert!(containing_folder(&missing).is_err());
    }
}
