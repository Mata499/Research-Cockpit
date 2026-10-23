use crate::{
    commands::files,
    db::DbPool,
    models::*,
    services::{
        diagnostics,
        path_operation::{self, PathEntityKind, PathOperationJournal},
        pdf_metadata, storage, trash, workspace,
    },
    state::AppState,
};
use rusqlite::{params, Connection, OptionalExtension};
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

fn json_string_list(raw: String) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(&raw).unwrap_or_default()
}

fn json_author_details(raw: String, legacy_authors: &[String]) -> Vec<LiteratureAuthor> {
    let details = serde_json::from_str::<Vec<LiteratureAuthor>>(&raw).unwrap_or_default();
    normalize_author_details(details, legacy_authors)
}

fn map_literature(row: &rusqlite::Row<'_>) -> rusqlite::Result<LiteratureItem> {
    let authors_raw: String = row.get(3)?;
    let authors = json_string_list(authors_raw);
    let author_details_raw: String = row.get(22)?;
    let keywords_raw: String = row.get(8)?;
    let warnings_raw: String = row.get(11)?;
    let tags_raw: String = row.get(14)?;
    Ok(LiteratureItem {
        id: row.get(0)?,
        title: row.get(1)?,
        first_author: row.get(2)?,
        author_details: json_author_details(author_details_raw, &authors),
        authors,
        year: row.get(4)?,
        journal: row.get(5)?,
        doi: row.get(6)?,
        abstract_text: row.get(7)?,
        keywords: json_string_list(keywords_raw),
        document_type: row.get(9)?,
        recognition_confidence: row.get(10)?,
        recognition_warnings: json_string_list(warnings_raw),
        recognition_metadata: row.get(12)?,
        reading_status: row.get(13)?,
        tags: tags_raw
            .split(',')
            .filter(|value| !value.is_empty())
            .map(ToString::to_string)
            .collect(),
        project_count: row.get(15)?,
        file_path: row.get(16)?,
        note: row.get(17)?,
        imported_at: row.get(18)?,
        updated_at: row.get(19)?,
        folder_id: row.get(20)?,
        folder_name: row.get(21)?,
        last_read_page: row.get(23)?,
        total_pages: row.get(24)?,
        reading_progress: row.get(25)?,
    })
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
    let root = state.data_root();
    let pool = state.pool();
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
    crate::commands::files::reveal_existing_path(&path)
}

#[tauri::command]
pub fn literature_folder_create(
    state: State<'_, AppState>,
    input: LiteratureFolderCreateInput,
) -> Result<String, String> {
    let _operation = state.operation_guard();
    let root = state.data_root();
    workspace::ensure_literature_layout(&root)?;
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let name = validate_folder_name(&input.name)?;
    let parent_id = validate_folder_id(&connection, input.parent_id)?;
    ensure_unique_folder_name(&connection, None, &name, parent_id.as_deref())?;
    let parent_path = workspace::folder_parent_path(&connection, &root, parent_id.as_deref())?;
    let target = parent_path.join(&name);
    if target.exists() {
        return Err(format!("磁盘上已存在同名文件夹：{}", target.display()));
    }
    fs::create_dir_all(&target).map_err(|error| error.to_string())?;
    let position: i64 = connection
        .query_row(
            "SELECT COALESCE(MAX(position),-1)+1 FROM literature_folders \
             WHERE ((parent_id IS NULL AND ?1 IS NULL) OR parent_id=?1)",
            params![parent_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    let id = Uuid::new_v4().to_string();
    let result = connection
        .execute(
            "INSERT INTO literature_folders(id,name,parent_id,position,storage_name) VALUES(?1,?2,?3,?4,?2)",
            params![id, name, parent_id, position],
        )
        .map_err(|error| error.to_string());
    if let Err(error) = result {
        let cleanup = storage::remove_path(&target);
        return Err(combine_cleanup_error(error, cleanup));
    }
    Ok(id)
}

#[tauri::command]
pub fn literature_folder_update(
    state: State<'_, AppState>,
    input: LiteratureFolderUpdateInput,
) -> Result<(), String> {
    let _operation = state.operation_guard();
    let root = state.data_root();
    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let current_position: Option<i64> = connection
        .query_row(
            "SELECT position FROM literature_folders WHERE id=?1",
            params![input.id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let current_position = current_position.ok_or_else(|| "文件夹不存在或已被删除".to_string())?;
    let name = validate_folder_name(&input.name)?;
    let parent_id = validate_folder_id(&connection, input.parent_id)?;
    if parent_id.as_deref() == Some(input.id.as_str()) {
        return Err("文件夹不能移动到自身内部".into());
    }
    if let Some(parent) = parent_id.as_deref() {
        let creates_cycle: i64 = connection
            .query_row(
                "WITH RECURSIVE descendants(id) AS (\
                   SELECT id FROM literature_folders WHERE parent_id=?1 \
                   UNION ALL \
                   SELECT f.id FROM literature_folders f JOIN descendants d ON f.parent_id=d.id\
                 ) SELECT COUNT(*) FROM descendants WHERE id=?2",
                params![input.id, parent],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if creates_cycle > 0 {
            return Err("不能把文件夹移动到它自己的子文件夹中".into());
        }
    }
    ensure_unique_folder_name(
        &connection,
        Some(input.id.as_str()),
        &name,
        parent_id.as_deref(),
    )?;

    let source = workspace::folder_path(&connection, &root, Some(&input.id))?;
    let target_parent = workspace::folder_parent_path(&connection, &root, parent_id.as_deref())?;
    let target = target_parent.join(&name);
    let moved = source != target;
    if moved {
        if target.exists() {
            return Err(format!("磁盘上已存在目标文件夹：{}", target.display()));
        }
        storage::move_path(&source, &target)?;
    }
    let old_prefix = storage::relative_string(&root, &source)?;
    let new_prefix = storage::relative_string(&root, &target)?;
    let transaction = connection.transaction().map_err(|error| {
        if moved {
            let _ = storage::move_path(&target, &source);
        }
        error.to_string()
    })?;
    let result = (|| -> Result<(), String> {
        transaction
            .execute(
                "UPDATE literature_folders \
                 SET name=?2,parent_id=?3,position=?4,storage_name=?2,updated_at=datetime('now') \
                 WHERE id=?1",
                params![
                    input.id,
                    name,
                    parent_id,
                    input.position.unwrap_or(current_position).max(0)
                ],
            )
            .map_err(|error| error.to_string())?;
        if moved {
            let old_slash = format!("{}/", old_prefix.trim_end_matches('/'));
            let new_slash = format!("{}/", new_prefix.trim_end_matches('/'));
            transaction
                .execute(
                    "UPDATE literature SET file_path=?2 || substr(file_path,length(?1)+1),updated_at=datetime('now') WHERE file_path LIKE ?1 || '%'",
                    params![old_slash, new_slash],
                )
                .map_err(|error| error.to_string())?;
        }
        transaction.commit().map_err(|error| error.to_string())
    })();
    if let Err(error) = result {
        if moved {
            let rollback = storage::move_path(&target, &source);
            return Err(match rollback {
                Ok(()) => format!("文件夹修改失败，磁盘目录已恢复：{error}"),
                Err(rollback_error) => {
                    format!("文件夹修改失败：{error}；磁盘目录回滚失败：{rollback_error}")
                }
            });
        }
        return Err(error);
    }
    Ok(())
}

#[tauri::command]
pub fn literature_folder_delete(
    state: State<'_, AppState>,
    input: LiteratureFolderDeleteInput,
) -> Result<(), String> {
    let _operation = state.operation_guard();
    let root = state.data_root();
    let pool = state.pool();
    let folder_path = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let exists: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM literature_folders WHERE id=?1",
                params![input.id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if exists == 0 {
            return Err("文件夹不存在或已被删除".into());
        }
        workspace::folder_path(&connection, &root, Some(&input.id))?
    };

    match input.strategy.as_str() {
        "move_to_uncategorized" => {
            workspace::ensure_literature_layout(&root)?;
            let records = {
                let connection = pool.get().map_err(|error| error.to_string())?;
                let mut statement = connection
                    .prepare(
                        "WITH RECURSIVE subtree(id) AS (\
                           SELECT id FROM literature_folders WHERE id=?1 \
                           UNION ALL \
                           SELECT f.id FROM literature_folders f JOIN subtree s ON f.parent_id=s.id\
                         ) SELECT id,file_path FROM literature WHERE folder_id IN (SELECT id FROM subtree)",
                    )
                    .map_err(|error| error.to_string())?;
                let records = statement
                    .query_map(params![input.id], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
                    })
                    .map_err(|error| error.to_string())?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|error| error.to_string())?;
                records
            };
            let target_dir = workspace::literature_uncategorized_dir(&root);
            let mut moves: Vec<(String, PathBuf, PathBuf, String)> = Vec::new();
            for (id, stored) in &records {
                let Some(stored) = stored.as_deref().filter(|value| !value.trim().is_empty())
                else {
                    continue;
                };
                let source = resolve_literature_path(&root, stored)?;
                if !source.is_file() {
                    continue;
                }
                let base = source
                    .file_name()
                    .and_then(|value| value.to_str())
                    .unwrap_or("literature.pdf");
                let target = next_available_target(&target_dir.join(base));
                storage::move_path(&source, &target)?;
                let relative = storage::relative_string(&root, &target)?;
                moves.push((id.clone(), source, target, relative));
            }
            let mut connection = pool.get().map_err(|error| error.to_string())?;
            let transaction = connection
                .transaction()
                .map_err(|error| error.to_string())?;
            let database_result = (|| -> Result<(), String> {
                for (id, _, _, relative) in &moves {
                    transaction
                        .execute(
                            "UPDATE literature SET folder_id=NULL,file_path=?2,updated_at=datetime('now') WHERE id=?1",
                            params![id, relative],
                        )
                        .map_err(|error| error.to_string())?;
                }
                transaction
                    .execute(
                        "WITH RECURSIVE subtree(id) AS (\
                           SELECT id FROM literature_folders WHERE id=?1 \
                           UNION ALL \
                           SELECT f.id FROM literature_folders f JOIN subtree s ON f.parent_id=s.id\
                         ) UPDATE literature SET folder_id=NULL,updated_at=datetime('now') WHERE folder_id IN (SELECT id FROM subtree)",
                        params![input.id],
                    )
                    .map_err(|error| error.to_string())?;
                transaction
                    .execute(
                        "DELETE FROM literature_folders WHERE id=?1",
                        params![input.id],
                    )
                    .map_err(|error| error.to_string())?;
                transaction.commit().map_err(|error| error.to_string())
            })();
            if let Err(error) = database_result {
                let mut rollback_errors = Vec::new();
                for (_, source, target, _) in moves.iter().rev() {
                    if let Err(rollback_error) = storage::move_path(target, source) {
                        rollback_errors.push(rollback_error);
                    }
                }
                return Err(if rollback_errors.is_empty() {
                    format!("删除文献文件夹失败，PDF 已恢复：{error}")
                } else {
                    format!(
                        "删除文献文件夹失败：{error}；部分 PDF 回滚失败：{}",
                        rollback_errors.join("；")
                    )
                });
            }
            let _ = storage::remove_path(&folder_path);
            Ok(())
        }
        "delete_literature" => {
            let literature_ids = {
                let connection = pool.get().map_err(|error| error.to_string())?;
                let mut statement = connection
                    .prepare(
                        "WITH RECURSIVE subtree(id) AS (\
                           SELECT id FROM literature_folders WHERE id=?1 \
                           UNION ALL \
                           SELECT f.id FROM literature_folders f JOIN subtree s ON f.parent_id=s.id\
                         ) SELECT id FROM literature WHERE folder_id IN (SELECT id FROM subtree)",
                    )
                    .map_err(|error| error.to_string())?;
                let literature_ids = statement
                    .query_map(params![input.id], |row| row.get::<_, String>(0))
                    .map_err(|error| error.to_string())?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|error| error.to_string())?;
                literature_ids
            };
            for literature_id in literature_ids {
                trash::delete_literature(&root, &pool, &literature_id)?;
            }
            let connection = pool.get().map_err(|error| error.to_string())?;
            connection
                .execute(
                    "DELETE FROM literature_folders WHERE id=?1",
                    params![input.id],
                )
                .map_err(|error| error.to_string())?;
            let _ = storage::remove_path(&folder_path);
            Ok(())
        }
        _ => Err("文件夹删除策略无效".into()),
    }
}

#[tauri::command]
pub fn literature_list(
    state: State<'_, AppState>,
    args: LiteratureListArgs,
) -> Result<CursorPage<LiteratureItem>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let (offset, limit) = page(args.offset, args.limit);
    let query = args.query.unwrap_or_default();
    let status = args.reading_status.unwrap_or_default();
    let year = args.year.unwrap_or(0);
    let tag = args.tag.unwrap_or_default();
    let project_id = args.project_id.unwrap_or_default();
    let folder_mode = args.folder_mode.unwrap_or_else(|| "all".to_string());
    if !matches!(folder_mode.as_str(), "all" | "uncategorized" | "folder") {
        return Err("文献文件夹筛选方式无效".into());
    }
    let folder_id = args.folder_id.unwrap_or_default();
    if folder_mode == "folder" && folder_id.is_empty() {
        return Err("请选择要查看的文献文件夹".into());
    }
    let where_sql = "WHERE (?1='' OR l.title LIKE '%'||?1||'%' OR l.first_author LIKE '%'||?1||'%' OR l.authors LIKE '%'||?1||'%' OR l.journal LIKE '%'||?1||'%' OR l.doi LIKE '%'||?1||'%' OR l.abstract_text LIKE '%'||?1||'%' OR l.keywords LIKE '%'||?1||'%') AND (?2='' OR COALESCE(rs.read_status,l.reading_status)=?2) AND (?3=0 OR l.year=?3) AND (?4='' OR EXISTS(SELECT 1 FROM literature_tags lt2 JOIN tags t2 ON t2.id=lt2.tag_id WHERE lt2.literature_id=l.id AND t2.name=?4)) AND (?5='' OR EXISTS(SELECT 1 FROM literature_projects lp2 WHERE lp2.literature_id=l.id AND lp2.project_id=?5)) AND (?6='all' OR (?6='uncategorized' AND l.folder_id IS NULL) OR (?6='folder' AND l.folder_id=?7))";
    let total: i64 = connection
        .query_row(
            &format!(
                "SELECT COUNT(*) FROM literature l LEFT JOIN literature_reading_states rs ON rs.literature_id=l.id {where_sql}"
            ),
            params![
                query,
                status,
                year,
                tag,
                project_id,
                folder_mode,
                folder_id
            ],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    let (order, page_order) = match args.sort.as_deref() {
        Some("recent_update") => ("l.updated_at DESC,l.id ASC", "p.updated_at DESC,p.id ASC"),
        Some("year_desc") => (
            "CASE WHEN l.year IS NULL THEN 1 ELSE 0 END,l.year DESC,l.imported_at DESC,l.id ASC",
            "CASE WHEN p.year IS NULL THEN 1 ELSE 0 END,p.year DESC,p.imported_at DESC,p.id ASC",
        ),
        Some("title") => (
            "l.title COLLATE NOCASE ASC,l.id ASC",
            "p.title COLLATE NOCASE ASC,p.id ASC",
        ),
        Some("author") => (
            "l.first_author COLLATE NOCASE ASC,l.title COLLATE NOCASE ASC,l.id ASC",
            "p.first_author COLLATE NOCASE ASC,p.title COLLATE NOCASE ASC,p.id ASC",
        ),
        _ => ("l.imported_at DESC,l.id ASC", "p.imported_at DESC,p.id ASC"),
    };

    // Page the base literature rows before enriching them with tags/projects. Joining both
    // many-to-many tables before LIMIT multiplies rows (tags × projects) and makes sorting
    // increasingly expensive as the library grows.
    let sql = format!(
        r#"WITH page_rows AS (
             SELECT l.id,l.title,l.first_author,l.authors,l.year,l.journal,l.doi,l.abstract_text,
                    l.keywords,l.document_type,l.recognition_confidence,l.recognition_warnings,
                    l.recognition_metadata,COALESCE(rs.read_status,l.reading_status) AS effective_read_status,
                    l.file_path,l.note,l.imported_at,l.updated_at,l.folder_id,l.author_details,
                    COALESCE(rs.current_page,0) AS current_page,COALESCE(rs.total_pages,0) AS total_pages
             FROM literature l
             LEFT JOIN literature_reading_states rs ON rs.literature_id=l.id
             {where_sql}
             ORDER BY {order}
             LIMIT ?8 OFFSET ?9
           )
           SELECT p.id,p.title,p.first_author,p.authors,p.year,p.journal,p.doi,p.abstract_text,p.keywords,
                  p.document_type,p.recognition_confidence,p.recognition_warnings,p.recognition_metadata,
                  p.effective_read_status,
                  COALESCE((SELECT GROUP_CONCAT(t.name)
                            FROM literature_tags lt
                            JOIN tags t ON t.id=lt.tag_id
                            WHERE lt.literature_id=p.id),''),
                  (SELECT COUNT(*) FROM literature_projects lp WHERE lp.literature_id=p.id),
                  p.file_path,p.note,p.imported_at,p.updated_at,p.folder_id,f.name,p.author_details,
                  p.current_page,p.total_pages,
                  CASE WHEN p.total_pages>0
                       THEN MIN(1.0,CAST(p.current_page AS REAL)/p.total_pages)
                       ELSE 0.0 END
           FROM page_rows p
           LEFT JOIN literature_folders f ON f.id=p.folder_id
           ORDER BY {page_order}"#
    );
    let mut statement = connection
        .prepare(&sql)
        .map_err(|error| error.to_string())?;
    let items = statement
        .query_map(
            params![
                query,
                status,
                year,
                tag,
                project_id,
                folder_mode,
                folder_id,
                limit,
                offset
            ],
            map_literature,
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
pub async fn literature_preview_page(
    state: State<'_, AppState>,
    source_path: String,
    page_number: i64,
) -> Result<serde_json::Value, String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || {
        let id = Uuid::new_v4();
        let cache = state.data_root().join("cache").join("pdf-recognition");
        let path = pdf_metadata::render_recognition_preview(
            &PathBuf::from(source_path),
            &cache,
            page_number,
            &id,
        )?;
        Ok(serde_json::json!({ "id": id.to_string(), "path": path.to_string_lossy() }))
    })
    .await
    .map_err(|_| "PDF 页面预览后台任务异常".to_string())?
}

#[tauri::command]
pub fn literature_preview_release(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let id = Uuid::parse_str(&id).map_err(|_| "预览标识无效".to_string())?;
    let image = state
        .data_root()
        .join("cache")
        .join("pdf-recognition")
        .join(format!("literature-preview-{id}.png"));
    if image.is_file() {
        fs::remove_file(image).map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub async fn literature_crossref_lookup(
    input: crate::services::literature_crossref::CrossrefLookupInput,
) -> Result<crate::services::literature_crossref::CrossrefLookupResponse, String> {
    crate::services::literature_crossref::lookup(input).await
}

#[tauri::command]
pub async fn literature_analyze_pdfs(
    state: State<'_, AppState>,
    paths: Vec<String>,
) -> Result<Vec<LiteratureAnalysisResult>, String> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = state.operation_guard();
        let cache = state.data_root().join("cache").join("pdf-recognition");
        fs::create_dir_all(&cache).map_err(|error| error.to_string())?;
        Ok::<Vec<LiteratureAnalysisResult>, String>(
            paths
                .into_iter()
                .map(|raw| {
                    let source = PathBuf::from(&raw);
                    let file_name = source
                        .file_name()
                        .and_then(|value| value.to_str())
                        .unwrap_or("document.pdf")
                        .to_string();
                    match pdf_metadata::analyze_pdf(&source, &cache) {
                        Ok(detection) => LiteratureAnalysisResult {
                            source_path: raw,
                            file_name,
                            detection: Some(detection),
                            error: None,
                        },
                        Err(error) => LiteratureAnalysisResult {
                            source_path: raw,
                            file_name,
                            detection: None,
                            error: Some(error),
                        },
                    }
                })
                .collect(),
        )
    })
    .await
    .map_err(|error| format!("PDF 文献信息识别后台任务异常：{error}"))?
}

#[tauri::command]
pub fn literature_create(
    state: State<'_, AppState>,
    input: LiteratureCreateInput,
) -> Result<String, String> {
    let _operation = state.operation_guard();
    let title = input.title.trim();
    if title.is_empty() {
        return Err("论文题目不能为空".into());
    }
    let source = PathBuf::from(&input.source_path);
    pdf_metadata::validate_pdf_source(&source)?;
    validate_year(input.year)?;
    let document_type = normalize_document_type(&input.document_type)?;
    let legacy_authors = normalize_string_list(input.authors);
    let author_details = normalize_author_details(input.author_details, &legacy_authors);
    let authors = author_details
        .iter()
        .map(|author| author.name.clone())
        .collect::<Vec<_>>();
    let keywords = normalize_string_list(input.keywords);
    let first_author = authors.first().cloned().unwrap_or_default();
    let doi = normalize_doi(&input.doi);
    let metadata = normalize_json_object(&input.recognition_metadata);
    let warnings = normalize_string_list(input.recognition_warnings);
    let authors_json = serde_json::to_string(&authors).map_err(|error| error.to_string())?;
    let author_details_json =
        serde_json::to_string(&author_details).map_err(|error| error.to_string())?;
    let keywords_json = serde_json::to_string(&keywords).map_err(|error| error.to_string())?;
    let warnings_json = serde_json::to_string(&warnings).map_err(|error| error.to_string())?;

    let pool = state.pool();
    let connection = pool
        .get()
        .map_err(|error| format!("获取数据库连接失败：{error}"))?;
    let folder_id = validate_folder_id(&connection, input.folder_id)?;
    if !doi.is_empty() {
        let duplicate: Option<String> = connection
            .query_row(
                "SELECT title FROM literature WHERE lower(doi)=lower(?1) LIMIT 1",
                params![&doi],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        if let Some(existing_title) = duplicate {
            return Err(format!("DOI 已存在于文献库：{existing_title}"));
        }
    }

    let root = state.data_root();
    workspace::ensure_literature_layout(&root)?;
    let target_dir = workspace::folder_path(&connection, &root, folder_id.as_deref())?;
    fs::create_dir_all(&target_dir).map_err(|error| error.to_string())?;
    let target = unique_literature_target(&target_dir, input.year, &first_author, title);
    let staged = root
        .join("cache")
        .join(format!("literature-import-{}.pdf", Uuid::new_v4()));
    if let Err(error) = storage::copy_file_synced(&source, &staged) {
        let cleanup = storage::remove_path(&staged);
        return Err(combine_cleanup_error(error, cleanup));
    }

    if let Err(error) = storage::move_path(&staged, &target) {
        let _ = storage::remove_path(&staged);
        return Err(error);
    }
    let relative = match storage::relative_string(&root, &target) {
        Ok(relative) => relative,
        Err(error) => {
            let cleanup = storage::remove_path(&target);
            return Err(combine_cleanup_error(error, cleanup));
        }
    };
    let id = Uuid::new_v4().to_string();
    let insert_result = connection
        .execute(
            "INSERT INTO literature(id,title,first_author,authors,year,journal,doi,abstract_text,keywords,document_type,recognition_confidence,recognition_warnings,recognition_metadata,file_path,note,folder_id,author_details) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
            params![
                id,
                title,
                first_author,
                authors_json,
                input.year,
                input.journal.trim(),
                doi,
                input.abstract_text.trim(),
                keywords_json,
                document_type,
                input.recognition_confidence.clamp(0.0, 1.0),
                warnings_json,
                metadata,
                relative,
                input.note,
                folder_id,
                author_details_json,
            ],
        )
        .map_err(|error| error.to_string());
    if let Err(error) = insert_result {
        let cleanup = storage::remove_path(&target);
        return Err(combine_cleanup_error(error, cleanup));
    }
    Ok(id)
}

#[tauri::command]
pub fn literature_update(
    state: State<'_, AppState>,
    input: LiteratureUpdateInput,
) -> Result<(), String> {
    let _operation = state.operation_guard();
    let title = input.title.trim();
    if title.is_empty() {
        return Err("论文题目不能为空".into());
    }
    validate_year(input.year)?;
    let document_type = normalize_document_type(&input.document_type)?;
    let legacy_authors = normalize_string_list(input.authors);
    let author_details = normalize_author_details(input.author_details, &legacy_authors);
    let authors = author_details
        .iter()
        .map(|author| author.name.clone())
        .collect::<Vec<_>>();
    let first_author = authors.first().cloned().unwrap_or_default();
    let authors_json = serde_json::to_string(&authors).map_err(|error| error.to_string())?;
    let author_details_json =
        serde_json::to_string(&author_details).map_err(|error| error.to_string())?;
    let keywords_json = serde_json::to_string(&normalize_string_list(input.keywords))
        .map_err(|error| error.to_string())?;
    let doi = normalize_doi(&input.doi);
    let root = state.data_root();
    workspace::ensure_literature_layout(&root)?;
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let folder_id = validate_folder_id(&connection, input.folder_id)?;
    let current: Option<(Option<String>, Option<String>)> = connection
        .query_row(
            "SELECT folder_id,file_path FROM literature WHERE id=?1",
            params![input.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let (current_folder, stored_path) =
        current.ok_or_else(|| "文献不存在或已被删除".to_string())?;
    if !doi.is_empty() {
        let duplicate: Option<String> = connection
            .query_row(
                "SELECT title FROM literature WHERE lower(doi)=lower(?1) AND id<>?2 LIMIT 1",
                params![doi, input.id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        if let Some(existing_title) = duplicate {
            return Err(format!("DOI 已存在于另一条文献：{existing_title}"));
        }
    }

    let mut move_journal: Option<PathOperationJournal> = None;
    if current_folder != folder_id {
        let target_dir = workspace::folder_path(&connection, &root, folder_id.as_deref())?;
        fs::create_dir_all(&target_dir).map_err(|error| error.to_string())?;
        if let Some(stored) = stored_path
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            let source = resolve_literature_path(&root, stored)?;
            if source.is_file() {
                let file_name = source
                    .file_name()
                    .ok_or_else(|| "文献 PDF 文件名无效".to_string())?;
                let target = next_available_target(&target_dir.join(file_name));
                let mut journal = path_operation::prepare(
                    &root,
                    PathEntityKind::Literature,
                    &input.id,
                    &source,
                    &target,
                )?;
                if let Err(error) = path_operation::commit_move(&root, &mut journal) {
                    let rollback = path_operation::rollback(&root, &journal);
                    return Err(combine_literature_path_error(
                        "移动文献 PDF 失败",
                        error,
                        rollback,
                    ));
                }
                move_journal = Some(journal);
            }
        }
    }

    let changed = connection
        .execute(
            "UPDATE literature SET title=?2,first_author=?3,authors=?4,year=?5,journal=?6,doi=?7,abstract_text=?8,keywords=?9,document_type=?10,note=?11,folder_id=?12,author_details=?13,file_path=COALESCE(?14,file_path),updated_at=datetime('now') WHERE id=?1",
            params![
                input.id,
                title,
                first_author,
                authors_json,
                input.year,
                input.journal.trim(),
                doi,
                input.abstract_text.trim(),
                keywords_json,
                document_type,
                input.note,
                folder_id,
                author_details_json,
                move_journal
                    .as_ref()
                    .map(|journal| journal.target_relative.as_str()),
            ],
        )
        .map_err(|error| error.to_string());
    match changed {
        Ok(0) => {
            if let Some(journal) = move_journal.as_ref() {
                let rollback = path_operation::rollback(&root, journal);
                return Err(combine_literature_path_error(
                    "文献不存在或已被删除",
                    "数据库记录未更新".into(),
                    rollback,
                ));
            }
            Err("文献不存在或已被删除".into())
        }
        Ok(_) => {
            if let Some(journal) = move_journal.as_ref() {
                finish_literature_path_operation(&pool, &root, journal);
            }
            Ok(())
        }
        Err(error) => {
            if let Some(journal) = move_journal.as_ref() {
                let rollback = path_operation::rollback(&root, journal);
                Err(combine_literature_path_error(
                    "更新文献失败",
                    error,
                    rollback,
                ))
            } else {
                Err(error)
            }
        }
    }
}

fn combine_literature_path_error(
    action: &str,
    error: String,
    rollback: Result<(), String>,
) -> String {
    match rollback {
        Ok(()) => format!("{action}：{error}；PDF 已恢复原位置"),
        Err(rollback_error) => format!(
            "{action}：{error}；自动回滚失败：{rollback_error}。操作日志已保留，应用下次启动时会再次恢复"
        ),
    }
}

fn finish_literature_path_operation(pool: &DbPool, root: &Path, journal: &PathOperationJournal) {
    if let Err(error) = path_operation::finalize(root, journal) {
        diagnostics::record_log(
            pool,
            "warning",
            "path_operation",
            "文献路径操作已提交，但清理将在下次启动继续",
            serde_json::json!({
                "operationId": journal.operation_id.as_str(),
                "literatureId": journal.entity_id.as_str(),
                "error": error,
            }),
        );
    }
}

#[tauri::command]
pub fn literature_content_update(
    state: State<'_, AppState>,
    input: LiteratureContentUpdateInput,
) -> Result<(), String> {
    let column = match input.field.as_str() {
        "abstract" => "abstract_text",
        "note" => "note",
        _ => return Err("只允许更新摘要或笔记".into()),
    };
    if input.content.chars().count() > 200_000 {
        return Err("摘要或笔记内容过长，请控制在 20 万字符以内".into());
    }

    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let sql = format!("UPDATE literature SET {column}=?2,updated_at=datetime('now') WHERE id=?1");
    let changed = connection
        .execute(&sql, params![input.id, input.content])
        .map_err(|error| error.to_string())?;
    if changed == 0 {
        return Err("文献不存在或已被删除".into());
    }
    Ok(())
}

#[tauri::command]
pub fn literature_move(
    state: State<'_, AppState>,
    input: LiteratureMoveInput,
) -> Result<(), String> {
    let _operation = state.operation_guard();
    let root = state.data_root();
    workspace::ensure_literature_layout(&root)?;
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let folder_id = validate_folder_id(&connection, input.folder_id)?;
    let current: Option<(Option<String>, Option<String>)> = connection
        .query_row(
            "SELECT folder_id,file_path FROM literature WHERE id=?1",
            params![input.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let (current_folder, stored_path) =
        current.ok_or_else(|| "文献不存在或已被删除".to_string())?;
    if current_folder == folder_id {
        return Ok(());
    }
    let target_dir = workspace::folder_path(&connection, &root, folder_id.as_deref())?;
    fs::create_dir_all(&target_dir).map_err(|error| error.to_string())?;
    let mut move_journal: Option<PathOperationJournal> = None;
    if let Some(stored) = stored_path
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        let source = resolve_literature_path(&root, stored)?;
        if source.is_file() {
            let file_name = source
                .file_name()
                .ok_or_else(|| "文献 PDF 文件名无效".to_string())?;
            let target = next_available_target(&target_dir.join(file_name));
            let mut journal = path_operation::prepare(
                &root,
                PathEntityKind::Literature,
                &input.id,
                &source,
                &target,
            )?;
            if let Err(error) = path_operation::commit_move(&root, &mut journal) {
                let rollback = path_operation::rollback(&root, &journal);
                return Err(combine_literature_path_error(
                    "移动文献 PDF 失败",
                    error,
                    rollback,
                ));
            }
            move_journal = Some(journal);
        }
    }
    let changed = connection
        .execute(
            "UPDATE literature SET folder_id=?2,file_path=COALESCE(?3,file_path),updated_at=datetime('now') WHERE id=?1",
            params![
                input.id,
                folder_id,
                move_journal
                    .as_ref()
                    .map(|journal| journal.target_relative.as_str())
            ],
        )
        .map_err(|error| error.to_string());
    match changed {
        Ok(0) => {
            if let Some(journal) = move_journal.as_ref() {
                let rollback = path_operation::rollback(&root, journal);
                return Err(combine_literature_path_error(
                    "文献不存在或已被删除",
                    "数据库记录未更新".into(),
                    rollback,
                ));
            }
            Err("文献不存在或已被删除".into())
        }
        Ok(_) => {
            if let Some(journal) = move_journal.as_ref() {
                finish_literature_path_operation(&pool, &root, journal);
            }
            Ok(())
        }
        Err(error) => {
            if let Some(journal) = move_journal.as_ref() {
                let rollback = path_operation::rollback(&root, journal);
                Err(combine_literature_path_error(
                    "移动文献记录失败",
                    error,
                    rollback,
                ))
            } else {
                Err(error)
            }
        }
    }
}

#[tauri::command]
pub fn literature_delete(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let _operation = state.operation_guard();
    let root = state.data_root();
    let pool = state.pool();
    trash::delete_literature(&root, &pool, &id)
}

#[tauri::command]
pub fn literature_prepare_open(state: State<'_, AppState>, id: String) -> Result<String, String> {
    let root = state.data_root();
    let pool = state.pool();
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
    Ok(path.to_string_lossy().to_string())
}

#[tauri::command]
pub fn literature_reveal(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let path = literature_prepare_open(state, id)?;
    files::reveal_existing_path(Path::new(&path))
}

#[tauri::command]
pub fn literature_storage_reconcile(state: State<'_, AppState>) -> Result<i64, String> {
    let _operation = state.operation_guard();
    reconcile_all_literature_storage(&state.data_root(), &state.pool()).map(|count| count as i64)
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
    let query = args.query.unwrap_or_default();
    let tag = args.tag.unwrap_or_default();
    let project = args.project_id.unwrap_or_default();
    let source_literature = args.source_literature_id.unwrap_or_default();
    let card_id = args.card_id.unwrap_or_default();
    let where_sql = "WHERE (?1='' OR k.title LIKE '%'||?1||'%' OR k.summary LIKE '%'||?1||'%') AND (?2='' OR EXISTS(SELECT 1 FROM knowledge_card_tags kct2 JOIN tags t2 ON t2.id=kct2.tag_id WHERE kct2.card_id=k.id AND t2.name=?2)) AND (?3='' OR EXISTS(SELECT 1 FROM knowledge_card_projects kcp2 WHERE kcp2.card_id=k.id AND kcp2.project_id=?3)) AND (?4='' OR k.source_literature_id=?4) AND (?5='' OR k.id=?5)";
    let total: i64 = connection
        .query_row(
            &format!("SELECT COUNT(*) FROM knowledge_cards k {where_sql}"),
            params![query, tag, project, source_literature, card_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;

    // Keep aggregation bounded to the requested page and return project ids in the same
    // query. This avoids both tag×project row multiplication and the previous N+1 query
    // used to load project ids for every card.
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
        let tag_id: Option<String> = transaction
            .query_row("SELECT id FROM tags WHERE name=?1", params![name], |row| {
                row.get(0)
            })
            .optional()
            .map_err(|error| error.to_string())?;
        let tag_id = tag_id.unwrap_or_else(|| Uuid::new_v4().to_string());
        transaction
            .execute(
                "INSERT OR IGNORE INTO tags(id,name) VALUES(?1,?2)",
                params![tag_id, name],
            )
            .map_err(|error| error.to_string())?;
        transaction
            .execute(
                "INSERT OR IGNORE INTO knowledge_card_tags(card_id,tag_id) VALUES(?1,?2)",
                params![id, tag_id],
            )
            .map_err(|error| error.to_string())?;
    }
    for project_id in input.project_ids {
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

fn validate_folder_name(value: &str) -> Result<String, String> {
    let name = value.trim();
    if name.is_empty() {
        return Err("文件夹名称不能为空".into());
    }
    if name.chars().count() > 80 {
        return Err("文件夹名称不能超过 80 个字符".into());
    }
    if matches!(name, "." | "..")
        || name
            .chars()
            .any(|character| character.is_control() || matches!(character, '/' | '\\'))
    {
        return Err("文件夹名称不能包含斜杠、反斜杠或控制字符".into());
    }
    Ok(name.to_string())
}

fn validate_folder_id(
    connection: &Connection,
    folder_id: Option<String>,
) -> Result<Option<String>, String> {
    let folder_id = folder_id
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    if let Some(id) = folder_id.as_deref() {
        let exists: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM literature_folders WHERE id=?1",
                params![id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if exists == 0 {
            return Err("目标文件夹不存在或已被删除".into());
        }
    }
    Ok(folder_id)
}

fn ensure_unique_folder_name(
    connection: &Connection,
    current_id: Option<&str>,
    name: &str,
    parent_id: Option<&str>,
) -> Result<(), String> {
    let duplicate: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM literature_folders \
             WHERE (?1='' OR id<>?1) AND lower(name)=lower(?2) \
               AND ((parent_id IS NULL AND ?3 IS NULL) OR parent_id=?3)",
            params![current_id.unwrap_or_default(), name, parent_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if duplicate > 0 {
        return Err("同一层级中已存在同名文件夹".into());
    }
    Ok(())
}

fn validate_year(year: Option<i64>) -> Result<(), String> {
    if year.is_some_and(|value| !(1500..=2100).contains(&value)) {
        return Err("出版年份应在 1500–2100 之间，或留空".into());
    }
    Ok(())
}

fn normalize_document_type(value: &str) -> Result<String, String> {
    let normalized = value.trim().to_lowercase();
    match normalized.as_str() {
        "article" | "thesis" | "conference" | "preprint" | "other" => Ok(normalized),
        _ => Err("文献类型无效".into()),
    }
}

fn normalize_string_list(values: Vec<String>) -> Vec<String> {
    let mut result = Vec::new();
    for value in values {
        let value = value.trim();
        if value.is_empty()
            || result
                .iter()
                .any(|item: &String| item.eq_ignore_ascii_case(value))
        {
            continue;
        }
        result.push(value.to_string());
    }
    result
}

fn normalize_author_details(
    details: Vec<LiteratureAuthor>,
    legacy_authors: &[String],
) -> Vec<LiteratureAuthor> {
    let mut result = Vec::new();
    let candidates = if details.is_empty() {
        legacy_authors
            .iter()
            .map(|name| LiteratureAuthor {
                name: name.clone(),
                email: String::new(),
                affiliation: String::new(),
                is_corresponding: false,
                marker: String::new(),
                confidence: 0.5,
                source: "历史作者信息".to_string(),
            })
            .collect::<Vec<_>>()
    } else {
        details
    };

    for mut author in candidates {
        author.name = author.name.trim().to_string();
        // 通讯作者不再参与自动识别和界面展示；旧字段仅做兼容性保留。
        author.email = author.email.trim().to_string();
        author.affiliation = author.affiliation.trim().to_string();
        author.marker = author.marker.trim().to_string();
        author.source = author.source.trim().to_string();
        author.confidence = author.confidence.clamp(0.0, 1.0);
        if author.name.is_empty()
            || result
                .iter()
                .any(|item: &LiteratureAuthor| item.name.eq_ignore_ascii_case(&author.name))
        {
            continue;
        }
        if author.source.is_empty() {
            author.source = "人工录入".to_string();
        }
        result.push(author);
    }
    result
}

fn normalize_doi(value: &str) -> String {
    value
        .trim()
        .trim_start_matches("https://doi.org/")
        .trim_start_matches("http://doi.org/")
        .trim_start_matches("doi:")
        .trim_start_matches("DOI:")
        .trim_end_matches(|character: char| ".,;:)]}".contains(character))
        .to_string()
}

fn normalize_json_object(value: &str) -> String {
    serde_json::from_str::<serde_json::Value>(value)
        .ok()
        .filter(|value| value.is_object())
        .and_then(|value| serde_json::to_string(&value).ok())
        .unwrap_or_else(|| "{}".to_string())
}

fn unique_literature_target(
    target_dir: &std::path::Path,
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

fn next_available_target(preferred: &std::path::Path) -> PathBuf {
    if !preferred.exists() {
        return preferred.to_path_buf();
    }
    let parent = preferred
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."));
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

fn combine_cleanup_error(original_error: String, cleanup: Result<(), String>) -> String {
    match cleanup {
        Ok(()) => original_error,
        Err(cleanup_error) => {
            format!("{original_error}；同时清理已复制的 PDF 失败：{cleanup_error}")
        }
    }
}

fn resolve_literature_path(root: &std::path::Path, stored: &str) -> Result<PathBuf, String> {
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
