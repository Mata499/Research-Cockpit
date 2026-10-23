BEGIN IMMEDIATE;

ALTER TABLE projects ADD COLUMN storage_name TEXT NOT NULL DEFAULT '';
ALTER TABLE literature_folders ADD COLUMN storage_name TEXT NOT NULL DEFAULT '';

CREATE TABLE IF NOT EXISTS quick_capture_conversions (
  id TEXT PRIMARY KEY,
  quick_capture_id TEXT NOT NULL REFERENCES quick_captures(id) ON DELETE CASCADE,
  target_type TEXT NOT NULL CHECK(target_type IN ('todo','task','experiment','knowledge_card')),
  target_id TEXT NOT NULL,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  UNIQUE(quick_capture_id,target_type,target_id)
);

CREATE INDEX IF NOT EXISTS idx_quick_capture_conversions_capture
ON quick_capture_conversions(quick_capture_id,created_at DESC);

INSERT OR IGNORE INTO app_settings(key,value) VALUES
  ('physical_storage_layout_version','0');

INSERT OR IGNORE INTO schema_migrations(version) VALUES(10);

COMMIT;
