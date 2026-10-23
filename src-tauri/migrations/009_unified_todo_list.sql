BEGIN IMMEDIATE;

ALTER TABLE todos RENAME TO todos_legacy_v9;

CREATE TABLE todos (
  id TEXT PRIMARY KEY,
  title TEXT NOT NULL,
  pinned INTEGER NOT NULL DEFAULT 0,
  completed INTEGER NOT NULL DEFAULT 0,
  completed_at TEXT,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

INSERT INTO todos(
  id,
  title,
  pinned,
  completed,
  completed_at,
  created_at,
  updated_at
)
SELECT
  id,
  title,
  pinned,
  completed,
  completed_at,
  created_at,
  updated_at
FROM todos_legacy_v9;

DROP TABLE todos_legacy_v9;

CREATE INDEX IF NOT EXISTS idx_todos_todo
ON todos(completed, pinned DESC, created_at ASC);

CREATE INDEX IF NOT EXISTS idx_todos_done
ON todos(completed, completed_at DESC, created_at DESC);

INSERT OR IGNORE INTO schema_migrations(version) VALUES(9);

COMMIT;
