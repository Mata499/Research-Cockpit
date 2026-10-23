ALTER TABLE experiments
  ADD COLUMN content_markdown TEXT NOT NULL DEFAULT '';

UPDATE experiments
SET content_markdown = summary
WHERE content_markdown = '' AND summary <> '';

CREATE TABLE IF NOT EXISTS experiment_files (
  experiment_id TEXT NOT NULL REFERENCES experiments(id) ON DELETE CASCADE,
  managed_file_id TEXT NOT NULL REFERENCES managed_files(id) ON DELETE CASCADE,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  PRIMARY KEY(experiment_id, managed_file_id)
);

CREATE INDEX IF NOT EXISTS idx_experiment_files_experiment_created
  ON experiment_files(experiment_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_experiment_files_managed_file
  ON experiment_files(managed_file_id);

INSERT OR IGNORE INTO schema_migrations(version) VALUES(4);
