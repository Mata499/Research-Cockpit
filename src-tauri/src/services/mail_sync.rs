use crate::{
    db::DbPool,
    services::{
        credential_store, imap_action, imap_sync, mail_mime, mail_threads, oauth, storage, timezone,
    },
};
use rusqlite::{params, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    thread,
    time::Duration,
};
use uuid::Uuid;

const MAIL_SYNC_MAX_ATTEMPTS: usize = 3;

pub(crate) fn is_retryable_sync_error(error: &str) -> bool {
    let normalized = error.to_ascii_lowercase();
    if [
        "authentication",
        "authenticate",
        "invalid credential",
        "login failed",
        "unsafe login",
        "oauth",
        "password",
        "认证失败",
        "登录失败",
        "密码错误",
        "凭据",
    ]
    .iter()
    .any(|token| normalized.contains(token))
    {
        return false;
    }
    [
        "timeout",
        "timed out",
        "connection reset",
        "connection aborted",
        "connection refused",
        "connection closed",
        "broken pipe",
        "unexpected eof",
        "temporarily unavailable",
        "name resolution",
        "host not found",
        "network",
        "超时",
        "连接重置",
        "连接中断",
        "无法连接",
        "网络",
        "服务器关闭连接",
        "临时不可用",
    ]
    .iter()
    .any(|token| normalized.contains(token))
}

fn retry_delay(attempt: usize) -> Duration {
    let seconds = 1u64 << attempt.saturating_sub(1).min(2);
    Duration::from_secs(seconds)
}

fn wait_with_cancel<F>(duration: Duration, is_cancelled: &F) -> Result<(), String>
where
    F: Fn() -> bool,
{
    let slice = Duration::from_millis(100);
    let mut waited = Duration::ZERO;
    while waited < duration {
        if is_cancelled() {
            return Err("邮箱同步已取消".into());
        }
        let remaining = duration.saturating_sub(waited);
        let current = remaining.min(slice);
        thread::sleep(current);
        waited += current;
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailSyncSummary {
    pub account_id: String,
    pub folders_seen: i64,
    pub messages_added: i64,
    pub messages_updated: i64,
    pub warning: String,
    pub completed_at: String,
}

#[derive(Debug, Clone)]
struct AccountRuntime {
    id: String,
    imap_host: String,
    imap_port: u16,
    security: String,
    username: String,
    auth_type: String,
    credential_target: String,
}

struct MailSyncSpoolGuard {
    path: PathBuf,
}

impl MailSyncSpoolGuard {
    fn create(root: &Path, run_id: &str) -> Result<Self, String> {
        let path = root.join("cache").join("mail-sync-spool").join(run_id);
        fs::create_dir_all(&path).map_err(|error| format!("无法创建邮件同步临时目录：{error}"))?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for MailSyncSpoolGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

pub fn cleanup_stale_spool(root: &Path) -> Result<(), String> {
    let path = root.join("cache").join("mail-sync-spool");
    if path.exists() {
        fs::remove_dir_all(&path)
            .map_err(|error| format!("清理中断的邮件同步临时目录失败：{error}"))?;
    }
    Ok(())
}

fn account_runtime(pool: &DbPool, account_id: &str) -> Result<AccountRuntime, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    connection
        .query_row(
            r#"
SELECT id,imap_host,imap_port,security,username,auth_type,credential_target
FROM mail_accounts
WHERE id=?1 AND enabled=1
"#,
            params![account_id],
            |row| {
                Ok(AccountRuntime {
                    id: row.get(0)?,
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
        .ok_or_else(|| "邮箱账号不存在、已停用或已被删除".to_string())
}

fn account_secret(account: &AccountRuntime) -> Result<String, String> {
    if account.auth_type == "oauth2" {
        return oauth::access_token_for_credential(&account.credential_target, &account.username);
    }
    credential_store::read(&account.credential_target)?
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "Windows 凭据管理器中没有该邮箱的凭据，请重新编辑账号".to_string())
}

fn folder_cursors(pool: &DbPool, account_id: &str) -> Result<Vec<imap_sync::FolderCursor>, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            r#"
SELECT f.remote_name,f.last_uid,
       COALESCE((SELECT MIN(m.remote_uid) FROM mail_messages m WHERE m.folder_id=f.id AND m.remote_deleted=0),0),
       f.uid_validity
FROM mail_folders f
WHERE f.account_id=?1
"#,
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map(params![account_id], |row| {
            Ok(imap_sync::FolderCursor {
                remote_name: row.get(0)?,
                last_uid: row.get(1)?,
                lowest_uid: row.get(2)?,
                uid_validity: row.get(3)?,
            })
        })
        .map_err(|error| error.to_string())?;
    let cursors = rows
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    Ok(cursors)
}

fn safe_component(value: &str) -> String {
    let cleaned: String = value
        .chars()
        .map(|character| {
            if character.is_control()
                || matches!(
                    character,
                    '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
                )
            {
                '_'
            } else {
                character
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        "item".to_string()
    } else {
        trimmed.chars().take(120).collect()
    }
}

fn bool_flag(flags: &[String], expected: &str) -> bool {
    flags.iter().any(|flag| flag.eq_ignore_ascii_case(expected))
}

#[derive(Debug)]
struct FolderUpsertResult {
    id: String,
    invalidated_paths: Vec<String>,
}

fn upsert_folder(
    transaction: &Transaction<'_>,
    account_id: &str,
    folder: &imap_sync::ImapSyncFolder,
) -> Result<FolderUpsertResult, String> {
    let existing: Option<(String, Option<i64>, i64, i64, i64)> = transaction
        .query_row(
            "SELECT id,uid_validity,last_uid,message_count,unread_count FROM mail_folders WHERE account_id=?1 AND remote_name=?2",
            params![account_id, folder.remote_name],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let folder_id = existing
        .as_ref()
        .map(|item| item.0.clone())
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let mut invalidated_paths = Vec::new();
    let mut validity_changed = false;
    if let Some((_, old_validity, _, _, _)) = &existing {
        if folder.synced
            && old_validity.is_some()
            && folder.uid_validity.is_some()
            && *old_validity != folder.uid_validity
        {
            validity_changed = true;
            let mut raw_statement = transaction
                .prepare(
                    "SELECT raw_source_path FROM mail_messages WHERE folder_id=?1 AND raw_source_path IS NOT NULL",
                )
                .map_err(|error| error.to_string())?;
            invalidated_paths.extend(
                raw_statement
                    .query_map(params![&folder_id], |row| row.get::<_, String>(0))
                    .map_err(|error| error.to_string())?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|error| error.to_string())?,
            );
            drop(raw_statement);
            let mut attachment_statement = transaction
                .prepare(
                    "SELECT a.relative_path FROM mail_message_attachments a \
                     JOIN mail_messages m ON m.id=a.message_id \
                     WHERE m.folder_id=?1 AND a.relative_path IS NOT NULL",
                )
                .map_err(|error| error.to_string())?;
            invalidated_paths.extend(
                attachment_statement
                    .query_map(params![&folder_id], |row| row.get::<_, String>(0))
                    .map_err(|error| error.to_string())?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|error| error.to_string())?,
            );
            drop(attachment_statement);
            transaction
                .execute(
                    "DELETE FROM mail_messages WHERE folder_id=?1",
                    params![&folder_id],
                )
                .map_err(|error| error.to_string())?;
        }
    }
    let old_last_uid = if validity_changed {
        0
    } else {
        existing.as_ref().map(|item| item.2).unwrap_or(0)
    };
    let (uid_validity, last_uid, message_count, unread_count) = if folder.synced {
        let max_fetched = folder.messages.iter().map(|item| item.uid).max();
        let next_last_uid = match max_fetched {
            Some(fetched) => old_last_uid.max(fetched),
            None => old_last_uid,
        };
        (
            folder.uid_validity,
            next_last_uid,
            folder.message_count,
            folder.unread_count,
        )
    } else if let Some((_, old_validity, old_last, old_msg_count, old_unread)) = existing {
        (old_validity, old_last, old_msg_count, old_unread)
    } else {
        (folder.uid_validity, 0, 0, 0)
    };
    transaction
        .execute(
            r#"
INSERT INTO mail_folders(
  id,account_id,remote_name,display_name,delimiter,special_use,selectable,
  uid_validity,last_uid,message_count,unread_count,last_synced_at,updated_at
) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,datetime('now'),datetime('now'))
ON CONFLICT(account_id,remote_name) DO UPDATE SET
  display_name=excluded.display_name,
  delimiter=excluded.delimiter,
  special_use=excluded.special_use,
  selectable=excluded.selectable,
  uid_validity=excluded.uid_validity,
  last_uid=excluded.last_uid,
  message_count=excluded.message_count,
  unread_count=excluded.unread_count,
  last_synced_at=datetime('now'),
  updated_at=datetime('now')
"#,
            params![
                folder_id,
                account_id,
                folder.remote_name,
                folder.display_name,
                folder.delimiter,
                folder.special_use,
                if folder.selectable { 1_i64 } else { 0_i64 },
                uid_validity,
                last_uid,
                message_count,
                unread_count,
            ],
        )
        .map_err(|error| error.to_string())?;
    Ok(FolderUpsertResult {
        id: folder_id,
        invalidated_paths,
    })
}

struct PersistMessageContext<'a, 'conn> {
    root: &'a Path,
    spool_root: &'a Path,
    transaction: &'a Transaction<'conn>,
    account_id: &'a str,
    folder_id: &'a str,
    remote_name: &'a str,
    uid_validity: Option<i64>,
}

fn persist_message(
    context: PersistMessageContext<'_, '_>,
    message: &imap_sync::ImapSyncMessage,
    created_raw_paths: &mut Vec<PathBuf>,
    post_commit_cleanup: &mut HashSet<String>,
) -> Result<bool, String> {
    let PersistMessageContext {
        root,
        spool_root,
        transaction,
        account_id,
        folder_id,
        remote_name,
        uid_validity,
    } = context;
    let spool_path = Path::new(&message.raw_path);
    if !spool_path.is_file() || !storage::is_same_or_nested(spool_root, spool_path) {
        return Err(format!("UID {} 的邮件同步临时文件无效", message.uid));
    }
    // IMAP 侧已经限制单个字面量不超过 64 MB，这里再做一次兜底，避免异常路径把
    // 超大文件整个读进内存。
    const MAX_RAW_MESSAGE_BYTES: u64 = 64 * 1024 * 1024;
    let raw_size = fs::metadata(spool_path)
        .map_err(|error| format!("读取 UID {} 的邮件同步临时文件失败：{error}", message.uid))?
        .len();
    if raw_size > MAX_RAW_MESSAGE_BYTES {
        return Err(format!(
            "UID {} 的原始邮件过大（{raw_size} 字节，上限 {MAX_RAW_MESSAGE_BYTES} 字节），已跳过",
            message.uid
        ));
    }
    let raw = fs::read(spool_path)
        .map_err(|error| format!("读取 UID {} 的邮件同步临时文件失败：{error}", message.uid))?;
    if raw.is_empty() {
        return Err(format!("UID {} 的原始邮件为空", message.uid));
    }
    let parsed = mail_mime::parse(&raw);
    let existing: Option<(String, Option<String>)> = transaction
        .query_row(
            "SELECT id,raw_source_path FROM mail_messages WHERE folder_id=?1 AND remote_uid=?2",
            params![folder_id, message.uid],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let is_new = existing.is_none();
    let (message_id, previous_raw_relative) =
        existing.unwrap_or_else(|| (Uuid::new_v4().to_string(), None));
    let generation = uid_validity
        .map(|value| format!("uidv-{value}"))
        .unwrap_or_else(|| "uidv-unknown".to_string());
    let raw_dir = root
        .join("mail")
        .join("raw")
        .join(safe_component(account_id))
        .join(safe_component(folder_id))
        .join(generation);
    fs::create_dir_all(&raw_dir).map_err(|error| error.to_string())?;
    let raw_path = raw_dir.join(format!("{}.eml", message.uid));
    if raw_path.is_file() {
        let existing_size = fs::metadata(&raw_path)
            .map_err(|error| error.to_string())?
            .len();
        if existing_size != raw.len() as u64 {
            return Err(format!(
                "UID {} 的本地原始邮件大小与服务器不一致，请删除本地缓存后重新同步",
                message.uid
            ));
        }
    } else {
        storage::copy_file_atomic(spool_path, &raw_path)?;
        created_raw_paths.push(raw_path.clone());
    }
    let raw_relative = storage::relative_string(root, &raw_path)?;
    if let Some(previous) = previous_raw_relative {
        if previous != raw_relative {
            post_commit_cleanup.insert(previous);
        }
    }
    let recipients_json =
        serde_json::to_string(&parsed.recipients).map_err(|error| error.to_string())?;
    let cc_json = serde_json::to_string(&parsed.cc).map_err(|error| error.to_string())?;
    let flags_json = serde_json::to_string(&message.flags).map_err(|error| error.to_string())?;
    let is_read = bool_flag(&message.flags, "\\Seen");
    let is_starred = bool_flag(&message.flags, "\\Flagged");
    let thread_key = mail_threads::thread_key_for_message(
        transaction,
        account_id,
        &message_id,
        &parsed.message_id,
        &parsed.in_reply_to,
        &parsed.references,
    )?;
    transaction
        .execute(
            r#"
INSERT INTO mail_messages(
  id,account_id,folder_id,remote_uid,message_id_header,thread_key,subject,
  sender_name,sender_email,recipients_json,cc_json,received_at,sent_at,flags_json,
  is_read,is_starred,has_attachments,preview,text_body,html_body,raw_headers,
  sync_state,raw_source_path,remote_deleted,body_downloaded,updated_at
) VALUES(
  ?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,
  ?15,?16,?17,?18,?19,?20,?21,'complete',?22,0,1,datetime('now')
)
ON CONFLICT(folder_id,remote_uid) DO UPDATE SET
  message_id_header=excluded.message_id_header,
  thread_key=excluded.thread_key,
  subject=excluded.subject,
  sender_name=excluded.sender_name,
  sender_email=excluded.sender_email,
  recipients_json=excluded.recipients_json,
  cc_json=excluded.cc_json,
  received_at=excluded.received_at,
  sent_at=excluded.sent_at,
  flags_json=excluded.flags_json,
  is_read=CASE WHEN mail_messages.pending_read_state=-1 THEN excluded.is_read ELSE mail_messages.is_read END,
  is_starred=CASE WHEN mail_messages.pending_starred_state=-1 THEN excluded.is_starred ELSE mail_messages.is_starred END,
  has_attachments=excluded.has_attachments,
  preview=excluded.preview,
  text_body=excluded.text_body,
  html_body=excluded.html_body,
  raw_headers=excluded.raw_headers,
  sync_state='complete',
  raw_source_path=excluded.raw_source_path,
  remote_deleted=0,
  body_downloaded=1,
  updated_at=datetime('now')
"#,
            params![
                message_id,
                account_id,
                folder_id,
                message.uid,
                parsed.message_id,
                thread_key,
                parsed.subject,
                parsed.sender_name,
                parsed.sender_email,
                recipients_json,
                cc_json,
                if message.internal_date.trim().is_empty() {
                    None::<String>
                } else {
                    Some(message.internal_date.clone())
                },
                parsed.sent_at,
                flags_json,
                if is_read { 1_i64 } else { 0_i64 },
                if is_starred { 1_i64 } else { 0_i64 },
                if parsed.attachments.is_empty() { 0_i64 } else { 1_i64 },
                parsed.preview,
                parsed.text_body,
                parsed.html_body,
                parsed.raw_headers,
                raw_relative,
            ],
        )
        .map_err(|error| format!("保存文件夹 {remote_name} 的 UID {} 失败：{error}", message.uid))?;
    let existing_attachments = {
        let mut statement = transaction
            .prepare(
                "SELECT part_id,relative_path FROM mail_message_attachments WHERE message_id=?1",
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map(params![&message_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })
            .map_err(|error| error.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?
    };
    let current_part_ids = parsed
        .attachments
        .iter()
        .map(|attachment| attachment.part_id.as_str())
        .collect::<HashSet<_>>();
    for (part_id, relative_path) in existing_attachments {
        if current_part_ids.contains(part_id.as_str()) {
            continue;
        }
        if let Some(relative_path) = relative_path {
            post_commit_cleanup.insert(relative_path);
        }
        transaction
            .execute(
                "DELETE FROM mail_message_attachments WHERE message_id=?1 AND part_id=?2",
                params![&message_id, part_id],
            )
            .map_err(|error| error.to_string())?;
    }
    for attachment in parsed.attachments {
        transaction
            .execute(
                r#"
INSERT INTO mail_message_attachments(
  id,message_id,part_id,display_name,mime_type,size_bytes,content_id,
  relative_path,downloaded,transfer_encoding,content_disposition,updated_at
) VALUES(?1,?2,?3,?4,?5,?6,?7,NULL,0,?8,?9,datetime('now'))
ON CONFLICT(message_id,part_id) DO UPDATE SET
  display_name=excluded.display_name,
  mime_type=excluded.mime_type,
  size_bytes=excluded.size_bytes,
  content_id=excluded.content_id,
  transfer_encoding=excluded.transfer_encoding,
  content_disposition=excluded.content_disposition,
  updated_at=datetime('now')
"#,
                params![
                    Uuid::new_v4().to_string(),
                    &message_id,
                    attachment.part_id,
                    attachment.display_name,
                    attachment.mime_type,
                    attachment.bytes.len() as i64,
                    attachment.content_id,
                    attachment.transfer_encoding,
                    attachment.content_disposition,
                ],
            )
            .map_err(|error| error.to_string())?;
    }
    Ok(is_new)
}

fn apply_flag_updates(
    transaction: &Transaction<'_>,
    folder_id: &str,
    updates: &[imap_sync::ImapFlagUpdate],
) -> Result<i64, String> {
    let mut changed = 0i64;
    for update in updates {
        let flags_json = serde_json::to_string(&update.flags).map_err(|error| error.to_string())?;
        let is_read = if bool_flag(&update.flags, "\\Seen") {
            1_i64
        } else {
            0_i64
        };
        let is_starred = if bool_flag(&update.flags, "\\Flagged") {
            1_i64
        } else {
            0_i64
        };
        changed += transaction
            .execute(
                r#"
UPDATE mail_messages SET
  flags_json=?3,
  is_read=CASE WHEN pending_read_state=-1 THEN ?4 ELSE is_read END,
  is_starred=CASE WHEN pending_starred_state=-1 THEN ?5 ELSE is_starred END,
  updated_at=datetime('now')
WHERE folder_id=?1 AND remote_uid=?2 AND remote_deleted=0
"#,
                params![folder_id, update.uid, flags_json, is_read, is_starred],
            )
            .map_err(|error| error.to_string())? as i64;
    }
    Ok(changed)
}

fn mark_remote_deletions(
    transaction: &Transaction<'_>,
    folder_id: &str,
    all_uids: &[i64],
) -> Result<(), String> {
    let keep: HashSet<i64> = all_uids.iter().copied().collect();
    let to_mark = {
        let mut statement = transaction
            .prepare(
                "SELECT id,remote_uid FROM mail_messages WHERE folder_id=?1 AND remote_deleted=0",
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map(params![folder_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(|error| error.to_string())?;
        let mut to_mark = Vec::new();
        for row in rows {
            let (message_id, uid) = row.map_err(|error| error.to_string())?;
            if !keep.contains(&uid) {
                to_mark.push(message_id);
            }
        }
        to_mark
    };
    let mut update = transaction
        .prepare("UPDATE mail_messages SET remote_deleted=1,updated_at=datetime('now') WHERE id=?1")
        .map_err(|error| error.to_string())?;
    for message_id in to_mark {
        update
            .execute(params![message_id])
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[derive(Debug, Clone)]
struct PendingFlag {
    message_id: String,
    folder: String,
    uid: i64,
    read_state: i64,
    starred_state: i64,
}

fn pending_flags(pool: &DbPool, account_id: &str) -> Result<Vec<PendingFlag>, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            r#"
SELECT m.id,f.remote_name,m.remote_uid,m.pending_read_state,m.pending_starred_state
FROM mail_messages m
JOIN mail_folders f ON f.id=m.folder_id
WHERE m.account_id=?1 AND m.remote_deleted=0
  AND (m.pending_read_state<>-1 OR m.pending_starred_state<>-1)
ORDER BY f.remote_name,m.remote_uid
LIMIT 500
"#,
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map(params![account_id], |row| {
            Ok(PendingFlag {
                message_id: row.get(0)?,
                folder: row.get(1)?,
                uid: row.get(2)?,
                read_state: row.get(3)?,
                starred_state: row.get(4)?,
            })
        })
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    Ok(rows)
}

fn flush_pending_flags(
    pool: &DbPool,
    account: &AccountRuntime,
    secret: &str,
) -> Result<(), String> {
    let pending = pending_flags(pool, &account.id)?;
    if pending.is_empty() {
        return Ok(());
    }

    let mut actions = Vec::with_capacity(pending.len().saturating_mul(2));
    for item in &pending {
        if item.read_state != -1 {
            actions.push(imap_action::ImapFlagBatchAction {
                folder: item.folder.clone(),
                uid: item.uid,
                flag: "\\Seen".to_string(),
                value: item.read_state == 1,
            });
        }
        if item.starred_state != -1 {
            actions.push(imap_action::ImapFlagBatchAction {
                folder: item.folder.clone(),
                uid: item.uid,
                flag: "\\Flagged".to_string(),
                value: item.starred_state == 1,
            });
        }
    }
    if actions.is_empty() {
        return Ok(());
    }

    imap_action::set_flags_batch(&imap_action::ImapFlagBatchConfig {
        host: account.imap_host.clone(),
        port: account.imap_port,
        security: account.security.clone(),
        username: account.username.clone(),
        auth_type: account.auth_type.clone(),
        secret: secret.to_string(),
        actions,
    })?;

    // Only clear the pending value that was actually sent. If the user toggled the
    // same message again while the batch was in flight, the newer value remains
    // pending for the next worker pass instead of being lost.
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    for item in pending {
        if item.read_state != -1 {
            transaction
                .execute(
                    "UPDATE mail_messages SET pending_read_state=-1,updated_at=datetime('now') WHERE id=?1 AND pending_read_state=?2",
                    params![&item.message_id, item.read_state],
                )
                .map_err(|error| error.to_string())?;
        }
        if item.starred_state != -1 {
            transaction
                .execute(
                    "UPDATE mail_messages SET pending_starred_state=-1,updated_at=datetime('now') WHERE id=?1 AND pending_starred_state=?2",
                    params![&item.message_id, item.starred_state],
                )
                .map_err(|error| error.to_string())?;
        }
    }
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(())
}

pub fn flush_pending_flag_actions(pool: &DbPool, account_id: &str) -> Result<(), String> {
    let account = account_runtime(pool, account_id)?;
    let secret = account_secret(&account)?;
    flush_pending_flags(pool, &account, &secret)
}

fn set_sync_status(pool: &DbPool, account_id: &str, status: &str, progress: i64, error: &str) {
    if let Ok(connection) = pool.get() {
        let _ = connection.execute(
            r#"
UPDATE mail_accounts SET
  sync_status=?2,
  sync_progress=?3,
  last_sync_error=?4,
  last_sync_started_at=CASE WHEN ?2='syncing' THEN datetime('now') ELSE last_sync_started_at END,
  last_sync_finished_at=CASE WHEN ?2 IN ('ok','error') THEN datetime('now') ELSE last_sync_finished_at END,
  last_error=CASE WHEN ?2='error' THEN ?4 ELSE last_error END,
  updated_at=datetime('now')
WHERE id=?1
"#,
            params![account_id, status, progress, error],
        );
    }
}

pub fn sync_account_with_cancel<F>(
    root: &Path,
    pool: &DbPool,
    account_id: &str,
    max_messages_per_folder: usize,
    history: bool,
    is_cancelled: &F,
) -> Result<MailSyncSummary, String>
where
    F: Fn() -> bool,
{
    if is_cancelled() {
        return Err("邮箱同步已取消".into());
    }
    let account = account_runtime(pool, account_id)?;
    let secret = account_secret(&account)?;
    let pending_warning = match flush_pending_flags(pool, &account, &secret) {
        Ok(()) => String::new(),
        Err(error) => format!("邮件状态待重试：{error}"),
    };
    if is_cancelled() {
        return Err("邮箱同步已取消".into());
    }
    let cursors = folder_cursors(pool, account_id)?;
    let run_id = Uuid::new_v4().to_string();
    let spool = MailSyncSpoolGuard::create(root, &run_id)?;
    {
        let connection = pool.get().map_err(|error| error.to_string())?;
        connection
            .execute(
                "INSERT INTO mail_sync_runs(id,account_id,mode,status) VALUES(?1,?2,?3,'running')",
                params![
                    run_id,
                    account_id,
                    if history { "history" } else { "incremental" }
                ],
            )
            .map_err(|error| error.to_string())?;
    }
    set_sync_status(pool, account_id, "syncing", 5, "");
    let sync_config = imap_sync::ImapSyncConfig {
        host: account.imap_host,
        port: account.imap_port,
        security: account.security,
        username: account.username,
        auth_type: account.auth_type,
        secret,
        max_messages_per_folder,
        history,
        spool_dir: spool.path().to_string_lossy().to_string(),
        folders: cursors,
    };
    let mut retry_count = 0usize;
    let sync_result = loop {
        if is_cancelled() {
            break Err("邮箱同步已取消".into());
        }
        match imap_sync::sync_with_cancel(&sync_config, is_cancelled) {
            Ok(result) => break Ok(result),
            Err(error)
                if error != "邮箱同步已取消"
                    && is_retryable_sync_error(&error)
                    && retry_count + 1 < MAIL_SYNC_MAX_ATTEMPTS =>
            {
                retry_count += 1;
                set_sync_status(
                    pool,
                    account_id,
                    "syncing",
                    5,
                    &format!("网络瞬态错误，正在进行第 {} 次自动重试", retry_count),
                );
                if let Err(error) = wait_with_cancel(retry_delay(retry_count), is_cancelled) {
                    break Err(error);
                }
            }
            Err(error) => break Err(error),
        }
    };
    let mut sync_result = match sync_result {
        Ok(result) => result,
        Err(error) => {
            let cancelled = error == "邮箱同步已取消";
            let status_error = if cancelled { "" } else { error.as_str() };
            set_sync_status(
                pool,
                account_id,
                if cancelled { "idle" } else { "error" },
                0,
                status_error,
            );
            if let Ok(connection) = pool.get() {
                let _ = connection.execute(
                    "UPDATE mail_sync_runs SET status='failed',error_message=?2,completed_at=datetime('now') WHERE id=?1",
                    params![run_id, error],
                );
            }
            return Err(error);
        }
    };
    if retry_count > 0 {
        let retry_warning = format!("网络瞬态错误后自动重试 {retry_count} 次并成功完成");
        sync_result.warning = if sync_result.warning.trim().is_empty() {
            retry_warning
        } else {
            format!("{}；{retry_warning}", sync_result.warning)
        };
    }
    if !pending_warning.trim().is_empty() {
        sync_result.warning = if sync_result.warning.trim().is_empty() {
            pending_warning
        } else {
            format!("{}；{}", pending_warning, sync_result.warning)
        };
    }
    if is_cancelled() {
        set_sync_status(pool, account_id, "idle", 0, "");
        if let Ok(connection) = pool.get() {
            let _ = connection.execute(
                "UPDATE mail_sync_runs SET status='failed',error_message='邮箱同步已取消',completed_at=datetime('now') WHERE id=?1",
                params![run_id],
            );
        }
        return Err("邮箱同步已取消".into());
    }
    set_sync_status(pool, account_id, "syncing", 70, "");
    let mut created_raw_paths = Vec::<PathBuf>::new();
    let mut post_commit_cleanup = HashSet::<String>::new();
    let persistence = (|| -> Result<(i64, i64), String> {
        fs::create_dir_all(root.join("mail").join("raw")).map_err(|error| error.to_string())?;
        let mut connection = pool.get().map_err(|error| error.to_string())?;
        let transaction = connection
            .transaction()
            .map_err(|error| error.to_string())?;
        let mut added = 0i64;
        let mut updated = 0i64;
        for folder in &sync_result.folders {
            if is_cancelled() {
                return Err("邮箱同步已取消".into());
            }
            let folder_upsert = upsert_folder(&transaction, account_id, folder)?;
            let folder_id = folder_upsert.id;
            post_commit_cleanup.extend(folder_upsert.invalidated_paths);
            updated += apply_flag_updates(&transaction, &folder_id, &folder.flag_updates)?;
            for message in &folder.messages {
                if is_cancelled() {
                    return Err("邮箱同步已取消".into());
                }
                if persist_message(
                    PersistMessageContext {
                        root,
                        spool_root: spool.path(),
                        transaction: &transaction,
                        account_id,
                        folder_id: &folder_id,
                        remote_name: &folder.remote_name,
                        uid_validity: folder.uid_validity,
                    },
                    message,
                    &mut created_raw_paths,
                    &mut post_commit_cleanup,
                )? {
                    added += 1;
                } else {
                    updated += 1;
                }
            }
            if folder.synced {
                mark_remote_deletions(&transaction, &folder_id, &folder.all_uids)?;
            }
        }
        transaction
            .execute(
                r#"
UPDATE mail_accounts SET
  last_synced_at=datetime('now'),sync_status='ok',sync_progress=100,
  last_sync_error='',last_sync_finished_at=datetime('now'),last_error='',updated_at=datetime('now')
WHERE id=?1
"#,
                params![account_id],
            )
            .map_err(|error| error.to_string())?;
        transaction
            .execute(
                r#"
UPDATE mail_sync_runs SET
  status=?2,folders_seen=?3,messages_added=?4,messages_updated=?5,
  warning_message=?6,completed_at=datetime('now')
WHERE id=?1
"#,
                params![
                    run_id,
                    if sync_result.warning.trim().is_empty() {
                        "completed"
                    } else {
                        "completed_with_warning"
                    },
                    sync_result.folders.len() as i64,
                    added,
                    updated,
                    sync_result.warning,
                ],
            )
            .map_err(|error| error.to_string())?;
        transaction.commit().map_err(|error| error.to_string())?;
        Ok((added, updated))
    })();
    let (added, updated) = match persistence {
        Ok(counts) => counts,
        Err(error) => {
            for path in &created_raw_paths {
                let _ = storage::remove_path(path);
            }
            let cancelled = error == "邮箱同步已取消";
            set_sync_status(
                pool,
                account_id,
                if cancelled { "idle" } else { "error" },
                0,
                if cancelled { "" } else { error.as_str() },
            );
            if let Ok(connection) = pool.get() {
                let _ = connection.execute(
                    "UPDATE mail_sync_runs SET status='failed',error_message=?2,completed_at=datetime('now') WHERE id=?1",
                    params![run_id, error],
                );
            }
            return Err(error);
        }
    };
    {
        let connection = pool.get().map_err(|error| error.to_string())?;
        mail_threads::repair_account_thread_keys(&connection, account_id)?;
    }
    let mut cleanup_warnings = Vec::new();
    for relative in post_commit_cleanup {
        match storage::resolve_relative(root, &relative) {
            Ok(path) if path.exists() => {
                if let Err(error) = storage::remove_path(&path) {
                    cleanup_warnings.push(format!("清理旧邮件缓存失败：{error}"));
                }
            }
            Ok(_) => {}
            Err(error) => cleanup_warnings.push(format!("旧邮件缓存路径无效：{error}")),
        }
    }
    if !cleanup_warnings.is_empty() {
        let cleanup_warning = cleanup_warnings.join("；");
        sync_result.warning = if sync_result.warning.trim().is_empty() {
            cleanup_warning
        } else {
            format!("{}；{cleanup_warning}", sync_result.warning)
        };
        if let Ok(connection) = pool.get() {
            let _ = connection.execute(
                "UPDATE mail_sync_runs SET status='completed_with_warning',warning_message=?2 WHERE id=?1",
                params![&run_id, &sync_result.warning],
            );
        }
    }

    Ok(MailSyncSummary {
        account_id: account.id,
        folders_seen: sync_result.folders.len() as i64,
        messages_added: added,
        messages_updated: updated,
        warning: sync_result.warning,
        completed_at: timezone::rfc3339(),
    })
}

pub fn extract_attachment(
    root: &Path,
    pool: &DbPool,
    attachment_id: &str,
) -> Result<String, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    let record: Option<(String, String, String, Option<String>)> = connection
        .query_row(
            r#"
SELECT a.part_id,a.display_name,m.raw_source_path,a.relative_path
FROM mail_message_attachments a
JOIN mail_messages m ON m.id=a.message_id
WHERE a.id=?1
"#,
            params![attachment_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let (part_id, display_name, raw_relative, existing_relative) =
        record.ok_or_else(|| "邮件附件不存在".to_string())?;
    if let Some(relative) = existing_relative {
        let path = storage::resolve_relative(root, &relative)?;
        if path.is_file() {
            return Ok(path.to_string_lossy().to_string());
        }
    }
    let raw_path = storage::resolve_relative(root, &raw_relative)?;
    let raw = fs::read(&raw_path).map_err(|error| format!("读取原始邮件失败：{error}"))?;
    let attachment = mail_mime::attachment_by_part_id(&raw, &part_id)
        .ok_or_else(|| "原始邮件中找不到该附件，请重新同步邮件".to_string())?;
    let message_id: String = connection
        .query_row(
            "SELECT message_id FROM mail_message_attachments WHERE id=?1",
            params![attachment_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    let target_dir = root
        .join("mail")
        .join("attachments")
        .join(safe_component(&message_id));
    fs::create_dir_all(&target_dir).map_err(|error| error.to_string())?;
    let mut target = target_dir.join(safe_component(&display_name));
    if target.exists() {
        let stem = target
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or("attachment");
        let extension = target
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("");
        for index in 2..=9999 {
            let candidate_name = if extension.is_empty() {
                format!("{stem} ({index})")
            } else {
                format!("{stem} ({index}).{extension}")
            };
            let candidate = target_dir.join(candidate_name);
            if !candidate.exists() {
                target = candidate;
                break;
            }
        }
    }
    fs::write(&target, attachment.bytes).map_err(|error| error.to_string())?;
    let relative = storage::relative_string(root, &target)?;
    connection
        .execute(
            "UPDATE mail_message_attachments SET relative_path=?2,downloaded=1,updated_at=datetime('now') WHERE id=?1",
            params![attachment_id, relative],
        )
        .map_err(|error| error.to_string())?;
    Ok(target.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_only_transient_mail_sync_errors() {
        assert!(is_retryable_sync_error("connection reset by peer"));
        assert!(is_retryable_sync_error("IMAP 网络超时"));
        assert!(!is_retryable_sync_error("authentication failed"));
        assert!(!is_retryable_sync_error("network authentication failed"));
        assert!(!is_retryable_sync_error("邮箱同步已取消"));
    }

    #[test]
    fn mail_sync_retry_delay_is_bounded_exponential_backoff() {
        assert_eq!(retry_delay(1), Duration::from_secs(1));
        assert_eq!(retry_delay(2), Duration::from_secs(2));
        assert_eq!(retry_delay(3), Duration::from_secs(4));
        assert_eq!(retry_delay(20), Duration::from_secs(4));
    }
}
