ALTER TABLE literature ADD COLUMN author_details TEXT NOT NULL DEFAULT '[]';

UPDATE literature
SET author_details = '[]'
WHERE author_details IS NULL OR TRIM(author_details) = '';

INSERT OR IGNORE INTO schema_migrations(version, applied_at)
VALUES(7, datetime('now'));
