CREATE TABLE IF NOT EXISTS mail_action_queue (
  id TEXT PRIMARY KEY,
  account_id TEXT NOT NULL REFERENCES mail_accounts(id) ON DELETE CASCADE,
  message_id TEXT NOT NULL REFERENCES mail_messages(id) ON DELETE CASCADE,
  action_type TEXT NOT NULL
    CHECK(action_type IN ('move','gmail_archive','delete')),
  source_folder_id TEXT NOT NULL,
  source_folder_remote TEXT NOT NULL,
  source_uid INTEGER NOT NULL CHECK(source_uid >= 1),
  destination_special_use TEXT NOT NULL DEFAULT '',
  destination_folder_id TEXT REFERENCES mail_folders(id) ON DELETE SET NULL,
  destination_remote_name TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL DEFAULT 'pending'
    CHECK(status IN ('pending','running','retry','remote_done','failed')),
  retry_count INTEGER NOT NULL DEFAULT 0 CHECK(retry_count >= 0),
  last_error TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now')),
  UNIQUE(message_id)
);

CREATE INDEX IF NOT EXISTS idx_mail_action_queue_account_status
ON mail_action_queue(account_id,status,updated_at,id);

CREATE INDEX IF NOT EXISTS idx_mail_action_queue_message_status
ON mail_action_queue(message_id,status);

INSERT OR IGNORE INTO schema_migrations(version, applied_at)
VALUES(32, datetime('now'));
