use crate::db::DbPool;
use rusqlite::{params, Connection, OptionalExtension};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub const LITERATURE_UNCATEGORIZED: &str = "未分类";
const LITERATURE_STORAGE_LAYOUT_VERSION: &str = "2";
const WINDOWS_RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "CLOCK$", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7",
    "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8",
];

pub fn validate_component(raw: &str, kind: &str) -> Result<String, String> {
    let value = raw.trim();
    if value.is_empty() {
        return Err(format!("{kind}不能为空"));
    }
    if value == "." || value == ".." {
        return Err(format!("{kind}不能使用 . 或 .."));
    }
    if value.ends_with('.') || value.ends_with(' ') {
        return Err(format!("{kind}不能以句点或空格结尾"));
    }
    if value.chars().any(|ch| {
        ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
    }) {
        return Err(format!(
            "{kind}包含 Windows 不允许的字符：< > : \" / \\ | ? *"
        ));
    }
    let stem = value
        .split('.')
        .next()
        .unwrap_or(value)
        .to_ascii_uppercase();
    let reserved = WINDOWS_RESERVED.contains(&stem.as_str())
        || (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem[3..]
                .parse::<u8>()
                .is_ok_and(|number| (1..=9).contains(&number));
    if reserved {
        return Err(format!("{kind}使用了 Windows 保留名称：{value}"));
    }
    if value.encode_utf16().count() > 96 {
        return Err(format!("{kind}过长，请控制在 96 个 UTF-16 字符以内"));
    }
    Ok(value.to_string())
}

pub fn project_category_storage_name(
    connection: &Connection,
    project_id: &str,
    category: &str,
) -> Result<String, String> {
    if category == "literature" {
        return Ok("文献资料".to_string());
    }
    connection
        .query_row(
            "SELECT storage_name FROM project_file_categories
             WHERE project_id=?1 AND category_key=?2",
            params![project_id, category],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "文件分类不存在或已被删除".to_string())
}

pub fn project_storage_name(name: &str, project_id: &str) -> Result<String, String> {
    let safe_name = validate_component(name, "项目名称")?;
    let short_id = project_id
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .take(8)
        .collect::<String>();
    let short_id = if short_id.is_empty() {
        "project"
    } else {
        short_id.as_str()
    };
    let suffix = format!(" [{short_id}]");
    let max_name_units = 110usize.saturating_sub(suffix.encode_utf16().count());
    let mut clipped = String::new();
    let mut units = 0;
    for ch in safe_name.chars() {
        let next = ch.len_utf16();
        if units + next > max_name_units {
            break;
        }
        clipped.push(ch);
        units += next;
    }
    let clipped = clipped.trim_end_matches([' ', '.']);
    Ok(format!("{clipped}{suffix}"))
}

pub fn project_root(root: &Path, storage_name: &str) -> PathBuf {
    root.join("projects").join(storage_name)
}

pub fn project_category_dir(
    connection: &Connection,
    root: &Path,
    storage_name: &str,
    project_id: &str,
    category: &str,
) -> Result<PathBuf, String> {
    let directory = project_category_storage_name(connection, project_id, category)?;
    Ok(project_root(root, storage_name).join(directory))
}

pub fn ensure_project_layout(root: &Path, storage_name: &str) -> Result<PathBuf, String> {
    let project_root = project_root(root, storage_name);
    fs::create_dir_all(&project_root).map_err(|error| error.to_string())?;
    fs::create_dir_all(project_root.join(".g-research").join("versions"))
        .map_err(|error| error.to_string())?;
    Ok(project_root)
}

pub fn literature_root(root: &Path) -> PathBuf {
    root.join("knowledge").join("literature")
}

pub fn literature_uncategorized_dir(root: &Path) -> PathBuf {
    literature_root(root).join(LITERATURE_UNCATEGORIZED)
}

pub fn ensure_literature_layout(root: &Path) -> Result<(), String> {
    fs::create_dir_all(literature_uncategorized_dir(root)).map_err(|error| error.to_string())
}

pub fn project_storage_name_from_db(
    connection: &Connection,
    project_id: &str,
) -> Result<String, String> {
    let row: Option<(String, String)> = connection
        .query_row(
            "SELECT name,storage_name FROM projects WHERE id=?1",
            params![project_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let (name, stored) = row.ok_or_else(|| "项目不存在".to_string())?;
    if stored.trim().is_empty() {
        project_storage_name(&name, project_id)
    } else {
        validate_component(&stored, "项目目录名称")
    }
}

pub fn folder_parent_path(
    connection: &Connection,
    root: &Path,
    parent_id: Option<&str>,
) -> Result<PathBuf, String> {
    match parent_id {
        Some(parent_id) => folder_path(connection, root, Some(parent_id)),
        None => Ok(literature_root(root)),
    }
}

pub fn folder_path(
    connection: &Connection,
    root: &Path,
    folder_id: Option<&str>,
) -> Result<PathBuf, String> {
    let Some(folder_id) = folder_id else {
        return Ok(literature_uncategorized_dir(root));
    };
    let mut chain = Vec::new();
    let mut cursor = Some(folder_id.to_string());
    let mut depth = 0;
    while let Some(id) = cursor {
        depth += 1;
        if depth > 32 {
            return Err("文献文件夹层级超过 32 层或存在循环".into());
        }
        let row: Option<(String, Option<String>, String)> = connection
            .query_row(
                "SELECT name,parent_id,storage_name FROM literature_folders WHERE id=?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        let (name, parent, storage_name) = row.ok_or_else(|| "文献文件夹不存在".to_string())?;
        let component = if storage_name.trim().is_empty() {
            name
        } else {
            storage_name
        };
        chain.push(validate_component(&component, "文献文件夹名称")?);
        cursor = parent;
    }
    chain.reverse();
    let mut path = literature_root(root);
    for component in chain {
        path = path.join(component);
    }
    Ok(path)
}

pub fn initialize_storage_names(root: &Path, pool: &DbPool) -> Result<(), String> {
    ensure_literature_layout(root)?;
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;

    let projects = {
        let mut statement = transaction
            .prepare("SELECT id,name,storage_name FROM projects")
            .map_err(|error| error.to_string())?;
        let projects = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        projects
    };
    for (id, name, stored) in projects {
        let storage_name = if stored.trim().is_empty() {
            project_storage_name(&name, &id)?
        } else {
            validate_component(&stored, "项目目录名称")?
        };
        transaction
            .execute(
                "UPDATE projects SET storage_name=?2 WHERE id=?1",
                params![id, storage_name],
            )
            .map_err(|error| error.to_string())?;
    }

    let folders = {
        let mut statement = transaction
            .prepare("SELECT id,name,storage_name FROM literature_folders")
            .map_err(|error| error.to_string())?;
        let folders = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        folders
    };
    for (id, name, stored) in folders {
        let storage_name = if stored.trim().is_empty() {
            validate_component(&name, "文献文件夹名称")?
        } else {
            validate_component(&stored, "文献文件夹名称")?
        };
        transaction
            .execute(
                "UPDATE literature_folders SET storage_name=?2 WHERE id=?1",
                params![id, storage_name],
            )
            .map_err(|error| error.to_string())?;
    }
    transaction.commit().map_err(|error| error.to_string())
}

pub fn physical_storage_reconcile_needed(pool: &DbPool) -> Result<bool, String> {
    setting_version_differs(pool, "physical_storage_layout_version", "1")
}

pub fn literature_storage_reconcile_needed(pool: &DbPool) -> Result<bool, String> {
    setting_version_differs(
        pool,
        "literature_storage_layout_version",
        LITERATURE_STORAGE_LAYOUT_VERSION,
    )
}

pub fn mark_literature_storage_reconciled(pool: &DbPool) -> Result<(), String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    connection
        .execute(
            "INSERT INTO app_settings(key,value,updated_at) \
             VALUES('literature_storage_layout_version',?1,datetime('now')) \
             ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=datetime('now')",
            params![LITERATURE_STORAGE_LAYOUT_VERSION],
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn setting_version_differs(pool: &DbPool, key: &str, expected: &str) -> Result<bool, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    let value: Option<String> = connection
        .query_row(
            "SELECT value FROM app_settings WHERE key=?1",
            params![key],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    Ok(value.as_deref() != Some(expected))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_chinese_and_rejects_windows_invalid_names() {
        assert_eq!(
            validate_component("柔性传感器", "文件夹").unwrap(),
            "柔性传感器"
        );
        assert!(validate_component("CON", "文件夹").is_err());
        assert!(validate_component("实验:数据", "文件夹").is_err());
        assert!(validate_component("../资料", "文件夹").is_err());
        assert!(validate_component("资料.", "文件夹").is_err());
    }

    #[test]
    fn project_directory_keeps_readable_name_and_short_id() {
        let name =
            project_storage_name("阻燃传感器", "07922034-0151-4338-aa4a-b31d7f097e76").unwrap();
        assert_eq!(name, "阻燃传感器 [07922034]");
    }
    #[test]
    fn root_literature_folder_is_created_beside_uncategorized() {
        let temporary = tempfile::tempdir().expect("create temporary directory");
        let connection = Connection::open_in_memory().expect("open in-memory database");
        connection
            .execute_batch(
                "CREATE TABLE literature_folders(                   id TEXT PRIMARY KEY,                   name TEXT NOT NULL,                   parent_id TEXT,                   storage_name TEXT NOT NULL DEFAULT ''                 );",
            )
            .expect("create folder table");

        let parent = folder_parent_path(&connection, temporary.path(), None)
            .expect("resolve root folder parent");
        assert_eq!(parent, literature_root(temporary.path()));
        assert_ne!(parent, literature_uncategorized_dir(temporary.path()));
    }

    #[test]
    fn uncategorized_literature_still_uses_uncategorized_directory() {
        let temporary = tempfile::tempdir().expect("create temporary directory");
        let connection = Connection::open_in_memory().expect("open in-memory database");
        let path = folder_path(&connection, temporary.path(), None)
            .expect("resolve uncategorized literature path");
        assert_eq!(path, literature_uncategorized_dir(temporary.path()));
    }
}
