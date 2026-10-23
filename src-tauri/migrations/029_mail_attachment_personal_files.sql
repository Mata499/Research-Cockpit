ALTER TABLE mail_message_attachments
ADD COLUMN personal_file_id TEXT REFERENCES personal_files(id) ON DELETE SET NULL;

CREATE INDEX IF NOT EXISTS idx_mail_message_attachments_personal_file
ON mail_message_attachments(personal_file_id)
WHERE personal_file_id IS NOT NULL;

INSERT OR IGNORE INTO schema_migrations(version, applied_at)
VALUES(29, datetime('now'));
