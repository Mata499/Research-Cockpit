BEGIN IMMEDIATE;

ALTER TABLE mail_accounts ADD COLUMN oauth_client_id TEXT NOT NULL DEFAULT '';
ALTER TABLE mail_accounts ADD COLUMN oauth_tenant TEXT NOT NULL DEFAULT 'common';
ALTER TABLE mail_accounts ADD COLUMN sync_status TEXT NOT NULL DEFAULT 'idle'
  CHECK(sync_status IN ('idle','syncing','ok','error'));
ALTER TABLE mail_accounts ADD COLUMN sync_progress INTEGER NOT NULL DEFAULT 0
  CHECK(sync_progress BETWEEN 0 AND 100);
ALTER TABLE mail_accounts ADD COLUMN last_sync_error TEXT NOT NULL DEFAULT '';
ALTER TABLE mail_accounts ADD COLUMN last_sync_started_at TEXT;
ALTER TABLE mail_accounts ADD COLUMN last_sync_finished_at TEXT;

ALTER TABLE mail_messages ADD COLUMN raw_source_path TEXT;
ALTER TABLE mail_messages ADD COLUMN remote_deleted INTEGER NOT NULL DEFAULT 0
  CHECK(remote_deleted IN (0,1));
ALTER TABLE mail_messages ADD COLUMN body_downloaded INTEGER NOT NULL DEFAULT 0
  CHECK(body_downloaded IN (0,1));
ALTER TABLE mail_messages ADD COLUMN pending_read_state INTEGER NOT NULL DEFAULT -1
  CHECK(pending_read_state IN (-1,0,1));
ALTER TABLE mail_messages ADD COLUMN pending_starred_state INTEGER NOT NULL DEFAULT -1
  CHECK(pending_starred_state IN (-1,0,1));

ALTER TABLE mail_message_attachments ADD COLUMN transfer_encoding TEXT NOT NULL DEFAULT '';
ALTER TABLE mail_message_attachments ADD COLUMN content_disposition TEXT NOT NULL DEFAULT '';

CREATE TABLE IF NOT EXISTS mail_sync_runs (
  id TEXT PRIMARY KEY,
  account_id TEXT NOT NULL REFERENCES mail_accounts(id) ON DELETE CASCADE,
  mode TEXT NOT NULL DEFAULT 'incremental',
  status TEXT NOT NULL DEFAULT 'running'
    CHECK(status IN ('running','completed','completed_with_warning','failed')),
  folders_seen INTEGER NOT NULL DEFAULT 0,
  messages_added INTEGER NOT NULL DEFAULT 0,
  messages_updated INTEGER NOT NULL DEFAULT 0,
  warning_message TEXT NOT NULL DEFAULT '',
  error_message TEXT NOT NULL DEFAULT '',
  started_at TEXT NOT NULL DEFAULT (datetime('now')),
  completed_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_mail_sync_runs_account
ON mail_sync_runs(account_id, started_at DESC);

CREATE INDEX IF NOT EXISTS idx_mail_messages_pending_flags
ON mail_messages(account_id,pending_read_state,pending_starred_state)
WHERE pending_read_state<>-1 OR pending_starred_state<>-1;

DROP TRIGGER IF EXISTS mail_messages_search_insert;
DROP TRIGGER IF EXISTS mail_messages_search_update;
DROP TRIGGER IF EXISTS mail_messages_search_delete;

CREATE TRIGGER mail_messages_search_insert
AFTER INSERT ON mail_messages
WHEN new.remote_deleted=0 BEGIN
  INSERT INTO mail_message_search(
    message_id, account_id, folder_id, subject, sender, recipients, preview, body
  ) VALUES(
    new.id,new.account_id,new.folder_id,new.subject,
    trim(new.sender_name || ' ' || new.sender_email),
    new.recipients_json || ' ' || new.cc_json,new.preview,new.text_body
  );
  INSERT INTO global_search(entity_type,entity_id,title,subtitle)
  VALUES(
    'mail_message',new.id,
    CASE WHEN trim(new.subject)='' THEN '(无主题)' ELSE new.subject END,
    trim(new.sender_name || ' ' || new.sender_email || ' ' || new.preview)
  );
END;

CREATE TRIGGER mail_messages_search_update
AFTER UPDATE OF subject,sender_name,sender_email,recipients_json,cc_json,preview,text_body,remote_deleted
ON mail_messages BEGIN
  DELETE FROM mail_message_search WHERE message_id=old.id;
  DELETE FROM global_search WHERE entity_type='mail_message' AND entity_id=old.id;
  INSERT INTO mail_message_search(
    message_id,account_id,folder_id,subject,sender,recipients,preview,body
  )
  SELECT
    new.id,new.account_id,new.folder_id,new.subject,
    trim(new.sender_name || ' ' || new.sender_email),
    new.recipients_json || ' ' || new.cc_json,new.preview,new.text_body
  WHERE new.remote_deleted=0;
  INSERT INTO global_search(entity_type,entity_id,title,subtitle)
  SELECT
    'mail_message',new.id,
    CASE WHEN trim(new.subject)='' THEN '(无主题)' ELSE new.subject END,
    trim(new.sender_name || ' ' || new.sender_email || ' ' || new.preview)
  WHERE new.remote_deleted=0;
END;

CREATE TRIGGER mail_messages_search_delete
AFTER DELETE ON mail_messages BEGIN
  DELETE FROM mail_message_search WHERE message_id=old.id;
  DELETE FROM global_search WHERE entity_type='mail_message' AND entity_id=old.id;
END;

INSERT OR IGNORE INTO app_settings(key,value) VALUES
  ('mail_background_sync_enabled','true'),
  ('mail_notify_new_messages','true'),
  ('mail_initial_sync_limit','100'),
  ('mail_history_sync_limit','500'),
  ('mail_last_background_sync_at','');

INSERT OR IGNORE INTO schema_migrations(version) VALUES(14);
COMMIT;
