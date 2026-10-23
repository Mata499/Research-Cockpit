CREATE TABLE IF NOT EXISTS project_competitions (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS project_competition_files (
  competition_id TEXT NOT NULL REFERENCES project_competitions(id) ON DELETE CASCADE,
  managed_file_id TEXT NOT NULL REFERENCES managed_files(id) ON DELETE CASCADE,
  file_role TEXT NOT NULL CHECK(file_role IN ('code','certificate')),
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  PRIMARY KEY(competition_id, managed_file_id)
);

CREATE INDEX IF NOT EXISTS idx_project_competitions_project_name
ON project_competitions(project_id, name COLLATE NOCASE, id);

CREATE INDEX IF NOT EXISTS idx_project_competition_files_competition_role
ON project_competition_files(competition_id, file_role, created_at, managed_file_id);

CREATE INDEX IF NOT EXISTS idx_project_competition_files_managed_file
ON project_competition_files(managed_file_id);

INSERT OR IGNORE INTO schema_migrations(version, applied_at)
VALUES(21, datetime('now'));
