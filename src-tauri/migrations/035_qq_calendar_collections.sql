-- Selected QQ CalDAV collections are local preferences, never sent as remote writes.
CREATE TABLE IF NOT EXISTS caldav_collections (
    account_id TEXT NOT NULL REFERENCES caldav_accounts(id) ON DELETE CASCADE,
    calendar_url TEXT NOT NULL,
    display_name TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0, 1)),
    is_present INTEGER NOT NULL DEFAULT 1 CHECK(is_present IN (0, 1)),
    PRIMARY KEY(account_id, calendar_url)
);
CREATE INDEX IF NOT EXISTS idx_caldav_collections_enabled
    ON caldav_collections(account_id, enabled, is_present);
INSERT OR IGNORE INTO schema_migrations(version) VALUES(35);
