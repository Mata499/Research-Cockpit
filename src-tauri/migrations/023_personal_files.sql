CREATE TABLE IF NOT EXISTS personal_file_folders (
  id TEXT PRIMARY KEY,
  parent_id TEXT REFERENCES personal_file_folders(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  storage_name TEXT NOT NULL UNIQUE,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_personal_file_folders_parent_name
ON personal_file_folders(COALESCE(parent_id, ''), name COLLATE NOCASE);

CREATE INDEX IF NOT EXISTS idx_personal_file_folders_parent_order
ON personal_file_folders(parent_id, name COLLATE NOCASE, id);

CREATE TABLE IF NOT EXISTS personal_files (
  id TEXT PRIMARY KEY,
  folder_id TEXT REFERENCES personal_file_folders(id) ON DELETE SET NULL,
  display_name TEXT NOT NULL,
  relative_path TEXT NOT NULL UNIQUE,
  extension TEXT NOT NULL DEFAULT '',
  size_bytes INTEGER NOT NULL DEFAULT 0,
  modified_at TEXT NOT NULL DEFAULT (datetime('now')),
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_personal_files_folder_name
ON personal_files(folder_id, display_name COLLATE NOCASE, id);

INSERT OR IGNORE INTO project_file_categories(
  project_id,category_key,display_name,storage_name,position,is_hidden
)
SELECT id,'experiment_data','__实验附件','实验附件',920,1 FROM projects;

INSERT OR IGNORE INTO schema_migrations(version, applied_at)
VALUES(23, datetime('now'));
