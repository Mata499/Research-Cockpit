use crate::{
    commands::files,
    db::DbPool,
    models::*,
    services::{diagnostics, export, timezone},
    state::AppState,
};
use chrono::{NaiveDate, NaiveDateTime, Timelike};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use std::collections::HashSet;
use tauri::State;
use uuid::Uuid;

const TASK_SELECT: &str = "SELECT t.id,t.project_id,t.parent_id,t.stage_id,s.name,\
    t.title,t.description,t.status,t.importance,t.due_at,t.estimated_minutes,\
    t.weight,t.progress,\
    EXISTS(SELECT 1 FROM task_dependencies d JOIN tasks p ON p.id=d.depends_on_task_id \
      WHERE d.task_id=t.id AND p.status<>'completed'),\
    t.created_at,t.updated_at \
    FROM tasks t LEFT JOIN project_stages s ON s.id=t.stage_id";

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

fn validate_date(value: &str, label: &str) -> Result<String, String> {
    let value = value.trim();
    NaiveDate::parse_from_str(value, "%Y-%m-%d").map_err(|_| format!("{label}格式无效"))?;
    Ok(value.to_string())
}

fn validate_event_input(
    title: &str,
    start_at: &str,
    end_at: Option<&str>,
    reminder_minutes: Option<i64>,
) -> Result<(), String> {
    if title.trim().is_empty() {
        return Err("日程名称不能为空".into());
    }
    if title.chars().count() > 120 {
        return Err("日程名称不能超过 120 个字符".into());
    }
    let start = NaiveDateTime::parse_from_str(start_at, "%Y-%m-%dT%H:%M:%S")
        .map_err(|_| "日程开始时间格式无效".to_string())?;
    if let Some(end_at) = end_at.filter(|value| !value.trim().is_empty()) {
        let end = NaiveDateTime::parse_from_str(end_at, "%Y-%m-%dT%H:%M:%S")
            .map_err(|_| "日程结束时间格式无效".to_string())?;
        if end <= start {
            return Err("日程结束时间必须晚于开始时间".into());
        }
    }
    if let Some(minutes) = reminder_minutes {
        if !(0..=10_080).contains(&minutes) {
            return Err("提醒时间必须在 0 分钟到 7 天之间".into());
        }
    }
    Ok(())
}

#[tauri::command]
pub fn daily_focus_get(state: State<'_, AppState>, date: String) -> Result<DailyFocusPlan, String> {
    let focus_date = validate_date(&date, "重点日期")?;
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;

    let tasks = {
        let mut statement = connection
            .prepare(&format!(
                "{TASK_SELECT} JOIN daily_focus_tasks f ON f.task_id=t.id \
                 WHERE f.focus_date=?1 ORDER BY f.position"
            ))
            .map_err(|error| error.to_string())?;
        let tasks = statement
            .query_map(params![&focus_date], map_task)
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        tasks
    };

    let selected_ids = tasks
        .iter()
        .map(|task| task.id.as_str())
        .collect::<HashSet<_>>();
    let candidates = {
        let mut statement = connection
            .prepare(&format!(
                "{TASK_SELECT} JOIN projects p ON p.id=t.project_id \
                 WHERE p.status IN ('active','paused') \
                   AND t.status NOT IN ('completed','cancelled') \
                 ORDER BY \
                   CASE t.importance WHEN 'critical' THEN 0 WHEN 'high' THEN 1 \
                     WHEN 'normal' THEN 2 ELSE 3 END, \
                   CASE WHEN t.status='blocked' THEN 1 ELSE 0 END, \
                   CASE WHEN t.due_at IS NULL THEN 1 ELSE 0 END, \
                   t.due_at,p.priority DESC,t.updated_at DESC \
                 LIMIT 30"
            ))
            .map_err(|error| error.to_string())?;
        let candidates = statement
            .query_map([], map_task)
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?
            .into_iter()
            .filter(|task| !selected_ids.contains(task.id.as_str()))
            .take(12)
            .collect::<Vec<_>>();
        candidates
    };

    Ok(DailyFocusPlan {
        focus_date,
        confirmed: !tasks.is_empty(),
        tasks,
        candidates,
    })
}

#[tauri::command]
pub fn daily_focus_save(
    state: State<'_, AppState>,
    input: DailyFocusSaveInput,
) -> Result<DailyFocusPlan, String> {
    let _operation = state.operation_guard();
    let focus_date = validate_date(&input.focus_date, "重点日期")?;
    if input.task_ids.len() > 3 {
        return Err("今日重点最多选择 3 个任务".into());
    }
    let unique = input.task_ids.iter().collect::<HashSet<_>>();
    if unique.len() != input.task_ids.len() {
        return Err("今日重点不能包含重复任务".into());
    }

    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    validate_focus_tasks(&transaction, &input.task_ids)?;
    transaction
        .execute(
            "DELETE FROM daily_focus_tasks WHERE focus_date=?1",
            params![&focus_date],
        )
        .map_err(|error| error.to_string())?;
    transaction
        .execute(
            "UPDATE tasks SET is_focus=0,focus_date=NULL WHERE focus_date=?1",
            params![&focus_date],
        )
        .map_err(|error| error.to_string())?;
    for (position, task_id) in input.task_ids.iter().enumerate() {
        transaction
            .execute(
                "INSERT INTO daily_focus_tasks(focus_date,task_id,position) \
                 VALUES(?1,?2,?3)",
                params![&focus_date, task_id, position as i64],
            )
            .map_err(|error| error.to_string())?;
        transaction
            .execute(
                "UPDATE tasks SET is_focus=1,focus_date=?2 WHERE id=?1",
                params![task_id, &focus_date],
            )
            .map_err(|error| error.to_string())?;
    }
    transaction.commit().map_err(|error| error.to_string())?;
    diagnostics::record_log(
        &pool,
        "info",
        "daily_focus",
        "更新今日三件事",
        serde_json::json!({"date": &focus_date, "taskCount": input.task_ids.len()}),
    );
    drop(_operation);
    daily_focus_get(state, focus_date)
}

fn validate_focus_tasks(transaction: &Transaction<'_>, task_ids: &[String]) -> Result<(), String> {
    for task_id in task_ids {
        let valid: i64 = transaction
            .query_row(
                "SELECT COUNT(*) FROM tasks t \
                 JOIN projects p ON p.id=t.project_id \
                 WHERE t.id=?1 \
                   AND t.status NOT IN ('completed','cancelled') \
                   AND p.status IN ('active','paused')",
                params![task_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if valid == 0 {
            return Err("重点任务不存在、已完成，或所属项目不可编辑".into());
        }
    }
    Ok(())
}

#[tauri::command]
pub fn project_choices(state: State<'_, AppState>) -> Result<Vec<ProjectChoice>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            "SELECT id,name,status FROM projects \
             WHERE status<>'cancelled' \
             ORDER BY status='active' DESC,name COLLATE NOCASE",
        )
        .map_err(|error| error.to_string())?;
    let choices = statement
        .query_map([], |row| {
            Ok(ProjectChoice {
                id: row.get(0)?,
                name: row.get(1)?,
                status: row.get(2)?,
            })
        })
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    Ok(choices)
}

#[tauri::command]
pub fn calendar_event_update(
    state: State<'_, AppState>,
    input: CalendarEventUpdateInput,
) -> Result<(), String> {
    let _operation = state.operation_guard();
    validate_event_input(
        &input.title,
        &input.start_at,
        input.end_at.as_deref(),
        input.reminder_minutes,
    )?;
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let changed = connection
        .execute(
            "UPDATE calendar_events SET \
               title=?2,event_type=?3,start_at=?4,end_at=?5,location=?6,notes=?7,\
               reminder_minutes=?8,reminder_sent=0,updated_at=datetime('now') \
             WHERE id=?1",
            params![
                &input.id,
                input.title.trim(),
                input.event_type.trim(),
                &input.start_at,
                &input.end_at,
                input.location.trim(),
                &input.notes,
                input.reminder_minutes,
            ],
        )
        .map_err(|error| error.to_string())?;
    if changed != 1 {
        return Err("日程不存在或已被删除".into());
    }
    Ok(())
}

#[tauri::command]
pub fn calendar_event_delete(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let _operation = state.operation_guard();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let changed = connection
        .execute("DELETE FROM calendar_events WHERE id=?1", params![id])
        .map_err(|error| error.to_string())?;
    if changed != 1 {
        return Err("日程不存在或已被删除".into());
    }
    Ok(())
}

#[tauri::command]
pub fn reminders_due(state: State<'_, AppState>) -> Result<Vec<DueReminder>, String> {
    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    let now = timezone::now();
    let now_text = now.format("%Y-%m-%dT%H:%M:%S").to_string();
    let today = now.format("%Y-%m-%d").to_string();
    let mut due = Vec::new();

    let events = {
        let mut statement = transaction
            .prepare(
                "SELECT id,title,start_at,location FROM calendar_events \
                 WHERE reminder_sent=0 \
                   AND reminder_minutes IS NOT NULL \
                   AND datetime(start_at,'-'||reminder_minutes||' minutes')<=datetime(?1) \
                   AND datetime(start_at)>=datetime(?1,'-1 day') \
                 ORDER BY start_at LIMIT 20",
            )
            .map_err(|error| error.to_string())?;
        let events = statement
            .query_map(params![&now_text], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        events
    };

    for (event_id, title, start_at, location) in events {
        let notification_id = Uuid::new_v4().to_string();
        let body = if location.trim().is_empty() {
            format!("开始时间：{}", start_at.replace('T', " "))
        } else {
            format!("{} · {}", start_at.replace('T', " "), location)
        };
        transaction
            .execute(
                "INSERT INTO notifications(\
                   id,title,body,category,entity_type,entity_id,action_path\
                 ) VALUES(?1,?2,?3,'calendar','calendar_event',?4,'/calendar')",
                params![&notification_id, &title, &body, &event_id],
            )
            .map_err(|error| error.to_string())?;
        transaction
            .execute(
                "UPDATE calendar_events SET reminder_sent=1 WHERE id=?1",
                params![&event_id],
            )
            .map_err(|error| error.to_string())?;
    }

    let (enabled, reminder_time): (String, String) = transaction
        .query_row(
            "SELECT \
               COALESCE((SELECT value FROM app_settings WHERE key='review_reminder_enabled'),'false'),\
               COALESCE((SELECT value FROM app_settings WHERE key='review_reminder_time'),'22:00')",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|error| error.to_string())?;
    let current_minutes = i64::from(now.hour()) * 60 + i64::from(now.minute());
    let configured_minutes = reminder_time.split_once(':').and_then(|(hour, minute)| {
        Some(hour.parse::<i64>().ok()? * 60 + minute.parse::<i64>().ok()?)
    });
    let reminder_due = configured_minutes
        .map(|minutes| current_minutes >= minutes)
        .unwrap_or(false);
    if enabled == "true" && reminder_due {
        let last_date: String = transaction
            .query_row(
                "SELECT COALESCE((SELECT value FROM app_settings \
                 WHERE key='review_reminder_last_date'),'')",
                [],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        let completed: i64 = transaction
            .query_row(
                "SELECT COUNT(*) FROM daily_reviews \
                 WHERE review_date=?1 AND completed_at IS NOT NULL",
                params![&today],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if last_date != today && completed == 0 {
            let notification_id = Uuid::new_v4().to_string();
            let title = "今天还没有完成日复盘".to_string();
            let body = "花几分钟记录今天的进展、问题和下一步。".to_string();
            transaction
                .execute(
                    "INSERT INTO notifications(\
                       id,title,body,category,entity_type,action_path\
                     ) VALUES(?1,?2,?3,'review','daily_review','/reviews')",
                    params![&notification_id, &title, &body],
                )
                .map_err(|error| error.to_string())?;
            transaction
                .execute(
                    "INSERT INTO app_settings(key,value,updated_at) \
                     VALUES('review_reminder_last_date',?1,datetime('now')) \
                     ON CONFLICT(key) DO UPDATE SET \
                       value=excluded.value,updated_at=datetime('now')",
                    params![&today],
                )
                .map_err(|error| error.to_string())?;
        }
    }

    let pending_notifications = {
        let mut statement = transaction
            .prepare(
                r#"
SELECT id,title,body,category,action_path
FROM notifications
WHERE delivered_at IS NULL
  AND category IN ('calendar','review','mail')
ORDER BY created_at
LIMIT 50
"#,
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map([], |row| {
                Ok(DueReminder {
                    notification_id: row.get(0)?,
                    title: row.get(1)?,
                    body: row.get(2)?,
                    category: row.get(3)?,
                    action_path: row.get(4)?,
                })
            })
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        drop(statement);
        rows
    };
    due.extend(pending_notifications);

    transaction.commit().map_err(|error| error.to_string())?;
    Ok(due)
}

fn mark_notifications_delivered(pool: &DbPool, ids: &[String]) -> Result<i64, String> {
    let normalized = ids
        .iter()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .take(100)
        .collect::<HashSet<_>>();
    if normalized.is_empty() {
        return Ok(0);
    }
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    let mut changed = 0i64;
    for id in normalized {
        changed += transaction
            .execute(
                "UPDATE notifications SET delivered_at=datetime('now') \
                 WHERE id=?1 AND delivered_at IS NULL \
                   AND category IN ('calendar','review','mail')",
                params![id],
            )
            .map_err(|error| error.to_string())? as i64;
    }
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(changed)
}

#[tauri::command]
pub fn notifications_mark_delivered(
    state: State<'_, AppState>,
    ids: Vec<String>,
) -> Result<i64, String> {
    mark_notifications_delivered(&state.pool(), &ids)
}

#[tauri::command]
pub fn notification_mark_read(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    connection
        .execute(
            "UPDATE notifications SET is_read=1 WHERE id=?1",
            params![id],
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn notifications_mark_all_read(state: State<'_, AppState>) -> Result<i64, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    connection
        .execute("UPDATE notifications SET is_read=1 WHERE is_read=0", [])
        .map(|value| value as i64)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn countdowns_list(state: State<'_, AppState>) -> Result<Vec<CountdownItem>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare("SELECT id,title,target_date FROM countdowns ORDER BY position,target_date")
        .map_err(|error| error.to_string())?;
    let items = statement
        .query_map([], |row| {
            Ok(CountdownItem {
                id: row.get(0)?,
                title: row.get(1)?,
                target_date: row.get(2)?,
            })
        })
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    Ok(items)
}

#[tauri::command]
pub fn countdown_create(
    state: State<'_, AppState>,
    input: CountdownCreateInput,
) -> Result<String, String> {
    let title = input.title.trim();
    if title.is_empty() {
        return Err("倒计时名称不能为空".into());
    }
    if title.chars().count() > 80 {
        return Err("倒计时名称不能超过 80 个字符".into());
    }
    let target_date = validate_date(&input.target_date, "目标日期")?;
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let id = Uuid::new_v4().to_string();
    connection
        .execute(
            "INSERT INTO countdowns(id,title,target_date,position) \
             VALUES(?1,?2,?3,COALESCE((SELECT MAX(position)+1 FROM countdowns),0))",
            params![&id, title, &target_date],
        )
        .map_err(|error| error.to_string())?;
    Ok(id)
}

#[tauri::command]
pub fn countdown_update(
    state: State<'_, AppState>,
    input: CountdownUpdateInput,
) -> Result<(), String> {
    let title = input.title.trim();
    if title.is_empty() {
        return Err("倒计时名称不能为空".into());
    }
    if title.chars().count() > 80 {
        return Err("倒计时名称不能超过 80 个字符".into());
    }
    let target_date = validate_date(&input.target_date, "目标日期")?;
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let changed = connection
        .execute(
            "UPDATE countdowns SET title=?2,target_date=?3 WHERE id=?1",
            params![&input.id, title, &target_date],
        )
        .map_err(|error| error.to_string())?;
    if changed != 1 {
        return Err("倒计时不存在".into());
    }
    Ok(())
}

#[tauri::command]
pub fn countdown_delete(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let changed = connection
        .execute("DELETE FROM countdowns WHERE id=?1", params![id])
        .map_err(|error| error.to_string())?;
    if changed != 1 {
        return Err("倒计时不存在".into());
    }
    Ok(())
}

#[tauri::command]
pub fn literature_project_ids(
    state: State<'_, AppState>,
    literature_id: String,
) -> Result<Vec<String>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            "SELECT project_id FROM literature_projects \
             WHERE literature_id=?1 ORDER BY project_id",
        )
        .map_err(|error| error.to_string())?;
    let project_ids = statement
        .query_map(params![literature_id], |row| row.get::<_, String>(0))
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    Ok(project_ids)
}

#[tauri::command]
pub fn project_literature_list(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Vec<ProjectLiteratureFile>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let project_exists: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM projects WHERE id=?1",
            params![&project_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if project_exists == 0 {
        return Err("科研项目不存在".into());
    }

    let mut statement = connection
        .prepare(
            "SELECT l.id,l.title,l.first_author,l.year,l.journal,l.file_path,l.updated_at,
                    l.folder_id,f.name \
             FROM literature l \
             JOIN literature_projects lp ON lp.literature_id=l.id \
             LEFT JOIN literature_folders f ON f.id=l.folder_id \
             WHERE lp.project_id=?1 \
             ORDER BY l.title COLLATE NOCASE,l.id",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map(params![project_id], |row| {
            let file_path = row.get::<_, Option<String>>(5)?;
            Ok(ProjectLiteratureFile {
                id: row.get(0)?,
                title: row.get(1)?,
                first_author: row.get(2)?,
                year: row.get(3)?,
                journal: row.get(4)?,
                file_available: file_path.is_some_and(|value| !value.trim().is_empty()),
                updated_at: row.get(6)?,
                folder_id: row.get(7)?,
                folder_name: row.get(8)?,
            })
        })
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn literature_project_unlink(
    state: State<'_, AppState>,
    literature_id: String,
    project_id: String,
) -> Result<(), String> {
    let _operation = state.operation_guard();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let changed = connection
        .execute(
            "DELETE FROM literature_projects WHERE literature_id=?1 AND project_id=?2",
            params![literature_id, project_id],
        )
        .map_err(|error| error.to_string())?;
    if changed != 1 {
        return Err("文献关联不存在或已被取消".into());
    }
    Ok(())
}

#[tauri::command]
pub fn literature_projects_set(
    state: State<'_, AppState>,
    input: LiteratureProjectsSetInput,
) -> Result<(), String> {
    let _operation = state.operation_guard();
    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    let exists: i64 = transaction
        .query_row(
            "SELECT COUNT(*) FROM literature WHERE id=?1",
            params![&input.literature_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if exists == 0 {
        return Err("文献不存在".into());
    }
    validate_project_ids(&transaction, &input.project_ids)?;
    transaction
        .execute(
            "DELETE FROM literature_projects WHERE literature_id=?1",
            params![&input.literature_id],
        )
        .map_err(|error| error.to_string())?;
    let unique_projects = input.project_ids.iter().collect::<HashSet<_>>();
    for project_id in unique_projects {
        transaction
            .execute(
                "INSERT INTO literature_projects(literature_id,project_id) VALUES(?1,?2)",
                params![&input.literature_id, project_id],
            )
            .map_err(|error| error.to_string())?;
    }
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn knowledge_card_update(
    state: State<'_, AppState>,
    input: KnowledgeCardUpdateInput,
) -> Result<(), String> {
    let _operation = state.operation_guard();
    if input.title.trim().is_empty() {
        return Err("知识卡片标题不能为空".into());
    }
    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    validate_project_ids(&transaction, &input.project_ids)?;
    let changed = transaction
        .execute(
            "UPDATE knowledge_cards SET \
               title=?2,summary=?3,content=?4,updated_at=datetime('now') \
             WHERE id=?1",
            params![
                &input.id,
                input.title.trim(),
                &input.summary,
                &input.content
            ],
        )
        .map_err(|error| error.to_string())?;
    if changed != 1 {
        return Err("知识卡片不存在".into());
    }

    transaction
        .execute(
            "DELETE FROM knowledge_card_tags WHERE card_id=?1",
            params![&input.id],
        )
        .map_err(|error| error.to_string())?;
    let tags = input
        .tags
        .iter()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .collect::<HashSet<_>>();
    for tag in tags {
        let existing: Option<String> = transaction
            .query_row("SELECT id FROM tags WHERE name=?1", params![tag], |row| {
                row.get(0)
            })
            .optional()
            .map_err(|error| error.to_string())?;
        let tag_id = existing.unwrap_or_else(|| Uuid::new_v4().to_string());
        transaction
            .execute(
                "INSERT OR IGNORE INTO tags(id,name) VALUES(?1,?2)",
                params![&tag_id, tag],
            )
            .map_err(|error| error.to_string())?;
        transaction
            .execute(
                "INSERT INTO knowledge_card_tags(card_id,tag_id) VALUES(?1,?2)",
                params![&input.id, &tag_id],
            )
            .map_err(|error| error.to_string())?;
    }

    transaction
        .execute(
            "DELETE FROM knowledge_card_projects WHERE card_id=?1",
            params![&input.id],
        )
        .map_err(|error| error.to_string())?;
    let unique_projects = input.project_ids.iter().collect::<HashSet<_>>();
    for project_id in unique_projects {
        transaction
            .execute(
                "INSERT INTO knowledge_card_projects(card_id,project_id) VALUES(?1,?2)",
                params![&input.id, project_id],
            )
            .map_err(|error| error.to_string())?;
    }
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn knowledge_card_delete(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let _operation = state.operation_guard();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let changed = connection
        .execute("DELETE FROM knowledge_cards WHERE id=?1", params![id])
        .map_err(|error| error.to_string())?;
    if changed != 1 {
        return Err("知识卡片不存在".into());
    }
    Ok(())
}

fn validate_project_ids(
    transaction: &Transaction<'_>,
    project_ids: &[String],
) -> Result<(), String> {
    for project_id in project_ids.iter().collect::<HashSet<_>>() {
        let exists: i64 = transaction
            .query_row(
                "SELECT COUNT(*) FROM projects WHERE id=?1",
                params![project_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if exists == 0 {
            return Err("关联的科研项目不存在".into());
        }
    }
    Ok(())
}

fn start_export_record(
    connection: &Connection,
    kind: &str,
    project_id: Option<&str>,
    label: &str,
) -> Result<String, String> {
    let id = Uuid::new_v4().to_string();
    connection
        .execute(
            "INSERT INTO export_records(id,export_kind,project_id,label,status) \
             VALUES(?1,?2,?3,?4,'running')",
            params![&id, kind, project_id, label],
        )
        .map_err(|error| error.to_string())?;
    Ok(id)
}

fn finish_export_record(
    connection: &Connection,
    id: &str,
    path: &str,
    warning: Option<&str>,
) -> Result<(), String> {
    let status = if warning.is_some() {
        "completed_with_warning"
    } else {
        "completed"
    };
    connection
        .execute(
            "UPDATE export_records SET \
               file_path=?2,status=?3,warning_message=?4,completed_at=datetime('now') \
             WHERE id=?1",
            params![id, path, status, warning.unwrap_or_default()],
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn fail_export_record(connection: &Connection, id: &str, error: &str) {
    let _ = connection.execute(
        "UPDATE export_records SET \
           status='failed',error_message=?2,completed_at=datetime('now') \
         WHERE id=?1",
        params![id, error],
    );
}

#[tauri::command]
pub fn data_export(
    state: State<'_, AppState>,
    input: DataExportInput,
) -> Result<ExportResult, String> {
    let _operation = state.operation_guard();
    if !matches!(input.export_kind.as_str(), "full_data" | "project_data") {
        return Err("数据导出类型无效".into());
    }
    if input.export_kind == "project_data"
        && input
            .project_id
            .as_deref()
            .map(str::is_empty)
            .unwrap_or(true)
    {
        return Err("项目数据导出必须选择科研项目".into());
    }

    let root = state.data_root();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let record_id = start_export_record(
        &connection,
        &input.export_kind,
        input.project_id.as_deref(),
        "data export",
    )?;
    let result = if input.export_kind == "full_data" {
        export::export_full_data(&root, &pool)
    } else {
        export::export_project_data(
            &root,
            &pool,
            input.project_id.as_deref().unwrap_or_default(),
        )
    };
    match result {
        Ok(path) => {
            let path_text = path.to_string_lossy().to_string();
            finish_export_record(&connection, &record_id, &path_text, None)?;
            Ok(ExportResult {
                id: record_id,
                export_kind: input.export_kind,
                file_path: path_text,
                fallback_path: None,
                warning: None,
            })
        }
        Err(error) => {
            fail_export_record(&connection, &record_id, &error);
            Err(error)
        }
    }
}

#[tauri::command]
pub fn project_report_export(
    state: State<'_, AppState>,
    input: ProjectReportExportInput,
) -> Result<ExportResult, String> {
    let _operation = state.operation_guard();
    let kind = match input.template.as_str() {
        "formal" => "project_report_formal",
        "review" => "project_report_review",
        _ => return Err("项目报告模板无效".into()),
    };
    let root = state.data_root();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let record_id =
        start_export_record(&connection, kind, Some(&input.project_id), "project report")?;
    match export::export_project_report(&root, &pool, &input.project_id, &input.template) {
        Ok((path, fallback, warning)) => {
            let path_text = path.to_string_lossy().to_string();
            finish_export_record(&connection, &record_id, &path_text, warning.as_deref())?;
            Ok(ExportResult {
                id: record_id,
                export_kind: kind.into(),
                file_path: path_text,
                fallback_path: fallback.map(|value| value.to_string_lossy().to_string()),
                warning,
            })
        }
        Err(error) => {
            fail_export_record(&connection, &record_id, &error);
            Err(error)
        }
    }
}

#[tauri::command]
pub fn export_records_list(
    state: State<'_, AppState>,
    limit: Option<i64>,
) -> Result<Vec<ExportRecord>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            "SELECT id,export_kind,project_id,label,file_path,status,warning_message,\
               error_message,created_at,completed_at \
             FROM export_records ORDER BY created_at DESC LIMIT ?1",
        )
        .map_err(|error| error.to_string())?;
    let records = statement
        .query_map(params![limit.unwrap_or(50).clamp(1, 200)], |row| {
            Ok(ExportRecord {
                id: row.get(0)?,
                export_kind: row.get(1)?,
                project_id: row.get(2)?,
                label: row.get(3)?,
                file_path: row.get(4)?,
                status: row.get(5)?,
                warning_message: row.get(6)?,
                error_message: row.get(7)?,
                created_at: row.get(8)?,
                completed_at: row.get(9)?,
            })
        })
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    Ok(records)
}

#[tauri::command]
pub fn system_health_get(state: State<'_, AppState>) -> Result<SystemHealthReport, String> {
    diagnostics::run(&state.data_root(), &state.pool())
}

#[tauri::command]
pub fn system_health_cleanup(
    state: State<'_, AppState>,
    target: String,
) -> Result<HealthCleanupResult, String> {
    let _operation = state.operation_guard();
    let _pdf_lease = if target == "ocr_cache" {
        Some(
            state
                .task_coordinator()
                .begin(None, "OCR 缓存清理", "pdf-text".to_string())?,
        )
    } else {
        None
    };
    diagnostics::cleanup(&state.data_root(), &state.pool(), &target)
}

#[tauri::command]
pub fn diagnostics_export(state: State<'_, AppState>) -> Result<ExportResult, String> {
    let _operation = state.operation_guard();
    let root = state.data_root();
    let pool = state.pool();
    let report = diagnostics::run(&root, &pool)?;
    let connection = pool.get().map_err(|error| error.to_string())?;
    let record_id = start_export_record(&connection, "diagnostics", None, "system diagnostics")?;
    match export::export_diagnostics(&root, &pool, &report) {
        Ok(path) => {
            let path_text = path.to_string_lossy().to_string();
            finish_export_record(&connection, &record_id, &path_text, None)?;
            Ok(ExportResult {
                id: record_id,
                export_kind: "diagnostics".into(),
                file_path: path_text,
                fallback_path: None,
                warning: None,
            })
        }
        Err(error) => {
            fail_export_record(&connection, &record_id, &error);
            Err(error)
        }
    }
}

#[tauri::command]
pub fn managed_files_scan_all(state: State<'_, AppState>) -> Result<i64, String> {
    let _operation = state.operation_guard();
    files::sync_all_external_changes(&state.data_root(), &state.pool())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::create_pool;

    #[test]
    fn validates_event_time_order() {
        assert!(validate_event_input(
            "会议",
            "2026-08-05T09:00:00",
            Some("2026-08-05T10:00:00"),
            Some(30),
        )
        .is_ok());
        assert!(validate_event_input(
            "会议",
            "2026-08-05T10:00:00",
            Some("2026-08-05T09:00:00"),
            Some(30),
        )
        .is_err());
    }

    #[test]
    fn accepts_valid_daily_focus_tasks() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let pool = create_pool(directory.path()).expect("database pool");
        let connection = pool.get().expect("connection");
        connection
            .execute(
                "INSERT INTO projects(id,name,status,storage_name) \
                 VALUES('p','P','active','p')",
                [],
            )
            .expect("project");
        connection
            .execute(
                "INSERT INTO project_stages(id,project_id,name,weight,position) \
                 VALUES('s','p','阶段',1,0)",
                [],
            )
            .expect("stage");
        for index in 0..3 {
            connection
                .execute(
                    "INSERT INTO tasks(id,project_id,stage_id,title) \
                     VALUES(?1,'p','s',?2)",
                    params![format!("t{index}"), format!("T{index}")],
                )
                .expect("task");
        }
        drop(connection);
        let mut connection = pool.get().expect("connection");
        let transaction = connection.transaction().expect("transaction");
        validate_focus_tasks(&transaction, &["t0".into(), "t1".into(), "t2".into()])
            .expect("valid focus");
        transaction.commit().expect("commit");
    }

    #[test]
    fn delivered_ack_is_deduplicated_and_only_updates_pending_notifications() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let pool = create_pool(directory.path()).expect("database pool");
        let connection = pool.get().expect("connection");
        connection
            .execute(
                "INSERT INTO notifications(id,title,body,category) VALUES('n1','A','A','calendar')",
                [],
            )
            .expect("insert pending notification");
        connection
            .execute(
                "INSERT INTO notifications(id,title,body,category,delivered_at) \
                 VALUES('n2','B','B','mail',datetime('now'))",
                [],
            )
            .expect("insert delivered notification");
        drop(connection);

        let changed = mark_notifications_delivered(
            &pool,
            &["n1".into(), "n1".into(), "n2".into(), "missing".into()],
        )
        .expect("mark delivered");
        assert_eq!(changed, 1);

        let connection = pool.get().expect("connection after ack");
        let pending: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM notifications WHERE id='n1' AND delivered_at IS NULL",
                [],
                |row| row.get(0),
            )
            .expect("pending count");
        assert_eq!(pending, 0);
    }
}
