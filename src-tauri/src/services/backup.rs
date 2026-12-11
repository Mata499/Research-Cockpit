use crate::{
    db::DbPool,
    models::{BackupVerificationCheck, BackupVerificationReport},
    services::{storage, timezone},
};
use chrono::{Duration, NaiveDateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;
use walkdir::WalkDir;
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

const BACKUP_FORMAT_VERSION: i64 = 4;
const MAX_ARCHIVE_ENTRIES: usize = 100_000;
const MAX_UNCOMPRESSED_BYTES: u64 = 100 * 1024 * 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 64 * 1024 * 1024;
const DATA_DIRECTORIES: [&str; 6] = [
    "projects",
    "knowledge",
    "personal-files",
    "competition-files",
    "trash",
    "mail",
];
/// 格式版本 3 及更早的备份不包含 `mail/`（邮件原文、已下载附件、草稿附件）。
///
/// 校验与恢复都必须按"清单里声明了才处理"来兼容旧归档：否则恢复旧备份时会把
/// 当前 `mail/` 当成待替换目录，反而清空用户现有的邮件。
const LEGACY_DATA_DIRECTORIES: [&str; 5] = [
    "projects",
    "knowledge",
    "personal-files",
    "competition-files",
    "trash",
];

#[derive(Debug, Clone, Copy)]
pub enum BackupKind {
    Manual,
    Automatic,
    PreRestore,
}

impl BackupKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Automatic => "automatic",
            Self::PreRestore => "pre_restore",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackupManifestFile {
    path: String,
    size_bytes: u64,
    sha256: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackupManifest {
    product: String,
    #[serde(alias = "version")]
    format_version: i64,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    backup_kind: String,
    #[serde(default)]
    data_root: String,
    #[serde(default)]
    data_directories: Vec<String>,
    #[serde(default)]
    file_count: usize,
    #[serde(default)]
    total_size_bytes: u64,
    #[serde(default)]
    files: Vec<BackupManifestFile>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RestoreMarker {
    pending_relative: String,
    archive_path: String,
    prepared_at: String,
}

#[derive(Debug)]
struct StagedBackupFile {
    id: String,
    original: PathBuf,
    staged: Option<PathBuf>,
}

pub fn create_backup(
    root: &Path,
    pool: &DbPool,
    label: &str,
    kind: BackupKind,
) -> Result<PathBuf, String> {
    create_backup_with_report(root, pool, label, kind).map(|(path, _)| path)
}

pub fn create_backup_with_report(
    root: &Path,
    pool: &DbPool,
    label: &str,
    kind: BackupKind,
) -> Result<(PathBuf, BackupVerificationReport), String> {
    let backup_dir = configured_backup_directory(root, pool)?;
    fs::create_dir_all(&backup_dir).map_err(|error| error.to_string())?;
    for directory in DATA_DIRECTORIES {
        let path = root.join(directory);
        if !path.is_dir() {
            return Err(format!("备份前检查失败：关键数据目录不存在：{directory}"));
        }
    }

    let record_id = Uuid::new_v4().to_string();
    let safe_label = sanitize_label(label);
    let stamp = timezone::now().format("%Y%m%d-%H%M%S");
    let unique_suffix = Uuid::new_v4().simple().to_string();
    let archive_name = format!(
        "G-Research-Cockpit-{stamp}-{}-{}-{}.zip",
        kind.as_str(),
        if safe_label.is_empty() {
            "backup"
        } else {
            &safe_label
        },
        &unique_suffix[..8]
    );
    let archive_path = backup_dir.join(&archive_name);
    let partial_path = backup_dir.join(format!(".{archive_name}.partial"));
    let staging = root
        .join("cache")
        .join(format!("backup-staging-{}", Uuid::new_v4()));

    fs::create_dir_all(staging.join("database")).map_err(|error| error.to_string())?;
    let snapshot = staging.join("database").join("g_research_cockpit.db");
    let snapshot_result = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        connection
            .execute(
                "VACUUM INTO ?1",
                params![snapshot.to_string_lossy().to_string()],
            )
            .map_err(|error| format!("创建数据库快照失败：{error}"))
    };
    if let Err(error) = snapshot_result {
        let _ = storage::remove_path(&staging);
        return Err(error);
    }
    if let Err(error) = insert_running_backup_record(pool, &record_id, kind, label, &archive_path) {
        let _ = storage::remove_path(&staging);
        return Err(error);
    }

    let result = (|| -> Result<(), String> {
        let file = File::create(&partial_path).map_err(|error| error.to_string())?;
        let mut zip = ZipWriter::new(file);
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .unix_permissions(0o644);
        let mut manifest_files = Vec::new();
        manifest_files.push(add_file(
            &mut zip,
            &snapshot,
            "database/g_research_cockpit.db",
            options,
        )?);
        for directory in DATA_DIRECTORIES {
            let base = root.join(directory);
            manifest_files.extend(add_tree(&mut zip, &base, root, options)?);
        }
        manifest_files.sort_by(|left, right| left.path.cmp(&right.path));
        let total_size_bytes = manifest_files.iter().try_fold(0_u64, |total, file| {
            total
                .checked_add(file.size_bytes)
                .ok_or_else(|| "备份文件总大小溢出".to_string())
        })?;
        let manifest = BackupManifest {
            product: "G Research Cockpit".into(),
            format_version: BACKUP_FORMAT_VERSION,
            created_at: timezone::rfc3339(),
            label: label.into(),
            backup_kind: kind.as_str().into(),
            data_root: root.to_string_lossy().to_string(),
            data_directories: DATA_DIRECTORIES
                .iter()
                .map(|directory| (*directory).to_string())
                .collect(),
            file_count: manifest_files.len(),
            total_size_bytes,
            files: manifest_files,
        };
        zip.start_file("manifest.json", options)
            .map_err(|error| error.to_string())?;
        zip.write_all(
            serde_json::to_string_pretty(&manifest)
                .map_err(|error| error.to_string())?
                .as_bytes(),
        )
        .map_err(|error| error.to_string())?;
        let mut finished = zip.finish().map_err(|error| error.to_string())?;
        finished.flush().map_err(|error| error.to_string())?;
        finished.sync_all().map_err(|error| error.to_string())?;
        fs::rename(&partial_path, &archive_path).map_err(|error| error.to_string())?;
        Ok(())
    })();

    let _ = storage::remove_path(&staging);
    if let Err(error) = result {
        let _ = storage::remove_path(&partial_path);
        update_backup_record(pool, &record_id, "failed", 0, &error)?;
        return Err(error);
    }

    let verification = match verify_backup(root, &archive_path) {
        Ok(report) => report,
        Err(error) => {
            let message = format!("备份创建后完整性验证失败：{error}");
            let _ = storage::remove_path(&archive_path);
            update_backup_record(pool, &record_id, "failed", 0, &message)?;
            return Err(message);
        }
    };
    let size = fs::metadata(&archive_path)
        .map_err(|error| error.to_string())?
        .len() as i64;
    update_backup_record(pool, &record_id, "completed", size, "")?;
    if matches!(kind, BackupKind::Automatic) {
        if let Err(error) = retain_automatic_backups(pool, 10) {
            let connection = pool.get().map_err(|pool_error| pool_error.to_string())?;
            let _ = connection.execute(
                "INSERT INTO notifications(id,title,body,category)\
                 VALUES(?1,'旧自动备份清理失败',?2,'backup_cleanup')",
                params![Uuid::new_v4().to_string(), error],
            );
        }
    }
    Ok((archive_path, verification))
}

pub fn verify_backup(root: &Path, archive_path: &Path) -> Result<BackupVerificationReport, String> {
    if !archive_path.is_file() {
        return Err("备份文件不存在".into());
    }
    let archive_size_bytes = fs::metadata(archive_path)
        .map_err(|error| error.to_string())?
        .len() as i64;
    let verification_dir = root
        .join("cache")
        .join(format!("backup-verify-{}", Uuid::new_v4()));
    fs::create_dir_all(&verification_dir).map_err(|error| error.to_string())?;
    let database_copy = verification_dir.join("g_research_cockpit.db");

    let result = (|| -> Result<BackupVerificationReport, String> {
        let file = File::open(archive_path).map_err(|error| error.to_string())?;
        let mut archive =
            ZipArchive::new(file).map_err(|error| format!("备份压缩包无效：{error}"))?;
        if archive.len() > MAX_ARCHIVE_ENTRIES {
            return Err("备份文件包含的条目过多，已拒绝验证".into());
        }

        let manifest = read_archive_manifest(&mut archive)?;
        validate_manifest_value(&manifest)?;
        let is_checksum_manifest = manifest.format_version >= 3;
        let mut checks = Vec::new();
        let mut overall_status = "ok".to_string();

        checks.push(BackupVerificationCheck {
            key: "archive".into(),
            label: "ZIP 压缩包".into(),
            status: "ok".into(),
            detail: format!(
                "压缩包可读取，共 {} 个条目，文件大小 {} 字节",
                archive.len(),
                archive_size_bytes
            ),
        });
        checks.push(BackupVerificationCheck {
            key: "manifest".into(),
            label: "备份清单".into(),
            status: "ok".into(),
            detail: format!(
                "manifest.json 有效，备份格式版本 {}",
                manifest.format_version
            ),
        });

        let mut expected_files = HashMap::<String, BackupManifestFile>::new();
        if is_checksum_manifest {
            let declared_directories = manifest
                .data_directories
                .iter()
                .map(String::as_str)
                .collect::<HashSet<_>>();
            let required_directories: &[&str] = if manifest.format_version >= BACKUP_FORMAT_VERSION
            {
                &DATA_DIRECTORIES
            } else {
                &LEGACY_DATA_DIRECTORIES
            };
            let missing_directories = required_directories
                .iter()
                .filter(|directory| !declared_directories.contains(**directory))
                .copied()
                .collect::<Vec<_>>();
            if !missing_directories.is_empty() {
                return Err(format!(
                    "备份清单缺少关键数据目录：{}",
                    missing_directories.join("、")
                ));
            }
            checks.push(BackupVerificationCheck {
                key: "data_directories".into(),
                label: "关键数据目录".into(),
                status: "ok".into(),
                detail: format!("已声明并覆盖 {} 个关键数据目录", required_directories.len()),
            });

            if manifest.file_count != manifest.files.len() {
                return Err(format!(
                    "备份文件数量清单不一致：声明 {}，实际清单 {}",
                    manifest.file_count,
                    manifest.files.len()
                ));
            }
            let declared_total = manifest.files.iter().try_fold(0_u64, |total, entry| {
                total
                    .checked_add(entry.size_bytes)
                    .ok_or_else(|| "备份清单文件总大小溢出".to_string())
            })?;
            if declared_total != manifest.total_size_bytes {
                return Err(format!(
                    "备份总字节数清单不一致：声明 {}，文件清单合计 {}",
                    manifest.total_size_bytes, declared_total
                ));
            }
            for entry in &manifest.files {
                let path = Path::new(&entry.path);
                validate_archive_entry(path)?;
                if entry.path == "manifest.json" {
                    return Err("备份文件清单不能包含 manifest.json 自身".into());
                }
                if entry.sha256.len() != 64
                    || !entry
                        .sha256
                        .chars()
                        .all(|character| character.is_ascii_hexdigit())
                {
                    return Err(format!("备份文件 SHA-256 格式无效：{}", entry.path));
                }
                if expected_files
                    .insert(entry.path.clone(), entry.clone())
                    .is_some()
                {
                    return Err(format!("备份文件清单存在重复路径：{}", entry.path));
                }
            }
            if !expected_files.contains_key("database/g_research_cockpit.db") {
                return Err("备份文件清单缺少数据库文件".into());
            }
            checks.push(BackupVerificationCheck {
                key: "file_manifest".into(),
                label: "文件清单".into(),
                status: "ok".into(),
                detail: format!(
                    "文件数量 {}，未压缩数据总计 {} 字节",
                    manifest.file_count, manifest.total_size_bytes
                ),
            });
        } else {
            overall_status = "warning".into();
            checks.push(BackupVerificationCheck {
                key: "data_directories".into(),
                label: "关键数据目录".into(),
                status: "warning".into(),
                detail: "旧备份格式未记录关键目录清单，可继续检查 ZIP 与数据库。".into(),
            });
            checks.push(BackupVerificationCheck {
                key: "file_manifest".into(),
                label: "文件清单".into(),
                status: "warning".into(),
                detail: "旧备份格式未包含逐文件数量、大小与 SHA-256 清单。".into(),
            });
        }

        let mut seen_entries = HashSet::<String>::new();
        let mut seen_data_files = HashSet::<String>::new();
        let mut total_uncompressed_bytes = 0_u64;
        let mut actual_data_bytes = 0_u64;
        let mut actual_data_file_count = 0_usize;
        let mut checksum_verified_count = 0_usize;
        let mut manifest_found = false;
        let mut database_found = false;

        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).map_err(|error| error.to_string())?;
            total_uncompressed_bytes = total_uncompressed_bytes
                .checked_add(entry.size())
                .ok_or_else(|| "备份文件大小溢出".to_string())?;
            if total_uncompressed_bytes > MAX_UNCOMPRESSED_BYTES {
                return Err("备份解压后的总大小超过安全限制".into());
            }
            let Some(safe_relative) = entry.enclosed_name() else {
                return Err("备份中包含不安全路径".into());
            };
            validate_archive_entry(&safe_relative)?;
            let relative = safe_relative.to_string_lossy().replace('\\', "/");
            if !seen_entries.insert(relative.clone()) {
                return Err(format!("备份中包含重复路径：{relative}"));
            }
            if entry.is_dir() {
                continue;
            }
            if relative == "manifest.json" {
                manifest_found = true;
                continue;
            }

            actual_data_file_count += 1;
            let mut actual_size = 0_u64;
            let mut digest = Sha256::new();
            let mut database_output = if relative == "database/g_research_cockpit.db" {
                database_found = true;
                Some(File::create(&database_copy).map_err(|error| error.to_string())?)
            } else {
                None
            };
            let mut buffer = [0_u8; 128 * 1024];
            loop {
                let read = entry.read(&mut buffer).map_err(|error| error.to_string())?;
                if read == 0 {
                    break;
                }
                actual_size = actual_size
                    .checked_add(read as u64)
                    .ok_or_else(|| "备份文件大小溢出".to_string())?;
                if actual_data_bytes
                    .checked_add(actual_size)
                    .map_or(true, |sum| sum > MAX_UNCOMPRESSED_BYTES)
                {
                    return Err("备份解压后的实际总大小超过安全限制".into());
                }
                digest.update(&buffer[..read]);
                if let Some(output) = database_output.as_mut() {
                    output
                        .write_all(&buffer[..read])
                        .map_err(|error| error.to_string())?;
                }
            }
            if let Some(mut output) = database_output {
                output.flush().map_err(|error| error.to_string())?;
                output.sync_all().map_err(|error| error.to_string())?;
            }
            actual_data_bytes = actual_data_bytes
                .checked_add(actual_size)
                .ok_or_else(|| "备份文件总大小溢出".to_string())?;

            if is_checksum_manifest {
                let expected = expected_files
                    .get(&relative)
                    .ok_or_else(|| format!("备份中存在未登记文件：{relative}"))?;
                if expected.size_bytes != actual_size {
                    return Err(format!(
                        "备份文件大小校验失败：{relative}，声明 {}，实际 {}",
                        expected.size_bytes, actual_size
                    ));
                }
                let actual_hash = format!("{:x}", digest.finalize());
                if !actual_hash.eq_ignore_ascii_case(&expected.sha256) {
                    return Err(format!("备份文件 SHA-256 校验失败：{relative}"));
                }
                checksum_verified_count += 1;
                seen_data_files.insert(relative);
            }
        }

        if !manifest_found {
            return Err("备份中缺少 manifest.json".into());
        }
        if !database_found {
            return Err("备份中缺少数据库文件".into());
        }
        if is_checksum_manifest {
            let missing_files = expected_files
                .keys()
                .filter(|path| !seen_data_files.contains(*path))
                .take(5)
                .cloned()
                .collect::<Vec<_>>();
            if !missing_files.is_empty() {
                return Err(format!(
                    "备份缺少文件清单中的文件：{}{}",
                    missing_files.join("、"),
                    if expected_files.len() > seen_data_files.len() + missing_files.len() {
                        " 等"
                    } else {
                        ""
                    }
                ));
            }
            if actual_data_file_count != manifest.file_count {
                return Err(format!(
                    "备份文件数量校验失败：声明 {}，实际 {}",
                    manifest.file_count, actual_data_file_count
                ));
            }
            if actual_data_bytes != manifest.total_size_bytes {
                return Err(format!(
                    "备份总字节数校验失败：声明 {}，实际 {}",
                    manifest.total_size_bytes, actual_data_bytes
                ));
            }
            checks.push(BackupVerificationCheck {
                key: "sha256".into(),
                label: "SHA-256 校验".into(),
                status: "ok".into(),
                detail: format!(
                    "{} 个数据文件全部通过 SHA-256 校验",
                    checksum_verified_count
                ),
            });
        } else {
            checks.push(BackupVerificationCheck {
                key: "sha256".into(),
                label: "SHA-256 校验".into(),
                status: "warning".into(),
                detail: "旧备份格式没有逐文件 SHA-256，无法执行内容级哈希校验。".into(),
            });
        }

        let database_validation = inspect_database(&database_copy)?;
        checks.push(BackupVerificationCheck {
            key: "database_integrity".into(),
            label: "SQLite 完整性".into(),
            status: "ok".into(),
            detail: format!(
                "PRAGMA integrity_check = ok；schema_migrations 最新版本 {}",
                database_validation.schema_version
            ),
        });
        checks.push(BackupVerificationCheck {
            key: "foreign_keys".into(),
            label: "数据库外键".into(),
            status: "ok".into(),
            detail: "PRAGMA foreign_key_check 未发现异常。".into(),
        });

        Ok(BackupVerificationReport {
            archive_path: archive_path.to_string_lossy().to_string(),
            verified_at: timezone::rfc3339(),
            overall_status,
            format_version: manifest.format_version,
            created_at: manifest.created_at,
            label: manifest.label,
            backup_kind: manifest.backup_kind,
            archive_size_bytes,
            archive_entry_count: archive.len() as i64,
            data_file_count: actual_data_file_count as i64,
            data_bytes: actual_data_bytes as i64,
            checksum_verified_count: checksum_verified_count as i64,
            checks,
        })
    })();

    let cleanup_result = storage::remove_path(&verification_dir);
    match (result, cleanup_result) {
        (Ok(report), Ok(())) => Ok(report),
        (Ok(_), Err(error)) => Err(format!("备份验证完成，但临时验证文件清理失败：{error}")),
        (Err(error), _) => Err(error),
    }
}

pub fn prepare_restore(root: &Path, archive_path: &Path) -> Result<(), String> {
    if !archive_path.is_file() {
        return Err("备份文件不存在".into());
    }
    verify_backup(root, archive_path)?;
    let cache = root.join("cache");
    fs::create_dir_all(&cache).map_err(|error| error.to_string())?;
    cleanup_previous_restore(root)?;
    let pending = cache.join(format!("restore-pending-{}", Uuid::new_v4()));
    fs::create_dir_all(&pending).map_err(|error| error.to_string())?;
    let mut restore_directories = vec!["database"];
    restore_directories.extend(DATA_DIRECTORIES);
    for directory in restore_directories {
        fs::create_dir_all(pending.join(directory)).map_err(|error| error.to_string())?;
    }

    let extraction_result = (|| -> Result<(), String> {
        let file = File::open(archive_path).map_err(|error| error.to_string())?;
        let mut archive =
            ZipArchive::new(file).map_err(|error| format!("备份压缩包无效：{error}"))?;
        if archive.len() > MAX_ARCHIVE_ENTRIES {
            return Err("备份文件包含的条目过多，已拒绝恢复".into());
        }
        let mut actual_total = 0_u64;
        for index in 0..archive.len() {
            let entry = archive.by_index(index).map_err(|error| error.to_string())?;
            if entry.size() > MAX_UNCOMPRESSED_BYTES {
                return Err("备份解压后的总大小超过安全限制".into());
            }
            let Some(safe_relative) = entry.enclosed_name() else {
                return Err("备份中包含不安全路径".into());
            };
            validate_archive_entry(&safe_relative)?;
            let target = pending.join(&safe_relative);
            if entry.is_dir() {
                fs::create_dir_all(&target).map_err(|error| error.to_string())?;
            } else {
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
                }
                let remaining = MAX_UNCOMPRESSED_BYTES.saturating_sub(actual_total);
                let mut output = File::create(&target).map_err(|error| error.to_string())?;
                let mut bounded = entry.take(remaining.saturating_add(1));
                let copied =
                    std::io::copy(&mut bounded, &mut output).map_err(|error| error.to_string())?;
                if copied > remaining {
                    return Err("备份解压后的实际总大小超过安全限制".into());
                }
                actual_total = actual_total
                    .checked_add(copied)
                    .ok_or_else(|| "备份文件大小溢出".to_string())?;
                output.flush().map_err(|error| error.to_string())?;
                output.sync_all().map_err(|error| error.to_string())?;
            }
        }
        validate_manifest(&pending.join("manifest.json"))?;
        validate_database(&pending.join("database").join("g_research_cockpit.db"))?;
        Ok(())
    })();

    if let Err(error) = extraction_result {
        let _ = storage::remove_path(&pending);
        return Err(error);
    }

    let marker = RestoreMarker {
        pending_relative: storage::relative_string(root, &pending)?,
        archive_path: archive_path.to_string_lossy().to_string(),
        prepared_at: timezone::rfc3339(),
    };
    storage::atomic_write_json(&cache.join("restore_pending.json"), &marker)?;
    Ok(())
}

pub fn apply_pending_restore(root: &Path) -> Result<(), String> {
    let marker_path = root.join("cache").join("restore_pending.json");
    if !marker_path.exists() {
        return Ok(());
    }
    let marker: RestoreMarker = storage::read_json(&marker_path)?;
    let pending = storage::resolve_relative(root, &marker.pending_relative)?;
    let source_data_root = manifest_data_root(&pending.join("manifest.json"))?;
    let pending_database = pending.join("database").join("g_research_cockpit.db");
    validate_database(&pending_database)?;

    let rollback = root
        .join("cache")
        .join(format!("restore-rollback-{}", Uuid::new_v4()));
    fs::create_dir_all(&rollback).map_err(|error| error.to_string())?;
    // 只交换备份清单里真正声明过的目录：格式版本 3 及更早的备份没有 `mail/`，
    // 若把它也纳入交换，恢复旧备份就会清空用户当前的邮件。
    let directories = restore_swap_directories(&pending)?;

    let swap_result = (|| -> Result<(), String> {
        for directory in &directories {
            let current = root.join(*directory);
            if current.exists() {
                storage::move_path(&current, &rollback.join(*directory))?;
            }
        }
        for directory in &directories {
            let restored = pending.join(*directory);
            if restored.exists() {
                storage::move_path(&restored, &root.join(*directory))?;
            } else {
                fs::create_dir_all(root.join(*directory)).map_err(|error| error.to_string())?;
            }
        }
        validate_database(&root.join("database").join("g_research_cockpit.db"))?;
        rewrite_restored_paths(root, source_data_root.as_deref())?;
        Ok(())
    })();

    if let Err(error) = swap_result {
        let mut rollback_errors = Vec::new();
        for directory in &directories {
            if let Err(cleanup_error) = storage::remove_path(&root.join(*directory)) {
                rollback_errors.push(cleanup_error);
            }
            let previous = rollback.join(*directory);
            if previous.exists() {
                if let Err(restore_error) = storage::move_path(&previous, &root.join(*directory)) {
                    rollback_errors.push(restore_error);
                }
            }
        }
        let _ = storage::remove_path(&marker_path);
        if rollback_errors.is_empty() {
            let _ = storage::remove_path(&pending);
            let _ = storage::remove_path(&rollback);
            return Err(format!("恢复失败，原数据已回滚：{error}"));
        }
        return Err(format!(
            "恢复失败且自动回滚未完全成功：{error}；回滚数据保留在 {}；错误：{}",
            rollback.display(),
            rollback_errors.join("；")
        ));
    }

    storage::remove_path(&marker_path)?;
    let _ = storage::remove_path(&pending);
    let _ = storage::remove_path(&rollback);
    Ok(())
}

pub fn run_automatic_backup_if_due(root: &Path, pool: &DbPool) -> Result<Option<PathBuf>, String> {
    let (mode, last_at) = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let mode = setting(&connection, "backup_mode", "manual")?;
        let last_at = setting(&connection, "last_auto_backup_at", "")?;
        (mode, last_at)
    };
    if mode == "manual" {
        return Ok(None);
    }
    let required = if mode == "weekly" {
        Duration::days(7)
    } else {
        Duration::days(1)
    };
    let due = if last_at.is_empty() {
        true
    } else {
        NaiveDateTime::parse_from_str(&last_at, "%Y-%m-%d %H:%M:%S")
            .map(|last| Utc::now().naive_utc() - last >= required)
            .unwrap_or(true)
    };
    if !due {
        return Ok(None);
    }

    let path = create_backup(root, pool, "scheduled", BackupKind::Automatic)?;
    let connection = pool.get().map_err(|error| error.to_string())?;
    connection
        .execute(
            "INSERT INTO app_settings(key,value,updated_at)\
             VALUES('last_auto_backup_at',datetime('now'),datetime('now'))\
             ON CONFLICT(key) DO UPDATE SET value=datetime('now'),updated_at=datetime('now')",
            [],
        )
        .map_err(|error| error.to_string())?;
    let _ = connection.execute(
        "INSERT INTO notifications(id,title,body,category)\
         VALUES(?1,'自动备份完成',?2,'backup')",
        params![Uuid::new_v4().to_string(), path.to_string_lossy()],
    );
    Ok(Some(path))
}

fn configured_backup_directory(root: &Path, pool: &DbPool) -> Result<PathBuf, String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    let configured = setting(&connection, "backup_location", "")?;
    let path = if configured.trim().is_empty() {
        root.join("backups")
    } else {
        PathBuf::from(configured)
    };
    validate_backup_directory(root, &path)?;
    fs::create_dir_all(&path).map_err(|error| format!("无法创建备份目录：{error}"))?;
    let probe = path.join(format!(".backup-write-test-{}", Uuid::new_v4()));
    fs::write(&probe, b"ok").map_err(|error| format!("备份目录不可写：{error}"))?;
    fs::remove_file(probe).map_err(|error| error.to_string())?;
    Ok(path)
}

pub fn validate_backup_directory(root: &Path, path: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("备份目录必须使用绝对路径".into());
    }
    if path == root {
        return Err("备份目录不能直接设置为数据根目录".into());
    }
    for protected in ["database", "cache"]
        .into_iter()
        .chain(DATA_DIRECTORIES.iter().copied())
    {
        let protected_path = root.join(protected);
        if storage::is_same_or_nested(&protected_path, path) {
            return Err(format!("备份目录不能位于数据目录的 {protected} 文件夹内"));
        }
    }
    Ok(())
}

pub fn recover_interrupted_records(pool: &DbPool) -> Result<usize, String> {
    let interrupted = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let mut statement = connection
            .prepare("SELECT file_path FROM backup_records WHERE status='running'")
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?
    };
    let connection = pool.get().map_err(|error| error.to_string())?;
    let updated = connection
        .execute(
            "UPDATE backup_records SET status='failed',\
               error_message='应用在备份完成前退出，临时文件已忽略'\
             WHERE status='running'",
            [],
        )
        .map_err(|error| error.to_string())?;
    for archive in interrupted {
        let archive = PathBuf::from(archive);
        let Some(parent) = archive.parent() else {
            continue;
        };
        let Some(name) = archive.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        let partial = parent.join(format!(".{name}.partial"));
        let _ = storage::remove_path(&partial);
    }
    Ok(updated)
}

fn read_archive_manifest<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
) -> Result<BackupManifest, String> {
    let entry = archive
        .by_name("manifest.json")
        .map_err(|_| "备份中缺少 manifest.json".to_string())?;
    if entry.size() > MAX_MANIFEST_BYTES {
        return Err("备份 manifest.json 过大，已拒绝验证".into());
    }
    let mut content = String::new();
    entry
        .take(MAX_MANIFEST_BYTES.saturating_add(1))
        .read_to_string(&mut content)
        .map_err(|error| format!("读取备份 manifest.json 失败：{error}"))?;
    if content.len() as u64 > MAX_MANIFEST_BYTES {
        return Err("备份 manifest.json 实际大小超过安全限制".into());
    }
    serde_json::from_str(&content).map_err(|error| format!("备份 manifest.json 无效：{error}"))
}

fn validate_manifest_value(manifest: &BackupManifest) -> Result<(), String> {
    if manifest.product != "G Research Cockpit" {
        return Err("所选压缩包不是 G Research Cockpit 备份".into());
    }
    if !(1..=BACKUP_FORMAT_VERSION).contains(&manifest.format_version) {
        return Err(format!("不支持的备份格式版本：{}", manifest.format_version));
    }
    Ok(())
}

fn validate_manifest(path: &Path) -> Result<(), String> {
    if !path.is_file() {
        return Err("备份中缺少 manifest.json".into());
    }
    let manifest: BackupManifest = storage::read_json(path)?;
    validate_manifest_value(&manifest)
}

fn manifest_data_root(path: &Path) -> Result<Option<PathBuf>, String> {
    let manifest: BackupManifest = storage::read_json(path)?;
    validate_manifest_value(&manifest)?;
    if manifest.data_root.trim().is_empty() {
        Ok(None)
    } else {
        Ok(Some(PathBuf::from(manifest.data_root)))
    }
}

/// 恢复时要交换的目录：数据库快照，加上备份清单里声明过的数据目录。
///
/// 旧归档（格式版本 < 4）没有 `mail/`，这里就不会返回它，从而保留用户当前的邮件。
fn restore_swap_directories(pending: &Path) -> Result<Vec<&'static str>, String> {
    let manifest: BackupManifest = storage::read_json(&pending.join("manifest.json"))?;
    validate_manifest_value(&manifest)?;
    let declared = manifest
        .data_directories
        .into_iter()
        .collect::<HashSet<_>>();
    let mut directories = vec!["database"];
    if manifest.format_version < 3 && declared.is_empty() {
        // Legacy v1/v2 manifests did not list data_directories; restore non-mail
        // data directories that are present in the extracted archive.
        directories.extend(
            DATA_DIRECTORIES
                .iter()
                .copied()
                .filter(|directory| *directory != "mail" && pending.join(directory).exists()),
        );
    } else {
        directories.extend(
            DATA_DIRECTORIES
                .iter()
                .copied()
                .filter(|directory| declared.contains(*directory)),
        );
    }
    Ok(directories)
}

fn rewrite_restored_paths(root: &Path, source_root: Option<&Path>) -> Result<(), String> {
    let Some(source_root) = source_root else {
        return Ok(());
    };
    let database = root.join("database").join("g_research_cockpit.db");
    let connection = Connection::open(&database).map_err(|error| error.to_string())?;
    let backup_location: Option<String> = connection
        .query_row(
            "SELECT value FROM app_settings WHERE key='backup_location'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    if let Some(location) = backup_location {
        if let Some(rebased) = rebase_path(Path::new(&location), source_root, root) {
            connection
                .execute(
                    "UPDATE app_settings SET value=?1,updated_at=datetime('now')\
                     WHERE key='backup_location'",
                    params![rebased.to_string_lossy()],
                )
                .map_err(|error| error.to_string())?;
        }
    }

    let has_records: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master\
             WHERE type='table' AND name='backup_records'",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if has_records == 0 {
        return Ok(());
    }
    let mut statement = connection
        .prepare("SELECT id,file_path FROM backup_records")
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|error| error.to_string())?;
    let records = rows
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    drop(statement);
    for (id, path) in records {
        if let Some(rebased) = rebase_path(Path::new(&path), source_root, root) {
            connection
                .execute(
                    "UPDATE backup_records SET file_path=?2 WHERE id=?1",
                    params![id, rebased.to_string_lossy()],
                )
                .map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

fn rebase_path(path: &Path, source_root: &Path, target_root: &Path) -> Option<PathBuf> {
    path.strip_prefix(source_root)
        .ok()
        .map(|relative| target_root.join(relative))
}

#[derive(Debug)]
struct DatabaseValidation {
    schema_version: i64,
}

fn inspect_database(path: &Path) -> Result<DatabaseValidation, String> {
    if !path.is_file() {
        return Err("备份中缺少数据库文件".into());
    }
    let connection =
        Connection::open(path).map_err(|error| format!("无法打开备份数据库：{error}"))?;
    let integrity: String = connection
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .map_err(|error| format!("数据库完整性检查失败：{error}"))?;
    if integrity != "ok" {
        return Err(format!("备份数据库损坏：{integrity}"));
    }
    let mut foreign_keys = connection
        .prepare("PRAGMA foreign_key_check")
        .map_err(|error| error.to_string())?;
    let mut rows = foreign_keys.query([]).map_err(|error| error.to_string())?;
    if rows.next().map_err(|error| error.to_string())?.is_some() {
        return Err("备份数据库存在无效的外键关系".into());
    }
    let migrations: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='schema_migrations'",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if migrations != 1 {
        return Err("备份数据库缺少迁移信息".into());
    }
    let schema_version: i64 = connection
        .query_row(
            "SELECT COALESCE(MAX(version),0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if schema_version > crate::db::LATEST_SCHEMA_VERSION {
        return Err(format!(
            "备份中的数据库 schema 版本为 {schema_version}，高于当前应用支持的 {}。请先升级应用再恢复这份备份。",
            crate::db::LATEST_SCHEMA_VERSION
        ));
    }
    Ok(DatabaseValidation { schema_version })
}

fn validate_database(path: &Path) -> Result<(), String> {
    inspect_database(path).map(|_| ())
}

fn validate_archive_entry(path: &Path) -> Result<(), String> {
    let first = path
        .components()
        .next()
        .and_then(|component| component.as_os_str().to_str())
        .ok_or_else(|| "备份中包含无效路径".to_string())?;
    if !matches!(
        first,
        "database"
            | "projects"
            | "knowledge"
            | "personal-files"
            | "competition-files"
            | "trash"
            | "mail"
            | "manifest.json"
    ) {
        return Err(format!("备份中包含未知顶级路径：{first}"));
    }
    Ok(())
}

fn setting(connection: &Connection, key: &str, default: &str) -> Result<String, String> {
    connection
        .query_row(
            "SELECT value FROM app_settings WHERE key=?1",
            params![key],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())
        .map(|value| value.unwrap_or_else(|| default.into()))
}

fn insert_running_backup_record(
    pool: &DbPool,
    id: &str,
    kind: BackupKind,
    label: &str,
    path: &Path,
) -> Result<(), String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    connection
        .execute(
            "INSERT INTO backup_records(\
               id,backup_kind,label,file_path,status,size_bytes,error_message\
             ) VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![
                id,
                kind.as_str(),
                label,
                path.to_string_lossy(),
                "running",
                0,
                ""
            ],
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn update_backup_record(
    pool: &DbPool,
    id: &str,
    status: &str,
    size: i64,
    error_message: &str,
) -> Result<(), String> {
    let connection = pool.get().map_err(|error| error.to_string())?;
    connection
        .execute(
            "UPDATE backup_records SET status=?2,size_bytes=?3,error_message=?4 WHERE id=?1",
            params![id, status, size, error_message],
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn retain_automatic_backups(pool: &DbPool, keep: usize) -> Result<(), String> {
    let old_records = {
        let connection = pool.get().map_err(|error| error.to_string())?;
        let mut statement = connection
            .prepare(
                "SELECT id,file_path FROM backup_records\
                 WHERE backup_kind='automatic' AND status='completed'\
                 ORDER BY created_at DESC LIMIT -1 OFFSET ?1",
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map(params![keep as i64], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| error.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?
    };

    let mut staged_files = Vec::new();
    for (id, path) in old_records {
        let original = PathBuf::from(path);
        let staged = if original.exists() {
            let parent = original
                .parent()
                .ok_or_else(|| "自动备份文件路径无效".to_string())?;
            let name = original
                .file_name()
                .and_then(|value| value.to_str())
                .ok_or_else(|| "自动备份文件名无效".to_string())?;
            let staged = parent.join(format!(".{name}.deleting-{}", Uuid::new_v4()));
            if let Err(error) = storage::move_path(&original, &staged) {
                let rollback_errors = restore_staged_backup_files(&staged_files);
                if rollback_errors.is_empty() {
                    return Err(format!("暂存旧自动备份失败，已回滚：{error}"));
                }
                return Err(format!(
                    "暂存旧自动备份失败且回滚不完整：{error}；{}",
                    rollback_errors.join("；")
                ));
            }
            Some(staged)
        } else {
            None
        };
        staged_files.push(StagedBackupFile {
            id,
            original,
            staged,
        });
    }

    let database_result = (|| -> Result<(), String> {
        let mut connection = pool.get().map_err(|error| error.to_string())?;
        let transaction = connection
            .transaction()
            .map_err(|error| error.to_string())?;
        for staged_file in &staged_files {
            transaction
                .execute(
                    "DELETE FROM backup_records WHERE id=?1",
                    params![staged_file.id],
                )
                .map_err(|error| error.to_string())?;
        }
        transaction.commit().map_err(|error| error.to_string())
    })();

    if let Err(error) = database_result {
        let rollback_errors = restore_staged_backup_files(&staged_files);
        if rollback_errors.is_empty() {
            return Err(format!("清理旧自动备份记录失败，文件已回滚：{error}"));
        }
        return Err(format!(
            "清理旧自动备份记录失败且文件回滚不完整：{error}；{}",
            rollback_errors.join("；")
        ));
    }

    let mut cleanup_errors = Vec::new();
    for staged_file in staged_files {
        if let Some(staged) = staged_file.staged {
            if let Err(error) = storage::remove_path(&staged) {
                cleanup_errors.push(format!("{}：{error}", staged.display()));
            }
        }
    }
    if cleanup_errors.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "旧自动备份记录已清理，但暂存文件删除失败：{}",
            cleanup_errors.join("；")
        ))
    }
}

fn restore_staged_backup_files(staged_files: &[StagedBackupFile]) -> Vec<String> {
    let mut errors = Vec::new();
    for staged_file in staged_files.iter().rev() {
        let Some(staged) = &staged_file.staged else {
            continue;
        };
        if !staged.exists() {
            continue;
        }
        if staged_file.original.exists() {
            errors.push(format!(
                "无法恢复 {}：原路径已被占用",
                staged_file.original.display()
            ));
            continue;
        }
        if let Err(error) = storage::move_path(staged, &staged_file.original) {
            errors.push(format!(
                "无法恢复 {}：{error}",
                staged_file.original.display()
            ));
        }
    }
    errors
}

fn cleanup_previous_restore(root: &Path) -> Result<(), String> {
    let marker_path = root.join("cache").join("restore_pending.json");
    if !marker_path.exists() {
        return Ok(());
    }
    let marker: RestoreMarker = storage::read_json(&marker_path)?;
    let pending = storage::resolve_relative(root, &marker.pending_relative)?;
    storage::remove_path(&pending)?;
    storage::remove_path(&marker_path)
}

fn add_tree<W: Write + Seek>(
    zip: &mut ZipWriter<W>,
    base: &Path,
    root: &Path,
    options: SimpleFileOptions,
) -> Result<Vec<BackupManifestFile>, String> {
    let mut files = Vec::new();
    for entry in WalkDir::new(base).follow_links(false) {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry.file_type().is_symlink() || storage::is_link_like(entry.path()) {
            return Err(format!(
                "备份中不允许符号链接或目录联接：{}",
                entry.path().display()
            ));
        }
        if entry.file_type().is_file() {
            let relative = entry
                .path()
                .strip_prefix(root)
                .map_err(|error| error.to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            files.push(add_file(zip, entry.path(), &relative, options)?);
        }
    }
    Ok(files)
}

fn add_file<W: Write + Seek>(
    zip: &mut ZipWriter<W>,
    path: &Path,
    name: &str,
    options: SimpleFileOptions,
) -> Result<BackupManifestFile, String> {
    zip.start_file(name, options)
        .map_err(|error| error.to_string())?;
    let mut input = File::open(path).map_err(|error| error.to_string())?;
    let mut buffer = [0_u8; 128 * 1024];
    let mut digest = Sha256::new();
    let mut size_bytes = 0_u64;
    loop {
        let read = input.read(&mut buffer).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
        size_bytes = size_bytes
            .checked_add(read as u64)
            .ok_or_else(|| "备份文件大小溢出".to_string())?;
        zip.write_all(&buffer[..read])
            .map_err(|error| error.to_string())?;
    }
    Ok(BackupManifestFile {
        path: name.to_string(),
        size_bytes,
        sha256: format!("{:x}", digest.finalize()),
    })
}

fn sanitize_label(value: &str) -> String {
    value
        .chars()
        .filter(|character| {
            character.is_ascii_alphanumeric() || *character == '-' || *character == '_'
        })
        .take(48)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_backup_verifies_file_manifest_and_database() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path().join("data");
        let pool = crate::db::create_pool(&root).expect("database pool");
        fs::write(
            root.join("projects").join("probe.txt"),
            b"backup verification",
        )
        .expect("write managed file");

        let (archive, report) =
            create_backup_with_report(&root, &pool, "verification", BackupKind::Manual)
                .expect("create verified backup");

        assert!(archive.is_file());
        assert_eq!(report.format_version, BACKUP_FORMAT_VERSION);
        assert_eq!(report.overall_status, "ok");
        assert!(report.data_file_count >= 2);
        assert_eq!(report.data_file_count, report.checksum_verified_count);
        assert!(report
            .checks
            .iter()
            .any(|check| check.key == "database_integrity" && check.status == "ok"));
        assert!(report
            .checks
            .iter()
            .any(|check| check.key == "sha256" && check.status == "ok"));
    }

    #[test]
    fn backup_includes_mail_raw_and_attachments() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path().join("data");
        let pool = crate::db::create_pool(&root).expect("database pool");
        fs::create_dir_all(root.join("mail").join("raw")).expect("create mail dir");
        fs::write(
            root.join("mail").join("raw").join("probe.eml"),
            b"Subject: probe\r\n\r\nbody",
        )
        .expect("write mail file");

        let archive =
            create_backup(&root, &pool, "mail", BackupKind::Manual).expect("create backup");
        let file = fs::File::open(&archive).expect("open archive");
        let mut zip = zip::ZipArchive::new(file).expect("read archive");
        let names = (0..zip.len())
            .map(|index| {
                zip.by_index(index)
                    .expect("archive entry")
                    .name()
                    .to_string()
            })
            .collect::<Vec<_>>();
        assert!(
            names.iter().any(|name| name == "mail/raw/probe.eml"),
            "完整备份必须包含邮件原文与附件目录：{names:?}"
        );
    }

    #[test]
    fn restore_swap_directories_follows_the_manifest() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let pending = directory.path().join("pending");
        fs::create_dir_all(&pending).expect("create pending directory");

        let write_manifest = |format_version: i64, directories: &[&str]| {
            let manifest = serde_json::json!({
                "product": "G Research Cockpit",
                "formatVersion": format_version,
                "dataDirectories": directories,
            });
            fs::write(
                pending.join("manifest.json"),
                serde_json::to_vec(&manifest).expect("serialize manifest"),
            )
            .expect("write manifest");
        };

        write_manifest(BACKUP_FORMAT_VERSION, &["projects", "mail"]);
        let current = restore_swap_directories(&pending).expect("current manifest");
        assert!(current.contains(&"database"));
        assert!(
            current.contains(&"mail"),
            "声明了 mail 的备份必须参与恢复交换"
        );

        // 旧归档的清单里没有 mail：绝不能把它纳入交换，否则恢复旧备份会清空现有邮件。
        write_manifest(
            3,
            &[
                "projects",
                "knowledge",
                "personal-files",
                "competition-files",
                "trash",
            ],
        );
        let legacy = restore_swap_directories(&pending).expect("legacy manifest");
        assert!(legacy.contains(&"database"));
        assert!(
            !legacy.contains(&"mail"),
            "未声明 mail 的旧备份不应触碰 mail 目录"
        );
    }

    #[test]
    fn verification_rejects_file_content_that_no_longer_matches_manifest() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path().join("data");
        let pool = crate::db::create_pool(&root).expect("database pool");
        fs::write(root.join("projects").join("probe.txt"), b"original")
            .expect("write managed file");
        let archive =
            create_backup(&root, &pool, "tamper", BackupKind::Manual).expect("create backup");
        let corrupted = root.join("backups").join("corrupted.zip");

        let source = File::open(&archive).expect("open source archive");
        let mut source_zip = ZipArchive::new(source).expect("source zip");
        let target = File::create(&corrupted).expect("create corrupted archive");
        let mut target_zip = ZipWriter::new(target);
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .unix_permissions(0o644);
        for index in 0..source_zip.len() {
            let mut entry = source_zip.by_index(index).expect("source entry");
            let name = entry.name().to_string();
            let mut content = Vec::new();
            entry.read_to_end(&mut content).expect("read entry");
            if name == "projects/probe.txt" {
                content = b"tampered".to_vec();
            }
            target_zip.start_file(name, options).expect("target entry");
            target_zip.write_all(&content).expect("write target entry");
        }
        target_zip.finish().expect("finish corrupted archive");

        let error = verify_backup(&root, &corrupted).expect_err("tampered archive must fail");
        assert!(error.contains("SHA-256") || error.contains("大小校验"));
    }

    #[test]
    fn backup_directory_rejects_managed_content_folders() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path().join("data");
        fs::create_dir_all(root.join("projects")).expect("create projects directory");
        fs::create_dir_all(root.join("personal-files")).expect("create personal-files directory");
        fs::create_dir_all(root.join("competition-files"))
            .expect("create competition-files directory");
        assert!(validate_backup_directory(&root, &root.join("backups")).is_ok());
        assert!(validate_backup_directory(&root, &root.join("projects").join("backups")).is_err());
        assert!(
            validate_backup_directory(&root, &root.join("personal-files").join("backups")).is_err()
        );
        assert!(
            validate_backup_directory(&root, &root.join("competition-files").join("backups"))
                .is_err()
        );
        assert!(validate_backup_directory(&root, Path::new("relative-backups")).is_err());
    }
}
