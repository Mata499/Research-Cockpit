ALTER TABLE personal_files
ADD COLUMN version_count INTEGER NOT NULL DEFAULT 0;

ALTER TABLE personal_files
ADD COLUMN current_hash TEXT NOT NULL DEFAULT '';

ALTER TABLE personal_files
ADD COLUMN observed_mtime_ns INTEGER;

ALTER TABLE competition_files
ADD COLUMN version_count INTEGER NOT NULL DEFAULT 0;

ALTER TABLE competition_files
ADD COLUMN current_hash TEXT NOT NULL DEFAULT '';

ALTER TABLE competition_files
ADD COLUMN observed_mtime_ns INTEGER;

CREATE TABLE IF NOT EXISTS personal_file_versions (
  id TEXT PRIMARY KEY,
  file_id TEXT NOT NULL REFERENCES personal_files(id) ON DELETE CASCADE,
  version_no INTEGER NOT NULL,
  relative_path TEXT NOT NULL UNIQUE,
  hash TEXT NOT NULL,
  size_bytes INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  UNIQUE(file_id, version_no),
  UNIQUE(file_id, hash)
);

CREATE INDEX IF NOT EXISTS idx_personal_file_versions_file_order
ON personal_file_versions(file_id, version_no DESC, id);

CREATE TABLE IF NOT EXISTS competition_file_versions (
  id TEXT PRIMARY KEY,
  file_id TEXT NOT NULL REFERENCES competition_files(id) ON DELETE CASCADE,
  version_no INTEGER NOT NULL,
  relative_path TEXT NOT NULL UNIQUE,
  hash TEXT NOT NULL,
  size_bytes INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  UNIQUE(file_id, version_no),
  UNIQUE(file_id, hash)
);

CREATE INDEX IF NOT EXISTS idx_competition_file_versions_file_order
ON competition_file_versions(file_id, version_no DESC, id);

INSERT OR IGNORE INTO schema_migrations(version, applied_at)
VALUES(25, datetime('now'));
