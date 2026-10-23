PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS schema_migrations (
  version INTEGER PRIMARY KEY,
  applied_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS app_settings (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL,
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS projects (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  goal TEXT NOT NULL DEFAULT '',
  description TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL DEFAULT 'active' CHECK(status IN ('active','paused','completed','cancelled')),
  priority INTEGER NOT NULL DEFAULT 3,
  pinned INTEGER NOT NULL DEFAULT 0,
  start_date TEXT,
  planned_end_date TEXT,
  current_stage_id TEXT,
  progress REAL NOT NULL DEFAULT 0,
  blocked_count INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS project_stages (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  weight REAL NOT NULL DEFAULT 1,
  position INTEGER NOT NULL,
  progress REAL NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now')),
  UNIQUE(project_id, position)
);

CREATE TABLE IF NOT EXISTS tasks (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  parent_id TEXT REFERENCES tasks(id) ON DELETE CASCADE,
  stage_id TEXT REFERENCES project_stages(id) ON DELETE SET NULL,
  title TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL DEFAULT 'not_started' CHECK(status IN ('not_started','in_progress','waiting','blocked','completed','cancelled')),
  importance TEXT NOT NULL DEFAULT 'normal' CHECK(importance IN ('low','normal','high','critical')),
  due_at TEXT,
  estimated_minutes INTEGER,
  weight REAL NOT NULL DEFAULT 1,
  progress REAL NOT NULL DEFAULT 0,
  is_focus INTEGER NOT NULL DEFAULT 0,
  focus_date TEXT,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS task_dependencies (
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  depends_on_task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  PRIMARY KEY(task_id, depends_on_task_id),
  CHECK(task_id <> depends_on_task_id)
);

CREATE TABLE IF NOT EXISTS experiments (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  title TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'planned',
  experiment_date TEXT,
  summary TEXT NOT NULL DEFAULT '',
  content_json TEXT NOT NULL DEFAULT '[]',
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS paper_chapters (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  title TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'not_started',
  outline TEXT NOT NULL DEFAULT '',
  body TEXT NOT NULL DEFAULT '',
  position INTEGER NOT NULL,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now')),
  UNIQUE(project_id, position)
);

CREATE TABLE IF NOT EXISTS paper_figures (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  chapter_id TEXT REFERENCES paper_chapters(id) ON DELETE SET NULL,
  figure_type TEXT NOT NULL DEFAULT 'figure',
  number TEXT NOT NULL DEFAULT '',
  title TEXT NOT NULL,
  file_id TEXT,
  notes TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS paper_submissions (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  journal TEXT NOT NULL,
  submitted_at TEXT,
  manuscript_version TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL DEFAULT 'preparing',
  manuscript_no TEXT NOT NULL DEFAULT '',
  portal_url TEXT NOT NULL DEFAULT '',
  notes TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS paper_revisions (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  revised_at TEXT,
  reason TEXT NOT NULL DEFAULT '',
  reviewer_comment TEXT NOT NULL DEFAULT '',
  location TEXT NOT NULL DEFAULT '',
  before_content TEXT NOT NULL DEFAULT '',
  after_content TEXT NOT NULL DEFAULT '',
  manuscript_version TEXT NOT NULL DEFAULT '',
  notes TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS managed_files (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  category TEXT NOT NULL,
  display_name TEXT NOT NULL,
  relative_path TEXT NOT NULL,
  extension TEXT NOT NULL DEFAULT '',
  size_bytes INTEGER NOT NULL DEFAULT 0,
  current_hash TEXT NOT NULL DEFAULT '',
  version_count INTEGER NOT NULL DEFAULT 0,
  modified_at TEXT NOT NULL DEFAULT (datetime('now')),
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now')),
  UNIQUE(project_id, relative_path)
);

CREATE TABLE IF NOT EXISTS file_versions (
  id TEXT PRIMARY KEY,
  file_id TEXT NOT NULL REFERENCES managed_files(id) ON DELETE CASCADE,
  version_no INTEGER NOT NULL,
  relative_path TEXT NOT NULL,
  hash TEXT NOT NULL,
  size_bytes INTEGER NOT NULL,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  UNIQUE(file_id, version_no)
);

CREATE TABLE IF NOT EXISTS literature (
  id TEXT PRIMARY KEY,
  title TEXT NOT NULL,
  first_author TEXT NOT NULL DEFAULT '',
  year INTEGER,
  reading_status TEXT NOT NULL DEFAULT 'unread' CHECK(reading_status IN ('unread','read')),
  file_path TEXT,
  note TEXT NOT NULL DEFAULT '',
  imported_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS tags (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS literature_tags (
  literature_id TEXT NOT NULL REFERENCES literature(id) ON DELETE CASCADE,
  tag_id TEXT NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
  PRIMARY KEY(literature_id, tag_id)
);

CREATE TABLE IF NOT EXISTS literature_projects (
  literature_id TEXT NOT NULL REFERENCES literature(id) ON DELETE CASCADE,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  PRIMARY KEY(literature_id, project_id)
);

CREATE TABLE IF NOT EXISTS knowledge_cards (
  id TEXT PRIMARY KEY,
  title TEXT NOT NULL,
  summary TEXT NOT NULL DEFAULT '',
  content TEXT NOT NULL DEFAULT '',
  source_literature_id TEXT REFERENCES literature(id) ON DELETE SET NULL,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS knowledge_card_tags (
  card_id TEXT NOT NULL REFERENCES knowledge_cards(id) ON DELETE CASCADE,
  tag_id TEXT NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
  PRIMARY KEY(card_id, tag_id)
);

CREATE TABLE IF NOT EXISTS knowledge_card_projects (
  card_id TEXT NOT NULL REFERENCES knowledge_cards(id) ON DELETE CASCADE,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  PRIMARY KEY(card_id, project_id)
);

CREATE TABLE IF NOT EXISTS calendar_events (
  id TEXT PRIMARY KEY,
  title TEXT NOT NULL,
  event_type TEXT NOT NULL,
  start_at TEXT NOT NULL,
  end_at TEXT,
  location TEXT NOT NULL DEFAULT '',
  notes TEXT NOT NULL DEFAULT '',
  reminder_minutes INTEGER,
  reminder_sent INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS todos (
  id TEXT PRIMARY KEY,
  title TEXT NOT NULL,
  source TEXT NOT NULL CHECK(source IN ('daily_plan','long_term')),
  plan_date TEXT,
  pinned INTEGER NOT NULL DEFAULT 0,
  completed INTEGER NOT NULL DEFAULT 0,
  completed_at TEXT,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS daily_reviews (
  id TEXT PRIMARY KEY,
  review_date TEXT NOT NULL UNIQUE,
  content TEXT NOT NULL DEFAULT '',
  completed_at TEXT,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS achievements (
  id TEXT PRIMARY KEY,
  project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
  title TEXT NOT NULL,
  summary TEXT NOT NULL DEFAULT '',
  details TEXT NOT NULL DEFAULT '',
  completed_at TEXT NOT NULL,
  created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS growth_events (
  id TEXT PRIMARY KEY,
  event_date TEXT NOT NULL,
  title TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  event_type TEXT NOT NULL,
  entity_id TEXT,
  created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS countdowns (
  id TEXT PRIMARY KEY,
  title TEXT NOT NULL,
  target_date TEXT NOT NULL,
  position INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS quick_captures (
  id TEXT PRIMARY KEY,
  content TEXT NOT NULL,
  category TEXT NOT NULL,
  processed INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS notifications (
  id TEXT PRIMARY KEY,
  title TEXT NOT NULL,
  body TEXT NOT NULL DEFAULT '',
  category TEXT NOT NULL DEFAULT 'system',
  is_read INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS trash_items (
  id TEXT PRIMARY KEY,
  entity_type TEXT NOT NULL,
  entity_id TEXT NOT NULL,
  title TEXT NOT NULL,
  original_location TEXT NOT NULL DEFAULT '',
  payload_json TEXT NOT NULL,
  deleted_at TEXT NOT NULL DEFAULT (datetime('now')),
  purge_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_projects_status_sort ON projects(status, pinned DESC, blocked_count DESC, planned_end_date, priority DESC, updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_projects_updated ON projects(updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_stages_project_position ON project_stages(project_id, position);
CREATE INDEX IF NOT EXISTS idx_tasks_project_status_due ON tasks(project_id, status, due_at, importance);
CREATE INDEX IF NOT EXISTS idx_tasks_project_stage ON tasks(project_id, stage_id, status);
CREATE INDEX IF NOT EXISTS idx_tasks_focus ON tasks(focus_date, is_focus, status);
CREATE INDEX IF NOT EXISTS idx_tasks_parent ON tasks(parent_id);
CREATE INDEX IF NOT EXISTS idx_dependencies_task ON task_dependencies(task_id);
CREATE INDEX IF NOT EXISTS idx_dependencies_prereq ON task_dependencies(depends_on_task_id);
CREATE INDEX IF NOT EXISTS idx_experiments_project_date ON experiments(project_id, experiment_date DESC, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_chapters_project_position ON paper_chapters(project_id, position);
CREATE INDEX IF NOT EXISTS idx_files_project_category_modified ON managed_files(project_id, category, modified_at DESC);
CREATE INDEX IF NOT EXISTS idx_versions_file_created ON file_versions(file_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_literature_imported ON literature(imported_at DESC);
CREATE INDEX IF NOT EXISTS idx_literature_year ON literature(year DESC);
CREATE INDEX IF NOT EXISTS idx_literature_status ON literature(reading_status, imported_at DESC);
CREATE INDEX IF NOT EXISTS idx_cards_updated ON knowledge_cards(updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_events_date ON calendar_events(start_at, end_at);
CREATE INDEX IF NOT EXISTS idx_todos_active ON todos(completed, source, plan_date, pinned DESC, created_at);
CREATE INDEX IF NOT EXISTS idx_todos_completed ON todos(completed, completed_at DESC);
CREATE INDEX IF NOT EXISTS idx_reviews_date ON daily_reviews(review_date);
CREATE INDEX IF NOT EXISTS idx_achievements_completed ON achievements(completed_at DESC);
CREATE INDEX IF NOT EXISTS idx_growth_year ON growth_events(event_date, event_type);
CREATE INDEX IF NOT EXISTS idx_notifications_read_time ON notifications(is_read, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_trash_purge ON trash_items(purge_at, deleted_at DESC);

CREATE VIRTUAL TABLE IF NOT EXISTS global_search USING fts5(
  entity_type UNINDEXED,
  entity_id UNINDEXED,
  title,
  subtitle,
  tokenize = 'trigram',
  prefix = '2 3 4'
);

CREATE TRIGGER IF NOT EXISTS projects_search_insert AFTER INSERT ON projects BEGIN
  INSERT INTO global_search(entity_type, entity_id, title, subtitle) VALUES('project', new.id, new.name, new.description);
END;
CREATE TRIGGER IF NOT EXISTS projects_search_update AFTER UPDATE OF name, description ON projects BEGIN
  DELETE FROM global_search WHERE entity_type='project' AND entity_id=old.id;
  INSERT INTO global_search(entity_type, entity_id, title, subtitle) VALUES('project', new.id, new.name, new.description);
END;
CREATE TRIGGER IF NOT EXISTS projects_search_delete AFTER DELETE ON projects BEGIN
  DELETE FROM global_search WHERE entity_type='project' AND entity_id=old.id;
END;

CREATE TRIGGER IF NOT EXISTS files_search_insert AFTER INSERT ON managed_files BEGIN
  INSERT INTO global_search(entity_type, entity_id, title, subtitle) VALUES('file', new.id, new.display_name, new.relative_path);
END;
CREATE TRIGGER IF NOT EXISTS files_search_update AFTER UPDATE OF display_name, relative_path ON managed_files BEGIN
  DELETE FROM global_search WHERE entity_type='file' AND entity_id=old.id;
  INSERT INTO global_search(entity_type, entity_id, title, subtitle) VALUES('file', new.id, new.display_name, new.relative_path);
END;
CREATE TRIGGER IF NOT EXISTS files_search_delete AFTER DELETE ON managed_files BEGIN
  DELETE FROM global_search WHERE entity_type='file' AND entity_id=old.id;
END;

INSERT OR IGNORE INTO schema_migrations(version) VALUES(1);
INSERT OR IGNORE INTO app_settings(key, value) VALUES
  ('theme', 'light'),
  ('font_size', 'medium'),
  ('review_reminder_enabled', 'false'),
  ('review_reminder_time', '22:00'),
  ('backup_mode', 'manual'),
  ('backup_location', '');
