ALTER TABLE literature_annotations
ADD COLUMN bookmarked INTEGER NOT NULL DEFAULT 0 CHECK(bookmarked IN (0,1));

INSERT OR IGNORE INTO schema_migrations(version, applied_at)
VALUES(28, datetime('now'));
