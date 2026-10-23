CREATE TABLE IF NOT EXISTS project_file_folders (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  category TEXT NOT NULL,
  name TEXT NOT NULL,
  parent_id TEXT REFERENCES project_file_folders(id) ON DELETE CASCADE,
  position INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now')),
  CHECK(category <> 'literature')
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_project_file_folders_root_name
ON project_file_folders(project_id, category, name)
WHERE parent_id IS NULL;

CREATE UNIQUE INDEX IF NOT EXISTS idx_project_file_folders_child_name
ON project_file_folders(project_id, category, parent_id, name)
WHERE parent_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_project_file_folders_parent
ON project_file_folders(project_id, category, parent_id, position, name);

ALTER TABLE managed_files
ADD COLUMN folder_id TEXT REFERENCES project_file_folders(id) ON DELETE SET NULL;

CREATE INDEX IF NOT EXISTS idx_managed_files_folder
ON managed_files(project_id, category, folder_id, display_name);

INSERT OR IGNORE INTO schema_migrations(version, applied_at)
VALUES(16, datetime('now'));
