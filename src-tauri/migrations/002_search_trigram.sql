DROP TRIGGER IF EXISTS projects_search_insert;
DROP TRIGGER IF EXISTS projects_search_update;
DROP TRIGGER IF EXISTS projects_search_delete;
DROP TRIGGER IF EXISTS files_search_insert;
DROP TRIGGER IF EXISTS files_search_update;
DROP TRIGGER IF EXISTS files_search_delete;
DROP TABLE IF EXISTS global_search;

CREATE VIRTUAL TABLE global_search USING fts5(
  entity_type UNINDEXED,
  entity_id UNINDEXED,
  title,
  subtitle,
  tokenize = 'trigram',
  prefix = '2 3 4'
);

INSERT INTO global_search(entity_type, entity_id, title, subtitle)
SELECT 'project', id, name, description FROM projects;
INSERT INTO global_search(entity_type, entity_id, title, subtitle)
SELECT 'file', id, display_name, relative_path FROM managed_files;

CREATE TRIGGER projects_search_insert AFTER INSERT ON projects BEGIN
  INSERT INTO global_search(entity_type, entity_id, title, subtitle)
  VALUES('project', new.id, new.name, new.description);
END;
CREATE TRIGGER projects_search_update AFTER UPDATE OF name, description ON projects BEGIN
  DELETE FROM global_search WHERE entity_type='project' AND entity_id=old.id;
  INSERT INTO global_search(entity_type, entity_id, title, subtitle)
  VALUES('project', new.id, new.name, new.description);
END;
CREATE TRIGGER projects_search_delete AFTER DELETE ON projects BEGIN
  DELETE FROM global_search WHERE entity_type='project' AND entity_id=old.id;
END;

CREATE TRIGGER files_search_insert AFTER INSERT ON managed_files BEGIN
  INSERT INTO global_search(entity_type, entity_id, title, subtitle)
  VALUES('file', new.id, new.display_name, new.relative_path);
END;
CREATE TRIGGER files_search_update AFTER UPDATE OF display_name, relative_path ON managed_files BEGIN
  DELETE FROM global_search WHERE entity_type='file' AND entity_id=old.id;
  INSERT INTO global_search(entity_type, entity_id, title, subtitle)
  VALUES('file', new.id, new.display_name, new.relative_path);
END;
CREATE TRIGGER files_search_delete AFTER DELETE ON managed_files BEGIN
  DELETE FROM global_search WHERE entity_type='file' AND entity_id=old.id;
END;

INSERT OR IGNORE INTO schema_migrations(version) VALUES(2);
