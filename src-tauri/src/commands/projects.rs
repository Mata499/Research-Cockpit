use crate::{
    db::DbPool,
    models::*,
    services::{storage, timezone, trash, workspace},
    state::AppState,
};
use chrono::NaiveDate;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{HashMap, HashSet};
use tauri::State;
use uuid::Uuid;

fn bool_i64(value: Option<bool>) -> i64 {
    i64::from(value.unwrap_or(false))
}

fn clamp_page(offset: Option<i64>, limit: Option<i64>) -> (i64, i64) {
    (
        offset.unwrap_or(0).max(0),
        limit.unwrap_or(24).clamp(1, 500),
    )
}

fn map_project(row: &rusqlite::Row<'_>) -> rusqlite::Result<ProjectSummary> {
    Ok(ProjectSummary {
        id: row.get(0)?,
        name: row.get(1)?,
        status: row.get(2)?,
        current_stage: row.get(3)?,
        progress: row.get(4)?,
        planned_end_date: row.get(5)?,
        nearest_deadline: row.get(6)?,
        blocked_count: row.get(7)?,
        priority: row.get(8)?,
        pinned: row.get::<_, i64>(9)? != 0,
        description: row.get(10)?,
        updated_at: row.get(11)?,
    })
}

fn map_task(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskItem> {
    Ok(TaskItem {
        id: row.get(0)?,
        project_id: row.get(1)?,
        parent_id: row.get(2)?,
        stage_id: row.get(3)?,
        stage_name: row.get(4)?,
        title: row.get(5)?,
        description: row.get(6)?,
        status: row.get(7)?,
        importance: row.get(8)?,
        due_at: row.get(9)?,
        estimated_minutes: row.get(10)?,
        weight: row.get(11)?,
        progress: row.get(12)?,
        dependency_blocked: row.get::<_, i64>(13)? != 0,
        created_at: row.get(14)?,
        updated_at: row.get(15)?,
    })
}

fn map_experiment(row: &rusqlite::Row<'_>) -> rusqlite::Result<ExperimentItem> {
    Ok(ExperimentItem {
        id: row.get(0)?,
        project_id: row.get(1)?,
        title: row.get(2)?,
        status: row.get(3)?,
        experiment_date: row.get(4)?,
        summary: row.get(5)?,
        content_json: row.get(6)?,
        content_text: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
    })
}

fn map_file(row: &rusqlite::Row<'_>) -> rusqlite::Result<ManagedFile> {
    Ok(ManagedFile {
        id: row.get(0)?,
        project_id: row.get(1)?,
        category: row.get(2)?,
        folder_id: row.get(3)?,
        display_name: row.get(4)?,
        relative_path: row.get(5)?,
        extension: row.get(6)?,
        size_bytes: row.get(7)?,
        version_count: row.get(8)?,
        current_hash: row.get(9)?,
        modified_at: row.get(10)?,
        created_at: row.get(11)?,
    })
}

#[tauri::command]
pub fn projects_list(
    state: State<'_, AppState>,
    args: ProjectListArgs,
) -> Result<CursorPage<ProjectSummary>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let (offset, limit) = clamp_page(args.offset, args.limit);
    let query = crate::db::escape_like(&args.query.unwrap_or_default());
    let status = args.status.unwrap_or_default();
    let stage = args.stage.unwrap_or_default();
    let priority = args.priority.unwrap_or(0);
    let end_before = args.end_before.unwrap_or_default();
    let blocked_only = bool_i64(args.blocked_only);
    let where_sql = "WHERE (?1='' OR p.name LIKE '%'||?1||'%' ESCAPE '\\' OR p.description LIKE '%'||?1||'%' ESCAPE '\\')
        AND (?2='' OR p.status=?2)
        AND (?3=0 OR p.blocked_count>0)
        AND (?4='' OR EXISTS(SELECT 1 FROM project_stages s2 WHERE s2.project_id=p.id AND s2.name=?4))
        AND (?5=0 OR p.priority=?5)
        AND (?6='' OR (p.planned_end_date IS NOT NULL AND p.planned_end_date<=?6))";
    let count_sql = format!("SELECT COUNT(*) FROM projects p {where_sql}");
    let total: i64 = connection
        .query_row(
            &count_sql,
            params![query, status, blocked_only, stage, priority, end_before],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    let sql = format!(
        "SELECT p.id,p.name,p.status,
            (SELECT name FROM project_stages s WHERE s.id=p.current_stage_id),
            p.progress,p.planned_end_date,
            (SELECT MIN(due_at) FROM tasks t WHERE t.project_id=p.id AND t.status NOT IN ('completed','cancelled') AND due_at IS NOT NULL),
            p.blocked_count,p.priority,p.pinned,p.description,p.updated_at
         FROM projects p {where_sql}
         ORDER BY CASE p.status
                WHEN 'active' THEN 0
                WHEN 'paused' THEN 1
                WHEN 'completed' THEN 2
                WHEN 'cancelled' THEN 3
                ELSE 4
            END ASC,
            p.name COLLATE NOCASE ASC,
            p.id ASC
         LIMIT ?7 OFFSET ?8"
    );
    let mut statement = connection
        .prepare(&sql)
        .map_err(|error| error.to_string())?;
    let items = statement
        .query_map(
            params![
                query,
                status,
                blocked_only,
                stage,
                priority,
                end_before,
                limit,
                offset
            ],
            map_project,
        )
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    Ok(CursorPage {
        items,
        total,
        offset,
        limit,
    })
}

#[tauri::command]
pub fn project_create(
    state: State<'_, AppState>,
    input: ProjectCreateInput,
) -> Result<String, String> {
    let _operation = state.operation_guard();
    let name = input.name.trim();
    if name.is_empty() {
        return Err("项目名称不能为空".into());
    }
    if !matches!(input.priority, 1 | 3 | 5) {
        return Err("项目优先级无效".into());
    }

    let start_date = timezone::today();
    let planned_end_date = input
        .planned_end_date
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned);
    if let Some(end_date) = &planned_end_date {
        let start = NaiveDate::parse_from_str(&start_date, "%Y-%m-%d")
            .map_err(|error| error.to_string())?;
        let end = NaiveDate::parse_from_str(end_date, "%Y-%m-%d")
            .map_err(|_| "计划结束日期格式无效".to_string())?;
        if end < start {
            return Err("计划结束日期不能早于项目创建日期".into());
        }
    }

    let mut stages = if input.stages.is_empty() {
        default_stage_inputs()
    } else {
        input.stages
    };
    stages.sort_by_key(|stage| stage.position);
    if stages.iter().any(|stage| stage.name.trim().is_empty()) {
        return Err("阶段名称不能为空".into());
    }

    let project_id = Uuid::new_v4().to_string();
    let storage_name = workspace::project_storage_name(name, &project_id)?;
    let root = state.data_root();
    let project_root = workspace::ensure_project_layout(&root, &storage_name)?;

    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| {
        let _ = storage::remove_path(&project_root);
        error.to_string()
    })?;
    let transaction = connection.transaction().map_err(|error| {
        let _ = storage::remove_path(&project_root);
        error.to_string()
    })?;
    let database_result = (|| -> Result<(), String> {
        transaction
            .execute(
                "INSERT INTO projects(
                    id,name,goal,description,status,priority,start_date,planned_end_date,storage_name
                 ) VALUES(?1,?2,'',?3,'active',?4,?5,?6,?7)",
                params![
                    project_id,
                    name,
                    input.description,
                    input.priority,
                    start_date,
                    planned_end_date,
                    storage_name,
                ],
            )
            .map_err(|error| error.to_string())?;
        transaction
            .execute(
                "INSERT INTO project_file_categories(
                   project_id,category_key,display_name,storage_name,position,is_hidden
                 ) VALUES(?1,'experiment_data','__实验附件','实验附件',920,1)",
                params![project_id],
            )
            .map_err(|error| error.to_string())?;

        let total_weight: f64 = stages.iter().map(|stage| stage.weight.max(0.0)).sum();
        let divisor = if total_weight <= f64::EPSILON {
            stages.len().max(1) as f64
        } else {
            total_weight
        };
        let mut first_stage: Option<String> = None;
        for (position, stage) in stages.iter().enumerate() {
            let id = Uuid::new_v4().to_string();
            if first_stage.is_none() {
                first_stage = Some(id.clone());
            }
            let normalized = if total_weight <= f64::EPSILON {
                100.0 / stages.len().max(1) as f64
            } else {
                stage.weight.max(0.0) / divisor * 100.0
            };
            transaction
                .execute(
                    "INSERT INTO project_stages(id,project_id,name,weight,position)
                     VALUES(?1,?2,?3,?4,?5)",
                    params![
                        id,
                        project_id,
                        stage.name.trim(),
                        normalized,
                        position as i64
                    ],
                )
                .map_err(|error| error.to_string())?;
        }
        transaction
            .execute(
                "UPDATE projects SET current_stage_id=?2 WHERE id=?1",
                params![project_id, first_stage],
            )
            .map_err(|error| error.to_string())?;
        transaction.commit().map_err(|error| error.to_string())
    })();
    if let Err(error) = database_result {
        let cleanup = storage::remove_path(&project_root);
        return Err(match cleanup {
            Ok(()) => error,
            Err(cleanup_error) => format!("{error}；项目目录清理失败：{cleanup_error}"),
        });
    }
    Ok(project_id)
}

#[tauri::command]
pub fn project_update(state: State<'_, AppState>, input: ProjectUpdateInput) -> Result<(), String> {
    let _operation = state.operation_guard();
    let name = input.name.trim();
    if name.is_empty() {
        return Err("项目名称不能为空".into());
    }
    if !matches!(input.priority, 1 | 3 | 5) {
        return Err("项目优先级无效".into());
    }

    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let (start_date, old_name, old_storage_name): (String, String, String) = connection
        .query_row(
            "SELECT COALESCE(start_date,substr(created_at,1,10)),name,storage_name FROM projects WHERE id=?1",
            params![input.id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "项目不存在".to_string())?;
    let old_storage_name = if old_storage_name.trim().is_empty() {
        workspace::project_storage_name(&old_name, &input.id)?
    } else {
        old_storage_name
    };
    let new_storage_name = workspace::project_storage_name(name, &input.id)?;
    let planned_end_date = input
        .planned_end_date
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned);
    if let Some(end_date) = &planned_end_date {
        let start = NaiveDate::parse_from_str(&start_date, "%Y-%m-%d")
            .map_err(|_| "项目开始日期格式无效".to_string())?;
        let end = NaiveDate::parse_from_str(end_date, "%Y-%m-%d")
            .map_err(|_| "计划结束日期格式无效".to_string())?;
        if end < start {
            return Err("计划结束日期不能早于项目开始日期".into());
        }
    }

    let root = state.data_root();
    let old_root = workspace::project_root(&root, &old_storage_name);
    let new_root = workspace::project_root(&root, &new_storage_name);
    workspace::ensure_project_layout(&root, &old_storage_name)?;
    let moved = old_root != new_root;
    if moved {
        if new_root.exists() {
            return Err(format!("目标项目目录已存在：{}", new_root.display()));
        }
        storage::move_path(&old_root, &new_root)?;
    }

    let old_prefix = storage::relative_string(&root, &old_root)?;
    let new_prefix = storage::relative_string(&root, &new_root)?;
    let transaction = connection.transaction().map_err(|error| {
        if moved {
            let _ = storage::move_path(&new_root, &old_root);
        }
        error.to_string()
    })?;
    let database_result = (|| -> Result<(), String> {
        let changed = transaction
            .execute(
                "UPDATE projects
                 SET name=?2,description=?3,priority=?4,planned_end_date=?5,storage_name=?6,
                     updated_at=datetime('now')
                 WHERE id=?1",
                params![
                    input.id,
                    name,
                    input.description,
                    input.priority,
                    planned_end_date,
                    new_storage_name,
                ],
            )
            .map_err(|error| error.to_string())?;
        if changed != 1 {
            return Err("项目不存在".into());
        }
        if moved {
            let old_slash = format!("{}/", old_prefix.trim_end_matches('/'));
            let new_slash = format!("{}/", new_prefix.trim_end_matches('/'));
            transaction
                .execute(
                    "UPDATE managed_files SET relative_path=?2 || substr(relative_path,length(?1)+1),updated_at=datetime('now') WHERE project_id=?3 AND substr(relative_path,1,length(?1))=?1",
                    params![old_slash, new_slash, input.id],
                )
                .map_err(|error| error.to_string())?;
            transaction
                .execute(
                    "UPDATE file_versions SET relative_path=?2 || substr(relative_path,length(?1)+1) WHERE file_id IN (SELECT id FROM managed_files WHERE project_id=?3) AND substr(relative_path,1,length(?1))=?1",
                    params![old_slash, new_slash, input.id],
                )
                .map_err(|error| error.to_string())?;
        }
        transaction.commit().map_err(|error| error.to_string())
    })();
    if let Err(error) = database_result {
        if moved {
            let rollback = storage::move_path(&new_root, &old_root);
            return Err(match rollback {
                Ok(()) => format!("更新项目失败，项目目录已恢复：{error}"),
                Err(rollback_error) => {
                    format!("更新项目失败：{error}；项目目录回滚失败：{rollback_error}")
                }
            });
        }
        return Err(error);
    }
    workspace::ensure_project_layout(&root, &new_storage_name)?;
    Ok(())
}

fn validate_project_status_transition(current: &str, target: &str) -> Result<(), String> {
    if current == target {
        return Ok(());
    }
    let allowed = matches!(
        (current, target),
        ("active", "paused")
            | ("active", "completed")
            | ("active", "cancelled")
            | ("paused", "active")
            | ("paused", "completed")
            | ("paused", "cancelled")
            | ("completed", "active")
            | ("cancelled", "active")
    );
    if allowed {
        Ok(())
    } else {
        Err(format!("不支持从“{current}”切换到“{target}”"))
    }
}

fn normalized_completion_date(value: Option<&str>) -> Result<String, String> {
    let value = value.map(str::trim).filter(|item| !item.is_empty());
    let date = value.map(ToOwned::to_owned).unwrap_or_else(timezone::today);
    NaiveDate::parse_from_str(&date, "%Y-%m-%d").map_err(|_| "完成日期格式无效".to_string())?;
    Ok(date)
}

fn project_status_record(connection: &Connection, project_id: &str) -> Result<String, String> {
    connection
        .query_row(
            "SELECT status FROM projects WHERE id=?1",
            params![project_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "项目不存在".to_string())
}

fn set_project_status_record(
    connection: &Connection,
    project_id: &str,
    target: &str,
) -> Result<(), String> {
    if !matches!(target, "active" | "paused" | "completed" | "cancelled") {
        return Err("项目状态无效".into());
    }
    let current = project_status_record(connection, project_id)?;
    validate_project_status_transition(&current, target)?;
    if current == target {
        return Ok(());
    }

    if target == "completed" {
        connection
            .execute(
                "UPDATE projects
                 SET status='completed',progress=100.0,blocked_count=0,current_stage_id=NULL,
                     updated_at=datetime('now')
                 WHERE id=?1",
                params![project_id],
            )
            .map_err(|error| error.to_string())?;
        connection
            .execute(
                "UPDATE project_stages
                 SET progress=100.0,updated_at=datetime('now')
                 WHERE project_id=?1",
                params![project_id],
            )
            .map_err(|error| error.to_string())?;
        return Ok(());
    }

    connection
        .execute(
            "UPDATE projects SET status=?2,updated_at=datetime('now') WHERE id=?1",
            params![project_id, target],
        )
        .map_err(|error| error.to_string())?;
    if target == "active" {
        recompute_project(connection, project_id)?;
    }
    Ok(())
}

#[tauri::command]
pub fn project_set_status(
    state: State<'_, AppState>,
    input: ProjectStatusInput,
) -> Result<(), String> {
    let _operation = state.operation_guard();
    let target = input.status.trim();
    if target == "completed" {
        return Err("请使用“完成项目”操作，以便确认是否收录成果".into());
    }
    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    set_project_status_record(&transaction, &input.id, target)?;
    transaction.commit().map_err(|error| error.to_string())
}

#[tauri::command]
pub fn project_complete(
    state: State<'_, AppState>,
    input: ProjectCompleteInput,
) -> Result<Option<String>, String> {
    let _operation = state.operation_guard();
    let completed_at = normalized_completion_date(input.completed_at.as_deref())?;
    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    let (project_name, project_description, current_status): (String, String, String) = transaction
        .query_row(
            "SELECT name,description,status FROM projects WHERE id=?1",
            params![input.id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "项目不存在".to_string())?;
    validate_project_status_transition(&current_status, "completed")?;
    if current_status != "completed" {
        set_project_status_record(&transaction, &input.id, "completed")?;
    }

    let mut achievement_id: Option<String> = transaction
        .query_row(
            "SELECT id FROM achievements WHERE project_id=?1 ORDER BY created_at LIMIT 1",
            params![input.id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;

    if input.create_achievement {
        let title = input.achievement_title.trim();
        let title = if title.is_empty() {
            project_name.as_str()
        } else {
            title
        };
        let summary = input.summary.trim();
        let summary = if summary.is_empty() {
            plain_text_summary(&project_description)
        } else {
            summary.to_string()
        };
        let details = input.details.trim();
        if let Some(existing_id) = achievement_id.as_deref() {
            transaction
                .execute(
                    "UPDATE achievements
                     SET title=?2,summary=?3,details=?4,completed_at=?5
                     WHERE id=?1",
                    params![existing_id, title, summary, details, completed_at],
                )
                .map_err(|error| error.to_string())?;
        } else {
            let id = Uuid::new_v4().to_string();
            transaction
                .execute(
                    "INSERT INTO achievements(id,project_id,title,summary,details,completed_at)
                     VALUES(?1,?2,?3,?4,?5,?6)",
                    params![id, input.id, title, summary, details, completed_at],
                )
                .map_err(|error| error.to_string())?;
            achievement_id = Some(id);
        }
    }

    transaction.commit().map_err(|error| error.to_string())?;
    Ok(achievement_id)
}

#[tauri::command]
pub fn project_get(state: State<'_, AppState>, id: String) -> Result<ProjectDetail, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let summary = connection
        .query_row(
            "SELECT p.id,p.name,p.status,
                (SELECT name FROM project_stages s WHERE s.id=p.current_stage_id),
                p.progress,p.planned_end_date,
                (SELECT MIN(due_at) FROM tasks t WHERE t.project_id=p.id AND t.status NOT IN ('completed','cancelled') AND due_at IS NOT NULL),
                p.blocked_count,p.priority,p.pinned,p.description,p.updated_at
             FROM projects p WHERE p.id=?1",
            params![id],
            map_project,
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "项目不存在".to_string())?;
    let (goal, start_date, created_at, achievement_id): (
        String,
        Option<String>,
        String,
        Option<String>,
    ) = connection
        .query_row(
            "SELECT goal,start_date,created_at,
                (SELECT id FROM achievements WHERE project_id=projects.id ORDER BY created_at LIMIT 1)
             FROM projects WHERE id=?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            "SELECT id,project_id,name,weight,position,progress,
                    (SELECT COUNT(*) FROM tasks t WHERE t.stage_id=project_stages.id)
             FROM project_stages WHERE project_id=?1 ORDER BY position",
        )
        .map_err(|error| error.to_string())?;
    let stages = statement
        .query_map(params![id], |row| {
            Ok(ProjectStage {
                id: row.get(0)?,
                project_id: row.get(1)?,
                name: row.get(2)?,
                weight: row.get(3)?,
                position: row.get(4)?,
                progress: row.get(5)?,
                task_count: row.get(6)?,
            })
        })
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    let counts = ProjectCounts {
        tasks: count_project_rows(&connection, "tasks", &id)?,
        experiments: count_project_rows(&connection, "experiments", &id)?,
        literature: connection
            .query_row(
                "SELECT COUNT(*) FROM literature_projects WHERE project_id=?1",
                params![id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?,
        files: count_project_rows(&connection, "managed_files", &id)?,
    };
    Ok(ProjectDetail {
        summary,
        goal,
        start_date,
        created_at,
        achievement_id,
        stages,
        counts,
    })
}

#[tauri::command]
pub fn project_overview(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<ProjectOverview, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let tasks = query_tasks(&connection, &project_id, 8, None, None)?;
    let mut experiment_statement = connection
        .prepare(
            "SELECT id,project_id,title,status,experiment_date,summary,content_json,
                    content_markdown,created_at,updated_at
             FROM experiments
             WHERE project_id=?1
             ORDER BY CASE WHEN status='in_progress' THEN 0 ELSE 1 END,
                      experiment_date DESC,created_at DESC
             LIMIT 2",
        )
        .map_err(|error| error.to_string())?;
    let experiments = experiment_statement
        .query_map(params![project_id], map_experiment)
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    let mut file_statement = connection
        .prepare(
            "SELECT id,project_id,category,folder_id,display_name,relative_path,extension,
                    size_bytes,version_count,current_hash,modified_at,created_at
             FROM managed_files WHERE project_id=?1
             ORDER BY modified_at DESC LIMIT 8",
        )
        .map_err(|error| error.to_string())?;
    let files = file_statement
        .query_map(params![project_id], map_file)
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    Ok(ProjectOverview {
        tasks,
        experiments,
        files,
    })
}

#[tauri::command]
pub async fn project_delete(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = state.operation_guard();
        let root = state.data_root();
        let pool = state.pool();
        trash::delete_project(&root, &pool, &id)
    })
    .await
    .map_err(|error| format!("项目删除后台任务异常：{error}"))?
}

#[tauri::command]
pub fn tasks_list(
    state: State<'_, AppState>,
    args: TaskListArgs,
) -> Result<CursorPage<TaskItem>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let (offset, limit) = clamp_page(args.offset, args.limit);
    let status = args.status.unwrap_or_default();
    let stage_id = args.stage_id.unwrap_or_default();
    let query = args.query.unwrap_or_default();
    let total = connection
        .query_row(
            "SELECT COUNT(*) FROM tasks
             WHERE project_id=?1 AND (?2='' OR status=?2)
               AND (
                 ?3=''
                 OR (?3='__unassigned__' AND stage_id IS NULL)
                 OR stage_id=?3
               )
               AND (?4='' OR title LIKE '%'||?4||'%' ESCAPE '\\')",
            params![
                args.project_id,
                status,
                stage_id,
                crate::db::escape_like(&query)
            ],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    let sql = "SELECT t.id,t.project_id,t.parent_id,t.stage_id,s.name,t.title,t.description,
                      t.status,t.importance,t.due_at,t.estimated_minutes,t.weight,t.progress,
                      EXISTS(
                        SELECT 1 FROM task_dependencies d
                        JOIN tasks p ON p.id=d.depends_on_task_id
                        WHERE d.task_id=t.id AND p.status NOT IN ('completed','cancelled')
                      ),
                      t.created_at,t.updated_at
               FROM tasks t
               LEFT JOIN project_stages s ON s.id=t.stage_id
               WHERE t.project_id=?1 AND (?2='' OR t.status=?2)
                 AND (
                   ?3=''
                   OR (?3='__unassigned__' AND t.stage_id IS NULL)
                   OR t.stage_id=?3
                 )
                 AND (?4='' OR t.title LIKE '%'||?4||'%' ESCAPE '\\')
               ORDER BY CASE t.status
                    WHEN 'blocked' THEN 0
                    WHEN 'in_progress' THEN 1
                    WHEN 'waiting' THEN 2
                    WHEN 'not_started' THEN 3
                    ELSE 4 END,
                    CASE WHEN t.due_at IS NULL THEN 1 ELSE 0 END,
                    t.due_at,t.created_at
               LIMIT ?5 OFFSET ?6";
    let mut statement = connection.prepare(sql).map_err(|error| error.to_string())?;
    let items = statement
        .query_map(
            params![
                args.project_id,
                status,
                stage_id,
                crate::db::escape_like(&query),
                limit,
                offset
            ],
            map_task,
        )
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    Ok(CursorPage {
        items,
        total,
        offset,
        limit,
    })
}

fn task_status_progress(status: &str) -> f64 {
    if status == "completed" {
        100.0
    } else {
        0.0
    }
}

fn validate_task_write_fields(title: &str, importance: &str, weight: f64) -> Result<(), String> {
    if title.trim().is_empty() {
        return Err("任务名称不能为空".into());
    }
    if title.trim().chars().count() > 200 {
        return Err("任务名称不能超过 200 个字符".into());
    }
    if !matches!(importance, "low" | "normal" | "high" | "critical") {
        return Err("任务重要程度无效".into());
    }
    if weight <= 0.0 || !weight.is_finite() {
        return Err("任务权重必须是大于 0 的有效数字".into());
    }
    Ok(())
}

pub(crate) fn ensure_project_mutable(
    connection: &Connection,
    project_id: &str,
) -> Result<(), String> {
    let status: Option<String> = connection
        .query_row(
            "SELECT status FROM projects WHERE id=?1",
            params![project_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    match status.as_deref() {
        Some("active" | "paused") => Ok(()),
        Some("completed") => Err("项目已完成，请先重新打开项目后再修改任务或阶段".into()),
        Some("cancelled") => Err("项目已取消，请先恢复项目后再修改任务或阶段".into()),
        Some(_) => Err("项目状态无效".into()),
        None => Err("项目不存在".into()),
    }
}

fn ensure_stage_belongs_to_project(
    connection: &Connection,
    stage_id: &str,
    project_id: &str,
) -> Result<(), String> {
    let owner: Option<String> = connection
        .query_row(
            "SELECT project_id FROM project_stages WHERE id=?1",
            params![stage_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    if owner.as_deref() != Some(project_id) {
        return Err("所选阶段不属于当前项目".into());
    }
    Ok(())
}

#[tauri::command]
pub fn task_create(state: State<'_, AppState>, input: TaskCreateInput) -> Result<String, String> {
    validate_task_write_fields(&input.title, &input.importance, input.weight)?;

    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    ensure_project_mutable(&transaction, &input.project_id)?;
    ensure_stage_belongs_to_project(&transaction, &input.stage_id, &input.project_id)?;

    let id = Uuid::new_v4().to_string();
    transaction
        .execute(
            "INSERT INTO tasks(
                id,project_id,parent_id,stage_id,title,description,status,importance,
                due_at,estimated_minutes,weight,progress
             ) VALUES(?1,?2,NULL,?3,?4,?5,'not_started',?6,NULL,NULL,?7,0)",
            params![
                id,
                input.project_id,
                input.stage_id,
                input.title.trim(),
                input.description,
                input.importance,
                input.weight
            ],
        )
        .map_err(|error| error.to_string())?;
    recompute_project(&transaction, &input.project_id)?;
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(id)
}

#[tauri::command]
pub fn task_update(state: State<'_, AppState>, input: TaskUpdateInput) -> Result<(), String> {
    validate_task_write_fields(&input.title, &input.importance, input.weight)?;

    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    let project_id: String = transaction
        .query_row(
            "SELECT project_id FROM tasks WHERE id=?1",
            params![input.id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "任务不存在".to_string())?;
    ensure_project_mutable(&transaction, &project_id)?;
    ensure_stage_belongs_to_project(&transaction, &input.stage_id, &project_id)?;

    let changed = transaction
        .execute(
            "UPDATE tasks
             SET stage_id=?2,title=?3,description=?4,importance=?5,weight=?6,
                 updated_at=datetime('now')
             WHERE id=?1",
            params![
                input.id,
                input.stage_id,
                input.title.trim(),
                input.description,
                input.importance,
                input.weight,
            ],
        )
        .map_err(|error| error.to_string())?;
    if changed != 1 {
        return Err("任务不存在".into());
    }
    recompute_project(&transaction, &project_id)?;
    transaction.commit().map_err(|error| error.to_string())
}

#[tauri::command]
pub fn task_delete(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    let project_id: String = transaction
        .query_row(
            "SELECT project_id FROM tasks WHERE id=?1",
            params![id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "任务不存在".to_string())?;
    ensure_project_mutable(&transaction, &project_id)?;

    transaction
        .execute(
            "UPDATE tasks SET parent_id=NULL,updated_at=datetime('now') WHERE parent_id=?1",
            params![id],
        )
        .map_err(|error| error.to_string())?;
    let changed = transaction
        .execute("DELETE FROM tasks WHERE id=?1", params![id])
        .map_err(|error| error.to_string())?;
    if changed != 1 {
        return Err("任务不存在".into());
    }
    recompute_project(&transaction, &project_id)?;
    transaction.commit().map_err(|error| error.to_string())
}

#[tauri::command]
pub fn task_set_status(
    state: State<'_, AppState>,
    id: String,
    status: String,
) -> Result<(), String> {
    if !matches!(
        status.as_str(),
        "not_started" | "in_progress" | "waiting" | "blocked" | "completed" | "cancelled"
    ) {
        return Err("任务状态无效".into());
    }
    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    let project_id: String = transaction
        .query_row(
            "SELECT project_id FROM tasks WHERE id=?1",
            params![id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "任务不存在".to_string())?;
    ensure_project_mutable(&transaction, &project_id)?;
    let progress = task_status_progress(&status);
    transaction
        .execute(
            "UPDATE tasks SET status=?2,progress=?3,updated_at=datetime('now') WHERE id=?1",
            params![id, status, progress],
        )
        .map_err(|error| error.to_string())?;
    recompute_project(&transaction, &project_id)?;
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(())
}

fn validate_stage_save_input(input: &ProjectStagesSaveInput) -> Result<(), String> {
    if input.stages.is_empty() {
        return Err("项目至少需要保留一个阶段".into());
    }
    if input.stages.len() > 50 {
        return Err("单个项目最多支持 50 个阶段".into());
    }

    let mut keys = HashSet::new();
    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    let mut total_weight = 0.0;
    for stage in &input.stages {
        let name = stage.name.trim();
        if name.is_empty() {
            return Err("阶段名称不能为空".into());
        }
        if name.chars().count() > 120 {
            return Err("阶段名称不能超过 120 个字符".into());
        }
        if stage.key.trim().is_empty() || !keys.insert(stage.key.clone()) {
            return Err("阶段标识无效或重复".into());
        }
        if let Some(id) = &stage.id {
            if !ids.insert(id.clone()) {
                return Err("阶段不能重复提交".into());
            }
        }
        if !names.insert(name.to_lowercase()) {
            return Err("同一项目中的阶段名称不能重复".into());
        }
        if stage.weight <= 0.0 || !stage.weight.is_finite() {
            return Err("阶段权重必须是大于 0 的有效数字".into());
        }
        total_weight += stage.weight;
    }
    if !total_weight.is_finite() || total_weight <= f64::EPSILON {
        return Err("阶段权重总和无效".into());
    }
    Ok(())
}

fn apply_project_stages(
    connection: &Connection,
    input: &ProjectStagesSaveInput,
) -> Result<(), String> {
    ensure_project_mutable(connection, &input.project_id)?;

    let existing_ids = {
        let mut statement = connection
            .prepare("SELECT id FROM project_stages WHERE project_id=?1")
            .map_err(|error| error.to_string())?;
        let values = statement
            .query_map(params![input.project_id.as_str()], |row| {
                row.get::<_, String>(0)
            })
            .map_err(|error| error.to_string())?
            .collect::<Result<HashSet<_>, _>>()
            .map_err(|error| error.to_string())?;
        values
    };
    if existing_ids.is_empty() {
        return Err("项目阶段数据异常：没有可管理的阶段".into());
    }

    let retained_ids: HashSet<String> = input
        .stages
        .iter()
        .filter_map(|stage| stage.id.clone())
        .collect();
    if !retained_ids.is_subset(&existing_ids) {
        return Err("提交的阶段不属于当前项目".into());
    }
    let removed_ids: HashSet<String> = existing_ids.difference(&retained_ids).cloned().collect();

    let mut ids_by_key = HashMap::new();
    for stage in &input.stages {
        let id = stage
            .id
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        ids_by_key.insert(stage.key.clone(), id);
    }

    let mut migrations = HashMap::new();
    for migration in &input.migrations {
        if !removed_ids.contains(&migration.from_stage_id) {
            return Err("任务迁移来源阶段不是待删除阶段".into());
        }
        let Some(target_id) = ids_by_key.get(&migration.to_stage_key) else {
            return Err("任务迁移目标阶段不存在".into());
        };
        if target_id == &migration.from_stage_id {
            return Err("任务不能迁移到原阶段".into());
        }
        if migrations
            .insert(migration.from_stage_id.clone(), target_id.clone())
            .is_some()
        {
            return Err("同一待删除阶段不能设置多个迁移目标".into());
        }
    }

    for removed_id in &removed_ids {
        let task_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM tasks WHERE stage_id=?1",
                params![removed_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if task_count > 0 && !migrations.contains_key(removed_id) {
            return Err("删除包含任务的阶段前，必须选择任务迁移目标".into());
        }
    }

    connection
        .execute(
            "UPDATE project_stages SET position=position+10000 WHERE project_id=?1",
            params![input.project_id.as_str()],
        )
        .map_err(|error| error.to_string())?;

    let total_weight: f64 = input.stages.iter().map(|stage| stage.weight).sum();
    for (position, stage) in input.stages.iter().enumerate() {
        let id = ids_by_key
            .get(&stage.key)
            .ok_or_else(|| "阶段标识解析失败".to_string())?;
        let normalized_weight = stage.weight / total_weight * 100.0;
        if stage.id.is_some() {
            let changed = connection
                .execute(
                    "UPDATE project_stages
                     SET name=?2,weight=?3,position=?4,updated_at=datetime('now')
                     WHERE id=?1 AND project_id=?5",
                    params![
                        id,
                        stage.name.trim(),
                        normalized_weight,
                        position as i64,
                        input.project_id.as_str(),
                    ],
                )
                .map_err(|error| error.to_string())?;
            if changed != 1 {
                return Err("阶段不存在或不属于当前项目".into());
            }
        } else {
            connection
                .execute(
                    "INSERT INTO project_stages(id,project_id,name,weight,position,progress)
                     VALUES(?1,?2,?3,?4,?5,0)",
                    params![
                        id,
                        input.project_id.as_str(),
                        stage.name.trim(),
                        normalized_weight,
                        position as i64,
                    ],
                )
                .map_err(|error| error.to_string())?;
        }
    }

    for removed_id in &removed_ids {
        if let Some(target_id) = migrations.get(removed_id) {
            connection
                .execute(
                    "UPDATE tasks SET stage_id=?2,updated_at=datetime('now') WHERE stage_id=?1",
                    params![removed_id, target_id],
                )
                .map_err(|error| error.to_string())?;
        }
        connection
            .execute(
                "DELETE FROM project_stages WHERE id=?1 AND project_id=?2",
                params![removed_id, input.project_id.as_str()],
            )
            .map_err(|error| error.to_string())?;
    }

    recompute_project(connection, &input.project_id)
}

#[tauri::command]
pub fn project_stages_save(
    state: State<'_, AppState>,
    input: ProjectStagesSaveInput,
) -> Result<(), String> {
    validate_stage_save_input(&input)?;
    let _operation = state.operation_guard();
    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    apply_project_stages(&transaction, &input)?;
    transaction.commit().map_err(|error| error.to_string())
}

#[tauri::command]
pub fn experiments_list(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Vec<ExperimentItem>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            "SELECT id,project_id,title,status,experiment_date,summary,content_json,
                    content_markdown,created_at,updated_at
             FROM experiments WHERE project_id=?1
             ORDER BY experiment_date DESC,created_at DESC",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map(params![project_id], map_experiment)
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn experiment_create(
    state: State<'_, AppState>,
    input: ExperimentCreateInput,
) -> Result<String, String> {
    if input.title.trim().is_empty() {
        return Err("实验名称不能为空".into());
    }
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    ensure_project_exists(&connection, &input.project_id)?;
    let id = Uuid::new_v4().to_string();
    let date = timezone::today();
    let summary = plain_text_summary(&input.content_text);
    connection
        .execute(
            "INSERT INTO experiments(
                id,project_id,title,status,experiment_date,summary,content_json,content_markdown
             ) VALUES(?1,?2,?3,'planned',?4,?5,'[]',?6)",
            params![
                id,
                input.project_id,
                input.title.trim(),
                date,
                summary,
                input.content_text
            ],
        )
        .map_err(|error| error.to_string())?;
    Ok(id)
}

#[tauri::command]
pub fn experiment_update(
    state: State<'_, AppState>,
    input: ExperimentUpdateInput,
) -> Result<(), String> {
    if input.title.trim().is_empty() {
        return Err("实验名称不能为空".into());
    }
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    let summary = plain_text_summary(&input.content_text);
    let changed = connection
        .execute(
            "UPDATE experiments
             SET title=?2,content_markdown=?3,summary=?4,updated_at=datetime('now')
             WHERE id=?1",
            params![input.id, input.title.trim(), input.content_text, summary],
        )
        .map_err(|error| error.to_string())?;
    if changed != 1 {
        return Err("实验记录不存在".into());
    }
    Ok(())
}

#[tauri::command]
pub fn experiment_files_list(
    state: State<'_, AppState>,
    experiment_id: String,
) -> Result<Vec<ManagedFile>, String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    ensure_experiment_exists(&connection, &experiment_id)?;
    let mut statement = connection
        .prepare(
            "SELECT f.id,f.project_id,f.category,f.folder_id,f.display_name,f.relative_path,f.extension,
                    f.size_bytes,f.version_count,f.current_hash,f.modified_at,f.created_at
             FROM experiment_files ef
             JOIN managed_files f ON f.id=ef.managed_file_id
             WHERE ef.experiment_id=?1
             ORDER BY ef.created_at DESC,f.display_name",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map(params![experiment_id], map_file)
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn experiment_files_attach(
    state: State<'_, AppState>,
    input: ExperimentFilesAttachInput,
) -> Result<(), String> {
    let pool = state.pool();
    let mut connection = pool.get().map_err(|error| error.to_string())?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    let project_id: String = transaction
        .query_row(
            "SELECT project_id FROM experiments WHERE id=?1",
            params![input.experiment_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "实验记录不存在".to_string())?;
    for file_id in input.file_ids {
        let file_info: Option<(String, String)> = transaction
            .query_row(
                "SELECT project_id,category FROM managed_files WHERE id=?1",
                params![file_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        let Some((file_project, category)) = file_info else {
            return Err("相关文件不存在".into());
        };
        if file_project != project_id {
            return Err("相关文件不属于当前实验所在项目".into());
        }
        if category != "experiment_data" {
            return Err("实验相关文件必须位于“实验数据”分类".into());
        }
        transaction
            .execute(
                "INSERT OR IGNORE INTO experiment_files(experiment_id,managed_file_id)
                 VALUES(?1,?2)",
                params![input.experiment_id, file_id],
            )
            .map_err(|error| error.to_string())?;
    }
    transaction.commit().map_err(|error| error.to_string())
}

#[tauri::command]
pub fn experiment_file_unlink(
    state: State<'_, AppState>,
    experiment_id: String,
    file_id: String,
) -> Result<(), String> {
    let pool = state.pool();
    let connection = pool.get().map_err(|error| error.to_string())?;
    connection
        .execute(
            "DELETE FROM experiment_files WHERE experiment_id=?1 AND managed_file_id=?2",
            params![experiment_id, file_id],
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn query_tasks(
    connection: &Connection,
    project_id: &str,
    limit: i64,
    status: Option<&str>,
    query: Option<&str>,
) -> Result<Vec<TaskItem>, String> {
    let mut statement = connection
        .prepare(
            "SELECT t.id,t.project_id,t.parent_id,t.stage_id,ps.name,t.title,t.description,
                    t.status,t.importance,t.due_at,t.estimated_minutes,t.weight,t.progress,
                    EXISTS(
                        SELECT 1 FROM task_dependencies d
                        JOIN tasks p ON p.id=d.depends_on_task_id
                        WHERE d.task_id=t.id AND p.status NOT IN ('completed','cancelled')
                    ),
                    t.created_at,t.updated_at
             FROM tasks t
             LEFT JOIN project_stages ps ON ps.id=t.stage_id
             WHERE t.project_id=?1 AND (?2='' OR t.status=?2)
               AND (?3='' OR t.title LIKE '%'||?3||'%' ESCAPE '\\')
               AND t.status NOT IN ('completed','cancelled')
             ORDER BY CASE WHEN t.status='blocked' THEN 0 ELSE 1 END,
                      CASE WHEN t.due_at IS NULL THEN 1 ELSE 0 END,
                      t.due_at,t.importance DESC
             LIMIT ?4",
        )
        .map_err(|error| error.to_string())?;
    let escaped_query = crate::db::escape_like(query.unwrap_or(""));
    let rows = statement
        .query_map(
            params![project_id, status.unwrap_or(""), escaped_query, limit],
            map_task,
        )
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())
}

pub(crate) fn repair_cached_project_progress(pool: &DbPool) -> Result<(), String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    let progress_sql = "COALESCE((
        SELECT SUM(s.progress * s.weight) / NULLIF(SUM(s.weight), 0.0)
        FROM project_stages s
        WHERE s.project_id=projects.id
    ), 0.0)";
    let sql = format!(
        "UPDATE projects
         SET progress={progress_sql}
         WHERE status<>'completed'
           AND ABS(progress - {progress_sql}) > 0.000001"
    );
    connection
        .execute(&sql, [])
        .map(|_| ())
        .map_err(|error| error.to_string())
}

pub(crate) fn recompute_project(connection: &Connection, project_id: &str) -> Result<(), String> {
    let stages = {
        let mut statement = connection
            .prepare("SELECT id,weight FROM project_stages WHERE project_id=?1 ORDER BY position")
            .map_err(|error| error.to_string())?;
        let values = statement
            .query_map(params![project_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, f64>(1)?))
            })
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        values
    };

    let first_stage = stages.first().map(|(stage_id, _)| stage_id.clone());
    let mut project_weighted_progress = 0.0;
    let mut project_stage_weight = 0.0;
    let mut current_stage: Option<String> = None;
    let mut project_task_count = 0_i64;

    for (stage_id, stage_weight) in stages {
        let (completed_weight, task_weight, task_count, incomplete_count): (f64, f64, i64, i64) =
            connection
                .query_row(
                    "SELECT
                        COALESCE(SUM(CASE WHEN status='completed' THEN weight ELSE 0 END),0),
                        COALESCE(SUM(weight),0),
                        COUNT(*),
                        COALESCE(SUM(CASE WHEN status<>'completed' THEN 1 ELSE 0 END),0)
                     FROM tasks
                     WHERE project_id=?1 AND stage_id=?2 AND status<>'cancelled'",
                    params![project_id, stage_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .map_err(|error| error.to_string())?;
        let progress = if task_weight > 0.0 {
            completed_weight / task_weight * 100.0
        } else {
            0.0
        };
        connection
            .execute(
                "UPDATE project_stages
                 SET progress=?2,updated_at=datetime('now') WHERE id=?1",
                params![stage_id, progress],
            )
            .map_err(|error| error.to_string())?;

        project_task_count += task_count;
        project_weighted_progress += progress * stage_weight;
        project_stage_weight += stage_weight;
        if current_stage.is_none() && incomplete_count > 0 {
            current_stage = Some(stage_id);
        }
    }

    if project_task_count == 0 {
        current_stage = first_stage;
    }
    let progress = if project_stage_weight > 0.0 {
        project_weighted_progress / project_stage_weight
    } else {
        0.0
    };
    let blocked: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM tasks t
             WHERE t.project_id=?1 AND t.status NOT IN ('completed','cancelled')
               AND (
                    t.status='blocked'
                    OR EXISTS(
                        SELECT 1 FROM task_dependencies d
                        JOIN tasks p ON p.id=d.depends_on_task_id
                        WHERE d.task_id=t.id AND p.status NOT IN ('completed','cancelled')
                    )
               )",
            params![project_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    connection
        .execute(
            "UPDATE projects
             SET progress=?2,blocked_count=?3,current_stage_id=?4,updated_at=datetime('now')
             WHERE id=?1",
            params![project_id, progress, blocked, current_stage],
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn count_project_rows(
    connection: &Connection,
    table: &str,
    project_id: &str,
) -> Result<i64, String> {
    let sql = format!("SELECT COUNT(*) FROM {table} WHERE project_id=?1");
    connection
        .query_row(&sql, params![project_id], |row| row.get(0))
        .map_err(|error| error.to_string())
}

fn ensure_project_exists(connection: &Connection, project_id: &str) -> Result<(), String> {
    let exists: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM projects WHERE id=?1",
            params![project_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if exists == 0 {
        return Err("项目不存在".into());
    }
    Ok(())
}

fn ensure_experiment_exists(connection: &Connection, experiment_id: &str) -> Result<(), String> {
    let exists: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM experiments WHERE id=?1",
            params![experiment_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if exists == 0 {
        return Err("实验记录不存在".into());
    }
    Ok(())
}

fn default_stage_inputs() -> Vec<StageInput> {
    ["文献调研", "方案设计", "实验数据采集与处理", "成果文件"]
        .into_iter()
        .enumerate()
        .map(|(position, name)| StageInput {
            name: name.to_string(),
            weight: 25.0,
            position: position as i64,
        })
        .collect()
}

fn plain_text_summary(text: &str) -> String {
    let summary = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if summary.chars().count() <= 240 {
        summary
    } else {
        format!("{}…", summary.chars().take(240).collect::<String>())
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;
    use crate::db::create_pool;

    #[test]
    fn allows_active_pause_complete_and_cancel() {
        assert!(validate_project_status_transition("active", "paused").is_ok());
        assert!(validate_project_status_transition("active", "completed").is_ok());
        assert!(validate_project_status_transition("active", "cancelled").is_ok());
    }

    #[test]
    fn allows_paused_project_to_resume_or_finish() {
        assert!(validate_project_status_transition("paused", "active").is_ok());
        assert!(validate_project_status_transition("paused", "completed").is_ok());
    }

    #[test]
    fn only_allows_completed_or_cancelled_project_to_reopen() {
        assert!(validate_project_status_transition("completed", "active").is_ok());
        assert!(validate_project_status_transition("cancelled", "active").is_ok());
        assert!(validate_project_status_transition("completed", "paused").is_err());
        assert!(validate_project_status_transition("cancelled", "completed").is_err());
    }

    #[test]
    fn accepts_idempotent_status_updates() {
        assert!(validate_project_status_transition("active", "active").is_ok());
        assert!(validate_project_status_transition("completed", "completed").is_ok());
    }

    #[test]
    fn task_status_progress_is_binary() {
        assert_eq!(task_status_progress("completed"), 100.0);
        for status in [
            "not_started",
            "in_progress",
            "waiting",
            "blocked",
            "cancelled",
        ] {
            assert_eq!(task_status_progress(status), 0.0);
        }
    }

    #[test]
    fn stage_validation_rejects_duplicate_names_and_invalid_weights() {
        let duplicate = ProjectStagesSaveInput {
            project_id: "p1".into(),
            stages: vec![
                ProjectStageSaveItem {
                    id: Some("s1".into()),
                    key: "s1".into(),
                    name: "实验".into(),
                    weight: 1.0,
                },
                ProjectStageSaveItem {
                    id: Some("s2".into()),
                    key: "s2".into(),
                    name: "实验".into(),
                    weight: 1.0,
                },
            ],
            migrations: vec![],
        };
        assert!(validate_stage_save_input(&duplicate).is_err());

        let invalid_weight = ProjectStagesSaveInput {
            project_id: "p1".into(),
            stages: vec![ProjectStageSaveItem {
                id: Some("s1".into()),
                key: "s1".into(),
                name: "实验".into(),
                weight: 0.0,
            }],
            migrations: vec![],
        };
        assert!(validate_stage_save_input(&invalid_weight).is_err());
    }

    #[test]
    fn stage_save_migrates_tasks_to_a_new_stage_and_normalizes_weights() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let pool = create_pool(directory.path()).expect("database pool");
        let mut connection = pool.get().expect("database connection");
        connection
            .execute(
                "INSERT INTO projects(id,name,status,storage_name) VALUES('p1','Project','active','p1')",
                [],
            )
            .expect("insert project");
        connection
            .execute(
                "INSERT INTO project_stages(id,project_id,name,weight,position) VALUES
                 ('s1','p1','旧阶段',50,0),('s2','p1','保留阶段',50,1)",
                [],
            )
            .expect("insert stages");
        connection
            .execute(
                "INSERT INTO tasks(id,project_id,stage_id,title,weight) VALUES('t1','p1','s1','Task',1)",
                [],
            )
            .expect("insert task");

        let input = ProjectStagesSaveInput {
            project_id: "p1".into(),
            stages: vec![
                ProjectStageSaveItem {
                    id: Some("s2".into()),
                    key: "s2".into(),
                    name: "保留阶段".into(),
                    weight: 1.0,
                },
                ProjectStageSaveItem {
                    id: None,
                    key: "new-stage".into(),
                    name: "新阶段".into(),
                    weight: 3.0,
                },
            ],
            migrations: vec![ProjectStageMigrationInput {
                from_stage_id: "s1".into(),
                to_stage_key: "new-stage".into(),
            }],
        };
        validate_stage_save_input(&input).expect("valid stage input");
        let transaction = connection.transaction().expect("transaction");
        apply_project_stages(&transaction, &input).expect("apply stages");
        transaction.commit().expect("commit stages");

        let stages: Vec<(String, f64, i64)> = {
            let mut statement = connection
                .prepare(
                    "SELECT name,weight,position FROM project_stages WHERE project_id='p1' ORDER BY position",
                )
                .expect("prepare stages");
            let values = statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                .expect("query stages")
                .collect::<Result<Vec<_>, _>>()
                .expect("collect stages");
            values
        };
        assert_eq!(stages.len(), 2);
        assert_eq!(stages[0].0, "保留阶段");
        assert!((stages[0].1 - 25.0).abs() < 0.001);
        assert_eq!(stages[0].2, 0);
        assert_eq!(stages[1].0, "新阶段");
        assert!((stages[1].1 - 75.0).abs() < 0.001);
        assert_eq!(stages[1].2, 1);

        let task_stage: String = connection
            .query_row(
                "SELECT s.name FROM tasks t JOIN project_stages s ON s.id=t.stage_id WHERE t.id='t1'",
                [],
                |row| row.get(0),
            )
            .expect("task stage");
        assert_eq!(task_stage, "新阶段");
    }

    #[test]
    fn recompute_keeps_empty_stage_weight_and_ignores_cancelled_tasks() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let pool = create_pool(directory.path()).expect("database pool");
        let connection = pool.get().expect("database connection");
        connection
            .execute(
                "INSERT INTO projects(id,name,status,storage_name) VALUES('p1','Project','active','p1')",
                [],
            )
            .expect("insert project");
        connection
            .execute(
                "INSERT INTO project_stages(id,project_id,name,weight,position) VALUES
                 ('s1','p1','有任务',50,0),('s2','p1','空阶段',50,1)",
                [],
            )
            .expect("insert stages");
        connection
            .execute(
                "INSERT INTO tasks(id,project_id,stage_id,title,status,weight,progress) VALUES
                 ('t1','p1','s1','Done','completed',1,100),
                 ('t2','p1','s1','Open','in_progress',3,0),
                 ('t3','p1','s1','Cancelled','cancelled',100,0)",
                [],
            )
            .expect("insert tasks");

        recompute_project(&connection, "p1").expect("recompute project");
        let (project_progress, current_stage): (f64, Option<String>) = connection
            .query_row(
                "SELECT progress,current_stage_id FROM projects WHERE id='p1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("project progress");
        let first_stage_progress: f64 = connection
            .query_row(
                "SELECT progress FROM project_stages WHERE id='s1'",
                [],
                |row| row.get(0),
            )
            .expect("stage progress");
        let empty_stage_progress: f64 = connection
            .query_row(
                "SELECT progress FROM project_stages WHERE id='s2'",
                [],
                |row| row.get(0),
            )
            .expect("empty stage progress");

        assert!((first_stage_progress - 25.0).abs() < 0.001);
        assert!((project_progress - 12.5).abs() < 0.001);
        assert_eq!(empty_stage_progress, 0.0);
        assert_eq!(current_stage.as_deref(), Some("s1"));
    }

    #[test]
    fn recompute_uses_all_stage_weights_for_overall_progress() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let pool = create_pool(directory.path()).expect("database pool");
        let connection = pool.get().expect("database connection");
        connection
            .execute(
                "INSERT INTO projects(id,name,status,storage_name) VALUES('p1','Project','active','p1')",
                [],
            )
            .expect("insert project");
        connection
            .execute(
                "INSERT INTO project_stages(id,project_id,name,weight,position) VALUES
                 ('s1','p1','文献调研',25,0),
                 ('s2','p1','方案设计',25,1),
                 ('s3','p1','实验',25,2),
                 ('s4','p1','成果',25,3)",
                [],
            )
            .expect("insert stages");
        connection
            .execute(
                "INSERT INTO tasks(id,project_id,stage_id,title,status,weight,progress) VALUES
                 ('t1','p1','s1','Open','in_progress',1,0),
                 ('t2','p1','s2','Done','completed',1,100)",
                [],
            )
            .expect("insert tasks");

        recompute_project(&connection, "p1").expect("recompute project");

        let project_progress: f64 = connection
            .query_row("SELECT progress FROM projects WHERE id='p1'", [], |row| {
                row.get(0)
            })
            .expect("project progress");
        assert!((project_progress - 25.0).abs() < 0.001);
    }

    #[test]
    fn startup_repair_corrects_cached_progress_without_overriding_completed_projects() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let pool = create_pool(directory.path()).expect("database pool");
        let connection = pool.get().expect("database connection");
        connection
            .execute(
                "INSERT INTO projects(id,name,status,storage_name,progress) VALUES
                 ('active','Active','active','active',50),
                 ('done','Done','completed','done',100)",
                [],
            )
            .expect("insert projects");
        connection
            .execute(
                "INSERT INTO project_stages(id,project_id,name,weight,position,progress) VALUES
                 ('a1','active','A1',25,0,0),
                 ('a2','active','A2',25,1,100),
                 ('a3','active','A3',25,2,0),
                 ('a4','active','A4',25,3,0),
                 ('d1','done','D1',50,0,0),
                 ('d2','done','D2',50,1,0)",
                [],
            )
            .expect("insert stages");
        drop(connection);

        repair_cached_project_progress(&pool).expect("repair cached progress");

        let connection = pool.get().expect("database connection");
        let active_progress: f64 = connection
            .query_row(
                "SELECT progress FROM projects WHERE id='active'",
                [],
                |row| row.get(0),
            )
            .expect("active project progress");
        let completed_progress: f64 = connection
            .query_row("SELECT progress FROM projects WHERE id='done'", [], |row| {
                row.get(0)
            })
            .expect("completed project progress");
        assert!((active_progress - 25.0).abs() < 0.001);
        assert!((completed_progress - 100.0).abs() < 0.001);
    }
}
