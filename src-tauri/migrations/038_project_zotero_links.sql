-- Independent project-to-Zotero relationships; never mutate legacy literature_projects.
-- library_id is the stable numeric Zotero user library ID (not ephemeral Zotero-Server-ID).
CREATE TABLE IF NOT EXISTS zotero_library_identity (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    library_id TEXT NOT NULL CHECK (length(library_id) > 0)
);
CREATE TABLE IF NOT EXISTS project_zotero_items (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    library_id TEXT NOT NULL,
    item_key TEXT NOT NULL CHECK (length(item_key) = 8),
    linked_at TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (project_id, library_id, item_key)
);
CREATE INDEX IF NOT EXISTS idx_project_zotero_library_item ON project_zotero_items(library_id, item_key);
INSERT INTO schema_migrations(version, applied_at) VALUES (38, datetime('now'));
