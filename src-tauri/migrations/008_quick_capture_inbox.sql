BEGIN IMMEDIATE;

ALTER TABLE quick_captures ADD COLUMN updated_at TEXT;
ALTER TABLE quick_captures ADD COLUMN processed_at TEXT;

UPDATE quick_captures
SET updated_at = COALESCE(updated_at, created_at);

CREATE INDEX IF NOT EXISTS idx_quick_captures_status_updated
ON quick_captures(processed, updated_at DESC, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_quick_captures_category_updated
ON quick_captures(category, updated_at DESC, created_at DESC);

DELETE FROM global_search WHERE entity_type='quick_capture';
INSERT INTO global_search(entity_type, entity_id, title, subtitle)
SELECT
  'quick_capture',
  id,
  substr(replace(replace(content, char(13), ' '), char(10), ' '), 1, 120),
  category
FROM quick_captures;

CREATE TRIGGER IF NOT EXISTS quick_captures_search_insert
AFTER INSERT ON quick_captures BEGIN
  INSERT INTO global_search(entity_type, entity_id, title, subtitle)
  VALUES(
    'quick_capture',
    new.id,
    substr(replace(replace(new.content, char(13), ' '), char(10), ' '), 1, 120),
    new.category
  );
END;

CREATE TRIGGER IF NOT EXISTS quick_captures_search_update
AFTER UPDATE OF content, category ON quick_captures BEGIN
  DELETE FROM global_search
  WHERE entity_type='quick_capture' AND entity_id=old.id;
  INSERT INTO global_search(entity_type, entity_id, title, subtitle)
  VALUES(
    'quick_capture',
    new.id,
    substr(replace(replace(new.content, char(13), ' '), char(10), ' '), 1, 120),
    new.category
  );
END;

CREATE TRIGGER IF NOT EXISTS quick_captures_search_delete
AFTER DELETE ON quick_captures BEGIN
  DELETE FROM global_search
  WHERE entity_type='quick_capture' AND entity_id=old.id;
END;

INSERT OR IGNORE INTO schema_migrations(version) VALUES(8);

COMMIT;
