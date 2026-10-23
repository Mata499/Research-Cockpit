use crate::{
    db::DbPool,
    models::{
        PdfAnnotation, PdfAnnotationBatchInput, PdfAnnotationSaveInput, PdfAutoOcrInput,
        PdfAutoOcrProgress, PdfAutoOcrSummary, PdfBookmark, PdfBookmarkInput, PdfOcrIndexInput,
        PdfOcrPageLayer, PdfPageText, PdfPageTextInput, PdfReaderDocument, PdfReadingState,
        PdfReadingStateSaveInput, PdfSearchHit, PdfSearchInput, PdfSearchProgress,
    },
    services::{
        pdf_document_session::PdfDocumentSessionCache, pdf_metadata, storage,
        task_control::TaskLease, timezone,
    },
    state::AppState,
};
use lopdf::{decode_text_string, dictionary, text_string, Dictionary, Document, Object, ObjectId};
use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};
use tauri::{AppHandle, Emitter, State};
use uuid::Uuid;

const MAX_PAGE_TEXT_CHARS: usize = 120_000;
const SEARCH_BATCH_SIZE: usize = 8;
const MAX_SEARCH_RESULTS: usize = 200;
const OCR_LAYOUT_CACHE_DIRECTORY: &str = "pdf-reader-ocr-layout";
const AUTO_OCR_STATE_FILE: &str = "auto-ocr-state.json";

const PAGE_MARK_NOTE_PREFIX: &str = "page-mark-note:";

fn page_mark_note_id(bookmark_id: &str) -> String {
    format!("{PAGE_MARK_NOTE_PREFIX}{bookmark_id}")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PdfOcrPageLayerCache {
    file_size: i64,
    modified_ns: i64,
    layer: PdfOcrPageLayer,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PdfAutoOcrStateCache {
    file_size: i64,
    modified_ns: i64,
    processed_pages: i64,
    text_pages: i64,
    ocr_pages: i64,
    failed_pages: i64,
    complete: bool,
}

fn literature_path_record(
    state: &AppState,
    literature_id: &str,
) -> Result<(PathBuf, String), String> {
    let root = state.data_root();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let record: Option<(String, String)> = connection
        .query_row(
            "SELECT title,file_path FROM literature WHERE id=?1",
            params![literature_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                ))
            },
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let (title, relative_path) = record.ok_or_else(|| "文献不存在".to_string())?;
    if relative_path.trim().is_empty() {
        return Err("该文献没有关联 PDF 文件".into());
    }
    Ok((storage::resolve_relative(&root, &relative_path)?, title))
}

fn literature_path_and_title(
    state: &AppState,
    literature_id: &str,
) -> Result<(PathBuf, String), String> {
    let (path, title) = literature_path_record(state, literature_id)?;
    if !path.is_file() {
        return Err(format!("PDF 文件不存在：{}", path.display()));
    }
    Ok((path, title))
}

fn literature_pdf_path(
    connection: &rusqlite::Connection,
    root: &Path,
    literature_id: &str,
) -> Result<PathBuf, String> {
    let relative_path: Option<String> = connection
        .query_row(
            "SELECT file_path FROM literature WHERE id=?1",
            params![literature_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()
        .map_err(|error| error.to_string())?
        .flatten();
    let relative_path = relative_path
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "该文献没有关联 PDF 文件".to_string())?;
    storage::resolve_relative(root, &relative_path)
}

fn inspect_document(document: &Document) -> (i64, bool) {
    let pages = document.get_pages();
    let total_pages = pages.len() as i64;
    let sample_pages = pages.keys().copied().take(3).collect::<Vec<_>>();
    let has_text_layer = !document
        .extract_text(&sample_pages)
        .unwrap_or_default()
        .trim()
        .is_empty();
    (total_pages, has_text_layer)
}

fn map_bookmark(row: &Row<'_>) -> rusqlite::Result<PdfBookmark> {
    Ok(PdfBookmark {
        id: row.get(0)?,
        literature_id: row.get(1)?,
        page_number: row.get(2)?,
        label: row.get(3)?,
        created_at: row.get(4)?,
    })
}

fn map_annotation(row: &Row<'_>) -> rusqlite::Result<PdfAnnotation> {
    Ok(PdfAnnotation {
        id: row.get(0)?,
        literature_id: row.get(1)?,
        page_number: row.get(2)?,
        annotation_type: row.get(3)?,
        selected_text: row.get(4)?,
        content: row.get(5)?,
        color: row.get(6)?,
        position_json: row.get(7)?,
        bookmarked: row.get::<_, i64>(8)? != 0,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
    })
}

fn normalize_page_text(text: String) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .take(MAX_PAGE_TEXT_CHARS)
        .collect()
}

fn compact_snippet(text: &str, query: &str) -> Option<String> {
    let characters = text.chars().collect::<Vec<_>>();
    let query_characters = query.chars().collect::<Vec<_>>();
    if query_characters.is_empty() || characters.len() < query_characters.len() {
        return None;
    }
    let index = characters
        .windows(query_characters.len())
        .position(|window| {
            window.iter().zip(&query_characters).all(|(left, right)| {
                left == right
                    || (left.is_ascii() && right.is_ascii() && left.eq_ignore_ascii_case(right))
            })
        })?;
    let start = index.saturating_sub(80);
    let end = (index + query_characters.len() + 120).min(characters.len());
    let snippet = characters[start..end]
        .iter()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    Some(snippet)
}

#[derive(Debug, Clone)]
struct PdfCacheState {
    file_size: i64,
    modified_ns: i64,
    total_pages: i64,
    has_text_layer: bool,
    indexed_pages: i64,
    index_complete: bool,
    index_source: String,
}

fn file_signature(path: &Path) -> Result<(i64, i64), String> {
    let metadata = fs::metadata(path).map_err(|error| format!("读取 PDF 文件属性失败：{error}"))?;
    let modified_ns = metadata
        .modified()
        .ok()
        .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos().min(i64::MAX as u128) as i64)
        .unwrap_or_default();
    Ok((metadata.len().min(i64::MAX as u64) as i64, modified_ns))
}

fn refresh_annotation_only_cache_signature(
    pool: &DbPool,
    root: &Path,
    literature_id: &str,
    path: &Path,
    previous_signature: (i64, i64),
) {
    let Ok((file_size, modified_ns)) = file_signature(path) else {
        return;
    };
    if let Ok(connection) = pool.get() {
        let _ = connection.execute(
            r#"
UPDATE pdf_document_cache
SET file_size=?2,modified_ns=?3,updated_at=datetime('now')
WHERE literature_id=?1 AND file_size=?4 AND modified_ns=?5
"#,
            params![
                literature_id,
                file_size,
                modified_ns,
                previous_signature.0,
                previous_signature.1,
            ],
        );
    }

    let Ok(cache_directory) = safe_cache_component(literature_id).map(|component| {
        root.join("cache")
            .join(OCR_LAYOUT_CACHE_DIRECTORY)
            .join(component)
    }) else {
        return;
    };
    let Ok(entries) = fs::read_dir(cache_directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() || path.extension().and_then(|value| value.to_str()) != Some("json") {
            continue;
        }
        if path.file_name().and_then(|value| value.to_str()) == Some(AUTO_OCR_STATE_FILE) {
            if let Ok(mut state) = storage::read_json::<PdfAutoOcrStateCache>(&path) {
                if (state.file_size, state.modified_ns) == previous_signature {
                    state.file_size = file_size;
                    state.modified_ns = modified_ns;
                    let _ = storage::atomic_write_json(&path, &state);
                }
            }
            continue;
        }
        if let Ok(mut layer) = storage::read_json::<PdfOcrPageLayerCache>(&path) {
            if (layer.file_size, layer.modified_ns) == previous_signature {
                layer.file_size = file_size;
                layer.modified_ns = modified_ns;
                let _ = storage::atomic_write_json(&path, &layer);
            }
        }
    }
}

fn load_cache_state(pool: &DbPool, literature_id: &str) -> Result<Option<PdfCacheState>, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    connection
        .query_row(
            r#"
SELECT file_size,modified_ns,total_pages,has_text_layer,indexed_pages,index_complete,index_source
FROM pdf_document_cache
WHERE literature_id=?1
"#,
            params![literature_id],
            |row| {
                Ok(PdfCacheState {
                    file_size: row.get(0)?,
                    modified_ns: row.get(1)?,
                    total_pages: row.get(2)?,
                    has_text_layer: row.get::<_, i64>(3)? != 0,
                    indexed_pages: row.get(4)?,
                    index_complete: row.get::<_, i64>(5)? != 0,
                    index_source: row.get(6)?,
                })
            },
        )
        .optional()
        .map_err(|error| error.to_string())
}

fn replace_document_cache(
    pool: &DbPool,
    literature_id: &str,
    file_size: i64,
    modified_ns: i64,
    total_pages: i64,
    has_text_layer: bool,
) -> Result<PdfCacheState, String> {
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    transaction
        .execute(
            "DELETE FROM pdf_page_text_cache WHERE literature_id=?1",
            params![literature_id],
        )
        .map_err(|error| error.to_string())?;
    transaction
        .execute(
            r#"
INSERT INTO pdf_document_cache(
  literature_id,file_size,modified_ns,total_pages,has_text_layer,indexed_pages,index_complete,index_source,updated_at
) VALUES(?1,?2,?3,?4,?5,0,0,'none',datetime('now'))
ON CONFLICT(literature_id) DO UPDATE SET
  file_size=excluded.file_size,
  modified_ns=excluded.modified_ns,
  total_pages=excluded.total_pages,
  has_text_layer=excluded.has_text_layer,
  indexed_pages=0,
  index_complete=0,
  index_source='none',
  updated_at=datetime('now')
"#,
            params![
                literature_id,
                file_size,
                modified_ns,
                total_pages,
                if has_text_layer { 1 } else { 0 },
            ],
        )
        .map_err(|error| error.to_string())?;
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(PdfCacheState {
        file_size,
        modified_ns,
        total_pages,
        has_text_layer,
        indexed_pages: 0,
        index_complete: false,
        index_source: "none".into(),
    })
}

fn ensure_document_cache(
    pool: &DbPool,
    documents: &PdfDocumentSessionCache,
    literature_id: &str,
    path: &Path,
) -> Result<(PdfCacheState, bool), String> {
    let (file_size, modified_ns) = file_signature(path)?;
    if let Some(cache) = load_cache_state(pool, literature_id)? {
        if cache.file_size == file_size && cache.modified_ns == modified_ns {
            return Ok((cache, true));
        }
    }
    let (total_pages, has_text_layer) = match documents.open(path) {
        Ok((document, _)) => inspect_document(document.as_ref()),
        Err(native_error) => {
            pdf_metadata::inspect_pdf_with_poppler(path).map_err(|fallback_error| {
                format!("{native_error}；阅读器兼容解析也失败：{fallback_error}")
            })?
        }
    };
    Ok((
        replace_document_cache(
            pool,
            literature_id,
            file_size,
            modified_ns,
            total_pages,
            has_text_layer,
        )?,
        false,
    ))
}

fn persisted_page_text_source(source: &str) -> &'static str {
    if source == "ocr" {
        "ocr"
    } else {
        "text"
    }
}

fn store_page_text_batch(
    pool: &DbPool,
    literature_id: &str,
    pages: &[(i64, &str, String)],
    total_pages: i64,
    complete: bool,
    index_source: &str,
) -> Result<(), String> {
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    {
        let mut statement = transaction
            .prepare(
                r#"
INSERT INTO pdf_page_text_cache(
  literature_id,page_number,source,content,content_length,updated_at
) VALUES(?1,?2,?3,?4,?5,datetime('now'))
ON CONFLICT(literature_id,page_number) DO UPDATE SET
  source=excluded.source,
  content=excluded.content,
  content_length=excluded.content_length,
  updated_at=datetime('now')
"#,
            )
            .map_err(|error| error.to_string())?;
        for (page_number, source, content) in pages {
            statement
                .execute(params![
                    literature_id,
                    page_number,
                    persisted_page_text_source(source),
                    content,
                    content.chars().count().min(i64::MAX as usize) as i64,
                ])
                .map_err(|error| error.to_string())?;
        }
    }
    let indexed_pages: i64 = transaction
        .query_row(
            "SELECT COUNT(*) FROM pdf_page_text_cache WHERE literature_id=?1",
            params![literature_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    let resolved_index_source: String = transaction
        .query_row(
            r#"
SELECT CASE
  WHEN EXISTS(SELECT 1 FROM pdf_page_text_cache WHERE literature_id=?1 AND source='ocr') THEN 'ocr'
  WHEN EXISTS(SELECT 1 FROM pdf_page_text_cache WHERE literature_id=?1) THEN 'text'
  ELSE ?2
END
"#,
            params![literature_id, persisted_page_text_source(index_source)],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    transaction
        .execute(
            r#"
UPDATE pdf_document_cache
SET indexed_pages=?2,
    index_complete=?3,
    total_pages=?4,
    index_source=?5,
    updated_at=datetime('now')
WHERE literature_id=?1
"#,
            params![
                literature_id,
                indexed_pages,
                if complete && indexed_pages >= total_pages {
                    1
                } else {
                    0
                },
                total_pages,
                resolved_index_source,
            ],
        )
        .map_err(|error| error.to_string())?;
    transaction.commit().map_err(|error| error.to_string())
}

fn cached_pages_in_range(
    pool: &DbPool,
    literature_id: &str,
    start_page: i64,
    end_page: i64,
) -> Result<HashMap<i64, String>, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            r#"
SELECT page_number,content
FROM pdf_page_text_cache
WHERE literature_id=?1 AND page_number BETWEEN ?2 AND ?3
"#,
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map(params![literature_id, start_page, end_page], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<HashMap<_, _>, _>>()
        .map_err(|error| error.to_string())
}

fn cached_pages_with_source(
    pool: &DbPool,
    literature_id: &str,
) -> Result<HashMap<i64, (String, String)>, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            r#"
SELECT page_number,source,content
FROM pdf_page_text_cache
WHERE literature_id=?1
ORDER BY page_number
"#,
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map(params![literature_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                (row.get::<_, String>(1)?, row.get::<_, String>(2)?),
            ))
        })
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<HashMap<_, _>, _>>()
        .map_err(|error| error.to_string())
}

fn cached_pages_for_source(
    pool: &DbPool,
    literature_id: &str,
    source: &str,
) -> Result<HashSet<i64>, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            r#"
SELECT page_number
FROM pdf_page_text_cache
WHERE literature_id=?1 AND source=?2
ORDER BY page_number
"#,
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map(params![literature_id, source], |row| row.get::<_, i64>(0))
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<HashSet<_>, _>>()
        .map_err(|error| error.to_string())
}

fn cached_page_text(
    pool: &DbPool,
    literature_id: &str,
    page_number: i64,
) -> Result<Option<(String, String)>, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    connection
        .query_row(
            r#"
SELECT source,content
FROM pdf_page_text_cache
WHERE literature_id=?1 AND page_number=?2
"#,
            params![literature_id, page_number],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|error| error.to_string())
}

fn search_cached_text(
    pool: &DbPool,
    literature_id: &str,
    query: &str,
    limit: usize,
) -> Result<Vec<PdfSearchHit>, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            r#"
SELECT page_number,content
FROM pdf_page_text_cache
WHERE literature_id=?1 AND instr(lower(content),lower(?2)) > 0
ORDER BY page_number
LIMIT ?3
"#,
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map(params![literature_id, query, limit as i64], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|error| error.to_string())?;
    let mut hits = Vec::new();
    for row in rows {
        let (page_number, text) = row.map_err(|error| error.to_string())?;
        if let Some(snippet) = compact_snippet(&text, query) {
            hits.push(PdfSearchHit {
                page_number,
                snippet,
            });
        }
    }
    Ok(hits)
}

fn safe_cache_component(value: &str) -> Result<&str, String> {
    if value.is_empty()
        || !value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
    {
        return Err("PDF OCR 缓存标识无效".into());
    }
    Ok(value)
}

fn ocr_page_layer_path(
    root: &Path,
    literature_id: &str,
    page_number: i64,
) -> Result<PathBuf, String> {
    if page_number < 1 {
        return Err("OCR 页码无效".into());
    }
    let literature_id = safe_cache_component(literature_id)?;
    Ok(root
        .join("cache")
        .join(OCR_LAYOUT_CACHE_DIRECTORY)
        .join(literature_id)
        .join(format!("page-{page_number:06}.json")))
}

fn save_ocr_page_layer(
    root: &Path,
    cache: &PdfCacheState,
    layer: PdfOcrPageLayer,
) -> Result<(), String> {
    let path = ocr_page_layer_path(root, &layer.literature_id, layer.page_number)?;
    storage::atomic_write_json(
        &path,
        &PdfOcrPageLayerCache {
            file_size: cache.file_size,
            modified_ns: cache.modified_ns,
            layer,
        },
    )
}

fn load_ocr_page_layer(
    root: &Path,
    cache: &PdfCacheState,
    literature_id: &str,
    page_number: i64,
) -> Result<Option<PdfOcrPageLayer>, String> {
    let path = ocr_page_layer_path(root, literature_id, page_number)?;
    if !path.is_file() {
        return Ok(None);
    }
    let stored = match storage::read_json::<PdfOcrPageLayerCache>(&path) {
        Ok(stored) => stored,
        Err(error) => {
            let _ = storage::remove_path(&path);
            return Err(format!("读取 OCR 坐标缓存失败：{error}"));
        }
    };
    if stored.file_size != cache.file_size || stored.modified_ns != cache.modified_ns {
        let _ = storage::remove_path(&path);
        return Ok(None);
    }
    Ok(Some(stored.layer))
}

fn has_ocr_page_layer(
    root: &Path,
    cache: &PdfCacheState,
    literature_id: &str,
    page_number: i64,
) -> bool {
    load_ocr_page_layer(root, cache, literature_id, page_number)
        .ok()
        .flatten()
        .is_some()
}

fn auto_ocr_state_path(root: &Path, literature_id: &str) -> Result<PathBuf, String> {
    let literature_id = safe_cache_component(literature_id)?;
    Ok(root
        .join("cache")
        .join(OCR_LAYOUT_CACHE_DIRECTORY)
        .join(literature_id)
        .join(AUTO_OCR_STATE_FILE))
}

fn load_auto_ocr_state(
    root: &Path,
    cache: &PdfCacheState,
    literature_id: &str,
) -> Result<Option<PdfAutoOcrStateCache>, String> {
    let path = auto_ocr_state_path(root, literature_id)?;
    if !path.is_file() {
        return Ok(None);
    }
    let stored = match storage::read_json::<PdfAutoOcrStateCache>(&path) {
        Ok(stored) => stored,
        Err(_) => {
            let _ = storage::remove_path(&path);
            return Ok(None);
        }
    };
    if stored.file_size != cache.file_size || stored.modified_ns != cache.modified_ns {
        let _ = storage::remove_path(&path);
        return Ok(None);
    }
    Ok(Some(stored))
}

fn save_auto_ocr_state(
    root: &Path,
    literature_id: &str,
    state: &PdfAutoOcrStateCache,
) -> Result<(), String> {
    storage::atomic_write_json(&auto_ocr_state_path(root, literature_id)?, state)
}

fn page_text_is_reliable(text: &str) -> bool {
    let mut meaningful = 0_usize;
    let mut visible = 0_usize;
    let mut replacement = 0_usize;
    for character in text.chars() {
        if character == '\u{fffd}' {
            replacement += 1;
        }
        if !character.is_whitespace() && !character.is_control() {
            visible += 1;
        }
        if character.is_alphanumeric() {
            meaningful += 1;
        }
    }
    meaningful >= 32
        && visible >= 36
        && meaningful.saturating_mul(2) >= visible
        && replacement.saturating_mul(20) <= visible.max(1)
}

fn auto_ocr_page_order(total_pages: i64, priority_page: Option<i64>) -> Vec<i64> {
    if total_pages <= 0 {
        return Vec::new();
    }
    let priority = priority_page.unwrap_or(1).clamp(1, total_pages);
    let mut pages = Vec::with_capacity(total_pages as usize);
    let mut seen = HashSet::new();
    for page in [
        priority,
        priority.saturating_sub(1),
        priority.saturating_add(1),
    ] {
        if (1..=total_pages).contains(&page) && seen.insert(page) {
            pages.push(page);
        }
    }
    for page in 1..=total_pages {
        if seen.insert(page) {
            pages.push(page);
        }
    }
    pages
}

#[allow(clippy::too_many_arguments)]
fn emit_auto_ocr_progress(
    app: &AppHandle,
    lease: &TaskLease,
    status: &str,
    processed_pages: i64,
    total_pages: i64,
    page_number: i64,
    page_source: &str,
    text_pages: i64,
    ocr_pages: i64,
    failed_pages: i64,
    message: impl Into<String>,
) {
    let _ = app.emit(
        "pdf-auto-ocr-progress",
        PdfAutoOcrProgress {
            task_id: lease.id().to_string(),
            status: status.to_string(),
            processed_pages,
            total_pages,
            page_number,
            page_source: page_source.to_string(),
            text_pages,
            ocr_pages,
            failed_pages,
            message: message.into(),
        },
    );
}

fn emit_pdf_progress(
    app: &AppHandle,
    lease: &TaskLease,
    status: &str,
    current_page: i64,
    total_pages: i64,
    message: impl Into<String>,
    hits: Vec<PdfSearchHit>,
) {
    let _ = app.emit(
        "pdf-search-progress",
        PdfSearchProgress {
            task_id: lease.id().to_string(),
            status: status.to_string(),
            current_page,
            total_pages,
            message: message.into(),
            hits,
        },
    );
}

#[tauri::command]
pub async fn pdf_reader_prepare(
    state: State<'_, AppState>,
    literature_id: String,
) -> Result<PdfReaderDocument, String> {
    let (path, title) = literature_path_and_title(&state, &literature_id)?;
    let file_name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("document.pdf")
        .to_string();
    let pool = state.pool();
    let inspect_pool = pool.clone();
    let inspect_documents = state.pdf_documents();
    let inspect_path = path.clone();
    let inspect_literature_id = literature_id.clone();
    let (cache, cache_hit) = tauri::async_runtime::spawn_blocking(move || {
        ensure_document_cache(
            &inspect_pool,
            &inspect_documents,
            &inspect_literature_id,
            &inspect_path,
        )
    })
    .await
    .map_err(|error| error.to_string())??;

    let connection = pool.get().map_err(|error| error.to_string())?;
    connection
        .execute(
            r#"
INSERT INTO literature_reading_states(
  literature_id,current_page,total_pages,zoom,view_mode,fit_mode,rotation,
  scroll_offset,read_status,last_opened_at,updated_at
) VALUES(?1,1,?2,1.0,'continuous','width',0,0,'reading',datetime('now'),datetime('now'))
ON CONFLICT(literature_id) DO UPDATE SET
  total_pages=excluded.total_pages,
  read_status=CASE WHEN literature_reading_states.read_status='read' THEN 'read' ELSE 'reading' END,
  last_opened_at=datetime('now'),updated_at=datetime('now')
"#,
            params![literature_id, cache.total_pages],
        )
        .map_err(|error| error.to_string())?;

    Ok(PdfReaderDocument {
        literature_id,
        title,
        absolute_path: path.to_string_lossy().to_string(),
        file_name,
        total_pages: cache.total_pages,
        has_text_layer: cache.has_text_layer,
        indexed_pages: cache.indexed_pages,
        index_complete: cache.index_complete
            && (cache.has_text_layer || cache.index_source == "ocr"),
        index_source: cache.index_source,
        ocr_ready: pdf_metadata::pdf_tool_status().ocr_ready,
        cache_hit,
    })
}

#[tauri::command]
pub fn pdf_reader_release(state: State<'_, AppState>, literature_id: String) -> bool {
    literature_path_record(&state, &literature_id)
        .map(|(path, _)| state.pdf_documents().release(&path))
        .unwrap_or(false)
}

#[tauri::command]
pub fn pdf_reading_state_get(
    state: State<'_, AppState>,
    literature_id: String,
) -> Result<PdfReadingState, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    connection
        .query_row(
            r#"
SELECT literature_id,current_page,total_pages,zoom,view_mode,fit_mode,rotation,
       scroll_offset,read_status,last_opened_at
FROM literature_reading_states
WHERE literature_id=?1
"#,
            params![literature_id],
            |row| {
                Ok(PdfReadingState {
                    literature_id: row.get(0)?,
                    current_page: row.get(1)?,
                    total_pages: row.get(2)?,
                    zoom: row.get(3)?,
                    view_mode: row.get(4)?,
                    fit_mode: row.get(5)?,
                    rotation: row.get(6)?,
                    scroll_offset: row.get(7)?,
                    read_status: row.get(8)?,
                    last_opened_at: row.get(9)?,
                })
            },
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "尚无阅读记录".to_string())
}

#[tauri::command]
pub fn pdf_reading_state_save(
    state: State<'_, AppState>,
    input: PdfReadingStateSaveInput,
) -> Result<(), String> {
    if input.current_page < 1 || input.total_pages < 0 {
        return Err("PDF 页码状态无效".into());
    }
    if !(0.25..=5.0).contains(&input.zoom) {
        return Err("PDF 缩放比例无效".into());
    }
    if !matches!(input.view_mode.as_str(), "continuous" | "single") {
        return Err("PDF 阅读模式无效".into());
    }
    if !matches!(input.fit_mode.as_str(), "width" | "page" | "custom") {
        return Err("PDF 适配模式无效".into());
    }
    if !matches!(input.rotation, 0 | 90 | 180 | 270) {
        return Err("PDF 旋转角度无效".into());
    }
    let read_status = if input.total_pages > 0 && input.current_page >= input.total_pages {
        "read"
    } else {
        "reading"
    };
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    connection
        .execute(
            r#"
INSERT INTO literature_reading_states(
  literature_id,current_page,total_pages,zoom,view_mode,fit_mode,rotation,
  scroll_offset,read_status,last_opened_at,updated_at
) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,datetime('now'),datetime('now'))
ON CONFLICT(literature_id) DO UPDATE SET
  current_page=excluded.current_page,total_pages=excluded.total_pages,zoom=excluded.zoom,
  view_mode=excluded.view_mode,fit_mode=excluded.fit_mode,rotation=excluded.rotation,
  scroll_offset=excluded.scroll_offset,read_status=excluded.read_status,
  last_opened_at=datetime('now'),updated_at=datetime('now')
"#,
            params![
                input.literature_id,
                input.current_page,
                input.total_pages,
                input.zoom,
                input.view_mode,
                input.fit_mode,
                input.rotation,
                input.scroll_offset,
                read_status,
            ],
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn pdf_bookmarks_list(
    state: State<'_, AppState>,
    literature_id: String,
) -> Result<Vec<PdfBookmark>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            "SELECT id,literature_id,page_number,label,created_at FROM literature_bookmarks WHERE literature_id=?1 ORDER BY page_number",
        )
        .map_err(|error| error.to_string())?;
    let bookmarks = statement
        .query_map(params![literature_id], map_bookmark)
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    Ok(bookmarks)
}

#[tauri::command]
pub fn pdf_bookmark_toggle(
    state: State<'_, AppState>,
    input: PdfBookmarkInput,
) -> Result<bool, String> {
    if input.page_number < 1 {
        return Err("书签页码无效".into());
    }
    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    let existing: Option<String> = transaction
        .query_row(
            "SELECT id FROM literature_bookmarks WHERE literature_id=?1 AND page_number=?2",
            params![&input.literature_id, input.page_number],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    if let Some(id) = existing {
        transaction
            .execute(
                "DELETE FROM literature_annotations WHERE id=?1",
                params![page_mark_note_id(&id)],
            )
            .map_err(|error| error.to_string())?;
        transaction
            .execute("DELETE FROM literature_bookmarks WHERE id=?1", params![id])
            .map_err(|error| error.to_string())?;
        transaction.commit().map_err(|error| error.to_string())?;
        Ok(false)
    } else {
        let label = input
            .label
            .unwrap_or_default()
            .chars()
            .take(160)
            .collect::<String>();
        transaction
            .execute(
                "INSERT INTO literature_bookmarks(id,literature_id,page_number,label) VALUES(?1,?2,?3,?4)",
                params![
                    Uuid::new_v4().to_string(),
                    input.literature_id,
                    input.page_number,
                    label,
                ],
            )
            .map_err(|error| error.to_string())?;
        transaction.commit().map_err(|error| error.to_string())?;
        Ok(true)
    }
}

#[tauri::command]
pub fn pdf_bookmark_set(
    state: State<'_, AppState>,
    input: PdfBookmarkInput,
) -> Result<String, String> {
    if input.page_number < 1 {
        return Err("书签页码无效".into());
    }
    let label = input
        .label
        .unwrap_or_default()
        .trim()
        .chars()
        .take(160)
        .collect::<String>();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let existing: Option<String> = connection
        .query_row(
            "SELECT id FROM literature_bookmarks WHERE literature_id=?1 AND page_number=?2",
            params![input.literature_id, input.page_number],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let id = existing.unwrap_or_else(|| Uuid::new_v4().to_string());
    connection
        .execute(
            r#"
INSERT INTO literature_bookmarks(id,literature_id,page_number,label)
VALUES(?1,?2,?3,?4)
ON CONFLICT(literature_id,page_number) DO UPDATE SET label=excluded.label
"#,
            params![id, input.literature_id, input.page_number, label],
        )
        .map_err(|error| error.to_string())?;
    Ok(id)
}

#[tauri::command]
pub async fn pdf_page_text_get(
    state: State<'_, AppState>,
    input: PdfPageTextInput,
) -> Result<PdfPageText, String> {
    if input.page_number < 1 {
        return Err("PDF 页码无效".into());
    }
    let (path, _) = literature_path_and_title(&state, &input.literature_id)?;
    let pool = state.pool();
    let literature_id = input.literature_id;
    let page_number = input.page_number;
    let worker_pool = pool.clone();
    let worker_documents = state.pdf_documents();
    tauri::async_runtime::spawn_blocking(move || {
        let (cache, _) =
            ensure_document_cache(&worker_pool, &worker_documents, &literature_id, &path)?;
        if page_number > cache.total_pages {
            return Err(format!(
                "PDF 只有 {} 页，无法读取第 {page_number} 页",
                cache.total_pages
            ));
        }
        if let Some((source, content)) =
            cached_page_text(&worker_pool, &literature_id, page_number)?
        {
            return Ok(PdfPageText {
                literature_id,
                page_number,
                content,
                source,
            });
        }
        if !cache.has_text_layer {
            return Ok(PdfPageText {
                literature_id,
                page_number,
                content: String::new(),
                source: "none".into(),
            });
        }

        let start_page = page_number.saturating_sub(1).max(1);
        let end_page = page_number.saturating_add(1).min(cache.total_pages);
        let mut cached = cached_pages_in_range(&worker_pool, &literature_id, start_page, end_page)?;
        let mut new_pages = Vec::<(i64, &str, String)>::new();
        let mut current_content = String::new();
        let text_source = match worker_documents.open(&path) {
            Ok((document, _)) => {
                let pdf_page_numbers = document.get_pages().keys().copied().collect::<Vec<_>>();
                for ordinal in start_page..=end_page {
                    let content = match cached.remove(&ordinal) {
                        Some(content) => content,
                        None => {
                            let pdf_page_number = pdf_page_numbers
                                .get(ordinal.saturating_sub(1) as usize)
                                .copied()
                                .ok_or_else(|| format!("无法定位 PDF 第 {ordinal} 页"))?;
                            let content = normalize_page_text(
                                document
                                    .extract_text(&[pdf_page_number])
                                    .unwrap_or_default(),
                            );
                            new_pages.push((ordinal, "text", content.clone()));
                            content
                        }
                    };
                    if ordinal == page_number {
                        current_content = content;
                    }
                }
                "text"
            }
            Err(native_error) => {
                let poppler_pages =
                    pdf_metadata::extract_pdf_page_texts_with_poppler(&path, start_page, end_page)
                        .map_err(|fallback_error| {
                            format!("{native_error}；读取兼容文字层也失败：{fallback_error}")
                        })?
                        .into_iter()
                        .collect::<HashMap<_, _>>();
                for ordinal in start_page..=end_page {
                    let content = match cached.remove(&ordinal) {
                        Some(content) => content,
                        None => {
                            let content = poppler_pages.get(&ordinal).cloned().unwrap_or_default();
                            new_pages.push((ordinal, "poppler", content.clone()));
                            content
                        }
                    };
                    if ordinal == page_number {
                        current_content = content;
                    }
                }
                "poppler"
            }
        };
        if !new_pages.is_empty() {
            store_page_text_batch(
                &worker_pool,
                &literature_id,
                &new_pages,
                cache.total_pages,
                false,
                text_source,
            )?;
        }
        Ok(PdfPageText {
            literature_id,
            page_number,
            content: current_content,
            source: text_source.into(),
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn pdf_ocr_page_layer_get(
    state: State<'_, AppState>,
    input: PdfPageTextInput,
) -> Result<Option<PdfOcrPageLayer>, String> {
    if input.page_number < 1 {
        return Err("PDF 页码无效".into());
    }
    let (path, _) = literature_path_and_title(&state, &input.literature_id)?;
    let root = state.data_root();
    let pool = state.pool();
    let worker_pool = pool.clone();
    let worker_documents = state.pdf_documents();
    let literature_id = input.literature_id;
    let page_number = input.page_number;
    tauri::async_runtime::spawn_blocking(move || {
        let (cache, _) =
            ensure_document_cache(&worker_pool, &worker_documents, &literature_id, &path)?;
        if page_number > cache.total_pages {
            return Err(format!(
                "PDF 只有 {} 页，无法读取第 {page_number} 页 OCR 坐标",
                cache.total_pages
            ));
        }
        load_ocr_page_layer(&root, &cache, &literature_id, page_number)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub fn pdf_annotations_list(
    state: State<'_, AppState>,
    literature_id: String,
) -> Result<Vec<PdfAnnotation>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            r#"
SELECT id,literature_id,page_number,annotation_type,selected_text,content,color,
       position_json,bookmarked,created_at,updated_at
FROM literature_annotations
WHERE literature_id=?1
ORDER BY page_number,created_at
"#,
        )
        .map_err(|error| error.to_string())?;
    let annotations = statement
        .query_map(params![literature_id], map_annotation)
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    Ok(annotations)
}

#[tauri::command]
pub fn pdf_annotation_save(
    state: State<'_, AppState>,
    input: PdfAnnotationSaveInput,
) -> Result<String, String> {
    let PdfAnnotationSaveInput {
        id,
        literature_id,
        page_number,
        annotation_type,
        selected_text,
        content,
        color,
        position_json,
        bookmark_state,
        bookmark_id,
    } = input;
    if page_number < 1 {
        return Err("批注页码无效".into());
    }
    if !matches!(annotation_type.as_str(), "note" | "quote" | "highlight") {
        return Err("批注类型无效".into());
    }
    let selected_text = selected_text
        .trim()
        .chars()
        .take(20_000)
        .collect::<String>();
    let content = content.trim().chars().take(20_000).collect::<String>();
    if selected_text.is_empty() && content.is_empty() {
        return Err("批注内容不能为空".into());
    }
    let color = match color.as_deref().unwrap_or("yellow") {
        "yellow" | "green" | "blue" | "pink" => color.unwrap_or_else(|| "yellow".into()),
        _ => "yellow".into(),
    };
    let position_json = position_json.unwrap_or_else(|| "{}".into());
    serde_json::from_str::<serde_json::Value>(&position_json)
        .map_err(|_| "批注位置数据格式无效".to_string())?;

    let id = id.unwrap_or_else(|| Uuid::new_v4().to_string());
    let requested_bookmark_id = bookmark_id
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let pool = state.pool();
    let root = state.data_root();
    let documents = state.pdf_documents();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let previous_annotation_type: Option<String> = connection
        .query_row(
            "SELECT annotation_type FROM literature_annotations WHERE id=?1 AND literature_id=?2",
            params![&id, &literature_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let writes_pdf =
        annotation_type == "highlight" || previous_annotation_type.as_deref() == Some("highlight");
    let source = if writes_pdf {
        Some(literature_pdf_path(&connection, &root, &literature_id)?)
    } else {
        None
    };
    let embedded_annotation = (annotation_type == "highlight").then(|| PdfAnnotation {
        id: id.clone(),
        literature_id: literature_id.clone(),
        page_number,
        annotation_type: annotation_type.clone(),
        selected_text: selected_text.clone(),
        content: content.clone(),
        color: color.clone(),
        position_json: position_json.clone(),
        bookmarked: bookmark_state.unwrap_or_default(),
        created_at: String::new(),
        updated_at: String::new(),
    });
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    transaction
        .execute(
            r#"
INSERT INTO literature_annotations(
  id,literature_id,page_number,annotation_type,selected_text,content,color,position_json,bookmarked
) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,COALESCE(?9,0))
ON CONFLICT(id) DO UPDATE SET
  page_number=excluded.page_number,annotation_type=excluded.annotation_type,
  selected_text=excluded.selected_text,content=excluded.content,color=excluded.color,
  position_json=excluded.position_json,
  bookmarked=COALESCE(?9,literature_annotations.bookmarked),updated_at=datetime('now')
"#,
            params![
                &id,
                &literature_id,
                page_number,
                &annotation_type,
                &selected_text,
                &content,
                &color,
                &position_json,
                bookmark_state.map(|value| if value { 1_i64 } else { 0_i64 }),
            ],
        )
        .map_err(|error| error.to_string())?;

    if let (Some(_), Some(bookmark_id)) = (bookmark_state, requested_bookmark_id) {
        transaction
            .execute(
                "DELETE FROM literature_annotations WHERE id=?1",
                params![page_mark_note_id(&bookmark_id)],
            )
            .map_err(|error| error.to_string())?;
        transaction
            .execute(
                "DELETE FROM literature_bookmarks WHERE id=?1 AND literature_id=?2",
                params![bookmark_id, &literature_id],
            )
            .map_err(|error| error.to_string())?;
    }

    let applied_rewrite = if let Some(source) = source.as_deref() {
        let upserts = embedded_annotation.as_slice();
        let staged = stage_pdf_annotation_rewrite(source, upserts, std::slice::from_ref(&id))?;
        Some(staged.apply(documents.as_ref())?)
    } else {
        None
    };
    if let Err(error) = transaction.commit() {
        if let Some(applied) = applied_rewrite {
            return match applied.rollback(documents.as_ref()) {
                Ok(()) => Err(format!("保存批注记录失败，原始 PDF 已恢复：{error}")),
                Err(rollback_error) => Err(format!(
                    "保存批注记录失败，且 PDF 自动恢复失败：{error}；{rollback_error}"
                )),
            };
        }
        return Err(error.to_string());
    }
    if let (Some(applied), Some(source)) = (applied_rewrite, source.as_deref()) {
        let previous_signature = applied.original_signature;
        applied.finish();
        refresh_annotation_only_cache_signature(
            &pool,
            &root,
            &literature_id,
            source,
            previous_signature,
        );
    }
    Ok(id)
}

#[tauri::command]
pub fn pdf_annotation_delete(
    state: State<'_, AppState>,
    id: String,
    bookmark_id: Option<String>,
) -> Result<(), String> {
    let pool = state.pool();
    let root = state.data_root();
    let documents = state.pdf_documents();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    let annotation_record: Option<(String, String)> = transaction
        .query_row(
            "SELECT literature_id,annotation_type FROM literature_annotations WHERE id=?1",
            params![&id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let (literature_id, annotation_type) =
        annotation_record.ok_or_else(|| "批注不存在".to_string())?;
    let source = if annotation_type == "highlight" {
        Some(literature_pdf_path(&transaction, &root, &literature_id)?)
    } else {
        None
    };

    if let Some(bookmark_id) = bookmark_id
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    {
        transaction
            .execute(
                "DELETE FROM literature_annotations WHERE id=?1",
                params![page_mark_note_id(&bookmark_id)],
            )
            .map_err(|error| error.to_string())?;
        transaction
            .execute(
                "DELETE FROM literature_bookmarks WHERE id=?1 AND literature_id=?2",
                params![bookmark_id, &literature_id],
            )
            .map_err(|error| error.to_string())?;
    }

    let changed = transaction
        .execute(
            "DELETE FROM literature_annotations WHERE id=?1 AND literature_id=?2",
            params![id, literature_id],
        )
        .map_err(|error| error.to_string())?;
    if changed != 1 {
        return Err("批注不存在".into());
    }
    let applied_rewrite = if let Some(source) = source.as_deref() {
        let staged = stage_pdf_annotation_rewrite(source, &[], std::slice::from_ref(&id))?;
        Some(staged.apply(documents.as_ref())?)
    } else {
        None
    };
    if let Err(error) = transaction.commit() {
        if let Some(applied) = applied_rewrite {
            return match applied.rollback(documents.as_ref()) {
                Ok(()) => Err(format!("删除批注记录失败，原始 PDF 已恢复：{error}")),
                Err(rollback_error) => Err(format!(
                    "删除批注记录失败，且 PDF 自动恢复失败：{error}；{rollback_error}"
                )),
            };
        }
        return Err(error.to_string());
    }
    if let (Some(applied), Some(source)) = (applied_rewrite, source.as_deref()) {
        let previous_signature = applied.original_signature;
        applied.finish();
        refresh_annotation_only_cache_signature(
            &pool,
            &root,
            &literature_id,
            source,
            previous_signature,
        );
    }
    Ok(())
}

fn normalized_annotation_ids(input: &PdfAnnotationBatchInput) -> Result<Vec<String>, String> {
    let mut seen = HashSet::new();
    let ids = input
        .annotation_ids
        .iter()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .filter(|value| seen.insert((*value).to_string()))
        .map(str::to_string)
        .take(501)
        .collect::<Vec<_>>();
    if ids.is_empty() {
        return Err("请至少选择一条 PDF 批注".into());
    }
    if ids.len() > 500 {
        return Err("单次最多处理 500 条 PDF 批注".into());
    }
    Ok(ids)
}

fn normalized_bookmark_ids(input: &PdfAnnotationBatchInput) -> Result<Vec<String>, String> {
    let mut seen = HashSet::new();
    let ids = input
        .bookmark_ids
        .iter()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .filter(|value| seen.insert((*value).to_string()))
        .map(str::to_string)
        .take(501)
        .collect::<Vec<_>>();
    if ids.len() > 500 {
        return Err("单次最多处理 500 个关联书签".into());
    }
    Ok(ids)
}

fn selected_annotations(
    connection: &rusqlite::Connection,
    literature_id: &str,
    ids: &[String],
) -> Result<Vec<PdfAnnotation>, String> {
    let selected = ids.iter().map(String::as_str).collect::<HashSet<_>>();
    let mut statement = connection
        .prepare(
            r#"
SELECT id,literature_id,page_number,annotation_type,selected_text,content,color,
       position_json,bookmarked,created_at,updated_at
FROM literature_annotations
WHERE literature_id=?1
ORDER BY page_number,created_at,id
"#,
        )
        .map_err(|error| error.to_string())?;
    let annotations = statement
        .query_map(params![literature_id], map_annotation)
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?
        .into_iter()
        .filter(|annotation| selected.contains(annotation.id.as_str()))
        .collect::<Vec<_>>();
    if annotations.len() != ids.len() {
        return Err("部分批注不存在、已删除或不属于当前文献，请刷新后重试".into());
    }
    Ok(annotations)
}

fn annotation_type_label(annotation_type: &str) -> &'static str {
    match annotation_type {
        "highlight" => "重点",
        "quote" => "摘录",
        _ => "笔记",
    }
}

fn annotations_markdown(title: &str, annotations: &[PdfAnnotation]) -> String {
    let mut output = String::new();
    output.push_str("# PDF 阅读批注\n\n");
    output.push_str(&format!("- 文献：{}\n", title.trim()));
    output.push_str(&format!("- 导出时间：{}\n", timezone::rfc3339()));
    output.push_str(&format!("- 批注数量：{}\n\n", annotations.len()));
    for annotation in annotations {
        output.push_str(&format!(
            "## 第 {} 页 · {}\n\n",
            annotation.page_number,
            annotation_type_label(&annotation.annotation_type)
        ));
        if !annotation.selected_text.trim().is_empty() {
            for line in annotation.selected_text.lines() {
                output.push_str("> ");
                output.push_str(line.trim_end());
                output.push('\n');
            }
            output.push('\n');
        }
        if !annotation.content.trim().is_empty() {
            output.push_str(annotation.content.trim());
            output.push_str("\n\n");
        }
        output.push_str(&format!("`批注 ID: {}`\n\n", annotation.id));
    }
    output
}

fn safe_export_stem(value: &str) -> String {
    let mut result = value
        .chars()
        .map(|character| match character {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            character if character.is_control() => '_',
            character => character,
        })
        .take(80)
        .collect::<String>();
    result = result.trim().trim_end_matches([' ', '.']).to_string();
    if result.is_empty() {
        "pdf-annotations".into()
    } else {
        result
    }
}

fn write_text_atomic(path: &Path, content: &str) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "批注导出路径缺少父目录".to_string())?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let temporary = parent.join(format!(
        ".{}.writing-{}",
        path.file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("pdf-annotations.md"),
        Uuid::new_v4()
    ));
    let result = (|| -> Result<(), String> {
        let mut file = fs::File::create(&temporary).map_err(|error| error.to_string())?;
        file.write_all(content.as_bytes())
            .map_err(|error| error.to_string())?;
        file.flush().map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
        fs::rename(&temporary, path).map_err(|error| error.to_string())?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredHighlightGeometry {
    source: String,
    page_number: i64,
    rects: Vec<StoredHighlightRect>,
}

#[derive(Debug, Clone, Deserialize)]
struct StoredHighlightRect {
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
}

fn highlight_geometry(annotation: &PdfAnnotation) -> Result<StoredHighlightGeometry, String> {
    if annotation.annotation_type != "highlight" {
        return Err("只有带页面坐标的高亮可以写入 PDF 副本".into());
    }
    let geometry = serde_json::from_str::<StoredHighlightGeometry>(&annotation.position_json)
        .map_err(|_| format!("第 {} 页高亮缺少可导出的坐标", annotation.page_number))?;
    if !matches!(
        geometry.source.as_str(),
        "pdf-text-layer-v1" | "ocr-word-layer-v1" | "pdf-text-layer-v2" | "ocr-word-layer-v2"
    ) || geometry.page_number != annotation.page_number
        || geometry.rects.is_empty()
        || geometry.rects.len() > 256
        || geometry.rects.iter().any(|rect| {
            ![rect.x1, rect.y1, rect.x2, rect.y2]
                .iter()
                .all(|value| value.is_finite())
        })
    {
        return Err(format!(
            "第 {} 页高亮坐标无效，无法写入 PDF 副本",
            annotation.page_number
        ));
    }
    Ok(geometry)
}

fn color_components(color: &str) -> [f32; 3] {
    match color {
        "green" => [0.35, 0.82, 0.42],
        "blue" => [0.30, 0.62, 0.92],
        "pink" => [0.94, 0.42, 0.66],
        _ => [1.0, 0.84, 0.16],
    }
}

fn number(value: f64) -> Object {
    Object::Real(value as f32)
}

fn highlight_annotation_dictionary(
    annotation: &PdfAnnotation,
    geometry: &StoredHighlightGeometry,
    page_id: ObjectId,
) -> Dictionary {
    let mut left = f64::INFINITY;
    let mut bottom = f64::INFINITY;
    let mut right = f64::NEG_INFINITY;
    let mut top = f64::NEG_INFINITY;
    let mut quad_points = Vec::with_capacity(geometry.rects.len() * 8);
    for rect in &geometry.rects {
        let rect_left = rect.x1.min(rect.x2);
        let rect_right = rect.x1.max(rect.x2);
        let rect_bottom = rect.y1.min(rect.y2);
        let rect_top = rect.y1.max(rect.y2);
        left = left.min(rect_left);
        bottom = bottom.min(rect_bottom);
        right = right.max(rect_right);
        top = top.max(rect_top);
        // ISO 32000 text-markup quadrilateral order: top-left, top-right,
        // bottom-left, bottom-right in default page user space.
        quad_points.extend([
            number(rect_left),
            number(rect_top),
            number(rect_right),
            number(rect_top),
            number(rect_left),
            number(rect_bottom),
            number(rect_right),
            number(rect_bottom),
        ]);
    }
    let color = color_components(&annotation.color);
    let contents = if annotation.content.trim().is_empty() {
        annotation.selected_text.trim()
    } else {
        annotation.content.trim()
    };
    let dictionary = dictionary! {
        "Type" => "Annot",
        "Subtype" => "Highlight",
        "Rect" => vec![number(left), number(bottom), number(right), number(top)],
        "QuadPoints" => quad_points,
        "C" => vec![color[0].into(), color[1].into(), color[2].into()],
        "CA" => 0.45_f32,
        "F" => 4_i64,
        "P" => page_id,
        "NM" => text_string(&annotation.id),
        "T" => text_string("Research Cockpit"),
        "Contents" => text_string(contents),
    };
    dictionary
}

fn pdfjs_object_id(value: &str) -> Option<ObjectId> {
    let (number, generation) = value.trim().split_once('R')?;
    if number.is_empty() || generation.contains('R') {
        return None;
    }
    Some((
        number.parse::<u32>().ok()?,
        if generation.is_empty() {
            0
        } else {
            generation.parse::<u16>().ok()?
        },
    ))
}

fn is_highlight_dictionary(dictionary: &Dictionary) -> bool {
    dictionary
        .get(b"Subtype")
        .ok()
        .and_then(|value| value.as_name().ok())
        == Some(b"Highlight")
}

fn stage_external_highlight_delete(
    source: &Path,
    page_number: i64,
    annotation_id: &str,
) -> Result<StagedPdfRewrite, String> {
    let original_signature = file_signature(source)?;
    let mut document = Document::load(source).map_err(|error| format!("读取 PDF 失败：{error}"))?;
    if document.is_encrypted() {
        return Err("该 PDF 已加密，无法安全删除外部高亮".into());
    }
    if document_has_digital_signature(&document) {
        return Err("该 PDF 含数字签名，删除高亮会使签名失效；已停止操作".into());
    }
    let page_number = u32::try_from(page_number).map_err(|_| "PDF 批注页码无效".to_string())?;
    let page_id = document
        .get_pages()
        .get(&page_number)
        .copied()
        .ok_or_else(|| format!("PDF 不存在第 {page_number} 页"))?;
    let requested_object_id = pdfjs_object_id(annotation_id);
    let page_annotations = document
        .get_object(page_id)
        .map_err(|error| error.to_string())?
        .as_dict()
        .map_err(|error| error.to_string())?
        .get(b"Annots")
        .map_err(|_| "该页没有可删除的 PDF 批注".to_string())?;
    let annots_reference = page_annotations.as_reference().ok();
    let annotations = if let Some(annots_id) = annots_reference {
        document
            .get_object(annots_id)
            .map_err(|error| error.to_string())?
            .as_array()
            .map_err(|_| "PDF 页面的 Annots 引用不是数组".to_string())?
            .clone()
    } else {
        page_annotations
            .as_array()
            .map_err(|_| "PDF 页面的 Annots 数据格式不受支持".to_string())?
            .clone()
    };
    let initial_highlight_count = annotations
        .iter()
        .filter(|object| {
            object
                .as_reference()
                .ok()
                .and_then(|object_id| document.get_object(object_id).ok())
                .and_then(|object| object.as_dict().ok())
                .map(is_highlight_dictionary)
                .unwrap_or(false)
        })
        .count();

    let target_object_id = annotations.iter().find_map(|object| {
        let object_id = object.as_reference().ok()?;
        let dictionary = document.get_object(object_id).ok()?.as_dict().ok()?;
        let name_matches = dictionary
            .get(b"NM")
            .ok()
            .and_then(|value| decode_text_string(value).ok())
            .as_deref()
            == Some(annotation_id);
        (is_highlight_dictionary(dictionary)
            && (requested_object_id == Some(object_id) || name_matches))
            .then_some(object_id)
    });
    let target_object_id = target_object_id.ok_or_else(|| {
        "未能在该页定位外部高亮；PDF 可能已被其他程序修改，请重新打开后再试".to_string()
    })?;
    if let Some(annots_id) = annots_reference {
        document
            .get_object_mut(annots_id)
            .map_err(|error| error.to_string())?
            .as_array_mut()
            .map_err(|_| "PDF 页面的 Annots 引用不是数组".to_string())?
            .retain(|object| object.as_reference().ok() != Some(target_object_id));
    } else {
        document
            .get_object_mut(page_id)
            .map_err(|error| error.to_string())?
            .as_dict_mut()
            .map_err(|error| error.to_string())?
            .get_mut(b"Annots")
            .map_err(|_| "该页没有可删除的 PDF 批注".to_string())?
            .as_array_mut()
            .map_err(|_| "PDF 页面的 Annots 数据格式不受支持".to_string())?
            .retain(|object| object.as_reference().ok() != Some(target_object_id));
    }
    document.objects.remove(&target_object_id);

    let parent = source
        .parent()
        .ok_or_else(|| "原始 PDF 路径缺少父目录".to_string())?;
    let file_name = source
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("document.pdf");
    let temporary = parent.join(format!(".{file_name}.rc-writing-{}", Uuid::new_v4()));
    let result = (|| -> Result<(), String> {
        document
            .save(&temporary)
            .map_err(|error| format!("写入 PDF 临时文件失败：{error}"))?;
        fs::OpenOptions::new()
            .write(true)
            .open(&temporary)
            .and_then(|file| file.sync_all())
            .map_err(|error| format!("同步 PDF 临时文件失败：{error}"))?;
        let verified = Document::load(&temporary)
            .map_err(|error| format!("PDF 写入后无法重新读取：{error}"))?;
        let remaining_highlight_count = verified
            .get_pages()
            .get(&page_number)
            .and_then(|verified_page_id| verified.get_page_annotations(*verified_page_id).ok())
            .map(|items| {
                items
                    .iter()
                    .filter(|dictionary| is_highlight_dictionary(dictionary))
                    .count()
            })
            .unwrap_or_default();
        if remaining_highlight_count + 1 != initial_highlight_count {
            return Err("PDF 写入校验失败：外部高亮数量不符合预期".into());
        }
        Ok(())
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(StagedPdfRewrite {
        source: source.to_path_buf(),
        temporary,
        original_signature,
    })
}

fn attach_annotation(
    document: &mut Document,
    page_id: ObjectId,
    annotation_id: ObjectId,
) -> Result<(), String> {
    let annots_reference = document
        .get_object(page_id)
        .map_err(|error| error.to_string())?
        .as_dict()
        .map_err(|error| error.to_string())?
        .get(b"Annots")
        .ok()
        .and_then(|object| object.as_reference().ok());
    if let Some(annots_id) = annots_reference {
        document
            .get_object_mut(annots_id)
            .map_err(|error| error.to_string())?
            .as_array_mut()
            .map_err(|_| "PDF 页面的 Annots 引用不是数组".to_string())?
            .push(Object::Reference(annotation_id));
        return Ok(());
    }

    let page = document
        .get_object_mut(page_id)
        .map_err(|error| error.to_string())?
        .as_dict_mut()
        .map_err(|error| error.to_string())?;
    match page.get_mut(b"Annots") {
        Ok(Object::Array(annotations)) => annotations.push(Object::Reference(annotation_id)),
        Ok(_) => return Err("PDF 页面的 Annots 数据格式不受支持".into()),
        Err(_) => page.set("Annots", vec![Object::Reference(annotation_id)]),
    }
    Ok(())
}

fn managed_pdf_annotation_id(dictionary: &Dictionary) -> Option<String> {
    if dictionary
        .get(b"Subtype")
        .ok()
        .and_then(|value| value.as_name().ok())
        != Some(b"Highlight")
    {
        return None;
    }
    dictionary
        .get(b"NM")
        .ok()
        .and_then(|value| decode_text_string(value).ok())
}

fn remove_managed_pdf_annotations(
    document: &mut Document,
    annotation_ids: &HashSet<String>,
) -> usize {
    if annotation_ids.is_empty() {
        return 0;
    }
    let indirect_ids = document
        .objects
        .iter()
        .filter_map(|(object_id, object)| {
            let dictionary = object.as_dict().ok()?;
            let annotation_id = managed_pdf_annotation_id(dictionary)?;
            annotation_ids
                .contains(&annotation_id)
                .then_some(*object_id)
        })
        .collect::<HashSet<_>>();
    let mut removed = 0usize;
    let page_ids = document.get_pages().into_values().collect::<Vec<_>>();
    for page_id in page_ids {
        let annots_reference = document
            .get_object(page_id)
            .ok()
            .and_then(|object| object.as_dict().ok())
            .and_then(|page| page.get(b"Annots").ok())
            .and_then(|object| object.as_reference().ok());
        if let Some(annots_id) = annots_reference {
            if let Ok(annotations) = document
                .get_object_mut(annots_id)
                .and_then(Object::as_array_mut)
            {
                let before = annotations.len();
                annotations.retain(|object| {
                    object
                        .as_reference()
                        .ok()
                        .map(|object_id| !indirect_ids.contains(&object_id))
                        .unwrap_or_else(|| {
                            object
                                .as_dict()
                                .ok()
                                .and_then(managed_pdf_annotation_id)
                                .map(|id| !annotation_ids.contains(&id))
                                .unwrap_or(true)
                        })
                });
                removed += before.saturating_sub(annotations.len());
            }
            continue;
        }
        if let Ok(page) = document
            .get_object_mut(page_id)
            .and_then(Object::as_dict_mut)
        {
            if let Ok(Object::Array(annotations)) = page.get_mut(b"Annots") {
                let before = annotations.len();
                annotations.retain(|object| {
                    object
                        .as_reference()
                        .ok()
                        .map(|object_id| !indirect_ids.contains(&object_id))
                        .unwrap_or_else(|| {
                            object
                                .as_dict()
                                .ok()
                                .and_then(managed_pdf_annotation_id)
                                .map(|id| !annotation_ids.contains(&id))
                                .unwrap_or(true)
                        })
                });
                removed += before.saturating_sub(annotations.len());
            }
        }
    }
    for object_id in indirect_ids {
        document.objects.remove(&object_id);
    }
    removed
}

fn managed_pdf_annotation_counts(document: &Document) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for page_id in document.get_pages().into_values() {
        let Ok(annotations) = document.get_page_annotations(page_id) else {
            continue;
        };
        for dictionary in annotations {
            if let Some(id) = managed_pdf_annotation_id(dictionary) {
                *counts.entry(id).or_insert(0) += 1;
            }
        }
    }
    counts
}

fn document_has_digital_signature(document: &Document) -> bool {
    document.objects.values().any(|object| {
        let Ok(dictionary) = object.as_dict() else {
            return false;
        };
        dictionary
            .get(b"FT")
            .ok()
            .and_then(|value| value.as_name().ok())
            == Some(b"Sig")
            || dictionary.has(b"ByteRange")
    })
}

struct StagedPdfRewrite {
    source: PathBuf,
    temporary: PathBuf,
    original_signature: (i64, i64),
}

struct AppliedPdfRewrite {
    source: PathBuf,
    backup: PathBuf,
    original_signature: (i64, i64),
}

impl StagedPdfRewrite {
    fn discard(self) {
        let _ = fs::remove_file(self.temporary);
    }

    fn apply(self, documents: &PdfDocumentSessionCache) -> Result<AppliedPdfRewrite, String> {
        documents.release(&self.source);
        if file_signature(&self.source)? != self.original_signature {
            self.discard();
            return Err(
                "原始 PDF 在保存批注期间被其他程序修改，已停止覆盖；请重新打开后再试".into(),
            );
        }
        let parent = self
            .source
            .parent()
            .ok_or_else(|| "原始 PDF 路径缺少父目录".to_string())?;
        let file_name = self
            .source
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("document.pdf");
        let backup = parent.join(format!(".{file_name}.rc-backup-{}", Uuid::new_v4()));
        if let Err(error) = fs::rename(&self.source, &backup) {
            self.discard();
            return Err(format!(
                "无法覆盖原始 PDF：{error}。如果文件正在福昕或其他程序中打开，请先关闭后重试"
            ));
        }
        if let Err(error) = fs::rename(&self.temporary, &self.source) {
            let restore_result = fs::rename(&backup, &self.source);
            let _ = fs::remove_file(&self.temporary);
            return match restore_result {
                Ok(()) => Err(format!("提交 PDF 批注失败，原文件已恢复：{error}")),
                Err(restore_error) => Err(format!(
                    "提交 PDF 批注失败，且自动恢复原文件失败：{error}；恢复错误：{restore_error}；备份位于 {}",
                    backup.display()
                )),
            };
        }
        Ok(AppliedPdfRewrite {
            source: self.source,
            backup,
            original_signature: self.original_signature,
        })
    }
}

impl AppliedPdfRewrite {
    fn rollback(self, documents: &PdfDocumentSessionCache) -> Result<(), String> {
        documents.release(&self.source);
        let parent = self
            .source
            .parent()
            .ok_or_else(|| "原始 PDF 路径缺少父目录".to_string())?;
        let failed = parent.join(format!(".pdf-write-rollback-{}", Uuid::new_v4()));
        fs::rename(&self.source, &failed)
            .map_err(|error| format!("回滚 PDF 时无法移走新文件：{error}"))?;
        if let Err(error) = fs::rename(&self.backup, &self.source) {
            let _ = fs::rename(&failed, &self.source);
            return Err(format!(
                "回滚 PDF 时无法恢复原文件：{error}；备份位于 {}",
                self.backup.display()
            ));
        }
        let _ = fs::remove_file(failed);
        Ok(())
    }

    fn finish(self) {
        let _ = fs::remove_file(self.backup);
    }
}

fn stage_pdf_annotation_rewrite(
    source: &Path,
    upserts: &[PdfAnnotation],
    removed_annotation_ids: &[String],
) -> Result<StagedPdfRewrite, String> {
    let original_signature = file_signature(source)?;
    let mut document = Document::load(source).map_err(|error| format!("读取 PDF 失败：{error}"))?;
    if document.is_encrypted() {
        return Err("该 PDF 已加密，无法安全覆盖写入高亮批注".into());
    }
    if document_has_digital_signature(&document) {
        return Err("该 PDF 含数字签名，直接覆盖会使签名失效；已停止写入".into());
    }
    let mut target_ids = removed_annotation_ids
        .iter()
        .cloned()
        .collect::<HashSet<_>>();
    for annotation in upserts {
        target_ids.insert(annotation.id.clone());
    }
    remove_managed_pdf_annotations(&mut document, &target_ids);
    for annotation in upserts {
        let geometry = highlight_geometry(annotation)?;
        let page_number =
            u32::try_from(annotation.page_number).map_err(|_| "PDF 批注页码无效".to_string())?;
        let page_id = document
            .get_pages()
            .get(&page_number)
            .copied()
            .ok_or_else(|| format!("PDF 不存在第 {} 页", annotation.page_number))?;
        let dictionary = highlight_annotation_dictionary(annotation, &geometry, page_id);
        let annotation_id = document.add_object(dictionary);
        attach_annotation(&mut document, page_id, annotation_id)?;
    }

    let parent = source
        .parent()
        .ok_or_else(|| "原始 PDF 路径缺少父目录".to_string())?;
    let file_name = source
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("document.pdf");
    let temporary = parent.join(format!(".{file_name}.rc-writing-{}", Uuid::new_v4()));
    let result = (|| -> Result<(), String> {
        document
            .save(&temporary)
            .map_err(|error| format!("写入 PDF 临时文件失败：{error}"))?;
        fs::OpenOptions::new()
            .write(true)
            .open(&temporary)
            .and_then(|file| file.sync_all())
            .map_err(|error| format!("同步 PDF 临时文件失败：{error}"))?;
        let verified = Document::load(&temporary)
            .map_err(|error| format!("PDF 写入后无法重新读取：{error}"))?;
        let counts = managed_pdf_annotation_counts(&verified);
        for annotation in upserts {
            if counts.get(&annotation.id).copied() != Some(1) {
                return Err("PDF 写入校验失败：目标高亮没有唯一写入".into());
            }
        }
        for id in removed_annotation_ids {
            if !upserts.iter().any(|annotation| annotation.id == *id) && counts.contains_key(id) {
                return Err("PDF 写入校验失败：已删除高亮仍存在于文件中".into());
            }
        }
        Ok(())
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(StagedPdfRewrite {
        source: source.to_path_buf(),
        temporary,
        original_signature,
    })
}

fn write_annotated_pdf_copy(
    source: &Path,
    target: &Path,
    annotations: &[PdfAnnotation],
) -> Result<(), String> {
    let mut document = Document::load(source).map_err(|error| error.to_string())?;
    if document.is_encrypted() {
        return Err("该 PDF 已加密，无法安全写入标准高亮批注".into());
    }
    let existing_highlights = document
        .get_pages()
        .values()
        .filter_map(|page_id| document.get_page_annotations(*page_id).ok())
        .flatten()
        .filter(|dictionary| {
            dictionary
                .get(b"Subtype")
                .ok()
                .and_then(|value| value.as_name().ok())
                == Some(b"Highlight")
        })
        .count();
    let pages = document.get_pages();
    for annotation in annotations {
        let geometry = highlight_geometry(annotation)?;
        let page_number =
            u32::try_from(annotation.page_number).map_err(|_| "PDF 批注页码无效".to_string())?;
        let page_id = pages
            .get(&page_number)
            .copied()
            .ok_or_else(|| format!("PDF 不存在第 {} 页", annotation.page_number))?;
        let dictionary = highlight_annotation_dictionary(annotation, &geometry, page_id);
        let annotation_id = document.add_object(dictionary);
        attach_annotation(&mut document, page_id, annotation_id)?;
    }

    let parent = target
        .parent()
        .ok_or_else(|| "批注 PDF 导出路径缺少父目录".to_string())?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let temporary = parent.join(format!(
        ".{}.writing-{}",
        target
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("annotated.pdf"),
        Uuid::new_v4()
    ));
    let result = (|| -> Result<(), String> {
        document
            .save(&temporary)
            .map_err(|error| error.to_string())?;
        let verified = Document::load(&temporary)
            .map_err(|error| format!("批注 PDF 写入后无法重新读取：{error}"))?;
        let embedded_count = verified
            .get_pages()
            .values()
            .filter_map(|page_id| verified.get_page_annotations(*page_id).ok())
            .flatten()
            .filter(|dictionary| {
                dictionary
                    .get(b"Subtype")
                    .ok()
                    .and_then(|value| value.as_name().ok())
                    == Some(b"Highlight")
            })
            .count();
        if embedded_count < existing_highlights + annotations.len() {
            return Err("批注 PDF 校验失败：写入的标准高亮数量不足".into());
        }
        fs::rename(&temporary, target).map_err(|error| error.to_string())?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[tauri::command]
pub fn pdf_annotations_delete_batch(
    state: State<'_, AppState>,
    input: PdfAnnotationBatchInput,
) -> Result<i64, String> {
    let ids = normalized_annotation_ids(&input)?;
    let bookmark_ids = normalized_bookmark_ids(&input)?;
    let pool = state.pool();
    let root = state.data_root();
    let documents = state.pdf_documents();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let annotations = selected_annotations(&connection, &input.literature_id, &ids)?;
    let highlight_ids = annotations
        .iter()
        .filter(|annotation| annotation.annotation_type == "highlight")
        .map(|annotation| annotation.id.clone())
        .collect::<Vec<_>>();
    let source = if highlight_ids.is_empty() {
        None
    } else {
        Some(literature_pdf_path(
            &connection,
            &root,
            &input.literature_id,
        )?)
    };
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;

    for bookmark_id in bookmark_ids {
        transaction
            .execute(
                "DELETE FROM literature_annotations WHERE id=?1",
                params![page_mark_note_id(&bookmark_id)],
            )
            .map_err(|error| error.to_string())?;
        transaction
            .execute(
                "DELETE FROM literature_bookmarks WHERE id=?1 AND literature_id=?2",
                params![bookmark_id, &input.literature_id],
            )
            .map_err(|error| error.to_string())?;
    }

    let mut deleted = 0i64;
    for id in &ids {
        deleted += transaction
            .execute(
                "DELETE FROM literature_annotations WHERE id=?1 AND literature_id=?2",
                params![id, &input.literature_id],
            )
            .map_err(|error| error.to_string())? as i64;
    }
    let applied_rewrite = if let Some(source) = source.as_deref() {
        let staged = stage_pdf_annotation_rewrite(source, &[], &highlight_ids)?;
        Some(staged.apply(documents.as_ref())?)
    } else {
        None
    };
    if let Err(error) = transaction.commit() {
        if let Some(applied) = applied_rewrite {
            return match applied.rollback(documents.as_ref()) {
                Ok(()) => Err(format!("批量删除记录失败，原始 PDF 已恢复：{error}")),
                Err(rollback_error) => Err(format!(
                    "批量删除记录失败，且 PDF 自动恢复失败：{error}；{rollback_error}"
                )),
            };
        }
        return Err(error.to_string());
    }
    if let (Some(applied), Some(source)) = (applied_rewrite, source.as_deref()) {
        let previous_signature = applied.original_signature;
        applied.finish();
        refresh_annotation_only_cache_signature(
            &pool,
            &root,
            &input.literature_id,
            source,
            previous_signature,
        );
    }
    Ok(deleted)
}

#[tauri::command]
pub fn pdf_annotations_append_to_literature_note(
    state: State<'_, AppState>,
    input: PdfAnnotationBatchInput,
) -> Result<i64, String> {
    let ids = normalized_annotation_ids(&input)?;
    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let annotations = selected_annotations(&connection, &input.literature_id, &ids)?;
    let (title, current_note): (String, String) = connection
        .query_row(
            "SELECT title,COALESCE(note,'') FROM literature WHERE id=?1",
            params![&input.literature_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|error| error.to_string())?;
    let excerpt = annotations_markdown(&title, &annotations)
        .trim_start_matches("# PDF 阅读批注\n\n")
        .to_string();
    let section = format!(
        "## PDF 阅读批注素材 · {}\n\n{}",
        timezone::now().format("%Y-%m-%d %H:%M"),
        excerpt
    );
    let next_note = if current_note.trim().is_empty() {
        section
    } else {
        format!("{}\n\n{}", current_note.trim_end(), section)
    };
    if next_note.chars().count() > 200_000 {
        return Err("文献笔记追加后将超过 20 万字符，请先整理文献笔记或减少所选批注".into());
    }
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    let changed = transaction
        .execute(
            "UPDATE literature SET note=?2,updated_at=datetime('now') WHERE id=?1",
            params![&input.literature_id, next_note],
        )
        .map_err(|error| error.to_string())?;
    if changed != 1 {
        return Err("文献不存在或已被删除".into());
    }
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(annotations.len() as i64)
}

#[tauri::command]
pub fn pdf_annotations_export_markdown(
    state: State<'_, AppState>,
    input: PdfAnnotationBatchInput,
) -> Result<String, String> {
    let ids = normalized_annotation_ids(&input)?;
    let root = state.data_root();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let annotations = selected_annotations(&connection, &input.literature_id, &ids)?;
    let title: String = connection
        .query_row(
            "SELECT title FROM literature WHERE id=?1",
            params![&input.literature_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    let exports = root.join("exports");
    let stamp = timezone::now().format("%Y%m%d-%H%M%S");
    let unique = Uuid::new_v4().to_string();
    let short = unique.chars().take(8).collect::<String>();
    let path = exports.join(format!(
        "pdf-annotations-{}-{stamp}-{short}.md",
        safe_export_stem(&title)
    ));
    write_text_atomic(&path, &annotations_markdown(&title, &annotations))?;
    Ok(path.to_string_lossy().to_string())
}

#[tauri::command]
pub fn pdf_annotations_export_pdf(
    state: State<'_, AppState>,
    input: PdfAnnotationBatchInput,
) -> Result<String, String> {
    let ids = normalized_annotation_ids(&input)?;
    let root = state.data_root();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let annotations = selected_annotations(&connection, &input.literature_id, &ids)?;
    if annotations
        .iter()
        .any(|annotation| annotation.annotation_type != "highlight")
    {
        return Err("写入 PDF 副本时只能选择高亮批注".into());
    }
    let (source, title) = literature_path_and_title(&state, &input.literature_id)?;
    let exports = root.join("exports");
    let stamp = timezone::now().format("%Y%m%d-%H%M%S");
    let unique = Uuid::new_v4().to_string();
    let short = unique.chars().take(8).collect::<String>();
    let path = exports.join(format!(
        "annotated-{}-{stamp}-{short}.pdf",
        safe_export_stem(&title)
    ));
    write_annotated_pdf_copy(&source, &path, &annotations)?;
    Ok(path.to_string_lossy().to_string())
}

#[tauri::command]
pub fn pdf_annotations_sync_to_source(
    state: State<'_, AppState>,
    literature_id: String,
) -> Result<i64, String> {
    let root = state.data_root();
    let pool = state.pool();
    let documents = state.pdf_documents();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let source = literature_pdf_path(&connection, &root, &literature_id)?;
    let annotations = {
        let mut statement = connection
            .prepare(
                r#"
SELECT id,literature_id,page_number,annotation_type,selected_text,content,color,
       position_json,bookmarked,created_at,updated_at
FROM literature_annotations
WHERE literature_id=?1 AND annotation_type='highlight'
ORDER BY page_number,created_at,id
"#,
            )
            .map_err(|error| error.to_string())?;
        let annotations = statement
            .query_map(params![&literature_id], map_annotation)
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        annotations
    };
    if annotations.is_empty() {
        return Ok(0);
    }
    drop(connection);
    let staged = stage_pdf_annotation_rewrite(&source, &annotations, &[])?;
    let applied = staged.apply(documents.as_ref())?;
    let previous_signature = applied.original_signature;
    applied.finish();
    refresh_annotation_only_cache_signature(
        &pool,
        &root,
        &literature_id,
        &source,
        previous_signature,
    );
    Ok(annotations.len() as i64)
}

#[tauri::command]
pub fn pdf_external_highlight_delete(
    state: State<'_, AppState>,
    literature_id: String,
    page_number: i64,
    annotation_id: String,
) -> Result<(), String> {
    if annotation_id.trim().is_empty() {
        return Err("外部高亮标识无效".into());
    }
    let root = state.data_root();
    let pool = state.pool();
    let documents = state.pdf_documents();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let source = literature_pdf_path(&connection, &root, &literature_id)?;
    drop(connection);
    let staged = stage_external_highlight_delete(&source, page_number, annotation_id.trim())?;
    let applied = staged.apply(documents.as_ref())?;
    let previous_signature = applied.original_signature;
    applied.finish();
    refresh_annotation_only_cache_signature(
        &pool,
        &root,
        &literature_id,
        &source,
        previous_signature,
    );
    Ok(())
}

#[tauri::command]
pub fn pdf_bookmark_delete(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    transaction
        .execute(
            "DELETE FROM literature_annotations WHERE id=?1",
            params![page_mark_note_id(&id)],
        )
        .map_err(|error| error.to_string())?;
    let changed = transaction
        .execute("DELETE FROM literature_bookmarks WHERE id=?1", params![id])
        .map_err(|error| error.to_string())?;
    if changed != 1 {
        return Err("书签不存在".into());
    }
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(())
}

#[tauri::command]
pub async fn pdf_text_search(
    app: AppHandle,
    state: State<'_, AppState>,
    input: PdfSearchInput,
) -> Result<Vec<PdfSearchHit>, String> {
    let query = input.query.trim().chars().take(256).collect::<String>();
    if query.chars().count() < 2 {
        return Ok(Vec::new());
    }
    let limit = input
        .limit
        .unwrap_or(100)
        .clamp(1, MAX_SEARCH_RESULTS as i64) as usize;
    let (path, _) = literature_path_and_title(&state, &input.literature_id)?;
    let pool = state.pool();
    let inspect_pool = pool.clone();
    let inspect_documents = state.pdf_documents();
    let inspect_path = path.clone();
    let inspect_literature_id = input.literature_id.clone();
    let (cache, _) = tauri::async_runtime::spawn_blocking(move || {
        ensure_document_cache(
            &inspect_pool,
            &inspect_documents,
            &inspect_literature_id,
            &inspect_path,
        )
    })
    .await
    .map_err(|error| error.to_string())??;

    let lease =
        state
            .task_coordinator()
            .begin(input.task_id, "PDF 全文搜索", "pdf-text".to_string())?;
    emit_pdf_progress(
        &app,
        &lease,
        "running",
        cache.indexed_pages,
        cache.total_pages,
        if cache.index_complete {
            "正在搜索已建立的 PDF 文本索引"
        } else {
            "正在按页建立 PDF 文本索引"
        },
        Vec::new(),
    );

    let literature_id = input.literature_id;
    let worker_pool = pool.clone();
    let worker_documents = state.pdf_documents();
    let worker_app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if cache.index_complete {
            let hits = search_cached_text(&worker_pool, &literature_id, &query, limit)?;
            emit_pdf_progress(
                &worker_app,
                &lease,
                "completed",
                cache.total_pages,
                cache.total_pages,
                format!("搜索完成，共找到 {} 条结果", hits.len()),
                hits.clone(),
            );
            return Ok(hits);
        }
        if !cache.has_text_layer {
            let hits = search_cached_text(&worker_pool, &literature_id, &query, limit)?;
            let message = if cache.index_source == "ocr" && cache.indexed_pages > 0 {
                format!(
                    "已搜索 {} 个 OCR 页面；其余页面可继续建立 OCR 索引",
                    cache.indexed_pages
                )
            } else {
                "扫描 PDF 尚未建立 OCR 索引，请先点击“建立 OCR 索引”".to_string()
            };
            emit_pdf_progress(
                &worker_app,
                &lease,
                "completed",
                cache.indexed_pages,
                cache.total_pages,
                message,
                hits.clone(),
            );
            return Ok(hits);
        }

        let (native_document, native_page_numbers, text_source) = match worker_documents.open(&path)
        {
            Ok((document, _)) => {
                let page_numbers = document.get_pages().keys().copied().collect::<Vec<_>>();
                (Some(document), page_numbers, "text")
            }
            Err(_) => (None, Vec::new(), "poppler"),
        };
        let total_pages = cache.total_pages;
        let page_ordinals = (1..=total_pages).collect::<Vec<_>>();
        let mut emitted_pages = HashSet::<i64>::new();
        for batch in page_ordinals.chunks(SEARCH_BATCH_SIZE) {
            if lease.is_cancelled() {
                let hits = search_cached_text(&worker_pool, &literature_id, &query, limit)?;
                emit_pdf_progress(
                    &worker_app,
                    &lease,
                    "cancelled",
                    batch.first().copied().unwrap_or_default(),
                    total_pages,
                    "PDF 搜索已安全取消，已保留完成的页面索引",
                    hits.clone(),
                );
                return Ok(hits);
            }
            let start_page = batch.first().copied().unwrap_or_default();
            let end_page = batch.last().copied().unwrap_or_default();
            let mut cached =
                cached_pages_in_range(&worker_pool, &literature_id, start_page, end_page)?;
            let mut new_pages = Vec::<(i64, &str, String)>::new();
            let mut batch_hits = Vec::new();
            let poppler_pages = if native_document.is_none() {
                Some(
                    pdf_metadata::extract_pdf_page_texts_with_poppler(&path, start_page, end_page)?
                        .into_iter()
                        .collect::<HashMap<_, _>>(),
                )
            } else {
                None
            };

            for page_number in batch.iter().copied() {
                if lease.is_cancelled() {
                    break;
                }
                let text = match cached.remove(&page_number) {
                    Some(text) => text,
                    None => {
                        let text = if let Some(document) = native_document.as_ref() {
                            let pdf_page_number = native_page_numbers
                                .get(page_number.saturating_sub(1) as usize)
                                .copied()
                                .ok_or_else(|| format!("无法定位 PDF 第 {page_number} 页"))?;
                            normalize_page_text(
                                document
                                    .extract_text(&[pdf_page_number])
                                    .unwrap_or_default(),
                            )
                        } else {
                            poppler_pages
                                .as_ref()
                                .and_then(|pages| pages.get(&page_number))
                                .cloned()
                                .unwrap_or_default()
                        };
                        new_pages.push((page_number, text_source, text.clone()));
                        text
                    }
                };
                let snippet =
                    if emitted_pages.len() < limit && !emitted_pages.contains(&page_number) {
                        compact_snippet(&text, &query)
                    } else {
                        None
                    };
                if let Some(snippet) = snippet {
                    batch_hits.push(PdfSearchHit {
                        page_number,
                        snippet,
                    });
                    emitted_pages.insert(page_number);
                }
            }

            if !new_pages.is_empty() {
                store_page_text_batch(
                    &worker_pool,
                    &literature_id,
                    &new_pages,
                    total_pages,
                    false,
                    text_source,
                )?;
            }
            emit_pdf_progress(
                &worker_app,
                &lease,
                "running",
                end_page.min(total_pages),
                total_pages,
                format!("已处理第 {}–{} 页", start_page, end_page),
                batch_hits,
            );
            if lease.is_cancelled() {
                let hits = search_cached_text(&worker_pool, &literature_id, &query, limit)?;
                emit_pdf_progress(
                    &worker_app,
                    &lease,
                    "cancelled",
                    end_page.min(total_pages),
                    total_pages,
                    "PDF 搜索已安全取消，已保留完成的页面索引",
                    hits.clone(),
                );
                return Ok(hits);
            }
        }

        store_page_text_batch(
            &worker_pool,
            &literature_id,
            &[],
            total_pages,
            true,
            text_source,
        )?;
        let hits = search_cached_text(&worker_pool, &literature_id, &query, limit)?;
        emit_pdf_progress(
            &worker_app,
            &lease,
            "completed",
            total_pages,
            total_pages,
            format!("搜索完成，共找到 {} 条结果", hits.len()),
            hits.clone(),
        );
        Ok(hits)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn pdf_auto_ocr_index(
    app: AppHandle,
    state: State<'_, AppState>,
    input: PdfAutoOcrInput,
) -> Result<PdfAutoOcrSummary, String> {
    let tools = pdf_metadata::pdf_tool_status();
    if !tools.ocr_ready {
        return Err("未同时检测到 pdftoppm 与 Tesseract，无法自动补全扫描页文字层。".into());
    }
    let (path, _) = literature_path_and_title(&state, &input.literature_id)?;
    let pool = state.pool();
    let inspect_pool = pool.clone();
    let inspect_documents = state.pdf_documents();
    let inspect_path = path.clone();
    let inspect_literature_id = input.literature_id.clone();
    let (cache, _) = tauri::async_runtime::spawn_blocking(move || {
        ensure_document_cache(
            &inspect_pool,
            &inspect_documents,
            &inspect_literature_id,
            &inspect_path,
        )
    })
    .await
    .map_err(|error| error.to_string())??;

    let data_root = state.data_root();
    if let Some(saved) = load_auto_ocr_state(&data_root, &cache, &input.literature_id)? {
        if saved.complete && cache.index_complete {
            return Ok(PdfAutoOcrSummary {
                total_pages: cache.total_pages,
                processed_pages: saved.processed_pages,
                text_pages: saved.text_pages,
                ocr_pages: saved.ocr_pages,
                failed_pages: saved.failed_pages,
                complete: true,
            });
        }
    }

    let lease = state.task_coordinator().begin(
        input.task_id,
        "PDF 自动文字层",
        "pdf-auto-ocr".to_string(),
    )?;
    emit_auto_ocr_progress(
        &app,
        &lease,
        "running",
        0,
        cache.total_pages,
        input.priority_page.unwrap_or(1),
        "pending",
        0,
        0,
        0,
        "正在检查 PDF 页面文字层；缺失或损坏页面会自动 OCR",
    );

    let literature_id = input.literature_id;
    let priority_page = input.priority_page;
    let worker_pool = pool.clone();
    let worker_documents = state.pdf_documents();
    let worker_app = app.clone();
    let cache_root = data_root.join("cache").join("pdf-reader-ocr");
    tauri::async_runtime::spawn_blocking(move || {
        let mut cached = cached_pages_with_source(&worker_pool, &literature_id)?;
        let native_document = worker_documents.open(&path).ok().map(|(document, _)| document);
        let native_page_numbers = native_document
            .as_ref()
            .map(|document| document.get_pages().keys().copied().collect::<Vec<_>>())
            .unwrap_or_default();
        let mut text_pages = 0_i64;
        let mut ocr_pages = 0_i64;
        let mut processed_pages = 0_i64;
        let mut failed_pages = 0_i64;
        let mut consecutive_failures = 0_i64;
        let mut completed_pages = HashSet::new();

        for page_number in 1..=cache.total_pages {
            let Some((source, content)) = cached.get(&page_number) else {
                continue;
            };
            if source == "ocr"
                && has_ocr_page_layer(&data_root, &cache, &literature_id, page_number)
            {
                ocr_pages += 1;
                processed_pages += 1;
                completed_pages.insert(page_number);
            } else if source != "ocr" && page_text_is_reliable(content) {
                text_pages += 1;
                processed_pages += 1;
                completed_pages.insert(page_number);
            }
        }

        for page_number in auto_ocr_page_order(cache.total_pages, priority_page) {
            if lease.is_cancelled() {
                let saved = PdfAutoOcrStateCache {
                    file_size: cache.file_size,
                    modified_ns: cache.modified_ns,
                    processed_pages,
                    text_pages,
                    ocr_pages,
                    failed_pages,
                    complete: false,
                };
                save_auto_ocr_state(&data_root, &literature_id, &saved)?;
                emit_auto_ocr_progress(
                    &worker_app,
                    &lease,
                    "cancelled",
                    processed_pages,
                    cache.total_pages,
                    page_number,
                    "pending",
                    text_pages,
                    ocr_pages,
                    failed_pages,
                    "自动 OCR 已安全停止，已建立的页面文字层会保留",
                );
                return Ok(PdfAutoOcrSummary {
                    total_pages: cache.total_pages,
                    processed_pages,
                    text_pages,
                    ocr_pages,
                    failed_pages,
                    complete: false,
                });
            }
            if completed_pages.contains(&page_number) {
                continue;
            }

            let mut best_text = cached
                .get(&page_number)
                .map(|(_, content)| content.clone())
                .unwrap_or_default();
            let mut text_source = cached
                .get(&page_number)
                .map(|(source, _)| source.clone())
                .filter(|source| source != "ocr")
                .unwrap_or_else(|| "text".to_string());

            if let Some(document) = native_document.as_ref() {
                if let Some(pdf_page_number) = native_page_numbers
                    .get(page_number.saturating_sub(1) as usize)
                    .copied()
                {
                    let native_text = normalize_page_text(
                        document.extract_text(&[pdf_page_number]).unwrap_or_default(),
                    );
                    if page_text_is_reliable(&native_text) || best_text.trim().is_empty() {
                        best_text = native_text;
                        text_source = "text".to_string();
                    }
                }
            }

            if !page_text_is_reliable(&best_text) {
                if let Ok(mut poppler_pages) = pdf_metadata::extract_pdf_page_texts_with_poppler(
                    &path,
                    page_number,
                    page_number,
                ) {
                    if let Some((_, poppler_text)) = poppler_pages.pop() {
                        if page_text_is_reliable(&poppler_text) || best_text.trim().is_empty() {
                            best_text = poppler_text;
                            text_source = "poppler".to_string();
                        }
                    }
                }
            }

            if page_text_is_reliable(&best_text) {
                let pages = vec![(page_number, text_source.as_str(), best_text.clone())];
                store_page_text_batch(
                    &worker_pool,
                    &literature_id,
                    &pages,
                    cache.total_pages,
                    false,
                    text_source.as_str(),
                )?;
                cached.insert(page_number, (text_source.clone(), best_text));
                text_pages += 1;
                processed_pages += 1;
                completed_pages.insert(page_number);
                consecutive_failures = 0;
                let saved = PdfAutoOcrStateCache {
                    file_size: cache.file_size,
                    modified_ns: cache.modified_ns,
                    processed_pages,
                    text_pages,
                    ocr_pages,
                    failed_pages,
                    complete: false,
                };
                save_auto_ocr_state(&data_root, &literature_id, &saved)?;
                emit_auto_ocr_progress(
                    &worker_app,
                    &lease,
                    "running",
                    processed_pages,
                    cache.total_pages,
                    page_number,
                    text_source.as_str(),
                    text_pages,
                    ocr_pages,
                    failed_pages,
                    format!("第 {page_number} 页已有可靠文字层，无需 OCR"),
                );
                continue;
            }

            match pdf_metadata::ocr_pdf_page_with_layout(&path, &cache_root, page_number) {
                Ok((text, words)) => {
                    let pages = vec![(page_number, "ocr", text.clone())];
                    store_page_text_batch(
                        &worker_pool,
                        &literature_id,
                        &pages,
                        cache.total_pages,
                        false,
                        "ocr",
                    )?;
                    save_ocr_page_layer(
                        &data_root,
                        &cache,
                        PdfOcrPageLayer {
                            literature_id: literature_id.clone(),
                            page_number,
                            words,
                        },
                    )?;
                    cached.insert(page_number, ("ocr".into(), text));
                    ocr_pages += 1;
                    processed_pages += 1;
                    completed_pages.insert(page_number);
                    consecutive_failures = 0;
                    let saved = PdfAutoOcrStateCache {
                        file_size: cache.file_size,
                        modified_ns: cache.modified_ns,
                        processed_pages,
                        text_pages,
                        ocr_pages,
                        failed_pages,
                        complete: false,
                    };
                    save_auto_ocr_state(&data_root, &literature_id, &saved)?;
                    emit_auto_ocr_progress(
                        &worker_app,
                        &lease,
                        "running",
                        processed_pages,
                        cache.total_pages,
                        page_number,
                        "ocr",
                        text_pages,
                        ocr_pages,
                        failed_pages,
                        format!("第 {page_number} 页缺少可靠文字层，已自动 OCR"),
                    );
                }
                Err(error) => {
                    failed_pages += 1;
                    consecutive_failures += 1;
                    emit_auto_ocr_progress(
                        &worker_app,
                        &lease,
                        "running",
                        processed_pages,
                        cache.total_pages,
                        page_number,
                        "failed",
                        text_pages,
                        ocr_pages,
                        failed_pages,
                        format!(
                            "第 {page_number} 页自动 OCR 失败：{}",
                            error.chars().take(160).collect::<String>()
                        ),
                    );
                    if consecutive_failures >= 3 {
                        break;
                    }
                }
            }
        }

        let complete = processed_pages >= cache.total_pages && failed_pages == 0;
        store_page_text_batch(
            &worker_pool,
            &literature_id,
            &[],
            cache.total_pages,
            complete,
            if ocr_pages > 0 { "ocr" } else { "text" },
        )?;
        let saved = PdfAutoOcrStateCache {
            file_size: cache.file_size,
            modified_ns: cache.modified_ns,
            processed_pages,
            text_pages,
            ocr_pages,
            failed_pages,
            complete,
        };
        save_auto_ocr_state(&data_root, &literature_id, &saved)?;
        emit_auto_ocr_progress(
            &worker_app,
            &lease,
            if complete { "completed" } else { "partial" },
            processed_pages,
            cache.total_pages,
            priority_page.unwrap_or(1).clamp(1, cache.total_pages.max(1)),
            if ocr_pages > 0 { "ocr" } else { "text" },
            text_pages,
            ocr_pages,
            failed_pages,
            if complete {
                if ocr_pages > 0 {
                    format!("页面文字层检查完成，自动 OCR 补全 {ocr_pages} 页")
                } else {
                    "页面文字层检查完成，全部页面均可直接读取文字".to_string()
                }
            } else {
                format!(
                    "自动文字层已处理 {processed_pages}/{} 页，{failed_pages} 页失败，可稍后自动重试",
                    cache.total_pages
                )
            },
        );
        Ok(PdfAutoOcrSummary {
            total_pages: cache.total_pages,
            processed_pages,
            text_pages,
            ocr_pages,
            failed_pages,
            complete,
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn pdf_ocr_index(
    app: AppHandle,
    state: State<'_, AppState>,
    input: PdfOcrIndexInput,
) -> Result<i64, String> {
    let tools = pdf_metadata::pdf_tool_status();
    if !tools.ocr_ready {
        return Err("未同时检测到 pdftoppm 与 Tesseract，暂时无法建立 OCR 索引。".into());
    }
    let (path, _) = literature_path_and_title(&state, &input.literature_id)?;
    let pool = state.pool();
    let inspect_pool = pool.clone();
    let inspect_documents = state.pdf_documents();
    let inspect_path = path.clone();
    let inspect_literature_id = input.literature_id.clone();
    let (cache, _) = tauri::async_runtime::spawn_blocking(move || {
        ensure_document_cache(
            &inspect_pool,
            &inspect_documents,
            &inspect_literature_id,
            &inspect_path,
        )
    })
    .await
    .map_err(|error| error.to_string())??;
    let lease =
        state
            .task_coordinator()
            .begin(input.task_id, "PDF OCR 索引", "pdf-text".to_string())?;
    emit_pdf_progress(
        &app,
        &lease,
        "running",
        cache.indexed_pages,
        cache.total_pages,
        "正在逐页建立 OCR 搜索索引",
        Vec::new(),
    );

    let literature_id = input.literature_id;
    let data_root = state.data_root();
    let cache_root = data_root.join("cache").join("pdf-reader-ocr");
    let worker_pool = pool.clone();
    let worker_app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let existing_ocr_pages = cached_pages_for_source(&worker_pool, &literature_id, "ocr")?;
        let mut failed_pages = 0_i64;
        let mut consecutive_failures = 0_i64;
        for page_number in 1..=cache.total_pages {
            if lease.is_cancelled() {
                emit_pdf_progress(
                    &worker_app,
                    &lease,
                    "cancelled",
                    page_number.saturating_sub(1),
                    cache.total_pages,
                    "OCR 索引已安全取消，已识别页面会保留",
                    Vec::new(),
                );
                return Ok(page_number.saturating_sub(1));
            }
            if existing_ocr_pages.contains(&page_number)
                && has_ocr_page_layer(&data_root, &cache, &literature_id, page_number)
            {
                emit_pdf_progress(
                    &worker_app,
                    &lease,
                    "running",
                    page_number,
                    cache.total_pages,
                    format!("第 {page_number} 页已有 OCR 索引，已跳过"),
                    Vec::new(),
                );
                consecutive_failures = 0;
                continue;
            }
            let (text, words) =
                match pdf_metadata::ocr_pdf_page_with_layout(&path, &cache_root, page_number) {
                    Ok(result) => result,
                    Err(error) => {
                        failed_pages += 1;
                        consecutive_failures += 1;
                        let compact_error = error.chars().take(180).collect::<String>();
                        emit_pdf_progress(
                            &worker_app,
                            &lease,
                            "running",
                            page_number,
                            cache.total_pages,
                            format!("第 {page_number} 页 OCR 失败，已保留进度：{compact_error}"),
                            Vec::new(),
                        );
                        if consecutive_failures >= 3 {
                            emit_pdf_progress(
                                &worker_app,
                                &lease,
                                "failed",
                                page_number,
                                cache.total_pages,
                                "连续 3 页 OCR 失败，任务已停止；已完成页面仍会保留",
                                Vec::new(),
                            );
                            return Err(
                                "连续 3 页 OCR 失败，请检查 PDF、磁盘空间和 OCR 工具后重试".into(),
                            );
                        }
                        continue;
                    }
                };
            consecutive_failures = 0;
            let pages = vec![(page_number, "ocr", text)];
            store_page_text_batch(
                &worker_pool,
                &literature_id,
                &pages,
                cache.total_pages,
                page_number >= cache.total_pages,
                "ocr",
            )?;
            save_ocr_page_layer(
                &data_root,
                &cache,
                PdfOcrPageLayer {
                    literature_id: literature_id.clone(),
                    page_number,
                    words,
                },
            )?;
            emit_pdf_progress(
                &worker_app,
                &lease,
                "running",
                page_number,
                cache.total_pages,
                format!("已完成第 {page_number} 页 OCR"),
                Vec::new(),
            );
        }
        store_page_text_batch(
            &worker_pool,
            &literature_id,
            &[],
            cache.total_pages,
            true,
            "ocr",
        )?;
        let indexed_pages = load_cache_state(&worker_pool, &literature_id)?
            .map(|state| state.indexed_pages)
            .unwrap_or_default();
        let message = if failed_pages == 0 {
            "OCR 搜索索引已完成".to_string()
        } else {
            format!("OCR 已处理完成，{failed_pages} 页未能识别，可再次运行重试")
        };
        emit_pdf_progress(
            &worker_app,
            &lease,
            "completed",
            cache.total_pages,
            cache.total_pages,
            message,
            Vec::new(),
        );
        Ok(indexed_pages)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use super::{
        auto_ocr_page_order, compact_snippet, normalize_page_text, normalized_annotation_ids,
        normalized_bookmark_ids, page_mark_note_id, page_text_is_reliable,
        persisted_page_text_source, safe_export_stem, stage_external_highlight_delete,
        stage_pdf_annotation_rewrite, write_annotated_pdf_copy, MAX_PAGE_TEXT_CHARS,
    };
    use crate::models::{PdfAnnotation, PdfAnnotationBatchInput};
    use crate::services::pdf_document_session::PdfDocumentSessionCache;
    use lopdf::{dictionary, text_string, Document, Object};
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn page_mark_note_id_is_stable_and_namespaced() {
        assert_eq!(page_mark_note_id("bookmark-1"), "page-mark-note:bookmark-1");
    }

    #[test]
    fn unicode_snippet_does_not_slice_invalid_boundaries() {
        let text = "前言 这是一段中文摘要，包含柔性传感器和阻燃材料。结论";
        let snippet = compact_snippet(text, "柔性传感器").expect("snippet");
        assert!(snippet.contains("柔性传感器"));
    }

    #[test]
    fn annotation_batch_ids_are_trimmed_and_deduplicated() {
        let input = PdfAnnotationBatchInput {
            literature_id: "literature-1".into(),
            annotation_ids: vec![" a ".into(), "a".into(), "b".into(), " ".into()],
            bookmark_ids: vec![" mark-1 ".into(), "mark-1".into(), " ".into()],
        };
        assert_eq!(
            normalized_annotation_ids(&input).unwrap(),
            vec!["a".to_string(), "b".to_string()]
        );
        assert_eq!(
            normalized_bookmark_ids(&input).unwrap(),
            vec!["mark-1".to_string()]
        );
    }

    #[test]
    fn annotation_export_stem_rejects_windows_reserved_characters() {
        assert_eq!(safe_export_stem("A:B/C*D?. "), "A_B_C_D_");
    }

    #[test]
    fn annotated_pdf_copy_contains_standard_highlight_annotation() {
        let directory = tempdir().expect("temp directory");
        let source = directory.path().join("source.pdf");
        let target = directory.path().join("annotated.pdf");
        let mut document = Document::with_version("1.7");
        let pages_id = document.new_object_id();
        let page_id = document.new_object_id();
        let catalog_id = document.new_object_id();
        document.set_object(
            page_id,
            dictionary! {
                "Type" => "Page",
                "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
                "Resources" => dictionary! {},
            },
        );
        document.set_object(
            pages_id,
            dictionary! {
                "Type" => "Pages",
                "Kids" => vec![Object::Reference(page_id)],
                "Count" => 1_i64,
            },
        );
        document.set_object(
            catalog_id,
            dictionary! { "Type" => "Catalog", "Pages" => pages_id },
        );
        document.trailer.set("Root", catalog_id);
        document.save(&source).expect("source PDF");

        let annotation = PdfAnnotation {
            id: "highlight-1".into(),
            literature_id: "literature-1".into(),
            page_number: 1,
            annotation_type: "highlight".into(),
            selected_text: "Selected text".into(),
            content: "Research note".into(),
            color: "yellow".into(),
            position_json: r#"{"source":"pdf-text-layer-v2","pageNumber":1,"rects":[{"x1":72.0,"y1":720.0,"x2":180.0,"y2":705.0}]}"#.into(),
            bookmarked: false,
            created_at: "2026-10-11T00:00:00+08:00".into(),
            updated_at: "2026-10-11T00:00:00+08:00".into(),
        };
        write_annotated_pdf_copy(&source, &target, &[annotation]).expect("annotated PDF");

        let exported = Document::load(&target).expect("reopen annotated PDF");
        let exported_page = exported.get_pages()[&1];
        let annotations = exported
            .get_page_annotations(exported_page)
            .expect("page annotations");
        assert_eq!(annotations.len(), 1);
        assert_eq!(
            annotations[0].get(b"Subtype").unwrap().as_name().unwrap(),
            b"Highlight"
        );
        assert_eq!(
            annotations[0]
                .get(b"QuadPoints")
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            8
        );
        assert!(annotations[0].get(b"RCSource").is_err());
        assert_eq!(
            annotations[0]
                .get(b"NM")
                .and_then(lopdf::decode_text_string)
                .unwrap(),
            "highlight-1"
        );
    }

    #[test]
    fn source_pdf_highlight_is_upserted_deleted_and_rollback_safe() {
        let directory = tempdir().expect("temp directory");
        let source = directory.path().join("source.pdf");
        let mut document = Document::with_version("1.7");
        let pages_id = document.new_object_id();
        let page_id = document.new_object_id();
        let catalog_id = document.new_object_id();
        document.set_object(
            page_id,
            dictionary! {
                "Type" => "Page",
                "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
                "Resources" => dictionary! {},
            },
        );
        let foreign_annotation = document.add_object(dictionary! {
            "Type" => "Annot",
            "Subtype" => "Highlight",
            "Rect" => vec![72.into(), 700.into(), 140.into(), 720.into()],
            "QuadPoints" => vec![72.into(), 720.into(), 140.into(), 720.into(), 72.into(), 700.into(), 140.into(), 700.into()],
            "NM" => text_string("foreign-highlight"),
        });
        document
            .get_object_mut(page_id)
            .unwrap()
            .as_dict_mut()
            .unwrap()
            .set("Annots", vec![Object::Reference(foreign_annotation)]);
        document.set_object(
            pages_id,
            dictionary! {
                "Type" => "Pages",
                "Kids" => vec![Object::Reference(page_id)],
                "Count" => 1_i64,
            },
        );
        document.set_object(
            catalog_id,
            dictionary! { "Type" => "Catalog", "Pages" => pages_id },
        );
        document.trailer.set("Root", catalog_id);
        document.save(&source).expect("source PDF");
        let cache = PdfDocumentSessionCache::default();
        let mut annotation = PdfAnnotation {
            id: "managed-highlight".into(),
            literature_id: "literature-1".into(),
            page_number: 1,
            annotation_type: "highlight".into(),
            selected_text: "Selected text".into(),
            content: "First note".into(),
            color: "yellow".into(),
            position_json: r#"{"source":"pdf-text-layer-v2","pageNumber":1,"rects":[{"x1":72.0,"y1":720.0,"x2":180.0,"y2":705.0}]}"#.into(),
            bookmarked: false,
            created_at: String::new(),
            updated_at: String::new(),
        };

        let staged = stage_pdf_annotation_rewrite(&source, std::slice::from_ref(&annotation), &[])
            .expect("stage managed highlight");
        let applied = staged.apply(&cache).expect("apply managed highlight");
        applied.finish();
        let first = Document::load(&source).expect("reopen first write");
        let first_annotations = first
            .get_page_annotations(first.get_pages()[&1])
            .expect("first annotations");
        assert_eq!(first_annotations.len(), 2);

        annotation.content = "Updated note".into();
        annotation.color = "green".into();
        let staged = stage_pdf_annotation_rewrite(&source, std::slice::from_ref(&annotation), &[])
            .expect("stage managed highlight update");
        let applied = staged
            .apply(&cache)
            .expect("apply managed highlight update");
        applied.finish();
        let updated = Document::load(&source).expect("reopen updated write");
        let updated_annotations = updated
            .get_page_annotations(updated.get_pages()[&1])
            .expect("updated annotations");
        assert_eq!(updated_annotations.len(), 2);

        let staged = stage_pdf_annotation_rewrite(&source, &[], &["managed-highlight".to_string()])
            .expect("stage managed highlight deletion");
        let applied = staged
            .apply(&cache)
            .expect("apply managed highlight deletion");
        applied.finish();
        let deleted = Document::load(&source).expect("reopen deleted write");
        let deleted_annotations = deleted
            .get_page_annotations(deleted.get_pages()[&1])
            .expect("deleted annotations");
        assert_eq!(deleted_annotations.len(), 1);
        assert_eq!(
            deleted_annotations[0]
                .get(b"NM")
                .and_then(lopdf::decode_text_string)
                .unwrap(),
            "foreign-highlight"
        );

        let before_rollback = fs::read(&source).expect("bytes before rollback");
        let staged = stage_pdf_annotation_rewrite(&source, std::slice::from_ref(&annotation), &[])
            .expect("stage rollback write");
        let applied = staged.apply(&cache).expect("apply rollback write");
        applied.rollback(&cache).expect("rollback write");
        let rolled_back = Document::load(&source).expect("reopen rollback result");
        assert_eq!(
            rolled_back
                .get_page_annotations(rolled_back.get_pages()[&1])
                .expect("rolled back annotations")
                .len(),
            1
        );
        assert_eq!(fs::read(&source).expect("current bytes"), before_rollback);

        let external_id = format!("{}R", foreign_annotation.0);
        let staged = stage_external_highlight_delete(&source, 1, &external_id)
            .expect("stage external highlight deletion");
        let applied = staged
            .apply(&cache)
            .expect("apply external highlight deletion");
        applied.finish();
        let externally_deleted = Document::load(&source).expect("reopen external deletion");
        assert!(externally_deleted
            .get_page_annotations(externally_deleted.get_pages()[&1])
            .expect("external deletion annotations")
            .is_empty());
    }

    #[test]
    fn persisted_page_text_source_maps_poppler_to_schema_text_source() {
        assert_eq!(persisted_page_text_source("text"), "text");
        assert_eq!(persisted_page_text_source("poppler"), "text");
        assert_eq!(persisted_page_text_source("native"), "text");
        assert_eq!(persisted_page_text_source("ocr"), "ocr");
    }

    #[test]
    fn automatic_ocr_prefers_current_page_and_neighbors() {
        assert_eq!(auto_ocr_page_order(5, Some(3)), vec![3, 2, 4, 1, 5]);
        assert_eq!(auto_ocr_page_order(3, Some(1)), vec![1, 2, 3]);
    }

    #[test]
    fn automatic_ocr_only_falls_back_for_weak_page_text() {
        assert!(page_text_is_reliable(
            "Flexible piezoresistive sensors provide reliable pressure monitoring for wearable devices."
        ));
        assert!(page_text_is_reliable(
            "基于机器学习的柔性压阻键盘身份识别系统能够提取稳定的压力特征，并支持连续实验记录与身份分类分析。"
        ));
        assert!(!page_text_is_reliable(
            "IEEE SENSORS JOURNAL, VOL. XX, NO. XX"
        ));
        assert!(!page_text_is_reliable("Fig. 1"));
        assert!(!page_text_is_reliable("\u{fffd} \u{fffd} \u{fffd}"));
    }

    #[test]
    fn page_text_is_normalized_and_capped() {
        let text = format!("\r\n{}", "测".repeat(MAX_PAGE_TEXT_CHARS + 32));
        let normalized = normalize_page_text(text);
        assert!(!normalized.contains('\r'));
        assert_eq!(normalized.chars().count(), MAX_PAGE_TEXT_CHARS);
    }
}
