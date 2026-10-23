//! QQ CalDAV account commands, selected collections and guarded remote writes.
use crate::{
    services::{caldav, credential_store, timezone},
    state::AppState,
};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::State;
use uuid::Uuid;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QqCalendarAccount {
    pub id: String,
    pub email: String,
    pub last_synced_at: Option<String>,
    pub last_error: String,
    pub event_count: i64,
    pub auto_sync_enabled: bool,
    pub todo_sync_enabled: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QqCalendarCollection {
    pub calendar_url: String,
    pub display_name: String,
    pub enabled: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QqCalendarSyncResult {
    pub imported: usize,
    /// Existing QQ Todo mirrors in GRC after this sync (not all calendar events).
    pub todo_count: usize,
    pub skipped_recurring: usize,
    pub calendar_count: usize,
    pub diagnostic: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCalendarEvent {
    pub id: String,
    pub title: String,
    pub event_type: String,
    pub start_at: String,
    pub end_at: Option<String>,
    pub location: String,
    pub notes: String,
    pub reminder_minutes: Option<i64>,
    pub source: String,
    pub all_day: bool,
    pub account_id: String,
    pub calendar_url: String,
    pub editable: bool,
}

fn valid_qq_email(email: &str) -> bool {
    let (user, domain) = match email.split_once('@') {
        Some(result) => result,
        None => return false,
    };
    !user.trim().is_empty()
        && !user.chars().any(char::is_whitespace)
        && matches!(
            domain.to_ascii_lowercase().as_str(),
            "qq.com" | "foxmail.com" | "vip.qq.com"
        )
}

fn stable_id(account_id: &str, event: &caldav::RemoteEvent) -> String {
    let mut hasher = Sha256::new();
    for segment in [
        account_id,
        &event.calendar_url,
        &event.uid,
        &event.recurrence_id,
    ] {
        hasher.update((segment.len() as u64).to_be_bytes());
        hasher.update(segment.as_bytes());
    }
    format!(
        "qq:{}",
        hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    )
}

fn apply_events(
    state: &AppState,
    account_id: &str,
    data: &caldav::FetchResult,
) -> Result<(), String> {
    // All-or-nothing snapshot replacement: network and parsing must succeed first.
    let pool = state.pool();
    let mut connection = pool.get().map_err(|e| e.to_string())?;
    let transaction = connection.transaction().map_err(|e| e.to_string())?;
    // Do not wipe a previously successful cache when a provider silently
    // returns an empty but HTTP-successful snapshot.
    if !data.events.is_empty() && data.skipped_recurring == 0 && !data.incomplete {
        transaction
            .execute(
                "DELETE FROM caldav_events WHERE account_id=?1 AND calendar_url IN (
                SELECT calendar_url FROM caldav_collections
                WHERE account_id=?1 AND enabled=1 AND is_present=1
            )",
                params![account_id],
            )
            .map_err(|e| e.to_string())?;
    }
    for event in &data.events {
        let id = stable_id(account_id, event);
        transaction.execute(
            "INSERT INTO caldav_events(id,account_id,calendar_url,remote_uid,recurrence_id,title,start_at,end_at,location,notes,all_day,resource_href,remote_etag,remote_completed)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)
             ON CONFLICT(account_id,calendar_url,remote_uid,recurrence_id) DO UPDATE SET
             title=excluded.title,start_at=excluded.start_at,end_at=excluded.end_at,
             location=excluded.location,notes=excluded.notes,all_day=excluded.all_day,
             resource_href=excluded.resource_href,remote_etag=excluded.remote_etag,
             remote_completed=excluded.remote_completed",
            params![id,account_id,event.calendar_url,event.uid,event.recurrence_id,event.title,
                    event.start_at,event.end_at,event.location,event.notes,event.all_day as i64,
                    event.resource_href,event.etag,event.completed.map(i64::from)],
        ).map_err(|e|e.to_string())?;
    }
    // Keep calendar cache and Todo mirror in one DB transaction. A failed
    // fetch/parser does not import or change any tasks.
    if todo_mirror_enabled(&transaction, account_id)? {
        mirror_cached_qq_todos(&transaction, account_id)?;
    }
    let warning = if data.events.is_empty() {
        format!(
            "本次同步读取到 0 项（{}）。如 QQ 网页端有日程，请反馈此诊断信息；已保留旧缓存。",
            data.diagnostic
        )
    } else if data.incomplete {
        format!(
            "QQ 日历有部分资源无法读取，本次为不完整同步（{}）；已保留旧缓存。",
            data.diagnostic
        )
    } else if data.skipped_recurring > 0 {
        format!(
            "QQ 日历有 {} 条周期日程未展开，已保留旧缓存。",
            data.skipped_recurring
        )
    } else {
        String::new()
    };
    let pending_count: i64 = transaction
        .query_row(
            "SELECT COUNT(*) FROM caldav_todo_pending_writes p
         JOIN caldav_todo_links l ON l.todo_id=p.todo_id WHERE l.account_id=?1",
            [account_id],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    let warning = if pending_count > 0 {
        let pending_notice = format!(
            "{pending_count} 条 QQ 待办写入已被服务器接受，但最新 CalDAV 读取仍未确认状态；GRC 暂保留本地完成状态。请稍后重新同步，如持续未确认请检查 QQ 网页端。"
        );
        if warning.is_empty() {
            pending_notice
        } else {
            format!("{warning}；{pending_notice}")
        }
    } else {
        warning
    };
    let changed=transaction.execute("UPDATE caldav_accounts SET last_synced_at=?2,last_attempt_at=?2,last_error=?3 WHERE id=?1",
        params![account_id,timezone::rfc3339(),warning]).map_err(|e|e.to_string())?;
    if changed != 1 {
        return Err("日历账户已被移除".into());
    }
    transaction.commit().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn calendar_accounts_list(
    state: State<'_, AppState>,
) -> Result<Vec<QqCalendarAccount>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|e| e.to_string())?;
    let mut statement = connection
        .prepare(
            "SELECT a.id,a.email,a.last_synced_at,a.last_error,COUNT(e.id),a.auto_sync_enabled,a.todo_sync_enabled
         FROM caldav_accounts a
         LEFT JOIN caldav_events e ON e.account_id=a.id
             AND (
               NOT EXISTS(SELECT 1 FROM caldav_collections c0 WHERE c0.account_id=a.id)
               OR EXISTS(SELECT 1 FROM caldav_collections c
                         WHERE c.account_id=a.id AND c.calendar_url=e.calendar_url
                               AND c.enabled=1 AND c.is_present=1)
             )
         GROUP BY a.id ORDER BY a.created_at DESC",
        )
        .map_err(|e| e.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok(QqCalendarAccount {
                id: row.get(0)?,
                email: row.get(1)?,
                last_synced_at: row.get(2)?,
                last_error: row.get(3)?,
                event_count: row.get(4)?,
                auto_sync_enabled: row.get::<_, i64>(5)? != 0,
                todo_sync_enabled: row.get::<_, i64>(6)? != 0,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

fn load_collections(
    state: &AppState,
    account_id: &str,
) -> Result<Vec<QqCalendarCollection>, String> {
    let pool = state.pool();
    let conn = pool.get().map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare(
            "SELECT calendar_url, display_name, enabled FROM caldav_collections
         WHERE account_id=?1 AND is_present=1 ORDER BY display_name COLLATE NOCASE, calendar_url",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([account_id], |row| {
            Ok(QqCalendarCollection {
                calendar_url: row.get(0)?,
                display_name: row.get(1)?,
                enabled: row.get::<_, i64>(2)? != 0,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// Persist names and preserve user toggles; brand new collections are off if
/// this account already had a saved selection.
fn save_discovered(
    state: &AppState,
    account_id: &str,
    discovered: &[caldav::CalendarCollection],
) -> Result<(), String> {
    let pool = state.pool();
    let mut conn = pool.get().map_err(|e| e.to_string())?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let existing: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM caldav_collections WHERE account_id=?1",
            [account_id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    let initial_enabled = if existing == 0 { 1 } else { 0 };
    tx.execute(
        "UPDATE caldav_collections SET is_present=0 WHERE account_id=?1",
        [account_id],
    )
    .map_err(|e| e.to_string())?;
    for collection in discovered {
        tx.execute(
            "INSERT INTO caldav_collections(account_id,calendar_url,display_name,enabled,is_present)
             VALUES(?1,?2,?3,?4,1)
             ON CONFLICT(account_id,calendar_url) DO UPDATE SET
               display_name=excluded.display_name,is_present=1",
            params![account_id,collection.url,collection.display_name,initial_enabled]
        ).map_err(|e|e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())
}

fn selected_urls(state: &AppState, account_id: &str) -> Result<Vec<String>, String> {
    let pool = state.pool();
    let conn = pool.get().map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare(
            "SELECT calendar_url FROM caldav_collections
         WHERE account_id=?1 AND enabled=1 AND is_present=1",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([account_id], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn calendar_collections_list(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<Vec<QqCalendarCollection>, String> {
    load_collections(&state, &account_id)
}

async fn refresh_collections_internal(
    state: &AppState,
    account_id: &str,
) -> Result<Vec<QqCalendarCollection>, String> {
    let (email, target) = {
        let pool = state.pool();
        let conn = pool.get().map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT email,credential_target FROM caldav_accounts WHERE id=?1",
            [account_id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .map_err(|_| "QQ 日历账户不存在".to_string())?
    };
    let password =
        credential_store::read(&target)?.ok_or("Windows 凭据不存在，请重新连接 QQ 日历")?;
    let collections = caldav::discover_collections(&email, &password).await?;
    save_discovered(state, account_id, &collections)?;
    load_collections(state, account_id)
}

#[tauri::command]
pub async fn calendar_collections_refresh(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<Vec<QqCalendarCollection>, String> {
    refresh_collections_internal(&state, &account_id).await
}

#[tauri::command]
pub fn calendar_collections_set_selected(
    state: State<'_, AppState>,
    account_id: String,
    selected_urls: Vec<String>,
) -> Result<Vec<QqCalendarCollection>, String> {
    let pool = state.pool();
    let mut conn = pool.get().map_err(|e| e.to_string())?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let mut stmt = tx
        .prepare("SELECT calendar_url FROM caldav_collections WHERE account_id=?1 AND is_present=1")
        .map_err(|e| e.to_string())?;
    let known: HashSet<String> = stmt
        .query_map([&account_id], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<HashSet<_>, _>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);
    let chosen: HashSet<String> = selected_urls.into_iter().collect();
    if known.is_empty() {
        return Err("未发现日历集合，请先刷新集合列表".into());
    }
    if !chosen.is_subset(&known) {
        return Err("选中的日历集合已过期，请刷新列表后重试".into());
    }
    for url in &known {
        tx.execute(
            "UPDATE caldav_collections SET enabled=?3 WHERE account_id=?1 AND calendar_url=?2",
            params![account_id, url, i64::from(chosen.contains(url))],
        )
        .map_err(|e| e.to_string())?;
    }
    // Deselecting only clears the local QQ mirror, never remote QQ content.
    tx.execute(
        "DELETE FROM caldav_events WHERE account_id=?1 AND NOT EXISTS (
        SELECT 1 FROM caldav_collections c WHERE c.account_id=?1
            AND c.calendar_url=caldav_events.calendar_url AND c.enabled=1 AND c.is_present=1
    )",
        [&account_id],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    load_collections(&state, &account_id)
}

#[tauri::command]
pub async fn calendar_account_connect(
    state: State<'_, AppState>,
    email: String,
    authorization_code: String,
) -> Result<QqCalendarSyncResult, String> {
    let email = email.trim().to_ascii_lowercase();
    if !valid_qq_email(&email) {
        return Err("请输入有效的 QQ 邮箱地址（@qq.com 或 @foxmail.com）".into());
    }
    if authorization_code.trim().is_empty() {
        return Err("请输入 QQ 邮箱 CalDAV 授权码".into());
    }
    if authorization_code.len() > 2048 {
        return Err("授权码过长".into());
    }
    {
        let pool = state.pool();
        let conn = pool.get().map_err(|e| e.to_string())?;
        let exists: Option<String> = conn
            .query_row(
                "SELECT id FROM caldav_accounts WHERE email=?1",
                [&email],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if exists.is_some() {
            return Err("此 QQ 日历账户已添加，请使用选择日历集合功能".into());
        }
    }
    // Connect and discover only: no full resource scan until user has picked calendars.
    let collections = caldav::discover_collections(&email, &authorization_code).await?;
    let account_id = Uuid::new_v4().to_string();
    let target = format!("GResearchCockpit/calendar/{account_id}");
    credential_store::write(&target, &email, &authorization_code)?;
    let saved = (|| {
        let pool = state.pool();
        let conn = pool.get().map_err(|e| e.to_string())?;
        conn.execute("INSERT INTO caldav_accounts(id,email,server_url,credential_target) VALUES(?1,?2,'https://dav.qq.com/calendar/',?3)",
                     params![account_id,email,target]).map_err(|e|e.to_string())?;
        save_discovered(&state, &account_id, &collections)
    })();
    if let Err(error) = saved {
        let pool = state.pool();
        if let Ok(conn) = pool.get() {
            let _ = conn.execute("DELETE FROM caldav_accounts WHERE id=?1", [&account_id]);
        }
        let _ = credential_store::delete(&target);
        return Err(error);
    }
    Ok(QqCalendarSyncResult {
        imported: 0,
        todo_count: 0,
        skipped_recurring: 0,
        calendar_count: collections.len(),
        diagnostic: "账户已连接，请选择需要同步的日历集合".into(),
    })
}

// A single guard serializes manual/automatic syncing and remote writes.
// Do not hold a blocking MutexGuard over .await in a Tauri command.
static CALDAV_BUSY: AtomicBool = AtomicBool::new(false);
struct CaldavGuard;
impl CaldavGuard {
    fn acquire() -> Result<Self, String> {
        CALDAV_BUSY
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
            .map_err(|_| "QQ 日历正在同步或保存，请稍后重试".to_string())?;
        Ok(Self)
    }
}
impl Drop for CaldavGuard {
    fn drop(&mut self) {
        CALDAV_BUSY.store(false, Ordering::Release);
    }
}

pub async fn sync_account_internal(
    state: &AppState,
    account_id: &str,
) -> Result<QqCalendarSyncResult, String> {
    let _guard = CaldavGuard::acquire()?;
    sync_account_unlocked(state, account_id).await
}

async fn sync_account_unlocked(
    state: &AppState,
    account_id: &str,
) -> Result<QqCalendarSyncResult, String> {
    let (email, target) = {
        let pool = state.pool();
        let conn = pool.get().map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT email,credential_target FROM caldav_accounts WHERE id=?1",
            [&account_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .map_err(|_| "未找到 QQ 日历账户".to_string())?
    };
    {
        let pool = state.pool();
        let conn = pool.get().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE caldav_accounts SET last_attempt_at=?2 WHERE id=?1",
            params![account_id, timezone::rfc3339()],
        )
        .map_err(|e| e.to_string())?;
    }
    let result = async {
        // Discovery is lightweight and also refreshes names and existence flags.
        refresh_collections_internal(state, account_id).await?;
        let urls = selected_urls(state, account_id)?;
        if urls.is_empty() {
            return Ok(caldav::FetchResult {
                events: vec![],
                skipped_recurring: 0,
                calendar_count: 0,
                diagnostic: "未选中任何日历集合，本次未读取远程日程".into(),
                incomplete: false,
            });
        }
        let password =
            credential_store::read(&target)?.ok_or("Windows 凭据不存在，请删除账户后重新连接")?;
        caldav::fetch_selected(&email, &password, &urls).await
    }
    .await;
    match result {
        Ok(data) => {
            apply_events(state, account_id, &data)?;
            let todo_count: i64 = {
                let pool = state.pool();
                let conn = pool.get().map_err(|e| e.to_string())?;
                conn.query_row(
                    "SELECT COUNT(*) FROM caldav_todo_links WHERE account_id=?1",
                    [account_id],
                    |row| row.get(0),
                )
                .map_err(|e| e.to_string())?
            };
            Ok(QqCalendarSyncResult {
                imported: data.events.len(),
                todo_count: todo_count as usize,
                skipped_recurring: data.skipped_recurring,
                calendar_count: data.calendar_count,
                diagnostic: data.diagnostic,
            })
        }
        Err(error) => {
            let pool = state.pool();
            if let Ok(conn) = pool.get() {
                let _ = conn.execute(
                    "UPDATE caldav_accounts SET last_error=?2 WHERE id=?1",
                    params![account_id, error],
                );
            }
            Err(error)
        }
    }
}

#[tauri::command]
pub async fn calendar_account_sync(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<QqCalendarSyncResult, String> {
    sync_account_internal(&state, &account_id).await
}

pub fn accounts_due(state: &AppState) -> Result<Vec<String>, String> {
    let pool = state.pool();
    let conn = pool.get().map_err(|e| e.to_string())?;
    let mut statement=conn.prepare("SELECT id FROM caldav_accounts WHERE enabled=1 AND auto_sync_enabled=1 AND
        (last_attempt_at IS NULL OR datetime(last_attempt_at) < datetime('now','-5 minutes'))
        AND (
          NOT EXISTS(SELECT 1 FROM caldav_collections c0 WHERE c0.account_id=caldav_accounts.id)
          OR EXISTS (SELECT 1 FROM caldav_collections c WHERE c.account_id=caldav_accounts.id AND c.enabled=1 AND c.is_present=1)
        )")
        .map_err(|e|e.to_string())?;
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn calendar_account_delete(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<(), String> {
    let pool = state.pool();
    let conn = pool.get().map_err(|e| e.to_string())?;
    let target: String = conn
        .query_row(
            "SELECT credential_target FROM caldav_accounts WHERE id=?1",
            [&account_id],
            |row| row.get(0),
        )
        .map_err(|_| "QQ 日历账户不存在".to_string())?;
    credential_store::delete(&target)?;
    let mut conn = conn;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "DELETE FROM todos WHERE id IN (SELECT todo_id FROM caldav_todo_links WHERE account_id=?1)",
        [&account_id],
    )
    .map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM caldav_accounts WHERE id=?1", [&account_id])
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn calendar_remote_events_list(
    state: State<'_, AppState>,
    date: String,
) -> Result<Vec<RemoteCalendarEvent>, String> {
    if chrono::NaiveDate::parse_from_str(&date, "%Y-%m-%d").is_err() {
        return Err("日期格式无效".into());
    }
    let pool = state.pool();
    let conn = pool.get().map_err(|e| e.to_string())?;
    let mut statement=conn.prepare(
        "SELECT e.id,e.title,e.start_at,e.end_at,e.location,e.notes,e.all_day,e.account_id,e.calendar_url,e.resource_href,e.remote_etag,e.recurrence_id,e.remote_uid
         FROM caldav_events e JOIN caldav_accounts a ON a.id=e.account_id
         LEFT JOIN caldav_collections c ON c.account_id=e.account_id AND c.calendar_url=e.calendar_url
         WHERE a.enabled=1 AND (
            (c.enabled=1 AND c.is_present=1)
            OR NOT EXISTS(SELECT 1 FROM caldav_collections c0 WHERE c0.account_id=a.id)
         ) AND substr(e.start_at,1,10)<=?1
           AND (CASE WHEN e.all_day=1 AND e.end_at IS NOT NULL
                 THEN substr(e.end_at,1,10)>?1
                 ELSE substr(COALESCE(e.end_at,e.start_at),1,10)>=?1 END)
         ORDER BY e.start_at,e.title"
    ).map_err(|e|e.to_string())?;
    let rows = statement
        .query_map([date], |row| {
            Ok(RemoteCalendarEvent {
                id: row.get(0)?,
                title: row.get(1)?,
                event_type: "QQ 日历".into(),
                start_at: row.get(2)?,
                end_at: row.get(3)?,
                location: row.get(4)?,
                notes: row.get(5)?,
                reminder_minutes: None,
                source: "qq".into(),
                all_day: row.get::<_, i64>(6)? != 0,
                account_id: row.get(7)?,
                calendar_url: row.get(8)?,
                editable: !row.get::<_, String>(9)?.is_empty()
                    && !row.get::<_, String>(10)?.is_empty()
                    && row.get::<_, String>(11)?.is_empty()
                    && !row.get::<_, String>(12)?.starts_with("todo:"),
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

// Remote writes are explicitly online-only. A successful HTTP PUT/DELETE is
// never automatically retried if the subsequent cache refresh fails.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QqWriteEventInput {
    pub account_id: String,
    pub calendar_url: String,
    pub title: String,
    pub start_at: String,
    pub end_at: Option<String>,
    pub location: String,
    pub notes: String,
    pub all_day: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QqWriteResult {
    pub synced: bool,
    pub warning: String,
}

fn credentials_for_collection(
    state: &AppState,
    account_id: &str,
    calendar_url: &str,
) -> Result<(String, String), String> {
    let pool = state.pool();
    let conn = pool.get().map_err(|e| e.to_string())?;
    let (email, target): (String, String) = conn
        .query_row(
            "SELECT a.email,a.credential_target FROM caldav_accounts a
         JOIN caldav_collections c ON c.account_id=a.id
         WHERE a.id=?1 AND a.enabled=1 AND c.calendar_url=?2
           AND c.enabled=1 AND c.is_present=1",
            params![account_id, calendar_url],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|_| "目标日历集合未启用，请重新选择 QQ 日历集合".to_string())?;
    let password =
        credential_store::read(&target)?.ok_or("找不到 CalDAV 授权码，请重新连接账户")?;
    Ok((email, password))
}

fn fields(input: &QqWriteEventInput) -> caldav::WriteFields {
    caldav::WriteFields {
        title: input.title.clone(),
        start_at: input.start_at.clone(),
        end_at: input.end_at.clone(),
        location: input.location.clone(),
        notes: input.notes.clone(),
        all_day: input.all_day,
    }
}

fn remote_record(
    state: &AppState,
    id: &str,
) -> Result<(String, String, String, String, String, String), String> {
    let pool = state.pool();
    let conn = pool.get().map_err(|e| e.to_string())?;
    conn.query_row(
        "SELECT e.account_id,e.calendar_url,e.resource_href,e.remote_uid,e.remote_etag,e.recurrence_id
         FROM caldav_events e JOIN caldav_collections c ON c.account_id=e.account_id
           AND c.calendar_url=e.calendar_url AND c.enabled=1 AND c.is_present=1
         WHERE e.id=?1",[id],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?)))
       .map_err(|_|"此 QQ 日程不存在或所在集合已禁用，请先同步".to_string())
}

async fn after_remote_write(state: &AppState, account_id: &str) -> QqWriteResult {
    match sync_account_unlocked(state,account_id).await {
        Ok(_) => QqWriteResult{synced:true,warning:String::new()},
        Err(error) => QqWriteResult{synced:false,
            warning:format!("QQ 服务器已保存操作，但 GRC 缓存刷新失败：{error}。请稍后点击“立即同步”，不要重复提交。")},
    }
}

/// Whether the user opted in to local VTODO mirroring. Never uploads tasks.
fn todo_mirror_enabled(conn: &rusqlite::Connection, account_id: &str) -> Result<bool, String> {
    conn.query_row(
        "SELECT todo_sync_enabled FROM caldav_accounts WHERE id=?1",
        [account_id],
        |row| row.get::<_, i64>(0),
    )
    .map(|value| value != 0)
    .map_err(|e| e.to_string())
}

/// EVminders stores reminders as ordinary VEVENT calendar events with a
/// leading Emoji; do not mistake unmarked calendar events for Todo items.
/// Strip only an explicit leading status marker, preserving the rest of the title.
fn marked_event_todo(title: &str) -> Option<(bool, &str)> {
    let title = title.trim_start();
    // Put longer variation-selector sequences first.
    const MARKERS: [(&str, bool); 9] = [
        ("✔️", true),
        ("☑️", true),
        ("✅", true),
        ("✔", true),
        ("☑", true),
        ("✓", true),
        ("⭕️", false),
        ("⭕", false),
        ("🔘", false),
    ];
    MARKERS.iter().find_map(|(marker, completed)| {
        let rest = title.strip_prefix(*marker)?;
        let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '：' || c == ':');
        if rest.is_empty() {
            None
        } else {
            Some((*completed, rest))
        }
    })
}

/// Reconcile by remote (account, collection, UID, recurrence), NOT by title.
/// Include VTODO and Emoji-prefixed VEVENT. This also reads previously cached
/// VEVENT rows, so existing QQ calendars do not require a fresh network fetch.
/// Preserve local pinned/completion changes until QQ really changes its state.
/// This reconciliation only reads QQ; remote completion writes are handled
/// separately by calendar_qq_todo_toggle. Never touches Apple Reminders.
fn mirror_cached_qq_todos(conn: &rusqlite::Connection, account_id: &str) -> Result<usize, String> {
    let mut stmt = conn
        .prepare(
            "SELECT e.id,e.calendar_url,e.remote_uid,e.recurrence_id,e.title,
                e.start_at,e.end_at,e.remote_completed
         FROM caldav_events e
         WHERE e.account_id=?1
           AND (NOT EXISTS(SELECT 1 FROM caldav_collections c0 WHERE c0.account_id=e.account_id)
                OR EXISTS(SELECT 1 FROM caldav_collections c
                          WHERE c.account_id=e.account_id AND c.calendar_url=e.calendar_url
                          AND c.enabled=1 AND c.is_present=1))",
        )
        .map_err(|e| e.to_string())?;
    let records = stmt
        .query_map([account_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<i64>>(7)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut mirrored = 0usize;
    for record in records {
        let (
            remote_id,
            calendar_url,
            remote_uid,
            recurrence_id,
            remote_title,
            start_at,
            end_at,
            remote_status,
        ) = record.map_err(|e| e.to_string())?;
        let (title, due, status) = if remote_uid.starts_with("todo:") {
            // In VTODO, DUE takes precedence over DTSTART.
            let title = remote_title
                .strip_prefix("提醒 · ")
                .unwrap_or(&remote_title);
            (
                title,
                end_at
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&start_at),
                remote_status,
            )
        } else if let Some((completed, clean_title)) = marked_event_todo(&remote_title) {
            // VEVENT starts on the task's day; DTEND may be the following day
            // for an all-day event and must not become its due date.
            (clean_title, start_at.as_str(), Some(i64::from(completed)))
        } else {
            continue;
        };
        let ignored: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM caldav_todo_ignored WHERE account_id=?1 AND calendar_url=?2 AND remote_uid=?3 AND recurrence_id=?4)",
            params![account_id, calendar_url, remote_uid, recurrence_id],
            |row| row.get::<_, i64>(0),
        ).map_err(|e| e.to_string())? != 0;
        if ignored {
            continue;
        }
        mirrored += 1;
        let due = if due.is_empty() { None } else { Some(due) };
        let previous: Option<(String, Option<i64>)> = conn
            .query_row(
                "SELECT todo_id,remote_completed FROM caldav_todo_links
             WHERE account_id=?1 AND calendar_url=?2 AND remote_uid=?3 AND recurrence_id=?4",
                params![account_id, calendar_url, remote_uid, recurrence_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some((todo_id, previous_status)) = previous {
            let pending_expected: Option<i64> = conn
                .query_row(
                    "SELECT expected_completed FROM caldav_todo_pending_writes WHERE todo_id=?1",
                    [&todo_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            // QQ can return a pre-PUT snapshot for a while even after it accepts
            // the guarded PUT. Do not interpret this old response as a new user
            // action or silently undo the completion in the local Todo List.
            // Only matching remote status confirms and closes the pending write.
            let confirmed = pending_expected.is_some_and(|wanted| status.unwrap_or(0) == wanted);
            if confirmed {
                conn.execute(
                    "DELETE FROM caldav_todo_pending_writes WHERE todo_id=?1",
                    [&todo_id],
                )
                .map_err(|e| e.to_string())?;
            }
            let allow_remote_transition = pending_expected.is_none() || confirmed;
            let status_changed =
                allow_remote_transition && status.is_some() && status != previous_status;
            conn.execute(
                "UPDATE todos SET title=?2,updated_at=datetime('now'),
                 completed=CASE WHEN ?3=1 THEN ?4 ELSE completed END,
                 completed_at=CASE WHEN ?3=1 THEN CASE WHEN ?4=1 THEN datetime('now') ELSE NULL END ELSE completed_at END
                 WHERE id=?1",
                params![todo_id,title,i64::from(status_changed),status.unwrap_or(0)],
            ).map_err(|e| e.to_string())?;
            // Keep the last intended status while a write is unconfirmed; after
            // confirmation ordinary CalDAV state transitions work as before.
            conn.execute(
                "UPDATE caldav_todo_links SET due_at=?2,
                    remote_completed=CASE WHEN ?4=1 THEN ?3 ELSE remote_completed END
                 WHERE todo_id=?1",
                params![todo_id, due, status, i64::from(allow_remote_transition)],
            )
            .map_err(|e| e.to_string())?;
        } else {
            let todo_id = format!("qq-todo:{remote_id}");
            let completed = status.unwrap_or(0);
            conn.execute(
                "INSERT INTO todos(id,title,pinned,completed,completed_at)
                 VALUES(?1,?2,0,?3,CASE WHEN ?3=1 THEN datetime('now') ELSE NULL END)",
                params![todo_id, title, completed],
            )
            .map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT INTO caldav_todo_links(todo_id,account_id,calendar_url,remote_uid,recurrence_id,due_at,remote_completed)
                 VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![todo_id,account_id,calendar_url,remote_uid,recurrence_id,due,status],
            ).map_err(|e| e.to_string())?;
        }
    }
    // A previously marked VEVENT may have been changed back into a normal
    // calendar event. Remove only its linked QQ mirror; never touch local Todos,
    // VTODO mirrors, or entries missing from an incomplete calendar snapshot.
    let mut old_links = conn
        .prepare(
            "SELECT l.todo_id,e.title FROM caldav_todo_links l
         JOIN caldav_events e ON e.account_id=l.account_id
           AND e.calendar_url=l.calendar_url AND e.remote_uid=l.remote_uid
           AND e.recurrence_id=l.recurrence_id
         WHERE l.account_id=?1 AND e.remote_uid NOT LIKE 'todo:%'
           AND NOT EXISTS(SELECT 1 FROM caldav_todo_pending_writes p WHERE p.todo_id=l.todo_id)",
        )
        .map_err(|e| e.to_string())?;
    let entries = old_links
        .query_map([account_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?;
    let no_longer_tasks: Vec<String> = entries
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter_map(|(id, title)| marked_event_todo(&title).is_none().then_some(id))
        .collect();
    drop(old_links);
    for id in no_longer_tasks {
        // Explicitly unlink and delete only the mirrored QQ Todo row.
        conn.execute("DELETE FROM caldav_todo_links WHERE todo_id=?1", [&id])
            .map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM todos WHERE id=?1", [&id])
            .map_err(|e| e.to_string())?;
    }
    Ok(mirrored)
}

#[tauri::command]
pub fn calendar_account_todo_sync_set(
    state: State<'_, AppState>,
    account_id: String,
    enabled: bool,
) -> Result<usize, String> {
    let pool = state.pool();
    let mut conn = pool.get().map_err(|e| e.to_string())?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let updated = tx
        .execute(
            "UPDATE caldav_accounts SET todo_sync_enabled=?2 WHERE id=?1",
            params![account_id, i64::from(enabled)],
        )
        .map_err(|e| e.to_string())?;
    if updated != 1 {
        return Err("QQ 日历账户不存在".into());
    }
    let mirrored = if enabled {
        mirror_cached_qq_todos(&tx, &account_id)?
    } else {
        0
    };
    tx.commit().map_err(|e| e.to_string())?;
    Ok(mirrored)
}

#[tauri::command]
pub fn calendar_account_auto_sync_set(
    state: State<'_, AppState>,
    account_id: String,
    enabled: bool,
) -> Result<(), String> {
    let pool = state.pool();
    let conn = pool.get().map_err(|e| e.to_string())?;
    let count = conn
        .execute(
            "UPDATE caldav_accounts SET auto_sync_enabled=?2 WHERE id=?1",
            params![account_id, i64::from(enabled)],
        )
        .map_err(|e| e.to_string())?;
    if count == 0 {
        return Err("QQ 日历账户不存在".into());
    }
    Ok(())
}

/// Response is returned only after QQ accepted the PUT. A cache refresh failure
/// is reported as a warning, not as a failed remote write (no automatic retry).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QqTodoCompletionResult {
    pub todo: crate::models::TodoItem,
    pub warning: String,
}

struct LinkedQqTodo {
    remote_id: String,
    account_id: String,
    calendar_url: String,
    href: String,
    uid: String,
    etag: String,
    recurrence_id: String,
    completed: bool,
    pending: bool,
}

fn linked_qq_todo(state: &AppState, todo_id: &str) -> Result<LinkedQqTodo, String> {
    let pool = state.pool();
    let conn = pool.get().map_err(|e| e.to_string())?;
    conn.query_row(
        "SELECT e.id,e.account_id,e.calendar_url,e.resource_href,e.remote_uid,
                e.remote_etag,e.recurrence_id,t.completed,
                EXISTS(SELECT 1 FROM caldav_todo_pending_writes p WHERE p.todo_id=l.todo_id)
         FROM caldav_todo_links l
         JOIN todos t ON t.id=l.todo_id
         JOIN caldav_events e ON e.account_id=l.account_id AND e.calendar_url=l.calendar_url
           AND e.remote_uid=l.remote_uid AND e.recurrence_id=l.recurrence_id
         JOIN caldav_accounts a ON a.id=e.account_id AND a.enabled=1 AND a.todo_sync_enabled=1
         WHERE l.todo_id=?1",
        [todo_id],
        |row| {
            Ok(LinkedQqTodo {
                remote_id: row.get(0)?,
                account_id: row.get(1)?,
                calendar_url: row.get(2)?,
                href: row.get(3)?,
                uid: row.get(4)?,
                etag: row.get(5)?,
                recurrence_id: row.get(6)?,
                completed: row.get::<_, i64>(7)? != 0,
                pending: row.get::<_, i64>(8)? != 0,
            })
        },
    )
    .map_err(|_| "QQ 待办不存在、同步开关已关闭，或日历缓存已过期，请先同步".into())
}

fn commit_qq_todo_completion(
    state: &AppState,
    todo_id: &str,
    remote: &LinkedQqTodo,
    completed: bool,
    event_title: Option<&str>,
) -> Result<crate::models::TodoItem, String> {
    let pool = state.pool();
    let mut conn = pool.get().map_err(|e| e.to_string())?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    // Force refresh before any next write: server assigned a NEW ETag to this PUT.
    let count = tx
        .execute(
            "UPDATE caldav_events
         SET title=COALESCE(?2,title),
             remote_completed=CASE WHEN remote_uid LIKE 'todo:%' THEN ?3 ELSE NULL END,
             remote_etag=''
         WHERE id=?1 AND remote_etag=?4",
            params![
                remote.remote_id,
                event_title,
                i64::from(completed),
                remote.etag
            ],
        )
        .map_err(|e| e.to_string())?;
    if count != 1 {
        return Err("远程已修改，但本地日历缓存发生变化，请重新同步".into());
    }
    let todo_title =
        event_title.and_then(|title| marked_event_todo(title).map(|(_, clean)| clean.to_string()));
    let changed = tx
        .execute(
            "UPDATE todos SET title=COALESCE(?3,title),completed=?2,
                 completed_at=CASE WHEN ?2=1 THEN datetime('now') ELSE NULL END,
                 updated_at=datetime('now') WHERE id=?1",
            params![todo_id, i64::from(completed), todo_title],
        )
        .map_err(|e| e.to_string())?;
    if changed != 1 {
        return Err("QQ 待办对应的本地条目已被删除".into());
    }
    tx.execute(
        "UPDATE caldav_todo_links SET remote_completed=?2 WHERE todo_id=?1",
        params![todo_id, i64::from(completed)],
    )
    .map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO caldav_todo_pending_writes(todo_id,expected_completed,prior_etag)
         VALUES(?1,?2,?3)
         ON CONFLICT(todo_id) DO UPDATE SET
         expected_completed=excluded.expected_completed,
         prior_etag=excluded.prior_etag,submitted_at=strftime('%Y-%m-%dT%H:%M:%fZ','now')",
        params![todo_id, i64::from(completed), remote.etag],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    super::planning::query_todo(&conn, todo_id)
}

#[tauri::command]
pub async fn calendar_qq_todo_toggle(
    state: State<'_, AppState>,
    id: String,
    completed: bool,
) -> Result<QqTodoCompletionResult, String> {
    let _guard = CaldavGuard::acquire()?;
    let linked = linked_qq_todo(&state, &id)?;
    if linked.completed == completed {
        let pool = state.pool();
        let conn = pool.get().map_err(|e| e.to_string())?;
        return Ok(QqTodoCompletionResult {
            todo: super::planning::query_todo(&conn, &id)?,
            warning: String::new(),
        });
    }
    if linked.pending {
        return Err("这条 QQ 待办的上一次写入仍在等待服务器确认，不能重复提交。请稍后同步并检查 QQ 网页端。".into());
    }
    if !linked.recurrence_id.is_empty() {
        return Err("周期待办的单个实例暂不支持回写，请在 QQ 日历中修改".into());
    }
    if linked.href.is_empty() || linked.etag.is_empty() {
        return Err("QQ 待办缺少可写资源或 ETag，请先在日历页面同步一次".into());
    }
    let (email, password) =
        credentials_for_collection(&state, &linked.account_id, &linked.calendar_url)?;
    let event_title = caldav::set_remote_task_completion(
        &email,
        &password,
        &linked.calendar_url,
        &linked.href,
        &linked.uid,
        &linked.etag,
        completed,
    )
    .await?;
    // The PUT succeeded. Never retry it automatically even if a cache update
    // fails; a subsequent calendar sync can recover the authoritative state.
    let local = commit_qq_todo_completion(&state, &id, &linked, completed, event_title.as_deref());
    let refresh = sync_account_unlocked(&state, &linked.account_id).await;
    let todo = match local {
        Ok(item) => {
            // The immediate refresh may have confirmed and removed the pending
            // marker. Return the actual post-refresh state, not the pre-fetch item.
            if refresh.is_ok() {
                let pool = state.pool();
                let conn = pool.get().map_err(|e| e.to_string())?;
                super::planning::query_todo(&conn, &id)?
            } else {
                item
            }
        }
        Err(local_error) => {
            if refresh.is_err() {
                return Err(format!("QQ 服务器已完成修改，但 GRC 本地更新失败：{local_error}。请手动同步，勿重复点击。"));
            }
            let pool = state.pool();
            let conn = pool.get().map_err(|e| e.to_string())?;
            super::planning::query_todo(&conn, &id).map_err(|error| {
                format!("QQ 服务器已完成修改，本地待办仍未刷新：{error}。请手动同步。")
            })?
        }
    };
    let warning = match refresh {
        Ok(_) if todo.pending_sync =>
            "QQ 已接受完成状态修改，但随后读取的日历仍未确认该状态；GRC 已保留本地结果，请稍后重新同步并检查 QQ 网页端。".to_string(),
        Ok(_) => String::new(),
        Err(error) => format!("QQ 已接受完成状态修改，但重新读取日历失败：{error}。本地已更新、待服务器确认，请稍后在日历页面同步。"),
    };
    Ok(QqTodoCompletionResult { todo, warning })
}

#[tauri::command]
pub async fn calendar_remote_event_create(
    state: State<'_, AppState>,
    input: QqWriteEventInput,
) -> Result<QqWriteResult, String> {
    let _guard = CaldavGuard::acquire()?;
    let (email, password) =
        credentials_for_collection(&state, &input.account_id, &input.calendar_url)?;
    caldav::create_remote(&email, &password, &input.calendar_url, &fields(&input)).await?;
    Ok(after_remote_write(&state, &input.account_id).await)
}

#[tauri::command]
pub async fn calendar_remote_event_update(
    state: State<'_, AppState>,
    id: String,
    input: QqWriteEventInput,
) -> Result<QqWriteResult, String> {
    let _guard = CaldavGuard::acquire()?;
    let (account_id, calendar_url, href, uid, etag, recurrence) = remote_record(&state, &id)?;
    if account_id != input.account_id || calendar_url != input.calendar_url {
        return Err("远程日程不能直接移动到另一个集合，请在目标集合中另建".into());
    }
    if !recurrence.is_empty() || uid.starts_with("todo:") {
        return Err("周期实例或提醒事项暂不支持编辑".into());
    }
    let (email, password) = credentials_for_collection(&state, &account_id, &calendar_url)?;
    caldav::edit_remote(
        &email,
        &password,
        &calendar_url,
        &href,
        &uid,
        &etag,
        &fields(&input),
    )
    .await?;
    Ok(after_remote_write(&state, &account_id).await)
}

#[tauri::command]
pub async fn calendar_remote_event_delete(
    state: State<'_, AppState>,
    id: String,
) -> Result<QqWriteResult, String> {
    let _guard = CaldavGuard::acquire()?;
    let (account_id, calendar_url, href, uid, etag, recurrence) = remote_record(&state, &id)?;
    if !recurrence.is_empty() || uid.starts_with("todo:") {
        return Err("周期实例或提醒事项暂不支持删除".into());
    }
    let (email, password) = credentials_for_collection(&state, &account_id, &calendar_url)?;
    caldav::delete_remote(&email, &password, &calendar_url, &href, &uid, &etag).await?;
    // Remote deletion succeeded: remove just this cached row immediately.
    // Even an empty/partial remote snapshot must not bring the deleted row back.
    {
        let pool = state.pool();
        let conn = pool.get().map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM caldav_events WHERE id=?1", [id])
            .map_err(|e| e.to_string())?;
    }
    Ok(after_remote_write(&state, &account_id).await)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn qq_email_validation() {
        assert!(valid_qq_email("123456@qq.com"));
        assert!(valid_qq_email("test@foxmail.com"));
        assert!(!valid_qq_email("admin@evil.test"));
        assert!(!valid_qq_email("a b@qq.com"));
    }
    #[test]
    fn qq_vtodo_mirror_is_idempotent_and_local_completion_survives_repeat_sync() {
        let directory = tempfile::tempdir().unwrap();
        let pool = crate::db::create_pool(directory.path()).unwrap();
        let conn = pool.get().unwrap();
        conn.execute(
            "INSERT INTO caldav_accounts(id,email,credential_target,todo_sync_enabled)
             VALUES('account','test@qq.com','cred',1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO caldav_events(id,account_id,calendar_url,remote_uid,title,start_at,remote_completed)
             VALUES('remote','account','https://dav.qq.com/calendar/a/','todo:uid-1','提醒 · 实验数据','',0)", [],
        ).unwrap();
        mirror_cached_qq_todos(&conn, "account").unwrap();
        mirror_cached_qq_todos(&conn, "account").unwrap();
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM todos WHERE id='qq-todo:remote'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
        // Local done must not be reverted by unchanged QQ STATUS=NEEDS-ACTION.
        conn.execute("UPDATE todos SET completed=1 WHERE id='qq-todo:remote'", [])
            .unwrap();
        mirror_cached_qq_todos(&conn, "account").unwrap();
        let done: i64 = conn
            .query_row(
                "SELECT completed FROM todos WHERE id='qq-todo:remote'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(done, 1);
        // Real server transition from NEEDS-ACTION -> COMPLETED -> NEEDS-ACTION is applied.
        conn.execute(
            "UPDATE caldav_events SET remote_completed=1 WHERE id='remote'",
            [],
        )
        .unwrap();
        mirror_cached_qq_todos(&conn, "account").unwrap();
        conn.execute(
            "UPDATE caldav_events SET remote_completed=0 WHERE id='remote'",
            [],
        )
        .unwrap();
        mirror_cached_qq_todos(&conn, "account").unwrap();
        let done: i64 = conn
            .query_row(
                "SELECT completed FROM todos WHERE id='qq-todo:remote'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(done, 0);
    }

    #[test]
    fn evminders_markers_are_explicit_and_strip_only_status() {
        assert_eq!(
            marked_event_todo("⭕完成建模设计"),
            Some((false, "完成建模设计"))
        );
        assert_eq!(marked_event_todo("⭕ 八点购物"), Some((false, "八点购物")));
        assert_eq!(
            marked_event_todo("✔️ 确定复刻材料"),
            Some((true, "确定复刻材料"))
        );
        assert_eq!(
            marked_event_todo("✅ 精读Science"),
            Some((true, "精读Science"))
        );
        assert_eq!(marked_event_todo("☑️ 已完成"), Some((true, "已完成")));
        assert_eq!(marked_event_todo("普通会议"), None);
        assert_eq!(marked_event_todo("项目⭕展示"), None);
        assert_eq!(marked_event_todo("⭕"), None);
    }

    #[test]
    fn evminders_event_mirror_works_from_cache_and_tracks_status() {
        let directory = tempfile::tempdir().unwrap();
        let pool = crate::db::create_pool(directory.path()).unwrap();
        let conn = pool.get().unwrap();
        conn.execute(
            "INSERT INTO caldav_accounts(id,email,credential_target,todo_sync_enabled)
                      VALUES('account','test@qq.com','cred',1)",
            [],
        )
        .unwrap();
        let url = "https://dav.qq.com/calendar/a/";
        conn.execute(
            "INSERT INTO caldav_events(id,account_id,calendar_url,remote_uid,title,start_at,end_at)
             VALUES('task1','account',?1,'ev-1','⭕ 完成建模设计','2026-10-19T00:00:00','2026-10-20T00:00:00')",
            [url],
        ).unwrap();
        conn.execute(
            "INSERT INTO caldav_events(id,account_id,calendar_url,remote_uid,title,start_at)
             VALUES('task2','account',?1,'ev-2','✔️ 确定复刻材料','2026-10-19T00:00:00')",
            [url],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO caldav_events(id,account_id,calendar_url,remote_uid,title,start_at)
             VALUES('meeting','account',?1,'ev-3','普通会议','2026-10-19T10:00:00')",
            [url],
        )
        .unwrap();
        assert_eq!(mirror_cached_qq_todos(&conn, "account").unwrap(), 2);
        assert_eq!(mirror_cached_qq_todos(&conn, "account").unwrap(), 2);
        let rows: Vec<(String, i64, Option<String>)> = {
            let mut stmt = conn
                .prepare(
                    "SELECT t.title,t.completed,l.due_at FROM todos t
                 JOIN caldav_todo_links l ON t.id=l.todo_id ORDER BY t.title",
                )
                .unwrap();
            let mapped = stmt
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                .unwrap();
            mapped.collect::<Result<Vec<_>, _>>().unwrap()
        };
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0],
            ("完成建模设计".into(), 0, Some("2026-10-19T00:00:00".into()))
        );
        assert_eq!(
            rows[1],
            ("确定复刻材料".into(), 1, Some("2026-10-19T00:00:00".into()))
        );
        // Remote emoji transition updates the same Todo id, not a duplicate.
        conn.execute(
            "UPDATE caldav_events SET title='✔️ 完成建模设计' WHERE id='task1'",
            [],
        )
        .unwrap();
        assert_eq!(mirror_cached_qq_todos(&conn, "account").unwrap(), 2);
        let status: i64 = conn
            .query_row(
                "SELECT completed FROM todos WHERE id='qq-todo:task1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(status, 1);
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM todos", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 2);
        // When the user converts a linked marked event to a normal event,
        // it must disappear from Todo without changing any independent task.
        conn.execute(
            "UPDATE caldav_events SET title='普通会议' WHERE id='task1'",
            [],
        )
        .unwrap();
        assert_eq!(mirror_cached_qq_todos(&conn, "account").unwrap(), 1);
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM todos", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1);
        let link_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM caldav_todo_links", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(link_count, 1);
    }

    #[test]
    fn stale_cal_dav_snapshot_does_not_undo_accepted_completion() {
        let directory = tempfile::tempdir().unwrap();
        let pool = crate::db::create_pool(directory.path()).unwrap();
        let conn = pool.get().unwrap();
        conn.execute(
            "INSERT INTO caldav_accounts(id,email,credential_target,todo_sync_enabled)
                      VALUES('account','test@qq.com','cred',1)",
            [],
        )
        .unwrap();
        let url = "https://dav.qq.com/calendar/a/";
        conn.execute("INSERT INTO caldav_events(id,account_id,calendar_url,remote_uid,title,start_at,remote_etag)
                      VALUES('e','account',?1,'uid','⭕ 购买材料','2026-10-19T00:00:00','etag-old')",
                     [url]).unwrap();
        mirror_cached_qq_todos(&conn, "account").unwrap();
        conn.execute("UPDATE todos SET completed=1 WHERE id='qq-todo:e'", [])
            .unwrap();
        conn.execute(
            "UPDATE caldav_todo_links SET remote_completed=1 WHERE todo_id='qq-todo:e'",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO caldav_todo_pending_writes(todo_id,expected_completed,prior_etag)
                      VALUES('qq-todo:e',1,'etag-old')",
            [],
        )
        .unwrap();
        // The next REPORT still reflects the old server representation.
        mirror_cached_qq_todos(&conn, "account").unwrap();
        let (done, pending): (i64, i64) = conn
            .query_row(
                "SELECT t.completed,EXISTS(SELECT 1 FROM caldav_todo_pending_writes p
                  WHERE p.todo_id=t.id) FROM todos t WHERE t.id='qq-todo:e'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!((done, pending), (1, 1));
        // Only an observed matching server state resolves pending.
        conn.execute(
            "UPDATE caldav_events SET title='✔️ 购买材料',remote_etag='etag-new'
                      WHERE id='e'",
            [],
        )
        .unwrap();
        mirror_cached_qq_todos(&conn, "account").unwrap();
        let (done, pending): (i64, i64) = conn
            .query_row(
                "SELECT t.completed,EXISTS(SELECT 1 FROM caldav_todo_pending_writes p
                  WHERE p.todo_id=t.id) FROM todos t WHERE t.id='qq-todo:e'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!((done, pending), (1, 0));
        // Once confirmed, an actual external change may flow back as usual.
        conn.execute(
            "UPDATE caldav_events SET title='⭕ 购买材料',remote_etag='etag-newer'
                      WHERE id='e'",
            [],
        )
        .unwrap();
        mirror_cached_qq_todos(&conn, "account").unwrap();
        let done: i64 = conn
            .query_row(
                "SELECT completed FROM todos WHERE id='qq-todo:e'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(done, 0);
    }

    #[test]
    fn remote_id_is_deterministic() {
        let event = caldav::RemoteEvent {
            calendar_url: "https://dav.qq.com/a/".into(),
            uid: "id".into(),
            recurrence_id: "".into(),
            title: "Hi".into(),
            start_at: "2026-11-01T10:00:00".into(),
            end_at: None,
            location: "".into(),
            notes: "".into(),
            all_day: false,
            resource_href: String::new(),
            etag: String::new(),
            completed: None,
        };
        let same = stable_id("account", &event);
        assert_eq!(same, stable_id("account", &event));
        assert_ne!(same, stable_id("other", &event));
    }
}
