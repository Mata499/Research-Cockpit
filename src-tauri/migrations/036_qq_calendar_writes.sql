-- QQ CalDAV guarded writes: resource locator + server version for If-Match.
ALTER TABLE caldav_events ADD COLUMN resource_href TEXT NOT NULL DEFAULT '';
ALTER TABLE caldav_events ADD COLUMN remote_etag TEXT NOT NULL DEFAULT '';
ALTER TABLE caldav_accounts ADD COLUMN auto_sync_enabled INTEGER NOT NULL DEFAULT 1
    CHECK (auto_sync_enabled IN (0, 1));
INSERT OR IGNORE INTO schema_migrations(version) VALUES(36);
