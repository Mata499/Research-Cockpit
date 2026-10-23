CREATE INDEX IF NOT EXISTS idx_managed_files_folder_name
ON managed_files(
  project_id,
  category,
  folder_id,
  display_name COLLATE NOCASE,
  id
);

CREATE INDEX IF NOT EXISTS idx_project_file_folders_parent_name
ON project_file_folders(
  project_id,
  category,
  parent_id,
  name COLLATE NOCASE,
  id
);

INSERT OR IGNORE INTO schema_migrations(version, applied_at)
VALUES(20, datetime('now'));
