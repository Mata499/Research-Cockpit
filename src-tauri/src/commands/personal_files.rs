use crate::{
    db::DbPool,
    models::{
        FileImportFailure, FileMoveInput, FileRenameInput, FileVersion, FolderMoveInput,
        FolderRenameInput, PersonalFileFolder, PersonalFileItem, PersonalFilesImportInput,
        PersonalFilesImportResult, PersonalFolderCreateInput,
    },
    services::{
        diagnostics,
        import_operation::{self, ImportEntityKind},
        import_tree,
        independent_file_history::{self, IndependentFileKind},
        path_operation::{self, PathEntityKind},
        storage, timezone, workspace,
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

fn personal_root(root: &Path) -> PathBuf {
    root.join("personal-files")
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
            "个人文件路径操作已提交，但清理将在下次启动继续",
            serde_json::json!({
                "operationId": journal.operation_id.as_str(),
                "entityId": journal.entity_id.as_str(),
                "error": error,
            }),
        );
    }
}

fn folder_path(
    connection: &rusqlite::Connection,
    root: &Path,
    folder_id: Option<&str>,
) -> Result<PathBuf, String> {
    let Some(folder_id) = folder_id else {
        return Ok(personal_root(root));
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
        // 存储名来自数据库；`PathBuf::push` 遇到绝对路径会整体替换，未校验的名字
        // 能把后续写入引到数据目录之外。
        chain.push(workspace::validate_component(
            &storage_name,
            "个人文件夹存储名称",
        )?);
        cursor = parent_id;
    }
    chain.reverse();
    let mut path = personal_root(root);
    for segment in chain {
        path.push(segment);
    }
    Ok(path)
}

fn folder_depth(
    connection: &rusqlite::Connection,
    folder_id: Option<&str>,
) -> Result<usize, String> {
    let mut cursor = folder_id.map(str::to_string);
    let mut depth = 0usize;
    while let Some(id) = cursor {
        depth += 1;
        if depth > import_tree::MAX_MANAGED_FOLDER_DEPTH {
            return Err("个人文件夹层级超过 32 层或存在循环".into());
        }
        cursor = connection
            .query_row(
                "SELECT parent_id FROM personal_file_folders WHERE id=?1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "个人文件夹不存在".to_string())?;
    }
    Ok(depth)
}

fn folder_storage_name(name: &str, id: &str) -> Result<String, String> {
    let suffix = format!(
        " [{}]",
        id.chars()
            .filter(|ch| ch.is_ascii_alphanumeric())
            .take(8)
            .collect::<String>()
    );
    let max_name_units = 96usize.saturating_sub(suffix.encode_utf16().count());
    let mut clipped = String::new();
    let mut units = 0usize;
    for ch in name.chars() {
        let next = ch.len_utf16();
        if units + next > max_name_units {
            break;
        }
        clipped.push(ch);
        units += next;
    }
    let clipped = clipped.trim_end_matches([' ', '.']);
    workspace::validate_component(&format!("{clipped}{suffix}"), "文件夹存储名称")
}

fn next_available_folder_name(
    connection: &rusqlite::Connection,
    parent_id: Option<&str>,
    base: &str,
) -> Result<String, String> {
    for index in 0..10_000 {
        let candidate = import_tree::numbered_component(base, index)?;
        let exists: bool = connection
            .query_row(
                "SELECT EXISTS(
                   SELECT 1 FROM personal_file_folders
                   WHERE parent_id IS ?1 AND name=?2 COLLATE NOCASE
                 )",
                params![parent_id, &candidate],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if !exists {
            return Ok(candidate);
        }
    }
    Err("无法生成不冲突的文件夹名称".into())
}

fn create_import_folder(
    connection: &rusqlite::Connection,
    root: &Path,
    parent_id: Option<&str>,
    parent_path: &Path,
    requested_name: &str,
    journal: &mut import_operation::ImportOperationJournal,
) -> Result<(String, PathBuf), String> {
    let name = next_available_folder_name(connection, parent_id, requested_name)?;
    let id = Uuid::new_v4().to_string();
    let storage_name = folder_storage_name(&name, &id)?;
    let target = parent_path.join(&storage_name);
    import_operation::plan(
        root,
        journal,
        ImportEntityKind::PersonalFolder,
        &id,
        &target,
    )?;
    fs::create_dir(&target).map_err(|error| format!("创建导入文件夹失败：{error}"))?;
    connection
        .execute(
            "INSERT INTO personal_file_folders(id,parent_id,name,storage_name)
             VALUES(?1,?2,?3,?4)",
            params![&id, parent_id, &name, &storage_name],
        )
        .map_err(|error| format!("保存导入文件夹失败：{error}"))?;
    Ok((id, target))
}

fn import_file_into_folder(
    connection: &rusqlite::Connection,
    root: &Path,
    folder_id: Option<&str>,
    target_dir: &Path,
    source: &Path,
    journal: &mut import_operation::ImportOperationJournal,
) -> Result<PersonalFileItem, String> {
    let display_name = import_tree::validate_file(source)?;
    let target = next_available_path(&target_dir.join(&display_name));
    let id = Uuid::new_v4().to_string();
    import_operation::plan(root, journal, ImportEntityKind::PersonalFile, &id, &target)?;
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
        .ok_or_else(|| "导入后的文件名无效".to_string())?
        .to_string();
    let now = timezone::rfc3339();
    connection
        .execute(
            "INSERT INTO personal_files(
               id,folder_id,display_name,relative_path,extension,size_bytes,modified_at,created_at,updated_at
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?7,?7)",
            params![
                &id,
                folder_id,
                &stored_name,
                &relative_path,
                &extension,
                copied.min(i64::MAX as u64) as i64,
                &now,
            ],
        )
        .map_err(|error| format!("保存个人文件记录失败：{error}"))?;
    Ok(PersonalFileItem {
        id,
        folder_id: folder_id.map(str::to_string),
        display_name: stored_name,
        extension,
        size_bytes: copied.min(i64::MAX as u64) as i64,
        version_count: 0,
        modified_at: now.clone(),
        created_at: now,
    })
}

fn import_personal_source(
    root: &Path,
    pool: &DbPool,
    destination_folder_id: Option<&str>,
    source: &Path,
    journal: &mut import_operation::ImportOperationJournal,
) -> Result<(Vec<PersonalFileItem>, usize), String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    let target_dir = folder_path(&connection, root, destination_folder_id)?;
    fs::create_dir_all(&target_dir).map_err(|error| error.to_string())?;

    if source.is_file() {
        let file = import_file_into_folder(
            &connection,
            root,
            destination_folder_id,
            &target_dir,
            source,
            journal,
        )?;
        return Ok((vec![file], 0));
    }
    if !source.is_dir() {
        return Err("仅支持导入普通文件或文件夹".into());
    }

    let parent_depth = folder_depth(&connection, destination_folder_id)?;
    let tree = import_tree::inspect_directory(source, parent_depth)?;
    let (root_folder_id, root_target) = create_import_folder(
        &connection,
        root,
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
            Some(&folder_id),
            &target_dir,
            &file.source_path,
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
            "个人文件导入已提交，但操作日志将在下次启动清理",
            serde_json::json!({
                "operationId": journal.operation_id.as_str(),
                "error": error,
            }),
        );
    }
    Ok(())
}

fn map_file(row: &rusqlite::Row<'_>) -> rusqlite::Result<PersonalFileItem> {
    Ok(PersonalFileItem {
        id: row.get(0)?,
        folder_id: row.get(1)?,
        display_name: row.get(2)?,
        extension: row.get(3)?,
        size_bytes: row.get(4)?,
        version_count: row.get(5)?,
        modified_at: row.get(6)?,
        created_at: row.get(7)?,
    })
}

#[tauri::command]
pub fn personal_file_folders_list(
    state: State<'_, AppState>,
    parent_id: Option<String>,
) -> Result<Vec<PersonalFileFolder>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    if let Some(parent_id) = parent_id.as_deref() {
        let exists: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM personal_file_folders WHERE id=?1)",
                params![parent_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if !exists {
            return Err("个人文件夹不存在".into());
        }
    }
    let mut statement = connection
        .prepare(
            "SELECT f.id,f.parent_id,f.name,
                    (SELECT COUNT(*) FROM personal_files p WHERE p.folder_id=f.id),
                    (SELECT COUNT(*) FROM personal_file_folders c WHERE c.parent_id=f.id),
                    f.created_at,f.updated_at
             FROM personal_file_folders f
             WHERE f.parent_id IS ?1
             ORDER BY f.name COLLATE NOCASE,f.id",
        )
        .map_err(|error| error.to_string())?;
    let folders = statement
        .query_map(params![parent_id], |row| {
            Ok(PersonalFileFolder {
                id: row.get(0)?,
                parent_id: row.get(1)?,
                name: row.get(2)?,
                direct_file_count: row.get(3)?,
                child_count: row.get(4)?,
                created_at: row.get(5)?,
                updated_at: row.get(6)?,
            })
        })
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    Ok(folders)
}

#[tauri::command]
pub fn personal_file_folders_all(
    state: State<'_, AppState>,
) -> Result<Vec<PersonalFileFolder>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            "SELECT f.id,f.parent_id,f.name,
                    (SELECT COUNT(*) FROM personal_files p WHERE p.folder_id=f.id),
                    (SELECT COUNT(*) FROM personal_file_folders c WHERE c.parent_id=f.id),
                    f.created_at,f.updated_at
             FROM personal_file_folders f
             ORDER BY f.name COLLATE NOCASE,f.id",
        )
        .map_err(|error| error.to_string())?;
    let folders = statement
        .query_map([], |row| {
            Ok(PersonalFileFolder {
                id: row.get(0)?,
                parent_id: row.get(1)?,
                name: row.get(2)?,
                direct_file_count: row.get(3)?,
                child_count: row.get(4)?,
                created_at: row.get(5)?,
                updated_at: row.get(6)?,
            })
        })
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    Ok(folders)
}

#[tauri::command]
pub fn personal_file_folder_create(
    state: State<'_, AppState>,
    input: PersonalFolderCreateInput,
) -> Result<PersonalFileFolder, String> {
    let _operation = state.operation_guard();
    let name = workspace::validate_component(&input.name, "文件夹名称")?;
    let root = state.data_root();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let parent_path = folder_path(&connection, &root, input.parent_id.as_deref())?;
    let duplicate: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM personal_file_folders
             WHERE parent_id IS ?1 AND name=?2 COLLATE NOCASE",
            params![input.parent_id, name],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if duplicate > 0 {
        return Err("当前目录中已经存在同名文件夹".into());
    }

    let id = Uuid::new_v4().to_string();
    let storage_name = folder_storage_name(&name, &id)?;
    let target = parent_path.join(&storage_name);
    fs::create_dir_all(&target).map_err(|error| format!("创建个人文件夹失败：{error}"))?;
    if let Err(error) = connection.execute(
        "INSERT INTO personal_file_folders(id,parent_id,name,storage_name) VALUES(?1,?2,?3,?4)",
        params![&id, input.parent_id.as_deref(), &name, &storage_name],
    ) {
        let _ = fs::remove_dir(&target);
        return Err(format!("保存个人文件夹失败：{error}"));
    }
    Ok(PersonalFileFolder {
        id,
        parent_id: input.parent_id,
        name,
        direct_file_count: 0,
        child_count: 0,
        created_at: timezone::rfc3339(),
        updated_at: timezone::rfc3339(),
    })
}

#[tauri::command]
pub async fn personal_files_list(
    state: State<'_, AppState>,
    folder_id: Option<String>,
) -> Result<Vec<PersonalFileItem>, String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || personal_files_list_blocking(&state, folder_id))
        .await
        .map_err(|error| format!("个人文件列表后台任务异常：{error}"))?
}

fn personal_files_list_blocking(
    state: &AppState,
    folder_id: Option<String>,
) -> Result<Vec<PersonalFileItem>, String> {
    let root = state.data_root();
    let pool = state.pool();
    {
        let connection = pool.get().map_err(|error| error.to_string())?;
        folder_path(&connection, &root, folder_id.as_deref())?;
    }
    independent_file_history::sync_personal_scope(&root, &pool, folder_id.as_deref());
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            "SELECT id,folder_id,display_name,extension,size_bytes,version_count,modified_at,created_at
             FROM personal_files
             WHERE folder_id IS ?1
             ORDER BY display_name COLLATE NOCASE,id",
        )
        .map_err(|error| error.to_string())?;
    let files = statement
        .query_map(params![folder_id], map_file)
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    Ok(files)
}

#[tauri::command]
pub async fn personal_files_import(
    state: State<'_, AppState>,
    input: PersonalFilesImportInput,
) -> Result<PersonalFilesImportResult, String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || personal_files_import_blocking(&state, input))
        .await
        .map_err(|error| format!("个人文件导入后台任务异常：{error}"))?
}

#[tauri::command]
pub fn personal_file_blank_create(
    state: State<'_, AppState>,
    folder_id: Option<String>,
    file_kind: String,
) -> Result<PersonalFileItem, String> {
    let state = (*state).clone();
    let source = import_tree::TemporaryBlankFile::create(&file_kind)?;
    let result = personal_files_import_blocking(
        &state,
        PersonalFilesImportInput {
            folder_id,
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
        .ok_or_else(|| "新建空白文件失败".to_string())
}

fn personal_files_import_blocking(
    state: &AppState,
    input: PersonalFilesImportInput,
) -> Result<PersonalFilesImportResult, String> {
    let root = state.data_root();
    let pool = state.pool();
    {
        let connection = pool.get().map_err(|error| error.to_string())?;
        folder_path(&connection, &root, input.folder_id.as_deref())?;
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
        let result = import_personal_source(
            &root,
            &pool,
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
    Ok(PersonalFilesImportResult {
        imported,
        imported_folder_count,
        failures,
    })
}

pub(crate) fn import_mail_attachment_into_personal_files(
    state: &AppState,
    folder_id: Option<String>,
    source: PathBuf,
) -> Result<PersonalFileItem, String> {
    let root = state.data_root();
    let pool = state.pool();
    {
        let connection = pool.get().map_err(|error| error.to_string())?;
        folder_path(&connection, &root, folder_id.as_deref())?;
    }
    if !source.is_file() {
        return Err("邮件附件缓存文件不存在或不是普通文件".into());
    }

    let mut journal = import_operation::begin(&root)?;
    let result = import_personal_source(&root, &pool, folder_id.as_deref(), &source, &mut journal);
    match result {
        Ok((mut files, folder_count)) => {
            if folder_count != 0 || files.len() != 1 {
                let rollback = import_operation::rollback(&root, &pool, &journal);
                return Err(match rollback {
                    Ok(()) => "邮件附件导入结果异常，已自动回滚".into(),
                    Err(rollback_error) => format!(
                        "邮件附件导入结果异常；自动回滚失败：{rollback_error}，下次启动会继续恢复"
                    ),
                });
            }
            finish_import_operation(&root, &pool, &mut journal)?;
            files
                .pop()
                .ok_or_else(|| "邮件附件导入后未生成个人文件记录".to_string())
        }
        Err(error) => {
            let rollback = import_operation::rollback(&root, &pool, &journal);
            Err(match rollback {
                Ok(()) => error,
                Err(rollback_error) => {
                    format!("{error}；自动回滚失败：{rollback_error}，下次启动会继续恢复")
                }
            })
        }
    }
}

#[tauri::command]
pub async fn personal_file_absolute_path(
    state: State<'_, AppState>,
    id: String,
) -> Result<String, String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || personal_file_absolute_path_blocking(&state, &id))
        .await
        .map_err(|error| format!("个人文件打开准备后台任务异常：{error}"))?
}

fn personal_file_absolute_path_blocking(state: &AppState, id: &str) -> Result<String, String> {
    let root = state.data_root();
    let pool = state.pool();
    independent_file_history::prepare_open(&root, &pool, IndependentFileKind::Personal, id)?;
    let connection = pool.get().map_err(|error| error.to_string())?;
    let relative: Option<String> = connection
        .query_row(
            "SELECT relative_path FROM personal_files WHERE id=?1",
            params![id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let relative = relative.ok_or_else(|| "个人文件不存在".to_string())?;
    let absolute = storage::resolve_relative(&root, &relative)?;
    if !absolute.is_file() {
        return Err("个人文件在磁盘中不存在".into());
    }
    Ok(absolute.to_string_lossy().to_string())
}

#[tauri::command]
pub async fn personal_file_versions_list(
    state: State<'_, AppState>,
    file_id: String,
) -> Result<Vec<FileVersion>, String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || {
        independent_file_history::list_versions(
            &state.data_root(),
            &state.pool(),
            IndependentFileKind::Personal,
            &file_id,
        )
    })
    .await
    .map_err(|error| format!("个人文件历史版本读取后台任务异常：{error}"))?
}

#[tauri::command]
pub async fn personal_file_version_restore(
    state: State<'_, AppState>,
    version_id: String,
) -> Result<(), String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = state.operation_guard();
        independent_file_history::restore_version(
            &state.data_root(),
            &state.pool(),
            IndependentFileKind::Personal,
            &version_id,
        )
    })
    .await
    .map_err(|error| format!("个人文件历史版本恢复后台任务异常：{error}"))?
}

#[tauri::command]
pub fn personal_file_folder_reveal(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let path = folder_path(&connection, &state.data_root(), Some(&id))?;
    crate::commands::files::reveal_existing_path(&path)
}

#[tauri::command]
pub fn personal_file_folder_rename(
    state: State<'_, AppState>,
    input: FolderRenameInput,
) -> Result<(), String> {
    let _operation = state.operation_guard();
    let name = workspace::validate_component(&input.name, "文件夹名称")?;
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let parent_id: Option<Option<String>> = connection
        .query_row(
            "SELECT parent_id FROM personal_file_folders WHERE id=?1",
            params![&input.id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let parent_id = parent_id.ok_or_else(|| "个人文件夹不存在".to_string())?;
    let duplicate: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM personal_file_folders
             WHERE parent_id IS ?1 AND name=?2 COLLATE NOCASE AND id<>?3",
            params![parent_id.as_deref(), &name, &input.id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if duplicate > 0 {
        return Err("当前目录中已经存在同名文件夹".into());
    }
    connection
        .execute(
            "UPDATE personal_file_folders SET name=?2,updated_at=datetime('now') WHERE id=?1",
            params![&input.id, &name],
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn personal_descendant_ids(
    connection: &rusqlite::Connection,
    id: &str,
) -> Result<Vec<String>, String> {
    let mut statement = connection
        .prepare(
            "WITH RECURSIVE tree(id) AS (
               SELECT id FROM personal_file_folders WHERE id=?1
               UNION ALL
               SELECT f.id FROM personal_file_folders f JOIN tree t ON f.parent_id=t.id
             ) SELECT id FROM tree",
        )
        .map_err(|error| error.to_string())?;
    let ids = statement
        .query_map(params![id], |row| row.get::<_, String>(0))
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    Ok(ids)
}

fn personal_subtree_height(connection: &rusqlite::Connection, id: &str) -> Result<usize, String> {
    let height: i64 = connection
        .query_row(
            "WITH RECURSIVE tree(id, depth) AS (
               SELECT id, 1 FROM personal_file_folders WHERE id=?1
               UNION ALL
               SELECT f.id, t.depth + 1 FROM personal_file_folders f JOIN tree t ON f.parent_id=t.id
               WHERE t.depth < 64
             ) SELECT COALESCE(MAX(depth), 1) FROM tree",
            params![id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    Ok(height.max(1) as usize)
}

#[tauri::command]
pub fn personal_file_folder_move(
    state: State<'_, AppState>,
    input: FolderMoveInput,
) -> Result<(), String> {
    let _operation = state.operation_guard();
    let (root, pool) = state.workspace_snapshot();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let context: Option<(Option<String>, String, String)> = connection
        .query_row(
            "SELECT parent_id,name,storage_name FROM personal_file_folders WHERE id=?1",
            params![&input.id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let (current_parent, folder_name, storage_name) =
        context.ok_or_else(|| "个人文件夹不存在".to_string())?;
    if current_parent == input.target_parent_id {
        return Ok(());
    }
    let target_depth = if let Some(target_parent_id) = input.target_parent_id.as_deref() {
        let descendants = personal_descendant_ids(&connection, &input.id)?;
        if descendants.iter().any(|id| id == target_parent_id) {
            return Err("不能把文件夹移动到自身或其子文件夹中".into());
        }
        folder_path(&connection, &root, Some(target_parent_id))?;
        folder_depth(&connection, Some(target_parent_id))?
    } else {
        0
    };
    let subtree_height = personal_subtree_height(&connection, &input.id)?;
    if target_depth + subtree_height > 32 {
        return Err("移动后文件夹层级将超过 32 层，无法移动".into());
    }
    let duplicate_name: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM personal_file_folders
             WHERE parent_id IS ?1 AND name=?2 COLLATE NOCASE AND id<>?3",
            params![input.target_parent_id.as_deref(), &folder_name, &input.id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if duplicate_name > 0 {
        return Err("目标目录中已存在同名文件夹".into());
    }
    let source = folder_path(&connection, &root, Some(&input.id))?;
    let target_parent = folder_path(&connection, &root, input.target_parent_id.as_deref())?;
    let target = target_parent.join(&storage_name);
    if target.exists() {
        return Err("目标目录存在同名存储文件夹，无法移动".into());
    }
    let mut journal = path_operation::prepare(
        &root,
        PathEntityKind::PersonalFolder,
        &input.id,
        &source,
        &target,
    )?;
    if let Err(error) = path_operation::commit_move(&root, &mut journal) {
        let rollback = path_operation::rollback(&root, &journal);
        return Err(path_operation_error("移动个人文件夹失败", error, rollback));
    }
    let old_prefix = format!("{}/", journal.source_relative.trim_end_matches('/'));
    let new_prefix = format!("{}/", journal.target_relative.trim_end_matches('/'));
    let db_result = (|| -> Result<(), String> {
        let transaction = connection
            .transaction()
            .map_err(|error| error.to_string())?;
        transaction
            .execute(
                "UPDATE personal_file_folders SET parent_id=?2,updated_at=datetime('now') WHERE id=?1",
                params![&input.id, input.target_parent_id.as_deref()],
            )
            .map_err(|error| error.to_string())?;
        transaction
            .execute(
                "UPDATE personal_files
                 SET relative_path=?2 || substr(relative_path,length(?1)+1),
                     updated_at=datetime('now')
                 WHERE substr(relative_path,1,length(?1))=?1",
                params![&old_prefix, &new_prefix],
            )
            .map_err(|error| error.to_string())?;
        transaction.commit().map_err(|error| error.to_string())
    })();
    if let Err(error) = db_result {
        let rollback = path_operation::rollback(&root, &journal);
        return Err(path_operation_error(
            "更新个人文件夹位置失败",
            error,
            rollback,
        ));
    }
    drop(connection);
    finish_path_operation(&pool, &root, &journal);
    Ok(())
}

#[tauri::command]
pub fn personal_file_folder_delete(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let _operation = state.operation_guard();
    let root = state.data_root();
    let pool = state.pool();
    crate::services::trash::delete_personal_folder(&root, &pool, &id)
}

fn query_personal_file(
    connection: &rusqlite::Connection,
    id: &str,
) -> Result<(PersonalFileItem, String), String> {
    connection
        .query_row(
            "SELECT id,folder_id,display_name,extension,size_bytes,version_count,modified_at,created_at,relative_path
             FROM personal_files WHERE id=?1",
            params![id],
            |row| {
                Ok((
                    PersonalFileItem {
                        id: row.get(0)?,
                        folder_id: row.get(1)?,
                        display_name: row.get(2)?,
                        extension: row.get(3)?,
                        size_bytes: row.get(4)?,
                        version_count: row.get(5)?,
                        modified_at: row.get(6)?,
                        created_at: row.get(7)?,
                    },
                    row.get(8)?,
                ))
            },
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "个人文件不存在".to_string())
}

#[tauri::command]
pub async fn personal_file_duplicate(
    state: State<'_, AppState>,
    id: String,
) -> Result<PersonalFileItem, String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || {
        let pool = state.pool();
        let root = state.data_root();
        let (file, relative) = {
            let connection = pool.get().map_err(|error| error.to_string())?;
            query_personal_file(&connection, &id)?
        };
        let source = storage::resolve_relative(&root, &relative)?;
        if !source.is_file() {
            return Err("个人文件在磁盘中不存在，无法复制副本".into());
        }
        let result = personal_files_import_blocking(
            &state,
            PersonalFilesImportInput {
                folder_id: file.folder_id,
                paths: vec![source.to_string_lossy().to_string()],
            },
        )?;
        if let Some(error) = result.failures.into_iter().next() {
            return Err(format!("复制文件副本失败：{}", error.error));
        }
        result
            .imported
            .into_iter()
            .next()
            .ok_or_else(|| "复制文件副本失败".to_string())
    })
    .await
    .map_err(|error| format!("复制个人文件副本后台任务异常：{error}"))?
}

#[tauri::command]
pub fn personal_file_rename(
    state: State<'_, AppState>,
    input: FileRenameInput,
) -> Result<PersonalFileItem, String> {
    let _operation = state.operation_guard();
    let root = state.data_root();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let (file, relative) = query_personal_file(&connection, &input.id)?;
    let source = storage::resolve_relative(&root, &relative)?;
    if !source.is_file() {
        return Err("个人文件在磁盘中不存在".into());
    }
    let base = workspace::validate_component(&input.new_base_name, "文件名称")?;
    let extension = source
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    let new_name = if extension.is_empty() {
        base
    } else {
        format!("{base}.{extension}")
    };
    if new_name == file.display_name {
        return Ok(file);
    }
    let target = source
        .parent()
        .ok_or_else(|| "个人文件目录无效".to_string())?
        .join(&new_name);
    if storage::target_conflicts(&source, &target) {
        return Err("当前目录中已存在同名文件".into());
    }
    let mut journal = path_operation::prepare(
        &root,
        PathEntityKind::PersonalFile,
        &input.id,
        &source,
        &target,
    )?;
    if let Err(error) = path_operation::commit_move(&root, &mut journal) {
        let rollback = path_operation::rollback(&root, &journal);
        return Err(path_operation_error("重命名个人文件失败", error, rollback));
    }
    let target_relative = journal.target_relative.clone();
    let result = connection.execute(
        "UPDATE personal_files
         SET display_name=?2,relative_path=?3,extension=?4,
             modified_at=datetime('now'),updated_at=datetime('now')
         WHERE id=?1",
        params![
            &input.id,
            &new_name,
            &target_relative,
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
            "更新个人文件名称失败",
            error.to_string(),
            rollback,
        ));
    }
    let updated = query_personal_file(&connection, &input.id)?.0;
    drop(connection);
    finish_path_operation(&pool, &root, &journal);
    Ok(updated)
}

#[tauri::command]
pub fn personal_file_move(
    state: State<'_, AppState>,
    input: FileMoveInput,
) -> Result<PersonalFileItem, String> {
    let _operation = state.operation_guard();
    let root = state.data_root();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let (file, relative) = query_personal_file(&connection, &input.id)?;
    if file.folder_id == input.target_folder_id {
        return Ok(file);
    }
    let source = storage::resolve_relative(&root, &relative)?;
    if !source.is_file() {
        return Err("个人文件在磁盘中不存在".into());
    }
    let target_dir = folder_path(&connection, &root, input.target_folder_id.as_deref())?;
    fs::create_dir_all(&target_dir).map_err(|error| error.to_string())?;
    let target = target_dir.join(&file.display_name);
    if target.exists() {
        return Err("目标文件夹中已存在同名文件".into());
    }
    let mut journal = path_operation::prepare(
        &root,
        PathEntityKind::PersonalFile,
        &input.id,
        &source,
        &target,
    )?;
    if let Err(error) = path_operation::commit_move(&root, &mut journal) {
        let rollback = path_operation::rollback(&root, &journal);
        return Err(path_operation_error("移动个人文件失败", error, rollback));
    }
    let target_relative = journal.target_relative.clone();
    let result = connection.execute(
        "UPDATE personal_files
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
            "更新个人文件位置失败",
            error.to_string(),
            rollback,
        ));
    }
    let updated = query_personal_file(&connection, &input.id)?.0;
    drop(connection);
    finish_path_operation(&pool, &root, &journal);
    Ok(updated)
}

#[tauri::command]
pub fn personal_file_delete(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let _operation = state.operation_guard();
    let root = state.data_root();
    let pool = state.pool();
    crate::services::trash::delete_personal_file(&root, &pool, &id)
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
