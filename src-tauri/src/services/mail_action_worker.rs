use crate::{
    db::DbPool,
    services::{credential_store, imap_action, mail_sync, oauth},
};
use parking_lot::Mutex;
use rusqlite::{params, OptionalExtension};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        mpsc::{self, Receiver, Sender},
        OnceLock,
    },
    thread,
    time::Duration,
};
use uuid::Uuid;

const ACTION_DEBOUNCE: Duration = Duration::from_millis(180);
const RETRY_DELAYS: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(3),
    Duration::from_secs(8),
];

const ACTIVE_QUEUE_STATUSES: [&str; 4] = ["pending", "running", "retry", "remote_done"];

struct AccountActionWorker {
    sender: Sender<DbPool>,
}

#[derive(Default)]
struct MailActionWorker {
    accounts: Mutex<HashMap<String, AccountActionWorker>>,
}

static WORKER: OnceLock<MailActionWorker> = OnceLock::new();

fn worker() -> &'static MailActionWorker {
    WORKER.get_or_init(MailActionWorker::default)
}

#[derive(Debug, Clone)]
pub struct StructuralActionRequest {
    pub account_id: String,
    pub message_id: String,
    pub action_type: String,
    pub source_folder_id: String,
    pub source_folder_remote: String,
    pub source_uid: i64,
    pub destination_special_use: String,
    pub destination_folder_id: Option<String>,
    pub destination_remote_name: String,
}

#[derive(Debug, Clone)]
struct StructuralAction {
    id: String,
    message_id: String,
    action_type: String,
    source_folder_id: String,
    source_folder_remote: String,
    source_uid: i64,
    destination_folder_id: Option<String>,
    destination_remote_name: String,
    status: String,
    retry_count: i64,
}

#[derive(Debug, Clone)]
struct AccountRuntime {
    provider: String,
    imap_host: String,
    imap_port: u16,
    security: String,
    username: String,
    auth_type: String,
    credential_target: String,
}

pub fn enqueue_flag_flush(pool: DbPool, account_id: String) -> Result<(), String> {
    worker().enqueue(pool, account_id)
}

pub fn enqueue_structural_action(
    pool: DbPool,
    request: StructuralActionRequest,
) -> Result<String, String> {
    let action_id = persist_structural_action(&pool, &request)?;
    worker().enqueue(pool, request.account_id)?;
    Ok(action_id)
}

pub fn resume_pending(pool: DbPool) -> Result<usize, String> {
    let account_ids = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let mut account_ids = HashSet::<String>::new();

        let mut flag_statement = connection
            .prepare(
                "SELECT DISTINCT account_id FROM mail_messages WHERE remote_deleted=0 AND (pending_read_state<>-1 OR pending_starred_state<>-1)",
            )
            .map_err(|error| error.to_string())?;
        let mapped_flags = flag_statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?;
        for item in mapped_flags {
            account_ids.insert(item.map_err(|error| error.to_string())?);
        }

        let mut queue_statement = connection
            .prepare(
                "SELECT DISTINCT account_id FROM mail_action_queue WHERE status IN ('pending','running','retry','remote_done')",
            )
            .map_err(|error| error.to_string())?;
        let mapped_queue = queue_statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?;
        for item in mapped_queue {
            account_ids.insert(item.map_err(|error| error.to_string())?);
        }

        account_ids.into_iter().collect::<Vec<_>>()
    };

    for account_id in &account_ids {
        worker().enqueue(pool.clone(), account_id.clone())?;
    }
    Ok(account_ids.len())
}

fn persist_structural_action(
    pool: &DbPool,
    request: &StructuralActionRequest,
) -> Result<String, String> {
    if !matches!(
        request.action_type.as_str(),
        "move" | "gmail_archive" | "delete"
    ) {
        return Err("不支持的后台邮件操作".into());
    }
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    let existing = transaction
        .query_row(
            "SELECT id,status,action_type,destination_special_use FROM mail_action_queue WHERE message_id=?1",
            params![&request.message_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            },
        )
        .optional()
        .map_err(|error| error.to_string())?;

    if let Some((id, status, action_type, destination)) = existing {
        if ACTIVE_QUEUE_STATUSES.contains(&status.as_str()) {
            if action_type == request.action_type && destination == request.destination_special_use
            {
                return Ok(id);
            }
            return Err("该邮件已有后台移动/删除操作，请等待当前操作完成".into());
        }
        transaction
            .execute(
                r#"
UPDATE mail_action_queue SET
  account_id=?2,
  action_type=?3,
  source_folder_id=?4,
  source_folder_remote=?5,
  source_uid=?6,
  destination_special_use=?7,
  destination_folder_id=?8,
  destination_remote_name=?9,
  status='pending',
  retry_count=0,
  last_error='',
  updated_at=datetime('now')
WHERE id=?1
"#,
                params![
                    &id,
                    &request.account_id,
                    &request.action_type,
                    &request.source_folder_id,
                    &request.source_folder_remote,
                    request.source_uid,
                    &request.destination_special_use,
                    request.destination_folder_id.as_deref(),
                    &request.destination_remote_name,
                ],
            )
            .map_err(|error| error.to_string())?;
        transaction.commit().map_err(|error| error.to_string())?;
        return Ok(id);
    }

    let id = Uuid::new_v4().to_string();
    transaction
        .execute(
            r#"
INSERT INTO mail_action_queue(
  id,account_id,message_id,action_type,source_folder_id,source_folder_remote,source_uid,
  destination_special_use,destination_folder_id,destination_remote_name,status,retry_count,last_error
) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,'pending',0,'')
"#,
            params![
                &id,
                &request.account_id,
                &request.message_id,
                &request.action_type,
                &request.source_folder_id,
                &request.source_folder_remote,
                request.source_uid,
                &request.destination_special_use,
                request.destination_folder_id.as_deref(),
                &request.destination_remote_name,
            ],
        )
        .map_err(|error| error.to_string())?;
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(id)
}

impl MailActionWorker {
    fn enqueue(&self, pool: DbPool, account_id: String) -> Result<(), String> {
        let mut accounts = self.accounts.lock();
        if let Some(existing) = accounts.get(&account_id) {
            if existing.sender.send(pool.clone()).is_ok() {
                return Ok(());
            }
            accounts.remove(&account_id);
        }

        let (sender, receiver) = mpsc::channel::<DbPool>();
        let thread_account_id = account_id.clone();
        thread::Builder::new()
            .name(format!("mail-actions-{thread_account_id}"))
            .spawn(move || account_worker_loop(thread_account_id, receiver))
            .map_err(|error| format!("无法启动邮件后台操作队列：{error}"))?;
        sender
            .send(pool)
            .map_err(|error| format!("无法提交邮件后台操作：{error}"))?;
        accounts.insert(account_id, AccountActionWorker { sender });
        Ok(())
    }
}

const WORKER_IDLE_TIMEOUT: Duration = Duration::from_secs(300);

fn account_worker_loop(account_id: String, receiver: Receiver<DbPool>) {
    while let Ok(mut pool) = receiver.recv_timeout(WORKER_IDLE_TIMEOUT) {
        // Collapse rapid actions for one account. Read/star changes retain only
        // the latest desired state in mail_messages, while structural actions
        // are persisted in mail_action_queue before this worker is awakened.
        while let Ok(next_pool) = receiver.recv_timeout(ACTION_DEBOUNCE) {
            pool = next_pool;
        }

        flush_flags_with_retry(&pool, &account_id);
        flush_structural_with_retry(&pool, &account_id);
    }
    if let Some(worker) = WORKER.get() {
        worker.accounts.lock().remove(&account_id);
    }
}

fn flush_flags_with_retry(pool: &DbPool, account_id: &str) {
    let mut attempt = 0usize;
    loop {
        match mail_sync::flush_pending_flag_actions(pool, account_id) {
            Ok(()) => break,
            Err(error) => {
                if attempt >= RETRY_DELAYS.len() || !mail_sync::is_retryable_sync_error(&error) {
                    break;
                }
                thread::sleep(RETRY_DELAYS[attempt]);
                attempt += 1;
            }
        }
    }
}

fn flush_structural_with_retry(pool: &DbPool, account_id: &str) {
    let mut attempt = 0usize;
    loop {
        match flush_structural_actions(pool, account_id) {
            Ok(()) => return,
            Err(error) => {
                if attempt >= RETRY_DELAYS.len() || !mail_sync::is_retryable_sync_error(&error) {
                    let _ = fail_retrying_actions(pool, account_id, &error);
                    return;
                }
                thread::sleep(RETRY_DELAYS[attempt]);
                attempt += 1;
            }
        }
    }
}

fn account_runtime(pool: &DbPool, account_id: &str) -> Result<AccountRuntime, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    connection
        .query_row(
            r#"
SELECT provider,imap_host,imap_port,security,username,auth_type,credential_target
FROM mail_accounts
WHERE id=?1 AND enabled=1
"#,
            params![account_id],
            |row| {
                Ok(AccountRuntime {
                    provider: row.get(0)?,
                    imap_host: row.get(1)?,
                    imap_port: row.get::<_, i64>(2)? as u16,
                    security: row.get(3)?,
                    username: row.get(4)?,
                    auth_type: row.get(5)?,
                    credential_target: row.get(6)?,
                })
            },
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "邮箱账号不可用或已停用".to_string())
}

fn account_secret(account: &AccountRuntime) -> Result<String, String> {
    if account.auth_type == "oauth2" {
        return oauth::access_token_for_credential(&account.credential_target, &account.username);
    }
    credential_store::read(&account.credential_target)?
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "邮箱凭据不可用，请重新保存账号凭据".to_string())
}

fn pending_structural_actions(
    pool: &DbPool,
    account_id: &str,
) -> Result<Vec<StructuralAction>, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            r#"
SELECT id,message_id,action_type,source_folder_id,source_folder_remote,source_uid,
       destination_folder_id,destination_remote_name,status,retry_count
FROM mail_action_queue
WHERE account_id=?1 AND status IN ('pending','running','retry','remote_done')
ORDER BY created_at,id
LIMIT 100
"#,
        )
        .map_err(|error| error.to_string())?;
    let mapped_rows = statement
        .query_map(params![account_id], |row| {
            Ok(StructuralAction {
                id: row.get(0)?,
                message_id: row.get(1)?,
                action_type: row.get(2)?,
                source_folder_id: row.get(3)?,
                source_folder_remote: row.get(4)?,
                source_uid: row.get(5)?,
                destination_folder_id: row.get(6)?,
                destination_remote_name: row.get(7)?,
                status: row.get(8)?,
                retry_count: row.get(9)?,
            })
        })
        .map_err(|error| error.to_string())?;
    mapped_rows
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())
}

fn flush_structural_actions(pool: &DbPool, account_id: &str) -> Result<(), String> {
    loop {
        let actions = pending_structural_actions(pool, account_id)?;
        if actions.is_empty() {
            return Ok(());
        }

        let account = account_runtime(pool, account_id)?;
        let secret = account_secret(&account)?;
        let batch_len = actions.len();
        for action in actions {
            if action.status == "remote_done" {
                finalize_local_action_with_retry(pool, &action)?;
                continue;
            }
            if action.retry_count >= RETRY_DELAYS.len() as i64 {
                mark_action_failed(pool, &action.id, "邮件服务器操作已达到自动重试上限")?;
                continue;
            }

            mark_action_running(pool, &action.id)?;
            match execute_remote_action(&account, &secret, &action) {
                Ok(()) => {
                    mark_action_remote_done(pool, &action.id)?;
                    finalize_local_action_with_retry(pool, &action)?;
                }
                Err(error) => {
                    if mail_sync::is_retryable_sync_error(&error) {
                        mark_action_retry(pool, &action.id, &error)?;
                        return Err(error);
                    }
                    mark_action_failed(pool, &action.id, &error)?;
                }
            }
        }
        if batch_len < 100 {
            return Ok(());
        }
    }
}

fn execute_remote_action(
    account: &AccountRuntime,
    secret: &str,
    action: &StructuralAction,
) -> Result<(), String> {
    match action.action_type.as_str() {
        "move" | "gmail_archive" => {
            let config = imap_action::ImapMoveConfig {
                host: account.imap_host.clone(),
                port: account.imap_port,
                security: account.security.clone(),
                username: account.username.clone(),
                auth_type: account.auth_type.clone(),
                secret: secret.to_string(),
                folder: action.source_folder_remote.clone(),
                uid: action.source_uid,
                destination: action.destination_remote_name.clone(),
            };
            if action.action_type == "gmail_archive" && account.provider == "gmail" {
                imap_action::archive_gmail(&config)
            } else {
                imap_action::move_message(&config)
            }
        }
        "delete" => imap_action::delete_message(&imap_action::ImapDeleteConfig {
            host: account.imap_host.clone(),
            port: account.imap_port,
            security: account.security.clone(),
            username: account.username.clone(),
            auth_type: account.auth_type.clone(),
            secret: secret.to_string(),
            folder: action.source_folder_remote.clone(),
            uid: action.source_uid,
        }),
        _ => Err("不支持的后台邮件操作".into()),
    }
}

fn mark_action_running(pool: &DbPool, id: &str) -> Result<(), String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    connection
        .execute(
            "UPDATE mail_action_queue SET status='running',last_error='',updated_at=datetime('now') WHERE id=?1",
            params![id],
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn mark_action_remote_done(pool: &DbPool, id: &str) -> Result<(), String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    connection
        .execute(
            "UPDATE mail_action_queue SET status='remote_done',last_error='',updated_at=datetime('now') WHERE id=?1",
            params![id],
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn mark_action_retry(pool: &DbPool, id: &str, error: &str) -> Result<(), String> {
    let connection = pool.get().map_err(|cause| cause.to_string())?;
    connection
        .execute(
            "UPDATE mail_action_queue SET status='retry',retry_count=retry_count+1,last_error=?2,updated_at=datetime('now') WHERE id=?1",
            params![id, error],
        )
        .map_err(|cause| cause.to_string())?;
    Ok(())
}

fn mark_action_failed(pool: &DbPool, id: &str, error: &str) -> Result<(), String> {
    let connection = pool.get().map_err(|cause| cause.to_string())?;
    connection
        .execute(
            "UPDATE mail_action_queue SET status='failed',last_error=?2,updated_at=datetime('now') WHERE id=?1",
            params![id, error],
        )
        .map_err(|cause| cause.to_string())?;
    Ok(())
}

fn fail_retrying_actions(pool: &DbPool, account_id: &str, error: &str) -> Result<(), String> {
    let connection = pool.get().map_err(|cause| cause.to_string())?;
    connection
        .execute(
            r#"
UPDATE mail_action_queue
SET status='failed',last_error=?2,updated_at=datetime('now')
WHERE account_id=?1 AND status IN ('pending','running','retry')
"#,
            params![account_id, error],
        )
        .map_err(|cause| cause.to_string())?;
    Ok(())
}

fn finalize_local_action_with_retry(
    pool: &DbPool,
    action: &StructuralAction,
) -> Result<(), String> {
    let delays = [
        Duration::from_millis(60),
        Duration::from_millis(180),
        Duration::from_millis(420),
    ];
    let mut last_error = None;
    for (attempt, delay) in delays.iter().enumerate() {
        match finalize_local_action(pool, action) {
            Ok(()) => return Ok(()),
            Err(error) => {
                last_error = Some(error);
                if attempt + 1 < delays.len() {
                    thread::sleep(*delay);
                }
            }
        }
    }
    Err(last_error.unwrap_or_else(|| "本地邮件操作收口失败".into()))
}

fn finalize_local_action(pool: &DbPool, action: &StructuralAction) -> Result<(), String> {
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    let message = transaction
        .query_row(
            "SELECT CASE WHEN is_read=0 THEN 1 ELSE 0 END,remote_deleted FROM mail_messages WHERE id=?1",
            params![&action.message_id],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
        )
        .optional()
        .map_err(|error| error.to_string())?;

    if let Some((is_unread, remote_deleted)) = message {
        if remote_deleted == 0 {
            transaction
                .execute(
                    "UPDATE mail_messages SET remote_deleted=1,pending_read_state=-1,pending_starred_state=-1,updated_at=datetime('now') WHERE id=?1",
                    params![&action.message_id],
                )
                .map_err(|error| error.to_string())?;
            transaction
                .execute(
                    "UPDATE mail_folders SET message_count=MAX(message_count-1,0),unread_count=MAX(unread_count-?2,0),updated_at=datetime('now') WHERE id=?1",
                    params![&action.source_folder_id, is_unread],
                )
                .map_err(|error| error.to_string())?;
            if let ("move", Some(target_folder_id)) = (
                action.action_type.as_str(),
                action.destination_folder_id.as_deref(),
            ) {
                transaction
                    .execute(
                        "UPDATE mail_folders SET message_count=message_count+1,unread_count=unread_count+?2,updated_at=datetime('now') WHERE id=?1",
                        params![target_folder_id, is_unread],
                    )
                    .map_err(|error| error.to_string())?;
            }
        }
    }

    transaction
        .execute(
            "DELETE FROM mail_action_queue WHERE id=?1",
            params![&action.id],
        )
        .map_err(|error| error.to_string())?;
    transaction.commit().map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_worker_uses_short_debounce_and_bounded_retry() {
        assert!(ACTION_DEBOUNCE <= Duration::from_millis(250));
        assert_eq!(RETRY_DELAYS.len(), 3);
        assert!(RETRY_DELAYS.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn persistent_queue_keeps_remote_done_as_active_state() {
        assert!(ACTIVE_QUEUE_STATUSES.contains(&"remote_done"));
        assert!(ACTIVE_QUEUE_STATUSES.contains(&"retry"));
    }
}
