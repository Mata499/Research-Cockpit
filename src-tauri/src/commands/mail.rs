use crate::{
    commands::{files, personal_files},
    models::{
        CursorPage, MailAccount, MailAccountConnectionInput, MailAccountEnabledInput,
        MailAccountSaveInput, MailAccountSummary, MailAttachmentPersonalFileSaveResult,
        MailConnectionTestResult, MailFolder, MailMessage, MailMessageAttachment,
        MailMessageDetail, MailMessageFlagInput, MailMessageListArgs, MailMessageMoveInput,
        MailOAuthAuthorizeResult, MailRuntimeSettings, MailSyncInput, MailSyncResult,
        MailThreadDetail, MailThreadSummary,
    },
    services::{
        credential_store, diagnostics, imap_probe, mail_action_worker, mail_sync, mail_threads,
        oauth,
    },
    state::AppState,
};
use rusqlite::{params, params_from_iter, types::Value, OptionalExtension, Row};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    time::Instant,
};
use tauri::State;
use uuid::Uuid;

#[derive(Debug, Clone)]
struct NormalizedAccount {
    display_name: String,
    email: String,
    provider: String,
    auth_type: String,
    imap_host: String,
    imap_port: u16,
    security: String,
    username: String,
    smtp_host: String,
    smtp_port: u16,
    smtp_security: String,
    smtp_username: String,
    oauth_client_id: String,
    oauth_tenant: String,
}

#[derive(Debug, Clone)]
struct RawMailAccount {
    id: String,
    display_name: String,
    email: String,
    provider: String,
    auth_type: String,
    imap_host: String,
    imap_port: i64,
    security: String,
    username: String,
    smtp_host: String,
    smtp_port: i64,
    smtp_security: String,
    smtp_username: String,
    enabled: bool,
    credential_target: String,
    last_tested_at: Option<String>,
    last_test_status: String,
    last_error: String,
    last_synced_at: Option<String>,
    sync_status: String,
    sync_progress: i64,
    last_sync_error: String,
    oauth_client_id: String,
    oauth_tenant: String,
    created_at: String,
    updated_at: String,
}

#[derive(Debug)]
struct MessageRemoteContext {
    account_id: String,
    folder_id: String,
    folder_special_use: String,
    provider: String,
    remote_name: String,
    remote_uid: i64,
}

const MAIL_ACCOUNTS_LIST_SQL: &str = r#"
SELECT id,display_name,email,provider,auth_type,imap_host,imap_port,security,
       username,smtp_host,smtp_port,smtp_security,smtp_username,enabled,credential_target,
       last_tested_at,last_test_status,last_error,last_synced_at,sync_status,sync_progress,
       last_sync_error,oauth_client_id,oauth_tenant,created_at,updated_at
FROM mail_accounts
ORDER BY enabled DESC,display_name COLLATE NOCASE,email COLLATE NOCASE
"#;

const MAIL_FOLDERS_LIST_SQL: &str = r#"
SELECT id,account_id,remote_name,display_name,delimiter,special_use,selectable,
       message_count,unread_count,last_synced_at
FROM mail_folders
WHERE account_id=?1
ORDER BY CASE special_use
  WHEN 'inbox' THEN 0
  WHEN 'starred' THEN 1
  WHEN 'sent' THEN 2
  WHEN 'drafts' THEN 3
  WHEN 'archive' THEN 4
  WHEN 'junk' THEN 8
  WHEN 'trash' THEN 9
  ELSE 5
END,display_name COLLATE NOCASE
"#;

const MAIL_RECEIVED_SORT_SQL: &str = r#"
COALESCE(
  datetime(m.received_at),
  datetime(
    substr(m.received_at,8,4)||'-'||
    CASE lower(substr(m.received_at,4,3))
      WHEN 'jan' THEN '01' WHEN 'feb' THEN '02' WHEN 'mar' THEN '03'
      WHEN 'apr' THEN '04' WHEN 'may' THEN '05' WHEN 'jun' THEN '06'
      WHEN 'jul' THEN '07' WHEN 'aug' THEN '08' WHEN 'sep' THEN '09'
      WHEN 'oct' THEN '10' WHEN 'nov' THEN '11' WHEN 'dec' THEN '12'
      ELSE ''
    END||'-'||substr(m.received_at,1,2)||' '||substr(m.received_at,13,8)||
    CASE
      WHEN length(m.received_at)>=26
        THEN substr(m.received_at,22,3)||':'||substr(m.received_at,25,2)
      ELSE ''
    END
  ),
  datetime(m.created_at)
)
"#;

const MAIL_ATTACHMENTS_LIST_SQL: &str = r#"
SELECT id,message_id,part_id,display_name,mime_type,size_bytes,relative_path,downloaded,
       personal_file_id
FROM mail_message_attachments
WHERE message_id=?1
ORDER BY display_name COLLATE NOCASE
"#;

fn normalize_email(value: &str) -> Result<String, String> {
    let value = value.trim();
    let valid = value.len() <= 254
        && !value.chars().any(char::is_whitespace)
        && value.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty()
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
        });
    if valid {
        Ok(value.to_string())
    } else {
        Err("邮箱地址格式无效".into())
    }
}

fn normalize_host(value: &str) -> Result<String, String> {
    let value = value.trim().trim_end_matches('.');
    let valid = !value.is_empty()
        && value.len() <= 255
        && !value.chars().any(char::is_whitespace)
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '.' | '-'));
    if valid {
        Ok(value.to_ascii_lowercase())
    } else {
        Err("IMAP 服务器地址无效".into())
    }
}

fn provider_uses_email_as_username(provider: &str) -> bool {
    matches!(provider, "gmail" | "outlook" | "qq" | "163")
}

fn normalize_account(input: &MailAccountConnectionInput) -> Result<NormalizedAccount, String> {
    let display_name = input.display_name.trim();
    if display_name.is_empty() || display_name.chars().count() > 120 {
        return Err("账号名称应为 1–120 个字符".into());
    }
    let provider = match input.provider.trim() {
        "custom" | "gmail" | "outlook" | "qq" | "163" => input.provider.trim(),
        _ => return Err("邮箱服务商无效".into()),
    };
    let auth_type = match input.auth_type.trim() {
        "password" | "oauth2" => input.auth_type.trim(),
        _ => return Err("认证方式无效".into()),
    };
    if auth_type == "oauth2" && !matches!(provider, "gmail" | "outlook") {
        return Err("OAuth2 当前仅支持 Gmail 和 Outlook / Microsoft 365".into());
    }
    if !(1..=65_535).contains(&input.imap_port) {
        return Err("IMAP 端口必须在 1–65535 之间".into());
    }
    if !(1..=65_535).contains(&input.smtp_port) {
        return Err("SMTP 端口必须在 1–65535 之间".into());
    }
    let security = match input.security.trim() {
        "tls" | "starttls" => input.security.trim(),
        _ => return Err("仅允许 TLS 或 STARTTLS 加密连接".into()),
    };
    let smtp_security = match input.smtp_security.trim() {
        "tls" | "starttls" => input.smtp_security.trim(),
        _ => return Err("SMTP 仅允许 TLS 或 STARTTLS 加密连接".into()),
    };
    let email = normalize_email(&input.email)?;
    let username = if provider_uses_email_as_username(provider) {
        email.clone()
    } else {
        let value = input.username.trim();
        if value.is_empty() || value.chars().count() > 254 {
            return Err("登录用户名不能为空且不得超过 254 个字符".into());
        }
        value.to_string()
    };
    let smtp_username = if provider_uses_email_as_username(provider) {
        email.clone()
    } else {
        let value = input.smtp_username.trim();
        if value.is_empty() || value.chars().count() > 254 {
            return Err("SMTP 登录用户名不能为空且不得超过 254 个字符".into());
        }
        value.to_string()
    };
    let oauth_client_id = input
        .oauth_client_id
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_string();
    if auth_type == "oauth2" && oauth_client_id.is_empty() {
        return Err("OAuth2 账号需要填写客户端 ID".into());
    }
    let oauth_tenant = input
        .oauth_tenant
        .as_deref()
        .unwrap_or("common")
        .trim()
        .to_string();
    Ok(NormalizedAccount {
        display_name: display_name.to_string(),
        email,
        provider: provider.to_string(),
        auth_type: auth_type.to_string(),
        imap_host: normalize_host(&input.imap_host)?,
        imap_port: input.imap_port as u16,
        security: security.to_string(),
        username,
        smtp_host: normalize_host(&input.smtp_host)?,
        smtp_port: input.smtp_port as u16,
        smtp_security: smtp_security.to_string(),
        smtp_username,
        oauth_client_id,
        oauth_tenant: if oauth_tenant.is_empty() {
            "common".to_string()
        } else {
            oauth_tenant
        },
    })
}

fn map_folder(row: &Row<'_>) -> rusqlite::Result<MailFolder> {
    Ok(MailFolder {
        id: row.get(0)?,
        account_id: row.get(1)?,
        remote_name: row.get(2)?,
        display_name: row.get(3)?,
        delimiter: row.get(4)?,
        special_use: row.get(5)?,
        selectable: row.get::<_, i64>(6)? != 0,
        message_count: row.get(7)?,
        unread_count: row.get(8)?,
        last_synced_at: row.get(9)?,
    })
}

fn map_message(row: &Row<'_>) -> rusqlite::Result<MailMessage> {
    Ok(MailMessage {
        id: row.get(0)?,
        account_id: row.get(1)?,
        account_name: row.get(2)?,
        folder_id: row.get(3)?,
        folder_name: row.get(4)?,
        folder_special_use: row.get(5)?,
        remote_uid: row.get(6)?,
        subject: row.get(7)?,
        sender_name: row.get(8)?,
        sender_email: row.get(9)?,
        received_at: row.get(10)?,
        is_read: row.get::<_, i64>(11)? != 0,
        is_starred: row.get::<_, i64>(12)? != 0,
        has_attachments: row.get::<_, i64>(13)? != 0,
        preview: row.get(14)?,
    })
}

#[derive(Debug, Clone, Copy)]
struct CanonicalMessageState {
    unread: bool,
    starred: bool,
    has_attachments: bool,
    attachment_count: i64,
}

#[derive(Debug)]
struct MailThreadAccumulator {
    summary: MailThreadSummary,
    canonical_messages: HashMap<String, CanonicalMessageState>,
}

impl MailThreadAccumulator {
    fn merge_canonical_message(
        &mut self,
        canonical_message: String,
        is_read: bool,
        is_starred: bool,
        has_attachments: bool,
        attachment_count: i64,
    ) {
        let incoming = CanonicalMessageState {
            unread: !is_read,
            starred: is_starred,
            has_attachments,
            attachment_count,
        };
        if let Some(current) = self.canonical_messages.get_mut(&canonical_message) {
            if incoming.unread && !current.unread {
                current.unread = true;
                self.summary.unread_count += 1;
            }
            if incoming.starred && !current.starred {
                current.starred = true;
                self.summary.is_starred = true;
            }
            if incoming.has_attachments && !current.has_attachments {
                current.has_attachments = true;
                self.summary.has_attachments = true;
            }
            if incoming.attachment_count > current.attachment_count {
                self.summary.attachment_count +=
                    incoming.attachment_count - current.attachment_count;
                current.attachment_count = incoming.attachment_count;
            }
            return;
        }

        self.summary.message_count += 1;
        if incoming.unread {
            self.summary.unread_count += 1;
        }
        self.summary.is_starred |= incoming.starred;
        self.summary.has_attachments |= incoming.has_attachments;
        self.summary.attachment_count += incoming.attachment_count;
        self.canonical_messages.insert(canonical_message, incoming);
    }
}

fn effective_thread_key(thread_key: &str, message_id: &str, local_id: &str) -> String {
    let thread_key = thread_key.trim();
    if !thread_key.is_empty() {
        return thread_key.to_string();
    }
    let message_id = message_id.trim().trim_matches(['<', '>']).trim();
    if !message_id.is_empty() {
        return message_id.to_string();
    }
    format!("local:{local_id}")
}

fn canonical_message_key(message_id: &str, local_id: &str) -> String {
    let message_id = message_id.trim().trim_matches(['<', '>']).trim();
    if message_id.is_empty() {
        local_id.to_string()
    } else {
        message_id.to_string()
    }
}

fn account_credential_target(
    connection: &rusqlite::Connection,
    account_id: &str,
) -> Result<String, String> {
    connection
        .query_row(
            "SELECT credential_target FROM mail_accounts WHERE id=?1",
            params![account_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "邮箱账号不存在".to_string())
}

fn resolve_secret(
    connection: &rusqlite::Connection,
    account_id: Option<&str>,
    provided: Option<&str>,
) -> Result<String, String> {
    if let Some(value) = provided.map(str::trim).filter(|value| !value.is_empty()) {
        return Ok(value.to_string());
    }
    let account_id =
        account_id.ok_or_else(|| "请输入密码、客户端授权码或完成 OAuth2 授权".to_string())?;
    let target = account_credential_target(connection, account_id)?;
    credential_store::read(&target)?
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "Windows 凭据管理器中没有该账号的凭据".to_string())
}

fn probe_account(
    account: &NormalizedAccount,
    stored_secret: String,
) -> Result<MailConnectionTestResult, String> {
    let secret = if account.auth_type == "oauth2" {
        oauth::access_token(&stored_secret)?.0
    } else {
        stored_secret
    };
    let result = imap_probe::probe(imap_probe::ImapProbeConfig {
        host: account.imap_host.clone(),
        port: account.imap_port,
        security: account.security.clone(),
        username: account.username.clone(),
        password: secret,
        auth_type: account.auth_type.clone(),
    })?;
    Ok(MailConnectionTestResult {
        success: result.success,
        greeting: result.greeting,
        capabilities: result.capabilities,
        elapsed_ms: result.elapsed_ms,
        checked_at: result.checked_at,
    })
}

fn update_test_status(
    connection: &rusqlite::Connection,
    account_id: &str,
    status: &str,
    error: &str,
) -> Result<(), String> {
    connection
        .execute(
            r#"
UPDATE mail_accounts SET
  last_tested_at=datetime('now'),last_test_status=?2,last_error=?3,updated_at=datetime('now')
WHERE id=?1
"#,
            params![account_id, status, error],
        )
        .map_err(|db_error| db_error.to_string())?;
    Ok(())
}

fn save_account_record(
    state: &AppState,
    input: MailAccountSaveInput,
    normalized: &NormalizedAccount,
    credential_secret: Option<&str>,
    test: Option<&MailConnectionTestResult>,
) -> Result<String, String> {
    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let is_new_account = input.id.is_none();
    let id = input
        .id
        .clone()
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let credential_target = if input.id.is_some() {
        account_credential_target(&connection, &id)?
    } else {
        credential_store::credential_target(&id)
    };
    let previous_secret = credential_store::read(&credential_target)?;
    if let Some(secret) = credential_secret {
        credential_store::write(&credential_target, &normalized.username, secret)?;
    }
    let checked_at = test.map(|value| value.checked_at.as_str());
    let test_status = if test.is_some() { "ok" } else { "untested" };
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    let changed = if input.id.is_some() {
        transaction.execute(
            r#"
UPDATE mail_accounts SET
  display_name=?2,email=?3,provider=?4,auth_type=?5,imap_host=?6,imap_port=?7,
  security=?8,username=?9,smtp_host=?10,smtp_port=?11,smtp_security=?12,smtp_username=?13,
  enabled=?14,last_tested_at=?15,last_test_status=?16,last_error='',oauth_client_id=?17,
  oauth_tenant=?18,updated_at=datetime('now')
WHERE id=?1
"#,
            params![
                id,
                normalized.display_name,
                normalized.email,
                normalized.provider,
                normalized.auth_type,
                normalized.imap_host,
                i64::from(normalized.imap_port),
                normalized.security,
                normalized.username,
                normalized.smtp_host,
                i64::from(normalized.smtp_port),
                normalized.smtp_security,
                normalized.smtp_username,
                if input.enabled { 1_i64 } else { 0_i64 },
                checked_at,
                test_status,
                normalized.oauth_client_id,
                normalized.oauth_tenant,
            ],
        )
    } else {
        transaction.execute(
            r#"
INSERT INTO mail_accounts(
  id,display_name,email,provider,auth_type,imap_host,imap_port,security,username,
  smtp_host,smtp_port,smtp_security,smtp_username,credential_target,enabled,last_tested_at,
  last_test_status,last_error,oauth_client_id,oauth_tenant
) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,'',?18,?19)
"#,
            params![
                id,
                normalized.display_name,
                normalized.email,
                normalized.provider,
                normalized.auth_type,
                normalized.imap_host,
                i64::from(normalized.imap_port),
                normalized.security,
                normalized.username,
                normalized.smtp_host,
                i64::from(normalized.smtp_port),
                normalized.smtp_security,
                normalized.smtp_username,
                credential_target,
                if input.enabled { 1_i64 } else { 0_i64 },
                checked_at,
                test_status,
                normalized.oauth_client_id,
                normalized.oauth_tenant,
            ],
        )
    }
    .map_err(|error| {
        let message = error.to_string();
        if message.contains("UNIQUE constraint failed") {
            "该邮箱账号已经存在".to_string()
        } else {
            message
        }
    });
    let result = changed.and_then(|count| {
        if count == 1 {
            transaction.commit().map_err(|error| error.to_string())
        } else {
            Err("邮箱账号不存在或未保存".into())
        }
    });
    if let Err(error) = result {
        if credential_secret.is_some() {
            if let Some(previous) = previous_secret {
                let _ =
                    credential_store::write(&credential_target, &normalized.username, &previous);
            } else {
                let _ = credential_store::delete(&credential_target);
            }
        }
        return Err(error);
    }
    if is_new_account {
        reset_mail_background_sync_schedule(&connection)?;
    }
    Ok(id)
}

fn unread_thread_count(connection: &rusqlite::Connection, inbox_only: bool) -> Result<i64, String> {
    let inbox_clause = if inbox_only {
        "AND f.special_use='inbox'"
    } else {
        ""
    };
    connection
        .query_row(
            &format!(
                r#"
SELECT COUNT(*)
FROM (
  SELECT m.account_id,
         COALESCE(
           NULLIF(trim(m.thread_key),''),
           NULLIF(trim(m.message_id_header),''),
           'local:'||m.id
         ) AS conversation_key
  FROM mail_messages m
  JOIN mail_folders f ON f.id=m.folder_id
  WHERE m.remote_deleted=0
    AND m.is_read=0
    AND NOT EXISTS (SELECT 1 FROM mail_action_queue queued_action WHERE queued_action.message_id=m.id AND queued_action.status IN ('pending','running','retry','remote_done'))
    {inbox_clause}
  GROUP BY m.account_id,conversation_key
) unread_threads
"#
            ),
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn mail_accounts_summary(state: State<'_, AppState>) -> Result<MailAccountSummary, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    mail_threads::ensure_thread_keys_repaired(&connection)?;
    let unread_threads = unread_thread_count(&connection, false)?;
    let inbox_unread_threads = unread_thread_count(&connection, true)?;
    connection
        .query_row(
            r#"
SELECT
  (SELECT COUNT(*) FROM mail_accounts),
  (SELECT COUNT(*) FROM mail_accounts WHERE enabled=1),
  (SELECT COUNT(*) FROM mail_accounts WHERE last_test_status='ok'),
  (SELECT COUNT(*) FROM mail_messages m WHERE remote_deleted=0 AND NOT EXISTS (SELECT 1 FROM mail_action_queue q WHERE q.message_id=m.id AND q.status IN ('pending','running','retry','remote_done'))),
  (SELECT COUNT(*) FROM mail_messages m WHERE remote_deleted=0 AND is_read=0 AND NOT EXISTS (SELECT 1 FROM mail_action_queue q WHERE q.message_id=m.id AND q.status IN ('pending','running','retry','remote_done')))
"#,
            [],
            |row| {
                Ok(MailAccountSummary {
                    total_accounts: row.get(0)?,
                    enabled_accounts: row.get(1)?,
                    connected_accounts: row.get(2)?,
                    stored_messages: row.get(3)?,
                    unread_messages: row.get(4)?,
                    unread_threads,
                    inbox_unread_threads,
                })
            },
        )
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn mail_accounts_list(state: State<'_, AppState>) -> Result<Vec<MailAccount>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(MAIL_ACCOUNTS_LIST_SQL)
        .map_err(|error| error.to_string())?;
    let raw = statement
        .query_map([], |row| {
            Ok(RawMailAccount {
                id: row.get(0)?,
                display_name: row.get(1)?,
                email: row.get(2)?,
                provider: row.get(3)?,
                auth_type: row.get(4)?,
                imap_host: row.get(5)?,
                imap_port: row.get(6)?,
                security: row.get(7)?,
                username: row.get(8)?,
                smtp_host: row.get(9)?,
                smtp_port: row.get(10)?,
                smtp_security: row.get(11)?,
                smtp_username: row.get(12)?,
                enabled: row.get::<_, i64>(13)? != 0,
                credential_target: row.get(14)?,
                last_tested_at: row.get(15)?,
                last_test_status: row.get(16)?,
                last_error: row.get(17)?,
                last_synced_at: row.get(18)?,
                sync_status: row.get(19)?,
                sync_progress: row.get(20)?,
                last_sync_error: row.get(21)?,
                oauth_client_id: row.get(22)?,
                oauth_tenant: row.get(23)?,
                created_at: row.get(24)?,
                updated_at: row.get(25)?,
            })
        })
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    drop(statement);
    raw.into_iter()
        .map(|item| {
            let has_secret = credential_store::read(&item.credential_target)?.is_some();
            Ok(MailAccount {
                id: item.id,
                display_name: item.display_name,
                email: item.email,
                provider: item.provider,
                auth_type: item.auth_type,
                imap_host: item.imap_host,
                imap_port: item.imap_port,
                security: item.security,
                username: item.username,
                smtp_host: item.smtp_host,
                smtp_port: item.smtp_port,
                smtp_security: item.smtp_security,
                smtp_username: item.smtp_username,
                enabled: item.enabled,
                has_secret,
                last_tested_at: item.last_tested_at,
                last_test_status: item.last_test_status,
                last_error: item.last_error,
                last_synced_at: item.last_synced_at,
                sync_status: item.sync_status,
                sync_progress: item.sync_progress,
                last_sync_error: item.last_sync_error,
                oauth_client_id: item.oauth_client_id,
                oauth_tenant: item.oauth_tenant,
                created_at: item.created_at,
                updated_at: item.updated_at,
            })
        })
        .collect()
}

#[tauri::command]
pub async fn mail_account_test(
    state: State<'_, AppState>,
    input: MailAccountConnectionInput,
) -> Result<MailConnectionTestResult, String> {
    let normalized = normalize_account(&input)?;
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let stored_secret = resolve_secret(
        &connection,
        input.account_id.as_deref(),
        input.password.as_deref(),
    )?;
    drop(connection);
    let result =
        tauri::async_runtime::spawn_blocking(move || probe_account(&normalized, stored_secret))
            .await
            .map_err(|error| error.to_string())?;
    if let Some(account_id) = input.account_id.as_deref() {
        let connection = pool.get().map_err(|error| error.to_string())?;
        match &result {
            Ok(_) => update_test_status(&connection, account_id, "ok", "")?,
            Err(error) => update_test_status(&connection, account_id, "error", error)?,
        }
    }
    result
}

#[tauri::command]
pub async fn mail_account_save(
    state: State<'_, AppState>,
    input: MailAccountSaveInput,
) -> Result<String, String> {
    let connection_input = MailAccountConnectionInput {
        account_id: input.id.clone(),
        display_name: input.display_name.clone(),
        email: input.email.clone(),
        provider: input.provider.clone(),
        auth_type: input.auth_type.clone(),
        imap_host: input.imap_host.clone(),
        imap_port: input.imap_port,
        security: input.security.clone(),
        username: input.username.clone(),
        smtp_host: input.smtp_host.clone(),
        smtp_port: input.smtp_port,
        smtp_security: input.smtp_security.clone(),
        smtp_username: input.smtp_username.clone(),
        password: input.password.clone(),
        oauth_client_id: input.oauth_client_id.clone(),
        oauth_tenant: input.oauth_tenant.clone(),
    };
    let normalized = normalize_account(&connection_input)?;
    if normalized.auth_type == "oauth2" {
        return Err("OAuth2 账号请使用“浏览器授权并保存”".into());
    }
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let password = resolve_secret(&connection, input.id.as_deref(), input.password.as_deref())?;
    drop(connection);
    let probe_account_value = normalized.clone();
    let probe_secret = password.clone();
    let test = tauri::async_runtime::spawn_blocking(move || {
        probe_account(&probe_account_value, probe_secret)
    })
    .await
    .map_err(|error| error.to_string())??;
    save_account_record(&state, input, &normalized, Some(&password), Some(&test))
}

#[tauri::command]
pub async fn mail_account_oauth_authorize(
    state: State<'_, AppState>,
    input: MailAccountSaveInput,
) -> Result<MailOAuthAuthorizeResult, String> {
    let connection_input = MailAccountConnectionInput {
        account_id: input.id.clone(),
        display_name: input.display_name.clone(),
        email: input.email.clone(),
        provider: input.provider.clone(),
        auth_type: "oauth2".into(),
        imap_host: input.imap_host.clone(),
        imap_port: input.imap_port,
        security: input.security.clone(),
        username: input.username.clone(),
        smtp_host: input.smtp_host.clone(),
        smtp_port: input.smtp_port,
        smtp_security: input.smtp_security.clone(),
        smtp_username: input.smtp_username.clone(),
        password: None,
        oauth_client_id: input.oauth_client_id.clone(),
        oauth_tenant: input.oauth_tenant.clone(),
    };
    let normalized = normalize_account(&connection_input)?;
    let provider = normalized.provider.clone();
    let client_id = normalized.oauth_client_id.clone();
    let mut client_secret = input
        .oauth_client_secret
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_string();
    if client_secret.is_empty() {
        if let Some(account_id) = input.id.as_deref() {
            let pool = state.pool();
            let connection = pool.get().map_err(|error| error.to_string())?;
            let credential_target = account_credential_target(&connection, account_id)?;
            if let Some(existing_secret) = credential_store::read(&credential_target)? {
                client_secret =
                    oauth::stored_client_secret(&existing_secret, &client_id).unwrap_or_default();
            }
        }
    }
    let tenant = normalized.oauth_tenant.clone();
    let email = normalized.email.clone();
    let authorization = tauri::async_runtime::spawn_blocking(move || {
        oauth::authorize(&provider, &client_id, &client_secret, &tenant, &email)
    })
    .await
    .map_err(|error| error.to_string())??;
    let access_token = oauth::access_token(&authorization.token_json)?.0;
    let probe_value = normalized.clone();
    let probe = tauri::async_runtime::spawn_blocking(move || {
        imap_probe::probe(imap_probe::ImapProbeConfig {
            host: probe_value.imap_host,
            port: probe_value.imap_port,
            security: probe_value.security,
            username: probe_value.username,
            password: access_token,
            auth_type: "oauth2".into(),
        })
    })
    .await
    .map_err(|error| error.to_string())??;
    let test = MailConnectionTestResult {
        success: probe.success,
        greeting: probe.greeting,
        capabilities: probe.capabilities,
        elapsed_ms: probe.elapsed_ms,
        checked_at: probe.checked_at,
    };
    let mut oauth_input = input;
    oauth_input.auth_type = "oauth2".into();
    let id = save_account_record(
        &state,
        oauth_input,
        &normalized,
        Some(&authorization.token_json),
        Some(&test),
    )?;
    Ok(MailOAuthAuthorizeResult {
        account_id: id,
        expires_at: authorization.expires_at,
        has_refresh_token: authorization.has_refresh_token,
    })
}

#[tauri::command]
pub fn mail_account_set_enabled(
    state: State<'_, AppState>,
    input: MailAccountEnabledInput,
) -> Result<(), String> {
    let _operation = state.operation_guard();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let changed = connection
        .execute(
            "UPDATE mail_accounts SET enabled=?2,updated_at=datetime('now') WHERE id=?1",
            params![input.id, if input.enabled { 1_i64 } else { 0_i64 }],
        )
        .map_err(|error| error.to_string())?;
    if changed == 1 {
        reset_mail_background_sync_schedule(&connection)?;
        Ok(())
    } else {
        Err("邮箱账号不存在".into())
    }
}

#[tauri::command]
pub fn mail_account_delete(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let _operation = state.operation_guard();
    let root = state.data_root();
    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    let (target, username): (String, String) = transaction
        .query_row(
            "SELECT credential_target,username FROM mail_accounts WHERE id=?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "邮箱账号不存在".to_string())?;
    let draft_ids = {
        let mut statement = transaction
            .prepare("SELECT id FROM mail_compose_drafts WHERE account_id=?1")
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map(params![&id], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?;
        let values = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        drop(statement);
        values
    };
    let message_ids = {
        let mut statement = transaction
            .prepare("SELECT id FROM mail_messages WHERE account_id=?1")
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map(params![&id], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?;
        let values = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        drop(statement);
        values
    };
    let previous_secret = credential_store::read(&target)?;
    credential_store::delete(&target)?;
    transaction
        .execute(
            "DELETE FROM app_settings WHERE key=?1",
            params![format!("mail_signature:{}", &id)],
        )
        .map_err(|error| error.to_string())?;
    let disabled_accounts_raw: Option<String> = transaction
        .query_row(
            "SELECT value FROM app_settings WHERE key='mail_notification_disabled_accounts'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    if let Some(raw) = disabled_accounts_raw {
        let mut disabled_accounts = serde_json::from_str::<Vec<String>>(&raw).unwrap_or_default();
        let previous_len = disabled_accounts.len();
        disabled_accounts.retain(|account_id| account_id != &id);
        if disabled_accounts.len() != previous_len {
            transaction
                .execute(
                    "UPDATE app_settings SET value=?1,updated_at=datetime('now') \
                     WHERE key='mail_notification_disabled_accounts'",
                    params![serde_json::to_string(&disabled_accounts)
                        .map_err(|error| error.to_string())?],
                )
                .map_err(|error| error.to_string())?;
        }
    }
    let result = transaction
        .execute("DELETE FROM mail_accounts WHERE id=?1", params![&id])
        .map_err(|error| error.to_string())
        .and_then(|changed| {
            if changed == 1 {
                transaction.commit().map_err(|error| error.to_string())
            } else {
                Err("邮箱账号不存在".into())
            }
        });
    if let Err(error) = result {
        if let Some(secret) = previous_secret {
            let _ = credential_store::write(&target, &username, &secret);
        }
        return Err(error);
    }
    // Orphaned mail directories must not be swallowed silently; ignore
    // NotFound (nothing synced yet) but log real cleanup failures.
    if let Err(error) = std::fs::remove_dir_all(root.join("mail").join("raw").join(&id)) {
        if error.kind() != std::io::ErrorKind::NotFound {
            diagnostics::record_log(
                &pool,
                "warn",
                "mail",
                "删除邮箱原始邮件目录失败",
                serde_json::json!({"accountId": &id, "error": error.to_string()}),
            );
        }
    }
    for draft_id in draft_ids {
        if let Err(error) =
            std::fs::remove_dir_all(root.join("mail").join("drafts").join(&draft_id))
        {
            if error.kind() != std::io::ErrorKind::NotFound {
                diagnostics::record_log(
                    &pool,
                    "warn",
                    "mail",
                    "删除邮箱草稿附件目录失败",
                    serde_json::json!({"draftId": &draft_id, "error": error.to_string()}),
                );
            }
        }
    }
    for message_id in message_ids {
        if let Err(error) =
            std::fs::remove_dir_all(root.join("mail").join("attachments").join(&message_id))
        {
            if error.kind() != std::io::ErrorKind::NotFound {
                diagnostics::record_log(
                    &pool,
                    "warn",
                    "mail",
                    "删除邮件附件目录失败",
                    serde_json::json!({"messageId": &message_id, "error": error.to_string()}),
                );
            }
        }
    }
    Ok(())
}

#[tauri::command]
pub fn mail_folders_list(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<Vec<MailFolder>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(MAIL_FOLDERS_LIST_SQL)
        .map_err(|error| error.to_string())?;
    let folders = statement
        .query_map(params![account_id], map_folder)
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    Ok(folders)
}

fn fts_search_term(query: &str) -> String {
    format!("\"{}\"", query.replace('\"', "\"\""))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct MailSearchSpec {
    text_terms: Vec<String>,
    from_terms: Vec<String>,
    to_terms: Vec<String>,
    cc_terms: Vec<String>,
    subject_terms: Vec<String>,
    attachment_terms: Vec<String>,
    after: Option<String>,
    before: Option<String>,
    has_attachment: Option<bool>,
    is_read: Option<bool>,
    is_starred: Option<bool>,
}

fn split_mail_search_tokens(query: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut escaped = false;

    for character in query.chars() {
        if escaped {
            current.push(character);
            escaped = false;
            continue;
        }
        if character == '\\' && quoted {
            escaped = true;
            continue;
        }
        if character == '"' {
            quoted = !quoted;
            continue;
        }
        if character.is_whitespace() && !quoted {
            if !current.trim().is_empty() {
                tokens.push(current.trim().to_string());
                current.clear();
            }
            continue;
        }
        current.push(character);
    }
    if escaped {
        current.push('\\');
    }
    if !current.trim().is_empty() {
        tokens.push(current.trim().to_string());
    }
    tokens
}

fn valid_search_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit())
}

fn parse_mail_search(query: &str) -> MailSearchSpec {
    let mut spec = MailSearchSpec::default();
    for token in split_mail_search_tokens(query) {
        let Some((raw_key, raw_value)) = token.split_once(':') else {
            spec.text_terms.push(token);
            continue;
        };
        let key = raw_key.trim().to_ascii_lowercase();
        let value = raw_value.trim();
        if value.is_empty() {
            spec.text_terms.push(token);
            continue;
        }
        match key.as_str() {
            "from" => spec.from_terms.push(value.to_string()),
            "to" => spec.to_terms.push(value.to_string()),
            "cc" => spec.cc_terms.push(value.to_string()),
            "subject" => spec.subject_terms.push(value.to_string()),
            "attachment" | "filename" => spec.attachment_terms.push(value.to_string()),
            "after" if valid_search_date(value) => spec.after = Some(value.to_string()),
            "before" if valid_search_date(value) => spec.before = Some(value.to_string()),
            "has" => match value.to_ascii_lowercase().as_str() {
                "attachment" | "attachments" => spec.has_attachment = Some(true),
                "noattachment" | "no-attachment" | "none" => spec.has_attachment = Some(false),
                _ => spec.text_terms.push(token),
            },
            "is" => match value.to_ascii_lowercase().as_str() {
                "unread" => spec.is_read = Some(false),
                "read" => spec.is_read = Some(true),
                "starred" => spec.is_starred = Some(true),
                "unstarred" => spec.is_starred = Some(false),
                _ => spec.text_terms.push(token),
            },
            _ => spec.text_terms.push(token),
        }
    }
    spec
}

fn mail_search_without_thread_state(query: &str) -> String {
    split_mail_search_tokens(query)
        .into_iter()
        .filter(|token| {
            let Some((key, value)) = token.split_once(':') else {
                return true;
            };
            !key.eq_ignore_ascii_case("is")
                || !matches!(
                    value.to_ascii_lowercase().as_str(),
                    "read" | "unread" | "starred" | "unstarred"
                )
        })
        .map(|token| {
            if token.chars().any(char::is_whitespace) {
                format!("\"{}\"", token.replace('"', "\"\""))
            } else {
                token
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn push_like_clause(
    clauses: &mut Vec<String>,
    values: &mut Vec<Value>,
    expression: &str,
    terms: &[String],
) {
    for term in terms {
        clauses.push(format!("{expression} LIKE '%'||?||'%'"));
        values.push(Value::Text(term.clone()));
    }
}

fn push_text_search_clause(clauses: &mut Vec<String>, values: &mut Vec<Value>, term: &str) {
    if term.chars().count() >= 3 {
        clauses.push(
            "EXISTS(SELECT 1 FROM mail_message_search \
             WHERE mail_message_search MATCH ? AND message_id=m.id)"
                .to_string(),
        );
        values.push(Value::Text(fts_search_term(term)));
    } else {
        clauses.push(
            r#"(
  m.subject LIKE '%'||?||'%'
  OR m.sender_name LIKE '%'||?||'%'
  OR m.sender_email LIKE '%'||?||'%'
  OR m.recipients_json LIKE '%'||?||'%'
  OR m.cc_json LIKE '%'||?||'%'
  OR m.preview LIKE '%'||?||'%'
  OR m.text_body LIKE '%'||?||'%'
  OR EXISTS(
    SELECT 1 FROM mail_message_attachments short_attachment
    WHERE short_attachment.message_id=m.id
      AND short_attachment.display_name LIKE '%'||?||'%'
  )
)"#
            .to_string(),
        );
        for _ in 0..8 {
            values.push(Value::Text(term.to_string()));
        }
    }
}

fn reset_mail_background_sync_schedule(connection: &rusqlite::Connection) -> Result<(), String> {
    connection
        .execute(
            "DELETE FROM app_settings WHERE key='mail_last_background_sync_at'",
            [],
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn mail_message_filter(
    account_id: &str,
    folder_id: &str,
    folder_special_use: &str,
    query: &str,
    unread_only: bool,
    starred_only: bool,
) -> (String, Vec<Value>) {
    let mut clauses = vec![
        "m.remote_deleted=0".to_string(),
        "NOT EXISTS (SELECT 1 FROM mail_action_queue queued_action WHERE queued_action.message_id=m.id AND queued_action.status IN ('pending','running','retry','remote_done'))".to_string(),
    ];
    let mut values = Vec::<Value>::new();

    if !account_id.is_empty() {
        clauses.push("m.account_id=?".to_string());
        values.push(Value::Text(account_id.to_string()));
    }
    if !folder_id.is_empty() {
        clauses.push("m.folder_id=?".to_string());
        values.push(Value::Text(folder_id.to_string()));
    } else {
        match folder_special_use {
            "inbox" | "sent" | "drafts" | "junk" | "all" => {
                clauses.push(
                    "m.folder_id IN (SELECT id FROM mail_folders WHERE special_use=?)".to_string(),
                );
                values.push(Value::Text(folder_special_use.to_string()));
            }
            "trash" => {
                clauses.push(
                    r#"m.folder_id IN (
  SELECT id FROM mail_folders
  WHERE special_use='trash'
     OR lower(remote_name) LIKE '%trash%'
     OR lower(display_name) LIKE '%trash%'
     OR lower(remote_name) LIKE '%deleted%'
     OR lower(display_name) LIKE '%deleted%'
     OR display_name LIKE '%已删除%'
     OR display_name LIKE '%垃圾箱%'
     OR display_name LIKE '%回收站%'
     OR remote_name LIKE '%已删除%'
     OR remote_name LIKE '%垃圾箱%'
     OR remote_name LIKE '%回收站%'
)"#
                    .to_string(),
                );
            }
            "archive" => {
                clauses.push(
                    r#"(
  m.folder_id IN (SELECT id FROM mail_folders WHERE special_use='archive')
  OR (
    m.folder_id IN (SELECT id FROM mail_folders WHERE special_use='all')
    AND NOT EXISTS (
      SELECT 1
      FROM mail_messages inbox_message
      JOIN mail_folders inbox_folder ON inbox_folder.id=inbox_message.folder_id
      WHERE inbox_message.account_id=m.account_id
        AND inbox_message.remote_deleted=0
        AND NOT EXISTS (SELECT 1 FROM mail_action_queue queued_action WHERE queued_action.message_id=inbox_message.id AND queued_action.status IN ('pending','running','retry','remote_done'))
        AND inbox_folder.special_use='inbox'
        AND (
          (trim(m.message_id_header)<>'' AND inbox_message.message_id_header=m.message_id_header)
          OR (
            trim(m.message_id_header)=''
            AND inbox_message.thread_key=m.thread_key
            AND inbox_message.subject=m.subject
            AND COALESCE(inbox_message.received_at,'')=COALESCE(m.received_at,'')
          )
        )
    )
  )
)"#
                        .to_string(),
                );
            }
            _ => {}
        }
    }

    let search = parse_mail_search(query);
    for term in &search.text_terms {
        push_text_search_clause(&mut clauses, &mut values, term);
    }
    push_like_clause(
        &mut clauses,
        &mut values,
        "trim(m.sender_name || ' ' || m.sender_email)",
        &search.from_terms,
    );
    push_like_clause(
        &mut clauses,
        &mut values,
        "m.recipients_json",
        &search.to_terms,
    );
    push_like_clause(&mut clauses, &mut values, "m.cc_json", &search.cc_terms);
    push_like_clause(
        &mut clauses,
        &mut values,
        "m.subject",
        &search.subject_terms,
    );
    for term in &search.attachment_terms {
        clauses.push(
            "EXISTS(SELECT 1 FROM mail_message_attachments named_attachment \
             WHERE named_attachment.message_id=m.id AND named_attachment.display_name LIKE '%'||?||'%')"
                .to_string(),
        );
        values.push(Value::Text(term.clone()));
    }
    if let Some(after) = &search.after {
        clauses.push(format!("date({MAIL_RECEIVED_SORT_SQL}) >= date(?)"));
        values.push(Value::Text(after.clone()));
    }
    if let Some(before) = &search.before {
        clauses.push(format!("date({MAIL_RECEIVED_SORT_SQL}) <= date(?)"));
        values.push(Value::Text(before.clone()));
    }
    if let Some(has_attachment) = search.has_attachment {
        clauses.push(if has_attachment {
            "(m.has_attachments=1 OR EXISTS(SELECT 1 FROM mail_message_attachments has_attachment WHERE has_attachment.message_id=m.id))".to_string()
        } else {
            "m.has_attachments=0 AND NOT EXISTS(SELECT 1 FROM mail_message_attachments has_attachment WHERE has_attachment.message_id=m.id)".to_string()
        });
    }
    if let Some(is_read) = search.is_read {
        clauses.push(
            if is_read {
                "m.is_read=1"
            } else {
                "m.is_read=0"
            }
            .to_string(),
        );
    }
    if let Some(is_starred) = search.is_starred {
        clauses.push(
            if is_starred {
                "m.is_starred=1"
            } else {
                "m.is_starred=0"
            }
            .to_string(),
        );
    }
    if unread_only {
        clauses.push("m.is_read=0".to_string());
    }
    if starred_only {
        clauses.push("m.is_starred=1".to_string());
    }

    (format!("WHERE {}", clauses.join("\n  AND ")), values)
}

#[tauri::command]
pub fn mail_messages_list(
    state: State<'_, AppState>,
    args: MailMessageListArgs,
) -> Result<CursorPage<MailMessage>, String> {
    let account_id = args.account_id.unwrap_or_default();
    let folder_id = args.folder_id.unwrap_or_default();
    let folder_special_use = args
        .folder_special_use
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let query = args.query.unwrap_or_default().trim().to_string();
    let unread_only = args.unread_only.unwrap_or(false);
    let starred_only = args.starred_only.unwrap_or(false);
    let offset = args.offset.unwrap_or(0).max(0);
    let limit = args.limit.unwrap_or(60).clamp(1, 200);
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let (where_sql, filter_params) = mail_message_filter(
        &account_id,
        &folder_id,
        &folder_special_use,
        &query,
        unread_only,
        starred_only,
    );
    let total = connection
        .query_row(
            &format!("SELECT COUNT(*) FROM mail_messages m {where_sql}"),
            params_from_iter(filter_params.iter()),
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    let sql = format!(
        r#"
SELECT m.id,m.account_id,a.display_name,m.folder_id,f.display_name,f.special_use,m.remote_uid,
       m.subject,m.sender_name,m.sender_email,m.received_at,m.is_read,m.is_starred,
       m.has_attachments,m.preview
FROM mail_messages m
JOIN mail_accounts a ON a.id=m.account_id
JOIN mail_folders f ON f.id=m.folder_id
{where_sql}
ORDER BY {MAIL_RECEIVED_SORT_SQL} DESC,m.remote_uid DESC,m.id DESC
LIMIT ? OFFSET ?
"#
    );
    let mut list_params = filter_params;
    list_params.push(Value::Integer(limit));
    list_params.push(Value::Integer(offset));
    let mut statement = connection
        .prepare(&sql)
        .map_err(|error| error.to_string())?;
    let items = statement
        .query_map(params_from_iter(list_params.iter()), map_message)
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
pub fn mail_threads_list(
    state: State<'_, AppState>,
    args: MailMessageListArgs,
) -> Result<CursorPage<MailThreadSummary>, String> {
    let account_id = args.account_id.unwrap_or_default();
    let folder_id = args.folder_id.unwrap_or_default();
    let folder_special_use = args
        .folder_special_use
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let query = args.query.unwrap_or_default().trim().to_string();
    let thread_search = parse_mail_search(&query);
    let message_query = mail_search_without_thread_state(&query);
    let unread_only = args.unread_only.unwrap_or(false);
    let starred_only = args.starred_only.unwrap_or(false);
    let offset = args.offset.unwrap_or(0).max(0);
    let limit = args.limit.unwrap_or(60).clamp(1, 200);
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    mail_threads::ensure_thread_keys_repaired(&connection)?;

    let (where_sql, filter_params) = mail_message_filter(
        &account_id,
        &folder_id,
        &folder_special_use,
        &message_query,
        false,
        false,
    );
    let sql = format!(
        r#"
SELECT m.id,m.account_id,a.display_name,f.display_name,m.message_id_header,m.thread_key,
       m.subject,m.sender_name,m.sender_email,m.received_at,m.is_read,m.is_starred,
       m.has_attachments,m.preview,
       (SELECT COUNT(*) FROM mail_message_attachments attachment WHERE attachment.message_id=m.id)
FROM mail_messages m
JOIN mail_accounts a ON a.id=m.account_id
JOIN mail_folders f ON f.id=m.folder_id
{where_sql}
ORDER BY {MAIL_RECEIVED_SORT_SQL} DESC,m.remote_uid DESC,m.id DESC
"#
    );
    let mut statement = connection
        .prepare(&sql)
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map(params_from_iter(filter_params.iter()), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, String>(8)?,
                row.get::<_, Option<String>>(9)?,
                row.get::<_, i64>(10)? != 0,
                row.get::<_, i64>(11)? != 0,
                row.get::<_, i64>(12)? != 0,
                row.get::<_, String>(13)?,
                row.get::<_, i64>(14)?,
            ))
        })
        .map_err(|error| error.to_string())?;

    let mut threads = Vec::<MailThreadAccumulator>::new();
    let mut thread_indexes = HashMap::<String, usize>::new();
    for row in rows {
        let (
            id,
            account_id,
            account_name,
            folder_name,
            message_id,
            thread_key,
            subject,
            sender_name,
            sender_email,
            received_at,
            is_read,
            is_starred,
            has_attachments,
            preview,
            attachment_count,
        ) = row.map_err(|error| error.to_string())?;
        let thread_key = effective_thread_key(&thread_key, &message_id, &id);
        let canonical_message = canonical_message_key(&message_id, &id);
        let composite_key = format!("{account_id}\u{1f}{thread_key}");
        let index = if let Some(index) = thread_indexes.get(&composite_key) {
            *index
        } else {
            let index = threads.len();
            thread_indexes.insert(composite_key, index);
            threads.push(MailThreadAccumulator {
                summary: MailThreadSummary {
                    id: id.clone(),
                    account_id: account_id.clone(),
                    account_name,
                    folder_name,
                    thread_key: thread_key.clone(),
                    subject,
                    sender_name,
                    sender_email,
                    received_at,
                    is_read: true,
                    is_starred: false,
                    has_attachments: false,
                    preview,
                    message_count: 0,
                    unread_count: 0,
                    attachment_count: 0,
                },
                canonical_messages: HashMap::new(),
            });
            index
        };
        let thread = &mut threads[index];
        thread.merge_canonical_message(
            canonical_message,
            is_read,
            is_starred,
            has_attachments,
            attachment_count,
        );
    }

    let filtered = threads
        .into_iter()
        .map(|mut item| {
            item.summary.is_read = item.summary.unread_count == 0;
            item.summary
        })
        .filter(|item| !unread_only || item.unread_count > 0)
        .filter(|item| !starred_only || item.is_starred)
        .filter(|item| match thread_search.is_read {
            Some(is_read) => item.is_read == is_read,
            None => true,
        })
        .filter(|item| match thread_search.is_starred {
            Some(is_starred) => item.is_starred == is_starred,
            None => true,
        })
        .collect::<Vec<_>>();
    let total = filtered.len() as i64;
    let items = filtered
        .into_iter()
        .skip(offset as usize)
        .take(limit as usize)
        .collect();
    Ok(CursorPage {
        items,
        total,
        offset,
        limit,
    })
}

fn load_mail_message_detail(
    connection: &rusqlite::Connection,
    id: &str,
) -> Result<MailMessageDetail, String> {
    let message = connection
        .query_row(
            r#"
SELECT m.id,m.account_id,a.display_name,m.folder_id,f.display_name,f.special_use,m.remote_uid,
       m.subject,m.sender_name,m.sender_email,m.received_at,m.is_read,m.is_starred,
       m.has_attachments,m.preview
FROM mail_messages m
JOIN mail_accounts a ON a.id=m.account_id
JOIN mail_folders f ON f.id=m.folder_id
WHERE m.id=?1 AND m.remote_deleted=0
"#,
            params![id],
            map_message,
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "邮件不存在".to_string())?;
    let (recipients_json, cc_json, sent_at, text_body, html_body): (
        String,
        String,
        Option<String>,
        String,
        String,
    ) = connection
        .query_row(
            "SELECT recipients_json,cc_json,sent_at,text_body,html_body FROM mail_messages WHERE id=?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(MAIL_ATTACHMENTS_LIST_SQL)
        .map_err(|error| error.to_string())?;
    let attachments = statement
        .query_map(params![id], |row| {
            Ok(MailMessageAttachment {
                id: row.get(0)?,
                message_id: row.get(1)?,
                part_id: row.get(2)?,
                display_name: row.get(3)?,
                mime_type: row.get(4)?,
                size_bytes: row.get(5)?,
                relative_path: row.get(6)?,
                downloaded: row.get::<_, i64>(7)? != 0,
                personal_file_id: row.get(8)?,
            })
        })
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    Ok(MailMessageDetail {
        message,
        recipients: serde_json::from_str(&recipients_json).unwrap_or_default(),
        cc: serde_json::from_str(&cc_json).unwrap_or_default(),
        sent_at,
        text_body,
        html_body,
        attachments,
    })
}

#[tauri::command]
pub fn mail_message_get(
    state: State<'_, AppState>,
    id: String,
) -> Result<MailMessageDetail, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    load_mail_message_detail(&connection, &id)
}

#[tauri::command]
pub fn mail_thread_get(state: State<'_, AppState>, id: String) -> Result<MailThreadDetail, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    mail_threads::ensure_thread_keys_repaired(&connection)?;
    let (account_id, message_id, stored_thread_key): (String, String, String) = connection
        .query_row(
            "SELECT account_id,message_id_header,thread_key FROM mail_messages WHERE id=?1 AND remote_deleted=0",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "邮件会话不存在".to_string())?;
    let thread_key = effective_thread_key(&stored_thread_key, &message_id, &id);
    let sql = format!(
        r#"
SELECT m.id,m.message_id_header
FROM mail_messages m
JOIN mail_folders f ON f.id=m.folder_id
WHERE m.account_id=?1 AND m.remote_deleted=0
  AND COALESCE(NULLIF(trim(m.thread_key),''),NULLIF(trim(m.message_id_header),''),'local:'||m.id)=?2
ORDER BY {MAIL_RECEIVED_SORT_SQL} ASC,
         CASE f.special_use WHEN 'inbox' THEN 0 WHEN 'sent' THEN 1 WHEN 'all' THEN 2 ELSE 3 END,
         m.remote_uid ASC,m.id ASC
"#
    );
    let rows = {
        let mut statement = connection
            .prepare(&sql)
            .map_err(|error| error.to_string())?;
        let mapped_rows = statement
            .query_map(params![account_id, thread_key], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| error.to_string())?;
        mapped_rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?
    };
    let requested_canonical = canonical_message_key(&message_id, &id);
    let mut canonical_messages = HashSet::new();
    let mut messages = Vec::new();
    for (row_message_id, message_id_header) in rows {
        let canonical = canonical_message_key(&message_id_header, &row_message_id);
        if canonical == requested_canonical && row_message_id != id {
            continue;
        }
        if !canonical_messages.insert(canonical) {
            continue;
        }
        messages.push(load_mail_message_detail(&connection, &row_message_id)?);
    }
    let unread_count = messages.iter().filter(|item| !item.message.is_read).count() as i64;
    let attachment_count = messages
        .iter()
        .map(|item| item.attachments.len() as i64)
        .sum();
    Ok(MailThreadDetail {
        thread_key,
        message_count: messages.len() as i64,
        unread_count,
        attachment_count,
        messages,
    })
}

#[tauri::command]
pub async fn mail_account_sync(
    state: State<'_, AppState>,
    input: MailSyncInput,
) -> Result<MailSyncResult, String> {
    let root = state.data_root();
    let pool = state.pool();
    let limit = if input.history.unwrap_or(false) {
        setting_i64(&pool, "mail_history_sync_limit", 500).clamp(1, 1000) as usize
    } else {
        setting_i64(&pool, "mail_initial_sync_limit", 100).clamp(1, 1000) as usize
    };
    let history = input.history.unwrap_or(false);
    let account_id = input.account_id;
    let log_account_id = account_id.clone();
    let log_pool = pool.clone();
    let lease = state.task_coordinator().begin(
        input.task_id,
        "邮箱同步",
        format!("mail-account:{account_id}"),
    )?;
    let started = Instant::now();
    let worker = tauri::async_runtime::spawn_blocking(move || {
        mail_sync::sync_account_with_cancel(&root, &pool, &account_id, limit, history, &|| {
            lease.is_cancelled()
        })
    })
    .await
    .map_err(|error| format!("邮箱同步后台任务异常：{error}"))?;

    match worker {
        Ok(result) => {
            diagnostics::record_log(
                &log_pool,
                "info",
                "mail_sync",
                "邮箱同步完成",
                serde_json::json!({
                    "accountId": &result.account_id,
                    "history": history,
                    "folders": result.folders_seen,
                    "messagesAdded": result.messages_added,
                    "messagesUpdated": result.messages_updated,
                    "durationMs": started.elapsed().as_millis(),
                }),
            );
            Ok(MailSyncResult {
                account_id: result.account_id,
                folders_seen: result.folders_seen,
                messages_added: result.messages_added,
                messages_updated: result.messages_updated,
                warning: result.warning,
                completed_at: result.completed_at,
            })
        }
        Err(error) => {
            diagnostics::record_log(
                &log_pool,
                if error == "邮箱同步已取消" {
                    "info"
                } else {
                    "error"
                },
                "mail_sync",
                if error == "邮箱同步已取消" {
                    "邮箱同步已取消"
                } else {
                    "邮箱同步失败"
                },
                serde_json::json!({
                    "accountId": &log_account_id,
                    "history": history,
                    "durationMs": started.elapsed().as_millis(),
                    "error": &error,
                }),
            );
            Err(error)
        }
    }
}

#[tauri::command]
pub async fn mail_sync_all(state: State<'_, AppState>) -> Result<Vec<MailSyncResult>, String> {
    let root = state.data_root();
    let pool = state.pool();
    let limit = setting_i64(&pool, "mail_initial_sync_limit", 100).clamp(1, 1000) as usize;
    let account_ids = enabled_account_ids(&pool)?;
    let coordinator = state.task_coordinator();
    let mut successes = Vec::new();
    let mut errors = Vec::new();

    for account_id in account_ids {
        let lease = match coordinator.begin(None, "邮箱同步", format!("mail-account:{account_id}"))
        {
            Ok(lease) => lease,
            Err(error) => {
                errors.push(format!("{account_id}: {error}"));
                continue;
            }
        };
        let worker_root = root.clone();
        let worker_pool = pool.clone();
        let worker_account_id = account_id.clone();
        let worker = tauri::async_runtime::spawn_blocking(move || {
            mail_sync::sync_account_with_cancel(
                &worker_root,
                &worker_pool,
                &worker_account_id,
                limit,
                false,
                &|| lease.is_cancelled(),
            )
        })
        .await;
        match worker {
            Ok(Ok(item)) => successes.push(MailSyncResult {
                account_id: item.account_id,
                folders_seen: item.folders_seen,
                messages_added: item.messages_added,
                messages_updated: item.messages_updated,
                warning: item.warning,
                completed_at: item.completed_at,
            }),
            Ok(Err(error)) => errors.push(format!("{account_id}: {error}")),
            Err(error) => errors.push(format!("{account_id}: 邮箱同步后台任务异常：{error}")),
        }
    }

    if successes.is_empty() && !errors.is_empty() {
        return Err(errors.join("\n"));
    }
    if !errors.is_empty() {
        diagnostics::record_log(
            &pool,
            "warning",
            "mail_sync",
            "部分邮箱同步未完成",
            serde_json::json!({"errors": errors}),
        );
    }
    Ok(successes)
}

fn enabled_account_ids(pool: &crate::db::DbPool) -> Result<Vec<String>, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            "SELECT id FROM mail_accounts WHERE enabled=1 ORDER BY display_name COLLATE NOCASE,id",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())
}

fn setting_i64(pool: &crate::db::DbPool, key: &str, fallback: i64) -> i64 {
    pool.get()
        .ok()
        .and_then(|connection| {
            connection
                .query_row(
                    "SELECT value FROM app_settings WHERE key=?1",
                    params![key],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .ok()
                .flatten()
        })
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(fallback)
}

fn setting_bool(pool: &crate::db::DbPool, key: &str, fallback: bool) -> bool {
    pool.get()
        .ok()
        .and_then(|connection| {
            connection
                .query_row(
                    "SELECT value FROM app_settings WHERE key=?1",
                    params![key],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .ok()
                .flatten()
        })
        .map(|value| value == "true")
        .unwrap_or(fallback)
}

fn setting_string(pool: &crate::db::DbPool, key: &str, fallback: &str) -> String {
    pool.get()
        .ok()
        .and_then(|connection| {
            connection
                .query_row(
                    "SELECT value FROM app_settings WHERE key=?1",
                    params![key],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .ok()
                .flatten()
        })
        .unwrap_or_else(|| fallback.to_string())
}

fn normalize_notification_clock(value: &str, fallback: &str) -> String {
    let trimmed = value.trim();
    let Some((hour, minute)) = trimmed.split_once(':') else {
        return fallback.to_string();
    };
    let Ok(hour) = hour.parse::<u8>() else {
        return fallback.to_string();
    };
    let Ok(minute) = minute.parse::<u8>() else {
        return fallback.to_string();
    };
    if hour > 23 || minute > 59 {
        return fallback.to_string();
    }
    format!("{hour:02}:{minute:02}")
}

fn notification_disabled_account_ids(pool: &crate::db::DbPool) -> Vec<String> {
    let raw = setting_string(pool, "mail_notification_disabled_accounts", "[]");
    let mut values = serde_json::from_str::<Vec<String>>(&raw).unwrap_or_default();
    values.retain(|value| !value.trim().is_empty());
    values.sort();
    values.dedup();
    values
}

#[tauri::command]
pub fn mail_settings_get(state: State<'_, AppState>) -> MailRuntimeSettings {
    let pool = state.pool();
    MailRuntimeSettings {
        background_sync_enabled: setting_bool(&pool, "mail_background_sync_enabled", true),
        sync_interval_minutes: setting_i64(&pool, "mail_sync_interval_minutes", 15).clamp(1, 1440),
        notify_new_messages: setting_bool(&pool, "mail_notify_new_messages", true),
        notify_inbox_only: setting_bool(&pool, "mail_notify_inbox_only", true),
        notify_unread_only: setting_bool(&pool, "mail_notify_unread_only", true),
        notification_quiet_hours_enabled: setting_bool(
            &pool,
            "mail_notification_quiet_hours_enabled",
            false,
        ),
        notification_quiet_hours_start: normalize_notification_clock(
            &setting_string(&pool, "mail_notification_quiet_hours_start", "22:00"),
            "22:00",
        ),
        notification_quiet_hours_end: normalize_notification_clock(
            &setting_string(&pool, "mail_notification_quiet_hours_end", "08:00"),
            "08:00",
        ),
        notification_disabled_account_ids: notification_disabled_account_ids(&pool),
        allow_remote_images: setting_bool(&pool, "mail_allow_remote_images", true),
        initial_sync_limit: setting_i64(&pool, "mail_initial_sync_limit", 100).clamp(1, 1000),
        history_sync_limit: setting_i64(&pool, "mail_history_sync_limit", 500).clamp(1, 1000),
    }
}

#[tauri::command]
pub fn mail_settings_save(
    state: State<'_, AppState>,
    input: MailRuntimeSettings,
) -> Result<(), String> {
    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    let quiet_start = normalize_notification_clock(&input.notification_quiet_hours_start, "22:00");
    let quiet_end = normalize_notification_clock(&input.notification_quiet_hours_end, "08:00");
    let mut disabled_accounts = input.notification_disabled_account_ids;
    disabled_accounts.retain(|value| !value.trim().is_empty());
    disabled_accounts.sort();
    disabled_accounts.dedup();
    let disabled_accounts_json =
        serde_json::to_string(&disabled_accounts).map_err(|error| error.to_string())?;
    let values = [
        (
            "mail_background_sync_enabled",
            input.background_sync_enabled.to_string(),
        ),
        (
            "mail_sync_interval_minutes",
            input.sync_interval_minutes.clamp(1, 1440).to_string(),
        ),
        (
            "mail_notify_new_messages",
            input.notify_new_messages.to_string(),
        ),
        (
            "mail_notify_inbox_only",
            input.notify_inbox_only.to_string(),
        ),
        (
            "mail_notify_unread_only",
            input.notify_unread_only.to_string(),
        ),
        (
            "mail_notification_quiet_hours_enabled",
            input.notification_quiet_hours_enabled.to_string(),
        ),
        ("mail_notification_quiet_hours_start", quiet_start),
        ("mail_notification_quiet_hours_end", quiet_end),
        (
            "mail_notification_disabled_accounts",
            disabled_accounts_json,
        ),
        ("mail_allow_remote_images", true.to_string()),
        (
            "mail_initial_sync_limit",
            input.initial_sync_limit.clamp(1, 1000).to_string(),
        ),
        (
            "mail_history_sync_limit",
            input.history_sync_limit.clamp(1, 1000).to_string(),
        ),
    ];
    for (key, value) in values {
        transaction
            .execute(
                "INSERT INTO app_settings(key,value,updated_at) VALUES(?1,?2,datetime('now')) ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=datetime('now')",
                params![key, value],
            )
            .map_err(|error| error.to_string())?;
    }
    transaction.commit().map_err(|error| error.to_string())?;
    let connection = pool.get().map_err(|error| error.to_string())?;
    reset_mail_background_sync_schedule(&connection)
}

fn message_remote_context(
    pool: &crate::db::DbPool,
    message_id: &str,
) -> Result<MessageRemoteContext, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    connection
        .query_row(
            r#"
SELECT m.account_id,m.folder_id,f.special_use,a.provider,f.remote_name,m.remote_uid
FROM mail_messages m
JOIN mail_folders f ON f.id=m.folder_id
JOIN mail_accounts a ON a.id=m.account_id
WHERE m.id=?1
"#,
            params![message_id],
            |row| {
                Ok(MessageRemoteContext {
                    account_id: row.get(0)?,
                    folder_id: row.get(1)?,
                    folder_special_use: row.get(2)?,
                    provider: row.get(3)?,
                    remote_name: row.get(4)?,
                    remote_uid: row.get(5)?,
                })
            },
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "邮件不存在".to_string())
}

fn mail_destination_folder(
    pool: &crate::db::DbPool,
    context: &MessageRemoteContext,
    destination: &str,
) -> Result<(String, String), String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    let special_uses: &[&str] = match destination {
        "archive" => &["archive", "all"],
        "trash" => &["trash"],
        "inbox" => &["inbox"],
        _ => return Err("不支持的邮件移动目标".into()),
    };
    for special_use in special_uses {
        let target = connection
            .query_row(
                r#"
SELECT id,remote_name
FROM mail_folders
WHERE account_id=?1 AND special_use=?2 AND selectable=1 AND id<>?3
ORDER BY message_count DESC,display_name COLLATE NOCASE
LIMIT 1
"#,
                params![&context.account_id, *special_use, &context.folder_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        if let Some(target) = target {
            return Ok(target);
        }
    }
    if destination == "archive" {
        let target = connection
            .query_row(
                r#"
SELECT id,remote_name
FROM mail_folders
WHERE account_id=?1 AND selectable=1 AND id<>?2
  AND (lower(remote_name) LIKE '%archive%' OR lower(display_name) LIKE '%archive%' OR display_name LIKE '%归档%')
ORDER BY message_count DESC,display_name COLLATE NOCASE
LIMIT 1
"#,
                params![&context.account_id, &context.folder_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        if let Some(target) = target {
            return Ok(target);
        }
    }
    if destination == "trash" {
        let target = connection
            .query_row(
                r#"
SELECT id,remote_name
FROM mail_folders
WHERE account_id=?1 AND selectable=1 AND id<>?2
  AND (
    lower(remote_name) LIKE '%trash%'
    OR lower(display_name) LIKE '%trash%'
    OR lower(remote_name) LIKE '%deleted%'
    OR lower(display_name) LIKE '%deleted%'
    OR display_name LIKE '%已删除%'
    OR display_name LIKE '%垃圾箱%'
    OR display_name LIKE '%回收站%'
    OR remote_name LIKE '%已删除%'
    OR remote_name LIKE '%垃圾箱%'
    OR remote_name LIKE '%回收站%'
  )
ORDER BY message_count DESC,display_name COLLATE NOCASE
LIMIT 1
"#,
                params![&context.account_id, &context.folder_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        if let Some(target) = target {
            return Ok(target);
        }
    }
    Err(match destination {
        "archive" => "服务器没有可用的归档/所有邮件文件夹".into(),
        "trash" => "服务器没有可用的废纸篓文件夹".into(),
        "inbox" => "服务器没有可用的收件箱".into(),
        _ => "没有找到目标文件夹".into(),
    })
}

#[tauri::command]
pub fn mail_message_move(
    state: State<'_, AppState>,
    input: MailMessageMoveInput,
) -> Result<(), String> {
    let pool = state.pool();
    let context = message_remote_context(&pool, &input.id)?;
    let destination = input.destination.trim().to_lowercase();
    let (target_folder_id, target_remote_name) =
        mail_destination_folder(&pool, &context, &destination)?;
    let gmail_archive = destination == "archive"
        && context.provider == "gmail"
        && context.folder_special_use == "inbox";
    let action_type = if gmail_archive {
        "gmail_archive"
    } else {
        "move"
    };
    let local_target_folder_id = if gmail_archive {
        None
    } else {
        Some(target_folder_id)
    };
    mail_action_worker::enqueue_structural_action(
        pool,
        mail_action_worker::StructuralActionRequest {
            account_id: context.account_id,
            message_id: input.id,
            action_type: action_type.into(),
            source_folder_id: context.folder_id,
            source_folder_remote: context.remote_name,
            source_uid: context.remote_uid,
            destination_special_use: destination,
            destination_folder_id: local_target_folder_id,
            destination_remote_name: target_remote_name,
        },
    )?;
    Ok(())
}

#[tauri::command]
pub fn mail_message_delete_permanently(
    state: State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    let pool = state.pool();
    let context = message_remote_context(&pool, &id)?;
    if context.folder_special_use != "trash" {
        return Err("仅废纸篓中的邮件可以永久删除".into());
    }
    mail_action_worker::enqueue_structural_action(
        pool,
        mail_action_worker::StructuralActionRequest {
            account_id: context.account_id,
            message_id: id,
            action_type: "delete".into(),
            source_folder_id: context.folder_id,
            source_folder_remote: context.remote_name,
            source_uid: context.remote_uid,
            destination_special_use: "delete".into(),
            destination_folder_id: None,
            destination_remote_name: String::new(),
        },
    )?;
    Ok(())
}

fn set_message_flag(
    state: &AppState,
    input: MailMessageFlagInput,
    column: &str,
    pending_column: &str,
) -> Result<bool, String> {
    let pool = state.pool();
    let desired = i64::from(input.value);
    {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let sql = format!(
            "UPDATE mail_messages SET {column}=?2,{pending_column}=?2,updated_at=datetime('now') WHERE id=?1"
        );
        let changed = connection
            .execute(&sql, params![&input.id, desired])
            .map_err(|error| error.to_string())?;
        if changed != 1 {
            return Err("邮件不存在".into());
        }
    }

    // The UI should not wait for a fresh PowerShell process + IMAP connection.
    // Persist the latest desired state first, then let the account-scoped worker
    // debounce and batch all pending flag changes in the background.
    let account_id = match message_remote_context(&pool, &input.id) {
        Ok(context) => context.account_id,
        Err(_) => return Ok(false),
    };
    mail_action_worker::enqueue_flag_flush(pool, account_id)?;
    Ok(true)
}

#[tauri::command]
pub fn mail_message_set_read(
    state: State<'_, AppState>,
    input: MailMessageFlagInput,
) -> Result<bool, String> {
    set_message_flag(&state, input, "is_read", "pending_read_state")
}

#[tauri::command]
pub fn mail_message_set_starred(
    state: State<'_, AppState>,
    input: MailMessageFlagInput,
) -> Result<bool, String> {
    set_message_flag(&state, input, "is_starred", "pending_starred_state")
}

#[tauri::command]
pub async fn mail_attachment_download(
    state: State<'_, AppState>,
    id: String,
) -> Result<String, String> {
    let root = state.data_root();
    let pool = state.pool();
    tauri::async_runtime::spawn_blocking(move || mail_sync::extract_attachment(&root, &pool, &id))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn mail_attachment_save_to_personal_files(
    state: State<'_, AppState>,
    id: String,
    folder_id: Option<String>,
) -> Result<MailAttachmentPersonalFileSaveResult, String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = state.operation_guard();
        let root = state.data_root();
        let pool = state.pool();

        let existing_personal_file_id = {
            let connection = pool.get().map_err(|error| error.to_string())?;
            connection
                .query_row(
                    "SELECT personal_file_id FROM mail_message_attachments WHERE id=?1",
                    params![&id],
                    |row| row.get::<_, Option<String>>(0),
                )
                .optional()
                .map_err(|error| error.to_string())?
                .ok_or_else(|| "邮件附件不存在".to_string())?
        };

        if let Some(personal_file_id) = existing_personal_file_id {
            return Ok(MailAttachmentPersonalFileSaveResult {
                attachment_id: id,
                personal_file_id,
                already_saved: true,
            });
        }

        let extracted_path = mail_sync::extract_attachment(&root, &pool, &id)?;
        let imported = personal_files::import_mail_attachment_into_personal_files(
            &state,
            folder_id,
            extracted_path.into(),
        )?;

        let connection = pool.get().map_err(|error| error.to_string())?;
        let updated = connection
            .execute(
                "UPDATE mail_message_attachments
                 SET personal_file_id=?2,updated_at=datetime('now')
                 WHERE id=?1 AND personal_file_id IS NULL",
                params![&id, &imported.id],
            )
            .map_err(|error| format!("保存邮件附件与个人文件关联失败：{error}"))?;
        if updated != 1 {
            return Err("邮件附件状态已发生变化，请重新打开邮件后再试".into());
        }

        Ok(MailAttachmentPersonalFileSaveResult {
            attachment_id: id,
            personal_file_id: imported.id,
            already_saved: false,
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

// 与前端 src/lib/riskyAttachments.ts 的列表保持一致：这类附件被 ShellExecute
// 打开时会直接执行，且下载下来的文件没有 Mark-of-the-Web，属最高风险类别。
const RISKY_ATTACHMENT_EXTENSIONS: [&str; 12] = [
    "bat", "cmd", "com", "exe", "hta", "js", "jse", "lnk", "msi", "ps1", "scr", "vbs",
];

fn risky_attachment_extension(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|value| value.to_str())
        .map(|value| value.to_ascii_lowercase())
        .filter(|value| RISKY_ATTACHMENT_EXTENSIONS.contains(&value.as_str()))
}

#[tauri::command]
pub async fn mail_attachment_open(
    state: State<'_, AppState>,
    id: String,
    allow_risky: Option<bool>,
) -> Result<(), String> {
    let path = mail_attachment_download(state, id).await?;
    if !allow_risky.unwrap_or(false) {
        if let Some(extension) = risky_attachment_extension(Path::new(&path)) {
            return Err(format!(
                "该附件是 .{extension} 可执行文件，可能危害你的电脑，已阻止直接打开。如确需使用，请先另存到本地并用杀毒软件检查。"
            ));
        }
    }
    open::that(path).map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn mail_attachment_reveal(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let path = mail_attachment_download(state, id).await?;
    files::reveal_existing_path(Path::new(&path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> MailAccountConnectionInput {
        MailAccountConnectionInput {
            account_id: None,
            display_name: "实验室邮箱".into(),
            email: "research@example.com".into(),
            provider: "custom".into(),
            auth_type: "password".into(),
            imap_host: "imap.example.com".into(),
            imap_port: 993,
            security: "tls".into(),
            username: "research@example.com".into(),
            smtp_host: "smtp.example.com".into(),
            smtp_port: 465,
            smtp_security: "tls".into(),
            smtp_username: "research@example.com".into(),
            password: Some("secret".into()),
            oauth_client_id: None,
            oauth_tenant: None,
        }
    }

    #[test]
    fn validates_encrypted_imap_account() {
        let normalized = normalize_account(&input()).expect("valid account");
        assert_eq!(normalized.imap_host, "imap.example.com");
        assert_eq!(normalized.imap_port, 993);
    }

    #[test]
    fn known_providers_use_full_email_as_login_username() {
        let mut qq = input();
        qq.provider = "qq".into();
        qq.email = "1637478052@qq.com".into();
        qq.username = "1".into();
        let normalized = normalize_account(&qq).expect("valid QQ account");
        assert_eq!(normalized.username, "1637478052@qq.com");
    }

    #[test]
    fn oauth_requires_provider_and_client_id() {
        let mut oauth_input = input();
        oauth_input.provider = "gmail".into();
        oauth_input.auth_type = "oauth2".into();
        assert!(normalize_account(&oauth_input).is_err());
        oauth_input.oauth_client_id = Some("client-id".into());
        assert!(normalize_account(&oauth_input).is_ok());
    }

    #[test]
    fn parses_advanced_mail_search_operators_and_quoted_values() {
        let parsed = parse_mail_search(
            r#"machine learning from:"Alice Smith" to:lab@example.com subject:"grant proposal" attachment:.pdf has:attachment is:unread is:starred after:2026-08-01 before:2026-08-23"#,
        );
        assert_eq!(parsed.text_terms, vec!["machine", "learning"]);
        assert_eq!(parsed.from_terms, vec!["Alice Smith"]);
        assert_eq!(parsed.to_terms, vec!["lab@example.com"]);
        assert_eq!(parsed.subject_terms, vec!["grant proposal"]);
        assert_eq!(parsed.attachment_terms, vec![".pdf"]);
        assert_eq!(parsed.has_attachment, Some(true));
        assert_eq!(parsed.is_read, Some(false));
        assert_eq!(parsed.is_starred, Some(true));
        assert_eq!(parsed.after.as_deref(), Some("2026-08-01"));
        assert_eq!(parsed.before.as_deref(), Some("2026-08-23"));
        let message_query = mail_search_without_thread_state(
            r#"subject:"grant proposal" is:unread is:starred has:attachment"#,
        );
        assert!(message_query.contains("subject:grant proposal"));
        assert!(message_query.contains("has:attachment"));
        assert!(!message_query.contains("is:unread"));
        assert!(!message_query.contains("is:starred"));
    }

    #[test]
    fn advanced_mail_filter_uses_fts_attachment_and_date_predicates() {
        let (sql, params) = mail_message_filter(
            "",
            "",
            "",
            "quantum attachment:paper.pdf has:attachment after:2026-08-01",
            false,
            false,
        );
        assert!(sql.contains("mail_message_search MATCH"));
        assert!(sql.contains("named_attachment.display_name"));
        assert!(sql.contains("has_attachment"));
        assert!(sql.contains("date("));
        assert!(params.contains(&Value::Text("\"quantum\"".into())));
        assert!(params.contains(&Value::Text("paper.pdf".into())));
        assert!(params.contains(&Value::Text("2026-08-01".into())));
    }

    #[test]
    fn unified_mail_views_filter_by_folder_special_use() {
        let (inbox_sql, inbox_params) = mail_message_filter("", "", "inbox", "", false, false);
        assert!(inbox_sql.contains("mail_folders WHERE special_use=?"));
        assert!(inbox_sql.contains("mail_action_queue"));
        assert_eq!(inbox_params, vec![Value::Text("inbox".into())]);

        let (trash_sql, trash_params) = mail_message_filter("", "", "trash", "", false, false);
        assert!(trash_sql.contains("special_use='trash'"));
        assert!(trash_sql.contains("deleted"));
        assert!(trash_sql.contains("垃圾箱"));
        assert!(trash_params.is_empty());
    }

    #[test]
    fn thread_aggregation_merges_duplicate_folder_copies_before_filtering() {
        let mut thread = MailThreadAccumulator {
            summary: MailThreadSummary {
                id: "copy-read".into(),
                account_id: "gmail".into(),
                account_name: "Gmail".into(),
                folder_name: "All Mail".into(),
                thread_key: "thread-1".into(),
                subject: "Subject".into(),
                sender_name: "Sender".into(),
                sender_email: "sender@example.com".into(),
                received_at: None,
                is_read: true,
                is_starred: false,
                has_attachments: false,
                preview: String::new(),
                message_count: 0,
                unread_count: 0,
                attachment_count: 0,
            },
            canonical_messages: HashMap::new(),
        };

        thread.merge_canonical_message("message-1".into(), true, false, false, 0);
        thread.merge_canonical_message("message-1".into(), false, true, true, 2);

        assert_eq!(thread.summary.message_count, 1);
        assert_eq!(thread.summary.unread_count, 1);
        assert!(thread.summary.is_starred);
        assert!(thread.summary.has_attachments);
        assert_eq!(thread.summary.attachment_count, 2);
    }

    #[test]
    fn unread_thread_statistics_are_deduplicated_and_inbox_scoped() {
        let connection = rusqlite::Connection::open_in_memory().expect("open memory database");
        connection
            .execute_batch(
                r#"
CREATE TABLE mail_folders(
    id TEXT PRIMARY KEY,
    special_use TEXT NOT NULL
);
CREATE TABLE mail_messages(
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL,
    folder_id TEXT NOT NULL,
    message_id_header TEXT NOT NULL DEFAULT '',
    thread_key TEXT NOT NULL DEFAULT '',
    remote_deleted INTEGER NOT NULL DEFAULT 0,
    is_read INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE mail_action_queue(
    message_id TEXT NOT NULL,
    status TEXT NOT NULL
);
INSERT INTO mail_folders VALUES('inbox','inbox');
INSERT INTO mail_folders VALUES('all','all');
INSERT INTO mail_folders VALUES('trash','trash');
INSERT INTO mail_messages VALUES('copy-inbox','gmail','inbox','same@example.com','thread-a',0,0);
INSERT INTO mail_messages VALUES('copy-all','gmail','all','same@example.com','thread-a',0,1);
INSERT INTO mail_messages VALUES('trash-unread','gmail','trash','trash@example.com','thread-b',0,0);
"#,
            )
            .expect("create mail statistics fixture");

        assert_eq!(unread_thread_count(&connection, true).unwrap(), 1);
        assert_eq!(unread_thread_count(&connection, false).unwrap(), 2);

        connection
            .execute(
                "INSERT INTO mail_action_queue(message_id,status) VALUES('copy-inbox','pending')",
                [],
            )
            .expect("queue inbox move");
        assert_eq!(unread_thread_count(&connection, true).unwrap(), 0);
        assert_eq!(unread_thread_count(&connection, false).unwrap(), 1);
    }

    #[test]
    fn unified_inbox_orders_imap_internal_dates_across_accounts() {
        let connection = rusqlite::Connection::open_in_memory().expect("open memory database");
        connection
            .execute_batch(
                "CREATE TABLE mail_messages(
                    id TEXT PRIMARY KEY,
                    account_id TEXT NOT NULL,
                    received_at TEXT,
                    created_at TEXT NOT NULL,
                    remote_uid INTEGER NOT NULL
                );",
            )
            .expect("create table");
        connection
            .execute(
                "INSERT INTO mail_messages VALUES('qq-old','qq','18-Aug-2026 14:13:00 +0800','2026-08-20 00:00:00',900)",
                [],
            )
            .expect("insert qq message");
        connection
            .execute(
                "INSERT INTO mail_messages VALUES('gmail-new','gmail','19-Aug-2026 09:43:00 +0800','2026-08-20 00:00:00',3)",
                [],
            )
            .expect("insert gmail message");
        connection
            .execute(
                "INSERT INTO mail_messages VALUES('mail163-mid','163','18-Aug-2026 20:00:00 +0800','2026-08-20 00:00:00',1)",
                [],
            )
            .expect("insert 163 message");

        let sql = format!(
            "SELECT id FROM mail_messages m ORDER BY {MAIL_RECEIVED_SORT_SQL} DESC,m.remote_uid DESC,m.id DESC"
        );
        let mut statement = connection.prepare(&sql).expect("prepare sort query");
        let ids = statement
            .query_map([], |row| row.get::<_, String>(0))
            .expect("query sorted messages")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect sorted messages");
        assert_eq!(ids, vec!["gmail-new", "mail163-mid", "qq-old"]);
    }
    #[test]
    fn notification_clock_normalizes_and_falls_back() {
        assert_eq!(normalize_notification_clock("7:05", "22:00"), "07:05");
        assert_eq!(normalize_notification_clock("23:59", "22:00"), "23:59");
        assert_eq!(normalize_notification_clock("24:00", "22:00"), "22:00");
        assert_eq!(normalize_notification_clock("invalid", "08:00"), "08:00");
    }
}
