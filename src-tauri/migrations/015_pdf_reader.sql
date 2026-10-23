BEGIN IMMEDIATE;

CREATE TABLE IF NOT EXISTS literature_reading_states (
  literature_id TEXT PRIMARY KEY REFERENCES literature(id) ON DELETE CASCADE,
  current_page INTEGER NOT NULL DEFAULT 1 CHECK(current_page >= 1),
  total_pages INTEGER NOT NULL DEFAULT 0 CHECK(total_pages >= 0),
  zoom REAL NOT NULL DEFAULT 1.0 CHECK(zoom BETWEEN 0.25 AND 5.0),
  view_mode TEXT NOT NULL DEFAULT 'continuous'
    CHECK(view_mode IN ('continuous','single')),
  fit_mode TEXT NOT NULL DEFAULT 'width'
    CHECK(fit_mode IN ('width','page','custom')),
  rotation INTEGER NOT NULL DEFAULT 0 CHECK(rotation IN (0,90,180,270)),
  scroll_offset REAL NOT NULL DEFAULT 0,
  read_status TEXT NOT NULL DEFAULT 'unread'
    CHECK(read_status IN ('unread','reading','read')),
  last_opened_at TEXT,
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS literature_bookmarks (
  id TEXT PRIMARY KEY,
  literature_id TEXT NOT NULL REFERENCES literature(id) ON DELETE CASCADE,
  page_number INTEGER NOT NULL CHECK(page_number >= 1),
  label TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  UNIQUE(literature_id,page_number)
);

CREATE INDEX IF NOT EXISTS idx_literature_bookmarks_literature
ON literature_bookmarks(literature_id,page_number);

CREATE TABLE IF NOT EXISTS literature_annotations (
  id TEXT PRIMARY KEY,
  literature_id TEXT NOT NULL REFERENCES literature(id) ON DELETE CASCADE,
  page_number INTEGER NOT NULL CHECK(page_number >= 1),
  annotation_type TEXT NOT NULL DEFAULT 'note'
    CHECK(annotation_type IN ('note','quote','highlight')),
  selected_text TEXT NOT NULL DEFAULT '',
  content TEXT NOT NULL DEFAULT '',
  color TEXT NOT NULL DEFAULT 'yellow',
  position_json TEXT NOT NULL DEFAULT '{}',
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_literature_annotations_literature
ON literature_annotations(literature_id,page_number,created_at);

INSERT OR IGNORE INTO schema_migrations(version) VALUES(15);
COMMIT;
