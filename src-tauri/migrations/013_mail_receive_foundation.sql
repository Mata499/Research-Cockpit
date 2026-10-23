BEGIN IMMEDIATE;

-- Stage E2.1 replaces the manual correspondence tracker UI with a real
-- receive/read mailbox foundation. Legacy mail_records/mail_templates tables
-- are intentionally preserved for data compatibility, but they no longer feed
-- global search or the active mail UI.
DROP TRIGGER IF EXISTS mail_records_search_insert;
DROP TRIGGER IF EXISTS mail_records_search_update;
DROP TRIGGER IF EXISTS mail_records_search_delete;
DELETE FROM global_search WHERE entity_type='mail';

CREATE TABLE IF NOT EXISTS mail_accounts (
  id TEXT PRIMARY KEY,
  display_name TEXT NOT NULL CHECK(length(trim(display_name)) BETWEEN 1 AND 120),
  email TEXT NOT NULL CHECK(length(trim(email)) BETWEEN 3 AND 254),
  provider TEXT NOT NULL DEFAULT 'custom'
    CHECK(provider IN ('custom','gmail','outlook','qq','163')),
  auth_type TEXT NOT NULL DEFAULT 'password'
    CHECK(auth_type IN ('password','oauth2')),
  imap_host TEXT NOT NULL CHECK(length(trim(imap_host)) BETWEEN 1 AND 255),
  imap_port INTEGER NOT NULL CHECK(imap_port BETWEEN 1 AND 65535),
  security TEXT NOT NULL DEFAULT 'tls'
    CHECK(security IN ('tls','starttls')),
  username TEXT NOT NULL CHECK(length(trim(username)) BETWEEN 1 AND 254),
  credential_target TEXT NOT NULL UNIQUE,
  enabled INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1)),
  last_tested_at TEXT,
  last_test_status TEXT NOT NULL DEFAULT 'untested'
    CHECK(last_test_status IN ('untested','ok','error')),
  last_error TEXT NOT NULL DEFAULT '',
  last_synced_at TEXT,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now')),
  UNIQUE(email, imap_host, username)
);

CREATE INDEX IF NOT EXISTS idx_mail_accounts_enabled
ON mail_accounts(enabled, updated_at DESC);

CREATE TABLE IF NOT EXISTS mail_folders (
  id TEXT PRIMARY KEY,
  account_id TEXT NOT NULL REFERENCES mail_accounts(id) ON DELETE CASCADE,
  remote_name TEXT NOT NULL,
  display_name TEXT NOT NULL,
  delimiter TEXT NOT NULL DEFAULT '/',
  special_use TEXT NOT NULL DEFAULT '',
  selectable INTEGER NOT NULL DEFAULT 1 CHECK(selectable IN (0,1)),
  uid_validity INTEGER,
  highest_modseq INTEGER,
  last_uid INTEGER NOT NULL DEFAULT 0 CHECK(last_uid >= 0),
  message_count INTEGER NOT NULL DEFAULT 0 CHECK(message_count >= 0),
  unread_count INTEGER NOT NULL DEFAULT 0 CHECK(unread_count >= 0),
  sync_cursor TEXT NOT NULL DEFAULT '',
  last_synced_at TEXT,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now')),
  UNIQUE(account_id, remote_name)
);

CREATE INDEX IF NOT EXISTS idx_mail_folders_account
ON mail_folders(account_id, special_use, display_name COLLATE NOCASE);

CREATE TABLE IF NOT EXISTS mail_messages (
  id TEXT PRIMARY KEY,
  account_id TEXT NOT NULL REFERENCES mail_accounts(id) ON DELETE CASCADE,
  folder_id TEXT NOT NULL REFERENCES mail_folders(id) ON DELETE CASCADE,
  remote_uid INTEGER NOT NULL CHECK(remote_uid >= 1),
  message_id_header TEXT NOT NULL DEFAULT '',
  thread_key TEXT NOT NULL DEFAULT '',
  subject TEXT NOT NULL DEFAULT '',
  sender_name TEXT NOT NULL DEFAULT '',
  sender_email TEXT NOT NULL DEFAULT '',
  recipients_json TEXT NOT NULL DEFAULT '[]',
  cc_json TEXT NOT NULL DEFAULT '[]',
  received_at TEXT,
  sent_at TEXT,
  flags_json TEXT NOT NULL DEFAULT '[]',
  is_read INTEGER NOT NULL DEFAULT 0 CHECK(is_read IN (0,1)),
  is_starred INTEGER NOT NULL DEFAULT 0 CHECK(is_starred IN (0,1)),
  has_attachments INTEGER NOT NULL DEFAULT 0 CHECK(has_attachments IN (0,1)),
  preview TEXT NOT NULL DEFAULT '',
  text_body TEXT NOT NULL DEFAULT '',
  html_body TEXT NOT NULL DEFAULT '',
  raw_headers TEXT NOT NULL DEFAULT '',
  sync_state TEXT NOT NULL DEFAULT 'headers'
    CHECK(sync_state IN ('headers','body','complete','error')),
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now')),
  UNIQUE(folder_id, remote_uid)
);

CREATE INDEX IF NOT EXISTS idx_mail_messages_folder_date
ON mail_messages(folder_id, received_at DESC, remote_uid DESC);

CREATE INDEX IF NOT EXISTS idx_mail_messages_account_unread
ON mail_messages(account_id, is_read, received_at DESC);

CREATE INDEX IF NOT EXISTS idx_mail_messages_account_starred
ON mail_messages(account_id, is_starred, received_at DESC);

CREATE TABLE IF NOT EXISTS mail_message_attachments (
  id TEXT PRIMARY KEY,
  message_id TEXT NOT NULL REFERENCES mail_messages(id) ON DELETE CASCADE,
  part_id TEXT NOT NULL,
  display_name TEXT NOT NULL,
  mime_type TEXT NOT NULL DEFAULT 'application/octet-stream',
  size_bytes INTEGER NOT NULL DEFAULT 0 CHECK(size_bytes >= 0),
  content_id TEXT NOT NULL DEFAULT '',
  relative_path TEXT,
  downloaded INTEGER NOT NULL DEFAULT 0 CHECK(downloaded IN (0,1)),
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now')),
  UNIQUE(message_id, part_id)
);

CREATE INDEX IF NOT EXISTS idx_mail_message_attachments_message
ON mail_message_attachments(message_id, display_name COLLATE NOCASE);

CREATE VIRTUAL TABLE IF NOT EXISTS mail_message_search USING fts5(
  message_id UNINDEXED,
  account_id UNINDEXED,
  folder_id UNINDEXED,
  subject,
  sender,
  recipients,
  preview,
  body,
  tokenize = 'trigram',
  prefix = '2 3 4'
);

CREATE TRIGGER IF NOT EXISTS mail_messages_search_insert
AFTER INSERT ON mail_messages BEGIN
  INSERT INTO mail_message_search(
    message_id, account_id, folder_id, subject, sender, recipients, preview, body
  ) VALUES(
    new.id,
    new.account_id,
    new.folder_id,
    new.subject,
    trim(new.sender_name || ' ' || new.sender_email),
    new.recipients_json || ' ' || new.cc_json,
    new.preview,
    new.text_body
  );
  INSERT INTO global_search(entity_type, entity_id, title, subtitle)
  VALUES(
    'mail_message',
    new.id,
    CASE WHEN trim(new.subject)='' THEN '(无主题)' ELSE new.subject END,
    trim(new.sender_name || ' ' || new.sender_email || ' ' || new.preview)
  );
END;

CREATE TRIGGER IF NOT EXISTS mail_messages_search_update
AFTER UPDATE OF subject, sender_name, sender_email, recipients_json, cc_json, preview, text_body
ON mail_messages BEGIN
  DELETE FROM mail_message_search WHERE message_id=old.id;
  DELETE FROM global_search WHERE entity_type='mail_message' AND entity_id=old.id;
  INSERT INTO mail_message_search(
    message_id, account_id, folder_id, subject, sender, recipients, preview, body
  ) VALUES(
    new.id,
    new.account_id,
    new.folder_id,
    new.subject,
    trim(new.sender_name || ' ' || new.sender_email),
    new.recipients_json || ' ' || new.cc_json,
    new.preview,
    new.text_body
  );
  INSERT INTO global_search(entity_type, entity_id, title, subtitle)
  VALUES(
    'mail_message',
    new.id,
    CASE WHEN trim(new.subject)='' THEN '(无主题)' ELSE new.subject END,
    trim(new.sender_name || ' ' || new.sender_email || ' ' || new.preview)
  );
END;

CREATE TRIGGER IF NOT EXISTS mail_messages_search_delete
AFTER DELETE ON mail_messages BEGIN
  DELETE FROM mail_message_search WHERE message_id=old.id;
  DELETE FROM global_search WHERE entity_type='mail_message' AND entity_id=old.id;
END;

INSERT OR IGNORE INTO app_settings(key,value) VALUES
  ('mail_sync_interval_minutes','15'),
  ('mail_allow_remote_images','false');

INSERT OR IGNORE INTO schema_migrations(version) VALUES(13);

COMMIT;
