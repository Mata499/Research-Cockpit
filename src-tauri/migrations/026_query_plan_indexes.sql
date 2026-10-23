CREATE INDEX IF NOT EXISTS idx_mail_messages_account_sort
ON mail_messages(
  account_id,
  remote_deleted,
  datetime(COALESCE(received_at,created_at)) DESC,
  remote_uid DESC,
  id DESC
);

CREATE INDEX IF NOT EXISTS idx_mail_messages_folder_sort
ON mail_messages(
  folder_id,
  remote_deleted,
  datetime(COALESCE(received_at,created_at)) DESC,
  remote_uid DESC,
  id DESC
);

CREATE INDEX IF NOT EXISTS idx_trash_deleted_order
ON trash_items(deleted_at DESC,id);

INSERT OR IGNORE INTO schema_migrations(version, applied_at)
VALUES(26, datetime('now'));
