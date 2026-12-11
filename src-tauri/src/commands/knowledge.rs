use crate::{
    commands::files,
    db::{escape_like, DbPool},
    models::*,
    services::{storage, workspace},
    state::AppState,
};
use rusqlite::{params, OptionalExtension};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};
use tauri::State;
use uuid::Uuid;

fn page(offset: Option<i64>, limit: Option<i64>) -> (i64, i64) {
    (
        offset.unwrap_or(0).max(0),
        limit.unwrap_or(100).clamp(1, 500),
    )
}

fn map_card(row: &rusqlite::Row<'_>) -> rusqlite::Result<KnowledgeCard> {
    let tags_raw: String = row.get(6)?;
    let project_ids_raw: String = row.get(7)?;
    let project_ids = project_ids_raw
        .split('\u{1f}')
        .filter(|value| !value.is_empty())
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    Ok(KnowledgeCard {
        id: row.get(0)?,
        title: row.get(1)?,
        summary: row.get(2)?,
        content: row.get(3)?,
        source_literature_id: row.get(4)?,
        source_title: row.get(5)?,
        tags: tags_raw
            .split(',')
            .filter(|value| !value.is_empty())
            .map(ToString::to_string)
            .collect(),
        project_count: project_ids.len() as i64,
        project_ids,
        updated_at: row.get(8)?,
    })
}

#[tauri::command]
pub fn literature_folders_list(
    state: State<'_, AppState>,
) -> Result<LiteratureFolderOverview, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            "SELECT f.id,f.name,f.parent_id,f.position,COUNT(l.id),f.created_at,f.updated_at \
             FROM literature_folders f \
             LEFT JOIN literature l ON l.folder_id=f.id \
             GROUP BY f.id \
             ORDER BY f.parent_id,f.name COLLATE NOCASE,f.id",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok(LiteratureFolder {
                id: row.get(0)?,
                name: row.get(1)?,
                parent_id: row.get(2)?,
                position: row.get(3)?,
                direct_count: row.get(4)?,
                total_count: 0,
                created_at: row.get(5)?,
                updated_at: row.get(6)?,
            })
        })
        .map_err(|error| error.to_string())?;
    let mut folders = rows
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    drop(statement);

    let direct_counts = folders
        .iter()
        .map(|folder| (folder.id.clone(), folder.direct_count))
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
        folder.total_count = folder_total_count(
            &folder.id,
            &direct_counts,
            &children,
            &mut memo,
            &mut HashSet::new(),
        );
    }

    let total_count: i64 = connection
        .query_row("SELECT COUNT(*) FROM literature", [], |row| row.get(0))
        .map_err(|error| error.to_string())?;
    let uncategorized_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM literature WHERE folder_id IS NULL",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    Ok(LiteratureFolderOverview {
        folders,
        total_count,
        uncategorized_count,
    })
}

#[tauri::command]
pub fn literature_folder_reveal(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let (root, pool) = state.workspace_snapshot();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let exists: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM literature_folders WHERE id=?1)",
            params![&id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if !exists {
        return Err("文献文件夹不存在".into());
    }
    let path = workspace::folder_path(&connection, &root, Some(&id))?;
    files::reveal_existing_path(&path)
}

#[tauri::command]
pub fn literature_reveal(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let (root, pool) = state.workspace_snapshot();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let stored = connection
        .query_row(
            "SELECT file_path FROM literature WHERE id=?1",
            params![id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()
        .map_err(|error| error.to_string())?
        .flatten()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "文献不存在或未关联 PDF".to_string())?;
    let path = resolve_literature_path(&root, &stored)?;
    if !path.is_file() {
        return Err("文献 PDF 路径失效，请重新导入或定位文件".into());
    }
    let relative = storage::relative_string(&root, &path)?;
    if relative != stored {
        connection
            .execute(
                "UPDATE literature SET file_path=?2,updated_at=datetime('now') WHERE id=?1",
                params![id, relative],
            )
            .map_err(|error| error.to_string())?;
    }
    files::reveal_existing_path(&path)
}

pub fn reconcile_all_literature_storage(
    root: &std::path::Path,
    pool: &DbPool,
) -> Result<usize, String> {
    workspace::initialize_storage_names(root, pool)?;
    workspace::ensure_literature_layout(root)?;
    let folders = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let mut statement = connection
            .prepare("SELECT id FROM literature_folders")
            .map_err(|error| error.to_string())?;
        let folders = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        folders
    };
    for folder_id in folders {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let folder_path = workspace::folder_path(&connection, root, Some(&folder_id))?;
        fs::create_dir_all(folder_path).map_err(|error| error.to_string())?;
    }
    let records = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let mut statement = connection
            .prepare("SELECT id,folder_id,file_path,title,first_author,year FROM literature")
            .map_err(|error| error.to_string())?;
        let records = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<i64>>(5)?,
                ))
            })
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        records
    };
    let mut changed = 0usize;
    for (id, folder_id, stored, title, first_author, year) in records {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let target_dir = workspace::folder_path(&connection, root, folder_id.as_deref())?;
        fs::create_dir_all(&target_dir).map_err(|error| error.to_string())?;
        let Some(stored) = stored.as_deref().filter(|value| !value.trim().is_empty()) else {
            continue;
        };
        let source = match resolve_literature_path(root, stored) {
            Ok(source) if source.is_file() => source,
            _ => continue,
        };
        if source.parent() == Some(target_dir.as_path()) {
            let normalized = storage::relative_string(root, &source)?;
            if normalized != stored {
                connection
                    .execute(
                        "UPDATE literature SET file_path=?2,updated_at=datetime('now') WHERE id=?1",
                        params![id, normalized],
                    )
                    .map_err(|error| error.to_string())?;
                changed += 1;
            }
            continue;
        }
        let preferred = source
            .file_name()
            .map(|value| target_dir.join(value))
            .unwrap_or_else(|| unique_literature_target(&target_dir, year, &first_author, &title));
        let target = next_available_target(&preferred);
        storage::move_path(&source, &target)?;
        let relative = storage::relative_string(root, &target)?;
        if let Err(error) = connection.execute(
            "UPDATE literature SET file_path=?2,updated_at=datetime('now') WHERE id=?1",
            params![id, relative],
        ) {
            let _ = storage::move_path(&target, &source);
            return Err(format!("文献目录修复失败：{error}"));
        }
        changed += 1;
    }
    cleanup_legacy_root_folder_artifacts(root, pool)?;
    workspace::mark_literature_storage_reconciled(pool)?;
    Ok(changed)
}

fn cleanup_legacy_root_folder_artifacts(
    root: &std::path::Path,
    pool: &DbPool,
) -> Result<(), String> {
    let root_folder_names = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let mut statement = connection
            .prepare(
                "SELECT CASE WHEN storage_name='' THEN name ELSE storage_name END \
                 FROM literature_folders WHERE parent_id IS NULL",
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?
    };

    let uncategorized = workspace::literature_uncategorized_dir(root);
    for storage_name in root_folder_names {
        let component = workspace::validate_component(&storage_name, "文献文件夹名称")?;
        remove_empty_directory_tree(&uncategorized.join(component))?;
    }
    Ok(())
}

fn remove_empty_directory_tree(path: &std::path::Path) -> Result<(), String> {
    if !path.is_dir() {
        return Ok(());
    }
    let mut directories = walkdir::WalkDir::new(path)
        .min_depth(1)
        .contents_first(true)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_dir())
        .map(|entry| entry.path().to_path_buf())
        .collect::<Vec<_>>();
    directories.push(path.to_path_buf());
    for directory in directories {
        match fs::remove_dir(&directory) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) if directory_has_entries(&directory) => {}
            Err(error) => return Err(format!("清理旧文献空目录失败：{error}")),
        }
    }
    Ok(())
}

fn directory_has_entries(path: &std::path::Path) -> bool {
    fs::read_dir(path)
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false)
}

#[tauri::command]
pub fn knowledge_cards_list(
    state: State<'_, AppState>,
    args: KnowledgeCardListArgs,
) -> Result<CursorPage<KnowledgeCard>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let (offset, limit) = page(args.offset, args.limit);
    let query = escape_like(&args.query.unwrap_or_default());
    let tag = args.tag.unwrap_or_default();
    let project = args.project_id.unwrap_or_default();
    let source_literature = args.source_literature_id.unwrap_or_default();
    let card_id = args.card_id.unwrap_or_default();
    let where_sql = "WHERE (?1='' OR k.title LIKE '%'||?1||'%' ESCAPE '\\' OR k.summary LIKE '%'||?1||'%' ESCAPE '\\') AND (?2='' OR EXISTS(SELECT 1 FROM knowledge_card_tags kct2 JOIN tags t2 ON t2.id=kct2.tag_id WHERE kct2.card_id=k.id AND t2.name=?2)) AND (?3='' OR EXISTS(SELECT 1 FROM knowledge_card_projects kcp2 WHERE kcp2.card_id=k.id AND kcp2.project_id=?3)) AND (?4='' OR k.source_literature_id=?4) AND (?5='' OR k.id=?5)";
    let total: i64 = connection
        .query_row(
            &format!("SELECT COUNT(*) FROM knowledge_cards k {where_sql}"),
            params![query, tag, project, source_literature, card_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;

    let sql = format!(
        r#"WITH page_rows AS (
             SELECT k.id,k.title,k.summary,k.content,k.source_literature_id,k.updated_at
             FROM knowledge_cards k
             {where_sql}
             ORDER BY k.updated_at DESC,k.id ASC
             LIMIT ?6 OFFSET ?7
           )
           SELECT p.id,p.title,p.summary,p.content,p.source_literature_id,l.title,
                  COALESCE((SELECT GROUP_CONCAT(t.name)
                            FROM knowledge_card_tags kt
                            JOIN tags t ON t.id=kt.tag_id
                            WHERE kt.card_id=p.id),''),
                  COALESCE((SELECT GROUP_CONCAT(project_id, char(31))
                            FROM (SELECT project_id
                                  FROM knowledge_card_projects
                                  WHERE card_id=p.id
                                  ORDER BY project_id)),''),
                  p.updated_at
           FROM page_rows p
           LEFT JOIN literature l ON l.id=p.source_literature_id
           ORDER BY p.updated_at DESC,p.id ASC"#
    );
    let mut statement = connection
        .prepare(&sql)
        .map_err(|error| error.to_string())?;
    let items = statement
        .query_map(
            params![
                query,
                tag,
                project,
                source_literature,
                card_id,
                limit,
                offset
            ],
            map_card,
        )
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    Ok(CursorPage {
        items,
        total,
        offset,
        limit,
    })
}

#[tauri::command]
pub fn knowledge_card_create(
    state: State<'_, AppState>,
    input: KnowledgeCardCreateInput,
) -> Result<String, String> {
    if input.title.trim().is_empty() {
        return Err("知识卡片标题不能为空".into());
    }
    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    if let Some(literature_id) = input.source_literature_id.as_deref() {
        let exists: i64 = transaction
            .query_row(
                "SELECT COUNT(*) FROM literature WHERE id=?1",
                params![literature_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if exists == 0 {
            return Err("来源文献不存在或已被删除".into());
        }
    }
    let id = Uuid::new_v4().to_string();
    transaction
        .execute(
            "INSERT INTO knowledge_cards(id,title,summary,content,source_literature_id) VALUES(?1,?2,?3,?4,?5)",
            params![
                id,
                input.title.trim(),
                input.summary,
                input.content,
                input.source_literature_id
            ],
        )
        .map_err(|error| error.to_string())?;
    for name in input.tags {
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        transaction
            .execute(
                "INSERT OR IGNORE INTO tags(id,name) VALUES(?1,?2)",
                params![Uuid::new_v4().to_string(), name],
            )
            .map_err(|error| error.to_string())?;
        let tag_id: String = transaction
            .query_row("SELECT id FROM tags WHERE name=?1", params![name], |row| {
                row.get(0)
            })
            .map_err(|error| error.to_string())?;
        transaction
            .execute(
                "INSERT OR IGNORE INTO knowledge_card_tags(card_id,tag_id) VALUES(?1,?2)",
                params![id, tag_id],
            )
            .map_err(|error| error.to_string())?;
    }
    let unique_projects = input.project_ids.iter().collect::<HashSet<_>>();
    for project_id in unique_projects {
        let exists: i64 = transaction
            .query_row(
                "SELECT COUNT(*) FROM projects WHERE id=?1",
                params![project_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if exists == 0 {
            return Err("关联的科研项目不存在或已被删除".into());
        }
        transaction
            .execute(
                "INSERT OR IGNORE INTO knowledge_card_projects(card_id,project_id) VALUES(?1,?2)",
                params![id, project_id],
            )
            .map_err(|error| error.to_string())?;
    }
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(id)
}

pub fn normalize_literature_paths(root: &std::path::Path, pool: &DbPool) -> Result<usize, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            "SELECT id,file_path FROM literature WHERE file_path IS NOT NULL AND file_path<>''",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|error| error.to_string())?;
    let items = rows
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    drop(statement);
    let mut changed = 0;
    for (id, stored) in items {
        let Ok(path) = resolve_literature_path(root, &stored) else {
            continue;
        };
        if !path.is_file() {
            continue;
        }
        let relative = storage::relative_string(root, &path)?;
        if relative != stored {
            connection
                .execute(
                    "UPDATE literature SET file_path=?2 WHERE id=?1",
                    params![id, relative],
                )
                .map_err(|error| error.to_string())?;
            changed += 1;
        }
    }
    Ok(changed)
}

fn folder_total_count(
    id: &str,
    direct_counts: &HashMap<String, i64>,
    children: &HashMap<String, Vec<String>>,
    memo: &mut HashMap<String, i64>,
    visiting: &mut HashSet<String>,
) -> i64 {
    if let Some(value) = memo.get(id) {
        return *value;
    }
    if !visiting.insert(id.to_string()) {
        return *direct_counts.get(id).unwrap_or(&0);
    }
    let mut total = *direct_counts.get(id).unwrap_or(&0);
    if let Some(child_ids) = children.get(id) {
        for child_id in child_ids {
            total += folder_total_count(child_id, direct_counts, children, memo, visiting);
        }
    }
    visiting.remove(id);
    memo.insert(id.to_string(), total);
    total
}

fn unique_literature_target(
    target_dir: &Path,
    year: Option<i64>,
    first_author: &str,
    title: &str,
) -> PathBuf {
    let year = year
        .map(|value| value.to_string())
        .unwrap_or_else(|| "UnknownYear".to_string());
    let author = if first_author.trim().is_empty() {
        "Unknown"
    } else {
        first_author
    };
    let base = format!(
        "{}-{}-{}",
        year,
        sanitize_filename(author, 40),
        sanitize_filename(title, 100)
    );
    let mut target = target_dir.join(format!("{base}.pdf"));
    let mut index = 1;
    while target.exists() {
        target = target_dir.join(format!("{base}-{index}.pdf"));
        index += 1;
    }
    target
}

fn next_available_target(preferred: &Path) -> PathBuf {
    if !preferred.exists() {
        return preferred.to_path_buf();
    }
    let parent = preferred.parent().unwrap_or_else(|| Path::new("."));
    let stem = preferred
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("literature");
    let extension = preferred
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("pdf");
    for index in 1..10_000 {
        let candidate = parent.join(format!("{stem} ({index}).{extension}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    parent.join(format!("{stem}-{}.{}", Uuid::new_v4(), extension))
}

fn resolve_literature_path(root: &Path, stored: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(stored);
    if path.is_relative() {
        return storage::resolve_relative(root, stored);
    }
    if path.starts_with(root) {
        return Ok(path);
    }
    let file_name = path.file_name().ok_or_else(|| "文献路径无效".to_string())?;
    let migrated = workspace::literature_uncategorized_dir(root).join(file_name);
    if migrated.exists() {
        Ok(migrated)
    } else {
        Err("文献文件不在当前数据目录内".into())
    }
}

fn sanitize_filename(value: &str, max_chars: usize) -> String {
    let invalid = ['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
    let result: String = value
        .chars()
        .map(|character| {
            if invalid.contains(&character) || character.is_control() {
                '_'
            } else {
                character
            }
        })
        .collect();
    let trimmed = result.trim().trim_end_matches(['.', ' ']);
    if trimmed.is_empty() {
        "Untitled".into()
    } else {
        trimmed.chars().take(max_chars.max(1)).collect()
    }
}
