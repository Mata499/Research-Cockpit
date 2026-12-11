use crate::{
    db::DbPool,
    services::{external_process, timezone},
};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use std::{
    env,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};
use uuid::Uuid;
use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

fn safe_file_name(value: &str) -> String {
    let cleaned = value
        .chars()
        .map(|character| {
            if character.is_control()
                || matches!(
                    character,
                    '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
                )
            {
                '_'
            } else {
                character
            }
        })
        .collect::<String>();
    let cleaned = cleaned.trim().trim_matches('.');
    if cleaned.is_empty() {
        "export".to_string()
    } else {
        cleaned.chars().take(80).collect()
    }
}

fn csv_escape(value: &str) -> String {
    if value
        .chars()
        .any(|character| matches!(character, ',' | '"' | '\n' | '\r'))
    {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

fn value_to_string(value: rusqlite::types::ValueRef<'_>) -> String {
    use rusqlite::types::ValueRef;
    match value {
        ValueRef::Null => String::new(),
        ValueRef::Integer(value) => value.to_string(),
        ValueRef::Real(value) => value.to_string(),
        ValueRef::Text(value) => String::from_utf8_lossy(value).into_owned(),
        ValueRef::Blob(value) => format!("<{} bytes>", value.len()),
    }
}

fn query_csv(
    connection: &Connection,
    sql: &str,
    parameters: &[&dyn rusqlite::ToSql],
) -> Result<String, String> {
    let mut statement = connection.prepare(sql).map_err(|error| error.to_string())?;
    let headers = statement
        .column_names()
        .iter()
        .map(|value| csv_escape(value))
        .collect::<Vec<_>>();
    let column_count = headers.len();
    let mut output = String::new();
    output.push_str(&headers.join(","));
    output.push('\n');
    let mut rows = statement
        .query(parameters)
        .map_err(|error| error.to_string())?;
    while let Some(row) = rows.next().map_err(|error| error.to_string())? {
        let mut values = Vec::with_capacity(column_count);
        for index in 0..column_count {
            values.push(csv_escape(&value_to_string(
                row.get_ref(index).map_err(|error| error.to_string())?,
            )));
        }
        output.push_str(&values.join(","));
        output.push('\n');
    }
    Ok(output)
}

fn query_json(
    connection: &Connection,
    sql: &str,
    parameters: &[&dyn rusqlite::ToSql],
) -> Result<Vec<Value>, String> {
    let mut statement = connection.prepare(sql).map_err(|error| error.to_string())?;
    let names = statement
        .column_names()
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    let mut rows = statement
        .query(parameters)
        .map_err(|error| error.to_string())?;
    let mut output = Vec::new();
    while let Some(row) = rows.next().map_err(|error| error.to_string())? {
        let mut object = Map::new();
        for (index, name) in names.iter().enumerate() {
            let value = match row.get_ref(index).map_err(|error| error.to_string())? {
                rusqlite::types::ValueRef::Null => Value::Null,
                rusqlite::types::ValueRef::Integer(value) => json!(value),
                rusqlite::types::ValueRef::Real(value) => json!(value),
                rusqlite::types::ValueRef::Text(value) => json!(String::from_utf8_lossy(value)),
                rusqlite::types::ValueRef::Blob(value) => json!({"blobBytes": value.len()}),
            };
            object.insert(name.clone(), value);
        }
        output.push(Value::Object(object));
    }
    Ok(output)
}

pub fn export_full_data(root: &Path, pool: &DbPool) -> Result<PathBuf, String> {
    let exports = root.join("exports");
    fs::create_dir_all(&exports).map_err(|error| error.to_string())?;
    let stamp = timezone::now().format("%Y%m%d-%H%M%S");
    let target = exports.join(format!("G-Research-Cockpit-data-{stamp}.zip"));
    let partial = exports.join(format!(".data-{stamp}-{}.partial", Uuid::new_v4()));
    let connection = pool.get().map_err(|error| error.to_string())?;
    let tables = [
        "projects",
        "project_stages",
        "tasks",
        "task_dependencies",
        "daily_focus_tasks",
        "experiments",
        "experiment_files",
        "paper_chapters",
        "paper_figures",
        "paper_submissions",
        "paper_revisions",
        "project_file_categories",
        "project_file_folders",
        "project_competitions",
        "project_competition_files",
        "competition_file_folders",
        "competition_files",
        "competition_file_versions",
        "managed_files",
        "file_versions",
        "personal_file_folders",
        "personal_files",
        "personal_file_versions",
        "tags",
        "literature",
        "literature_folders",
        "literature_projects",
        "literature_tags",
        "literature_reading_states",
        "literature_bookmarks",
        "literature_annotations",
        "knowledge_cards",
        "knowledge_card_tags",
        "knowledge_card_projects",
        "project_zotero_items",
        "zotero_library_identity",
        "zotero_cache",
        "calendar_events",
        "caldav_accounts",
        "caldav_collections",
        "caldav_events",
        "todos",
        "daily_reviews",
        "achievements",
        "countdowns",
        "growth_events",
        "quick_captures",
        "quick_capture_conversions",
        "mail_accounts",
        "mail_folders",
        "mail_messages",
        "mail_message_attachments",
        "mail_compose_drafts",
        "mail_compose_attachments",
        "mail_sync_runs",
        "mail_records",
        "mail_attachments",
        "mail_templates",
        "notifications",
        "backup_records",
        "export_records",
    ];
    let file = File::create(&partial).map_err(|error| error.to_string())?;
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .unix_permissions(0o644);
    let result = (|| -> Result<(), String> {
        for table in tables {
            let csv = query_csv(&connection, &format!("SELECT * FROM {table}"), &[])?;
            zip.start_file(format!("tables/{table}.csv"), options)
                .map_err(|error| error.to_string())?;
            zip.write_all(csv.as_bytes())
                .map_err(|error| error.to_string())?;
        }
        let manifest = json!({
            "product": "G Research Cockpit",
            "formatVersion": 1,
            "createdAt": timezone::rfc3339(),
            "kind": "full_data",
            "note": "业务数据导出，不替代完整备份。",
        });
        zip.start_file("manifest.json", options)
            .map_err(|error| error.to_string())?;
        zip.write_all(
            serde_json::to_string_pretty(&manifest)
                .map_err(|error| error.to_string())?
                .as_bytes(),
        )
        .map_err(|error| error.to_string())?;
        let mut file = zip.finish().map_err(|error| error.to_string())?;
        file.flush().map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
        fs::rename(&partial, &target).map_err(|error| error.to_string())?;
        Ok(())
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&partial);
        return Err(error);
    }
    Ok(target)
}

pub fn export_project_data(
    root: &Path,
    pool: &DbPool,
    project_id: &str,
) -> Result<PathBuf, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    let project_name: String = connection
        .query_row(
            "SELECT name FROM projects WHERE id=?1",
            params![project_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "科研项目不存在".to_string())?;
    let exports = root.join("exports");
    fs::create_dir_all(&exports).map_err(|error| error.to_string())?;
    let stamp = timezone::now().format("%Y%m%d-%H%M%S");
    let target = exports.join(format!(
        "{}-project-data-{stamp}.zip",
        safe_file_name(&project_name)
    ));
    let partial = exports.join(format!(".project-{stamp}-{}.partial", Uuid::new_v4()));
    let file = File::create(&partial).map_err(|error| error.to_string())?;
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .unix_permissions(0o644);
    let project_param: &dyn rusqlite::ToSql = &project_id;
    let result = (|| -> Result<(), String> {
        let datasets = [
            ("project", "SELECT * FROM projects WHERE id=?1"),
            ("stages", "SELECT * FROM project_stages WHERE project_id=?1 ORDER BY position"),
            ("tasks", "SELECT * FROM tasks WHERE project_id=?1 ORDER BY created_at"),
            ("experiments", "SELECT * FROM experiments WHERE project_id=?1 ORDER BY created_at"),
            (
                "file_categories",
                "SELECT * FROM project_file_categories WHERE project_id=?1
                 ORDER BY is_hidden,position,display_name COLLATE NOCASE,category_key",
            ),
            ("files", "SELECT * FROM managed_files WHERE project_id=?1 ORDER BY category,display_name"),
            ("literature", "SELECT l.* FROM literature l JOIN literature_projects lp ON lp.literature_id=l.id WHERE lp.project_id=?1 ORDER BY l.imported_at"),
            ("knowledge_cards", "SELECT k.* FROM knowledge_cards k JOIN knowledge_card_projects kp ON kp.card_id=k.id WHERE kp.project_id=?1 ORDER BY k.updated_at"),
            ("zotero_links", "SELECT * FROM project_zotero_items WHERE project_id=?1 ORDER BY library_id,item_key"),
            ("achievements", "SELECT * FROM achievements WHERE project_id=?1 ORDER BY completed_at"),
        ];
        for (name, sql) in datasets {
            let csv = query_csv(&connection, sql, &[project_param])?;
            zip.start_file(format!("{name}.csv"), options)
                .map_err(|error| error.to_string())?;
            zip.write_all(csv.as_bytes())
                .map_err(|error| error.to_string())?;
        }
        let manifest = json!({"projectId": project_id, "projectName": project_name, "createdAt": timezone::rfc3339()});
        zip.start_file("manifest.json", options)
            .map_err(|error| error.to_string())?;
        zip.write_all(
            serde_json::to_string_pretty(&manifest)
                .map_err(|error| error.to_string())?
                .as_bytes(),
        )
        .map_err(|error| error.to_string())?;
        let mut file = zip.finish().map_err(|error| error.to_string())?;
        file.flush().map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
        fs::rename(&partial, &target).map_err(|error| error.to_string())?;
        Ok(())
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&partial);
        return Err(error);
    }
    Ok(target)
}

fn html_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn markdown_as_html(value: &str) -> String {
    value
        .lines()
        .map(|line| {
            if let Some(text) = line.strip_prefix("### ") {
                format!("<h4>{}</h4>", html_escape(text))
            } else if let Some(text) = line.strip_prefix("## ") {
                format!("<h3>{}</h3>", html_escape(text))
            } else if let Some(text) = line.strip_prefix("# ") {
                format!("<h2>{}</h2>", html_escape(text))
            } else if let Some(text) = line.strip_prefix("- ") {
                format!("<p>• {}</p>", html_escape(text))
            } else if line.trim().is_empty() {
                "<br>".to_string()
            } else {
                format!("<p>{}</p>", html_escape(line))
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn export_project_report(
    root: &Path,
    pool: &DbPool,
    project_id: &str,
    template: &str,
) -> Result<(PathBuf, Option<PathBuf>, Option<String>), String> {
    if !matches!(template, "formal" | "review") {
        return Err("项目报告模板无效".into());
    }
    let connection = pool.get().map_err(|error| error.to_string())?;
    let project = connection.query_row(
        "SELECT name,description,status,priority,start_date,planned_end_date,progress,created_at,updated_at FROM projects WHERE id=?1",
        params![project_id],
        |row| Ok(json!({
            "name": row.get::<_, String>(0)?, "description": row.get::<_, String>(1)?, "status": row.get::<_, String>(2)?,
            "priority": row.get::<_, i64>(3)?, "startDate": row.get::<_, Option<String>>(4)?, "plannedEndDate": row.get::<_, Option<String>>(5)?,
            "progress": row.get::<_, f64>(6)?, "createdAt": row.get::<_, String>(7)?, "updatedAt": row.get::<_, String>(8)?,
        })),
    ).optional().map_err(|error| error.to_string())?.ok_or_else(|| "科研项目不存在".to_string())?;
    let name = project["name"].as_str().unwrap_or("科研项目");
    let report_project_param: &dyn rusqlite::ToSql = &project_id;
    let stages = query_json(&connection, "SELECT name,weight,position,progress FROM project_stages WHERE project_id=?1 ORDER BY position", &[report_project_param])?;
    let tasks = query_json(&connection, "SELECT title,status,importance,weight,description,created_at,updated_at FROM tasks WHERE project_id=?1 ORDER BY created_at", &[report_project_param])?;
    let experiments = query_json(&connection, "SELECT title,status,experiment_date,content_markdown,created_at,updated_at FROM experiments WHERE project_id=?1 ORDER BY created_at", &[report_project_param])?;
    let files = query_json(&connection, "SELECT category,display_name,extension,size_bytes,modified_at FROM managed_files WHERE project_id=?1 ORDER BY category,display_name", &[report_project_param])?;
    let achievements = query_json(&connection, "SELECT title,summary,details,completed_at FROM achievements WHERE project_id=?1 ORDER BY completed_at", &[report_project_param])?;
    let is_formal = template == "formal";
    let accent = if is_formal { "#1f4f7a" } else { "#5d7b65" };
    let mut body = String::new();
    body.push_str(&format!(
        "<h1>{}</h1><p class='subtitle'>{}</p>",
        html_escape(name),
        if is_formal {
            "科研项目正式研究报告"
        } else {
            "科研项目个人复盘报告"
        }
    ));
    body.push_str(&format!("<section><h2>项目概况</h2><p>{}</p><dl><dt>状态</dt><dd>{}</dd><dt>完成进度</dt><dd>{:.1}%</dd><dt>计划周期</dt><dd>{} — {}</dd></dl></section>",
        html_escape(project["description"].as_str().unwrap_or("")), html_escape(project["status"].as_str().unwrap_or("")),
        project["progress"].as_f64().unwrap_or(0.0), html_escape(project["startDate"].as_str().unwrap_or("未设置")), html_escape(project["plannedEndDate"].as_str().unwrap_or("未设置"))));
    body.push_str("<section><h2>阶段进展</h2><table><thead><tr><th>阶段</th><th>权重</th><th>进度</th></tr></thead><tbody>");
    for stage in &stages {
        body.push_str(&format!(
            "<tr><td>{}</td><td>{:.1}%</td><td>{:.1}%</td></tr>",
            html_escape(stage["name"].as_str().unwrap_or("")),
            stage["weight"].as_f64().unwrap_or(0.0) * 100.0,
            stage["progress"].as_f64().unwrap_or(0.0)
        ));
    }
    body.push_str("</tbody></table></section>");
    body.push_str("<section><h2>任务清单</h2><table><thead><tr><th>任务</th><th>状态</th><th>重要程度</th><th>权重</th></tr></thead><tbody>");
    for task in &tasks {
        body.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{:.2}</td></tr>",
            html_escape(task["title"].as_str().unwrap_or("")),
            html_escape(task["status"].as_str().unwrap_or("")),
            html_escape(task["importance"].as_str().unwrap_or("")),
            task["weight"].as_f64().unwrap_or(0.0)
        ));
    }
    body.push_str("</tbody></table></section>");
    body.push_str("<section><h2>实验记录</h2>");
    if experiments.is_empty() {
        body.push_str("<p>暂无实验记录。</p>");
    }
    for experiment in &experiments {
        body.push_str(&format!(
            "<article><h3>{}</h3><small>{}</small>{}</article>",
            html_escape(experiment["title"].as_str().unwrap_or("")),
            html_escape(
                experiment["experiment_date"]
                    .as_str()
                    .unwrap_or("未设置日期")
            ),
            markdown_as_html(experiment["content_markdown"].as_str().unwrap_or(""))
        ));
    }
    body.push_str("</section><section><h2>成果与文件</h2>");
    for achievement in &achievements {
        body.push_str(&format!(
            "<article><h3>{}</h3><p>{}</p><small>{}</small></article>",
            html_escape(achievement["title"].as_str().unwrap_or("")),
            html_escape(achievement["summary"].as_str().unwrap_or("")),
            html_escape(achievement["completed_at"].as_str().unwrap_or(""))
        ));
    }
    body.push_str(&format!("<p>项目文件共 {} 个。</p></section>", files.len()));
    if !is_formal {
        body.push_str("<section><h2>个人复盘提示</h2><p>哪些做法值得保留？哪些阻碍需要在下一项目中提前规避？哪些材料可以沉淀为知识卡片？</p></section>");
    }
    let html = format!("<!doctype html><html lang='zh-CN'><head><meta charset='utf-8'><title>{}</title><style>@page{{size:A4;margin:18mm}}body{{font-family:'Microsoft YaHei','Segoe UI',sans-serif;color:#24303a;line-height:1.65;max-width:900px;margin:auto}}h1{{color:{accent};font-size:30px;margin-bottom:0}}.subtitle{{color:#697782;margin-top:4px}}section{{margin:26px 0;page-break-inside:avoid}}h2{{border-bottom:2px solid {accent};padding-bottom:6px;color:{accent}}}table{{width:100%;border-collapse:collapse;font-size:13px}}th,td{{border:1px solid #ccd5dc;padding:7px 9px;text-align:left}}th{{background:#f1f5f7}}dl{{display:grid;grid-template-columns:110px 1fr;gap:6px 12px}}dt{{font-weight:700}}dd{{margin:0}}article{{padding:10px 0;border-bottom:1px solid #e5e8ea}}small{{color:#6d7880}}</style></head><body>{body}<footer><small>由 G Research Cockpit 于 {} 生成</small></footer></body></html>", html_escape(name), timezone::rfc3339());
    let exports = root.join("exports");
    fs::create_dir_all(&exports).map_err(|error| error.to_string())?;
    let stamp = timezone::now().format("%Y%m%d-%H%M%S");
    let base = format!(
        "{}-{}-{stamp}",
        safe_file_name(name),
        if is_formal {
            "formal-report"
        } else {
            "review-report"
        }
    );
    let html_path = exports.join(format!("{base}.html"));
    let pdf_path = exports.join(format!("{base}.pdf"));
    fs::write(&html_path, html.as_bytes()).map_err(|error| error.to_string())?;
    match print_html_to_pdf(&html_path, &pdf_path) {
        Ok(()) => Ok((pdf_path, Some(html_path), None)),
        Err(error) => Ok((
            html_path.clone(),
            Some(html_path),
            Some(format!(
                "未能自动生成 PDF，已保留可打印的 HTML 报告：{error}"
            )),
        )),
    }
}

fn file_path_to_url(path: &Path) -> Result<String, String> {
    let canonical = path.canonicalize().map_err(|error| error.to_string())?;
    let raw = canonical.to_string_lossy();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    reqwest::Url::from_file_path(stripped)
        .map(|url| url.to_string())
        .map_err(|_| format!("无法将路径转换为文件 URL：{stripped}"))
}

fn print_html_to_pdf(html_path: &Path, pdf_path: &Path) -> Result<(), String> {
    let edge = find_edge().ok_or_else(|| "未找到 Microsoft Edge".to_string())?;
    let url = file_path_to_url(html_path)?;
    let mut command = external_process::hidden_command(edge);
    command
        .arg("--headless")
        .arg("--disable-gpu")
        .arg("--no-pdf-header-footer")
        .arg(format!("--print-to-pdf={}", pdf_path.to_string_lossy()))
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let output = external_process::output_with_timeout(
        command,
        std::time::Duration::from_secs(60),
        "HTML 导出 PDF",
    )?;
    if !output.status.success() || !pdf_path.is_file() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    Ok(())
}

fn find_edge() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(program_files) = env::var("PROGRAMFILES(X86)") {
        candidates.push(PathBuf::from(program_files).join("Microsoft/Edge/Application/msedge.exe"));
    }
    if let Ok(program_files) = env::var("PROGRAMFILES") {
        candidates.push(PathBuf::from(program_files).join("Microsoft/Edge/Application/msedge.exe"));
    }
    if let Ok(local_app_data) = env::var("LOCALAPPDATA") {
        candidates
            .push(PathBuf::from(local_app_data).join("Microsoft/Edge/Application/msedge.exe"));
    }
    candidates.into_iter().find(|path| path.is_file())
}

fn redact_diagnostic_message(root: &Path, message: &str) -> String {
    let normalized = message.to_ascii_lowercase();
    if [
        "password",
        "passwd",
        "access_token",
        "refresh_token",
        "authorization:",
        "client_secret",
        "credential",
        "密码",
        "令牌",
        "凭据",
    ]
    .iter()
    .any(|token| normalized.contains(token))
    {
        return "<REDACTED_SENSITIVE_LOG_MESSAGE>".into();
    }

    let mut sanitized = message.to_string();
    let root_text = root.to_string_lossy();
    if !root_text.is_empty() {
        sanitized = sanitized.replace(root_text.as_ref(), "<DATA_ROOT>");
        sanitized = sanitized.replace(&root_text.replace('\\', "/"), "<DATA_ROOT>");
    }
    sanitized.chars().take(800).collect()
}

pub fn export_diagnostics(
    root: &Path,
    pool: &DbPool,
    report: &crate::models::SystemHealthReport,
) -> Result<PathBuf, String> {
    let exports = root.join("exports");
    fs::create_dir_all(&exports).map_err(|error| error.to_string())?;
    let connection = pool.get().map_err(|error| error.to_string())?;
    let schema_version: i64 = connection
        .query_row(
            "SELECT COALESCE(MAX(version),0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    let recent_logs = {
        let mut statement = connection
            .prepare(
                "SELECT created_at,level,category,message FROM operation_logs \
                 ORDER BY datetime(created_at) DESC,id DESC LIMIT 200",
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        rows.into_iter()
            .map(|(created_at, level, category, message)| {
                json!({
                    "createdAt": created_at,
                    "level": level,
                    "category": category,
                    "message": redact_diagnostic_message(root, &message),
                })
            })
            .collect::<Vec<_>>()
    };
    let checks = report
        .checks
        .iter()
        .map(|item| {
            json!({
                "key": &item.key,
                "label": &item.label,
                "status": &item.status,
            })
        })
        .collect::<Vec<_>>();
    let bundle = json!({
        "formatVersion": 1,
        "generatedAt": timezone::rfc3339(),
        "application": {
            "name": "G Research Cockpit",
            "version": env!("CARGO_PKG_VERSION"),
            "schemaVersion": schema_version,
        },
        "platform": {
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
        },
        "health": {
            "overallStatus": &report.overall_status,
            "checks": checks,
        },
        "recentLogs": recent_logs,
        "privacy": {
            "mailBodiesIncluded": false,
            "pdfTextIncluded": false,
            "credentialsIncluded": false,
            "operationLogDetailsIncluded": false,
            "absoluteDataPathsIncluded": false,
        }
    });
    let stamp = timezone::now().format("%Y%m%d-%H%M%S");
    let unique = Uuid::new_v4().to_string();
    let short = unique.chars().take(8).collect::<String>();
    let path = exports.join(format!("diagnostics-{stamp}-{short}.json"));
    fs::write(
        &path,
        serde_json::to_vec_pretty(&bundle).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::{export_full_data, export_project_data, redact_diagnostic_message};
    use crate::db::create_pool;
    use std::io::Read;
    use std::path::Path;

    #[test]
    fn business_exports_include_zotero_links_and_calendar_selection() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path();
        let pool = create_pool(root).expect("database pool");
        let connection = pool.get().expect("connection");
        connection.execute_batch(
            "INSERT INTO projects(id,name,status,storage_name) VALUES('p','Project','active','p'),('other','Other','active','other');
             INSERT INTO zotero_cache VALUES(1,'server','[]','[]','2026-10-18');
             INSERT INTO zotero_library_identity VALUES(1,'library');
             INSERT INTO project_zotero_items(project_id,library_id,item_key)
             VALUES('p','library','AAAABBBB'),('other','library','CCCCDDDD');
             INSERT INTO caldav_accounts(id,email,credential_target) VALUES('a','sample@qq.com','audit-only-target');
             INSERT INTO caldav_collections(account_id,calendar_url,display_name,enabled,is_present)
             VALUES('a','https://dav.qq.com/calendar/a/','Selected',1,1);"
        ).expect("seed linked data");
        drop(connection);

        let full = export_full_data(root, &pool).expect("full export");
        let mut archive =
            zip::ZipArchive::new(std::fs::File::open(full).expect("full export file"))
                .expect("zip");
        for (name, expected) in [
            ("tables/project_zotero_items.csv", "AAAABBBB"),
            ("tables/zotero_library_identity.csv", "library"),
            ("tables/zotero_cache.csv", "server"),
            (
                "tables/caldav_collections.csv",
                "https://dav.qq.com/calendar/a/",
            ),
        ] {
            let mut csv = String::new();
            archive
                .by_name(name)
                .expect("new table included")
                .read_to_string(&mut csv)
                .expect("CSV text");
            assert!(csv.contains(expected), "{name} must contain seeded data");
        }

        let project = export_project_data(root, &pool, "p").expect("project export");
        let mut archive =
            zip::ZipArchive::new(std::fs::File::open(project).expect("project export file"))
                .expect("zip");
        let mut csv = String::new();
        archive
            .by_name("zotero_links.csv")
            .expect("project links included")
            .read_to_string(&mut csv)
            .expect("CSV text");
        assert!(csv.contains("AAAABBBB"));
        assert!(csv.contains("library"));
        assert!(
            !csv.contains("CCCCDDDD"),
            "must not export another project's links"
        );
    }

    #[test]
    fn diagnostic_messages_redact_data_root_and_sensitive_values() {
        let root = Path::new(r"D:\Research-Cockpit\data");
        let path_message = r"读取 D:\Research-Cockpit\data\mail\sample.eml 失败";
        let redacted = redact_diagnostic_message(root, path_message);
        assert!(redacted.contains("<DATA_ROOT>"));
        assert!(!redacted.contains("Research-Cockpit"));
        assert_eq!(
            redact_diagnostic_message(root, "access_token=secret-value"),
            "<REDACTED_SENSITIVE_LOG_MESSAGE>"
        );
    }
}
