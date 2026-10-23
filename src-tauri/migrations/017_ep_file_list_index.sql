CREATE INDEX IF NOT EXISTS idx_managed_files_folder_modified
ON managed_files(
  project_id,
  category,
  folder_id,
  modified_at DESC,
  display_name COLLATE NOCASE
);

INSERT OR IGNORE INTO schema_migrations(version, applied_at)
VALUES(17, datetime('now'));
