ALTER TABLE mail_accounts ADD COLUMN smtp_host TEXT NOT NULL DEFAULT '';
ALTER TABLE mail_accounts ADD COLUMN smtp_port INTEGER NOT NULL DEFAULT 0
  CHECK(smtp_port BETWEEN 0 AND 65535);
ALTER TABLE mail_accounts ADD COLUMN smtp_security TEXT NOT NULL DEFAULT 'tls'
  CHECK(smtp_security IN ('tls','starttls'));
ALTER TABLE mail_accounts ADD COLUMN smtp_username TEXT NOT NULL DEFAULT '';

UPDATE mail_accounts
SET smtp_host = CASE provider
      WHEN 'gmail' THEN 'smtp.gmail.com'
      WHEN 'outlook' THEN 'smtp.office365.com'
      WHEN 'qq' THEN 'smtp.qq.com'
      WHEN '163' THEN 'smtp.163.com'
      ELSE smtp_host
    END,
    smtp_port = CASE provider
      WHEN 'gmail' THEN 465
      WHEN 'outlook' THEN 587
      WHEN 'qq' THEN 465
      WHEN '163' THEN 465
      ELSE smtp_port
    END,
    smtp_security = CASE provider
      WHEN 'outlook' THEN 'starttls'
      ELSE smtp_security
    END,
    smtp_username = CASE WHEN trim(smtp_username)='' THEN username ELSE smtp_username END
WHERE trim(smtp_host)='';

CREATE TABLE IF NOT EXISTS mail_compose_drafts (
  id TEXT PRIMARY KEY,
  account_id TEXT NOT NULL REFERENCES mail_accounts(id) ON DELETE CASCADE,
  mode TEXT NOT NULL DEFAULT 'new'
    CHECK(mode IN ('new','reply','reply_all','forward')),
  source_message_id TEXT REFERENCES mail_messages(id) ON DELETE SET NULL,
  thread_key TEXT NOT NULL DEFAULT '',
  to_json TEXT NOT NULL DEFAULT '[]',
  cc_json TEXT NOT NULL DEFAULT '[]',
  bcc_json TEXT NOT NULL DEFAULT '[]',
  subject TEXT NOT NULL DEFAULT '',
  body_text TEXT NOT NULL DEFAULT '',
  send_state TEXT NOT NULL DEFAULT 'draft'
    CHECK(send_state IN ('draft','sending','failed','sent')),
  last_error TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_mail_compose_drafts_updated
ON mail_compose_drafts(updated_at DESC, id);

CREATE INDEX IF NOT EXISTS idx_mail_compose_drafts_account
ON mail_compose_drafts(account_id, updated_at DESC, id);

CREATE TABLE IF NOT EXISTS mail_compose_attachments (
  id TEXT PRIMARY KEY,
  draft_id TEXT NOT NULL REFERENCES mail_compose_drafts(id) ON DELETE CASCADE,
  display_name TEXT NOT NULL,
  mime_type TEXT NOT NULL DEFAULT 'application/octet-stream',
  size_bytes INTEGER NOT NULL DEFAULT 0 CHECK(size_bytes >= 0),
  relative_path TEXT NOT NULL,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now')),
  UNIQUE(draft_id, relative_path)
);

CREATE INDEX IF NOT EXISTS idx_mail_compose_attachments_draft
ON mail_compose_attachments(draft_id, display_name COLLATE NOCASE, id);

INSERT OR IGNORE INTO schema_migrations(version, applied_at)
VALUES(30, datetime('now'));
