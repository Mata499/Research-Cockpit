use serde::{de::DeserializeOwned, Serialize};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};
use uuid::Uuid;
use walkdir::WalkDir;

pub fn ensure_safe_relative(path: &Path) -> Result<(), String> {
    if path.as_os_str().is_empty() || path.is_absolute() {
        return Err("路径必须是数据目录内的相对路径".into());
    }
    for component in path.components() {
        if !matches!(component, Component::Normal(_)) {
            return Err("路径包含不安全的目录片段".into());
        }
    }
    Ok(())
}

pub fn resolve_relative(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let relative_path = Path::new(relative);
    ensure_safe_relative(relative_path)?;
    Ok(root.join(relative_path))
}

pub fn relative_string(root: &Path, path: &Path) -> Result<String, String> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| "路径不在当前数据目录内".to_string())?;
    ensure_safe_relative(relative)?;
    Ok(relative.to_string_lossy().replace('\\', "/"))
}

pub fn copy_file_synced(source: &Path, target: &Path) -> Result<u64, String> {
    if !source.is_file() {
        return Err(format!("源文件不存在：{}", source.display()));
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let mut input = File::open(source).map_err(|error| error.to_string())?;
    let mut output = File::create(target).map_err(|error| error.to_string())?;
    let copied = std::io::copy(&mut input, &mut output).map_err(|error| error.to_string())?;
    output.flush().map_err(|error| error.to_string())?;
    output.sync_all().map_err(|error| error.to_string())?;
    Ok(copied)
}

pub fn copy_file_atomic(source: &Path, target: &Path) -> Result<u64, String> {
    if !source.is_file() {
        return Err(format!("源文件不存在：{}", source.display()));
    }
    if target.exists() {
        return Err(format!("目标文件已存在：{}", target.display()));
    }
    let parent = target
        .parent()
        .ok_or_else(|| "目标文件缺少父目录".to_string())?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let name = target
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("file");
    let temporary = parent.join(format!(".{name}.copying-{}", Uuid::new_v4()));
    let copied = match copy_file_synced(source, &temporary) {
        Ok(copied) => copied,
        Err(error) => {
            let _ = remove_path(&temporary);
            return Err(error);
        }
    };
    let source_size = match fs::metadata(source) {
        Ok(metadata) => metadata.len(),
        Err(error) => {
            let _ = remove_path(&temporary);
            return Err(error.to_string());
        }
    };
    if copied != source_size {
        let _ = remove_path(&temporary);
        return Err(format!(
            "文件复制大小校验失败：源文件 {source_size} 字节，临时文件 {copied} 字节"
        ));
    }
    if let Err(error) = fs::rename(&temporary, target) {
        let _ = remove_path(&temporary);
        return Err(format!("提交临时文件失败：{error}"));
    }
    Ok(copied)
}

/// 判断路径是否为符号链接、目录联接或其他重解析点。
///
/// Windows 上 `mklink /J` 不需要管理员权限，而 `FileType::is_symlink()` 对目录联接
/// 返回 false、`is_dir()` 返回 true：只判断符号链接的话，联接会被当成普通目录递归
/// 进去，把数据目录之外的内容整个复制进备份/迁移目标。
#[cfg(windows)]
fn is_link_like(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

    fs::symlink_metadata(path)
        .map(|metadata| {
            metadata.file_type().is_symlink()
                || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        })
        .unwrap_or(false)
}

#[cfg(not(windows))]
fn is_link_like(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|metadata| metadata.file_type().is_symlink())
        .unwrap_or(false)
}

pub fn copy_tree(source: &Path, target: &Path) -> Result<(), String> {
    if !source.exists() {
        return Ok(());
    }
    if !source.is_dir() {
        return Err(format!("源目录无效：{}", source.display()));
    }
    fs::create_dir_all(target).map_err(|error| error.to_string())?;
    // filter_entry 在"决定是否进入子目录"之前生效，因此重解析点不仅会被拒绝，
    // 也不会被遍历进去。
    let walker = WalkDir::new(source)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| entry.depth() == 0 || !is_link_like(entry.path()));
    for entry in walker {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry.depth() == 0 {
            continue;
        }
        if is_link_like(entry.path()) {
            return Err(format!(
                "不允许复制符号链接、目录联接或其他重解析点：{}",
                entry.path().display()
            ));
        }
        let relative = entry
            .path()
            .strip_prefix(source)
            .map_err(|error| error.to_string())?;
        let destination = target.join(relative);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&destination).map_err(|error| error.to_string())?;
        } else if entry.file_type().is_file() {
            copy_file_synced(entry.path(), &destination)?;
        }
    }
    Ok(())
}

#[derive(Debug)]
pub struct AtomicMoveResult {
    pub source_retained: bool,
}

pub fn move_path_atomic(source: &Path, target: &Path) -> Result<AtomicMoveResult, String> {
    if !source.exists() {
        return Err(format!("源路径不存在：{}", source.display()));
    }
    if target.exists() {
        return Err(format!("目标路径已存在：{}", target.display()));
    }
    let parent = target
        .parent()
        .ok_or_else(|| "目标路径缺少父目录".to_string())?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    if fs::rename(source, target).is_ok() {
        return Ok(AtomicMoveResult {
            source_retained: false,
        });
    }

    let file_name = target
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("item");
    let temporary = parent.join(format!(".{file_name}.moving-{}", Uuid::new_v4()));
    let copy_result = if source.is_dir() {
        copy_tree(source, &temporary)
    } else if source.is_file() {
        copy_file_synced(source, &temporary).and_then(|copied| {
            let source_size = fs::metadata(source)
                .map_err(|error| error.to_string())?
                .len();
            if copied != source_size {
                return Err(format!(
                    "文件复制大小校验失败：源文件 {source_size} 字节，临时文件 {copied} 字节"
                ));
            }
            Ok(())
        })
    } else {
        Err(format!("不支持移动此路径类型：{}", source.display()))
    };
    if let Err(error) = copy_result {
        let _ = remove_path(&temporary);
        return Err(error);
    }
    if let Err(error) = fs::rename(&temporary, target) {
        let _ = remove_path(&temporary);
        return Err(format!("提交临时目标失败：{error}"));
    }

    let cleanup = if source.is_dir() {
        fs::remove_dir_all(source)
    } else {
        fs::remove_file(source)
    };
    match cleanup {
        Ok(()) => Ok(AtomicMoveResult {
            source_retained: false,
        }),
        Err(_) => Ok(AtomicMoveResult {
            source_retained: true,
        }),
    }
}

pub fn move_path(source: &Path, target: &Path) -> Result<(), String> {
    if !source.exists() {
        return Ok(());
    }
    if target.exists() {
        return Err(format!("目标路径已存在：{}", target.display()));
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    match fs::rename(source, target) {
        Ok(()) => Ok(()),
        Err(rename_error) => {
            if source.is_dir() {
                copy_tree(source, target)?;
                fs::remove_dir_all(source).map_err(|error| {
                    format!("目录复制完成但清理源目录失败：{error}；原始移动错误：{rename_error}")
                })?;
            } else {
                copy_file_synced(source, target)?;
                fs::remove_file(source).map_err(|error| {
                    format!("文件复制完成但清理源文件失败：{error}；原始移动错误：{rename_error}")
                })?;
            }
            Ok(())
        }
    }
}

pub fn remove_path(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    if path.is_dir() {
        fs::remove_dir_all(path).map_err(|error| error.to_string())
    } else {
        fs::remove_file(path).map_err(|error| error.to_string())
    }
}

pub fn ensure_empty_directory(path: &Path) -> Result<(), String> {
    if path.exists() {
        if !path.is_dir() {
            return Err("所选数据目录不是文件夹".into());
        }
        let mut entries = fs::read_dir(path).map_err(|error| error.to_string())?;
        if entries.next().is_some() {
            return Err("新的数据目录必须为空，请选择一个空文件夹".into());
        }
    } else {
        fs::create_dir_all(path).map_err(|error| error.to_string())?;
    }
    Ok(())
}

pub fn atomic_write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    recover_atomic_file(path)?;
    let temporary = sibling_with_suffix(path, &format!("tmp-{}", Uuid::new_v4()))?;
    let backup = sibling_with_suffix(path, "backup")?;
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?;
    {
        let mut file = File::create(&temporary).map_err(|error| error.to_string())?;
        file.write_all(&bytes).map_err(|error| error.to_string())?;
        file.flush().map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
    }
    if backup.exists() {
        remove_path(&backup)?;
    }
    if path.exists() {
        fs::rename(path, &backup).map_err(|error| {
            let _ = remove_path(&temporary);
            error.to_string()
        })?;
    }
    if let Err(error) = fs::rename(&temporary, path) {
        if backup.exists() {
            let _ = fs::rename(&backup, path);
        }
        let _ = remove_path(&temporary);
        return Err(error.to_string());
    }
    let _ = remove_path(&backup);
    Ok(())
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    recover_atomic_file(path)?;
    let mut file = File::open(path).map_err(|error| error.to_string())?;
    let mut content = String::new();
    file.read_to_string(&mut content)
        .map_err(|error| error.to_string())?;
    serde_json::from_str(&content).map_err(|error| error.to_string())
}

fn recover_atomic_file(path: &Path) -> Result<(), String> {
    let backup = sibling_with_suffix(path, "backup")?;
    if path.exists() {
        if backup.exists() {
            remove_path(&backup)?;
        }
        return Ok(());
    }
    if backup.exists() {
        fs::rename(&backup, path).map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn sibling_with_suffix(path: &Path, suffix: &str) -> Result<PathBuf, String> {
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| "目标文件名无效".to_string())?;
    Ok(path.with_file_name(format!("{name}.{suffix}")))
}

pub fn is_same_or_nested(parent: &Path, candidate: &Path) -> bool {
    let (parent, candidate) = match (parent.canonicalize(), candidate.canonicalize()) {
        (Ok(parent), Ok(candidate)) => (parent, candidate),
        _ => (lexical_normalize(parent), lexical_normalize(candidate)),
    };

    #[cfg(windows)]
    {
        let parent_key = windows_path_key(&parent);
        let candidate_key = windows_path_key(&candidate);
        candidate_key == parent_key
            || candidate_key
                .strip_prefix(&parent_key)
                .is_some_and(|suffix| suffix.starts_with('\\'))
    }

    #[cfg(not(windows))]
    {
        candidate == parent || candidate.starts_with(parent)
    }
}

#[cfg(windows)]
fn windows_path_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                normalized.push(component.as_os_str());
            }
        }
    }
    normalized
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_relative_paths() {
        assert!(ensure_safe_relative(Path::new("projects/demo/file.txt")).is_ok());
        assert!(ensure_safe_relative(Path::new("../outside.txt")).is_err());
        assert!(ensure_safe_relative(Path::new("/absolute.txt")).is_err());
    }

    #[test]
    fn nested_path_check_normalizes_parent_segments() {
        let root = Path::new("/data/root");
        assert!(is_same_or_nested(
            root,
            Path::new("/data/root/child/../backup")
        ));
        assert!(!is_same_or_nested(root, Path::new("/data/other")));
    }

    #[test]
    fn copies_and_moves_files_without_losing_content() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let source = directory.path().join("source.txt");
        let copied = directory.path().join("nested").join("copied.txt");
        let moved = directory.path().join("moved.txt");
        fs::write(&source, b"research-data").expect("write source");
        copy_file_synced(&source, &copied).expect("copy file");
        move_path(&copied, &moved).expect("move file");
        assert_eq!(fs::read(&moved).expect("read moved"), b"research-data");
        assert!(!copied.exists());
    }

    #[test]
    fn atomic_move_commits_file_without_partial_target() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let source = directory.path().join("source.txt");
        let target = directory.path().join("nested").join("target.txt");
        fs::write(&source, b"stable-data").expect("write source");
        let outcome = move_path_atomic(&source, &target).expect("atomic move");
        assert!(!outcome.source_retained);
        assert!(!source.exists());
        assert_eq!(fs::read(&target).expect("read target"), b"stable-data");
    }

    #[test]
    fn atomic_copy_commits_file_without_leaving_temporary_content() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let source = directory.path().join("source.txt");
        let target = directory.path().join("nested").join("target.txt");
        fs::write(&source, b"stable-copy").expect("write source");
        let copied = copy_file_atomic(&source, &target).expect("atomic copy");
        assert_eq!(copied, 11);
        assert_eq!(fs::read(&target).expect("read target"), b"stable-copy");
        let entries = fs::read_dir(target.parent().expect("target parent"))
            .expect("read target directory")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect target directory");
        assert_eq!(entries.len(), 1);
    }

    #[test]
    fn recovers_atomic_json_from_backup_file() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let target = directory.path().join("state.json");
        let backup = directory.path().join("state.json.backup");
        fs::write(&backup, br#"{"value":42}"#).expect("write backup");
        let value: serde_json::Value = read_json(&target).expect("recover json");
        assert_eq!(value["value"], 42);
        assert!(target.exists());
        assert!(!backup.exists());
    }
}
