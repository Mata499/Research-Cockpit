use crate::{models::LocateResult, services::storage, state::AppState};
use rusqlite::{params, Connection, OptionalExtension};
use std::{collections::HashSet, path::Path};
use tauri::State;

const NOT_FOUND: &str = "未找到该条目，可能已被删除";

/// Encode one URL path segment or query value, including UTF-8 bytes.
fn encode_component(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            encoded.push(char::from(HEX[(byte >> 4) as usize]));
            encoded.push(char::from(HEX[(byte & 15) as usize]));
        }
    }
    encoded
}

fn disk_path(root: &Path, relative: &str) -> Result<String, String> {
    storage::resolve_relative(root, relative)
        .map(|path| path.display().to_string())
        .map_err(|error| format!("条目磁盘路径无效：{error}"))
}

#[derive(Clone, Copy)]
enum FolderScope<'a> {
    Project {
        project_id: &'a str,
        category: &'a str,
    },
    Personal,
    Competition(&'a str),
    Literature,
}

/// Follow the same 32-level limit as the file path helpers. Check every
/// ancestor's owner, since a foreign folder can also appear above the leaf.
fn folder_parts(
    conn: &Connection,
    folder_id: Option<&str>,
    scope: FolderScope<'_>,
) -> Result<Vec<String>, String> {
    let mut parts = Vec::new();
    let mut seen = HashSet::new();
    let mut cursor = folder_id.map(str::to_owned);
    while let Some(id) = cursor {
        if parts.len() >= 32 || !seen.insert(id.clone()) {
            return Err("文件夹层级超过 32 层或存在循环".into());
        }
        let read_folder = |row: &rusqlite::Row<'_>| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        };
        let row = match scope {
            FolderScope::Project {
                project_id,
                category,
            } => conn.query_row(
                "SELECT name,parent_id FROM project_file_folders \
                 WHERE id=?1 AND project_id=?2 AND category=?3",
                params![id, project_id, category],
                read_folder,
            ),
            FolderScope::Personal => conn.query_row(
                "SELECT name,parent_id FROM personal_file_folders WHERE id=?1",
                params![id],
                read_folder,
            ),
            FolderScope::Competition(competition_id) => conn.query_row(
                "SELECT name,parent_id FROM competition_file_folders \
                 WHERE id=?1 AND competition_id=?2",
                params![id, competition_id],
                read_folder,
            ),
            FolderScope::Literature => conn.query_row(
                "SELECT name,parent_id FROM literature_folders WHERE id=?1",
                params![id],
                read_folder,
            ),
        }
        .optional()
        .map_err(|error| error.to_string())?;
        let (name, parent_id) = row.ok_or_else(|| "文件夹不存在或层级归属不一致".to_string())?;
        parts.push(name);
        cursor = parent_id;
    }
    parts.reverse();
    Ok(parts)
}

fn located(kind: &str, title: String, parts: Vec<String>, action: String) -> LocateResult {
    LocateResult {
        found: true,
        kind: kind.into(),
        title,
        where_parts: parts,
        action_path: action,
        disk_path: None,
        relative_path: None,
    }
}

fn with_disk_path(
    mut result: LocateResult,
    root: &Path,
    relative: Option<String>,
) -> Result<LocateResult, String> {
    result.disk_path = relative
        .as_deref()
        .map(|path| disk_path(root, path))
        .transpose()?;
    result.relative_path = relative;
    Ok(result)
}

fn append_folder(action: &mut String, folder_id: Option<&str>) {
    if let Some(folder_id) = folder_id {
        action.push_str("&folder=");
        action.push_str(&encode_component(folder_id));
    }
}

/// Read the stored relative path rather than deriving it from display names.
fn locate_project_file(
    conn: &Connection,
    root: &Path,
    id: &str,
) -> Result<Option<LocateResult>, String> {
    let row = conn
        .query_row(
            "SELECT f.display_name,f.relative_path,f.category,f.project_id,p.name,\
                    COALESCE(c.display_name,f.category),f.folder_id \
             FROM managed_files f \
             JOIN projects p ON p.id=f.project_id \
             LEFT JOIN project_file_categories c \
                    ON c.project_id=f.project_id AND c.category_key=f.category \
             WHERE f.id=?1",
            params![id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, Option<String>>(6)?,
                ))
            },
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let Some((name, relative, category, project_id, project_name, category_label, folder_id)) = row
    else {
        return Ok(None);
    };
    let mut parts = vec![project_name, format!("文件 · {category_label}")];
    parts.extend(folder_parts(
        conn,
        folder_id.as_deref(),
        FolderScope::Project {
            project_id: &project_id,
            category: &category,
        },
    )?);
    let mut action = format!(
        "/projects/{}?tab=files&category={}",
        encode_component(&project_id),
        encode_component(&category)
    );
    append_folder(&mut action, folder_id.as_deref());
    action.push_str(&format!("&file={}", encode_component(id)));
    with_disk_path(
        located("project_file", name, parts, action),
        root,
        Some(relative),
    )
    .map(Some)
}

fn locate_personal_file(
    conn: &Connection,
    root: &Path,
    id: &str,
) -> Result<Option<LocateResult>, String> {
    let row = conn
        .query_row(
            "SELECT display_name,relative_path,folder_id FROM personal_files WHERE id=?1",
            params![id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let Some((name, relative, folder_id)) = row else {
        return Ok(None);
    };
    let mut parts = vec!["个人文件".into()];
    parts.extend(folder_parts(
        conn,
        folder_id.as_deref(),
        FolderScope::Personal,
    )?);
    let mut action = format!("/personal-files?file={}", encode_component(id));
    append_folder(&mut action, folder_id.as_deref());
    with_disk_path(
        located("personal_file", name, parts, action),
        root,
        Some(relative),
    )
    .map(Some)
}

fn locate_competition_file(
    conn: &Connection,
    root: &Path,
    id: &str,
) -> Result<Option<LocateResult>, String> {
    let row = conn
        .query_row(
            "SELECT f.display_name,f.relative_path,f.file_role,c.name,c.id,f.folder_id \
         FROM competition_files f JOIN project_competitions c ON c.id=f.competition_id \
         WHERE f.id=?1",
            params![id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                ))
            },
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let Some((name, relative, role, competition_name, competition_id, folder_id)) = row else {
        return Ok(None);
    };
    if role != "code" && folder_id.is_some() {
        return Err("竞赛证书的文件夹归属无效".into());
    }
    let role_label = if role == "certificate" {
        "证书"
    } else {
        "代码"
    };
    let mut parts = vec![competition_name, format!("竞赛 · {role_label}")];
    parts.extend(folder_parts(
        conn,
        folder_id.as_deref(),
        FolderScope::Competition(&competition_id),
    )?);
    let mut action = format!(
        "/competitions?competition={}&role={}",
        encode_component(&competition_id),
        encode_component(&role)
    );
    append_folder(&mut action, folder_id.as_deref());
    action.push_str(&format!("&file={}", encode_component(id)));
    with_disk_path(
        located("competition_file", name, parts, action),
        root,
        Some(relative),
    )
    .map(Some)
}

fn literature_location(
    conn: &Connection,
    kind: &str,
    title: String,
    folder_id: Option<String>,
    action: String,
) -> Result<LocateResult, String> {
    let mut parts = vec!["知识库".into()];
    parts.extend(folder_parts(
        conn,
        folder_id.as_deref(),
        FolderScope::Literature,
    )?);
    parts.push(title.clone());
    Ok(located(kind, title, parts, action))
}

/// Resolve current entity rows, never a possibly stale full-text search row.
fn locate_entity_in_connection(
    conn: &Connection,
    root: &Path,
    entity_type: &str,
    entity_id: &str,
) -> Result<LocateResult, String> {
    let entity_type = entity_type.trim();
    let entity_id = entity_id.trim();
    let encoded_id = encode_component(entity_id);
    let result = match entity_type {
        "project_file" => locate_project_file(conn, root, entity_id)?,
        "personal_file" => locate_personal_file(conn, root, entity_id)?,
        "competition_file" => locate_competition_file(conn, root, entity_id)?,
        "project" => conn.query_row(
            "SELECT name FROM projects WHERE id=?1", params![entity_id],
            |row| row.get::<_, String>(0),
        ).optional().map_err(|error| error.to_string())?.map(|name| {
            located("project", name.clone(), vec![name], format!("/projects/{encoded_id}"))
        }),
        "task" | "experiment" => {
            let (sql, label, tab, parameter) = if entity_type == "task" {
                ("SELECT t.title,p.name,p.id FROM tasks t JOIN projects p ON p.id=t.project_id WHERE t.id=?1",
                 "任务", "tasks", "task")
            } else {
                ("SELECT e.title,p.name,p.id FROM experiments e JOIN projects p ON p.id=e.project_id WHERE e.id=?1",
                 "实验记录", "experiments", "experiment")
            };
            conn.query_row(sql, params![entity_id], |row| Ok((row.get::<_, String>(0)?,
                row.get::<_, String>(1)?, row.get::<_, String>(2)?)))
                .optional().map_err(|error| error.to_string())?
                .map(|(title, project_name, project_id)| located(
                    entity_type, title.clone(), vec![project_name, format!("{label} · {title}")],
                    format!("/projects/{}?tab={tab}&{parameter}={encoded_id}", encode_component(&project_id)),
                ))
        }
        "knowledge_card" => conn.query_row(
            "SELECT title FROM knowledge_cards WHERE id=?1", params![entity_id],
            |row| row.get::<_, String>(0),
        ).optional().map_err(|error| error.to_string())?.map(|title| located(
            "knowledge_card", title.clone(), vec!["知识库".into(), format!("知识卡片 · {title}")],
            format!("/knowledge?card={encoded_id}"),
        )),
        "literature" => conn.query_row(
            "SELECT title,folder_id FROM literature WHERE id=?1", params![entity_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
        ).optional().map_err(|error| error.to_string())?
            .map(|(title, folder)| literature_location(conn, entity_type,
                title, folder, format!("/knowledge/{encoded_id}/read"))).transpose()?,
        "pdf_text" => {
            let (literature_id, page) = entity_id.rsplit_once(':').ok_or_else(|| NOT_FOUND.to_string())?;
            let page_number = page.parse::<i64>().ok().filter(|page_number| *page_number > 0)
                .filter(|page_number| page_number.to_string() == page)
                .ok_or_else(|| NOT_FOUND.to_string())?;
            conn.query_row(
                "SELECT l.title,l.folder_id FROM pdf_page_text_cache p \
                 JOIN literature l ON l.id=p.literature_id \
                 WHERE p.literature_id=?1 AND p.page_number=?2 AND trim(p.content)<>''",
                params![literature_id, page_number],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
            ).optional().map_err(|error| error.to_string())?
                .map(|(title, folder)| literature_location(conn, entity_type,
                    format!("{title} · 第 {page_number} 页"), folder,
                    format!("/knowledge/{}/read?page={page_number}", encode_component(literature_id))))
                .transpose()?
        }
        "pdf_annotation" => conn.query_row(
            "SELECT CASE \
               WHEN trim(a.selected_text)<>'' THEN substr(replace(replace(a.selected_text,char(10),' '),char(13),' '),1,120) \
               WHEN trim(a.content)<>'' THEN substr(replace(replace(a.content,char(10),' '),char(13),' '),1,120) \
               ELSE l.title || ' · 第 ' || a.page_number || ' 页批注' END, \
             l.title,a.page_number,l.folder_id,a.literature_id \
             FROM literature_annotations a JOIN literature l ON l.id=a.literature_id WHERE a.id=?1",
            params![entity_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)?,
                      row.get::<_, Option<String>>(3)?, row.get::<_, String>(4)?)),
        ).optional().map_err(|error| error.to_string())?
            .map(|(title, literature_title, page, folder, literature_id)| {
                let mut result = literature_location(conn, entity_type,
                    format!("{literature_title} · 第 {page} 页批注"), folder,
                    format!("/knowledge/{}/read?annotation={encoded_id}", encode_component(&literature_id)))?;
                result.title = title;
                Ok::<_, String>(result)
            }).transpose()?,
        "competition" => conn.query_row(
            "SELECT name FROM project_competitions WHERE id=?1", params![entity_id],
            |row| row.get::<_, String>(0),
        ).optional().map_err(|error| error.to_string())?.map(|name| located(
            "competition", name.clone(), vec!["竞赛项目".into(), name],
            format!("/competitions?competition={encoded_id}"),
        )),
        "mail_message" => conn.query_row(
            "SELECT CASE WHEN trim(m.subject)='' THEN '(无主题)' ELSE m.subject END,a.display_name,f.display_name \
             FROM mail_messages m JOIN mail_accounts a ON a.id=m.account_id \
             JOIN mail_folders f ON f.id=m.folder_id AND f.account_id=m.account_id \
             WHERE m.id=?1 AND m.remote_deleted=0", params![entity_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?)),
        ).optional().map_err(|error| error.to_string())?.map(|(title, account, folder)| located(
            "mail_message", title.clone(), vec!["邮件管理".into(), account, folder, title],
            format!("/mail?message={encoded_id}"),
        )),
        "quick_capture" => conn.query_row(
            "SELECT CASE WHEN length(trim(content))<=80 THEN trim(content) \
             ELSE substr(trim(content),1,80) || '…' END,category FROM quick_captures WHERE id=?1",
            params![entity_id], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        ).optional().map_err(|error| error.to_string())?.map(|(title, category)| located(
            "quick_capture", title, vec!["快速记录".into(), category],
            format!("/quick-captures?capture={encoded_id}"),
        )),
        _ => return Err(format!("不支持定位的条目类型：{entity_type}")),
    };
    result.ok_or_else(|| NOT_FOUND.to_string())
}

#[tauri::command]
pub async fn locate_entity(
    state: State<'_, AppState>,
    entity_type: String,
    entity_id: String,
) -> Result<LocateResult, String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || {
        // Read root and pool under a single RwLock snapshot so disk path
        // resolution matches the queried database without blocking on writes.
        let (root, pool) = state.workspace_snapshot();
        let conn = pool.get().map_err(|error| error.to_string())?;
        locate_entity_in_connection(&conn, &root, &entity_type, &entity_id)
    })
    .await
    .map_err(|error| format!("定位后台任务异常：{error}"))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{create_pool, DbPool};

    const ENTITIES: [(&str, &str, &str, &str); 13] = [
        ("project", "project", "科研项目", "/projects/project"),
        ("task", "task", "真实任务标题", "/projects/project?tab=tasks&task=task"),
        ("experiment", "experiment", "实验记录标题", "/projects/project?tab=experiments&experiment=experiment"),
        ("project_file", "project-file", "实验.csv", "/projects/project?tab=files&category=data&folder=project-leaf&file=project-file"),
        ("literature", "paper", "文献标题", "/knowledge/paper/read"),
        ("pdf_text", "paper:2", "文献标题 · 第 2 页", "/knowledge/paper/read?page=2"),
        ("pdf_annotation", "annotation", "选中文本", "/knowledge/paper/read?annotation=annotation"),
        ("knowledge_card", "card", "真实知识卡标题", "/knowledge?card=card"),
        ("personal_file", "personal-file", "个人.txt", "/personal-files?file=personal-file&folder=personal-leaf"),
        ("competition", "competition", "科研竞赛", "/competitions?competition=competition"),
        ("competition_file", "competition-file", "main.rs", "/competitions?competition=competition&role=code&folder=competition-leaf&file=competition-file"),
        ("mail_message", "message", "邮件主题", "/mail?message=message"),
        ("quick_capture", "capture", "快速记录内容", "/quick-captures?capture=capture"),
    ];

    /// Exercise the production migrations and foreign keys, not hand-built tables.
    fn fixture() -> (tempfile::TempDir, DbPool) {
        let directory = tempfile::tempdir().expect("temporary workspace");
        let pool = create_pool(directory.path()).expect("migrated database");
        {
            let conn = pool.get().expect("database connection");
            conn.execute_batch(
                "INSERT INTO projects(id,name) VALUES('project','科研项目');
                 INSERT INTO tasks(id,project_id,title) VALUES('task','project','真实任务标题');
                 INSERT INTO experiments(id,project_id,title) VALUES('experiment','project','实验记录标题');
                 INSERT INTO project_file_categories(project_id,category_key,display_name,storage_name,position)
                   VALUES('project','data','数据集','data',1);
                 INSERT INTO project_file_folders(id,project_id,category,name,parent_id) VALUES
                   ('project-root','project','data','项目根目录',NULL),
                   ('project-leaf','project','data','项目子目录','project-root');
                 INSERT INTO managed_files(id,project_id,category,display_name,relative_path,folder_id)
                   VALUES('project-file','project','data','实验.csv','projects/project/data/root/leaf/data.csv','project-leaf');
                 INSERT INTO literature_folders(id,name,parent_id) VALUES
                   ('literature-root','文献根目录',NULL),
                   ('literature-leaf','文献子目录','literature-root');
                 INSERT INTO literature(id,title,file_path,folder_id)
                   VALUES('paper','文献标题','knowledge/literature/paper.pdf','literature-leaf');
                 INSERT INTO pdf_page_text_cache(literature_id,page_number,content) VALUES('paper',2,'正文内容');
                 INSERT INTO literature_annotations(id,literature_id,page_number,selected_text)
                   VALUES('annotation','paper',2,'选中文本');
                 INSERT INTO knowledge_cards(id,title) VALUES('card','真实知识卡标题');
                 INSERT INTO personal_file_folders(id,parent_id,name,storage_name) VALUES
                   ('personal-root',NULL,'个人根目录','personal-root'),
                   ('personal-leaf','personal-root','个人子目录','personal-leaf');
                 INSERT INTO personal_files(id,folder_id,display_name,relative_path)
                   VALUES('personal-file','personal-leaf','个人.txt','personal-files/root/leaf/personal.txt');
                 INSERT INTO project_competitions(id,name) VALUES('competition','科研竞赛');
                 INSERT INTO competition_file_folders(id,competition_id,parent_id,name,storage_name) VALUES
                   ('competition-root','competition',NULL,'竞赛根目录','root'),
                   ('competition-leaf','competition','competition-root','竞赛子目录','leaf');
                 INSERT INTO competition_files(id,competition_id,folder_id,file_role,display_name,relative_path)
                   VALUES('competition-file','competition','competition-leaf','code','main.rs','competition-files/competition/code/root/leaf/main.rs');
                 INSERT INTO mail_accounts(id,display_name,email,imap_host,imap_port,username,credential_target)
                   VALUES('account','科研邮箱','test@example.test','imap.example.test',993,'test','fixture-credential');
                 INSERT INTO mail_folders(id,account_id,remote_name,display_name)
                   VALUES('inbox','account','INBOX','收件箱');
                 INSERT INTO mail_messages(id,account_id,folder_id,remote_uid,subject)
                   VALUES('message','account','inbox',1,'邮件主题');
                 INSERT INTO quick_captures(id,content,category) VALUES('capture','快速记录内容','idea');"
            ).expect("seed all indexed entity types");
            for relative in [
                "projects/project/data/root/leaf/data.csv",
                "personal-files/root/leaf/personal.txt",
                "competition-files/competition/code/root/leaf/main.rs",
            ] {
                let path = directory.path().join(relative);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, b"fixture").unwrap();
            }
        }
        (directory, pool)
    }

    #[test]
    fn locates_all_thirteen_indexed_types_from_current_rows() {
        let (directory, pool) = fixture();
        let conn = pool.get().unwrap();
        let indexed_types: i64 = conn
            .query_row(
                "SELECT COUNT(DISTINCT entity_type) FROM global_search_v2",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(indexed_types, ENTITIES.len() as i64);
        for (kind, id, title, action) in ENTITIES {
            let result = locate_entity_in_connection(&conn, directory.path(), kind, id)
                .unwrap_or_else(|error| panic!("{kind}: {error}"));
            assert!(result.found, "{kind}");
            assert_eq!(result.kind, kind);
            assert_eq!(result.title, title, "{kind}");
            assert_eq!(result.action_path, action, "{kind}");
            let has_disk = matches!(kind, "project_file" | "personal_file" | "competition_file");
            assert_eq!(result.disk_path.is_some(), has_disk, "{kind}");
            assert_eq!(result.relative_path.is_some(), has_disk, "{kind}");
            if matches!(kind, "literature" | "pdf_text" | "pdf_annotation") {
                assert_eq!(
                    &result.where_parts[..3],
                    ["知识库", "文献根目录", "文献子目录"]
                );
                assert_eq!(result.where_parts.len(), 4);
            }
            if let Some(path) = result.disk_path {
                assert!(Path::new(&path).is_file(), "{kind}: {path}");
                assert_eq!(
                    Path::new(&path),
                    directory.path().join(result.relative_path.unwrap())
                );
            }
        }
    }

    #[test]
    fn file_breadcrumbs_include_every_ancestor_and_root_files_omit_folder() {
        let (directory, pool) = fixture();
        let conn = pool.get().unwrap();
        for (kind, id, expected, table) in [
            (
                "project_file",
                "project-file",
                vec!["科研项目", "文件 · 数据集", "项目根目录", "项目子目录"],
                "managed_files",
            ),
            (
                "personal_file",
                "personal-file",
                vec!["个人文件", "个人根目录", "个人子目录"],
                "personal_files",
            ),
            (
                "competition_file",
                "competition-file",
                vec!["科研竞赛", "竞赛 · 代码", "竞赛根目录", "竞赛子目录"],
                "competition_files",
            ),
        ] {
            let result = locate_entity_in_connection(&conn, directory.path(), kind, id).unwrap();
            assert_eq!(result.where_parts, expected);
            assert!(result.action_path.contains("&folder="));
            conn.execute(
                &format!("UPDATE {table} SET folder_id=NULL WHERE id=?1"),
                [id],
            )
            .unwrap();
            let result = locate_entity_in_connection(&conn, directory.path(), kind, id).unwrap();
            assert!(!result.action_path.contains("folder="));
            assert!(result.where_parts.iter().all(|part| !part.is_empty()));
        }
    }

    #[test]
    fn encodes_dynamic_route_values_without_query_or_path_injection() {
        let (directory, pool) = fixture();
        let conn = pool.get().unwrap();
        conn.execute(
            "INSERT INTO projects(id,name) VALUES(?1,'特殊项目')",
            ["p/ &?#"],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO project_file_folders(id,project_id,category,name) VALUES(?1,?2,?3,'特殊目录')",
            params!["folder&/#", "p/ &?#", "数据 &/=#"],
        ).unwrap();
        conn.execute(
            "INSERT INTO managed_files(id,project_id,category,display_name,relative_path,folder_id) VALUES(?1,?2,?3,'data','projects/encoded.txt',?4)",
            params!["f&/#?", "p/ &?#", "数据 &/=#", "folder&/#"],
        ).unwrap();
        let result =
            locate_entity_in_connection(&conn, directory.path(), "project_file", "f&/#?").unwrap();
        assert_eq!(result.action_path, "/projects/p%2F%20%26%3F%23?tab=files&category=%E6%95%B0%E6%8D%AE%20%26%2F%3D%23&folder=folder%26%2F%23&file=f%26%2F%23%3F");
        conn.execute(
            "INSERT INTO personal_files(id,folder_id,display_name,relative_path) VALUES(?1,'personal-leaf','data','personal-files/encoded.txt')",
            ["personal&/#"],
        ).unwrap();
        assert_eq!(
            locate_entity_in_connection(&conn, directory.path(), "personal_file", "personal&/#")
                .unwrap()
                .action_path,
            "/personal-files?file=personal%26%2F%23&folder=personal-leaf"
        );
        conn.execute(
            "INSERT INTO competition_files(id,competition_id,folder_id,file_role,display_name,relative_path) VALUES(?1,'competition','competition-leaf','code','data','competition-files/encoded.txt')",
            ["competition&/#"],
        ).unwrap();
        assert_eq!(locate_entity_in_connection(&conn, directory.path(), "competition_file", "competition&/#").unwrap().action_path,
            "/competitions?competition=competition&role=code&folder=competition-leaf&file=competition%26%2F%23");
        assert_eq!(encode_component("A-_.~09"), "A-_.~09");
        assert_eq!(encode_component("%+"), "%25%2B");
    }

    #[test]
    fn distinguishes_deleted_unsupported_and_invalid_disk_paths() {
        let (directory, pool) = fixture();
        let conn = pool.get().unwrap();
        for (kind, _, _, _) in ENTITIES {
            let id = if kind == "pdf_text" {
                "missing:1"
            } else {
                "missing"
            };
            assert_eq!(
                locate_entity_in_connection(&conn, directory.path(), kind, id).unwrap_err(),
                NOT_FOUND,
                "{kind}"
            );
        }
        let unsupported =
            locate_entity_in_connection(&conn, directory.path(), "unknown", "task").unwrap_err();
        assert!(unsupported.starts_with("不支持定位的条目类型"));
        for (kind, id, table) in [
            ("project_file", "project-file", "managed_files"),
            ("personal_file", "personal-file", "personal_files"),
            ("competition_file", "competition-file", "competition_files"),
        ] {
            conn.execute(
                &format!("UPDATE {table} SET relative_path='../outside.txt' WHERE id=?1"),
                [id],
            )
            .unwrap();
            let error = locate_entity_in_connection(&conn, directory.path(), kind, id).unwrap_err();
            assert!(error.starts_with("条目磁盘路径无效"), "{kind}: {error}");
            assert_ne!(error, NOT_FOUND);
        }
        conn.execute_batch(
            "DELETE FROM projects; DELETE FROM literature; DELETE FROM knowledge_cards;
             DELETE FROM personal_files; DELETE FROM project_competitions;
             DELETE FROM mail_messages; DELETE FROM quick_captures;
             INSERT INTO global_search_v2(entity_type,entity_id,title) VALUES('task','task','残留索引');"
        ).unwrap();
        for (kind, id, _, _) in ENTITIES {
            assert_eq!(
                locate_entity_in_connection(&conn, directory.path(), kind, id).unwrap_err(),
                NOT_FOUND,
                "{kind}"
            );
        }
    }

    #[test]
    fn validates_pdf_page_keys_cache_content_and_current_mail_state() {
        let (directory, pool) = fixture();
        let conn = pool.get().unwrap();
        for invalid in [
            "paper",
            "paper:",
            "paper:0",
            "paper:-1",
            "paper:abc",
            "paper:02",
            "paper:3",
            "paper:9223372036854775808",
        ] {
            assert_eq!(
                locate_entity_in_connection(&conn, directory.path(), "pdf_text", invalid)
                    .unwrap_err(),
                NOT_FOUND,
                "{invalid}"
            );
        }
        conn.execute(
            "UPDATE pdf_page_text_cache SET content='   ' WHERE literature_id='paper'",
            [],
        )
        .unwrap();
        assert_eq!(
            locate_entity_in_connection(&conn, directory.path(), "pdf_text", "paper:2")
                .unwrap_err(),
            NOT_FOUND
        );
        conn.execute(
            "INSERT INTO literature(id,title) VALUES('paper:with:colon','带冒号ID')",
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO pdf_page_text_cache(literature_id,page_number,content) VALUES('paper:with:colon',1,'正文')", []).unwrap();
        let result =
            locate_entity_in_connection(&conn, directory.path(), "pdf_text", "paper:with:colon:1")
                .unwrap();
        assert_eq!(
            result.action_path,
            "/knowledge/paper%3Awith%3Acolon/read?page=1"
        );
        assert!(result.disk_path.is_none());
        conn.execute(
            "UPDATE mail_messages SET subject='   ' WHERE id='message'",
            [],
        )
        .unwrap();
        assert_eq!(
            locate_entity_in_connection(&conn, directory.path(), "mail_message", "message")
                .unwrap()
                .title,
            "(无主题)"
        );
        conn.execute(
            "UPDATE mail_messages SET remote_deleted=1 WHERE id='message'",
            [],
        )
        .unwrap();
        assert_eq!(
            locate_entity_in_connection(&conn, directory.path(), "mail_message", "message")
                .unwrap_err(),
            NOT_FOUND
        );
    }

    #[test]
    fn rejects_foreign_ancestors_categories_and_certificate_folders() {
        let (directory, pool) = fixture();
        let conn = pool.get().unwrap();
        conn.execute(
            "INSERT INTO projects(id,name) VALUES('other-project','其他项目')",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE project_file_folders SET project_id='other-project' WHERE id='project-root'",
            [],
        )
        .unwrap();
        let error =
            locate_entity_in_connection(&conn, directory.path(), "project_file", "project-file")
                .unwrap_err();
        assert!(error.contains("归属不一致"));
        conn.execute("UPDATE project_file_folders SET project_id='project',category='other-category' WHERE id='project-root'", []).unwrap();
        assert!(locate_entity_in_connection(
            &conn,
            directory.path(),
            "project_file",
            "project-file"
        )
        .unwrap_err()
        .contains("归属不一致"));
        conn.execute(
            "INSERT INTO project_competitions(id,name) VALUES('other-competition','其他竞赛')",
            [],
        )
        .unwrap();
        conn.execute("UPDATE competition_file_folders SET competition_id='other-competition' WHERE id='competition-root'", []).unwrap();
        assert!(locate_entity_in_connection(
            &conn,
            directory.path(),
            "competition_file",
            "competition-file"
        )
        .unwrap_err()
        .contains("归属不一致"));
        conn.execute(
            "UPDATE competition_files SET file_role='certificate' WHERE id='competition-file'",
            [],
        )
        .unwrap();
        assert!(locate_entity_in_connection(
            &conn,
            directory.path(),
            "competition_file",
            "competition-file"
        )
        .unwrap_err()
        .contains("竞赛证书"));
    }

    #[test]
    fn cyclic_folder_chains_fail_for_all_file_domains() {
        let (directory, pool) = fixture();
        let conn = pool.get().unwrap();
        for (kind, id, table, root, leaf) in [
            (
                "project_file",
                "project-file",
                "project_file_folders",
                "project-root",
                "project-leaf",
            ),
            (
                "personal_file",
                "personal-file",
                "personal_file_folders",
                "personal-root",
                "personal-leaf",
            ),
            (
                "competition_file",
                "competition-file",
                "competition_file_folders",
                "competition-root",
                "competition-leaf",
            ),
        ] {
            conn.execute(
                &format!("UPDATE {table} SET parent_id=?1 WHERE id=?2"),
                params![leaf, root],
            )
            .unwrap();
            let error = locate_entity_in_connection(&conn, directory.path(), kind, id).unwrap_err();
            assert!(error.contains("循环"), "{kind}: {error}");
        }
    }

    #[test]
    fn rejects_missing_ancestors_and_chains_deeper_than_path_helpers() {
        let (directory, pool) = fixture();
        let conn = pool.get().unwrap();
        let mut parent = None::<String>;
        for depth in 0..33 {
            let id = format!("deep-{depth}");
            conn.execute("INSERT INTO personal_file_folders(id,parent_id,name,storage_name) VALUES(?1,?2,?1,?1)", params![id, parent]).unwrap();
            parent = Some(id);
        }
        conn.execute(
            "UPDATE personal_files SET folder_id=?1 WHERE id='personal-file'",
            params![parent],
        )
        .unwrap();
        assert!(locate_entity_in_connection(
            &conn,
            directory.path(),
            "personal_file",
            "personal-file"
        )
        .unwrap_err()
        .contains("32"));
        conn.execute_batch("PRAGMA foreign_keys=OFF; UPDATE personal_files SET folder_id='missing-folder' WHERE id='personal-file'; PRAGMA foreign_keys=ON;").unwrap();
        assert!(locate_entity_in_connection(
            &conn,
            directory.path(),
            "personal_file",
            "personal-file"
        )
        .unwrap_err()
        .contains("文件夹不存在"));
    }
}
