ALTER TABLE mail_compose_drafts ADD COLUMN body_html TEXT NOT NULL DEFAULT '';

INSERT OR IGNORE INTO schema_migrations(version, applied_at)
VALUES(31, datetime('now'));
