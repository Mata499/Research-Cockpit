-- A successful CalDAV PUT can precede visibility via QQ REPORT and other clients.
-- Track unconfirmed writes so stale REPORT snapshots do not silently undo Done/Todo.
CREATE TABLE caldav_todo_pending_writes (
    todo_id TEXT PRIMARY KEY REFERENCES caldav_todo_links(todo_id) ON DELETE CASCADE,
    expected_completed INTEGER NOT NULL CHECK(expected_completed IN (0,1)),
    prior_etag TEXT NOT NULL,
    submitted_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);
INSERT OR IGNORE INTO schema_migrations(version) VALUES(40);
