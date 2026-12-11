//! Zotero 10 local API integration (read-only). No direct access to Zotero's SQLite DB.
use crate::{services::timezone, state::AppState};
use reqwest::Client;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;
use tauri::State;

const API_ROOT: &str = "http://127.0.0.1:23119/api/users/0";
const PAGE_SIZE: usize = 200;
const MAX_RESULTS: usize = 20_000;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ZoteroCollection {
    key: String,
    name: String,
    parent_key: Option<String>,
    num_items: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ZoteroItem {
    key: String,
    item_type: String,
    parent_key: Option<String>,
    title: String,
    authors: Vec<String>,
    date: String,
    publication: String,
    doi: String,
    abstract_text: String,
    url: String,
    tags: Vec<String>,
    collection_keys: Vec<String>,
    content_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ZoteroSnapshot {
    connected: bool,
    server_id: Option<String>,
    synced_at: Option<String>,
    collections: Vec<ZoteroCollection>,
    items: Vec<ZoteroItem>,
}

fn str_field<'a>(object: &'a Value, key: &str) -> &'a str {
    object.get(key).and_then(Value::as_str).unwrap_or("")
}

fn optional_parent(object: &Value, key: &str) -> Option<String> {
    let value = str_field(object, key);
    if value.is_empty() {
        None
    } else {
        Some(value.to_owned())
    }
}

fn extract_collection(raw: &Value) -> Option<ZoteroCollection> {
    let data = raw.get("data")?;
    let key = str_field(data, "key");
    if key.is_empty() {
        return None;
    }
    Some(ZoteroCollection {
        key: key.to_owned(),
        name: str_field(data, "name").to_owned(),
        parent_key: optional_parent(data, "parentCollection"),
        num_items: raw
            .pointer("/meta/numItems")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize,
    })
}

fn extract_item(raw: &Value) -> Option<ZoteroItem> {
    let data = raw.get("data")?;
    let key = str_field(data, "key");
    if key.is_empty() {
        return None;
    }
    let authors = data
        .get("creators")
        .and_then(Value::as_array)
        .map(|people| {
            people
                .iter()
                .map(|p| {
                    let full = str_field(p, "name");
                    if !full.is_empty() {
                        return full.to_owned();
                    }
                    format!("{} {}", str_field(p, "firstName"), str_field(p, "lastName"))
                        .trim()
                        .to_owned()
                })
                .filter(|v| !v.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let tags = data
        .get("tags")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.get("tag").and_then(Value::as_str).map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let collection_keys = data
        .get("collections")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    Some(ZoteroItem {
        key: key.to_owned(),
        item_type: str_field(data, "itemType").to_owned(),
        parent_key: optional_parent(data, "parentItem"),
        title: str_field(data, "title").to_owned(),
        authors,
        date: str_field(data, "date").to_owned(),
        publication: [
            "publicationTitle",
            "bookTitle",
            "publisher",
            "conferenceName",
        ]
        .iter()
        .map(|k| str_field(data, k))
        .find(|v| !v.is_empty())
        .unwrap_or("")
        .to_owned(),
        doi: str_field(data, "DOI").to_owned(),
        abstract_text: str_field(data, "abstractNote").to_owned(),
        url: str_field(data, "url").to_owned(),
        tags,
        collection_keys,
        content_type: str_field(data, "contentType").to_owned(),
    })
}

fn load_cache(state: &AppState) -> Result<ZoteroSnapshot, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let stored: Option<(String, String, String, String)> = connection
        .query_row(
            "SELECT server_id, collections_json, items_json, synced_at FROM zotero_cache WHERE id=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional().map_err(|error| error.to_string())?;
    if let Some((server_id, collections_json, items_json, synced_at)) = stored {
        Ok(ZoteroSnapshot {
            connected: false,
            server_id: Some(server_id),
            synced_at: Some(synced_at),
            collections: serde_json::from_str(&collections_json)
                .map_err(|error| error.to_string())?,
            items: serde_json::from_str(&items_json).map_err(|error| error.to_string())?,
        })
    } else {
        Ok(ZoteroSnapshot::default())
    }
}

#[tauri::command]
pub fn zotero_cached(state: State<'_, AppState>) -> Result<ZoteroSnapshot, String> {
    load_cache(&state)
}

async fn paged(
    client: &Client,
    resource: &str,
    expected_server_id: &str,
) -> Result<Vec<Value>, String> {
    let mut all = Vec::new();
    for start in (0..MAX_RESULTS).step_by(PAGE_SIZE) {
        let url = format!("{API_ROOT}/{resource}?limit={PAGE_SIZE}&start={start}");
        let response = client
            .get(&url)
            .header("Zotero-API-Version", "3")
            .send()
            .await
            .map_err(|e| format!("无法读取 Zotero 本地接口：{e}"))?;
        if !response.status().is_success() {
            return Err(format!(
                "Zotero 接口 /{resource} 返回 HTTP {}",
                response.status()
            ));
        }
        let actual_id = response
            .headers()
            .get("Zotero-Server-ID")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if actual_id != expected_server_id {
            return Err("Zotero 实例在同步过程中发生变化，请重新刷新".to_owned());
        }
        let text = response.text().await.map_err(|error| error.to_string())?;
        let page: Vec<Value> =
            serde_json::from_str(&text).map_err(|e| format!("Zotero 返回的数据无法解析：{e}"))?;
        let count = page.len();
        all.extend(page);
        if count < PAGE_SIZE {
            return Ok(all);
        }
    }
    Err(format!(
        "Zotero 条目数量超过当前安全上限 {MAX_RESULTS}，请增加分页上限"
    ))
}

#[tauri::command]
pub async fn zotero_refresh(state: State<'_, AppState>) -> Result<ZoteroSnapshot, String> {
    // Never read Zotero's database directly or send this unauthenticated API to another host.
    let client = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|error| error.to_string())?;
    let initial = client
        .get(format!("{API_ROOT}/collections?limit=1"))
        .header("Zotero-API-Version", "3")
        .send()
        .await
        .map_err(|_| "无法连接 Zotero，请确认 Zotero 已打开且已启用本地 API".to_owned())?;
    if !initial.status().is_success() {
        return Err(format!(
            "Zotero 本地 API 返回 HTTP {}。请检查 Zotero 高级设置中的本地通讯权限",
            initial.status()
        ));
    }
    let server_id = initial
        .headers()
        .get("Zotero-Server-ID")
        .and_then(|v| v.to_str().ok())
        .filter(|v| !v.is_empty())
        .ok_or("Zotero 未返回实例标识，暂不覆盖本地缓存")?
        .to_owned();
    let collections_raw = paged(&client, "collections", &server_id).await?;
    let items_raw = paged(&client, "items", &server_id).await?;
    // GRC-ZOTERO-PROJECT-LIBRARY-ID: persistent owner identity for project links.
    let stable_library_id = collections_raw
        .iter()
        .chain(items_raw.iter())
        .find_map(|record| {
            record.pointer("/library/id").and_then(|value| {
                value
                    .as_u64()
                    .map(|id| id.to_string())
                    .or_else(|| value.as_str().map(str::to_owned))
            })
        })
        .ok_or("Zotero 没有返回稳定的文库 ID；为保护项目关联，本次缓存不更新")?;

    let snapshot = ZoteroSnapshot {
        connected: true,
        server_id: Some(server_id.clone()),
        synced_at: Some(timezone::rfc3339()),
        collections: collections_raw
            .iter()
            .filter_map(extract_collection)
            .collect(),
        items: items_raw.iter().filter_map(extract_item).collect(),
    };
    // Only commit after both endpoints are fully downloaded and validated.
    let pool = state.pool();
    let snapshot_for_db = snapshot.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let mut connection = pool.get().map_err(|error| error.to_string())?;
        let transaction = connection
            .transaction()
            .map_err(|error| error.to_string())?;
        transaction
            .execute(
                "INSERT INTO zotero_cache(id,server_id,collections_json,items_json,synced_at)
             VALUES(1,?1,?2,?3,?4)
             ON CONFLICT(id) DO UPDATE SET server_id=excluded.server_id,
             collections_json=excluded.collections_json,items_json=excluded.items_json,
             synced_at=excluded.synced_at",
                params![
                    server_id,
                    serde_json::to_string(&snapshot_for_db.collections)
                        .map_err(|e| e.to_string())?,
                    serde_json::to_string(&snapshot_for_db.items).map_err(|e| e.to_string())?,
                    snapshot_for_db.synced_at.as_deref().unwrap_or("")
                ],
            )
            .map_err(|error| error.to_string())?;
        transaction
            .execute(
                "INSERT INTO zotero_library_identity(id, library_id) VALUES(1, ?1)
             ON CONFLICT(id) DO UPDATE SET library_id=excluded.library_id",
                params![stable_library_id],
            )
            .map_err(|error| error.to_string())?;
        transaction.commit().map_err(|error| error.to_string())?;
        Ok(())
    })
    .await
    .map_err(|error| format!("保存 Zotero 缓存后台任务异常：{error}"))??;
    Ok(snapshot)
}

fn valid_zotero_key(key: &str) -> bool {
    key.len() == 8
        && key
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

fn zotero_item_uri(
    item_key: &str,
    open_pdf: bool,
    collection_key: Option<&str>,
) -> Result<String, String> {
    if !valid_zotero_key(item_key) {
        return Err("无效的 Zotero 条目 Key".to_owned());
    }
    if let Some(key) = collection_key {
        if !valid_zotero_key(key) {
            return Err("无效的 Zotero 分类 Key".to_owned());
        }
    }
    if open_pdf {
        // PDF links address attachments directly; selecting a collection is unrelated.
        Ok(format!("zotero://open-pdf/library/items/{item_key}"))
    } else if let Some(collection_key) = collection_key {
        // The Zotero collection must directly contain this item.
        Ok(format!(
            "zotero://select/library/collections/{collection_key}/items/{item_key}"
        ))
    } else {
        Ok(format!("zotero://select/library/items/{item_key}"))
    }
}

#[tauri::command]
pub fn zotero_open_item(
    item_key: String,
    open_pdf: bool,
    collection_key: Option<String>,
) -> Result<(), String> {
    let uri = zotero_item_uri(&item_key, open_pdf, collection_key.as_deref())?;
    open::that(uri)
        .map_err(|error| format!("无法通过 Zotero 协议打开，请确认 Zotero 已安装：{error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selects_item_inside_its_collection() {
        assert_eq!(
            zotero_item_uri("FIURE2TE", false, Some("6YDQ8J36")).unwrap(),
            "zotero://select/library/collections/6YDQ8J36/items/FIURE2TE"
        );
    }
    #[test]
    fn falls_back_to_library_for_unfiled_item() {
        assert_eq!(
            zotero_item_uri("VG9ZXL68", false, None).unwrap(),
            "zotero://select/library/items/VG9ZXL68"
        );
    }
    #[test]
    fn pdf_link_is_unchanged_and_collection_keys_are_validated() {
        assert_eq!(
            zotero_item_uri("FIURE2TE", true, None).unwrap(),
            "zotero://open-pdf/library/items/FIURE2TE"
        );
        assert!(zotero_item_uri("FIURE2TE", false, Some("../../xx")).is_err());
    }
    #[test]
    fn maps_parent_pdf_without_merging_into_paper() {
        let raw: Value = serde_json::json!({"data":{"key":"AABB2233","itemType":"attachment","parentItem":"ZZZZ8899","title":"PDF","contentType":"application/pdf","collections":[]}});
        let item = extract_item(&raw).unwrap();
        assert_eq!(item.parent_key.as_deref(), Some("ZZZZ8899"));
        assert_eq!(item.content_type, "application/pdf");
    }
    #[test]
    fn maps_nested_collections() {
        let raw: Value = serde_json::json!({"data":{"key":"1234ABCD","name":"Sub","parentCollection":"AAAABBBB"},"meta":{"numItems":31}});
        let folder = extract_collection(&raw).unwrap();
        assert_eq!(folder.parent_key.as_deref(), Some("AAAABBBB"));
        assert_eq!(folder.num_items, 31);
    }
}
