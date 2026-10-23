mod commands;
mod config;
mod db;
mod error;
mod models;
mod services;
mod state;

use rusqlite::params;
use state::AppState;
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};
use tauri::{Emitter, Manager};
use uuid::Uuid;

const MAIL_BACKGROUND_SYNC_EVENT: &str = "mail-background-sync-finished";

#[derive(Debug, Clone)]
struct MailNotificationCandidate {
    message_id: String,
    account_id: String,
    account_name: String,
    subject: String,
    sender: String,
    inbox: bool,
    created_at: String,
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .on_webview_event(|webview, event| {
            services::file_drop::handle_webview_event(webview, event);
        })
        .setup(|app| {
            // 启动失败必须让用户看见原因：release 构建没有控制台，若这里直接
            // 返回 Err，窗口不会出现、进程静默退出，用户只会觉得"应用打不开"。
            let state = match AppState::initialize(app.handle()) {
                Ok(state) => state,
                Err(error) => {
                    use tauri_plugin_dialog::DialogExt;

                    app.dialog()
                        .message(format!(
                            "无法打开数据目录，应用无法启动。\n\n错误信息：\n{error}\n\n可以尝试：\n1. 确认数据目录所在的磁盘已连接、可写；\n2. 如数据目录已损坏，先备份后重命名它，再重新启动以重新选择数据目录。"
                        ))
                        .title("G Research Cockpit 启动失败")
                        .kind(tauri_plugin_dialog::MessageDialogKind::Error)
                        .blocking_show();
                    return Err(std::io::Error::other(error).into());
                }
            };
            let root = state.data_root();
            app.asset_protocol_scope()
                .allow_directory(&root, true)
                .map_err(std::io::Error::other)?;
            let pool = state.pool();
            match services::workspace::physical_storage_reconcile_needed(&pool) {
                Ok(true) => {
                    let reconcile_result = services::workspace::initialize_storage_names(
                        &root, &pool,
                    )
                    .and_then(|_| {
                        commands::files::reconcile_all_project_storage(&root, &pool).map(|_| ())
                    });
                    if let Err(error) = reconcile_result {
                        record_maintenance_error(&state, "项目物理目录同步失败", &error);
                    }
                }
                Ok(false) => {}
                Err(error) => record_maintenance_error(&state, "项目物理目录状态检查失败", &error),
            }
            match services::workspace::literature_storage_reconcile_needed(&pool) {
                Ok(true) => {
                    if let Err(error) =
                        commands::knowledge::reconcile_all_literature_storage(&root, &pool)
                    {
                        record_maintenance_error(&state, "文献物理目录同步失败", &error);
                    }
                }
                Ok(false) => {}
                Err(error) => record_maintenance_error(&state, "文献物理目录状态检查失败", &error),
            }
            install_panic_logging(pool.clone());
            let maintenance_state = state.clone();
            let mail_sync_state = state.clone();
            let calendar_sync_state = state.clone();
            let calendar_sync_app = app.handle().clone();
            let mail_sync_app = app.handle().clone();
            app.manage(state);

            // Local filesystem maintenance shares the operation guard and stays
            // serialized. Network-bound mail sync runs in a separate worker so
            // an IMAP timeout cannot delay backups, trash cleanup, or file watch.
            std::thread::spawn(move || loop {
                // Isolate panics: without this, one panicking maintenance task kills
                // the thread and silently disables backups, cleanup and file watch.
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    {
                        let _operation = maintenance_state.operation_guard();
                        let root = maintenance_state.data_root();
                        let pool = maintenance_state.pool();
                        if let Err(error) =
                            services::backup::run_automatic_backup_if_due(&root, &pool)
                        {
                            record_maintenance_error(&maintenance_state, "自动备份失败", &error);
                        }
                    }
                    {
                        let _operation = maintenance_state.operation_guard();
                        let root = maintenance_state.data_root();
                        let pool = maintenance_state.pool();
                        if let Err(error) = services::trash::purge_expired(&root, &pool) {
                            record_maintenance_error(
                                &maintenance_state,
                                "回收站自动清理失败",
                                &error,
                            );
                        }
                        let _ = services::trash::ensure_notifications(&pool);
                    }
                    {
                        let _operation = maintenance_state.operation_guard();
                        let root = maintenance_state.data_root();
                        let pool = maintenance_state.pool();
                        if let Err(error) = run_file_watch_if_due(&root, &pool) {
                            record_maintenance_error(
                                &maintenance_state,
                                "外部文件监控失败",
                                &error,
                            );
                        }
                    }
                }));
                std::thread::sleep(Duration::from_secs(60));
            });

            std::thread::spawn(move || loop {
                // Mail sync has its own per-account task resource and only writes
                // mail storage, so it does not need the global file-operation guard.
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    if let Err(error) = run_mail_sync_if_due(&mail_sync_state, &mail_sync_app) {
                        record_maintenance_error(&mail_sync_state, "邮箱后台同步失败", &error);
                    }
                }));
                std::thread::sleep(Duration::from_secs(60));
            });
            // QQ CalDAV: independent 5-minute polling, never blocks UI or filesystem maintenance.
            std::thread::spawn(move || loop {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    match commands::calendar_sync::accounts_due(&calendar_sync_state) {
                        Ok(accounts) => {
                            for id in accounts {
                                if tauri::async_runtime::block_on(
                                    commands::calendar_sync::sync_account_internal(
                                        &calendar_sync_state,
                                        &id,
                                    ),
                                )
                                .is_ok()
                                {
                                    let _ = calendar_sync_app
                                        .emit("calendar-background-sync-finished", &id);
                                }
                            }
                        }
                        Err(error) => record_maintenance_error(
                            &calendar_sync_state,
                            "日历同步检查失败",
                            &error,
                        ),
                    }
                }));
                std::thread::sleep(Duration::from_secs(60));
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::system::bootstrap_get,
            commands::workspace_sync::personal_workspace_sync,
            commands::workspace_sync::competition_workspace_sync,
            commands::system::client_error_log,
            commands::tasks::long_task_cancel,
            commands::competitions::competition_projects_all,
            commands::competitions::competition_project_create,
            commands::competitions::competition_project_update,
            commands::competitions::competition_project_delete,
            commands::competitions::competition_file_folders_list,
            commands::competitions::competition_file_folders_all,
            commands::competitions::competition_file_folder_create,
            commands::competitions::competition_file_folder_reveal,
            commands::competitions::competition_file_folder_rename,
            commands::competitions::competition_file_folder_move,
            commands::competitions::competition_file_folder_delete,
            commands::competitions::competition_files_list,
            commands::competitions::competition_files_import,
            commands::competitions::competition_file_blank_create,
            commands::competitions::competition_file_absolute_path,
            commands::competitions::competition_file_versions_list,
            commands::competitions::competition_file_version_restore,
            commands::competitions::competition_file_duplicate,
            commands::competitions::competition_file_rename,
            commands::competitions::competition_file_move,
            commands::competitions::competition_file_delete,
            commands::personal_files::personal_file_folders_list,
            commands::personal_files::personal_file_folders_all,
            commands::personal_files::personal_file_folder_create,
            commands::personal_files::personal_file_folder_reveal,
            commands::personal_files::personal_file_folder_rename,
            commands::personal_files::personal_file_folder_move,
            commands::personal_files::personal_file_folder_delete,
            commands::personal_files::personal_files_list,
            commands::personal_files::personal_files_import,
            commands::personal_files::personal_file_blank_create,
            commands::personal_files::personal_file_absolute_path,
            commands::personal_files::personal_file_versions_list,
            commands::personal_files::personal_file_version_restore,
            commands::personal_files::personal_file_duplicate,
            commands::personal_files::personal_file_rename,
            commands::personal_files::personal_file_move,
            commands::personal_files::personal_file_delete,
            commands::system::drag_drop_diagnostics,
            commands::system::set_data_root,
            commands::system::migrate_data_root,
            commands::system::quick_capture_create,
            commands::system::quick_captures_list,
            commands::system::quick_capture_update,
            commands::system::quick_capture_set_processed,
            commands::system::quick_capture_convert_to_todo,
            commands::system::quick_capture_convert_to_task,
            commands::system::quick_capture_convert_to_experiment,
            commands::system::quick_capture_convert_to_knowledge_card,
            commands::system::quick_capture_delete,
            commands::system::global_search,
            commands::system::notifications_list,
            commands::system::settings_get,
            commands::system::settings_save,
            commands::system::data_delete_all,
            commands::system::backup_create,
            commands::system::backup_verify,
            commands::system::backup_prepare_restore,
            commands::system::trash_list,
            commands::system::trash_restore_many,
            commands::system::trash_purge_many,
            commands::system::dashboard_get,
            commands::projects::projects_list,
            commands::projects::project_create,
            commands::projects::project_update,
            commands::projects::project_set_status,
            commands::projects::project_complete,
            commands::projects::project_get,
            commands::projects::project_overview,
            commands::projects::project_delete,
            commands::projects::project_stages_save,
            commands::projects::tasks_list,
            commands::projects::task_create,
            commands::projects::task_update,
            commands::projects::task_delete,
            commands::projects::task_set_status,
            commands::projects::experiments_list,
            commands::projects::experiment_create,
            commands::projects::experiment_update,
            commands::projects::experiment_files_list,
            commands::projects::experiment_files_attach,
            commands::projects::experiment_file_unlink,
            commands::knowledge::literature_folders_list,
            commands::knowledge::literature_folder_create,
            commands::knowledge::literature_folder_reveal,
            commands::knowledge::literature_folder_update,
            commands::knowledge::literature_folder_delete,
            commands::zotero::zotero_cached,
            commands::zotero::zotero_refresh,
            commands::zotero::zotero_open_item,
            commands::zotero_project::zotero_projects_list,
            commands::zotero_project::zotero_linked_projects,
            commands::zotero_project::zotero_project_items,
            commands::zotero_project::zotero_project_link,
            commands::zotero_project::zotero_project_unlink,
            commands::knowledge::literature_list,
            commands::knowledge::literature_analyze_pdfs,
            commands::knowledge::literature_crossref_lookup,
            commands::knowledge::literature_preview_page,
            commands::knowledge::literature_preview_release,
            commands::knowledge::literature_create,
            commands::knowledge::literature_update,
            commands::knowledge::literature_content_update,
            commands::knowledge::literature_move,
            commands::knowledge::literature_delete,
            commands::knowledge::literature_prepare_open,
            commands::knowledge::literature_reveal,
            commands::knowledge::literature_storage_reconcile,
            commands::knowledge::knowledge_cards_list,
            commands::knowledge::knowledge_card_create,
            commands::planning::calendar_events_list,
            commands::calendar_sync::calendar_accounts_list,
            commands::calendar_sync::calendar_collections_list,
            commands::calendar_sync::calendar_collections_refresh,
            commands::calendar_sync::calendar_collections_set_selected,
            commands::calendar_sync::calendar_account_connect,
            commands::calendar_sync::calendar_account_sync,
            commands::calendar_sync::calendar_account_delete,
            commands::calendar_sync::calendar_remote_events_list,
            commands::calendar_sync::calendar_account_auto_sync_set,
            commands::calendar_sync::calendar_account_todo_sync_set,
            commands::calendar_sync::calendar_qq_todo_toggle,
            commands::calendar_sync::calendar_remote_event_create,
            commands::calendar_sync::calendar_remote_event_update,
            commands::calendar_sync::calendar_remote_event_delete,
            commands::planning::calendar_event_create,
            commands::planning::todos_list,
            commands::planning::todo_create,
            commands::planning::todo_toggle,
            commands::planning::todo_set_pinned,
            commands::planning::todo_delete,
            commands::planning::daily_review_get,
            commands::planning::daily_review_upsert,
            commands::planning::daily_reviews_index,
            commands::planning::achievements_list,
            commands::planning::achievement_update,
            commands::planning::achievement_delete,
            commands::workflow::daily_focus_get,
            commands::workflow::daily_focus_save,
            commands::workflow::project_choices,
            commands::workflow::calendar_event_update,
            commands::workflow::calendar_event_delete,
            commands::workflow::reminders_due,
            commands::workflow::notifications_mark_delivered,
            commands::workflow::notification_mark_read,
            commands::workflow::notifications_mark_all_read,
            commands::workflow::countdowns_list,
            commands::workflow::countdown_create,
            commands::workflow::countdown_update,
            commands::workflow::countdown_delete,
            commands::workflow::literature_project_ids,
            commands::workflow::project_literature_list,
            commands::workflow::literature_project_unlink,
            commands::workflow::literature_projects_set,
            commands::workflow::knowledge_card_update,
            commands::workflow::knowledge_card_delete,
            commands::workflow::data_export,
            commands::workflow::project_report_export,
            commands::workflow::export_records_list,
            commands::workflow::system_health_get,
            commands::workflow::system_health_cleanup,
            commands::workflow::diagnostics_export,
            commands::workflow::managed_files_scan_all,
            commands::mail::mail_accounts_summary,
            commands::mail::mail_accounts_list,
            commands::mail::mail_account_test,
            commands::mail::mail_account_save,
            commands::mail::mail_account_set_enabled,
            commands::mail::mail_account_delete,
            commands::mail::mail_folders_list,
            commands::mail::mail_messages_list,
            commands::mail::mail_threads_list,
            commands::mail::mail_message_get,
            commands::mail::mail_thread_get,
            commands::mail::mail_account_oauth_authorize,
            commands::mail::mail_account_sync,
            commands::mail::mail_sync_all,
            commands::mail::mail_settings_get,
            commands::mail::mail_settings_save,
            commands::mail::mail_message_set_read,
            commands::mail::mail_message_set_starred,
            commands::mail::mail_message_move,
            commands::mail::mail_message_delete_permanently,
            commands::mail::mail_attachment_download,
            commands::mail::mail_attachment_save_to_personal_files,
            commands::mail::mail_attachment_open,
            commands::mail::mail_attachment_reveal,
            commands::mail_compose::mail_compose_signature_get,
            commands::mail_compose::mail_compose_signature_save,
            commands::mail_compose::mail_contact_suggestions,
            commands::mail_compose::mail_compose_drafts_list,
            commands::mail_compose::mail_compose_draft_get,
            commands::mail_compose::mail_compose_draft_create,
            commands::mail_compose::mail_compose_draft_save,
            commands::mail_compose::mail_compose_attachment_add,
            commands::mail_compose::mail_compose_attachment_remove,
            commands::mail_compose::mail_compose_draft_delete,
            commands::mail_compose::mail_compose_send,
            commands::pdf_reader::pdf_reader_prepare,
            commands::pdf_reader::pdf_reader_release,
            commands::pdf_reader::pdf_reading_state_get,
            commands::pdf_reader::pdf_reading_state_save,
            commands::pdf_reader::pdf_bookmarks_list,
            commands::pdf_reader::pdf_bookmark_toggle,
            commands::pdf_reader::pdf_bookmark_set,
            commands::pdf_reader::pdf_page_text_get,
            commands::pdf_reader::pdf_ocr_page_layer_get,
            commands::pdf_reader::pdf_annotations_list,
            commands::pdf_reader::pdf_annotation_save,
            commands::pdf_reader::pdf_annotation_delete,
            commands::pdf_reader::pdf_annotations_delete_batch,
            commands::pdf_reader::pdf_annotations_append_to_literature_note,
            commands::pdf_reader::pdf_annotations_export_markdown,
            commands::pdf_reader::pdf_annotations_export_pdf,
            commands::pdf_reader::pdf_annotations_sync_to_source,
            commands::pdf_reader::pdf_external_highlight_delete,
            commands::pdf_reader::pdf_bookmark_delete,
            commands::pdf_reader::pdf_text_search,
            commands::pdf_reader::pdf_auto_ocr_index,
            commands::pdf_reader::pdf_ocr_index,
            commands::files::managed_files_list,
            commands::files::managed_files_folder_list,
            commands::files::managed_files_folder_page,
            commands::files::managed_file_get,
            commands::files::project_file_categories_list,
            commands::files::project_file_category_create,
            commands::files::project_file_category_rename,
            commands::files::project_file_category_delete,
            commands::files::project_file_folders_list,
            commands::files::project_file_folder_create,
            commands::files::project_file_folder_reveal,
            commands::files::project_file_folder_rename,
            commands::files::project_file_folder_delete,
            commands::files::project_file_folder_trash,
            commands::files::managed_files_find_conflicts,
            commands::files::managed_files_import,
            commands::files::managed_file_blank_create,
            commands::files::managed_file_duplicate,
            commands::files::managed_file_rename,
            commands::files::managed_file_move,
            commands::files::managed_file_delete,
            commands::files::managed_file_absolute_path,
            commands::files::managed_files_reconcile_project,
            commands::files::project_storage_reconcile,
            commands::files::project_storage_root,
            commands::files::managed_file_prepare_open,
            commands::files::managed_files_sync,
            commands::files::file_versions_list,
            commands::files::file_version_restore,
            commands::files::archive_extract,
            commands::files::archive_extract_zip,
            commands::files::open_external_path,
            commands::files::reveal_external_path,
        ])
        .run(tauri::generate_context!())
        .expect("failed to run G Research Cockpit");
}

fn run_file_watch_if_due(root: &std::path::Path, pool: &crate::db::DbPool) -> Result<(), String> {
    use chrono::{DateTime, Duration as ChronoDuration};
    use rusqlite::OptionalExtension;

    let connection = pool.get().map_err(|error| error.to_string())?;
    let enabled: String = connection
        .query_row(
            "SELECT COALESCE((SELECT value FROM app_settings WHERE key='file_watch_enabled'),'true')",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if enabled != "true" {
        return Ok(());
    }
    let interval: i64 = connection
        .query_row(
            "SELECT CAST(COALESCE((SELECT value FROM app_settings WHERE key='file_watch_interval_minutes'),'5') AS INTEGER)",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    let last: Option<String> = connection
        .query_row(
            "SELECT value FROM app_settings WHERE key='file_watch_last_at'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let due = last
        .as_deref()
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map(|value| {
            services::timezone::now() >= value + ChronoDuration::minutes(interval.clamp(1, 1_440))
        })
        .unwrap_or(true);
    drop(connection);
    if !due {
        return Ok(());
    }
    let mut changed = commands::files::sync_all_external_changes(root, pool)?;
    changed += services::workspace_file_sync::sync_personal_workspace(root, pool)?.total_changes();
    changed += services::workspace_file_sync::sync_all_competition_workspaces(root, pool)?;
    let connection = pool.get().map_err(|error| error.to_string())?;
    connection
        .execute(
            "INSERT INTO app_settings(key,value,updated_at) VALUES('file_watch_last_at',?1,datetime('now')) ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=datetime('now')",
            params![services::timezone::rfc3339()],
        )
        .map_err(|error| error.to_string())?;
    if changed > 0 {
        services::diagnostics::record_log(
            pool,
            "info",
            "file_watch",
            "外部文件监控完成",
            serde_json::json!({"changedFiles": changed}),
        );
    }
    Ok(())
}

fn install_panic_logging(pool: db::DbPool) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|value| (*value).to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "Rust panic（无文本消息）".to_string());
        let message = message.chars().take(2_000).collect::<String>();
        let location = info
            .location()
            .map(|value| format!("{}:{}:{}", value.file(), value.line(), value.column()))
            .unwrap_or_else(|| "unknown".to_string());
        services::diagnostics::record_log(
            &pool,
            "error",
            "rust_panic",
            "Rust 后端发生未捕获 panic",
            serde_json::json!({
                "message": message,
                "location": location,
            }),
        );
        previous(info);
    }));
}

fn mail_background_sync_cycle_complete(error_count: usize, deferred_accounts: usize) -> bool {
    error_count == 0 && deferred_accounts == 0
}

fn run_mail_sync_if_due(state: &AppState, app: &tauri::AppHandle) -> Result<(), String> {
    use chrono::{DateTime, Duration as ChronoDuration};
    use rusqlite::OptionalExtension;

    let root = state.data_root();
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let enabled: String = connection
        .query_row(
            "SELECT COALESCE((SELECT value FROM app_settings WHERE key='mail_background_sync_enabled'),'true')",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if enabled != "true" {
        return Ok(());
    }
    let interval: i64 = connection
        .query_row(
            "SELECT CAST(COALESCE((SELECT value FROM app_settings WHERE key='mail_sync_interval_minutes'),'15') AS INTEGER)",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    let last: Option<String> = connection
        .query_row(
            "SELECT NULLIF(value,'') FROM app_settings WHERE key='mail_last_background_sync_at'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?
        .flatten();
    let due = last
        .as_deref()
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map(|value| {
            services::timezone::now() >= value + ChronoDuration::minutes(interval.clamp(1, 1_440))
        })
        .unwrap_or(true);
    let limit: usize = connection
        .query_row(
            "SELECT CAST(COALESCE((SELECT value FROM app_settings WHERE key='mail_initial_sync_limit'),'100') AS INTEGER)",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap_or(100)
        .clamp(1, 1_000) as usize;
    let accounts = {
        let mut statement = connection
            .prepare(
                "SELECT id,last_synced_at FROM mail_accounts \
                 WHERE enabled=1 ORDER BY display_name COLLATE NOCASE,id",
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?.is_some(),
                ))
            })
            .map_err(|error| error.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?
    };
    drop(connection);
    if !due {
        return Ok(());
    }

    let started_at = services::timezone::rfc3339();
    let account_total = accounts.len();
    let coordinator = state.task_coordinator();
    let mut errors = Vec::new();
    let mut synced_accounts = 0_usize;
    let mut deferred_accounts = 0_usize;
    let mut messages_added = 0_i64;
    let mut messages_updated = 0_i64;
    let mut notification_eligible_accounts = HashSet::new();
    for (account_id, had_previous_sync) in accounts {
        let lease = match coordinator.begin(None, "邮箱同步", format!("mail-account:{account_id}"))
        {
            Ok(lease) => lease,
            Err(_) => {
                deferred_accounts += 1;
                continue;
            }
        };
        match services::mail_sync::sync_account_with_cancel(
            &root,
            &pool,
            &account_id,
            limit,
            false,
            &|| lease.is_cancelled(),
        ) {
            Ok(result) => {
                synced_accounts += 1;
                messages_added += result.messages_added;
                messages_updated += result.messages_updated;
                if had_previous_sync {
                    notification_eligible_accounts.insert(account_id.clone());
                }
            }
            Err(error) if error == "邮箱同步已取消" => {
                deferred_accounts += 1;
            }
            Err(error) => errors.push(format!("{account_id}: {error}")),
        }
    }

    let connection = pool.get().map_err(|error| error.to_string())?;
    // Only advance the watermark when every enabled account really ran. A manual
    // sync can temporarily hold an account resource; treating that as success
    // would postpone the skipped account until the next full interval.
    if mail_background_sync_cycle_complete(errors.len(), deferred_accounts) {
        connection
            .execute(
                "INSERT INTO app_settings(key,value,updated_at) VALUES('mail_last_background_sync_at',?1,datetime('now')) ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=datetime('now')",
                params![services::timezone::rfc3339()],
            )
            .map_err(|error| error.to_string())?;
    }
    let notify: String = connection
        .query_row(
            "SELECT COALESCE((SELECT value FROM app_settings WHERE key='mail_notify_new_messages'),'true')",
            [],
            |row| row.get(0),
        )
        .unwrap_or_else(|_| "true".into());
    if notify == "true" && !notification_eligible_accounts.is_empty() {
        let notify_inbox_only: String = connection
            .query_row(
                "SELECT COALESCE((SELECT value FROM app_settings WHERE key='mail_notify_inbox_only'),'true')",
                [],
                |row| row.get(0),
            )
            .unwrap_or_else(|_| "true".into());
        let notify_unread_only: String = connection
            .query_row(
                "SELECT COALESCE((SELECT value FROM app_settings WHERE key='mail_notify_unread_only'),'true')",
                [],
                |row| row.get(0),
            )
            .unwrap_or_else(|_| "true".into());
        let disabled_accounts: String = connection
            .query_row(
                "SELECT COALESCE((SELECT value FROM app_settings WHERE key='mail_notification_disabled_accounts'),'[]')",
                [],
                |row| row.get(0),
            )
            .unwrap_or_else(|_| "[]".into());
        let disabled_accounts = serde_json::from_str::<Vec<String>>(&disabled_accounts)
            .unwrap_or_default()
            .into_iter()
            .collect::<HashSet<_>>();

        let mut statement = connection
            .prepare(
                r#"
SELECT m.id,m.account_id,a.display_name,
       CASE WHEN trim(m.subject)='' THEN '(无主题)' ELSE m.subject END,
       trim(CASE WHEN trim(m.sender_name)='' THEN m.sender_email
                 ELSE m.sender_name || ' <' || m.sender_email || '>' END),
       m.is_read,f.special_use,m.created_at,
       COALESCE(NULLIF(lower(trim(m.message_id_header)),''),m.id)
FROM mail_messages m
JOIN mail_folders f ON f.id=m.folder_id
JOIN mail_accounts a ON a.id=m.account_id
WHERE m.remote_deleted=0 AND datetime(m.created_at)>=datetime(?1)
ORDER BY datetime(m.created_at) DESC,m.id
LIMIT 500
"#,
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map(params![&started_at], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, i64>(5)? != 0,
                    row.get::<_, String>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, String>(8)?,
                ))
            })
            .map_err(|error| error.to_string())?;

        let mut candidates: HashMap<String, MailNotificationCandidate> = HashMap::new();
        for row in rows {
            let (
                message_id,
                account_id,
                account_name,
                subject,
                sender,
                is_read,
                folder_use,
                created_at,
                canonical_id,
            ) = row.map_err(|error| error.to_string())?;
            if !notification_eligible_accounts.contains(&account_id)
                || disabled_accounts.contains(&account_id)
                || (notify_unread_only == "true" && is_read)
                || (notify_inbox_only == "true" && folder_use != "inbox")
                || (notify_inbox_only != "true"
                    && matches!(folder_use.as_str(), "sent" | "drafts" | "trash" | "junk"))
            {
                continue;
            }
            let key = format!("{account_id}:{canonical_id}");
            let candidate = MailNotificationCandidate {
                message_id,
                account_id,
                account_name,
                subject,
                sender,
                inbox: folder_use == "inbox",
                created_at,
            };
            match candidates.get(&key) {
                Some(existing) if existing.inbox && !candidate.inbox => {}
                _ => {
                    candidates.insert(key, candidate);
                }
            }
        }
        let mut candidates = candidates.into_values().collect::<Vec<_>>();
        candidates.sort_by(|left, right| right.created_at.cmp(&left.created_at));

        const INDIVIDUAL_NOTIFICATION_LIMIT: usize = 4;
        let individual_count = candidates.len().min(INDIVIDUAL_NOTIFICATION_LIMIT);
        for candidate in candidates.iter().take(individual_count) {
            let body = if candidate.account_name.trim().is_empty() {
                candidate.sender.clone()
            } else {
                format!("{} · {}", candidate.sender, candidate.account_name)
            };
            connection
                .execute(
                    "INSERT INTO notifications(id,title,body,category,entity_type,entity_id,action_path) \
                     VALUES(?1,?2,?3,'mail','mail_message',?4,?5)",
                    params![
                        Uuid::new_v4().to_string(),
                        &candidate.subject,
                        body,
                        &candidate.message_id,
                        format!("/mail?message={}", candidate.message_id)
                    ],
                )
                .map_err(|error| error.to_string())?;
        }
        if candidates.len() > INDIVIDUAL_NOTIFICATION_LIMIT {
            let remaining = candidates.len() - INDIVIDUAL_NOTIFICATION_LIMIT;
            let account_count = candidates
                .iter()
                .map(|item| item.account_id.as_str())
                .collect::<HashSet<_>>()
                .len();
            connection
                .execute(
                    "INSERT INTO notifications(id,title,body,category,action_path) \
                     VALUES(?1,?2,?3,'mail','/mail')",
                    params![
                        Uuid::new_v4().to_string(),
                        format!("还有 {remaining} 封新邮件"),
                        format!(
                            "本轮同步共发现 {} 封新邮件 · {account_count} 个邮箱账号",
                            candidates.len()
                        ),
                    ],
                )
                .map_err(|error| error.to_string())?;
        }
    }
    if account_total > 0 {
        let status = if mail_background_sync_cycle_complete(errors.len(), deferred_accounts) {
            "completed"
        } else if synced_accounts > 0 {
            "partial"
        } else if errors.is_empty() {
            "deferred"
        } else {
            "failed"
        };
        let _ = app.emit(
            MAIL_BACKGROUND_SYNC_EVENT,
            serde_json::json!({
                "status": status,
                "accountsTotal": account_total,
                "accountsSynced": synced_accounts,
                "accountsDeferred": deferred_accounts,
                "accountsFailed": errors.len(),
                "messagesAdded": messages_added,
                "messagesUpdated": messages_updated,
                "completedAt": services::timezone::rfc3339(),
            }),
        );
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("；"))
    }
}

fn record_maintenance_error(state: &AppState, title: &str, error: &str) {
    if let Ok(connection) = state.pool().get() {
        let _ = connection.execute(
            "INSERT INTO notifications(id,title,body,category) VALUES(?1,?2,?3,'system_error')",
            params![Uuid::new_v4().to_string(), title, error],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::mail_background_sync_cycle_complete;

    #[test]
    fn background_mail_sync_watermark_requires_every_account_to_finish() {
        assert!(mail_background_sync_cycle_complete(0, 0));
        assert!(!mail_background_sync_cycle_complete(1, 0));
        assert!(!mail_background_sync_cycle_complete(0, 1));
        assert!(!mail_background_sync_cycle_complete(2, 3));
    }
}
