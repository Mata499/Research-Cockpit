-- Opt-in, one-way QQ VTODO mirror. Do not alter unrelated local tasks.
ALTER TABLE caldav_accounts ADD COLUMN todo_sync_enabled INTEGER NOT NULL DEFAULT 0
    CHECK (todo_sync_enabled IN (0,1));
ALTER TABLE caldav_events ADD COLUMN remote_completed INTEGER CHECK(remote_completed IN (0,1));
CREATE TABLE caldav_todo_links (
    todo_id TEXT PRIMARY KEY REFERENCES todos(id) ON DELETE CASCADE,
    account_id TEXT NOT NULL REFERENCES caldav_accounts(id) ON DELETE CASCADE,
    calendar_url TEXT NOT NULL,
    remote_uid TEXT NOT NULL,
    recurrence_id TEXT NOT NULL DEFAULT '',
    due_at TEXT,
    remote_completed INTEGER CHECK(remote_completed IN (0,1)),
    UNIQUE(account_id,calendar_url,remote_uid,recurrence_id)
);
CREATE INDEX idx_caldav_todo_links_account ON caldav_todo_links(account_id,calendar_url);
-- Deleting a QQ mirror locally means "do not import again", not remote DELETE.
CREATE TABLE caldav_todo_ignored (
    account_id TEXT NOT NULL REFERENCES caldav_accounts(id) ON DELETE CASCADE,
    calendar_url TEXT NOT NULL,
    remote_uid TEXT NOT NULL,
    recurrence_id TEXT NOT NULL DEFAULT '',
    PRIMARY KEY(account_id,calendar_url,remote_uid,recurrence_id)
);
INSERT OR IGNORE INTO schema_migrations(version) VALUES(39);
