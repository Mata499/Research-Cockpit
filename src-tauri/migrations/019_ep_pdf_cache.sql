PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS pdf_document_cache (
  literature_id TEXT PRIMARY KEY REFERENCES literature(id) ON DELETE CASCADE,
  file_size INTEGER NOT NULL DEFAULT 0,
  modified_ns INTEGER NOT NULL DEFAULT 0,
  total_pages INTEGER NOT NULL DEFAULT 0,
  has_text_layer INTEGER NOT NULL DEFAULT 0,
  indexed_pages INTEGER NOT NULL DEFAULT 0,
  index_complete INTEGER NOT NULL DEFAULT 0,
  index_source TEXT NOT NULL DEFAULT 'none' CHECK(index_source IN ('none','text','ocr')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS pdf_page_text_cache (
  literature_id TEXT NOT NULL REFERENCES literature(id) ON DELETE CASCADE,
  page_number INTEGER NOT NULL,
  source TEXT NOT NULL DEFAULT 'text' CHECK(source IN ('text','ocr')),
  content TEXT NOT NULL DEFAULT '',
  content_length INTEGER NOT NULL DEFAULT 0,
  updated_at TEXT NOT NULL DEFAULT (datetime('now')),
  PRIMARY KEY(literature_id, page_number)
);

INSERT OR IGNORE INTO schema_migrations(version, applied_at)
VALUES(19, datetime('now'));
