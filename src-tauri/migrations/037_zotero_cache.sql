-- Read-only Zotero Local API metadata cache. Source of truth remains Zotero.
-- Partition by Zotero-Server-ID on every refresh: different Zotero instances never merge.
CREATE TABLE IF NOT EXISTS zotero_cache (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    server_id TEXT NOT NULL,
    collections_json TEXT NOT NULL,
    items_json TEXT NOT NULL,
    synced_at TEXT NOT NULL
);
INSERT INTO schema_migrations(version, applied_at)
VALUES (37, datetime('now'));
