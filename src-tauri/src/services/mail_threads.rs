use crate::services::mail_mime;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{HashMap, HashSet};

const THREAD_REPAIR_SETTING: &str = "mail_thread_keys_v1_repaired_at";

#[derive(Debug, Clone)]
struct ThreadRepairRow {
    id: String,
    account_id: String,
    message_id: String,
    raw_headers: String,
}

fn normalized(value: &str) -> String {
    value.trim().trim_matches(['<', '>']).trim().to_string()
}

pub fn thread_key_for_message(
    connection: &Connection,
    account_id: &str,
    local_id: &str,
    message_id: &str,
    in_reply_to: &str,
    references: &[String],
) -> Result<String, String> {
    if let Some(root) = references
        .iter()
        .map(|value| normalized(value))
        .find(|value| !value.is_empty())
    {
        return Ok(root);
    }

    let parent_id = normalized(in_reply_to);
    if !parent_id.is_empty() {
        let parent_thread = connection
            .query_row(
                r#"
SELECT thread_key
FROM mail_messages
WHERE account_id=?1 AND message_id_header=?2 AND remote_deleted=0
ORDER BY updated_at DESC,id DESC
LIMIT 1
"#,
                params![account_id, parent_id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        if let Some(parent_thread) = parent_thread {
            let parent_thread = normalized(&parent_thread);
            if !parent_thread.is_empty() {
                return Ok(parent_thread);
            }
        }
        return Ok(parent_id);
    }

    let message_id = normalized(message_id);
    if !message_id.is_empty() {
        Ok(message_id)
    } else {
        Ok(format!("local:{local_id}"))
    }
}

fn resolve_existing_thread_key(
    index: usize,
    rows: &[ThreadRepairRow],
    message_lookup: &HashMap<(String, String), usize>,
    cache: &mut HashMap<usize, String>,
    visiting: &mut HashSet<usize>,
) -> String {
    if let Some(value) = cache.get(&index) {
        return value.clone();
    }
    if !visiting.insert(index) {
        return normalized(&rows[index].message_id);
    }

    let row = &rows[index];
    let (in_reply_to, references) = mail_mime::thread_headers(&row.raw_headers);
    let key = if let Some(root) = references
        .iter()
        .map(|value| normalized(value))
        .find(|value| !value.is_empty())
    {
        root
    } else {
        let parent = normalized(&in_reply_to);
        if !parent.is_empty() {
            if let Some(parent_index) =
                message_lookup.get(&(row.account_id.clone(), parent.clone()))
            {
                resolve_existing_thread_key(*parent_index, rows, message_lookup, cache, visiting)
            } else {
                parent
            }
        } else {
            let own = normalized(&row.message_id);
            if own.is_empty() {
                format!("local:{}", row.id)
            } else {
                own
            }
        }
    };
    visiting.remove(&index);
    cache.insert(index, key.clone());
    key
}

fn repair_rows(connection: &Connection, rows: Vec<ThreadRepairRow>) -> Result<usize, String> {
    let mut lookup = HashMap::new();
    for (index, row) in rows.iter().enumerate() {
        let message_id = normalized(&row.message_id);
        if !message_id.is_empty() {
            lookup
                .entry((row.account_id.clone(), message_id))
                .or_insert(index);
        }
    }

    let mut cache = HashMap::new();
    let mut changed = 0usize;
    for index in 0..rows.len() {
        let key =
            resolve_existing_thread_key(index, &rows, &lookup, &mut cache, &mut HashSet::new());
        changed += connection
            .execute(
                "UPDATE mail_messages SET thread_key=?2 WHERE id=?1 AND thread_key<>?2",
                params![rows[index].id, key],
            )
            .map_err(|error| error.to_string())?;
    }
    Ok(changed)
}

pub fn repair_existing_thread_keys(connection: &Connection) -> Result<usize, String> {
    let rows = {
        let mut statement = connection
            .prepare(
                r#"
SELECT id,account_id,message_id_header,raw_headers
FROM mail_messages
WHERE remote_deleted=0
ORDER BY account_id,created_at,id
"#,
            )
            .map_err(|error| error.to_string())?;
        let mapped = statement
            .query_map([], |row| {
                Ok(ThreadRepairRow {
                    id: row.get(0)?,
                    account_id: row.get(1)?,
                    message_id: row.get(2)?,
                    raw_headers: row.get(3)?,
                })
            })
            .map_err(|error| error.to_string())?;
        mapped
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?
    };
    repair_rows(connection, rows)
}

pub fn repair_account_thread_keys(
    connection: &Connection,
    account_id: &str,
) -> Result<usize, String> {
    let rows = {
        let mut statement = connection
            .prepare(
                r#"
SELECT id,account_id,message_id_header,raw_headers
FROM mail_messages
WHERE account_id=?1 AND remote_deleted=0
ORDER BY created_at,id
"#,
            )
            .map_err(|error| error.to_string())?;
        let mapped = statement
            .query_map(params![account_id], |row| {
                Ok(ThreadRepairRow {
                    id: row.get(0)?,
                    account_id: row.get(1)?,
                    message_id: row.get(2)?,
                    raw_headers: row.get(3)?,
                })
            })
            .map_err(|error| error.to_string())?;
        mapped
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?
    };
    repair_rows(connection, rows)
}

pub fn ensure_thread_keys_repaired(connection: &Connection) -> Result<(), String> {
    let repaired = connection
        .query_row(
            "SELECT value FROM app_settings WHERE key=?1",
            params![THREAD_REPAIR_SETTING],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    if repaired.is_some() {
        return Ok(());
    }
    repair_existing_thread_keys(connection)?;
    connection
        .execute(
            r#"
INSERT INTO app_settings(key,value,updated_at)
VALUES(?1,datetime('now'),datetime('now'))
ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at
"#,
            params![THREAD_REPAIR_SETTING],
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repair_follows_reference_root_and_in_reply_to_chain() {
        let connection = Connection::open_in_memory().expect("open database");
        connection
            .execute_batch(
                r#"
CREATE TABLE mail_messages(
  id TEXT PRIMARY KEY,
  account_id TEXT NOT NULL,
  message_id_header TEXT NOT NULL DEFAULT '',
  thread_key TEXT NOT NULL DEFAULT '',
  raw_headers TEXT NOT NULL DEFAULT '',
  remote_deleted INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);
"#,
            )
            .expect("create schema");
        connection
            .execute(
                "INSERT INTO mail_messages(id,account_id,message_id_header,thread_key,raw_headers) VALUES(?1,'a',?2,?2,?3)",
                params!["root", "root@example.com", "Message-ID: <root@example.com>"],
            )
            .expect("root");
        connection
            .execute(
                "INSERT INTO mail_messages(id,account_id,message_id_header,thread_key,raw_headers) VALUES(?1,'a',?2,?2,?3)",
                params![
                    "reply",
                    "reply@example.com",
                    "Message-ID: <reply@example.com>\r\nIn-Reply-To: <root@example.com>",
                ],
            )
            .expect("reply");
        connection
            .execute(
                "INSERT INTO mail_messages(id,account_id,message_id_header,thread_key,raw_headers) VALUES(?1,'a',?2,?2,?3)",
                params![
                    "deep",
                    "deep@example.com",
                    "Message-ID: <deep@example.com>\r\nReferences: <root@example.com> <reply@example.com>",
                ],
            )
            .expect("deep");

        assert_eq!(repair_existing_thread_keys(&connection).expect("repair"), 2);
        for id in ["root", "reply", "deep"] {
            let key: String = connection
                .query_row(
                    "SELECT thread_key FROM mail_messages WHERE id=?1",
                    params![id],
                    |row| row.get(0),
                )
                .expect("thread key");
            assert_eq!(key, "root@example.com");
        }
    }
}
