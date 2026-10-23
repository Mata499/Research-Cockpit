PRAGMA foreign_keys = OFF;
BEGIN IMMEDIATE;

CREATE TABLE IF NOT EXISTS project_competitions_024 (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

INSERT INTO project_competitions_024(id,name,created_at,updated_at)
SELECT id,name,created_at,updated_at FROM project_competitions;

DROP TABLE project_competitions;
ALTER TABLE project_competitions_024 RENAME TO project_competitions;

DROP INDEX IF EXISTS idx_project_competitions_project_name;
CREATE INDEX IF NOT EXISTS idx_project_competitions_name
ON project_competitions(name COLLATE NOCASE,id);

CREATE TABLE IF NOT EXISTS competition_file_folders (
  id TEXT PRIMARY KEY,
  competition_id TEXT NOT NULL REFERENCES project_competitions(id) ON DELETE CASCADE,
  parent_id TEXT REFERENCES competition_file_folders(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  storage_name TEXT NOT NULL,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_competition_file_folders_parent_name
ON competition_file_folders(competition_id,COALESCE(parent_id,''),name COLLATE NOCASE);

CREATE INDEX IF NOT EXISTS idx_competition_file_folders_parent_order
ON competition_file_folders(competition_id,parent_id,name COLLATE NOCASE,id);

CREATE TABLE IF NOT EXISTS competition_files (
  id TEXT PRIMARY KEY,
  competition_id TEXT NOT NULL REFERENCES project_competitions(id) ON DELETE CASCADE,
  folder_id TEXT REFERENCES competition_file_folders(id) ON DELETE SET NULL,
  file_role TEXT NOT NULL CHECK(file_role IN ('code','certificate')),
  display_name TEXT NOT NULL,
  relative_path TEXT NOT NULL UNIQUE,
  extension TEXT NOT NULL DEFAULT '',
  size_bytes INTEGER NOT NULL DEFAULT 0,
  modified_at TEXT NOT NULL DEFAULT (datetime('now')),
  legacy_managed_file_id TEXT,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_competition_files_folder_name
ON competition_files(competition_id,file_role,folder_id,display_name COLLATE NOCASE,id);

CREATE UNIQUE INDEX IF NOT EXISTS idx_competition_files_legacy_managed
ON competition_files(legacy_managed_file_id)
WHERE legacy_managed_file_id IS NOT NULL;

DELETE FROM project_file_categories
WHERE is_hidden=1
  AND category_key IN ('code_models','project_materials')
  AND NOT EXISTS (
    SELECT 1 FROM managed_files m
    WHERE m.project_id=project_file_categories.project_id
      AND m.category=project_file_categories.category_key
  );


INSERT OR IGNORE INTO schema_migrations(version, applied_at)
VALUES(24, datetime('now'));

COMMIT;
PRAGMA foreign_keys = ON;
