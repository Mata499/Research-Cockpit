use rusqlite::{params, Connection};
use std::time::Instant;
use uuid::Uuid;

const MIGRATIONS: [&str; 33] = [
    include_str!("../migrations/001_initial.sql"),
    include_str!("../migrations/002_search_trigram.sql"),
    include_str!("../migrations/003_data_safety.sql"),
    include_str!("../migrations/004_core_workflow.sql"),
    include_str!("../migrations/005_literature_metadata.sql"),
    include_str!("../migrations/006_literature_folders.sql"),
    include_str!("../migrations/007_literature_authors.sql"),
    include_str!("../migrations/008_quick_capture_inbox.sql"),
    include_str!("../migrations/009_unified_todo_list.sql"),
    include_str!("../migrations/010_physical_storage_and_capture_conversions.sql"),
    include_str!("../migrations/011_stage_bcd_completion.sql"),
    include_str!("../migrations/012_mail_manager.sql"),
    include_str!("../migrations/013_mail_receive_foundation.sql"),
    include_str!("../migrations/014_mail_sync_runtime.sql"),
    include_str!("../migrations/015_pdf_reader.sql"),
    include_str!("../migrations/016_project_file_folders.sql"),
    include_str!("../migrations/017_ep_file_list_index.sql"),
    include_str!("../migrations/018_ep_file_observation.sql"),
    include_str!("../migrations/019_ep_pdf_cache.sql"),
    include_str!("../migrations/020_ep_file_name_order.sql"),
    include_str!("../migrations/021_project_competitions.sql"),
    include_str!("../migrations/022_dynamic_project_file_categories.sql"),
    include_str!("../migrations/023_personal_files.sql"),
    include_str!("../migrations/024_independent_competition_files.sql"),
    include_str!("../migrations/025_independent_file_versions.sql"),
    include_str!("../migrations/026_query_plan_indexes.sql"),
    include_str!("../migrations/027_global_search_v2.sql"),
    include_str!("../migrations/028_pdf_annotation_bookmark_state.sql"),
    include_str!("../migrations/029_mail_attachment_personal_files.sql"),
    include_str!("../migrations/030_mail_compose_smtp.sql"),
    include_str!("../migrations/031_mail_compose_rich_text.sql"),
    include_str!("../migrations/032_mail_persistent_action_queue.sql"),
    include_str!("../migrations/033_mail_search_advanced.sql"),
];

fn database() -> Connection {
    let connection = Connection::open_in_memory().expect("open in-memory SQLite database");
    connection
        .execute_batch("PRAGMA foreign_keys=ON;")
        .expect("enable foreign keys");
    for (index, migration) in MIGRATIONS.iter().enumerate() {
        connection
            .execute_batch(migration)
            .unwrap_or_else(|error| panic!("apply migration {}: {error}", index + 1));
    }
    connection
}

#[test]
fn migration_creates_current_schema() {
    let connection = database();
    for table in [
        "projects",
        "tasks",
        "literature",
        "managed_files",
        "daily_reviews",
        "mail_accounts",
        "mail_folders",
        "mail_messages",
        "mail_sync_runs",
        "literature_reading_states",
        "literature_bookmarks",
        "literature_annotations",
        "pdf_document_cache",
        "pdf_page_text_cache",
        "project_competitions",
        "project_competition_files",
        "project_file_categories",
        "personal_file_folders",
        "personal_files",
        "competition_file_folders",
        "competition_files",
        "personal_file_versions",
        "competition_file_versions",
        "global_search_v2",
        "mail_compose_drafts",
        "mail_compose_attachments",
        "mail_action_queue",
    ] {
        let count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                params![table],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1, "missing table {table}");
    }
    let version: i64 = connection
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(version, 33);
}

#[test]
fn migration_022_backfills_only_legacy_categories_with_content() {
    let connection = Connection::open_in_memory().expect("open database");
    connection.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    for migration in MIGRATIONS.iter().take(21) {
        connection.execute_batch(migration).unwrap();
    }
    connection
        .execute(
            "INSERT INTO projects(id,name) VALUES('p-cat','Category migration')",
            [],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO managed_files(
               id,project_id,category,display_name,relative_path
             ) VALUES('f-cat','p-cat','code_models','main.zip','projects/p-cat/代码与模型/main.zip')",
            [],
        )
        .unwrap();
    connection.execute_batch(MIGRATIONS[21]).unwrap();

    let rows = connection
        .prepare(
            "SELECT category_key,display_name,storage_name
             FROM project_file_categories WHERE project_id='p-cat' AND is_hidden=0",
        )
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        rows,
        vec![(
            "code_models".into(),
            "代码与模型".into(),
            "代码与模型".into()
        )]
    );
    let version: i64 = connection
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(version, 22);
}

#[test]
fn migration_023_adds_personal_files_and_hidden_experiment_storage() {
    let connection = Connection::open_in_memory().expect("open database");
    connection.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    for migration in MIGRATIONS.iter().take(22) {
        connection.execute_batch(migration).unwrap();
    }
    connection
        .execute(
            "INSERT INTO projects(id,name) VALUES('p-personal','Personal migration')",
            [],
        )
        .unwrap();
    connection.execute_batch(MIGRATIONS[22]).unwrap();

    let version: i64 = connection
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(version, 23);
    let personal_tables: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('personal_file_folders','personal_files')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(personal_tables, 2);
    let hidden_experiment: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM project_file_categories WHERE project_id='p-personal' AND category_key='experiment_data' AND is_hidden=1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(hidden_experiment, 1);
    let personal_indexes: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name IN ('idx_personal_file_folders_parent_order','idx_personal_files_folder_name')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(personal_indexes, 2);
    let mut foreign_key_check = connection.prepare("PRAGMA foreign_key_check").unwrap();
    let mut foreign_key_rows = foreign_key_check.query([]).unwrap();
    assert!(foreign_key_rows.next().unwrap().is_none());
}

#[test]
fn file_list_query_uses_folder_name_index() {
    let connection = database();
    let project_id = Uuid::new_v4().to_string();
    connection
        .execute(
            "INSERT INTO projects(id,name) VALUES(?1,'File index benchmark')",
            params![project_id],
        )
        .unwrap();
    let plan = connection
        .prepare(
            "EXPLAIN QUERY PLAN
             SELECT id,category,folder_id,display_name,extension,size_bytes,version_count,modified_at
             FROM managed_files
             WHERE project_id=?1 AND category=?2 AND folder_id IS ?3
             ORDER BY display_name COLLATE NOCASE,id
             LIMIT ?4 OFFSET ?5",
        )
        .unwrap()
        .query_map(
            params![project_id, "project_materials", Option::<String>::None, 50, 0],
            |row| row.get::<_, String>(3),
        )
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(
        plan.iter()
            .any(|detail| detail.contains("idx_managed_files_folder_name")),
        "unexpected query plan: {plan:?}"
    );
    assert!(
        plan.iter().all(|detail| !detail.contains("TEMP B-TREE")),
        "query still requires a temporary sort: {plan:?}"
    );

    let observed_column: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('managed_files') WHERE name='observed_mtime_ns'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(observed_column, 1);
}

#[test]
fn project_folder_query_uses_name_and_file_indexes() {
    let connection = database();
    let project_id = Uuid::new_v4().to_string();
    connection
        .execute(
            "INSERT INTO projects(id,name) VALUES(?1,'Folder index benchmark')",
            params![project_id],
        )
        .unwrap();
    let plan = connection
        .prepare(
            "EXPLAIN QUERY PLAN
             SELECT f.id,f.project_id,f.category,f.name,f.parent_id,f.position,
                    COALESCE(m.direct_count,0),f.created_at,f.updated_at
             FROM project_file_folders f
             LEFT JOIN (
               SELECT project_id,category,folder_id,COUNT(*) AS direct_count
               FROM managed_files
               WHERE project_id=?1 AND category=?2 AND folder_id IS NOT NULL
               GROUP BY project_id,category,folder_id
             ) m ON m.folder_id=f.id AND m.project_id=f.project_id AND m.category=f.category
             WHERE f.project_id=?1 AND f.category=?2
             ORDER BY f.parent_id,f.name COLLATE NOCASE,f.id",
        )
        .unwrap()
        .query_map(params![project_id, "project_materials"], |row| {
            row.get::<_, String>(3)
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(
        plan.iter()
            .any(|detail| detail.contains("idx_project_file_folders_parent_name")),
        "folder query does not use the name index: {plan:?}"
    );
    assert!(
        plan.iter()
            .any(|detail| detail.contains("idx_managed_files_folder_name")),
        "folder count query does not use the managed-file index: {plan:?}"
    );
    assert!(
        plan.iter()
            .all(|detail| !detail.contains("SCAN managed_files")),
        "folder count query scans managed_files: {plan:?}"
    );
    assert!(
        plan.iter()
            .all(|detail| !detail.contains("TEMP B-TREE FOR ORDER BY")),
        "folder query still requires a temporary name sort: {plan:?}"
    );
}

#[test]
fn migration_020_upgrades_019_database_without_data_loss() {
    let connection = Connection::open_in_memory().expect("open in-memory SQLite database");
    connection
        .execute_batch("PRAGMA foreign_keys=ON;")
        .expect("enable foreign keys");
    for (index, migration) in MIGRATIONS[..19].iter().enumerate() {
        connection
            .execute_batch(migration)
            .unwrap_or_else(|error| panic!("apply migration {}: {error}", index + 1));
    }

    let project_id = Uuid::new_v4().to_string();
    let folder_id = Uuid::new_v4().to_string();
    let file_id = Uuid::new_v4().to_string();
    connection
        .execute(
            "INSERT INTO projects(id,name) VALUES(?1,'Migration upgrade')",
            params![project_id],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO project_file_folders(id,project_id,category,name) VALUES(?1,?2,'project_materials','资料')",
            params![folder_id, project_id],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO managed_files(id,project_id,category,folder_id,display_name,relative_path) VALUES(?1,?2,'project_materials',?3,'样例.txt','projects/sample.txt')",
            params![file_id, project_id, folder_id],
        )
        .unwrap();

    connection
        .execute_batch(MIGRATIONS[19])
        .expect("apply migration 020");

    let version: i64 = connection
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    let preserved: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM managed_files WHERE id=?1 AND folder_id=?2",
            params![file_id, folder_id],
            |row| row.get(0),
        )
        .unwrap();
    let index_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name IN ('idx_managed_files_folder_name','idx_project_file_folders_parent_name')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(version, 20);
    assert_eq!(preserved, 1);
    assert_eq!(index_count, 2);
}

#[test]
fn fts_indexes_projects_and_files() {
    let connection = database();
    let project_id = Uuid::new_v4().to_string();
    connection
        .execute(
            "INSERT INTO projects(id,name,description) VALUES(?1,'足态压力识别','深度学习分类项目')",
            params![project_id],
        )
        .unwrap();
    let hits: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM global_search WHERE global_search MATCH '压力识别'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(hits, 1);
}

#[test]
fn remote_deleted_mail_is_removed_from_search_and_can_return_once() {
    let connection = database();
    let account_id = Uuid::new_v4().to_string();
    let folder_id = Uuid::new_v4().to_string();
    let message_id = Uuid::new_v4().to_string();
    connection
        .execute(
            "INSERT INTO mail_accounts(id,display_name,email,provider,auth_type,imap_host,imap_port,security,username,credential_target) VALUES(?1,'测试邮箱','test@example.com','custom','password','imap.example.com',993,'tls','test@example.com','test-target')",
            params![account_id],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO mail_folders(id,account_id,remote_name,display_name,special_use) VALUES(?1,?2,'INBOX','收件箱','inbox')",
            params![folder_id, account_id],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO mail_messages(id,account_id,folder_id,remote_uid,subject,sender_email,text_body) VALUES(?1,?2,?3,1,'科研进展','sender@example.com','实验完成')",
            params![message_id, account_id, folder_id],
        )
        .unwrap();
    let indexed: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM mail_message_search WHERE message_id=?1",
            params![message_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(indexed, 1);
    connection
        .execute(
            "UPDATE mail_messages SET remote_deleted=1 WHERE id=?1",
            params![message_id],
        )
        .unwrap();
    let removed: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM mail_message_search WHERE message_id=?1",
            params![message_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(removed, 0);
    connection
        .execute(
            "UPDATE mail_messages SET remote_deleted=0 WHERE id=?1",
            params![message_id],
        )
        .unwrap();
    let restored: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM mail_message_search WHERE message_id=?1",
            params![message_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(restored, 1);
}

#[test]
fn related_pdf_bookmark_updates_existing_page_label() {
    let connection = database();
    let literature_id = Uuid::new_v4().to_string();
    connection
        .execute(
            "INSERT INTO literature(id,title) VALUES(?1,'Bookmark test')",
            params![literature_id],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO literature_bookmarks(id,literature_id,page_number,label) VALUES('bookmark-a',?1,3,'第 3 页')",
            params![literature_id],
        )
        .unwrap();
    connection
        .execute(
            r#"
INSERT INTO literature_bookmarks(id,literature_id,page_number,label)
VALUES('bookmark-b',?1,3,'第 3 页 · selected evidence')
ON CONFLICT(literature_id,page_number) DO UPDATE SET label=excluded.label
"#,
            params![literature_id],
        )
        .unwrap();
    let bookmark: (String, String) = connection
        .query_row(
            "SELECT id,label FROM literature_bookmarks WHERE literature_id=?1 AND page_number=3",
            params![literature_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(bookmark.0, "bookmark-a");
    assert_eq!(bookmark.1, "第 3 页 · selected evidence");
}

#[test]
fn pdf_text_cache_is_cascaded_with_literature() {
    let connection = database();
    let literature_id = Uuid::new_v4().to_string();
    connection
        .execute(
            "INSERT INTO literature(id,title) VALUES(?1,'PDF cache test')",
            params![literature_id],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO pdf_document_cache(literature_id,file_size,modified_ns,total_pages,has_text_layer,indexed_pages,index_complete,index_source) VALUES(?1,100,10,2,1,1,0,'text')",
            params![literature_id],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO pdf_page_text_cache(literature_id,page_number,source,content,content_length) VALUES(?1,1,'text','hello sensor',12)",
            params![literature_id],
        )
        .unwrap();
    connection
        .execute("DELETE FROM literature WHERE id=?1", params![literature_id])
        .unwrap();
    let document_count: i64 = connection
        .query_row("SELECT COUNT(*) FROM pdf_document_cache", [], |row| {
            row.get(0)
        })
        .unwrap();
    let page_count: i64 = connection
        .query_row("SELECT COUNT(*) FROM pdf_page_text_cache", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(document_count, 0);
    assert_eq!(page_count, 0);
}

#[test]
fn ten_thousand_tasks_query_stays_bounded() {
    let mut connection = database();
    let project_id = Uuid::new_v4().to_string();
    connection
        .execute(
            "INSERT INTO projects(id,name) VALUES(?1,'Benchmark')",
            params![project_id],
        )
        .unwrap();
    let stage_id = Uuid::new_v4().to_string();
    connection
        .execute(
            "INSERT INTO project_stages(id,project_id,name,weight,position) VALUES(?1,?2,'Data',100,0)",
            params![stage_id, project_id],
        )
        .unwrap();
    let transaction = connection.transaction().unwrap();
    {
        let mut statement = transaction
            .prepare("INSERT INTO tasks(id,project_id,stage_id,title,status,due_at) VALUES(?1,?2,?3,?4,?5,?6)")
            .unwrap();
        for i in 0..10_000 {
            statement
                .execute(params![
                    Uuid::new_v4().to_string(),
                    project_id,
                    stage_id,
                    format!("Task {i}"),
                    if i % 5 == 0 {
                        "completed"
                    } else {
                        "in_progress"
                    },
                    "2026-12-31T10:00:00"
                ])
                .unwrap();
        }
    }
    transaction.commit().unwrap();

    let start = Instant::now();
    let count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM tasks WHERE project_id=?1 AND status='in_progress'",
            params![project_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 8_000);
    assert!(start.elapsed().as_millis() < 150);
}

#[test]
fn competition_projects_are_independent_and_allow_empty_creation() {
    let connection = database();
    let competition_id = Uuid::new_v4().to_string();
    connection
        .execute(
            "INSERT INTO project_competitions(id,name) VALUES(?1,'软件设计竞赛')",
            params![competition_id],
        )
        .unwrap();
    let competition_columns = connection
        .prepare("PRAGMA table_info(project_competitions)")
        .unwrap()
        .query_map([], |row| row.get::<_, String>(1))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(!competition_columns
        .iter()
        .any(|column| column == "project_id"));
    let file_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM competition_files WHERE competition_id=?1",
            params![competition_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(file_count, 0);

    let root_folder = Uuid::new_v4().to_string();
    let child_folder = Uuid::new_v4().to_string();
    connection
        .execute(
            "INSERT INTO competition_file_folders(id,competition_id,parent_id,name,storage_name)
             VALUES(?1,?2,NULL,'src','folder-src')",
            params![root_folder, competition_id],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO competition_file_folders(id,competition_id,parent_id,name,storage_name)
             VALUES(?1,?2,?3,'models','folder-models')",
            params![child_folder, competition_id, root_folder],
        )
        .unwrap();
    let nested_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM competition_file_folders WHERE competition_id=?1",
            params![competition_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(nested_count, 2);
}

#[test]
fn migration_024_preserves_legacy_competition_links_for_runtime_copy() {
    let connection = Connection::open_in_memory().expect("open database");
    connection.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    for migration in MIGRATIONS.iter().take(23) {
        connection.execute_batch(migration).unwrap();
    }
    let project_id = Uuid::new_v4().to_string();
    let competition_id = Uuid::new_v4().to_string();
    let file_id = Uuid::new_v4().to_string();
    connection
        .execute(
            "INSERT INTO projects(id,name) VALUES(?1,'Legacy project')",
            params![project_id],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO managed_files(id,project_id,category,display_name,relative_path,extension,size_bytes)
             VALUES(?1,?2,'code_models','solution.zip','projects/solution.zip','zip',10)",
            params![file_id, project_id],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO project_competitions(id,project_id,name) VALUES(?1,?2,'Legacy competition')",
            params![competition_id, project_id],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO project_competition_files(competition_id,managed_file_id,file_role) VALUES(?1,?2,'code')",
            params![competition_id, file_id],
        )
        .unwrap();
    connection.execute_batch(MIGRATIONS[23]).unwrap();
    let competition_name: String = connection
        .query_row(
            "SELECT name FROM project_competitions WHERE id=?1",
            params![competition_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(competition_name, "Legacy competition");
    let competition_columns = connection
        .prepare("PRAGMA table_info(project_competitions)")
        .unwrap()
        .query_map([], |row| row.get::<_, String>(1))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(!competition_columns
        .iter()
        .any(|column| column == "project_id"));
    let legacy_links: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM project_competition_files WHERE competition_id=?1",
            params![competition_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(legacy_links, 1);
    let version: i64 = connection
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(version, 24);
}

#[test]
fn migration_025_adds_independent_file_version_history_without_data_loss() {
    let connection = Connection::open_in_memory().expect("open database");
    connection.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    for migration in MIGRATIONS.iter().take(24) {
        connection.execute_batch(migration).unwrap();
    }
    connection
        .execute(
            "INSERT INTO personal_files(id,display_name,relative_path,extension,size_bytes)
             VALUES('personal-025','notes.txt','personal-files/notes.txt','txt',12)",
            [],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO project_competitions(id,name) VALUES('competition-025','Version test')",
            [],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO competition_files(
               id,competition_id,file_role,display_name,relative_path,extension,size_bytes
             ) VALUES(
               'code-025','competition-025','code','main.rs',
               'competition-files/competition-025/code/main.rs','rs',20
             )",
            [],
        )
        .unwrap();

    connection.execute_batch(MIGRATIONS[24]).unwrap();

    let version: i64 = connection
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(version, 25);
    let personal_name: String = connection
        .query_row(
            "SELECT display_name FROM personal_files WHERE id='personal-025'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(personal_name, "notes.txt");
    let competition_name: String = connection
        .query_row(
            "SELECT display_name FROM competition_files WHERE id='code-025'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(competition_name, "main.rs");
    for table in ["personal_files", "competition_files"] {
        let columns = connection
            .prepare(&format!("PRAGMA table_info({table})"))
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        for column in ["version_count", "current_hash", "observed_mtime_ns"] {
            assert!(columns.iter().any(|item| item == column));
        }
    }
    let personal_state: (i64, String, Option<i64>) = connection
        .query_row(
            "SELECT version_count,current_hash,observed_mtime_ns FROM personal_files WHERE id='personal-025'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(personal_state, (0, String::new(), None));
    for table in ["personal_file_versions", "competition_file_versions"] {
        let exists: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                params![table],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(exists, 1);
    }
    let foreign_key_errors = connection
        .prepare("PRAGMA foreign_key_check")
        .unwrap()
        .query_map([], |_| Ok(()))
        .unwrap()
        .count();
    assert_eq!(foreign_key_errors, 0);
}

#[test]
fn migration_026_adds_query_plan_indexes_without_data_loss() {
    let connection = Connection::open_in_memory().expect("open database");
    connection.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    for migration in MIGRATIONS.iter().take(25) {
        connection.execute_batch(migration).unwrap();
    }
    connection
        .execute(
            "INSERT INTO project_competitions(id,name) VALUES('competition-026','Query plan test')",
            [],
        )
        .unwrap();
    connection.execute_batch(MIGRATIONS[25]).unwrap();

    let version: i64 = connection
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(version, 26);
    let preserved: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM project_competitions WHERE id='competition-026'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(preserved, 1);

    for index in [
        "idx_mail_messages_account_sort",
        "idx_mail_messages_folder_sort",
        "idx_trash_deleted_order",
    ] {
        let exists: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name=?1",
                params![index],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(exists, 1, "missing index {index}");
    }

    let integrity: String = connection
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
    let foreign_key_errors = connection
        .prepare("PRAGMA foreign_key_check")
        .unwrap()
        .query_map([], |_| Ok(()))
        .unwrap()
        .count();
    assert_eq!(foreign_key_errors, 0);
}

#[test]
fn migration_027_builds_global_search_without_data_loss() {
    let connection = Connection::open_in_memory().expect("open database");
    connection.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    for migration in MIGRATIONS.iter().take(26) {
        connection.execute_batch(migration).unwrap();
    }
    connection
        .execute(
            "INSERT INTO projects(id,name,description,storage_name) \
             VALUES('project-027','全局搜索项目','搜索迁移保护记录','project-027')",
            [],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO tasks(id,project_id,title,description) \
             VALUES('task-027','project-027','全局搜索任务','直接进入任务上下文')",
            [],
        )
        .unwrap();

    connection.execute_batch(MIGRATIONS[26]).unwrap();

    let version: i64 = connection
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(version, 27);
    let preserved: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM tasks WHERE id='task-027'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(preserved, 1);
    let action_path: String = connection
        .query_row(
            "SELECT action_path FROM global_search_v2 \
             WHERE entity_type='task' AND entity_id='task-027'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(action_path, "/projects/project-027?tab=tasks&task=task-027");

    connection
        .execute(
            "INSERT INTO quick_captures(id,content,category) \
             VALUES('capture-027','全局搜索触发器验证','idea')",
            [],
        )
        .unwrap();
    let trigger_row: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM global_search_v2 \
             WHERE entity_type='quick_capture' AND entity_id='capture-027'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(trigger_row, 1);

    let integrity: String = connection
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
    let foreign_key_errors = connection
        .prepare("PRAGMA foreign_key_check")
        .unwrap()
        .query_map([], |_| Ok(()))
        .unwrap()
        .count();
    assert_eq!(foreign_key_errors, 0);
}

#[test]
fn migration_029_links_mail_attachments_without_owning_personal_files() {
    let connection = Connection::open_in_memory().expect("open database");
    connection.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    for migration in MIGRATIONS.iter().take(28) {
        connection.execute_batch(migration).unwrap();
    }

    connection
        .execute(
            "INSERT INTO mail_accounts(
               id,display_name,email,imap_host,imap_port,username,credential_target
             ) VALUES('mail-account-029','测试邮箱','mail@example.com','imap.example.com',993,
                      'mail@example.com','mail-credential-029')",
            [],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO mail_folders(id,account_id,remote_name,display_name)
             VALUES('mail-folder-029','mail-account-029','INBOX','收件箱')",
            [],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO mail_messages(id,account_id,folder_id,remote_uid,subject)
             VALUES('mail-message-029','mail-account-029','mail-folder-029',29,'附件关联测试')",
            [],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO mail_message_attachments(
               id,message_id,part_id,display_name,mime_type,size_bytes
             ) VALUES('mail-attachment-029','mail-message-029','2','paper.pdf','application/pdf',1024)",
            [],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO personal_files(
               id,display_name,relative_path,extension,size_bytes
             ) VALUES('personal-file-029','paper.pdf','personal-files/paper.pdf','pdf',1024)",
            [],
        )
        .unwrap();

    connection.execute_batch(MIGRATIONS[28]).unwrap();
    connection
        .execute(
            "UPDATE mail_message_attachments SET personal_file_id='personal-file-029'
             WHERE id='mail-attachment-029'",
            [],
        )
        .unwrap();

    connection
        .execute("DELETE FROM mail_messages WHERE id='mail-message-029'", [])
        .unwrap();
    let personal_file_survives: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM personal_files WHERE id='personal-file-029'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(personal_file_survives, 1);

    connection
        .execute(
            "INSERT INTO mail_messages(id,account_id,folder_id,remote_uid,subject)
             VALUES('mail-message-029b','mail-account-029','mail-folder-029',30,'解除关联测试')",
            [],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO mail_message_attachments(
               id,message_id,part_id,display_name,mime_type,size_bytes,personal_file_id
             ) VALUES('mail-attachment-029b','mail-message-029b','2','paper.pdf','application/pdf',1024,
                      'personal-file-029')",
            [],
        )
        .unwrap();
    connection
        .execute(
            "DELETE FROM personal_files WHERE id='personal-file-029'",
            [],
        )
        .unwrap();
    let linked_file: Option<String> = connection
        .query_row(
            "SELECT personal_file_id FROM mail_message_attachments WHERE id='mail-attachment-029b'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(linked_file, None);

    let version: i64 = connection
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(version, 29);
    let foreign_key_errors = connection
        .prepare("PRAGMA foreign_key_check")
        .unwrap()
        .query_map([], |_| Ok(()))
        .unwrap()
        .count();
    assert_eq!(foreign_key_errors, 0);
}

#[test]
fn migration_030_adds_smtp_configuration_and_local_compose_drafts() {
    let connection = Connection::open_in_memory().expect("open database");
    connection.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    for migration in MIGRATIONS.iter().take(29) {
        connection.execute_batch(migration).unwrap();
    }
    connection
        .execute(
            "INSERT INTO mail_accounts(
               id,display_name,email,provider,imap_host,imap_port,security,username,credential_target
             ) VALUES('mail-account-030','测试邮箱','mail@example.com','gmail','imap.gmail.com',993,
                      'tls','mail@example.com','mail-credential-030')",
            [],
        )
        .unwrap();

    connection.execute_batch(MIGRATIONS[29]).unwrap();

    let smtp: (String, i64, String, String) = connection
        .query_row(
            "SELECT smtp_host,smtp_port,smtp_security,smtp_username
             FROM mail_accounts WHERE id='mail-account-030'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        smtp,
        (
            "smtp.gmail.com".into(),
            465,
            "tls".into(),
            "mail@example.com".into()
        )
    );

    connection
        .execute(
            "INSERT INTO mail_compose_drafts(id,account_id,subject,body_text)
             VALUES('draft-030','mail-account-030','测试草稿','正文')",
            [],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO mail_compose_attachments(
               id,draft_id,display_name,mime_type,size_bytes,relative_path
             ) VALUES('draft-attachment-030','draft-030','paper.pdf','application/pdf',1024,
                      'mail/drafts/draft-030/paper.pdf')",
            [],
        )
        .unwrap();
    connection
        .execute("DELETE FROM mail_compose_drafts WHERE id='draft-030'", [])
        .unwrap();
    let attachment_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM mail_compose_attachments WHERE draft_id='draft-030'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(attachment_count, 0);

    let version: i64 = connection
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(version, 30);
    let foreign_key_errors = connection
        .prepare("PRAGMA foreign_key_check")
        .unwrap()
        .query_map([], |_| Ok(()))
        .unwrap()
        .count();
    assert_eq!(foreign_key_errors, 0);
}

#[test]
fn migration_031_adds_rich_compose_html_body() {
    let connection = Connection::open_in_memory().expect("open database");
    connection.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    for migration in MIGRATIONS.iter().take(30) {
        connection.execute_batch(migration).unwrap();
    }
    connection
        .execute(
            "INSERT INTO mail_accounts(
               id,display_name,email,provider,imap_host,imap_port,security,username,credential_target
             ) VALUES('mail-account-031','测试邮箱','mail@example.com','gmail','imap.gmail.com',993,
                      'tls','mail@example.com','mail-credential-031')",
            [],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO mail_compose_drafts(id,account_id,subject,body_text)
             VALUES('draft-031','mail-account-031','富文本草稿','纯文本正文')",
            [],
        )
        .unwrap();

    connection.execute_batch(MIGRATIONS[30]).unwrap();
    connection
        .execute(
            "UPDATE mail_compose_drafts SET body_html='<p><strong>富文本</strong></p>' WHERE id='draft-031'",
            [],
        )
        .unwrap();
    let bodies: (String, String) = connection
        .query_row(
            "SELECT body_text,body_html FROM mail_compose_drafts WHERE id='draft-031'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(bodies.0, "纯文本正文");
    assert_eq!(bodies.1, "<p><strong>富文本</strong></p>");

    let version: i64 = connection
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(version, 31);
}

#[test]
fn migration_032_adds_persistent_mail_action_queue() {
    let connection = Connection::open_in_memory().expect("open database");
    connection.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    for migration in MIGRATIONS.iter().take(31) {
        connection.execute_batch(migration).unwrap();
    }
    connection
        .execute(
            "INSERT INTO mail_accounts(
               id,display_name,email,provider,imap_host,imap_port,security,username,credential_target
             ) VALUES('mail-account-032','测试邮箱','mail@example.com','163','imap.163.com',993,
                      'tls','mail@example.com','mail-credential-032')",
            [],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO mail_folders(id,account_id,remote_name,display_name,special_use)
             VALUES('mail-folder-032','mail-account-032','INBOX','收件箱','inbox')",
            [],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO mail_messages(id,account_id,folder_id,remote_uid,subject)
             VALUES('mail-message-032','mail-account-032','mail-folder-032',32,'queue test')",
            [],
        )
        .unwrap();

    connection.execute_batch(MIGRATIONS[31]).unwrap();
    connection
        .execute(
            "INSERT INTO mail_action_queue(
               id,account_id,message_id,action_type,source_folder_id,source_folder_remote,source_uid,
               destination_special_use,destination_remote_name
             ) VALUES('mail-action-032','mail-account-032','mail-message-032','move',
                      'mail-folder-032','INBOX',32,'trash','Trash')",
            [],
        )
        .unwrap();
    let row: (String, i64, String) = connection
        .query_row(
            "SELECT status,retry_count,destination_special_use FROM mail_action_queue WHERE id='mail-action-032'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(row.0, "pending");
    assert_eq!(row.1, 0);
    assert_eq!(row.2, "trash");

    let version: i64 = connection
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(version, 32);
}
#[test]
fn migration_033_indexes_attachment_names_for_mail_search() {
    let connection = Connection::open_in_memory().expect("open database");
    connection.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    for migration in MIGRATIONS.iter().take(32) {
        connection.execute_batch(migration).unwrap();
    }
    connection
        .execute(
            "INSERT INTO mail_accounts(
               id,display_name,email,provider,imap_host,imap_port,security,username,credential_target
             ) VALUES('mail-account-033','搜索测试','search@example.com','custom','imap.example.com',993,
                      'tls','search@example.com','mail-credential-033')",
            [],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO mail_folders(id,account_id,remote_name,display_name,special_use)
             VALUES('mail-folder-033','mail-account-033','INBOX','收件箱','inbox')",
            [],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO mail_messages(
               id,account_id,folder_id,remote_uid,subject,sender_name,sender_email,preview,text_body
             ) VALUES('mail-message-033','mail-account-033','mail-folder-033',33,
                      'Search migration','Alice','alice@example.com','preview','body text')",
            [],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO mail_message_attachments(id,message_id,part_id,display_name)
             VALUES('attachment-033','mail-message-033','2','grant-proposal.pdf')",
            [],
        )
        .unwrap();

    connection.execute_batch(MIGRATIONS[32]).unwrap();
    let matched: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM mail_message_search
             WHERE mail_message_search MATCH '\"proposal\"' AND message_id='mail-message-033'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(matched, 1);

    connection
        .execute(
            "UPDATE mail_message_attachments SET display_name='final-results.xlsx' WHERE id='attachment-033'",
            [],
        )
        .unwrap();
    let updated_match: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM mail_message_search
             WHERE mail_message_search MATCH '\"results\"' AND message_id='mail-message-033'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(updated_match, 1);

    let version: i64 = connection
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(version, 33);
}
