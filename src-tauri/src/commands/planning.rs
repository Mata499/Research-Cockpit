use crate::{models::*, state::AppState};
use chrono::NaiveDate;
use rusqlite::{params, OptionalExtension};
use tauri::State;
use uuid::Uuid;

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

fn map_review(row: &rusqlite::Row<'_>) -> rusqlite::Result<DailyReview> {
    Ok(DailyReview {
        id: row.get(0)?,
        review_date: row.get(1)?,
        content: row.get(2)?,
        completed_at: row.get(3)?,
        updated_at: row.get(4)?,
    })
}

#[tauri::command]
pub fn todo_create(state: State<'_, AppState>, input: TodoCreateInput) -> Result<TodoItem, String> {
    let title = input.title.trim();
    if title.is_empty() {
        return Err("待办内容不能为空".into());
    }
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let id = Uuid::new_v4().to_string();
    connection
        .execute(
            "INSERT INTO todos(id,title,pinned) VALUES(?1,?2,?3)",
            params![id, title, i64::from(input.pinned)],
        )
        .map_err(|error| error.to_string())?;
    query_todo(&connection, &id)
}

#[tauri::command]
pub fn todo_toggle(
    state: State<'_, AppState>,
    id: String,
    completed: bool,
) -> Result<TodoItem, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let changed = connection
        .execute(
            "UPDATE todos
             SET completed=?2,
                 completed_at=CASE WHEN ?2=1 THEN datetime('now') ELSE NULL END,
                 updated_at=datetime('now')
             WHERE id=?1",
            params![id, i64::from(completed)],
        )
        .map_err(|error| error.to_string())?;
    if changed != 1 {
        return Err("待办事项不存在或已被删除".into());
    }
    query_todo(&connection, &id)
}

#[tauri::command]
pub fn todo_set_pinned(
    state: State<'_, AppState>,
    id: String,
    pinned: bool,
) -> Result<TodoItem, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let changed = connection
        .execute(
            "UPDATE todos
             SET pinned=?2,updated_at=datetime('now')
             WHERE id=?1 AND completed=0",
            params![id, i64::from(pinned)],
        )
        .map_err(|error| error.to_string())?;
    if changed != 1 {
        return Err("只有未完成的待办可以置顶".into());
    }
    query_todo(&connection, &id)
}

#[tauri::command]
pub fn todo_delete(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let tx = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    tx.execute(
        "INSERT OR IGNORE INTO caldav_todo_ignored(account_id,calendar_url,remote_uid,recurrence_id)
         SELECT account_id,calendar_url,remote_uid,recurrence_id FROM caldav_todo_links WHERE todo_id=?1",
        params![id],
    ).map_err(|error| error.to_string())?;
    let changed = tx
        .execute("DELETE FROM todos WHERE id=?1", params![id])
        .map_err(|error| error.to_string())?;
    if changed != 1 {
        return Err("待办事项不存在或已被删除".into());
    }
    tx.commit().map_err(|error| error.to_string())?;
    Ok(())
}

pub(super) fn query_todo(connection: &rusqlite::Connection, id: &str) -> Result<TodoItem, String> {
    connection
        .query_row(
            "SELECT t.id,t.title,t.pinned,t.completed,t.completed_at,t.created_at,t.updated_at,
                    CASE WHEN l.todo_id IS NULL THEN 'local' ELSE 'qq' END,l.due_at,
                      EXISTS(SELECT 1 FROM caldav_todo_pending_writes p WHERE p.todo_id=t.id)
             FROM todos t LEFT JOIN caldav_todo_links l ON l.todo_id=t.id WHERE t.id=?1",
            params![id],
            map_todo,
        )
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn daily_review_get(
    state: State<'_, AppState>,
    date: String,
) -> Result<Option<DailyReview>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|e| e.to_string())?;
    connection
        .query_row(
            "SELECT id,review_date,content,completed_at,updated_at
             FROM daily_reviews WHERE review_date=?1",
            params![date],
            map_review,
        )
        .optional()
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn daily_review_upsert(
    state: State<'_, AppState>,
    input: DailyReviewInput,
) -> Result<DailyReview, String> {
    let review_date = input.review_date.trim();
    NaiveDate::parse_from_str(review_date, "%Y-%m-%d")
        .map_err(|_| "复盘日期格式无效，应为 YYYY-MM-DD".to_string())?;
    let pool = state.pool();
    let connection = pool.get().map_err(|e| e.to_string())?;
    let id = Uuid::new_v4().to_string();
    connection
        .execute(
            "INSERT INTO daily_reviews(id,review_date,content,completed_at)
             VALUES(?1,?2,?3,CASE WHEN ?4=1 THEN datetime('now') ELSE NULL END)
             ON CONFLICT(review_date) DO UPDATE SET
               content=excluded.content,
               completed_at=CASE
                 WHEN ?4=1 THEN COALESCE(daily_reviews.completed_at,datetime('now'))
                 ELSE NULL
               END,
               updated_at=datetime('now')",
            params![id, review_date, input.content, i64::from(input.completed)],
        )
        .map_err(|e| e.to_string())?;
    connection
        .query_row(
            "SELECT id,review_date,content,completed_at,updated_at
             FROM daily_reviews WHERE review_date=?1",
            params![review_date],
            map_review,
        )
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn daily_reviews_index(state: State<'_, AppState>) -> Result<Vec<ReviewIndexItem>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|e| e.to_string())?;
    let mut statement = connection
        .prepare(
            "SELECT review_date,completed_at IS NOT NULL
             FROM daily_reviews ORDER BY review_date",
        )
        .map_err(|e| e.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok(ReviewIndexItem {
                review_date: row.get(0)?,
                completed: row.get::<_, i64>(1)? != 0,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

fn validate_achievement_date(value: &str) -> Result<(), String> {
    NaiveDate::parse_from_str(value.trim(), "%Y-%m-%d")
        .map(|_| ())
        .map_err(|_| "成果完成日期格式无效".to_string())
}

#[tauri::command]
pub fn achievements_list(state: State<'_, AppState>) -> Result<Vec<Achievement>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            "SELECT a.id,a.project_id,p.name,a.title,a.summary,a.details,a.completed_at
             FROM achievements a
             LEFT JOIN projects p ON p.id=a.project_id
             ORDER BY a.completed_at DESC,a.created_at DESC",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok(Achievement {
                id: row.get(0)?,
                project_id: row.get(1)?,
                project_name: row.get(2)?,
                title: row.get(3)?,
                summary: row.get(4)?,
                details: row.get(5)?,
                completed_at: row.get(6)?,
            })
        })
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn achievement_update(
    state: State<'_, AppState>,
    input: AchievementUpdateInput,
) -> Result<(), String> {
    let _operation = state.operation_guard();
    let title = input.title.trim();
    if title.is_empty() {
        return Err("成果标题不能为空".into());
    }
    validate_achievement_date(&input.completed_at)?;
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let changed = connection
        .execute(
            "UPDATE achievements
             SET title=?2,summary=?3,details=?4,completed_at=?5
             WHERE id=?1",
            params![
                input.id,
                title,
                input.summary.trim(),
                input.details.trim(),
                input.completed_at.trim(),
            ],
        )
        .map_err(|error| error.to_string())?;
    if changed != 1 {
        return Err("成果不存在".into());
    }
    Ok(())
}

#[tauri::command]
pub fn achievement_delete(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let _operation = state.operation_guard();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let changed = connection
        .execute("DELETE FROM achievements WHERE id=?1", params![id])
        .map_err(|error| error.to_string())?;
    if changed != 1 {
        return Err("成果不存在".into());
    }
    Ok(())
}
