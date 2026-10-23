BEGIN IMMEDIATE;

CREATE TABLE IF NOT EXISTS mail_records (
  id TEXT PRIMARY KEY,
  subject TEXT NOT NULL CHECK(length(trim(subject)) BETWEEN 1 AND 300),
  direction TEXT NOT NULL CHECK(direction IN ('incoming','outgoing')),
  status TEXT NOT NULL CHECK(status IN ('needs_reply','waiting_reply','draft','completed','archived')),
  contact_name TEXT NOT NULL DEFAULT '',
  contact_email TEXT NOT NULL DEFAULT '',
  cc_emails TEXT NOT NULL DEFAULT '[]',
  mail_date TEXT NOT NULL,
  follow_up_at TEXT,
  follow_up_sent INTEGER NOT NULL DEFAULT 0 CHECK(follow_up_sent IN (0,1)),
  important INTEGER NOT NULL DEFAULT 0 CHECK(important IN (0,1)),
  summary TEXT NOT NULL DEFAULT '',
  body TEXT NOT NULL DEFAULT '',
  project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
  thread_key TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_mail_records_status_date
ON mail_records(status, mail_date DESC);

CREATE INDEX IF NOT EXISTS idx_mail_records_project
ON mail_records(project_id, mail_date DESC);

CREATE INDEX IF NOT EXISTS idx_mail_records_follow_up
ON mail_records(follow_up_sent, follow_up_at)
WHERE follow_up_at IS NOT NULL;

CREATE TABLE IF NOT EXISTS mail_attachments (
  id TEXT PRIMARY KEY,
  mail_id TEXT NOT NULL REFERENCES mail_records(id) ON DELETE CASCADE,
  display_name TEXT NOT NULL,
  relative_path TEXT NOT NULL UNIQUE,
  size_bytes INTEGER NOT NULL DEFAULT 0 CHECK(size_bytes >= 0),
  created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_mail_attachments_mail
ON mail_attachments(mail_id, created_at);

CREATE TABLE IF NOT EXISTS mail_templates (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  category TEXT NOT NULL DEFAULT 'general',
  subject TEXT NOT NULL DEFAULT '',
  body TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

INSERT OR IGNORE INTO mail_templates(id,name,category,subject,body) VALUES
  ('mail-template-submission','投稿咨询','submission','关于稿件/研究工作的咨询','尊敬的老师/编辑：

您好！

我想就以下事项向您咨询：


感谢您的时间，期待您的回复。

此致
敬礼'),
  ('mail-template-review','审稿回复','review','关于审稿意见的回复','尊敬的编辑和审稿人：

感谢您对稿件提出的宝贵意见。我们已逐条核对并完成修改，主要调整如下：

1. 
2. 

再次感谢您的审阅。'),
  ('mail-template-followup','合作跟进','collaboration','关于合作事项的后续确认','您好！

想跟进确认一下我们此前讨论的合作事项：


如您方便，烦请告知当前进展或下一步安排。谢谢！');


DELETE FROM global_search WHERE entity_type='mail';
INSERT INTO global_search(entity_type, entity_id, title, subtitle)
SELECT
  'mail',
  id,
  subject,
  trim(contact_name || ' ' || contact_email || ' ' || summary)
FROM mail_records;

CREATE TRIGGER IF NOT EXISTS mail_records_search_insert
AFTER INSERT ON mail_records BEGIN
  INSERT INTO global_search(entity_type, entity_id, title, subtitle)
  VALUES(
    'mail',
    new.id,
    new.subject,
    trim(new.contact_name || ' ' || new.contact_email || ' ' || new.summary)
  );
END;

CREATE TRIGGER IF NOT EXISTS mail_records_search_update
AFTER UPDATE OF subject, contact_name, contact_email, summary ON mail_records BEGIN
  DELETE FROM global_search
  WHERE entity_type='mail' AND entity_id=old.id;
  INSERT INTO global_search(entity_type, entity_id, title, subtitle)
  VALUES(
    'mail',
    new.id,
    new.subject,
    trim(new.contact_name || ' ' || new.contact_email || ' ' || new.summary)
  );
END;

CREATE TRIGGER IF NOT EXISTS mail_records_search_delete
AFTER DELETE ON mail_records BEGIN
  DELETE FROM global_search
  WHERE entity_type='mail' AND entity_id=old.id;
END;

INSERT OR IGNORE INTO app_settings(key,value) VALUES
  ('mail_default_sender_name',''),
  ('mail_default_sender_email','');

INSERT OR IGNORE INTO schema_migrations(version) VALUES(12);

COMMIT;
