use crate::{
    models::{
        MailComposeAttachment, MailComposeCreateInput, MailComposeDraft, MailComposeSaveInput,
        MailComposeSignature, MailContactSuggestion, MailSendResult,
    },
    services::{credential_store, oauth, smtp_send, storage, timezone},
    state::AppState,
};
use rusqlite::{params, OptionalExtension, Row};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};
use tauri::State;
use uuid::Uuid;

#[derive(Debug, Clone)]
struct ComposeAccountRuntime {
    id: String,
    email: String,
    provider: String,
    auth_type: String,
    imap_host: String,
    imap_port: u16,
    imap_security: String,
    imap_username: String,
    smtp_host: String,
    smtp_port: u16,
    smtp_security: String,
    smtp_username: String,
    credential_target: String,
    enabled: bool,
}

#[derive(Debug, Clone)]
struct SourceMessage {
    account_id: String,
    thread_key: String,
    message_id_header: String,
    subject: String,
    sender_name: String,
    sender_email: String,
    recipients: Vec<String>,
    cc: Vec<String>,
    received_at: Option<String>,
    text_body: String,
}

fn parse_json_list(value: String) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(&value).unwrap_or_default()
}

fn signature_setting_key(account_id: &str) -> String {
    format!("mail_signature:{}", account_id)
}

fn default_signature(account_id: &str) -> MailComposeSignature {
    MailComposeSignature {
        account_id: account_id.to_string(),
        body_text: String::new(),
        body_html: String::new(),
        include_new: true,
        include_reply: true,
        include_forward: true,
    }
}

fn load_signature(
    connection: &rusqlite::Connection,
    account_id: &str,
) -> Result<MailComposeSignature, String> {
    let value = connection
        .query_row(
            "SELECT value FROM app_settings WHERE key=?1",
            params![signature_setting_key(account_id)],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let Some(value) = value else {
        return Ok(default_signature(account_id));
    };
    let mut signature = serde_json::from_str::<MailComposeSignature>(&value)
        .unwrap_or_else(|_| default_signature(account_id));
    signature.account_id = account_id.to_string();
    Ok(signature)
}

fn signature_enabled_for_mode(signature: &MailComposeSignature, mode: &str) -> bool {
    match mode {
        "new" => signature.include_new,
        "reply" | "reply_all" => signature.include_reply,
        "forward" => signature.include_forward,
        _ => false,
    }
}

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\"', "&quot;")
        .replace('\'', "&#39;")
}

fn plain_text_html(value: &str) -> String {
    escape_html(value)
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "<br>")
}

fn append_signature(
    body_text: String,
    body_html: String,
    signature: &MailComposeSignature,
    mode: &str,
) -> (String, String) {
    if !signature_enabled_for_mode(signature, mode)
        || (signature.body_text.trim().is_empty() && signature.body_html.trim().is_empty())
    {
        return (body_text, body_html);
    }
    let signature_text = signature.body_text.trim().to_string();
    let signature_html = if signature.body_html.trim().is_empty() {
        plain_text_html(&signature_text)
    } else {
        signature.body_html.trim().to_string()
    };
    if body_text.trim().is_empty() {
        return (signature_text, signature_html);
    }
    let text = if signature_text.is_empty() {
        body_text.clone()
    } else {
        format!("{signature_text}\n\n{body_text}")
    };
    let html = if signature_html.is_empty() {
        body_html
    } else {
        let quoted_html = if body_html.trim().is_empty() {
            plain_text_html(&body_text)
        } else {
            body_html
        };
        format!("{signature_html}<br><br>{quoted_html}")
    };
    (text, html)
}

fn map_attachment(row: &Row<'_>) -> rusqlite::Result<MailComposeAttachment> {
    Ok(MailComposeAttachment {
        id: row.get(0)?,
        draft_id: row.get(1)?,
        display_name: row.get(2)?,
        mime_type: row.get(3)?,
        size_bytes: row.get(4)?,
        relative_path: row.get(5)?,
    })
}

fn draft_attachments(
    connection: &rusqlite::Connection,
    draft_id: &str,
) -> Result<Vec<MailComposeAttachment>, String> {
    let mut statement = connection
        .prepare(
            r#"
SELECT id,draft_id,display_name,mime_type,size_bytes,relative_path
FROM mail_compose_attachments
WHERE draft_id=?1
ORDER BY created_at,id
"#,
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map(params![draft_id], map_attachment)
        .map_err(|error| error.to_string())?;
    let values = rows
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    drop(statement);
    Ok(values)
}

fn load_draft(connection: &rusqlite::Connection, id: &str) -> Result<MailComposeDraft, String> {
    let mut draft = connection
        .query_row(
            r#"
SELECT d.id,d.account_id,a.display_name,a.email,d.mode,d.source_message_id,d.thread_key,
       d.to_json,d.cc_json,d.bcc_json,d.subject,d.body_text,d.body_html,d.send_state,d.last_error,
       (SELECT COUNT(*) FROM mail_compose_attachments ca WHERE ca.draft_id=d.id),
       d.created_at,d.updated_at
FROM mail_compose_drafts d
JOIN mail_accounts a ON a.id=d.account_id
WHERE d.id=?1
"#,
            params![id],
            |row| {
                Ok(MailComposeDraft {
                    id: row.get(0)?,
                    account_id: row.get(1)?,
                    account_name: row.get(2)?,
                    account_email: row.get(3)?,
                    mode: row.get(4)?,
                    source_message_id: row.get(5)?,
                    thread_key: row.get(6)?,
                    to: parse_json_list(row.get(7)?),
                    cc: parse_json_list(row.get(8)?),
                    bcc: parse_json_list(row.get(9)?),
                    subject: row.get(10)?,
                    body_text: row.get(11)?,
                    body_html: row.get(12)?,
                    send_state: row.get(13)?,
                    last_error: row.get(14)?,
                    attachment_count: row.get(15)?,
                    created_at: row.get(16)?,
                    updated_at: row.get(17)?,
                    attachments: Vec::new(),
                })
            },
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "邮件草稿不存在".to_string())?;
    draft.attachments = draft_attachments(connection, id)?;
    Ok(draft)
}

fn account_runtime(
    connection: &rusqlite::Connection,
    account_id: &str,
) -> Result<ComposeAccountRuntime, String> {
    connection
        .query_row(
            r#"
SELECT id,display_name,email,provider,auth_type,imap_host,imap_port,security,username,
       smtp_host,smtp_port,smtp_security,smtp_username,credential_target,enabled
FROM mail_accounts WHERE id=?1
"#,
            params![account_id],
            |row| {
                Ok(ComposeAccountRuntime {
                    id: row.get(0)?,
                    email: row.get(2)?,
                    provider: row.get(3)?,
                    auth_type: row.get(4)?,
                    imap_host: row.get(5)?,
                    imap_port: row.get::<_, i64>(6)? as u16,
                    imap_security: row.get(7)?,
                    imap_username: row.get(8)?,
                    smtp_host: row.get(9)?,
                    smtp_port: row.get::<_, i64>(10)? as u16,
                    smtp_security: row.get(11)?,
                    smtp_username: row.get(12)?,
                    credential_target: row.get(13)?,
                    enabled: row.get::<_, i64>(14)? != 0,
                })
            },
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "发件邮箱账号不存在".to_string())
}

fn source_message(
    connection: &rusqlite::Connection,
    message_id: &str,
) -> Result<SourceMessage, String> {
    connection
        .query_row(
            r#"
SELECT account_id,thread_key,message_id_header,subject,sender_name,sender_email,
       recipients_json,cc_json,received_at,text_body
FROM mail_messages
WHERE id=?1 AND remote_deleted=0
"#,
            params![message_id],
            |row| {
                Ok(SourceMessage {
                    account_id: row.get(0)?,
                    thread_key: row.get(1)?,
                    message_id_header: row.get(2)?,
                    subject: row.get(3)?,
                    sender_name: row.get(4)?,
                    sender_email: row.get(5)?,
                    recipients: parse_json_list(row.get(6)?),
                    cc: parse_json_list(row.get(7)?),
                    received_at: row.get(8)?,
                    text_body: row.get(9)?,
                })
            },
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "原始邮件不存在".to_string())
}

fn address_only(value: &str) -> String {
    let trimmed = value.trim();
    if let (Some(start), Some(end)) = (trimmed.rfind('<'), trimmed.rfind('>')) {
        if start < end {
            return trimmed[start + 1..end].trim().to_string();
        }
    }
    trimmed.trim_matches(['<', '>']).trim().to_string()
}

fn normalize_address(value: &str) -> Result<String, String> {
    let address = address_only(value);
    let valid = address.len() <= 254
        && !address.contains(['\r', '\n'])
        && !address.chars().any(char::is_whitespace)
        && address.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty()
                && !domain.is_empty()
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
        });
    if valid {
        Ok(address)
    } else {
        Err(format!("邮箱地址格式无效：{value}"))
    }
}

fn normalize_addresses(values: &[String]) -> Result<Vec<String>, String> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for value in values {
        for part in value.split([',', ';', '，', '；']) {
            if part.trim().is_empty() {
                continue;
            }
            let address = normalize_address(part)?;
            let key = address.to_ascii_lowercase();
            if seen.insert(key) {
                result.push(address);
            }
        }
    }
    Ok(result)
}

type RecipientGroups = (Vec<String>, Vec<String>, Vec<String>);

fn normalize_recipient_groups(
    to_values: &[String],
    cc_values: &[String],
    bcc_values: &[String],
) -> Result<RecipientGroups, String> {
    let mut seen = HashSet::new();
    let mut normalize_group = |values: &[String]| -> Result<Vec<String>, String> {
        Ok(normalize_addresses(values)?
            .into_iter()
            .filter(|value| seen.insert(value.to_ascii_lowercase()))
            .collect())
    };
    let to = normalize_group(to_values)?;
    let cc = normalize_group(cc_values)?;
    let bcc = normalize_group(bcc_values)?;
    Ok((to, cc, bcc))
}

fn unique_without_own(values: Vec<String>, own: &str) -> Vec<String> {
    let own = own.to_ascii_lowercase();
    let mut seen = HashSet::new();
    values
        .into_iter()
        .filter_map(|value| normalize_address(&value).ok())
        .filter(|value| value.to_ascii_lowercase() != own)
        .filter(|value| seen.insert(value.to_ascii_lowercase()))
        .collect()
}

fn reply_subject(subject: &str) -> String {
    let subject = subject.trim();
    if subject.to_ascii_lowercase().starts_with("re:") {
        subject.to_string()
    } else if subject.is_empty() {
        "Re: (无主题)".into()
    } else {
        format!("Re: {subject}")
    }
}

fn forward_subject(subject: &str) -> String {
    let subject = subject.trim();
    let lower = subject.to_ascii_lowercase();
    if lower.starts_with("fwd:") || lower.starts_with("fw:") {
        subject.to_string()
    } else if subject.is_empty() {
        "Fwd: (无主题)".into()
    } else {
        format!("Fwd: {subject}")
    }
}

fn quoted_body(source: &SourceMessage, forward: bool) -> String {
    let sender = if source.sender_name.trim().is_empty() {
        source.sender_email.clone()
    } else {
        format!(
            "{} <{}>",
            source.sender_name.trim(),
            source.sender_email.trim()
        )
    };
    let mut header = String::new();
    if forward {
        header.push_str("\n\n---------- 转发邮件 ----------\n");
        header.push_str(&format!("发件人：{sender}\n"));
        if let Some(value) = source.received_at.as_deref() {
            header.push_str(&format!("日期：{value}\n"));
        }
        header.push_str(&format!("主题：{}\n", source.subject));
        if !source.recipients.is_empty() {
            header.push_str(&format!("收件人：{}\n", source.recipients.join(", ")));
        }
        if !source.cc.is_empty() {
            header.push_str(&format!("抄送：{}\n", source.cc.join(", ")));
        }
        header.push('\n');
    } else {
        header.push_str("\n\n---------- 原始邮件 ----------\n");
        header.push_str(&format!("发件人：{sender}\n"));
        if let Some(value) = source.received_at.as_deref() {
            header.push_str(&format!("日期：{value}\n"));
        }
        header.push('\n');
    }
    header.push_str(source.text_body.trim());
    header
}

fn mime_type(path: &Path) -> String {
    match path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "txt" | "md" | "csv" => "text/plain",
        "html" | "htm" => "text/html",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
    .to_string()
}

fn safe_extension(path: &Path) -> String {
    path.extension()
        .and_then(|value| value.to_str())
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 12
                && value
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric())
        })
        .map(|value| format!(".{value}"))
        .unwrap_or_default()
}

#[tauri::command]
pub fn mail_compose_signature_get(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<MailComposeSignature, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    account_runtime(&connection, &account_id)?;
    load_signature(&connection, &account_id)
}

#[tauri::command]
pub fn mail_compose_signature_save(
    state: State<'_, AppState>,
    signature: MailComposeSignature,
) -> Result<MailComposeSignature, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    account_runtime(&connection, &signature.account_id)?;
    if signature.body_text.len() > 20_000 || signature.body_html.len() > 80_000 {
        return Err("邮件签名内容过长".into());
    }
    let value = serde_json::to_string(&signature).map_err(|error| error.to_string())?;
    connection
        .execute(
            "INSERT INTO app_settings(key,value,updated_at) VALUES(?1,?2,datetime('now')) \
             ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=datetime('now')",
            params![signature_setting_key(&signature.account_id), value],
        )
        .map_err(|error| error.to_string())?;
    Ok(signature)
}

#[derive(Default)]
struct ContactAccumulator {
    name: String,
    frequency: i64,
    last_seen_at: String,
}

fn record_contact(
    contacts: &mut HashMap<String, ContactAccumulator>,
    name: &str,
    raw_email: &str,
    seen_at: &str,
) {
    let Ok(email) = normalize_address(raw_email) else {
        return;
    };
    let key = email.to_ascii_lowercase();
    let entry = contacts.entry(key).or_default();
    entry.frequency += 1;
    if entry.name.is_empty() && !name.trim().is_empty() {
        entry.name = name.trim().to_string();
    }
    if seen_at > entry.last_seen_at.as_str() {
        entry.last_seen_at = seen_at.to_string();
    }
}

#[tauri::command]
pub fn mail_contact_suggestions(
    state: State<'_, AppState>,
    query: String,
    limit: Option<i64>,
) -> Result<Vec<MailContactSuggestion>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            r#"
SELECT sender_name,sender_email,recipients_json,cc_json,
       COALESCE(received_at,sent_at,updated_at,'')
FROM mail_messages
WHERE remote_deleted=0
ORDER BY COALESCE(received_at,sent_at,updated_at) DESC,id DESC
LIMIT 2000
"#,
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .map_err(|error| error.to_string())?;
    let mut contacts = HashMap::<String, ContactAccumulator>::new();
    for row in rows {
        let (sender_name, sender_email, recipients_json, cc_json, seen_at) =
            row.map_err(|error| error.to_string())?;
        record_contact(&mut contacts, &sender_name, &sender_email, &seen_at);
        for address in parse_json_list(recipients_json) {
            record_contact(&mut contacts, "", &address, &seen_at);
        }
        for address in parse_json_list(cc_json) {
            record_contact(&mut contacts, "", &address, &seen_at);
        }
    }
    drop(statement);

    let needle = query.trim().to_ascii_lowercase();
    let mut values = contacts
        .into_iter()
        .filter(|(email, item)| {
            needle.is_empty()
                || email.contains(&needle)
                || item.name.to_ascii_lowercase().contains(&needle)
        })
        .map(|(email, item)| MailContactSuggestion {
            name: item.name,
            email,
            frequency: item.frequency,
            last_seen_at: item.last_seen_at,
        })
        .collect::<Vec<_>>();
    values.sort_by(|left, right| {
        right
            .frequency
            .cmp(&left.frequency)
            .then_with(|| right.last_seen_at.cmp(&left.last_seen_at))
            .then_with(|| left.email.cmp(&right.email))
    });
    values.truncate(limit.unwrap_or(8).clamp(1, 20) as usize);
    Ok(values)
}

#[tauri::command]
pub fn mail_compose_drafts_list(
    state: State<'_, AppState>,
    account_id: Option<String>,
) -> Result<Vec<MailComposeDraft>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    connection
        .execute(
            r#"
UPDATE mail_compose_drafts SET
  send_state='failed',
  last_error='上次发送未正常完成，请确认服务器已发送邮件后再决定是否重试',
  updated_at=datetime('now')
WHERE send_state='sending' AND updated_at < datetime('now','-5 minutes')
"#,
            [],
        )
        .map_err(|error| error.to_string())?;
    let ids = if let Some(account_id) = account_id
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        let mut statement = connection
            .prepare(
                r#"
SELECT id FROM mail_compose_drafts
WHERE account_id=?1 AND send_state<>'sent'
ORDER BY updated_at DESC,id
"#,
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map(params![account_id], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?;
        let values = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        drop(statement);
        values
    } else {
        let mut statement = connection
            .prepare(
                r#"
SELECT id FROM mail_compose_drafts
WHERE send_state<>'sent'
ORDER BY updated_at DESC,id
"#,
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?;
        let values = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        drop(statement);
        values
    };
    ids.iter().map(|id| load_draft(&connection, id)).collect()
}

#[tauri::command]
pub fn mail_compose_draft_get(
    state: State<'_, AppState>,
    id: String,
) -> Result<MailComposeDraft, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    load_draft(&connection, &id)
}

#[tauri::command]
pub fn mail_compose_draft_create(
    state: State<'_, AppState>,
    input: MailComposeCreateInput,
) -> Result<MailComposeDraft, String> {
    let _operation = state.operation_guard();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mode = match input.mode.as_str() {
        "new" | "reply" | "reply_all" | "forward" => input.mode.as_str(),
        _ => return Err("邮件撰写模式无效".into()),
    };

    let mut source_id = None;
    let mut thread_key = String::new();
    let mut to = Vec::new();
    let mut cc = Vec::new();
    let mut subject = String::new();
    let mut body_text = String::new();
    let mut body_html = String::new();
    let account_id = if mode == "new" {
        input
            .account_id
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| "请选择发件邮箱".to_string())?
            .to_string()
    } else {
        let requested_source = input
            .source_message_id
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| "回复或转发需要原始邮件".to_string())?;
        let source = source_message(&connection, requested_source)?;
        let account = account_runtime(&connection, &source.account_id)?;
        source_id = Some(requested_source.to_string());
        thread_key = source.thread_key.clone();
        if mode == "reply" {
            to = unique_without_own(vec![source.sender_email.clone()], &account.email);
            subject = reply_subject(&source.subject);
            body_text = quoted_body(&source, false);
        } else if mode == "reply_all" {
            let mut recipients = vec![source.sender_email.clone()];
            recipients.extend(source.recipients.clone());
            to = unique_without_own(recipients, &account.email);
            cc = unique_without_own(source.cc.clone(), &account.email)
                .into_iter()
                .filter(|value| {
                    !to.iter()
                        .any(|item| item.eq_ignore_ascii_case(value.as_str()))
                })
                .collect();
            subject = reply_subject(&source.subject);
            body_text = quoted_body(&source, false);
        } else {
            subject = forward_subject(&source.subject);
            body_text = quoted_body(&source, true);
        }
        source.account_id
    };
    let account = account_runtime(&connection, &account_id)?;
    if !account.enabled {
        return Err("该发件邮箱已停用".into());
    }
    let signature = load_signature(&connection, &account_id)?;
    if !body_text.trim().is_empty() {
        body_html = plain_text_html(&body_text);
    }
    (body_text, body_html) = append_signature(body_text, body_html, &signature, mode);

    let id = Uuid::new_v4().to_string();
    connection
        .execute(
            r#"
INSERT INTO mail_compose_drafts(
  id,account_id,mode,source_message_id,thread_key,to_json,cc_json,bcc_json,subject,body_text,body_html
) VALUES(?1,?2,?3,?4,?5,?6,?7,'[]',?8,?9,?10)
"#,
            params![
                id,
                account_id,
                mode,
                source_id,
                thread_key,
                serde_json::to_string(&to).map_err(|error| error.to_string())?,
                serde_json::to_string(&cc).map_err(|error| error.to_string())?,
                subject,
                body_text,
                body_html,
            ],
        )
        .map_err(|error| error.to_string())?;
    load_draft(&connection, &id)
}

#[tauri::command]
pub fn mail_compose_draft_save(
    state: State<'_, AppState>,
    input: MailComposeSaveInput,
) -> Result<MailComposeDraft, String> {
    // Draft text updates are short SQLite writes. Do not serialize them behind the
    // app-wide file operation lock; that lock can be held by unrelated background
    // maintenance and makes typing/autosave feel stalled.
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let account = account_runtime(&connection, &input.account_id)?;
    if !account.enabled {
        return Err("该发件邮箱已停用".into());
    }
    let (to, cc, bcc) = normalize_recipient_groups(&input.to, &input.cc, &input.bcc)?;
    if input.subject.contains(['\r', '\n']) {
        return Err("邮件主题不能包含换行符".into());
    }
    let changed = connection
        .execute(
            r#"
UPDATE mail_compose_drafts SET
  account_id=?2,to_json=?3,cc_json=?4,bcc_json=?5,subject=?6,body_text=?7,body_html=?8,
  send_state='draft',last_error='',updated_at=datetime('now')
WHERE id=?1 AND send_state IN ('draft','failed')
"#,
            params![
                input.id,
                input.account_id,
                serde_json::to_string(&to).map_err(|error| error.to_string())?,
                serde_json::to_string(&cc).map_err(|error| error.to_string())?,
                serde_json::to_string(&bcc).map_err(|error| error.to_string())?,
                input.subject.trim(),
                input.body_text,
                input.body_html,
            ],
        )
        .map_err(|error| error.to_string())?;
    if changed != 1 {
        let state: Option<String> = connection
            .query_row(
                "SELECT send_state FROM mail_compose_drafts WHERE id=?1",
                params![&input.id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        return match state.as_deref() {
            Some("sending") => Err("邮件正在发送，请勿重复修改或提交".into()),
            Some("sent") => Err("邮件已经发送".into()),
            _ => Err("邮件草稿不存在".into()),
        };
    }
    load_draft(&connection, &input.id)
}

#[tauri::command]
pub fn mail_compose_attachment_add(
    state: State<'_, AppState>,
    draft_id: String,
    paths: Vec<String>,
) -> Result<MailComposeDraft, String> {
    let _operation = state.operation_guard();
    if paths.is_empty() {
        return Err("请选择至少一个附件".into());
    }
    let root = state.data_root();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let draft = load_draft(&connection, &draft_id)?;
    if matches!(draft.send_state.as_str(), "sending" | "sent") {
        return Err("邮件正在发送或已发送，无法修改附件".into());
    }
    let destination = root.join("mail").join("drafts").join(&draft_id);
    std::fs::create_dir_all(&destination).map_err(|error| error.to_string())?;
    let mut added = 0usize;

    for source in paths {
        let source_path = Path::new(&source);
        let metadata =
            std::fs::metadata(source_path).map_err(|error| format!("无法读取附件：{error}"))?;
        if !metadata.is_file() {
            return Err("附件必须是普通文件".into());
        }
        if metadata.len() > 25 * 1024 * 1024 {
            return Err("单个附件不能超过 25 MB".into());
        }
        let display_name = source_path
            .file_name()
            .and_then(|value| value.to_str())
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| "附件文件名无效".to_string())?
            .to_string();
        let duplicate: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM mail_compose_attachments \
                 WHERE draft_id=?1 AND display_name=?2 COLLATE NOCASE AND size_bytes=?3)",
                params![&draft_id, &display_name, metadata.len() as i64],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if duplicate {
            continue;
        }
        let id = Uuid::new_v4().to_string();
        let managed_name = format!("{}{}", id, safe_extension(source_path));
        let target = destination.join(&managed_name);
        std::fs::copy(source_path, &target).map_err(|error| error.to_string())?;
        let relative_path = format!("mail/drafts/{draft_id}/{managed_name}");
        if let Err(error) = connection.execute(
            r#"
INSERT INTO mail_compose_attachments(id,draft_id,display_name,mime_type,size_bytes,relative_path)
VALUES(?1,?2,?3,?4,?5,?6)
"#,
            params![
                id,
                draft_id,
                display_name,
                mime_type(source_path),
                metadata.len() as i64,
                relative_path,
            ],
        ) {
            let _ = std::fs::remove_file(target);
            return Err(error.to_string());
        }
        added += 1;
    }
    if added == 0 {
        return Err("所选附件已存在于当前草稿中".into());
    }
    connection
        .execute(
            "UPDATE mail_compose_drafts SET updated_at=datetime('now') WHERE id=?1",
            params![draft_id],
        )
        .map_err(|error| error.to_string())?;
    load_draft(&connection, &draft_id)
}

#[tauri::command]
pub fn mail_compose_attachment_remove(
    state: State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    let _operation = state.operation_guard();
    let root = state.data_root();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let row: Option<(String, String)> = connection
        .query_row(
            "SELECT draft_id,relative_path FROM mail_compose_attachments WHERE id=?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let Some((draft_id, relative_path)) = row else {
        return Err("草稿附件不存在".into());
    };
    let send_state: Option<String> = connection
        .query_row(
            "SELECT send_state FROM mail_compose_drafts WHERE id=?1",
            params![&draft_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    if matches!(send_state.as_deref(), Some("sending" | "sent")) {
        return Err("邮件正在发送或已发送，无法移除附件".into());
    }
    connection
        .execute(
            "DELETE FROM mail_compose_attachments WHERE id=?1",
            params![id],
        )
        .map_err(|error| error.to_string())?;
    connection
        .execute(
            "UPDATE mail_compose_drafts SET updated_at=datetime('now') WHERE id=?1",
            params![draft_id],
        )
        .map_err(|error| error.to_string())?;
    let path = storage::resolve_relative(&root, &relative_path)?;
    if let Err(error) = std::fs::remove_file(path) {
        if error.kind() != std::io::ErrorKind::NotFound {
            return Err(error.to_string());
        }
    }
    Ok(())
}

#[tauri::command]
pub fn mail_compose_draft_delete(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let _operation = state.operation_guard();
    let root = state.data_root();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let send_state: Option<String> = connection
        .query_row(
            "SELECT send_state FROM mail_compose_drafts WHERE id=?1",
            params![&id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let Some(send_state) = send_state else {
        return Err("邮件草稿不存在".into());
    };
    if matches!(send_state.as_str(), "sending" | "sent") {
        return Err("邮件正在发送或已发送，无法删除草稿".into());
    }
    connection
        .execute("DELETE FROM mail_compose_drafts WHERE id=?1", params![id])
        .map_err(|error| error.to_string())?;
    let directory = root.join("mail").join("drafts").join(id);
    if let Err(error) = std::fs::remove_dir_all(directory) {
        if error.kind() != std::io::ErrorKind::NotFound {
            return Err(error.to_string());
        }
    }
    Ok(())
}

fn sent_folder(connection: &rusqlite::Connection, account_id: &str) -> Result<String, String> {
    connection
        .query_row(
            r#"
SELECT remote_name FROM mail_folders
WHERE account_id=?1 AND selectable=1 AND special_use='sent'
ORDER BY message_count DESC,display_name COLLATE NOCASE
LIMIT 1
"#,
            params![account_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())
        .map(|value| value.unwrap_or_default())
}

fn source_reply_headers(
    connection: &rusqlite::Connection,
    source_message_id: Option<&str>,
) -> Result<(String, String), String> {
    let Some(source_message_id) = source_message_id else {
        return Ok((String::new(), String::new()));
    };
    let source = source_message(connection, source_message_id)?;
    let parent = source
        .message_id_header
        .trim()
        .trim_matches(['<', '>'])
        .trim();
    if parent.is_empty() {
        return Ok((String::new(), String::new()));
    }
    let root = source.thread_key.trim().trim_matches(['<', '>']).trim();
    let references = if !root.is_empty() && !root.eq_ignore_ascii_case(parent) {
        format!("{root} {parent}")
    } else {
        parent.to_string()
    };
    Ok((parent.to_string(), references))
}

#[tauri::command]
pub async fn mail_compose_send(
    state: State<'_, AppState>,
    id: String,
) -> Result<MailSendResult, String> {
    let (root, pool) = state.workspace_snapshot();
    let prep_root = root.clone();
    let prep_pool = pool.clone();
    let prep_id = id.clone();
    let (draft, account, secret, sent_folder, in_reply_to, references, attachments) =
        tauri::async_runtime::spawn_blocking(move || {
            let connection = prep_pool.get().map_err(|error| error.to_string())?;
            let draft = load_draft(&connection, &prep_id)?;
            let account = account_runtime(&connection, &draft.account_id)?;
            if !account.enabled {
                return Err("该发件邮箱已停用".into());
            }
            let (to, cc, bcc) = normalize_recipient_groups(&draft.to, &draft.cc, &draft.bcc)?;
            if to.is_empty() && cc.is_empty() && bcc.is_empty() {
                return Err("至少需要一个收件人".into());
            }
            let secret = if account.auth_type == "oauth2" {
                oauth::access_token_for_credential(
                    &account.credential_target,
                    &account.imap_username,
                )?
            } else {
                credential_store::read(&account.credential_target)?
                    .filter(|value| !value.trim().is_empty())
                    .ok_or_else(|| "邮箱凭据不可用，请重新保存账号凭据".to_string())?
            };
            let sent_folder = sent_folder(&connection, &account.id)?;
            let (in_reply_to, references) =
                source_reply_headers(&connection, draft.source_message_id.as_deref())?;
            let mut attachments = Vec::with_capacity(draft.attachments.len());
            for attachment in &draft.attachments {
                let resolved = storage::resolve_relative(&prep_root, &attachment.relative_path)?;
                attachments.push(smtp_send::SmtpAttachment {
                    path: resolved.to_string_lossy().to_string(),
                    display_name: attachment.display_name.clone(),
                    mime_type: attachment.mime_type.clone(),
                });
            }
            let claimed = connection
                .execute(
                    r#"
UPDATE mail_compose_drafts SET
  send_state='sending',last_error='',updated_at=datetime('now')
WHERE id=?1 AND (
  send_state IN ('draft','failed') OR
  (send_state='sending' AND updated_at < datetime('now','-5 minutes'))
)
"#,
                    params![&prep_id],
                )
                .map_err(|error| error.to_string())?;
            if claimed != 1 {
                return Err("这封邮件正在发送或已经发送，请勿重复提交".into());
            }
            Ok::<_, String>((
                MailComposeDraft {
                    to,
                    cc,
                    bcc,
                    ..draft
                },
                account,
                secret,
                sent_folder,
                in_reply_to,
                references,
                attachments,
            ))
        })
        .await
        .map_err(|error| format!("准备发送邮件后台任务异常：{error}"))??;

    let domain = account
        .email
        .split_once('@')
        .map(|(_, domain)| domain)
        .filter(|value| !value.is_empty())
        .unwrap_or("localhost");
    let message_id = format!("{}@{}", Uuid::new_v4(), domain);
    let config = smtp_send::SmtpSendConfig {
        provider: account.provider.clone(),
        smtp_host: account.smtp_host.clone(),
        smtp_port: account.smtp_port,
        smtp_security: account.smtp_security.clone(),
        smtp_username: account.smtp_username.clone(),
        auth_type: account.auth_type.clone(),
        secret,
        from_address: account.email.clone(),
        to: draft.to.clone(),
        cc: draft.cc.clone(),
        bcc: draft.bcc.clone(),
        subject: draft.subject.clone(),
        body_text: draft.body_text.clone(),
        body_html: draft.body_html.clone(),
        message_id: message_id.clone(),
        in_reply_to,
        references,
        attachments,
        imap_host: account.imap_host.clone(),
        imap_port: account.imap_port,
        imap_security: account.imap_security.clone(),
        imap_username: account.imap_username.clone(),
        sent_folder: sent_folder.clone(),
        append_sent: !matches!(account.provider.as_str(), "gmail" | "outlook")
            && !sent_folder.is_empty(),
    };

    let task = tauri::async_runtime::spawn_blocking(move || smtp_send::send(&config));
    let outcome = match task.await {
        Ok(outcome) => outcome,
        Err(error) => Err(format!("SMTP 发送任务异常终止：{error}")),
    };

    match outcome {
        Ok(outcome) => {
            let mut warnings = Vec::new();
            if !outcome.warning.trim().is_empty() {
                warnings.push(outcome.warning);
            }
            match pool.get() {
                Ok(connection) => {
                    if let Err(error) = connection.execute(
                        "UPDATE mail_compose_drafts SET send_state='sent',last_error='',
                         updated_at=datetime('now') WHERE id=?1",
                        params![&id],
                    ) {
                        warnings.push(format!("本地草稿状态未能标记为已发送：{error}"));
                    }
                    if let Err(error) = connection.execute(
                        "DELETE FROM mail_compose_drafts WHERE id=?1 AND send_state='sent'",
                        params![&id],
                    ) {
                        warnings.push(format!("本地已发送草稿记录未能清理：{error}"));
                    }
                }
                Err(error) => {
                    warnings.push(format!("本地数据库暂时不可用，草稿清理延后：{error}"));
                }
            }
            let directory = root.join("mail").join("drafts").join(&id);
            if let Err(error) = std::fs::remove_dir_all(directory) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    warnings.push(format!("本地草稿附件未能清理：{error}"));
                }
            }
            Ok(MailSendResult {
                draft_id: id,
                account_id: account.id,
                message_id,
                sent_folder_appended: outcome.sent_folder_appended,
                sent_at: timezone::rfc3339(),
                warning: warnings.join("；"),
            })
        }
        Err(error) => {
            if let Ok(connection) = pool.get() {
                let safe_error = error.chars().take(2000).collect::<String>();
                let _ = connection.execute(
                    "UPDATE mail_compose_drafts SET send_state='failed',last_error=?2,
                     updated_at=datetime('now') WHERE id=?1 AND send_state='sending'",
                    params![&id, safe_error],
                );
            }
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compose_address_normalization_deduplicates_and_accepts_display_names() {
        let values = vec![
            "Alice <alice@example.com>, bob@example.com".to_string(),
            "ALICE@example.com".to_string(),
        ];
        assert_eq!(
            normalize_addresses(&values).expect("normalize"),
            vec!["alice@example.com", "bob@example.com"]
        );
    }

    #[test]
    fn compose_signature_is_inserted_before_quoted_body() {
        let signature = MailComposeSignature {
            account_id: "a1".into(),
            body_text: "--\nResearcher".into(),
            body_html: "<div>--<br>Researcher</div>".into(),
            include_new: true,
            include_reply: true,
            include_forward: true,
        };
        let (text, html) = append_signature(
            "---------- 原始邮件 ----------\nhello".into(),
            String::new(),
            &signature,
            "reply",
        );
        assert!(text.starts_with("--\nResearcher\n\n---------- 原始邮件"));
        assert!(html.starts_with("<div>--<br>Researcher</div><br><br>"));
    }

    #[test]
    fn compose_recipient_groups_deduplicate_across_to_cc_bcc() {
        let (to, cc, bcc) = normalize_recipient_groups(
            &["alice@example.com".into()],
            &["ALICE@example.com".into(), "bob@example.com".into()],
            &["bob@example.com".into(), "carol@example.com".into()],
        )
        .expect("normalize groups");
        assert_eq!(to, vec!["alice@example.com"]);
        assert_eq!(cc, vec!["bob@example.com"]);
        assert_eq!(bcc, vec!["carol@example.com"]);
    }

    #[test]
    fn compose_subject_prefixes_are_idempotent() {
        assert_eq!(reply_subject("Re: hello"), "Re: hello");
        assert_eq!(reply_subject("hello"), "Re: hello");
        assert_eq!(forward_subject("Fwd: hello"), "Fwd: hello");
        assert_eq!(forward_subject("hello"), "Fwd: hello");
    }
}
