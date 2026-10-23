BEGIN IMMEDIATE;

CREATE TABLE IF NOT EXISTS daily_focus_tasks (
  focus_date TEXT NOT NULL,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  position INTEGER NOT NULL CHECK(position BETWEEN 0 AND 2),
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now')),
  PRIMARY KEY(focus_date, task_id),
  UNIQUE(focus_date, position)
);

CREATE INDEX IF NOT EXISTS idx_daily_focus_date_position
ON daily_focus_tasks(focus_date, position);

CREATE TABLE IF NOT EXISTS export_records (
  id TEXT PRIMARY KEY,
  export_kind TEXT NOT NULL CHECK(export_kind IN ('full_data','project_data','project_report_formal','project_report_review','diagnostics')),
  project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
  label TEXT NOT NULL DEFAULT '',
  file_path TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL CHECK(status IN ('running','completed','completed_with_warning','failed')),
  warning_message TEXT NOT NULL DEFAULT '',
  error_message TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  completed_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_export_records_created
ON export_records(created_at DESC);

CREATE TABLE IF NOT EXISTS operation_logs (
  id TEXT PRIMARY KEY,
  level TEXT NOT NULL CHECK(level IN ('info','warning','error')),
  category TEXT NOT NULL,
  message TEXT NOT NULL,
  details_json TEXT NOT NULL DEFAULT '{}',
  created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_operation_logs_created
ON operation_logs(created_at DESC);

ALTER TABLE notifications ADD COLUMN entity_type TEXT;
ALTER TABLE notifications ADD COLUMN entity_id TEXT;
ALTER TABLE notifications ADD COLUMN action_path TEXT;
ALTER TABLE notifications ADD COLUMN delivered_at TEXT;

CREATE INDEX IF NOT EXISTS idx_notifications_category_created
ON notifications(category, created_at DESC);

INSERT OR IGNORE INTO app_settings(key,value) VALUES
  ('file_watch_enabled','true'),
  ('file_watch_interval_minutes','5'),
  ('review_reminder_last_date',''),
  ('release_channel','stable');

INSERT OR IGNORE INTO schema_migrations(version) VALUES(11);

COMMIT;
