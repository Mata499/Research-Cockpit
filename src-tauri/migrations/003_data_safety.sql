CREATE TABLE IF NOT EXISTS backup_records (
  id TEXT PRIMARY KEY,
  backup_kind TEXT NOT NULL CHECK(backup_kind IN ('manual','automatic','pre_restore')),
  label TEXT NOT NULL DEFAULT '',
  file_path TEXT NOT NULL,
  status TEXT NOT NULL CHECK(status IN ('running','completed','failed')),
  size_bytes INTEGER NOT NULL DEFAULT 0,
  error_message TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_backup_records_kind_created
  ON backup_records(backup_kind, created_at DESC);

INSERT OR IGNORE INTO app_settings(key, value) VALUES
  ('last_auto_backup_at', '');

INSERT OR IGNORE INTO schema_migrations(version) VALUES(3);
