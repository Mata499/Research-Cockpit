CREATE TABLE IF NOT EXISTS literature_folders (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  parent_id TEXT REFERENCES literature_folders(id) ON DELETE CASCADE,
  position INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_literature_folders_root_name
ON literature_folders(name)
WHERE parent_id IS NULL;

CREATE UNIQUE INDEX IF NOT EXISTS idx_literature_folders_child_name
ON literature_folders(parent_id, name)
WHERE parent_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_literature_folders_parent_position
ON literature_folders(parent_id, position, name);

ALTER TABLE literature ADD COLUMN folder_id TEXT REFERENCES literature_folders(id) ON DELETE SET NULL;

CREATE INDEX IF NOT EXISTS idx_literature_folder_id
ON literature(folder_id);

INSERT OR IGNORE INTO schema_migrations(version, applied_at)
VALUES(6, datetime('now'));
