CREATE TABLE IF NOT EXISTS project_file_categories (
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  category_key TEXT NOT NULL,
  display_name TEXT NOT NULL,
  storage_name TEXT NOT NULL,
  position INTEGER NOT NULL DEFAULT 0,
  is_hidden INTEGER NOT NULL DEFAULT 0 CHECK(is_hidden IN (0,1)),
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now')),
  PRIMARY KEY(project_id, category_key)
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_project_file_categories_name
ON project_file_categories(project_id, display_name COLLATE NOCASE);

CREATE UNIQUE INDEX IF NOT EXISTS idx_project_file_categories_storage
ON project_file_categories(project_id, storage_name COLLATE NOCASE);

CREATE INDEX IF NOT EXISTS idx_project_file_categories_order
ON project_file_categories(project_id, is_hidden, position, display_name COLLATE NOCASE, category_key);

WITH legacy_categories(project_id, category_key) AS (
  SELECT DISTINCT project_id, category
  FROM managed_files
  WHERE category <> 'literature'
  UNION
  SELECT DISTINCT project_id, category
  FROM project_file_folders
  WHERE category <> 'literature'
)
INSERT OR IGNORE INTO project_file_categories(
  project_id,category_key,display_name,storage_name,position,is_hidden
)
SELECT
  project_id,
  category_key,
  CASE category_key
    WHEN 'project_materials' THEN '项目材料'
    WHEN 'experiment_data' THEN '实验数据'
    WHEN 'code_models' THEN '代码与模型'
    WHEN 'figures' THEN '图表'
    WHEN 'manuscripts' THEN '论文'
    WHEN 'presentations' THEN '汇报材料'
    WHEN 'other' THEN '其他'
    ELSE category_key
  END,
  CASE category_key
    WHEN 'project_materials' THEN '项目材料'
    WHEN 'experiment_data' THEN '实验数据'
    WHEN 'code_models' THEN '代码与模型'
    WHEN 'figures' THEN '图表'
    WHEN 'manuscripts' THEN '论文'
    WHEN 'presentations' THEN '汇报材料'
    WHEN 'other' THEN '其他'
    ELSE category_key
  END,
  CASE category_key
    WHEN 'project_materials' THEN 10
    WHEN 'experiment_data' THEN 20
    WHEN 'code_models' THEN 30
    WHEN 'figures' THEN 40
    WHEN 'manuscripts' THEN 50
    WHEN 'presentations' THEN 60
    WHEN 'other' THEN 70
    ELSE 100
  END,
  0
FROM legacy_categories;

-- Competition attachments still use the legacy category keys internally.  Keep these
-- categories available to the storage layer without exposing empty defaults in the UI.
INSERT OR IGNORE INTO project_file_categories(
  project_id,category_key,display_name,storage_name,position,is_hidden
)
SELECT id,'code_models','__竞赛代码附件','竞赛代码附件',900,1 FROM projects;

INSERT OR IGNORE INTO project_file_categories(
  project_id,category_key,display_name,storage_name,position,is_hidden
)
SELECT id,'project_materials','__竞赛证书附件','竞赛证书附件',910,1 FROM projects;

INSERT OR IGNORE INTO schema_migrations(version, applied_at)
VALUES(22, datetime('now'));
