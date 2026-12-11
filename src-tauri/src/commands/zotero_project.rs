//! GRC-only project links to Zotero items. Never writes to Zotero itself.
use crate::state::AppState;
use rusqlite::{params, OptionalExtension};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use tauri::State;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZoteroProject {
    id: String,
    name: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectZoteroItem {
    key: String,
    title: String,
    authors: String,
    date: String,
    collection_keys: Vec<String>,
    pdf_key: Option<String>,
    present_in_cache: bool,
}

fn valid_key(key: &str) -> bool {
    key.len() == 8
        && key
            .bytes()
            .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit())
}

fn active_library(db: &rusqlite::Connection) -> Result<String, String> {
    db.query_row(
        "SELECT library_id FROM zotero_library_identity WHERE id = 1",
        [],
        |row| row.get(0),
    )
    .optional()
    .map_err(|e| e.to_string())?
    .filter(|id: &String| !id.is_empty())
    .ok_or_else(|| {
        "请先打开 Zotero 并在 GRC 知识库点击“刷新 Zotero”，建立文库身份后再关联".to_owned()
    })
}

fn cached_items(db: &rusqlite::Connection) -> Result<Vec<Value>, String> {
    let json: Option<String> = db
        .query_row(
            "SELECT items_json FROM zotero_cache WHERE id=1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    match json {
        Some(raw) => serde_json::from_str(&raw).map_err(|e| format!("Zotero 缓存损坏：{e}")),
        None => Ok(Vec::new()),
    }
}

fn is_referencable(item: &Value) -> bool {
    let item_type = item.get("itemType").and_then(Value::as_str).unwrap_or("");
    let parent = item.get("parentKey").and_then(Value::as_str).unwrap_or("");
    !matches!(item_type, "note" | "annotation")
        && !(item_type == "attachment" && !parent.is_empty())
}

#[tauri::command]
pub fn zotero_all_linked_item_keys(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    let (_, pool) = state.workspace_snapshot();
    let db = pool.get().map_err(|e| e.to_string())?;
    let library_id: Option<String> = db
        .query_row(
            "SELECT library_id FROM zotero_library_identity WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?
        .filter(|id: &String| !id.is_empty());
    let Some(library_id) = library_id else {
        return Ok(Vec::new());
    };
    let mut stmt = db
        .prepare(
            "SELECT DISTINCT z.item_key FROM project_zotero_items z JOIN projects p ON p.id=z.project_id WHERE z.library_id=?1",
        )
        .map_err(|e| e.to_string())?;
    let results = stmt
        .query_map(params![library_id], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    results
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn zotero_projects_list(state: State<'_, AppState>) -> Result<Vec<ZoteroProject>, String> {
    let pool = state.pool();
    let db = pool.get().map_err(|e| e.to_string())?;
    let mut stmt = db
        .prepare("SELECT id, name FROM projects ORDER BY pinned DESC, updated_at DESC, name ASC")
        .map_err(|e| e.to_string())?;
    let results = stmt
        .query_map([], |row| {
            Ok(ZoteroProject {
                id: row.get(0)?,
                name: row.get(1)?,
            })
        })
        .map_err(|e| e.to_string())?;
    results
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn zotero_linked_projects(
    state: State<'_, AppState>,
    item_key: String,
) -> Result<Vec<ZoteroProject>, String> {
    if !valid_key(&item_key) {
        return Err("无效的 Zotero Key".into());
    }
    let pool = state.pool();
    let db = pool.get().map_err(|e| e.to_string())?;
    let library_id = active_library(&db)?;
    let mut stmt = db
        .prepare(
            "SELECT p.id, p.name FROM project_zotero_items z JOIN projects p ON p.id=z.project_id
         WHERE z.library_id=?1 AND z.item_key=?2 ORDER BY p.name",
        )
        .map_err(|e| e.to_string())?;
    let results = stmt
        .query_map(params![library_id, item_key], |row| {
            Ok(ZoteroProject {
                id: row.get(0)?,
                name: row.get(1)?,
            })
        })
        .map_err(|e| e.to_string())?;
    results
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn zotero_project_items(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Vec<ProjectZoteroItem>, String> {
    let pool = state.pool();
    let db = pool.get().map_err(|e| e.to_string())?;
    let library_id = active_library(&db)?;
    let items = cached_items(&db)?;
    let by_key: HashMap<&str, &Value> = items
        .iter()
        .filter_map(|item| item.get("key").and_then(Value::as_str).map(|k| (k, item)))
        .collect();
    let mut pdf_by_parent: HashMap<&str, &str> = HashMap::new();
    for value in &items {
        if value.get("itemType").and_then(Value::as_str) == Some("attachment")
            && value.get("contentType").and_then(Value::as_str) == Some("application/pdf")
        {
            if let (Some(parent), Some(key)) = (
                value.get("parentKey").and_then(Value::as_str),
                value.get("key").and_then(Value::as_str),
            ) {
                pdf_by_parent.entry(parent).or_insert(key);
            }
        }
    }
    let mut stmt = db.prepare("SELECT item_key FROM project_zotero_items WHERE library_id=?1 AND project_id=?2 ORDER BY linked_at DESC, item_key")
        .map_err(|e| e.to_string())?;
    let keys = stmt
        .query_map(params![library_id, project_id], |row| {
            row.get::<_, String>(0)
        })
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;
    Ok(keys
        .into_iter()
        .map(|key| {
            let item = by_key.get(key.as_str()).copied();
            let title = item
                .and_then(|v| v.get("title"))
                .and_then(Value::as_str)
                .unwrap_or("已从 Zotero 缓存移除的条目")
                .to_owned();
            let authors = item
                .and_then(|v| v.get("authors"))
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join("、")
                })
                .unwrap_or_default();
            let date = item
                .and_then(|v| v.get("date"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let collection_keys = item
                .and_then(|v| v.get("collectionKeys"))
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let pdf_key = pdf_by_parent.get(key.as_str()).map(|v| (*v).to_owned());
            ProjectZoteroItem {
                key,
                title,
                authors,
                date,
                collection_keys,
                pdf_key,
                present_in_cache: item.is_some(),
            }
        })
        .collect())
}

#[tauri::command]
pub fn zotero_project_link(
    state: State<'_, AppState>,
    project_id: String,
    item_key: String,
) -> Result<(), String> {
    if !valid_key(&item_key) {
        return Err("无效的 Zotero 文献 Key".into());
    }
    let pool = state.pool();
    let db = pool.get().map_err(|e| e.to_string())?;
    let library_id = active_library(&db)?;
    let exists: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
            [&project_id],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    if !exists {
        return Err("科研项目不存在或已删除".into());
    }
    let cached = cached_items(&db)?;
    if !cached.iter().any(|item| {
        item.get("key").and_then(Value::as_str) == Some(item_key.as_str()) && is_referencable(item)
    }) {
        return Err(
            "所选条目不在当前 Zotero 文献缓存中，或是从属附件/笔记，请先刷新文库并选择主条目"
                .into(),
        );
    }
    db.execute(
        "INSERT OR IGNORE INTO project_zotero_items(project_id, library_id, item_key) VALUES (?1, ?2, ?3)",
        params![project_id, library_id, item_key],
    ).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn zotero_project_unlink(
    state: State<'_, AppState>,
    project_id: String,
    item_key: String,
) -> Result<(), String> {
    if !valid_key(&item_key) {
        return Err("无效的 Zotero 文献 Key".into());
    }
    let pool = state.pool();
    let db = pool.get().map_err(|e| e.to_string())?;
    let library_id = active_library(&db)?;
    db.execute(
        "DELETE FROM project_zotero_items WHERE project_id=?1 AND library_id=?2 AND item_key=?3",
        params![project_id, library_id, item_key],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_top_level_literature_is_linkable() {
        assert!(is_referencable(
            &serde_json::json!({"itemType":"journalArticle","parentKey":null})
        ));
        assert!(is_referencable(
            &serde_json::json!({"itemType":"attachment","parentKey":null})
        ));
        assert!(!is_referencable(
            &serde_json::json!({"itemType":"attachment","parentKey":"AAAABBBB"})
        ));
        assert!(!is_referencable(&serde_json::json!({"itemType":"note"})));
        assert!(!valid_key("../../hi"));
        assert!(valid_key("AB12CD34"));
    }
}
