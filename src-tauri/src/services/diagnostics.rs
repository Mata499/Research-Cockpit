use crate::{
    db::{database_path, DbPool, LATEST_SCHEMA_VERSION},
    models::{HealthCheckItem, HealthCleanupResult, HealthStorageItem, SystemHealthReport},
    services::{credential_store, pdf_metadata, timezone},
};
use rusqlite::{Connection, OptionalExtension};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use uuid::Uuid;

const TEMP_FILE_MIN_AGE: Duration = Duration::from_secs(60 * 60);
const PDF_JS_VERSION: &str = "6.2.108";

#[derive(Debug, Clone, Copy, Default)]
struct DiskUsage {
    bytes: u64,
    files: u64,
}

impl DiskUsage {
    fn add(&mut self, other: Self) {
        self.bytes = self.bytes.saturating_add(other.bytes);
        self.files = self.files.saturating_add(other.files);
    }
}

fn group_for_key(key: &str) -> &'static str {
    match key {
        "database_integrity" | "foreign_keys" | "migration_version" => "database",
        "data_root_writable" | "managed_files" | "personal_files" | "competition_files"
        | "file_versions" | "literature_files" | "mail_attachments" => "filesystem",
        "pdfjs" | "poppler" | "tesseract" | "ocr_cache" => "pdf",
        "credential_store" | "imap_status" => "mail",
        _ => "system",
    }
}

fn check(key: &str, label: &str, status: &str, detail: impl Into<String>) -> HealthCheckItem {
    HealthCheckItem {
        group: group_for_key(key).to_string(),
        key: key.to_string(),
        label: label.to_string(),
        status: status.to_string(),
        detail: detail.into(),
    }
}

fn measure_path(path: &Path) -> DiskUsage {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return DiskUsage::default();
    };
    if metadata.file_type().is_symlink() || crate::services::storage::is_link_like(path) {
        return DiskUsage::default();
    }
    if metadata.is_file() {
        return DiskUsage {
            bytes: metadata.len(),
            files: 1,
        };
    }
    if !metadata.is_dir() {
        return DiskUsage::default();
    }
    let Ok(entries) = fs::read_dir(path) else {
        return DiskUsage::default();
    };
    let mut usage = DiskUsage::default();
    for entry in entries.flatten() {
        usage.add(measure_path(&entry.path()));
    }
    usage
}

fn paths_usage(connection: &Connection, root: &Path, sql: &str) -> Result<DiskUsage, String> {
    let mut statement = connection.prepare(sql).map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|error| error.to_string())?;
    let mut seen = HashSet::new();
    let mut usage = DiskUsage::default();
    for row in rows {
        let raw = row.map_err(|error| error.to_string())?;
        if raw.trim().is_empty() || !seen.insert(raw.clone()) {
            continue;
        }
        let candidate = PathBuf::from(&raw);
        let path = if candidate.is_absolute() {
            candidate
        } else {
            root.join(raw.replace('/', std::path::MAIN_SEPARATOR_STR))
        };
        usage.add(measure_path(&path));
    }
    Ok(usage)
}

fn storage_item(
    key: &str,
    label: &str,
    usage: DiskUsage,
    detail: impl Into<String>,
) -> HealthStorageItem {
    HealthStorageItem {
        key: key.to_string(),
        label: label.to_string(),
        bytes: usage.bytes,
        file_count: usage.files,
        detail: detail.into(),
    }
}

fn storage_usage(root: &Path, connection: &Connection) -> Result<Vec<HealthStorageItem>, String> {
    let total = measure_path(root);
    let database = measure_path(&database_path(root));
    let pdf = measure_path(&root.join("knowledge").join("literature"));
    let versions = paths_usage(
        connection,
        root,
        "SELECT relative_path FROM file_versions \
         UNION ALL SELECT relative_path FROM personal_file_versions \
         UNION ALL SELECT relative_path FROM competition_file_versions",
    )?;
    let mail_attachments = paths_usage(
        connection,
        root,
        "SELECT relative_path FROM mail_attachments \
         UNION ALL SELECT relative_path FROM mail_message_attachments \
         WHERE relative_path IS NOT NULL AND TRIM(relative_path)<>''",
    )?;
    let mut ocr_files = measure_path(&root.join("cache").join("pdf-reader-ocr-layout"));
    ocr_files.add(measure_path(&root.join("cache").join("pdf-reader-ocr")));
    let ocr_rows: i64 = connection
        .query_row("SELECT COUNT(*) FROM pdf_page_text_cache", [], |row| {
            row.get(0)
        })
        .map_err(|error| error.to_string())?;
    let ocr_text_bytes: i64 = connection
        .query_row(
            "SELECT COALESCE(SUM(length(CAST(content AS BLOB))),0) FROM pdf_page_text_cache WHERE source='ocr'",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    ocr_files.bytes = ocr_files.bytes.saturating_add(ocr_text_bytes.max(0) as u64);
    let backups = measure_path(&root.join("backups"));

    Ok(vec![
        storage_item("total", "数据目录总占用", total, root.to_string_lossy()),
        storage_item("database", "SQLite 数据库", database, "主数据库文件"),
        storage_item("pdf", "PDF 文献", pdf, "知识库文献目录"),
        storage_item(
            "versions",
            "版本历史",
            versions,
            "科研项目、个人文件和竞赛代码历史版本",
        ),
        storage_item(
            "ocr_cache",
            "OCR 缓存",
            ocr_files,
            format!("包含 {ocr_rows} 条页面文字索引；SQLite 内索引空间为逻辑估算"),
        ),
        storage_item(
            "mail_attachments",
            "邮件附件",
            mail_attachments,
            "已下载邮件附件",
        ),
        storage_item("backups", "本地备份", backups, "数据目录内 backups 文件夹"),
    ])
}

pub fn run(root: &Path, pool: &DbPool) -> Result<SystemHealthReport, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    let mut checks = Vec::new();

    let integrity: String = connection
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .map_err(|error| error.to_string())?;
    checks.push(check(
        "database_integrity",
        "数据库完整性",
        if integrity == "ok" { "ok" } else { "error" },
        format!("PRAGMA integrity_check = {integrity}"),
    ));

    let foreign_key_count = {
        let mut statement = connection
            .prepare("PRAGMA foreign_key_check")
            .map_err(|error| error.to_string())?;
        let mut rows = statement.query([]).map_err(|error| error.to_string())?;
        let mut count = 0i64;
        while rows.next().map_err(|error| error.to_string())?.is_some() {
            count += 1;
        }
        count
    };
    checks.push(check(
        "foreign_keys",
        "外键关系",
        if foreign_key_count == 0 {
            "ok"
        } else {
            "error"
        },
        if foreign_key_count == 0 {
            "PRAGMA foreign_key_check 未发现异常".to_string()
        } else {
            format!("发现 {foreign_key_count} 条无效外键")
        },
    ));

    let migration: i64 = connection
        .query_row(
            "SELECT COALESCE(MAX(version),0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    checks.push(check(
        "migration_version",
        "Schema 版本",
        if migration == LATEST_SCHEMA_VERSION {
            "ok"
        } else {
            "error"
        },
        format!("当前 schema {migration}；应用期望 {LATEST_SCHEMA_VERSION}"),
    ));

    let cache_dir = root.join("cache");
    let probe = cache_dir.join(format!(".health-write-{}", Uuid::new_v4()));
    let writable = fs::create_dir_all(&cache_dir)
        .and_then(|_| fs::write(&probe, b"ok"))
        .and_then(|_| fs::remove_file(&probe))
        .is_ok();
    checks.push(check(
        "data_root_writable",
        "数据目录可写",
        if writable { "ok" } else { "error" },
        root.to_string_lossy(),
    ));

    let managed_files = {
        let mut statement = connection
            .prepare("SELECT relative_path FROM managed_files")
            .map_err(|error| error.to_string())?;
        let paths = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        paths
    };
    let missing_managed = managed_files
        .iter()
        .filter(|relative| {
            !root
                .join(relative.replace('/', std::path::MAIN_SEPARATOR_STR))
                .is_file()
        })
        .count();
    checks.push(check(
        "managed_files",
        "科研项目文件",
        if missing_managed == 0 {
            "ok"
        } else {
            "warning"
        },
        if missing_managed == 0 {
            format!("{} 个受管文件路径均有效", managed_files.len())
        } else {
            format!("发现 {missing_managed} 个受管文件路径失效")
        },
    ));

    let personal_files = {
        let mut statement = connection
            .prepare("SELECT relative_path FROM personal_files")
            .map_err(|error| error.to_string())?;
        let paths = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        paths
    };
    let missing_personal = personal_files
        .iter()
        .filter(|relative| {
            !root
                .join(relative.replace('/', std::path::MAIN_SEPARATOR_STR))
                .is_file()
        })
        .count();
    checks.push(check(
        "personal_files",
        "个人文件",
        if missing_personal == 0 {
            "ok"
        } else {
            "warning"
        },
        if missing_personal == 0 {
            format!("{} 个个人文件路径均有效", personal_files.len())
        } else {
            format!("发现 {missing_personal} 个个人文件路径失效")
        },
    ));

    let competition_files = {
        let mut statement = connection
            .prepare("SELECT relative_path FROM competition_files")
            .map_err(|error| error.to_string())?;
        let paths = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        paths
    };
    let missing_competition = competition_files
        .iter()
        .filter(|relative| {
            !root
                .join(relative.replace('/', std::path::MAIN_SEPARATOR_STR))
                .is_file()
        })
        .count();
    checks.push(check(
        "competition_files",
        "竞赛文件",
        if missing_competition == 0 {
            "ok"
        } else {
            "warning"
        },
        if missing_competition == 0 {
            format!("{} 个竞赛文件路径均有效", competition_files.len())
        } else {
            format!("发现 {missing_competition} 个竞赛文件路径失效")
        },
    ));

    let version_files = {
        let mut statement = connection
            .prepare(
                "SELECT relative_path FROM file_versions \
                 UNION ALL SELECT relative_path FROM personal_file_versions \
                 UNION ALL SELECT relative_path FROM competition_file_versions",
            )
            .map_err(|error| error.to_string())?;
        let paths = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        paths
    };
    let missing_versions = version_files
        .iter()
        .filter(|relative| {
            !root
                .join(relative.replace('/', std::path::MAIN_SEPARATOR_STR))
                .is_file()
        })
        .count();
    checks.push(check(
        "file_versions",
        "历史版本",
        if missing_versions == 0 {
            "ok"
        } else {
            "warning"
        },
        if missing_versions == 0 {
            format!("{} 个历史版本快照路径均有效", version_files.len())
        } else {
            format!("发现 {missing_versions} 个历史版本快照路径失效")
        },
    ));

    let literature_files = {
        let mut statement = connection
            .prepare(
                "SELECT file_path FROM literature \
                 WHERE file_path IS NOT NULL AND TRIM(file_path)<>''",
            )
            .map_err(|error| error.to_string())?;
        let paths = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        paths
    };
    let missing_literature = literature_files
        .iter()
        .filter(|relative| {
            let candidate = Path::new(relative);
            let path = if candidate.is_absolute() {
                candidate.to_path_buf()
            } else {
                root.join(relative.replace('/', std::path::MAIN_SEPARATOR_STR))
            };
            !path.is_file()
        })
        .count();
    checks.push(check(
        "literature_files",
        "文献 PDF",
        if missing_literature == 0 {
            "ok"
        } else {
            "warning"
        },
        if missing_literature == 0 {
            format!("{} 个文献 PDF 路径均有效", literature_files.len())
        } else {
            format!("发现 {missing_literature} 个文献 PDF 路径失效")
        },
    ));

    let mail_attachments = {
        let mut statement = connection
            .prepare(
                "SELECT relative_path FROM mail_attachments \
                 UNION ALL SELECT relative_path FROM mail_message_attachments \
                 WHERE relative_path IS NOT NULL AND TRIM(relative_path)<>''",
            )
            .map_err(|error| error.to_string())?;
        let paths = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        paths
    };
    let missing_mail_attachments = mail_attachments
        .iter()
        .filter(|relative| {
            !root
                .join(relative.replace('/', std::path::MAIN_SEPARATOR_STR))
                .is_file()
        })
        .count();
    checks.push(check(
        "mail_attachments",
        "邮件附件文件",
        if missing_mail_attachments == 0 {
            "ok"
        } else {
            "warning"
        },
        if missing_mail_attachments == 0 {
            format!("{} 个邮件附件路径均有效", mail_attachments.len())
        } else {
            format!("发现 {missing_mail_attachments} 个邮件附件路径失效")
        },
    ));

    checks.push(check(
        "pdfjs",
        "PDF.js",
        "ok",
        format!("pdfjs-dist {PDF_JS_VERSION}；Canvas / Text / Annotation Layer 已集成"),
    ));
    let tools = pdf_metadata::pdf_tool_status();
    checks.push(check(
        "poppler",
        "Poppler",
        if tools.pdftotext_available && tools.pdftoppm_available {
            "ok"
        } else {
            "warning"
        },
        format!(
            "pdftotext：{}；pdftoppm：{}",
            if tools.pdftotext_available {
                "可用"
            } else {
                "缺失"
            },
            if tools.pdftoppm_available {
                "可用"
            } else {
                "缺失"
            }
        ),
    ));
    checks.push(check(
        "tesseract",
        "Tesseract OCR",
        if tools.tesseract_available {
            "ok"
        } else {
            "warning"
        },
        if tools.tesseract_available {
            format!(
                "Tesseract 可用；中文模型：{}",
                if tools.chinese_ocr_available {
                    "可用"
                } else {
                    "未检测到"
                }
            )
        } else {
            "未检测到 Tesseract；扫描 PDF OCR 暂不可用".to_string()
        },
    ));
    let ocr_page_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM pdf_page_text_cache WHERE source='ocr'",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    let ocr_layout_usage = measure_path(&root.join("cache").join("pdf-reader-ocr-layout"));
    checks.push(check(
        "ocr_cache",
        "OCR 缓存",
        "ok",
        format!(
            "{} 页 OCR 文字索引；{} 个坐标缓存文件",
            ocr_page_count, ocr_layout_usage.files
        ),
    ));

    let enabled_accounts = {
        let mut statement = connection
            .prepare("SELECT credential_target,last_test_status FROM mail_accounts WHERE enabled=1")
            .map_err(|error| error.to_string())?;
        let accounts = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        accounts
    };
    if enabled_accounts.is_empty() {
        checks.push(check(
            "credential_store",
            "Windows Credential Store",
            "ok",
            "尚未配置启用的邮箱账号，无凭据需要检查",
        ));
        checks.push(check("imap_status", "IMAP", "ok", "尚未配置启用的邮箱账号"));
    } else {
        let mut missing_credentials = 0usize;
        let mut credential_errors = Vec::new();
        for (target, _) in &enabled_accounts {
            match credential_store::read(target) {
                Ok(Some(_)) => {}
                Ok(None) => missing_credentials += 1,
                Err(error) => credential_errors.push(error),
            }
        }
        checks.push(check(
            "credential_store",
            "Windows Credential Store",
            if credential_errors.is_empty() && missing_credentials == 0 {
                "ok"
            } else {
                "warning"
            },
            if !credential_errors.is_empty() {
                format!("凭据管理器检查失败：{}", credential_errors[0])
            } else if missing_credentials > 0 {
                format!(
                    "{} 个启用账号中有 {missing_credentials} 个缺少本地凭据",
                    enabled_accounts.len()
                )
            } else {
                format!("{} 个启用账号均存在本地凭据", enabled_accounts.len())
            },
        ));
        let failed_tests = enabled_accounts
            .iter()
            .filter(|(_, status)| status == "error")
            .count();
        let untested = enabled_accounts
            .iter()
            .filter(|(_, status)| status == "untested")
            .count();
        checks.push(check(
            "imap_status",
            "IMAP",
            if failed_tests == 0 && untested == 0 {
                "ok"
            } else {
                "warning"
            },
            if failed_tests > 0 {
                format!("有 {failed_tests} 个启用账号最近连接测试失败；健康检查不会主动联网")
            } else if untested > 0 {
                format!("有 {untested} 个启用账号尚未完成连接测试；健康检查不会主动联网")
            } else {
                format!("{} 个启用账号最近连接测试均正常", enabled_accounts.len())
            },
        ));
    }

    let latest_backup: Option<String> = connection
        .query_row(
            "SELECT created_at FROM backup_records \
             WHERE status='completed' ORDER BY created_at DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    checks.push(check(
        "latest_backup",
        "最近备份",
        if latest_backup.is_some() {
            "ok"
        } else {
            "warning"
        },
        latest_backup.unwrap_or_else(|| "尚未发现成功备份".to_string()),
    ));

    let error_logs: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM operation_logs \
             WHERE level='error' AND created_at>=datetime('now','-7 days')",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    checks.push(check(
        "recent_errors",
        "近 7 天运行错误",
        if error_logs == 0 { "ok" } else { "warning" },
        format!("{error_logs} 条错误记录"),
    ));

    let overall_status = if checks.iter().any(|item| item.status == "error") {
        "error"
    } else if checks.iter().any(|item| item.status == "warning") {
        "warning"
    } else {
        "ok"
    };
    let storage = storage_usage(root, &connection)?;

    Ok(SystemHealthReport {
        generated_at: timezone::rfc3339(),
        overall_status: overall_status.to_string(),
        data_root: root.to_string_lossy().to_string(),
        database_path: database_path(root).to_string_lossy().to_string(),
        checks,
        storage,
    })
}

fn remove_cache_directory(root: &Path, name: &str) -> Result<DiskUsage, String> {
    let path = root.join("cache").join(name);
    let usage = measure_path(&path);
    if path.exists() {
        fs::remove_dir_all(&path)
            .map_err(|error| format!("清理 {} 失败：{error}", path.display()))?;
    }
    fs::create_dir_all(&path).map_err(|error| error.to_string())?;
    Ok(usage)
}

fn cleanup_known_temp_files() -> Result<DiskUsage, String> {
    let temp_root = std::env::temp_dir();
    let entries = fs::read_dir(&temp_root).map_err(|error| error.to_string())?;
    let now = SystemTime::now();
    let mut removed = DiskUsage::default();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with("g-research-cockpit-") {
            continue;
        }
        let old_enough = metadata
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age >= TEMP_FILE_MIN_AGE);
        if !old_enough {
            continue;
        }
        let bytes = metadata.len();
        if fs::remove_file(&path).is_ok() {
            removed.bytes = removed.bytes.saturating_add(bytes);
            removed.files = removed.files.saturating_add(1);
        }
    }
    Ok(removed)
}

pub fn cleanup(root: &Path, pool: &DbPool, target: &str) -> Result<HealthCleanupResult, String> {
    let mut removed_files = 0_u64;
    let mut removed_records = 0_u64;
    let mut freed_bytes = 0_u64;
    let (label, detail) = match target {
        "ocr_cache" => {
            let connection = pool.get().map_err(|error| error.to_string())?;
            let transaction = connection
                .unchecked_transaction()
                .map_err(|error| error.to_string())?;
            removed_records = transaction
                .execute("DELETE FROM pdf_page_text_cache WHERE source='ocr'", [])
                .map_err(|error| error.to_string())? as u64;
            removed_records = removed_records.saturating_add(
                transaction
                    .execute(
                        "UPDATE pdf_document_cache \
                         SET indexed_pages=0,index_complete=0,index_source='none',updated_at=datetime('now') \
                         WHERE index_source='ocr'",
                        [],
                    )
                    .map_err(|error| error.to_string())? as u64,
            );
            transaction.commit().map_err(|error| error.to_string())?;
            for directory in ["pdf-reader-ocr-layout", "pdf-reader-ocr"] {
                let usage = remove_cache_directory(root, directory)?;
                removed_files = removed_files.saturating_add(usage.files);
                freed_bytes = freed_bytes.saturating_add(usage.bytes);
            }
            (
                "OCR 缓存",
                "已清除可重新生成的 PDF OCR 文字索引和坐标缓存；不会删除原始 PDF、高亮、书签、笔记或知识卡片。",
            )
        }
        "pdf_temp_cache" => {
            let usage = remove_cache_directory(root, "pdf-recognition")?;
            removed_files = usage.files;
            freed_bytes = usage.bytes;
            (
                "PDF 临时缓存",
                "已清除文献识别过程中产生的临时 HTML、文本和图片；不会删除知识库 PDF。",
            )
        }
        "temp_files" => {
            let usage = cleanup_known_temp_files()?;
            removed_files = usage.files;
            freed_bytes = usage.bytes;
            (
                "应用临时文件",
                "仅清理系统临时目录中由 G Research Cockpit 创建且超过 1 小时的已知临时文件。",
            )
        }
        "diagnostic_logs" => {
            removed_records = prune_operation_logs(pool)? as u64;
            (
                "过期诊断日志",
                "仅删除超过 30 天或超出 5000 条上限的运行诊断日志，不触碰科研数据。",
            )
        }
        _ => return Err("不支持的系统健康清理目标".into()),
    };

    Ok(HealthCleanupResult {
        target: target.to_string(),
        label: label.to_string(),
        removed_files,
        removed_records,
        freed_bytes,
        completed_at: timezone::rfc3339(),
        detail: detail.to_string(),
    })
}

pub fn prune_operation_logs(pool: &DbPool) -> Result<usize, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    let old = connection
        .execute(
            "DELETE FROM operation_logs WHERE datetime(created_at)<datetime('now','-30 days')",
            [],
        )
        .map_err(|error| error.to_string())?;
    let overflow = connection
        .execute(
            "DELETE FROM operation_logs WHERE id IN (SELECT id FROM operation_logs ORDER BY datetime(created_at) DESC,id DESC LIMIT -1 OFFSET 5000)",
            [],
        )
        .map_err(|error| error.to_string())?;
    Ok(old + overflow)
}

pub fn record_log(
    pool: &DbPool,
    level: &str,
    category: &str,
    message: &str,
    details: serde_json::Value,
) {
    if let Ok(connection) = pool.get() {
        let _ = connection.execute(
            "INSERT INTO operation_logs(id,level,category,message,details_json) \
             VALUES(?1,?2,?3,?4,?5)",
            rusqlite::params![
                Uuid::new_v4().to_string(),
                level,
                category,
                message,
                details.to_string(),
            ],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdf_temp_cleanup_keeps_original_literature_files() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path().join("data");
        let pool = crate::db::create_pool(&root).expect("database pool");
        let cache_file = root
            .join("cache")
            .join("pdf-recognition")
            .join("temporary.txt");
        fs::create_dir_all(cache_file.parent().expect("cache parent")).expect("create cache");
        fs::write(&cache_file, b"temporary").expect("write cache");
        let literature_file = root.join("knowledge").join("literature").join("keep.pdf");
        fs::create_dir_all(literature_file.parent().expect("literature parent"))
            .expect("create literature directory");
        fs::write(&literature_file, b"pdf").expect("write literature file");

        let result = cleanup(&root, &pool, "pdf_temp_cache").expect("cleanup pdf temp cache");
        assert_eq!(result.target, "pdf_temp_cache");
        assert!(!cache_file.exists());
        assert!(literature_file.is_file());
    }

    #[test]
    fn health_report_keeps_current_schema_and_storage_summary() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path().join("data");
        let pool = crate::db::create_pool(&root).expect("database pool");
        let report = run(&root, &pool).expect("health report");
        assert!(report
            .checks
            .iter()
            .any(|item| item.key == "migration_version" && item.status == "ok"));
        assert!(report.storage.iter().any(|item| item.key == "total"));
    }
}
