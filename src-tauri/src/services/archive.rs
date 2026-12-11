use crate::services::{external_process, workspace};
use encoding_rs::GBK;
use serde::Serialize;
use std::{
    env,
    fs::{self, File},
    io::{self, BufReader, BufWriter, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;
use walkdir::WalkDir;
use zip::ZipArchive;

const MAX_ARCHIVE_ENTRIES: usize = 20_000;
const MAX_ARCHIVE_UNCOMPRESSED_BYTES: u64 = 16 * 1024 * 1024 * 1024;
const MAX_ARCHIVE_ENTRY_BYTES: u64 = 4 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArchiveKind {
    Zip,
    SevenZip,
    Rar,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveExtractReport {
    pub destination_path: String,
    pub file_count: usize,
    pub directory_count: usize,
    pub renamed_conflicts: usize,
}

pub fn extract_archive(
    archive_path: &Path,
    destination_dir: &Path,
) -> Result<ArchiveExtractReport, String> {
    if !archive_path.is_file() {
        return Err("压缩文件不存在".into());
    }
    match archive_kind(archive_path)? {
        ArchiveKind::Zip => extract_zip(archive_path, destination_dir),
        ArchiveKind::SevenZip | ArchiveKind::Rar => {
            extract_with_external_tool(archive_path, destination_dir)
        }
    }
}

fn extract_zip(
    archive_path: &Path,
    destination_dir: &Path,
) -> Result<ArchiveExtractReport, String> {
    use std::io::Read;

    if archive_kind(archive_path)? != ArchiveKind::Zip {
        return Err("该压缩文件不是 ZIP 格式".into());
    }
    ensure_destination_directory(destination_dir)?;

    let file =
        File::open(archive_path).map_err(|error| format!("打开 ZIP 压缩文件失败：{error}"))?;
    let mut archive = ZipArchive::new(BufReader::new(file))
        .map_err(|error| format!("读取 ZIP 压缩文件失败：{error}"))?;
    validate_zip_archive(&mut archive)?;

    let mut file_count = 0usize;
    let mut directory_count = 0usize;
    let mut renamed_conflicts = 0usize;
    let mut extracted_total = 0_u64;

    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|error| format!("读取 ZIP 条目失败：{error}"))?;
        let relative = safe_zip_entry_path(&entry)?;
        if relative.as_os_str().is_empty() {
            continue;
        }
        let target = destination_dir.join(&relative);
        if entry.is_dir() {
            if target.exists() && !target.is_dir() {
                return Err(format!(
                    "解压目标存在同名文件，无法创建目录：{}",
                    target.display()
                ));
            }
            fs::create_dir_all(&target)
                .map_err(|error| format!("创建解压目录失败（{}）：{error}", target.display()))?;
            directory_count += 1;
            continue;
        }

        let parent = target
            .parent()
            .ok_or_else(|| "ZIP 条目缺少有效父目录".to_string())?;
        fs::create_dir_all(parent)
            .map_err(|error| format!("创建解压目录失败（{}）：{error}", parent.display()))?;
        let output_path = unique_file_target(&target)?;
        if output_path != target {
            renamed_conflicts += 1;
        }
        let remaining_total = MAX_ARCHIVE_UNCOMPRESSED_BYTES.saturating_sub(extracted_total);
        let entry_limit = MAX_ARCHIVE_ENTRY_BYTES.min(remaining_total);
        let output = File::create(&output_path)
            .map_err(|error| format!("创建解压文件失败（{}）：{error}", output_path.display()))?;
        let mut writer = BufWriter::new(output);
        let mut bounded = entry.take(entry_limit.saturating_add(1));
        let copied = io::copy(&mut bounded, &mut writer)
            .map_err(|error| format!("写入解压文件失败（{}）：{error}", output_path.display()))?;
        if copied > entry_limit {
            drop(writer);
            let _ = fs::remove_file(&output_path);
            return Err("ZIP 条目实际解压大小超过安全上限".into());
        }
        extracted_total = extracted_total
            .checked_add(copied)
            .ok_or_else(|| "ZIP 解压大小溢出".to_string())?;
        writer
            .flush()
            .map_err(|error| format!("提交解压文件失败（{}）：{error}", output_path.display()))?;
        file_count += 1;
    }

    Ok(ArchiveExtractReport {
        destination_path: destination_dir.to_string_lossy().to_string(),
        file_count,
        directory_count,
        renamed_conflicts,
    })
}

fn archive_kind(path: &Path) -> Result<ArchiveKind, String> {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    if extension.eq_ignore_ascii_case("zip") {
        return Ok(ArchiveKind::Zip);
    }
    if extension.eq_ignore_ascii_case("7z") {
        return Ok(ArchiveKind::SevenZip);
    }
    if extension.eq_ignore_ascii_case("rar") {
        return Ok(ArchiveKind::Rar);
    }
    Err("当前解压支持 ZIP、7Z 和 RAR 压缩文件".into())
}

fn ensure_destination_directory(destination_dir: &Path) -> Result<(), String> {
    if destination_dir.exists() && !destination_dir.is_dir() {
        return Err("解压目标不是文件夹".into());
    }
    fs::create_dir_all(destination_dir).map_err(|error| format!("创建解压目录失败：{error}"))
}

fn extract_with_external_tool(
    archive_path: &Path,
    destination_dir: &Path,
) -> Result<ArchiveExtractReport, String> {
    ensure_destination_directory(destination_dir)?;
    let extractor = find_7zip_program().ok_or_else(|| {
        "解压 7Z/RAR 需要可用的 7-Zip。请安装 7-Zip，应用会自动检测 PATH、Program Files 与 Program Files (x86)。"
            .to_string()
    })?;
    validate_external_archive(&extractor, archive_path)?;

    let staging_parent = destination_dir
        .parent()
        .filter(|path| path.is_dir())
        .unwrap_or(destination_dir);
    let staging = StagingDirectory::create(staging_parent)?;
    let output_argument = format!("-o{}", staging.path().to_string_lossy());
    let mut command = external_process::hidden_command(&extractor);
    command
        .arg("x")
        .arg(output_argument)
        .args([
            "-y",
            "-aoa",
            "-bd",
            "-bso0",
            "-bsp0",
            "-bb0",
            "-sccUTF-8",
            "-p-",
            "--",
        ])
        .arg(archive_path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let output = external_process::output_with_timeout(
        command,
        std::time::Duration::from_secs(180),
        "7-Zip 解压",
    )?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if detail.is_empty() {
            format!("7-Zip 解压失败，退出码：{}", output.status)
        } else {
            format!("7-Zip 解压失败：{detail}")
        });
    }

    validate_staging_tree(staging.path())?;
    merge_staging_tree(staging.path(), destination_dir)
}

fn find_7zip_program() -> Option<PathBuf> {
    let mut candidates = Vec::<PathBuf>::new();
    for key in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(base) = env::var_os(key) {
            candidates.push(PathBuf::from(base).join("7-Zip").join("7z.exe"));
        }
    }
    candidates.push(PathBuf::from("7z.exe"));
    candidates.push(PathBuf::from("7zz.exe"));
    candidates.push(PathBuf::from("7z"));
    candidates.push(PathBuf::from("7zz"));

    candidates.into_iter().find(|candidate| {
        external_process::hidden_command(candidate)
            .arg("i")
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false)
    })
}

struct StagingDirectory {
    path: PathBuf,
}

impl StagingDirectory {
    fn create(parent: &Path) -> Result<Self, String> {
        for _ in 0..8 {
            let path = parent.join(format!(".g-research-extract-{}", Uuid::new_v4().simple()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self { path }),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(format!("创建安全解压暂存目录失败：{error}"));
                }
            }
        }
        Err("无法创建唯一的安全解压暂存目录".into())
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for StagingDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn validate_external_archive(extractor: &Path, archive_path: &Path) -> Result<(), String> {
    let mut command = external_process::hidden_command(extractor);
    command
        .arg("l")
        .args(["-slt", "-ba", "-sccUTF-8", "-p-", "--"])
        .arg(archive_path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let output = external_process::output_with_timeout(
        command,
        std::time::Duration::from_secs(60),
        "7-Zip 压缩包检查",
    )?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if detail.is_empty() {
            "无法读取压缩文件目录".into()
        } else {
            format!("无法读取压缩文件目录：{detail}")
        });
    }

    let listing = String::from_utf8_lossy(&output.stdout);
    let mut entries = 0usize;
    let mut current_size = 0u64;
    let mut total_size = 0u64;
    let mut current_path = None::<String>;

    for line in listing.lines().chain(std::iter::once("")) {
        let line = line.trim_end();
        if line.is_empty() {
            if let Some(path) = current_path.take() {
                validate_external_entry_path(&path)?;
                entries += 1;
                if entries > MAX_ARCHIVE_ENTRIES {
                    return Err(format!(
                        "压缩包条目过多（超过 {MAX_ARCHIVE_ENTRIES}），已停止解压"
                    ));
                }
                if current_size > MAX_ARCHIVE_ENTRY_BYTES {
                    return Err(format!("压缩包中存在过大的单个文件：{path}"));
                }
                total_size = total_size
                    .checked_add(current_size)
                    .ok_or_else(|| "压缩包解压总大小溢出".to_string())?;
                if total_size > MAX_ARCHIVE_UNCOMPRESSED_BYTES {
                    return Err("压缩包解压后的总大小超过安全上限（16 GB）".into());
                }
                current_size = 0;
            }
            continue;
        }
        if let Some(value) = line.strip_prefix("Path = ") {
            current_path = Some(value.to_string());
        } else if let Some(value) = line.strip_prefix("Size = ") {
            current_size = value.trim().parse::<u64>().unwrap_or(0);
        } else if line.starts_with("Symbolic Link = ") || line.starts_with("Hard Link = ") {
            return Err("压缩包中包含链接条目，已拒绝解压".into());
        }
    }
    if entries == 0 {
        return Err("压缩文件中没有可解压条目".into());
    }
    Ok(())
}

fn validate_external_entry_path(value: &str) -> Result<PathBuf, String> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('/')
        || trimmed.starts_with('\\')
        || (trimmed.len() >= 2 && trimmed.as_bytes()[1] == b':')
    {
        return Err(format!("压缩包中包含不安全路径：{value}"));
    }
    let mut safe = PathBuf::new();
    for component in trimmed.split(['/', '\\']) {
        if component.is_empty() || component == "." {
            continue;
        }
        if component == ".." {
            return Err(format!("压缩包中包含不安全路径：{value}"));
        }
        safe.push(workspace::validate_component(component, "压缩包条目名称")?);
    }
    if safe.as_os_str().is_empty() {
        return Err(format!("压缩包中包含无效路径：{value}"));
    }
    Ok(safe)
}

fn validate_staging_tree(root: &Path) -> Result<(), String> {
    let mut entries = 0usize;
    let mut total_size = 0u64;
    for entry in WalkDir::new(root).follow_links(false).min_depth(1) {
        let entry = entry.map_err(|error| format!("检查解压结果失败：{error}"))?;
        entries += 1;
        if entries > MAX_ARCHIVE_ENTRIES {
            return Err(format!(
                "解压结果条目过多（超过 {MAX_ARCHIVE_ENTRIES}），已停止导入"
            ));
        }
        let metadata = fs::symlink_metadata(entry.path())
            .map_err(|error| format!("检查解压条目失败：{error}"))?;
        if crate::services::storage::is_link_like_metadata(&metadata) {
            return Err(format!("解压结果包含链接条目：{}", entry.path().display()));
        }
        if metadata.is_file() {
            if metadata.len() > MAX_ARCHIVE_ENTRY_BYTES {
                return Err(format!(
                    "解压结果中存在过大的单个文件：{}",
                    entry.path().display()
                ));
            }
            total_size = total_size
                .checked_add(metadata.len())
                .ok_or_else(|| "解压结果总大小溢出".to_string())?;
            if total_size > MAX_ARCHIVE_UNCOMPRESSED_BYTES {
                return Err("解压结果总大小超过安全上限（16 GB）".into());
            }
        }
    }
    Ok(())
}

fn merge_staging_tree(
    staging_root: &Path,
    destination_dir: &Path,
) -> Result<ArchiveExtractReport, String> {
    let mut directories = Vec::<PathBuf>::new();
    let mut files = Vec::<PathBuf>::new();
    for entry in WalkDir::new(staging_root).follow_links(false).min_depth(1) {
        let entry = entry.map_err(|error| format!("读取解压结果失败：{error}"))?;
        let relative = entry
            .path()
            .strip_prefix(staging_root)
            .map_err(|error| format!("解析解压结果路径失败：{error}"))?
            .to_path_buf();
        if entry.file_type().is_dir() {
            directories.push(relative);
        } else if entry.file_type().is_file() {
            files.push(relative);
        }
    }
    directories.sort_by_key(|path| path.components().count());
    files.sort();

    let mut directory_count = 0usize;
    for relative in directories {
        let target = destination_dir.join(relative);
        if target.exists() && !target.is_dir() {
            return Err(format!(
                "解压目标存在同名文件，无法创建目录：{}",
                target.display()
            ));
        }
        fs::create_dir_all(&target)
            .map_err(|error| format!("创建解压目录失败（{}）：{error}", target.display()))?;
        directory_count += 1;
    }

    let mut file_count = 0usize;
    let mut renamed_conflicts = 0usize;
    for relative in files {
        let source = staging_root.join(&relative);
        let target = destination_dir.join(&relative);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("创建解压目录失败（{}）：{error}", parent.display()))?;
        }
        let output_path = unique_file_target(&target)?;
        if output_path != target {
            renamed_conflicts += 1;
        }
        fs::copy(&source, &output_path)
            .map_err(|error| format!("写入解压文件失败（{}）：{error}", output_path.display()))?;
        file_count += 1;
    }

    Ok(ArchiveExtractReport {
        destination_path: destination_dir.to_string_lossy().to_string(),
        file_count,
        directory_count,
        renamed_conflicts,
    })
}

fn validate_zip_archive<R: io::Read + io::Seek>(archive: &mut ZipArchive<R>) -> Result<(), String> {
    if archive.len() > MAX_ARCHIVE_ENTRIES {
        return Err(format!(
            "ZIP 条目过多（{}），为避免异常压缩包已停止解压",
            archive.len()
        ));
    }
    let mut total_uncompressed = 0u64;
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|error| format!("检查 ZIP 条目失败：{error}"))?;
        let _ = safe_zip_entry_path(&entry)?;
        if is_symlink(&entry) {
            return Err(format!("ZIP 中包含符号链接，已拒绝解压：{}", entry.name()));
        }
        if entry.size() > MAX_ARCHIVE_ENTRY_BYTES {
            return Err(format!("ZIP 中存在过大的单个文件：{}", entry.name()));
        }
        total_uncompressed = total_uncompressed
            .checked_add(entry.size())
            .ok_or_else(|| "ZIP 解压总大小溢出".to_string())?;
        if total_uncompressed > MAX_ARCHIVE_UNCOMPRESSED_BYTES {
            return Err("ZIP 解压后的总大小超过安全上限（16 GB）".into());
        }
    }
    Ok(())
}

fn safe_zip_entry_path(entry: &zip::read::ZipFile<'_>) -> Result<PathBuf, String> {
    let decoded_name = decode_zip_entry_name(entry.name_raw(), entry.name());
    validate_external_entry_path(&decoded_name)
}

fn decode_zip_entry_name(raw: &[u8], decoded_name: &str) -> String {
    if raw.is_ascii() {
        return decoded_name.to_string();
    }
    if let Ok(utf8_name) = std::str::from_utf8(raw) {
        return utf8_name.to_string();
    }
    if contains_cjk(decoded_name) && !looks_like_legacy_zip_mojibake(decoded_name) {
        return decoded_name.to_string();
    }
    if let Some(gbk_name) = GBK.decode_without_bom_handling_and_without_replacement(raw) {
        if contains_cjk(&gbk_name)
            && !gbk_name.chars().any(char::is_control)
            && (looks_like_legacy_zip_mojibake(decoded_name) || !contains_cjk(decoded_name))
        {
            return gbk_name.into_owned();
        }
    }
    decoded_name.to_string()
}

fn contains_cjk(value: &str) -> bool {
    value.chars().any(|character| {
        matches!(
            character as u32,
            0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF
        )
    })
}

fn looks_like_legacy_zip_mojibake(value: &str) -> bool {
    let suspicious = value
        .chars()
        .filter(|character| {
            matches!(
                *character as u32,
                0x2500..=0x259F | 0xFFFD | 0x00A0..=0x00BF
            )
        })
        .count();
    suspicious >= 2
}

fn is_symlink(entry: &zip::read::ZipFile<'_>) -> bool {
    entry
        .unix_mode()
        .map(|mode| mode & 0o170000 == 0o120000)
        .unwrap_or(false)
}

fn unique_file_target(target: &Path) -> Result<PathBuf, String> {
    if !target.exists() {
        return Ok(target.to_path_buf());
    }
    let parent = target
        .parent()
        .ok_or_else(|| "解压文件缺少有效父目录".to_string())?;
    let stem = target
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("文件");
    let extension = target.extension().and_then(|value| value.to_str());
    for index in 1..=9_999usize {
        let name = match extension {
            Some(extension) if !extension.is_empty() => format!("{stem} ({index}).{extension}"),
            _ => format!("{stem} ({index})"),
        };
        let candidate = parent.join(name);
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(format!("无法为同名文件生成安全名称：{}", target.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::tempdir;
    use zip::{write::SimpleFileOptions, ZipWriter};

    fn build_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = File::create(path).expect("create zip");
        let mut writer = ZipWriter::new(file);
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, content) in entries {
            writer.start_file(*name, options).expect("start file");
            writer.write_all(content).expect("write entry");
        }
        writer.finish().expect("finish zip");
    }

    #[test]
    fn extracts_zip_without_overwriting_existing_files() {
        let temp = tempdir().expect("tempdir");
        let archive = temp.path().join("demo.zip");
        build_zip(&archive, &[("folder/a.txt", b"new"), ("root.txt", b"root")]);
        let destination = temp.path().join("out");
        fs::create_dir_all(destination.join("folder")).expect("mkdir");
        fs::write(destination.join("folder/a.txt"), b"old").expect("old file");

        let report = extract_archive(&archive, &destination).expect("extract");
        assert_eq!(report.file_count, 2);
        assert_eq!(report.renamed_conflicts, 1);
        assert_eq!(fs::read(destination.join("folder/a.txt")).unwrap(), b"old");
        assert_eq!(
            fs::read(destination.join("folder/a (1).txt")).unwrap(),
            b"new"
        );
        assert_eq!(fs::read(destination.join("root.txt")).unwrap(), b"root");
    }

    #[test]
    fn rejects_invalid_windows_path_components() {
        let temp = tempdir().expect("tempdir");
        let archive = temp.path().join("unsafe.zip");
        build_zip(&archive, &[("bad:name.txt", b"bad")]);
        let destination = temp.path().join("out");
        let error = extract_archive(&archive, &destination).expect_err("invalid name should fail");
        assert!(error.contains("ZIP 条目名称") || error.contains("不允许"));
        assert!(!destination.join("bad:name.txt").exists());
    }

    #[test]
    fn accepts_common_archive_extensions_and_rejects_unknown_formats() {
        assert_eq!(
            archive_kind(Path::new("demo.zip")).unwrap(),
            ArchiveKind::Zip
        );
        assert_eq!(
            archive_kind(Path::new("demo.7z")).unwrap(),
            ArchiveKind::SevenZip
        );
        assert_eq!(
            archive_kind(Path::new("demo.RAR")).unwrap(),
            ArchiveKind::Rar
        );
        assert!(archive_kind(Path::new("demo.gz")).is_err());
    }

    #[test]
    fn decodes_legacy_gbk_zip_entry_names_without_mojibake() {
        let original = "河北-苏林 10.19/测试结果.txt";
        let (raw, _, had_errors) = GBK.encode(original);
        assert!(!had_errors);

        let decoded = decode_zip_entry_name(raw.as_ref(), "║╙▒▒-╦╒┴╓ 10.19/▓Γ╩╘╜ß╣√.txt");
        assert_eq!(decoded, original);
    }

    #[test]
    fn keeps_utf8_zip_entry_names_unchanged() {
        let original = "河北-苏林 10.19/测试结果.txt";
        let decoded = decode_zip_entry_name(original.as_bytes(), original);
        assert_eq!(decoded, original);
    }

    #[test]
    fn rejects_external_archive_parent_traversal_paths() {
        let error = validate_external_entry_path("../escape.txt").expect_err("unsafe path");
        assert!(error.contains("不安全路径"));
        assert!(validate_external_entry_path("folder/file.txt").is_ok());
    }
}
