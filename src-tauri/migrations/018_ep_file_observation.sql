ALTER TABLE managed_files
ADD COLUMN observed_mtime_ns INTEGER;

INSERT OR IGNORE INTO schema_migrations(version, applied_at)
VALUES(18, datetime('now'));
