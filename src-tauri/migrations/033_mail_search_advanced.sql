DROP TRIGGER IF EXISTS mail_messages_search_insert;
DROP TRIGGER IF EXISTS mail_messages_search_update;
DROP TRIGGER IF EXISTS mail_messages_search_delete;
DROP TRIGGER IF EXISTS mail_attachments_search_insert;
DROP TRIGGER IF EXISTS mail_attachments_search_update;
DROP TRIGGER IF EXISTS mail_attachments_search_delete;
DROP TABLE IF EXISTS mail_message_search;

-- Rebuildable derived index. The canonical mail data remains in mail_messages and
-- mail_message_attachments; this table can always be regenerated from those tables.
CREATE VIRTUAL TABLE mail_message_search USING fts5(
  message_id UNINDEXED,
  account_id UNINDEXED,
  folder_id UNINDEXED,
  subject,
  sender,
  recipients,
  attachments,
  preview,
  body,
  tokenize = 'trigram',
  prefix = '2 3 4'
);

CREATE TRIGGER mail_messages_search_insert
AFTER INSERT ON mail_messages
WHEN new.remote_deleted=0 BEGIN
  INSERT INTO mail_message_search(
    message_id, account_id, folder_id, subject, sender, recipients, attachments, preview, body
  ) VALUES(
    new.id,
    new.account_id,
    new.folder_id,
    new.subject,
    trim(new.sender_name || ' ' || new.sender_email),
    new.recipients_json || ' ' || new.cc_json,
    COALESCE((
      SELECT group_concat(display_name, ' ')
      FROM mail_message_attachments
      WHERE message_id=new.id
    ), ''),
    new.preview,
    new.text_body
  );
  INSERT INTO global_search(entity_type,entity_id,title,subtitle)
  VALUES(
    'mail_message',new.id,
    CASE WHEN trim(new.subject)='' THEN '(无主题)' ELSE new.subject END,
    trim(new.sender_name || ' ' || new.sender_email || ' ' || new.preview)
  );
END;

CREATE TRIGGER mail_messages_search_update
AFTER UPDATE OF subject, sender_name, sender_email, recipients_json, cc_json, preview, text_body, remote_deleted
ON mail_messages BEGIN
  DELETE FROM mail_message_search WHERE message_id=old.id;
  DELETE FROM global_search WHERE entity_type='mail_message' AND entity_id=old.id;
  INSERT INTO mail_message_search(
    message_id, account_id, folder_id, subject, sender, recipients, attachments, preview, body
  )
  SELECT
    new.id,
    new.account_id,
    new.folder_id,
    new.subject,
    trim(new.sender_name || ' ' || new.sender_email),
    new.recipients_json || ' ' || new.cc_json,
    COALESCE((
      SELECT group_concat(display_name, ' ')
      FROM mail_message_attachments
      WHERE message_id=new.id
    ), ''),
    new.preview,
    new.text_body
  WHERE new.remote_deleted=0;
  INSERT INTO global_search(entity_type,entity_id,title,subtitle)
  SELECT
    'mail_message',new.id,
    CASE WHEN trim(new.subject)='' THEN '(无主题)' ELSE new.subject END,
    trim(new.sender_name || ' ' || new.sender_email || ' ' || new.preview)
  WHERE new.remote_deleted=0;
END;

CREATE TRIGGER mail_messages_search_delete
AFTER DELETE ON mail_messages BEGIN
  DELETE FROM mail_message_search WHERE message_id=old.id;
  DELETE FROM global_search WHERE entity_type='mail_message' AND entity_id=old.id;
END;

CREATE TRIGGER mail_attachments_search_insert
AFTER INSERT ON mail_message_attachments BEGIN
  DELETE FROM mail_message_search WHERE message_id=new.message_id;
  INSERT INTO mail_message_search(
    message_id, account_id, folder_id, subject, sender, recipients, attachments, preview, body
  )
  SELECT
    m.id,
    m.account_id,
    m.folder_id,
    m.subject,
    trim(m.sender_name || ' ' || m.sender_email),
    m.recipients_json || ' ' || m.cc_json,
    COALESCE((
      SELECT group_concat(display_name, ' ')
      FROM mail_message_attachments
      WHERE message_id=m.id
    ), ''),
    m.preview,
    m.text_body
  FROM mail_messages m
  WHERE m.id=new.message_id AND m.remote_deleted=0;
END;

CREATE TRIGGER mail_attachments_search_update
AFTER UPDATE OF display_name ON mail_message_attachments BEGIN
  DELETE FROM mail_message_search WHERE message_id=new.message_id;
  INSERT INTO mail_message_search(
    message_id, account_id, folder_id, subject, sender, recipients, attachments, preview, body
  )
  SELECT
    m.id,
    m.account_id,
    m.folder_id,
    m.subject,
    trim(m.sender_name || ' ' || m.sender_email),
    m.recipients_json || ' ' || m.cc_json,
    COALESCE((
      SELECT group_concat(display_name, ' ')
      FROM mail_message_attachments
      WHERE message_id=m.id
    ), ''),
    m.preview,
    m.text_body
  FROM mail_messages m
  WHERE m.id=new.message_id AND m.remote_deleted=0;
END;

CREATE TRIGGER mail_attachments_search_delete
AFTER DELETE ON mail_message_attachments BEGIN
  DELETE FROM mail_message_search WHERE message_id=old.message_id;
  INSERT INTO mail_message_search(
    message_id, account_id, folder_id, subject, sender, recipients, attachments, preview, body
  )
  SELECT
    m.id,
    m.account_id,
    m.folder_id,
    m.subject,
    trim(m.sender_name || ' ' || m.sender_email),
    m.recipients_json || ' ' || m.cc_json,
    COALESCE((
      SELECT group_concat(display_name, ' ')
      FROM mail_message_attachments
      WHERE message_id=m.id
    ), ''),
    m.preview,
    m.text_body
  FROM mail_messages m
  WHERE m.id=old.message_id AND m.remote_deleted=0;
END;

INSERT INTO mail_message_search(
  message_id, account_id, folder_id, subject, sender, recipients, attachments, preview, body
)
SELECT
  m.id,
  m.account_id,
  m.folder_id,
  m.subject,
  trim(m.sender_name || ' ' || m.sender_email),
  m.recipients_json || ' ' || m.cc_json,
  COALESCE((
    SELECT group_concat(display_name, ' ')
    FROM mail_message_attachments
    WHERE message_id=m.id
  ), ''),
  m.preview,
  m.text_body
FROM mail_messages m
WHERE m.remote_deleted=0;

INSERT OR IGNORE INTO schema_migrations(version, applied_at)
VALUES(33, datetime('now'));
