use crate::{
    models::*,
    services::{backup, data_reset, diagnostics, file_drop, timezone, trash},
    state::AppState,
};
use chrono::{Datelike, NaiveTime, Timelike};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::PathBuf;
use tauri::{AppHandle, Manager, State};
use uuid::Uuid;

#[tauri::command]
pub fn bootstrap_get(state: State<'_, AppState>) -> BootstrapState {
    state.bootstrap()
}

#[tauri::command]
pub fn client_error_log(
    state: State<'_, AppState>,
    module: String,
    message: String,
    component_stack: Option<String>,
) {
    let module = module.trim().chars().take(120).collect::<String>();
    let message = message.trim().chars().take(2_000).collect::<String>();
    let component_stack = component_stack
        .unwrap_or_default()
        .chars()
        .take(8_000)
        .collect::<String>();
    diagnostics::record_log(
        &state.pool(),
        "error",
        "frontend",
        "前端模块发生未处理异常",
        serde_json::json!({
            "module": module,
            "message": message,
            "componentStack": component_stack,
        }),
    );
}

#[tauri::command]
pub fn drag_drop_diagnostics() -> file_drop::DragDropDiagnostics {
    file_drop::diagnostics()
}

fn update_asset_protocol_root(
    app: &AppHandle,
    state: &AppState,
    target: PathBuf,
    migrate: bool,
) -> Result<BootstrapState, String> {
    let previous = state.data_root();
    let scope = app.asset_protocol_scope();
    scope
        .allow_directory(&target, true)
        .map_err(|error| format!("无法授权新的数据目录用于 PDF 阅读：{error}"))?;

    let result = if migrate {
        state.migrate_data_root(target.clone())
    } else {
        state.set_data_root(target.clone())
    };

    match result {
        Ok(bootstrap) => {
            if previous != target {
                let _ = scope.forbid_directory(previous, true);
            }
            Ok(bootstrap)
        }
        Err(error) => Err(error),
    }
}

#[tauri::command]
pub fn set_data_root(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<BootstrapState, String> {
    update_asset_protocol_root(&app, &state, PathBuf::from(path), false)
}

#[tauri::command]
pub fn migrate_data_root(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<BootstrapState, String> {
    update_asset_protocol_root(&app, &state, PathBuf::from(path), true)
}

#[tauri::command]
pub fn quick_capture_create(
    state: State<'_, AppState>,
    input: QuickCaptureInput,
) -> Result<String, String> {
    let content = input.content.trim();
    if content.is_empty() {
        return Err("记录内容不能为空".into());
    }
    let category = validate_quick_capture_category(&input.category)?;

    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let id = Uuid::new_v4().to_string();
    connection
        .execute(
            "INSERT INTO quick_captures(id,content,category,updated_at) \
             VALUES(?1,?2,?3,datetime('now'))",
            params![id, content, category],
        )
        .map_err(|error| error.to_string())?;
    Ok(id)
}

#[tauri::command]
pub fn quick_captures_list(
    state: State<'_, AppState>,
    args: QuickCaptureListArgs,
) -> Result<CursorPage<QuickCaptureItem>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let query = args.query.unwrap_or_default();
    let category = args.category.unwrap_or_default();
    if !category.is_empty() {
        validate_quick_capture_category(&category)?;
    }
    let processed = args.processed.map(i64::from).unwrap_or(-1);
    let offset = args.offset.unwrap_or(0).max(0);
    let limit = args.limit.unwrap_or(200).clamp(1, 1000);
    let where_sql = "WHERE (?1='' OR content LIKE '%'||?1||'%') \
                     AND (?2='' OR category=?2) \
                     AND (?3=-1 OR processed=?3)";
    let total: i64 = connection
        .query_row(
            &format!("SELECT COUNT(*) FROM quick_captures {where_sql}"),
            params![query, category, processed],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    let sql = format!(
        "SELECT id,content,category,processed,processed_at,created_at,\
                COALESCE(updated_at,created_at) \
         FROM quick_captures {where_sql} \
         ORDER BY processed ASC,COALESCE(updated_at,created_at) DESC,created_at DESC \
         LIMIT ?4 OFFSET ?5"
    );
    let mut statement = connection
        .prepare(&sql)
        .map_err(|error| error.to_string())?;
    let items = statement
        .query_map(
            params![query, category, processed, limit, offset],
            map_quick_capture,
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
pub fn quick_capture_update(
    state: State<'_, AppState>,
    input: QuickCaptureUpdateInput,
) -> Result<QuickCaptureItem, String> {
    let content = input.content.trim();
    if content.is_empty() {
        return Err("记录内容不能为空".into());
    }
    let category = validate_quick_capture_category(&input.category)?;
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let changed = connection
        .execute(
            "UPDATE quick_captures \
             SET content=?2,category=?3,updated_at=datetime('now') \
             WHERE id=?1",
            params![input.id, content, category],
        )
        .map_err(|error| error.to_string())?;
    if changed != 1 {
        return Err("快速记录不存在或已被删除".into());
    }
    query_quick_capture(&connection, &input.id)
}

#[tauri::command]
pub fn quick_capture_set_processed(
    state: State<'_, AppState>,
    id: String,
    processed: bool,
) -> Result<QuickCaptureItem, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let changed = connection
        .execute(
            "UPDATE quick_captures \
             SET processed=?2,\
                 processed_at=CASE WHEN ?2=1 THEN datetime('now') ELSE NULL END,\
                 updated_at=datetime('now') \
             WHERE id=?1",
            params![id, i64::from(processed)],
        )
        .map_err(|error| error.to_string())?;
    if changed != 1 {
        return Err("快速记录不存在或已被删除".into());
    }
    query_quick_capture(&connection, &id)
}

#[tauri::command]
pub fn quick_capture_convert_to_todo(
    state: State<'_, AppState>,
    id: String,
) -> Result<String, String> {
    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    let (content, processed): (String, i64) = transaction
        .query_row(
            "SELECT content,processed FROM quick_captures WHERE id=?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "快速记录不存在或已被删除".to_string())?;
    if processed != 0 {
        return Err("该快速记录已经处理，请先恢复为未处理后再转换".into());
    }
    let title = quick_capture_title(&content);
    let todo_id = Uuid::new_v4().to_string();
    transaction
        .execute(
            "INSERT INTO todos(id,title,pinned) VALUES(?1,?2,0)",
            params![todo_id, title],
        )
        .map_err(|error| error.to_string())?;
    transaction
        .execute(
            "INSERT INTO quick_capture_conversions(id,quick_capture_id,target_type,target_id) VALUES(?1,?2,'todo',?3)",
            params![Uuid::new_v4().to_string(), id, todo_id],
        )
        .map_err(|error| error.to_string())?;
    mark_capture_processed(&transaction, &id)?;
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(todo_id)
}

#[tauri::command]
pub fn quick_capture_convert_to_task(
    state: State<'_, AppState>,
    input: QuickCaptureTaskConversionInput,
) -> Result<String, String> {
    if !matches!(
        input.importance.as_str(),
        "low" | "normal" | "high" | "critical"
    ) {
        return Err("任务重要程度无效".into());
    }
    if input.weight <= 0.0 || !input.weight.is_finite() {
        return Err("任务权重必须大于 0".into());
    }
    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    let content = capture_content_for_conversion(&transaction, &input.id)?;
    let stage_project: Option<String> = transaction
        .query_row(
            "SELECT project_id FROM project_stages WHERE id=?1",
            params![input.stage_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    if stage_project.as_deref() != Some(input.project_id.as_str()) {
        return Err("所选阶段不属于目标项目".into());
    }
    let task_id = Uuid::new_v4().to_string();
    transaction
        .execute(
            "INSERT INTO tasks(id,project_id,stage_id,title,description,status,importance,weight,progress) VALUES(?1,?2,?3,?4,?5,'not_started',?6,?7,0)",
            params![task_id, input.project_id, input.stage_id, quick_capture_title(&content), content, input.importance, input.weight],
        )
        .map_err(|error| error.to_string())?;
    record_capture_conversion(&transaction, &input.id, "task", &task_id)?;
    mark_capture_processed(&transaction, &input.id)?;
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(task_id)
}

#[tauri::command]
pub fn quick_capture_convert_to_experiment(
    state: State<'_, AppState>,
    input: QuickCaptureExperimentConversionInput,
) -> Result<String, String> {
    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    let content = capture_content_for_conversion(&transaction, &input.id)?;
    let project_exists: i64 = transaction
        .query_row(
            "SELECT COUNT(*) FROM projects WHERE id=?1",
            params![input.project_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if project_exists != 1 {
        return Err("目标项目不存在".into());
    }
    let title = input
        .title
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| quick_capture_title(&content));
    let summary = content
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .chars()
        .take(180)
        .collect::<String>();
    let experiment_id = Uuid::new_v4().to_string();
    transaction
        .execute(
            "INSERT INTO experiments(id,project_id,title,status,experiment_date,summary,content_json,content_markdown) VALUES(?1,?2,?3,'planned',?4,?5,'[]',?6)",
            params![experiment_id, input.project_id, title, timezone::today(), summary, content],
        )
        .map_err(|error| error.to_string())?;
    record_capture_conversion(&transaction, &input.id, "experiment", &experiment_id)?;
    mark_capture_processed(&transaction, &input.id)?;
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(experiment_id)
}

#[tauri::command]
pub fn quick_capture_convert_to_knowledge_card(
    state: State<'_, AppState>,
    input: QuickCaptureKnowledgeCardConversionInput,
) -> Result<String, String> {
    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    let content = capture_content_for_conversion(&transaction, &input.id)?;
    if let Some(project_id) = input.project_id.as_deref() {
        let exists: i64 = transaction
            .query_row(
                "SELECT COUNT(*) FROM projects WHERE id=?1",
                params![project_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if exists != 1 {
            return Err("目标项目不存在".into());
        }
    }
    let title = input
        .title
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| quick_capture_title(&content));
    let summary = content
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .chars()
        .take(180)
        .collect::<String>();
    let card_id = Uuid::new_v4().to_string();
    transaction
        .execute(
            "INSERT INTO knowledge_cards(id,title,summary,content) VALUES(?1,?2,?3,?4)",
            params![card_id, title, summary, content],
        )
        .map_err(|error| error.to_string())?;
    if let Some(project_id) = input.project_id {
        transaction
            .execute(
                "INSERT INTO knowledge_card_projects(card_id,project_id) VALUES(?1,?2)",
                params![card_id, project_id],
            )
            .map_err(|error| error.to_string())?;
    }
    record_capture_conversion(&transaction, &input.id, "knowledge_card", &card_id)?;
    mark_capture_processed(&transaction, &input.id)?;
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(card_id)
}

#[tauri::command]
pub fn quick_capture_delete(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let _operation = state.operation_guard();
    let pool = state.pool();
    trash::delete_quick_capture(&pool, &id)
}

fn capture_content_for_conversion(connection: &Connection, id: &str) -> Result<String, String> {
    let (content, processed): (String, i64) = connection
        .query_row(
            "SELECT content,processed FROM quick_captures WHERE id=?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "快速记录不存在或已被删除".to_string())?;
    if processed != 0 {
        return Err("该快速记录已经处理，请先恢复为未处理后再转换".into());
    }
    Ok(content)
}

fn record_capture_conversion(
    connection: &Connection,
    capture_id: &str,
    target_type: &str,
    target_id: &str,
) -> Result<(), String> {
    connection
        .execute(
            "INSERT INTO quick_capture_conversions(id,quick_capture_id,target_type,target_id) VALUES(?1,?2,?3,?4)",
            params![Uuid::new_v4().to_string(), capture_id, target_type, target_id],
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn mark_capture_processed(connection: &Connection, id: &str) -> Result<(), String> {
    connection
        .execute(
            "UPDATE quick_captures SET processed=1,processed_at=datetime('now'),updated_at=datetime('now') WHERE id=?1",
            params![id],
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn validate_quick_capture_category(value: &str) -> Result<String, String> {
    let category = value.trim();
    if matches!(
        category,
        "inspiration" | "advisor" | "literature" | "experiment" | "code"
    ) {
        Ok(category.to_string())
    } else {
        Err("快速记录分类无效".into())
    }
}

fn query_quick_capture(connection: &Connection, id: &str) -> Result<QuickCaptureItem, String> {
    connection
        .query_row(
            "SELECT id,content,category,processed,processed_at,created_at,\
                    COALESCE(updated_at,created_at) \
             FROM quick_captures WHERE id=?1",
            params![id],
            map_quick_capture,
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "快速记录不存在或已被删除".to_string())
}

fn map_quick_capture(row: &rusqlite::Row<'_>) -> rusqlite::Result<QuickCaptureItem> {
    Ok(QuickCaptureItem {
        id: row.get(0)?,
        content: row.get(1)?,
        category: row.get(2)?,
        processed: row.get::<_, i64>(3)? != 0,
        processed_at: row.get(4)?,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

fn quick_capture_title(content: &str) -> String {
    let candidate = content
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("快速记录")
        .trim_start_matches(|character: char| {
            matches!(character, '#' | '-' | '*' | '+' | '>' | '`') || character.is_whitespace()
        })
        .trim();
    let title = candidate.chars().take(80).collect::<String>();
    if title.is_empty() {
        "快速记录".into()
    } else {
        title
    }
}

#[tauri::command]
pub fn global_search(
    state: State<'_, AppState>,
    query: String,
    limit: Option<i64>,
) -> Result<Vec<SearchResult>, String> {
    let tokens = query
        .split_whitespace()
        .map(|token| token.replace('"', ""))
        .filter(|token| !token.is_empty())
        .collect::<Vec<_>>();
    if tokens.is_empty() {
        return Ok(Vec::new());
    }

    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let result_limit = limit.unwrap_or(48).clamp(1, 80);
    let group_filters = [
        "entity_type IN ('project','task','experiment','project_file')",
        "entity_type IN ('literature','pdf_text','pdf_annotation','knowledge_card')",
        "entity_type IN ('personal_file','competition','competition_file')",
        "entity_type IN ('mail_message','quick_capture')",
    ];
    let group_count = group_filters.len() as i64;
    let base_group_limit = result_limit / group_count;
    let remainder = result_limit % group_count;

    // Search each product group independently. PDF full-text pages can otherwise
    // dominate the global top-N list and hide projects, files, or mail results.
    if tokens.iter().all(|token| token.chars().count() >= 3) {
        let expression = tokens
            .iter()
            .map(|token| format!("\"{}\"*", token))
            .collect::<Vec<_>>()
            .join(" AND ");
        let mut items = Vec::new();
        for (index, filter) in group_filters.iter().enumerate() {
            let group_limit = base_group_limit + if (index as i64) < remainder { 1 } else { 0 };
            if group_limit == 0 {
                continue;
            }
            let sql = format!(
                "SELECT entity_type,entity_id,title,subtitle,\
                        COALESCE(snippet(global_search_v2,5,'','',' … ',24),''),\
                        action_path,bm25(global_search_v2) \
                 FROM global_search_v2 \
                 WHERE global_search_v2 MATCH ?1 AND {filter} \
                 ORDER BY bm25(global_search_v2) \
                 LIMIT ?2"
            );
            let mut statement = connection
                .prepare(&sql)
                .map_err(|error| error.to_string())?;
            let rows = statement
                .query_map(params![expression, group_limit], |row| {
                    Ok(SearchResult {
                        entity_type: row.get(0)?,
                        entity_id: row.get(1)?,
                        title: row.get(2)?,
                        subtitle: row.get(3)?,
                        snippet: row.get(4)?,
                        action_path: row.get(5)?,
                        score: row.get(6)?,
                    })
                })
                .map_err(|error| error.to_string())?;
            items.extend(
                rows.collect::<Result<Vec<_>, _>>()
                    .map_err(|error| error.to_string())?,
            );
        }
        if !items.is_empty() {
            return Ok(items);
        }
    }

    // The trigram tokenizer does not index one- or two-character terms. Use a
    // bounded LIKE fallback so common Chinese searches such as “阻燃” still work.
    let raw = tokens.join(" ");
    let contains = format!("%{raw}%");
    let prefix = format!("{raw}%");
    let mut items = Vec::new();
    for (index, filter) in group_filters.iter().enumerate() {
        let group_limit = base_group_limit + if (index as i64) < remainder { 1 } else { 0 };
        if group_limit == 0 {
            continue;
        }
        let sql = format!(
            "SELECT entity_type,entity_id,title,subtitle,\
                    CASE WHEN body LIKE ?1 COLLATE NOCASE THEN substr(body,1,220) ELSE '' END,\
                    action_path,0.0 \
             FROM global_search_v2 \
             WHERE (title LIKE ?1 COLLATE NOCASE \
                OR subtitle LIKE ?1 COLLATE NOCASE \
                OR body LIKE ?1 COLLATE NOCASE) \
               AND {filter} \
             ORDER BY CASE \
                        WHEN title LIKE ?2 COLLATE NOCASE THEN 0 \
                        WHEN subtitle LIKE ?2 COLLATE NOCASE THEN 1 \
                        ELSE 2 \
                      END,title \
             LIMIT ?3"
        );
        let mut statement = connection
            .prepare(&sql)
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map(params![contains, prefix, group_limit], |row| {
                Ok(SearchResult {
                    entity_type: row.get(0)?,
                    entity_id: row.get(1)?,
                    title: row.get(2)?,
                    subtitle: row.get(3)?,
                    snippet: row.get(4)?,
                    action_path: row.get(5)?,
                    score: row.get(6)?,
                })
            })
            .map_err(|error| error.to_string())?;
        items.extend(
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|error| error.to_string())?,
        );
    }
    Ok(items)
}

#[tauri::command]
pub fn notifications_list(
    state: State<'_, AppState>,
    unread_first: Option<bool>,
    limit: Option<i64>,
) -> Result<Vec<NotificationItem>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    trash::ensure_notifications(&pool)?;

    let order = if unread_first.unwrap_or(true) {
        "is_read ASC,created_at DESC"
    } else {
        "created_at DESC"
    };
    let sql = format!(
        "SELECT id,title,body,category,is_read,entity_type,entity_id,action_path,created_at \
         FROM notifications ORDER BY {order} LIMIT ?1"
    );
    let mut statement = connection
        .prepare(&sql)
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map(params![limit.unwrap_or(30).clamp(1, 100)], |row| {
            Ok(NotificationItem {
                id: row.get(0)?,
                title: row.get(1)?,
                body: row.get(2)?,
                category: row.get(3)?,
                read: row.get::<_, i64>(4)? != 0,
                entity_type: row.get(5)?,
                entity_id: row.get(6)?,
                action_path: row.get(7)?,
                created_at: row.get(8)?,
            })
        })
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())
}

fn setting_value(connection: &Connection, key: &str, default: &str) -> Result<String, String> {
    connection
        .query_row(
            "SELECT value FROM app_settings WHERE key=?1",
            params![key],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())
        .map(|value| value.unwrap_or_else(|| default.to_string()))
}

#[tauri::command]
pub fn settings_get(state: State<'_, AppState>) -> Result<AppSettings, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let backup_location = {
        let value = setting_value(&connection, "backup_location", "")?;
        if value.is_empty() {
            state
                .data_root()
                .join("backups")
                .to_string_lossy()
                .to_string()
        } else {
            value
        }
    };

    Ok(AppSettings {
        theme: setting_value(&connection, "theme", "light")?,
        font_size: setting_value(&connection, "font_size", "medium")?,
        review_reminder_enabled: setting_value(&connection, "review_reminder_enabled", "false")?
            == "true",
        review_reminder_time: setting_value(&connection, "review_reminder_time", "22:00")?,
        backup_mode: setting_value(&connection, "backup_mode", "manual")?,
        backup_location,
        file_watch_enabled: setting_value(&connection, "file_watch_enabled", "true")? == "true",
        file_watch_interval_minutes: setting_value(
            &connection,
            "file_watch_interval_minutes",
            "5",
        )?
        .parse::<i64>()
        .unwrap_or(5)
        .clamp(1, 1_440),
        release_channel: setting_value(&connection, "release_channel", "stable")?,
        ai_api_key_configured: false,
    })
}

fn validate_settings(settings: &AppSettings) -> Result<(), String> {
    if !matches!(settings.theme.as_str(), "light" | "dark") {
        return Err("主题设置无效".into());
    }
    if !matches!(settings.font_size.as_str(), "small" | "medium" | "large") {
        return Err("界面字号设置无效".into());
    }
    if !matches!(settings.backup_mode.as_str(), "manual" | "daily" | "weekly") {
        return Err("自动备份频率无效".into());
    }
    if !matches!(settings.release_channel.as_str(), "stable" | "preview") {
        return Err("更新通道无效".into());
    }
    NaiveTime::parse_from_str(settings.review_reminder_time.trim(), "%H:%M")
        .map_err(|_| "日复盘提醒时间格式无效".to_string())?;
    if !(1..=1_440).contains(&settings.file_watch_interval_minutes) {
        return Err("文件监控间隔必须在 1 分钟到 24 小时之间".into());
    }
    Ok(())
}

#[tauri::command]
pub fn settings_save(state: State<'_, AppState>, settings: AppSettings) -> Result<(), String> {
    let _operation = state.operation_guard();
    validate_settings(&settings)?;
    if !settings.backup_location.trim().is_empty() {
        let backup_path = PathBuf::from(&settings.backup_location);
        backup::validate_backup_directory(&state.data_root(), &backup_path)?;
        std::fs::create_dir_all(&backup_path)
            .map_err(|error| format!("无法创建备份目录：{error}"))?;
        let probe = backup_path.join(format!(".backup-write-test-{}", Uuid::new_v4()));
        std::fs::write(&probe, b"ok").map_err(|error| format!("备份目录不可写：{error}"))?;
        std::fs::remove_file(probe).map_err(|error| error.to_string())?;
    }

    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    for (key, value) in [
        ("theme", settings.theme),
        ("font_size", settings.font_size),
        (
            "review_reminder_enabled",
            settings.review_reminder_enabled.to_string(),
        ),
        ("review_reminder_time", settings.review_reminder_time),
        ("backup_mode", settings.backup_mode),
        ("backup_location", settings.backup_location),
        (
            "file_watch_enabled",
            settings.file_watch_enabled.to_string(),
        ),
        (
            "file_watch_interval_minutes",
            settings.file_watch_interval_minutes.to_string(),
        ),
        ("release_channel", settings.release_channel),
    ] {
        transaction
            .execute(
                "INSERT INTO app_settings(key,value,updated_at) \
                 VALUES(?1,?2,datetime('now')) \
                 ON CONFLICT(key) DO UPDATE SET \
                   value=excluded.value,updated_at=datetime('now')",
                params![key, value],
            )
            .map_err(|error| error.to_string())?;
    }
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(())
}

#[tauri::command]
pub async fn data_delete_all(
    state: State<'_, AppState>,
    confirmation_text: String,
) -> Result<(), String> {
    if confirmation_text.trim() != "DELETE ALL DATA" {
        return Err("确认口令不正确。请输入 DELETE ALL DATA。".into());
    }
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = state.operation_guard();
        let root = state.data_root();
        let pool = state.pool();
        backup::create_backup(&root, &pool, "pre-data-reset", backup::BackupKind::Manual)?;
        data_reset::delete_all_data(&root, &pool)
    })
    .await
    .map_err(|error| format!("数据清除后台任务异常：{error}"))?
}

#[tauri::command]
pub async fn backup_create(
    state: State<'_, AppState>,
    label: String,
) -> Result<BackupVerificationReport, String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = state.operation_guard();
        let root = state.data_root();
        let pool = state.pool();
        backup::create_backup_with_report(&root, &pool, &label, backup::BackupKind::Manual)
            .map(|(_, report)| report)
    })
    .await
    .map_err(|error| format!("备份后台任务异常：{error}"))?
}

#[tauri::command]
pub fn backup_verify(
    state: State<'_, AppState>,
    archive_path: String,
) -> Result<BackupVerificationReport, String> {
    let _operation = state.operation_guard();
    let root = state.data_root();
    backup::verify_backup(&root, &PathBuf::from(archive_path))
}

#[tauri::command]
pub async fn backup_prepare_restore(
    state: State<'_, AppState>,
    archive_path: String,
) -> Result<(), String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = state.operation_guard();
        let root = state.data_root();
        let pool = state.pool();
        backup::create_backup(&root, &pool, "pre-restore", backup::BackupKind::PreRestore)?;
        backup::prepare_restore(&root, &PathBuf::from(archive_path))
    })
    .await
    .map_err(|error| format!("恢复准备后台任务异常：{error}"))?
}

#[tauri::command]
pub fn trash_list(state: State<'_, AppState>) -> Result<Vec<TrashItem>, String> {
    let _operation = state.operation_guard();
    // Expired items are purged by the background maintenance loop every minute;
    // keep this list read-only so opening the trash never blocks on mass deletion.
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            "SELECT id,entity_type,entity_id,title,original_location,deleted_at,purge_at, \
             MAX(CAST(julianday(date(purge_at,'+8 hours'))-julianday(date('now','+8 hours')) AS INTEGER),0) \
             FROM trash_items ORDER BY deleted_at DESC",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok(TrashItem {
                id: row.get(0)?,
                entity_type: row.get(1)?,
                entity_id: row.get(2)?,
                title: row.get(3)?,
                original_location: row.get(4)?,
                deleted_at: row.get(5)?,
                purge_at: row.get(6)?,
                days_remaining: row.get(7)?,
            })
        })
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn trash_restore_many(
    state: State<'_, AppState>,
    ids: Vec<String>,
) -> Result<(), String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = state.operation_guard();
        let root = state.data_root();
        let pool = state.pool();
        trash::restore_many(&root, &pool, &ids)
    })
    .await
    .map_err(|error| format!("回收站恢复后台任务异常：{error}"))?
}

#[tauri::command]
pub async fn trash_purge_many(state: State<'_, AppState>, ids: Vec<String>) -> Result<(), String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = state.operation_guard();
        let root = state.data_root();
        let pool = state.pool();
        trash::purge_many(&root, &pool, &ids)
    })
    .await
    .map_err(|error| format!("回收站清理后台任务异常：{error}"))?
}

#[tauri::command]
pub fn dashboard_get(state: State<'_, AppState>) -> Result<DashboardData, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let now = timezone::now();
    let today = timezone::today();

    let greeting = match now.hour() {
        0..=5 => "夜深了，注意休息",
        6..=10 => "早上好，先推进最重要的事",
        11..=13 => "中午好，给思路留一点空隙",
        14..=18 => "下午好，继续稳步推进",
        _ => "晚上好，整理今天的进展",
    }
    .to_string();

    let quotes = [
        ("路虽远，行则将至。", "荀子", "修身"),
        ("博观而约取，厚积而薄发。", "苏轼", "稼说送张琥"),
        ("纸上得来终觉浅，绝知此事要躬行。", "陆游", "冬夜读书示子聿"),
        ("山重水复疑无路，柳暗花明又一村。", "陆游", "游山西村"),
    ];
    let quote_source = quotes[(now.ordinal0() as usize) % quotes.len()];
    let quote = QuoteItem {
        text: quote_source.0.into(),
        author: quote_source.1.into(),
        source: quote_source.2.into(),
    };

    let countdowns = query_countdowns(&connection, &today)?;
    let focus_tasks = query_dashboard_tasks(&connection, &today)?;
    let todos = query_dashboard_todos(&connection)?;
    let events = query_dashboard_events(&connection, &today)?;
    let projects = query_dashboard_projects(&connection)?;
    let review = connection
        .query_row(
            "SELECT id,review_date,content,completed_at,updated_at \
             FROM daily_reviews WHERE review_date=?1",
            params![today],
            map_review,
        )
        .optional()
        .map_err(|error| error.to_string())?;

    Ok(DashboardData {
        greeting,
        quote,
        countdowns,
        focus_tasks,
        todos,
        events,
        projects,
        review,
    })
}

fn query_countdowns(connection: &Connection, today: &str) -> Result<Vec<CountdownItem>, String> {
    let mut statement = connection
        .prepare(
            "SELECT id,title,target_date FROM countdowns \
             WHERE target_date>=?1 \
             ORDER BY position,target_date LIMIT 8",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map(params![today], |row| {
            Ok(CountdownItem {
                id: row.get(0)?,
                title: row.get(1)?,
                target_date: row.get(2)?,
            })
        })
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())
}

fn query_dashboard_todos(connection: &Connection) -> Result<Vec<TodoItem>, String> {
    let mut statement = connection
        .prepare(
            "SELECT t.id,t.title,t.pinned,t.completed,t.completed_at,t.created_at,t.updated_at, \
                    CASE WHEN l.todo_id IS NULL THEN 'local' ELSE 'qq' END,l.due_at, \
                    EXISTS(SELECT 1 FROM caldav_todo_pending_writes p WHERE p.todo_id=t.id) \
             FROM todos t LEFT JOIN caldav_todo_links l ON l.todo_id=t.id \
             ORDER BY t.completed ASC, \
               CASE WHEN t.completed=0 THEN t.pinned END DESC, \
               CASE WHEN t.completed=0 THEN t.created_at END ASC, \
               t.completed_at DESC,t.created_at DESC LIMIT 500",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], map_todo)
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())
}

fn query_dashboard_events(
    connection: &Connection,
    today: &str,
) -> Result<Vec<CalendarEvent>, String> {
    let mut statement = connection
        .prepare(
            "SELECT id,title,event_type,start_at,end_at,location,notes,reminder_minutes \
             FROM calendar_events \
             WHERE substr(start_at,1,10)=?1 ORDER BY start_at",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map(params![today], map_event)
        .map_err(|error| error.to_string())?;
    let mut events = rows
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;

    // Mirror the Calendar page: the dashboard must show the *selected* QQ
    // collections as well as local events. The remote cache is read-only here.
    // In particular, a multi-day or all-day event may have started earlier.
    let mut remote = connection
        .prepare(
            "SELECT e.id,e.title,e.start_at,e.end_at,e.location,e.notes,e.all_day
         FROM caldav_events e
         JOIN caldav_accounts a ON a.id=e.account_id AND a.enabled=1
         JOIN caldav_collections c ON c.account_id=e.account_id
             AND c.calendar_url=e.calendar_url AND c.enabled=1 AND c.is_present=1
         WHERE substr(e.start_at,1,10)<=?1
           AND (CASE WHEN e.all_day=1 AND e.end_at IS NOT NULL
                 THEN substr(e.end_at,1,10)>?1
                 ELSE substr(COALESCE(e.end_at,e.start_at),1,10)>=?1 END)
         ORDER BY e.start_at,e.title",
        )
        .map_err(|error| error.to_string())?;
    let remote_rows = remote
        .query_map([today], |row| {
            Ok(CalendarEvent {
                id: row.get(0)?,
                title: row.get(1)?,
                event_type: "QQ 日历".into(),
                start_at: row.get(2)?,
                end_at: row.get(3)?,
                location: row.get(4)?,
                notes: row.get(5)?,
                reminder_minutes: None,
                source: Some("qq".into()),
                all_day: row.get::<_, i64>(6)? != 0,
            })
        })
        .map_err(|error| error.to_string())?;
    events.extend(
        remote_rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?,
    );
    events.sort_by(|a, b| {
        b.all_day
            .cmp(&a.all_day)
            .then_with(|| a.start_at.cmp(&b.start_at))
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(events)
}

fn query_dashboard_projects(connection: &Connection) -> Result<Vec<ProjectSummary>, String> {
    let mut statement = connection
        .prepare(
            "SELECT p.id,p.name,p.status, \
               (SELECT name FROM project_stages s WHERE s.id=p.current_stage_id), \
               p.progress,p.planned_end_date, \
               (SELECT MIN(due_at) FROM tasks t \
                WHERE t.project_id=p.id \
                  AND t.status NOT IN ('completed','cancelled') \
                  AND due_at IS NOT NULL), \
               p.blocked_count,p.priority,p.pinned,p.description,p.updated_at \
             FROM projects p WHERE p.status='active' \
             ORDER BY p.pinned DESC,p.blocked_count DESC, \
               CASE WHEN p.planned_end_date IS NULL THEN 1 ELSE 0 END, \
               p.planned_end_date,p.priority DESC LIMIT 20",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], map_project)
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())
}

fn map_project(row: &rusqlite::Row<'_>) -> rusqlite::Result<ProjectSummary> {
    Ok(ProjectSummary {
        id: row.get(0)?,
        name: row.get(1)?,
        status: row.get(2)?,
        current_stage: row.get(3)?,
        progress: row.get(4)?,
        planned_end_date: row.get(5)?,
        nearest_deadline: row.get(6)?,
        blocked_count: row.get(7)?,
        priority: row.get(8)?,
        pinned: row.get::<_, i64>(9)? != 0,
        description: row.get(10)?,
        updated_at: row.get(11)?,
    })
}

fn map_task(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskItem> {
    Ok(TaskItem {
        id: row.get(0)?,
        project_id: row.get(1)?,
        parent_id: row.get(2)?,
        stage_id: row.get(3)?,
        stage_name: row.get(4)?,
        title: row.get(5)?,
        description: row.get(6)?,
        status: row.get(7)?,
        importance: row.get(8)?,
        due_at: row.get(9)?,
        estimated_minutes: row.get(10)?,
        weight: row.get(11)?,
        progress: row.get(12)?,
        dependency_blocked: row.get::<_, i64>(13)? != 0,
        created_at: row.get(14)?,
        updated_at: row.get(15)?,
    })
}

fn map_todo(row: &rusqlite::Row<'_>) -> rusqlite::Result<TodoItem> {
    Ok(TodoItem {
        id: row.get(0)?,
        title: row.get(1)?,
        pinned: row.get::<_, i64>(2)? != 0,
        completed: row.get::<_, i64>(3)? != 0,
        completed_at: row.get(4)?,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
        source: row.get(7)?,
        due_at: row.get(8)?,
        pending_sync: row.get::<_, i64>(9)? != 0,
    })
}

fn map_event(row: &rusqlite::Row<'_>) -> rusqlite::Result<CalendarEvent> {
    Ok(CalendarEvent {
        id: row.get(0)?,
        title: row.get(1)?,
        event_type: row.get(2)?,
        start_at: row.get(3)?,
        end_at: row.get(4)?,
        location: row.get(5)?,
        notes: row.get(6)?,
        reminder_minutes: row.get(7)?,
        source: None,
        all_day: false,
    })
}

fn map_review(row: &rusqlite::Row<'_>) -> rusqlite::Result<DailyReview> {
    Ok(DailyReview {
        id: row.get(0)?,
        review_date: row.get(1)?,
        content: row.get(2)?,
        completed_at: row.get(3)?,
        updated_at: row.get(4)?,
    })
}

fn query_dashboard_tasks(connection: &Connection, today: &str) -> Result<Vec<TaskItem>, String> {
    let sql = "SELECT t.id,t.project_id,t.parent_id,t.stage_id,s.name,t.title, \
                 t.description,t.status,t.importance,t.due_at,t.estimated_minutes, \
                 t.weight,t.progress, \
                 EXISTS(SELECT 1 FROM task_dependencies d \
                        JOIN tasks p2 ON p2.id=d.depends_on_task_id \
                        WHERE d.task_id=t.id \
                          AND p2.status NOT IN ('completed','cancelled')), \
                 t.created_at,t.updated_at \
               FROM tasks t \
               JOIN projects p ON p.id=t.project_id \
               LEFT JOIN project_stages s ON s.id=t.stage_id \
               LEFT JOIN daily_focus_tasks f ON f.task_id=t.id AND f.focus_date=?1 \
               WHERE p.status IN ('active','paused') \
                 AND t.status NOT IN ('completed','cancelled') \
                 AND (f.task_id IS NOT NULL OR NOT EXISTS(SELECT 1 FROM daily_focus_tasks x WHERE x.focus_date=?1)) \
               ORDER BY CASE WHEN f.task_id IS NOT NULL THEN 0 ELSE 1 END, \
                 f.position, \
                 CASE t.importance WHEN 'critical' THEN 0 WHEN 'high' THEN 1 WHEN 'normal' THEN 2 ELSE 3 END, \
                 CASE WHEN t.status='blocked' THEN 1 ELSE 0 END, \
                 CASE WHEN t.due_at IS NULL THEN 1 ELSE 0 END,t.due_at,p.priority DESC,t.updated_at DESC \
               LIMIT 3";
    let mut statement = connection.prepare(sql).map_err(|error| error.to_string())?;
    let rows = statement
        .query_map(params![today], map_task)
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())
}
