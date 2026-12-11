use crate::{
    db::DbPool,
    models::{
        CompetitionFileFolder, CompetitionFileItem, CompetitionFilesImportInput,
        CompetitionFilesImportResult, CompetitionFolderCreateInput, CompetitionProject,
        CompetitionProjectCreateInput, CompetitionProjectUpdateInput, FileImportFailure,
        FileMoveInput, FileRenameInput, FileVersion, FolderMoveInput, FolderRenameInput,
    },
    services::{
        diagnostics,
        import_operation::{self, ImportEntityKind},
        import_tree,
        independent_file_history::{self, IndependentFileKind},
        path_operation::{self, PathEntityKind},
        storage, timezone, trash, workspace,
    },
    state::AppState,
};
use rusqlite::{params, OptionalExtension};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};
use tauri::State;
use uuid::Uuid;

const MAX_COMPETITION_NAME_UNITS: usize = 160;
const MAX_FOLDER_DEPTH: usize = 32;

fn validate_name(value: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() {
        return Err("竞赛项目名称不能为空".into());
    }
    if value.encode_utf16().count() > MAX_COMPETITION_NAME_UNITS {
        return Err(format!(
            "竞赛项目名称过长，请控制在 {MAX_COMPETITION_NAME_UNITS} 个字符以内"
        ));
    }
    Ok(value.to_string())
}

fn competition_root(root: &Path, competition_id: &str) -> PathBuf {
    root.join("competition-files").join(competition_id)
}

fn path_operation_error(action: &str, error: String, rollback: Result<(), String>) -> String {
    match rollback {
        Ok(()) => format!("{action}：{error}；已恢复原位置"),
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
            "竞赛文件路径操作已提交，但清理将在下次启动继续",
            serde_json::json!({
                "operationId": journal.operation_id.as_str(),
                "entityId": journal.entity_id.as_str(),
                "error": error,
            }),
        );
    }
}

fn role_root(root: &Path, competition_id: &str, role: &str) -> Result<PathBuf, String> {
    match role {
        "code" => Ok(competition_root(root, competition_id).join("code")),
        "certificate" => Ok(competition_root(root, competition_id).join("certificates")),
        _ => Err("竞赛文件类型无效".into()),
    }
}

fn competition_exists(
    connection: &rusqlite::Connection,
    competition_id: &str,
) -> Result<(), String> {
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
    Ok(())
}

fn folder_path(
    connection: &rusqlite::Connection,
    root: &Path,
    competition_id: &str,
    folder_id: Option<&str>,
) -> Result<PathBuf, String> {
    let mut path = role_root(root, competition_id, "code")?;
    let Some(folder_id) = folder_id else {
        return Ok(path);
    };
    let mut chain = Vec::<String>::new();
    let mut cursor = Some(folder_id.to_string());
    let mut depth = 0usize;
    while let Some(id) = cursor {
        depth += 1;
        if depth > MAX_FOLDER_DEPTH {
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
        let (folder_competition_id, parent_id, storage_name) =
            row.ok_or_else(|| "竞赛代码文件夹不存在".to_string())?;
        if folder_competition_id != competition_id {
            return Err("不能使用其他竞赛项目的代码文件夹".into());
        }
        // 同个人文件：存储名未校验时可能把路径整体替换到数据目录之外。
        chain.push(workspace::validate_component(
            &storage_name,
            "竞赛文件夹存储名称",
        )?);
        cursor = parent_id;
    }
    chain.reverse();
    for segment in chain {
        path.push(segment);
    }
    Ok(path)
}

fn folder_depth(
    connection: &rusqlite::Connection,
    competition_id: &str,
    folder_id: Option<&str>,
) -> Result<usize, String> {
    let mut cursor = folder_id.map(str::to_string);
    let mut depth = 0usize;
    while let Some(id) = cursor {
        depth += 1;
        if depth > import_tree::MAX_MANAGED_FOLDER_DEPTH {
            return Err("竞赛代码文件夹层级超过 32 层或存在循环".into());
        }
        let row: Option<(String, Option<String>)> = connection
            .query_row(
                "SELECT competition_id,parent_id FROM competition_file_folders WHERE id=?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        let (owner, parent_id) = row.ok_or_else(|| "竞赛代码文件夹不存在".to_string())?;
        if owner != competition_id {
            return Err("不能使用其他竞赛项目的代码文件夹".into());
        }
        cursor = parent_id;
    }
    Ok(depth)
}

fn import_folder_storage_name(id: &str) -> Result<String, String> {
    let short = id
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .take(12)
        .collect::<String>();
    workspace::validate_component(&format!("folder-{short}"), "文件夹存储名称")
}

fn next_available_folder_name(
    connection: &rusqlite::Connection,
    competition_id: &str,
    parent_id: Option<&str>,
    base: &str,
) -> Result<String, String> {
    for index in 0..10_000 {
        let candidate = import_tree::numbered_component(base, index)?;
        let exists: bool = connection
            .query_row(
                "SELECT EXISTS(
                   SELECT 1 FROM competition_file_folders
                   WHERE competition_id=?1 AND parent_id IS ?2 AND name=?3 COLLATE NOCASE
                 )",
                params![competition_id, parent_id, &candidate],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if !exists {
            return Ok(candidate);
        }
    }
    Err("无法生成不冲突的代码文件夹名称".into())
}

fn create_import_folder(
    connection: &rusqlite::Connection,
    root: &Path,
    competition_id: &str,
    parent_id: Option<&str>,
    parent_path: &Path,
    requested_name: &str,
    journal: &mut import_operation::ImportOperationJournal,
) -> Result<(String, PathBuf), String> {
    let name = next_available_folder_name(connection, competition_id, parent_id, requested_name)?;
    let id = Uuid::new_v4().to_string();
    let storage_name = import_folder_storage_name(&id)?;
    let target = parent_path.join(&storage_name);
    import_operation::plan(
        root,
        journal,
        ImportEntityKind::CompetitionFolder,
        &id,
        &target,
    )?;
    fs::create_dir(&target).map_err(|error| format!("创建导入代码文件夹失败：{error}"))?;
    connection
        .execute(
            "INSERT INTO competition_file_folders(
               id,competition_id,parent_id,name,storage_name
             ) VALUES(?1,?2,?3,?4,?5)",
            params![&id, competition_id, parent_id, &name, &storage_name],
        )
        .map_err(|error| format!("保存导入代码文件夹失败：{error}"))?;
    Ok((id, target))
}

struct CompetitionImportFile<'a> {
    competition_id: &'a str,
    file_role: &'a str,
    folder_id: Option<&'a str>,
    target_dir: &'a Path,
    source: &'a Path,
}

fn import_file_into_folder(
    connection: &rusqlite::Connection,
    root: &Path,
    input: CompetitionImportFile<'_>,
    journal: &mut import_operation::ImportOperationJournal,
) -> Result<CompetitionFileItem, String> {
    let CompetitionImportFile {
        competition_id,
        file_role,
        folder_id,
        target_dir,
        source,
    } = input;
    let display_name = import_tree::validate_file(source)?;
    let target = next_available_path(&target_dir.join(&display_name));
    let id = Uuid::new_v4().to_string();
    import_operation::plan(
        root,
        journal,
        ImportEntityKind::CompetitionFile,
        &id,
        &target,
    )?;
    let copied = storage::copy_file_atomic(source, &target)?;
    let relative_path = storage::relative_string(root, &target)?;
    let extension = target
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let stored_name = target
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| "导入后的竞赛文件名无效".to_string())?
        .to_string();
    let now = timezone::rfc3339();
    connection
        .execute(
            "INSERT INTO competition_files(
               id,competition_id,folder_id,file_role,display_name,relative_path,extension,size_bytes,
               modified_at,created_at,updated_at
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?9,?9)",
            params![
                &id,
                competition_id,
                folder_id,
                file_role,
                &stored_name,
                &relative_path,
                &extension,
                copied.min(i64::MAX as u64) as i64,
                &now,
            ],
        )
        .map_err(|error| format!("保存竞赛文件记录失败：{error}"))?;
    Ok(CompetitionFileItem {
        id,
        competition_id: competition_id.to_string(),
        folder_id: folder_id.map(str::to_string),
        file_role: file_role.to_string(),
        display_name: stored_name,
        extension,
        size_bytes: copied.min(i64::MAX as u64) as i64,
        version_count: 0,
        modified_at: now.clone(),
        created_at: now,
    })
}

fn import_competition_source(
    root: &Path,
    pool: &DbPool,
    competition_id: &str,
    file_role: &str,
    destination_folder_id: Option<&str>,
    source: &Path,
    journal: &mut import_operation::ImportOperationJournal,
) -> Result<(Vec<CompetitionFileItem>, usize), String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    competition_exists(&connection, competition_id)?;
    let target_dir = if file_role == "code" {
        folder_path(&connection, root, competition_id, destination_folder_id)?
    } else {
        role_root(root, competition_id, "certificate")?
    };
    fs::create_dir_all(&target_dir).map_err(|error| error.to_string())?;

    if source.is_file() {
        let file = import_file_into_folder(
            &connection,
            root,
            CompetitionImportFile {
                competition_id,
                file_role,
                folder_id: if file_role == "code" {
                    destination_folder_id
                } else {
                    None
                },
                target_dir: &target_dir,
                source,
            },
            journal,
        )?;
        return Ok((vec![file], 0));
    }
    if !source.is_dir() {
        return Err("仅支持导入普通文件或文件夹".into());
    }
    if file_role != "code" {
        return Err("获奖证书仅支持导入文件，不支持文件夹".into());
    }

    let parent_depth = folder_depth(&connection, competition_id, destination_folder_id)?;
    let tree = import_tree::inspect_directory(source, parent_depth)?;
    let (root_folder_id, root_target) = create_import_folder(
        &connection,
        root,
        competition_id,
        destination_folder_id,
        &target_dir,
        &tree.root_name,
        journal,
    )?;
    let mut folder_map = HashMap::<PathBuf, (String, PathBuf)>::new();
    folder_map.insert(PathBuf::new(), (root_folder_id, root_target));
    let mut folder_count = 1usize;

    for directory in tree.directories {
        let parent_relative = directory
            .relative_path
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_path_buf();
        let (parent_id, parent_path) = folder_map
            .get(&parent_relative)
            .cloned()
            .ok_or_else(|| format!("导入目录树父级缺失：{}", directory.relative_path.display()))?;
        let (folder_id, target) = create_import_folder(
            &connection,
            root,
            competition_id,
            Some(&parent_id),
            &parent_path,
            &directory.name,
            journal,
        )?;
        folder_map.insert(directory.relative_path, (folder_id, target));
        folder_count += 1;
    }

    let mut files = Vec::with_capacity(tree.files.len());
    for file in tree.files {
        let (folder_id, target_dir) = folder_map
            .get(&file.relative_parent)
            .cloned()
            .ok_or_else(|| format!("导入文件父级缺失：{}", file.source_path.display()))?;
        files.push(import_file_into_folder(
            &connection,
            root,
            CompetitionImportFile {
                competition_id,
                file_role,
                folder_id: Some(&folder_id),
                target_dir: &target_dir,
                source: &file.source_path,
            },
            journal,
        )?);
    }
    Ok((files, folder_count))
}

fn finish_import_operation(
    root: &Path,
    pool: &DbPool,
    journal: &mut import_operation::ImportOperationJournal,
) -> Result<(), String> {
    if let Err(error) = import_operation::mark_committed(root, journal) {
        let rollback = import_operation::rollback(root, pool, journal);
        return Err(match rollback {
            Ok(()) => format!("提交导入操作日志失败：{error}；已回滚本次导入"),
            Err(rollback_error) => format!(
                "提交导入操作日志失败：{error}；自动回滚失败：{rollback_error}，下次启动会继续恢复"
            ),
        });
    }
    if let Err(error) = import_operation::finalize(root, journal) {
        diagnostics::record_log(
            pool,
            "warning",
            "import_operation",
            "竞赛文件导入已提交，但操作日志将在下次启动清理",
            serde_json::json!({
                "operationId": journal.operation_id.as_str(),
                "error": error,
            }),
        );
    }
    Ok(())
}

fn map_file(row: &rusqlite::Row<'_>) -> rusqlite::Result<CompetitionFileItem> {
    Ok(CompetitionFileItem {
        id: row.get(0)?,
        competition_id: row.get(1)?,
        folder_id: row.get(2)?,
        file_role: row.get(3)?,
        display_name: row.get(4)?,
        extension: row.get(5)?,
        size_bytes: row.get(6)?,
        version_count: row.get(7)?,
        modified_at: row.get(8)?,
        created_at: row.get(9)?,
    })
}

fn query_file(connection: &rusqlite::Connection, id: &str) -> Result<CompetitionFileItem, String> {
    connection
        .query_row(
            "SELECT id,competition_id,folder_id,file_role,display_name,extension,size_bytes,version_count,modified_at,created_at
             FROM competition_files WHERE id=?1",
            params![id],
            map_file,
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "竞赛文件不存在".to_string())
}

fn next_available_path(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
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

fn file_name_with_preserved_extension(
    source: &Path,
    new_base_name: &str,
) -> Result<String, String> {
    let new_base_name = workspace::validate_component(new_base_name, "文件名称")?;
    let extension = source
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    Ok(if extension.is_empty() {
        new_base_name
    } else {
        format!("{new_base_name}.{extension}")
    })
}

pub fn migrate_legacy_attachments(root: &Path, pool: &DbPool) -> Result<usize, String> {
    let legacy = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let mut statement = connection
            .prepare(
                "SELECT f.competition_id,f.managed_file_id,f.file_role,m.display_name,
                        m.relative_path,m.extension,m.modified_at
                 FROM project_competition_files f
                 JOIN managed_files m ON m.id=f.managed_file_id
                 ORDER BY f.competition_id,f.created_at,f.managed_file_id",
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                ))
            })
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        rows
    };

    let mut migrated = 0usize;
    for (
        competition_id,
        managed_file_id,
        role,
        display_name,
        relative_path,
        extension,
        modified_at,
    ) in legacy
    {
        let already_migrated = {
            let connection = pool.get().map_err(|error| error.to_string())?;
            connection
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM competition_files WHERE legacy_managed_file_id=?1)",
                    params![&managed_file_id],
                    |row| row.get::<_, bool>(0),
                )
                .map_err(|error| error.to_string())?
        };
        if already_migrated {
            let connection = pool.get().map_err(|error| error.to_string())?;
            connection
                .execute(
                    "DELETE FROM project_competition_files WHERE competition_id=?1 AND managed_file_id=?2",
                    params![&competition_id, &managed_file_id],
                )
                .map_err(|error| error.to_string())?;
            continue;
        }
        let source = storage::resolve_relative(root, &relative_path)?;
        if !source.is_file() {
            continue;
        }
        let target_dir = role_root(root, &competition_id, &role)?;
        fs::create_dir_all(&target_dir).map_err(|error| error.to_string())?;
        let target = next_available_path(&target_dir.join(&display_name));
        let copied = storage::copy_file_atomic(&source, &target)?;
        let relative = storage::relative_string(root, &target)?;
        let id = Uuid::new_v4().to_string();
        let connection = pool.get().map_err(|error| error.to_string())?;
        let insert = connection.execute(
            "INSERT INTO competition_files(
               id,competition_id,folder_id,file_role,display_name,relative_path,extension,size_bytes,
               modified_at,legacy_managed_file_id,created_at,updated_at
             ) VALUES(?1,?2,NULL,?3,?4,?5,?6,?7,?8,?9,datetime('now'),datetime('now'))",
            params![
                &id,
                &competition_id,
                &role,
                target.file_name().and_then(|value| value.to_str()).unwrap_or(&display_name),
                &relative,
                &extension,
                copied.min(i64::MAX as u64) as i64,
                &modified_at,
                &managed_file_id,
            ],
        );
        if let Err(error) = insert {
            let _ = storage::remove_path(&target);
            return Err(format!("迁移旧竞赛附件失败：{error}"));
        }
        connection
            .execute(
                "DELETE FROM project_competition_files WHERE competition_id=?1 AND managed_file_id=?2",
                params![&competition_id, &managed_file_id],
            )
            .map_err(|error| error.to_string())?;
        migrated += 1;
    }
    Ok(migrated)
}

#[tauri::command]
pub fn competition_projects_all(
    state: State<'_, AppState>,
) -> Result<Vec<CompetitionProject>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            "SELECT c.id,c.name,
                    (SELECT COUNT(*) FROM competition_files f WHERE f.competition_id=c.id AND f.file_role='code'),
                    (SELECT COUNT(*) FROM competition_files f WHERE f.competition_id=c.id AND f.file_role='certificate'),
                    c.created_at,c.updated_at
             FROM project_competitions c
             ORDER BY c.name COLLATE NOCASE,c.id",
        )
        .map_err(|error| error.to_string())?;
    let projects = statement
        .query_map([], |row| {
            Ok(CompetitionProject {
                id: row.get(0)?,
                name: row.get(1)?,
                code_file_count: row.get(2)?,
                certificate_file_count: row.get(3)?,
                created_at: row.get(4)?,
                updated_at: row.get(5)?,
            })
        })
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    Ok(projects)
}

#[tauri::command]
pub fn competition_project_create(
    state: State<'_, AppState>,
    input: CompetitionProjectCreateInput,
) -> Result<String, String> {
    let _operation = state.operation_guard();
    let name = validate_name(&input.name)?;
    let id = Uuid::new_v4().to_string();
    let root = state.data_root();
    let base = competition_root(&root, &id);
    fs::create_dir_all(base.join("code")).map_err(|error| error.to_string())?;
    fs::create_dir_all(base.join("certificates")).map_err(|error| error.to_string())?;
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    if let Err(error) = connection.execute(
        "INSERT INTO project_competitions(id,name) VALUES(?1,?2)",
        params![&id, &name],
    ) {
        let _ = storage::remove_path(&base);
        return Err(error.to_string());
    }
    Ok(id)
}

#[tauri::command]
pub fn competition_project_update(
    state: State<'_, AppState>,
    input: CompetitionProjectUpdateInput,
) -> Result<(), String> {
    let _operation = state.operation_guard();
    let name = validate_name(&input.name)?;
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let changed = connection
        .execute(
            "UPDATE project_competitions SET name=?2,updated_at=datetime('now') WHERE id=?1",
            params![&input.id, &name],
        )
        .map_err(|error| error.to_string())?;
    if changed != 1 {
        return Err("竞赛项目不存在".into());
    }
    Ok(())
}

#[tauri::command]
pub fn competition_project_delete(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let _operation = state.operation_guard();
    let root = state.data_root();
    let pool = state.pool();
    trash::delete_competition_project(&root, &pool, &id)
}

#[tauri::command]
pub fn competition_file_folders_list(
    state: State<'_, AppState>,
    competition_id: String,
    parent_id: Option<String>,
) -> Result<Vec<CompetitionFileFolder>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    competition_exists(&connection, &competition_id)?;
    if let Some(parent_id) = parent_id.as_deref() {
        folder_path(
            &connection,
            &state.data_root(),
            &competition_id,
            Some(parent_id),
        )?;
    }
    let mut statement = connection
        .prepare(
            "SELECT f.id,f.competition_id,f.parent_id,f.name,
                    (SELECT COUNT(*) FROM competition_files p WHERE p.folder_id=f.id AND p.file_role='code'),
                    (SELECT COUNT(*) FROM competition_file_folders c WHERE c.parent_id=f.id),
                    f.created_at,f.updated_at
             FROM competition_file_folders f
             WHERE f.competition_id=?1 AND f.parent_id IS ?2
             ORDER BY f.name COLLATE NOCASE,f.id",
        )
        .map_err(|error| error.to_string())?;
    let folders = statement
        .query_map(params![competition_id, parent_id], |row| {
            Ok(CompetitionFileFolder {
                id: row.get(0)?,
                competition_id: row.get(1)?,
                parent_id: row.get(2)?,
                name: row.get(3)?,
                direct_file_count: row.get(4)?,
                child_count: row.get(5)?,
                created_at: row.get(6)?,
                updated_at: row.get(7)?,
            })
        })
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    Ok(folders)
}

#[tauri::command]
pub fn competition_file_folders_all(
    state: State<'_, AppState>,
    competition_id: String,
) -> Result<Vec<CompetitionFileFolder>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    competition_exists(&connection, &competition_id)?;
    let mut statement = connection
        .prepare(
            "SELECT f.id,f.competition_id,f.parent_id,f.name,
                    (SELECT COUNT(*) FROM competition_files p WHERE p.folder_id=f.id AND p.file_role='code'),
                    (SELECT COUNT(*) FROM competition_file_folders c WHERE c.parent_id=f.id),
                    f.created_at,f.updated_at
             FROM competition_file_folders f
             WHERE f.competition_id=?1
             ORDER BY f.name COLLATE NOCASE,f.id",
        )
        .map_err(|error| error.to_string())?;
    let folders = statement
        .query_map(params![competition_id], |row| {
            Ok(CompetitionFileFolder {
                id: row.get(0)?,
                competition_id: row.get(1)?,
                parent_id: row.get(2)?,
                name: row.get(3)?,
                direct_file_count: row.get(4)?,
                child_count: row.get(5)?,
                created_at: row.get(6)?,
                updated_at: row.get(7)?,
            })
        })
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    Ok(folders)
}

#[tauri::command]
pub fn competition_file_folder_create(
    state: State<'_, AppState>,
    input: CompetitionFolderCreateInput,
) -> Result<CompetitionFileFolder, String> {
    let _operation = state.operation_guard();
    let name = workspace::validate_component(&input.name, "文件夹名称")?;
    let root = state.data_root();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    competition_exists(&connection, &input.competition_id)?;
    let parent_path = folder_path(
        &connection,
        &root,
        &input.competition_id,
        input.parent_id.as_deref(),
    )?;
    let duplicate: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM competition_file_folders
             WHERE competition_id=?1 AND parent_id IS ?2 AND name=?3 COLLATE NOCASE",
            params![&input.competition_id, input.parent_id.as_deref(), &name],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if duplicate > 0 {
        return Err("当前目录中已经存在同名文件夹".into());
    }
    let id = Uuid::new_v4().to_string();
    let short = id
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .take(8)
        .collect::<String>();
    let storage_name = workspace::validate_component(&format!("folder-{short}"), "文件夹存储名称")?;
    let target = parent_path.join(&storage_name);
    fs::create_dir_all(&target).map_err(|error| format!("创建代码文件夹失败：{error}"))?;
    if let Err(error) = connection.execute(
        "INSERT INTO competition_file_folders(id,competition_id,parent_id,name,storage_name)
         VALUES(?1,?2,?3,?4,?5)",
        params![
            &id,
            &input.competition_id,
            input.parent_id.as_deref(),
            &name,
            &storage_name
        ],
    ) {
        let _ = storage::remove_path(&target);
        return Err(format!("保存代码文件夹失败：{error}"));
    }
    Ok(CompetitionFileFolder {
        id,
        competition_id: input.competition_id,
        parent_id: input.parent_id,
        name,
        direct_file_count: 0,
        child_count: 0,
        created_at: timezone::rfc3339(),
        updated_at: timezone::rfc3339(),
    })
}

#[tauri::command]
pub fn competition_file_folder_rename(
    state: State<'_, AppState>,
    input: FolderRenameInput,
) -> Result<(), String> {
    let _operation = state.operation_guard();
    let name = workspace::validate_component(&input.name, "文件夹名称")?;
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let context: Option<(String, Option<String>)> = connection
        .query_row(
            "SELECT competition_id,parent_id FROM competition_file_folders WHERE id=?1",
            params![&input.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let (competition_id, parent_id) = context.ok_or_else(|| "代码文件夹不存在".to_string())?;
    let duplicate: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM competition_file_folders
             WHERE competition_id=?1 AND parent_id IS ?2 AND name=?3 COLLATE NOCASE AND id<>?4",
            params![competition_id, parent_id, name, &input.id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if duplicate > 0 {
        return Err("当前目录中已经存在同名文件夹".into());
    }
    connection
        .execute(
            "UPDATE competition_file_folders SET name=?2,updated_at=datetime('now') WHERE id=?1",
            params![&input.id, &name],
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn descendant_folder_ids(
    connection: &rusqlite::Connection,
    table: &str,
    id: &str,
) -> Result<Vec<String>, String> {
    let sql = format!(
        "WITH RECURSIVE tree(id) AS (
           SELECT id FROM {table} WHERE id=?1
           UNION ALL
           SELECT f.id FROM {table} f JOIN tree t ON f.parent_id=t.id
         ) SELECT id FROM tree"
    );
    let mut statement = connection
        .prepare(&sql)
        .map_err(|error| error.to_string())?;
    let ids = statement
        .query_map(params![id], |row| row.get::<_, String>(0))
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    Ok(ids)
}

fn competition_subtree_height(
    connection: &rusqlite::Connection,
    id: &str,
) -> Result<usize, String> {
    let height: i64 = connection
        .query_row(
            "WITH RECURSIVE tree(id, depth) AS (
               SELECT id, 1 FROM competition_file_folders WHERE id=?1
               UNION ALL
               SELECT f.id, t.depth + 1 FROM competition_file_folders f JOIN tree t ON f.parent_id=t.id
               WHERE t.depth < 64
             ) SELECT COALESCE(MAX(depth), 1) FROM tree",
            params![id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    Ok(height.max(1) as usize)
}

#[tauri::command]
pub fn competition_file_folder_move(
    state: State<'_, AppState>,
    input: FolderMoveInput,
) -> Result<(), String> {
    let _operation = state.operation_guard();
    let (root, pool) = state.workspace_snapshot();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let context: Option<(String, Option<String>, String, String)> = connection
        .query_row(
            "SELECT competition_id,parent_id,name,storage_name FROM competition_file_folders WHERE id=?1",
            params![&input.id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let (competition_id, current_parent, folder_name, storage_name) =
        context.ok_or_else(|| "代码文件夹不存在".to_string())?;
    if current_parent == input.target_parent_id {
        return Ok(());
    }
    let target_depth = if let Some(target_parent_id) = input.target_parent_id.as_deref() {
        let descendants =
            descendant_folder_ids(&connection, "competition_file_folders", &input.id)?;
        if descendants.iter().any(|id| id == target_parent_id) {
            return Err("不能把文件夹移动到自身或其子文件夹中".into());
        }
        folder_path(&connection, &root, &competition_id, Some(target_parent_id))?;
        folder_depth(&connection, &competition_id, Some(target_parent_id))?
    } else {
        0
    };
    let subtree_height = competition_subtree_height(&connection, &input.id)?;
    if target_depth + subtree_height > 32 {
        return Err("移动后文件夹层级将超过 32 层，无法移动".into());
    }
    let duplicate_name: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM competition_file_folders
             WHERE competition_id=?1 AND parent_id IS ?2 AND name=?3 COLLATE NOCASE AND id<>?4",
            params![
                &competition_id,
                input.target_parent_id.as_deref(),
                &folder_name,
                &input.id
            ],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if duplicate_name > 0 {
        return Err("目标目录中已存在同名文件夹".into());
    }
    let source = folder_path(&connection, &root, &competition_id, Some(&input.id))?;
    let target_parent = folder_path(
        &connection,
        &root,
        &competition_id,
        input.target_parent_id.as_deref(),
    )?;
    let target = target_parent.join(&storage_name);
    if target.exists() {
        return Err("目标目录存在同名存储文件夹，无法移动".into());
    }
    let mut journal = path_operation::prepare(
        &root,
        PathEntityKind::CompetitionFolder,
        &input.id,
        &source,
        &target,
    )?;
    if let Err(error) = path_operation::commit_move(&root, &mut journal) {
        let rollback = path_operation::rollback(&root, &journal);
        return Err(path_operation_error("移动代码文件夹失败", error, rollback));
    }
    let old_prefix = format!("{}/", journal.source_relative.trim_end_matches('/'));
    let new_prefix = format!("{}/", journal.target_relative.trim_end_matches('/'));
    let db_result = (|| -> Result<(), String> {
        let transaction = connection
            .transaction()
            .map_err(|error| error.to_string())?;
        transaction
            .execute(
                "UPDATE competition_file_folders SET parent_id=?2,updated_at=datetime('now') WHERE id=?1",
                params![&input.id, input.target_parent_id.as_deref()],
            )
            .map_err(|error| error.to_string())?;
        transaction
            .execute(
                "UPDATE competition_files
                 SET relative_path=?2 || substr(relative_path,length(?1)+1),
                     updated_at=datetime('now')
                 WHERE competition_id=?3 AND substr(relative_path,1,length(?1))=?1",
                params![&old_prefix, &new_prefix, &competition_id],
            )
            .map_err(|error| error.to_string())?;
        transaction.commit().map_err(|error| error.to_string())
    })();
    if let Err(error) = db_result {
        let rollback = path_operation::rollback(&root, &journal);
        return Err(path_operation_error(
            "更新代码文件夹位置失败",
            error,
            rollback,
        ));
    }
    drop(connection);
    finish_path_operation(&pool, &root, &journal);
    Ok(())
}

#[tauri::command]
pub fn competition_file_folder_delete(
    state: State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    let _operation = state.operation_guard();
    let root = state.data_root();
    let pool = state.pool();
    trash::delete_competition_folder(&root, &pool, &id)
}

#[tauri::command]
pub async fn competition_files_list(
    state: State<'_, AppState>,
    competition_id: String,
    file_role: String,
    folder_id: Option<String>,
) -> Result<Vec<CompetitionFileItem>, String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || {
        competition_files_list_blocking(&state, competition_id, file_role, folder_id)
    })
    .await
    .map_err(|error| format!("竞赛文件列表后台任务异常：{error}"))?
}

fn competition_files_list_blocking(
    state: &AppState,
    competition_id: String,
    file_role: String,
    folder_id: Option<String>,
) -> Result<Vec<CompetitionFileItem>, String> {
    if file_role != "code" && file_role != "certificate" {
        return Err("竞赛文件类型无效".into());
    }
    if file_role == "certificate" && folder_id.is_some() {
        return Err("获奖证书不使用代码文件夹".into());
    }
    let root = state.data_root();
    let pool = state.pool();
    {
        let connection = pool.get().map_err(|error| error.to_string())?;
        competition_exists(&connection, &competition_id)?;
        if file_role == "code" {
            folder_path(&connection, &root, &competition_id, folder_id.as_deref())?;
        }
    }
    if file_role == "code" {
        independent_file_history::sync_competition_code_scope(
            &root,
            &pool,
            &competition_id,
            folder_id.as_deref(),
        );
    }
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            "SELECT id,competition_id,folder_id,file_role,display_name,extension,size_bytes,version_count,modified_at,created_at
             FROM competition_files
             WHERE competition_id=?1 AND file_role=?2 AND folder_id IS ?3
             ORDER BY display_name COLLATE NOCASE,id",
        )
        .map_err(|error| error.to_string())?;
    let files = statement
        .query_map(params![competition_id, file_role, folder_id], map_file)
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    Ok(files)
}

#[tauri::command]
pub async fn competition_files_import(
    state: State<'_, AppState>,
    input: CompetitionFilesImportInput,
) -> Result<CompetitionFilesImportResult, String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || competition_files_import_blocking(&state, input))
        .await
        .map_err(|error| format!("竞赛文件导入后台任务异常：{error}"))?
}

#[tauri::command]
pub fn competition_file_blank_create(
    state: State<'_, AppState>,
    competition_id: String,
    folder_id: Option<String>,
    file_kind: String,
) -> Result<CompetitionFileItem, String> {
    let state = (*state).clone();
    let source = import_tree::TemporaryBlankFile::create(&file_kind)?;
    let result = competition_files_import_blocking(
        &state,
        CompetitionFilesImportInput {
            competition_id,
            folder_id,
            file_role: "code".to_string(),
            paths: vec![source.path().to_string_lossy().into_owned()],
        },
    )?;
    if let Some(failure) = result.failures.into_iter().next() {
        return Err(failure.error);
    }
    result
        .imported
        .into_iter()
        .next()
        .ok_or_else(|| "新建空白代码文件失败".to_string())
}

fn competition_files_import_blocking(
    state: &AppState,
    input: CompetitionFilesImportInput,
) -> Result<CompetitionFilesImportResult, String> {
    if input.file_role != "code" && input.file_role != "certificate" {
        return Err("竞赛文件类型无效".into());
    }
    if input.file_role == "certificate" && input.folder_id.is_some() {
        return Err("获奖证书不使用代码文件夹".into());
    }
    let root = state.data_root();
    let pool = state.pool();
    {
        let connection = pool.get().map_err(|error| error.to_string())?;
        competition_exists(&connection, &input.competition_id)?;
        if input.file_role == "code" {
            folder_path(
                &connection,
                &root,
                &input.competition_id,
                input.folder_id.as_deref(),
            )?;
        }
    }

    let mut imported = Vec::new();
    let mut imported_folder_count = 0usize;
    let mut failures = Vec::new();
    for raw in input.paths {
        let source = PathBuf::from(&raw);
        let _operation = state.operation_guard();
        let mut journal = match import_operation::begin(&root) {
            Ok(journal) => journal,
            Err(error) => {
                failures.push(FileImportFailure { path: raw, error });
                continue;
            }
        };
        let result = import_competition_source(
            &root,
            &pool,
            &input.competition_id,
            &input.file_role,
            input.folder_id.as_deref(),
            &source,
            &mut journal,
        );
        match result {
            Ok((files, folder_count)) => {
                if let Err(error) = finish_import_operation(&root, &pool, &mut journal) {
                    failures.push(FileImportFailure { path: raw, error });
                } else {
                    imported.extend(files);
                    imported_folder_count += folder_count;
                }
            }
            Err(error) => {
                let rollback = import_operation::rollback(&root, &pool, &journal);
                let error = match rollback {
                    Ok(()) => error,
                    Err(rollback_error) => {
                        format!("{error}；自动回滚失败：{rollback_error}，下次启动会继续恢复")
                    }
                };
                failures.push(FileImportFailure { path: raw, error });
            }
        }
    }
    Ok(CompetitionFilesImportResult {
        imported,
        imported_folder_count,
        failures,
    })
}

#[tauri::command]
pub async fn competition_file_absolute_path(
    state: State<'_, AppState>,
    id: String,
) -> Result<String, String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || {
        competition_file_absolute_path_blocking(&state, &id)
    })
    .await
    .map_err(|error| format!("竞赛文件打开准备后台任务异常：{error}"))?
}

fn competition_file_absolute_path_blocking(state: &AppState, id: &str) -> Result<String, String> {
    let root = state.data_root();
    let pool = state.pool();
    let (relative, file_role): (String, String) = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        connection
            .query_row(
                "SELECT relative_path,file_role FROM competition_files WHERE id=?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "竞赛文件不存在".to_string())?
    };
    if file_role == "code" {
        independent_file_history::prepare_open(
            &root,
            &pool,
            IndependentFileKind::CompetitionCode,
            id,
        )?;
    }
    let absolute = storage::resolve_relative(&root, &relative)?;
    if !absolute.is_file() {
        return Err("竞赛文件在磁盘中不存在".into());
    }
    Ok(absolute.to_string_lossy().to_string())
}

#[tauri::command]
pub async fn competition_file_versions_list(
    state: State<'_, AppState>,
    file_id: String,
) -> Result<Vec<FileVersion>, String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || {
        independent_file_history::list_versions(
            &state.data_root(),
            &state.pool(),
            IndependentFileKind::CompetitionCode,
            &file_id,
        )
    })
    .await
    .map_err(|error| format!("竞赛代码历史版本读取后台任务异常：{error}"))?
}

#[tauri::command]
pub async fn competition_file_version_restore(
    state: State<'_, AppState>,
    version_id: String,
) -> Result<(), String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = state.operation_guard();
        independent_file_history::restore_version(
            &state.data_root(),
            &state.pool(),
            IndependentFileKind::CompetitionCode,
            &version_id,
        )
    })
    .await
    .map_err(|error| format!("竞赛代码历史版本恢复后台任务异常：{error}"))?
}

#[tauri::command]
pub fn competition_file_folder_reveal(
    state: State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let competition_id: String = connection
        .query_row(
            "SELECT competition_id FROM competition_file_folders WHERE id=?1",
            params![&id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "竞赛代码文件夹不存在".to_string())?;
    let path = folder_path(&connection, &state.data_root(), &competition_id, Some(&id))?;
    crate::commands::files::reveal_existing_path(&path)
}

#[tauri::command]
pub async fn competition_file_duplicate(
    state: State<'_, AppState>,
    id: String,
) -> Result<CompetitionFileItem, String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || {
        let pool = state.pool();
        let root = state.data_root();
        let (file, relative) = {
            let connection = pool.get().map_err(|error| error.to_string())?;
            let file = query_file(&connection, &id)?;
            let relative: String = connection
                .query_row(
                    "SELECT relative_path FROM competition_files WHERE id=?1",
                    params![&id],
                    |row| row.get(0),
                )
                .map_err(|error| error.to_string())?;
            (file, relative)
        };
        let source = storage::resolve_relative(&root, &relative)?;
        if !source.is_file() {
            return Err("竞赛文件在磁盘中不存在，无法复制副本".into());
        }
        let result = competition_files_import_blocking(
            &state,
            CompetitionFilesImportInput {
                competition_id: file.competition_id,
                file_role: file.file_role,
                folder_id: file.folder_id,
                paths: vec![source.to_string_lossy().to_string()],
            },
        )?;
        if let Some(error) = result.failures.into_iter().next() {
            return Err(format!("复制竞赛文件副本失败：{}", error.error));
        }
        result
            .imported
            .into_iter()
            .next()
            .ok_or_else(|| "复制竞赛文件副本失败".to_string())
    })
    .await
    .map_err(|error| format!("复制竞赛文件副本后台任务异常：{error}"))?
}

#[tauri::command]
pub fn competition_file_rename(
    state: State<'_, AppState>,
    input: FileRenameInput,
) -> Result<CompetitionFileItem, String> {
    let _operation = state.operation_guard();
    let root = state.data_root();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let file = query_file(&connection, &input.id)?;
    let relative: String = connection
        .query_row(
            "SELECT relative_path FROM competition_files WHERE id=?1",
            params![&input.id],
            |row| row.get::<_, String>(0),
        )
        .map_err(|error| error.to_string())?;
    let source = storage::resolve_relative(&root, &relative)?;
    let new_name = file_name_with_preserved_extension(&source, &input.new_base_name)?;
    if new_name == file.display_name {
        return Ok(file);
    }
    let target = source
        .parent()
        .ok_or_else(|| "竞赛文件目录无效".to_string())?
        .join(&new_name);
    if storage::target_conflicts(&source, &target) {
        return Err("当前目录中已存在同名文件".into());
    }
    let mut journal = path_operation::prepare(
        &root,
        PathEntityKind::CompetitionFile,
        &input.id,
        &source,
        &target,
    )?;
    if let Err(error) = path_operation::commit_move(&root, &mut journal) {
        let rollback = path_operation::rollback(&root, &journal);
        return Err(path_operation_error("重命名竞赛文件失败", error, rollback));
    }
    let relative = journal.target_relative.clone();
    let result = connection.execute(
        "UPDATE competition_files
         SET display_name=?2,relative_path=?3,extension=?4,
             modified_at=datetime('now'),updated_at=datetime('now')
         WHERE id=?1",
        params![
            &input.id,
            &new_name,
            &relative,
            target
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or("")
                .to_ascii_lowercase(),
        ],
    );
    if let Err(error) = result {
        let rollback = path_operation::rollback(&root, &journal);
        return Err(path_operation_error(
            "更新竞赛文件名称失败",
            error.to_string(),
            rollback,
        ));
    }
    let updated = query_file(&connection, &input.id)?;
    drop(connection);
    finish_path_operation(&pool, &root, &journal);
    Ok(updated)
}

#[tauri::command]
pub fn competition_file_move(
    state: State<'_, AppState>,
    input: FileMoveInput,
) -> Result<CompetitionFileItem, String> {
    let _operation = state.operation_guard();
    let root = state.data_root();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let file = query_file(&connection, &input.id)?;
    if file.file_role != "code" {
        return Err("获奖证书不使用代码文件夹，无需移动目录".into());
    }
    if file.folder_id == input.target_folder_id {
        return Ok(file);
    }
    let relative: String = connection
        .query_row(
            "SELECT relative_path FROM competition_files WHERE id=?1",
            params![&input.id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    let source = storage::resolve_relative(&root, &relative)?;
    let target_dir = folder_path(
        &connection,
        &root,
        &file.competition_id,
        input.target_folder_id.as_deref(),
    )?;
    fs::create_dir_all(&target_dir).map_err(|error| error.to_string())?;
    let target = target_dir.join(&file.display_name);
    if target.exists() {
        return Err("目标文件夹中已存在同名文件".into());
    }
    let mut journal = path_operation::prepare(
        &root,
        PathEntityKind::CompetitionFile,
        &input.id,
        &source,
        &target,
    )?;
    if let Err(error) = path_operation::commit_move(&root, &mut journal) {
        let rollback = path_operation::rollback(&root, &journal);
        return Err(path_operation_error("移动竞赛文件失败", error, rollback));
    }
    let target_relative = journal.target_relative.clone();
    let result = connection.execute(
        "UPDATE competition_files
         SET folder_id=?2,relative_path=?3,modified_at=datetime('now'),updated_at=datetime('now')
         WHERE id=?1",
        params![
            &input.id,
            input.target_folder_id.as_deref(),
            &target_relative
        ],
    );
    if let Err(error) = result {
        let rollback = path_operation::rollback(&root, &journal);
        return Err(path_operation_error(
            "更新竞赛文件位置失败",
            error.to_string(),
            rollback,
        ));
    }
    let updated = query_file(&connection, &input.id)?;
    drop(connection);
    finish_path_operation(&pool, &root, &journal);
    Ok(updated)
}

#[tauri::command]
pub fn competition_file_delete(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let _operation = state.operation_guard();
    let root = state.data_root();
    let pool = state.pool();
    trash::delete_competition_file(&root, &pool, &id)
}
