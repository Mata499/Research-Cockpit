use crate::services::workspace;
use std::{
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;
use walkdir::WalkDir;

pub const MAX_MANAGED_FOLDER_DEPTH: usize = 32;

pub struct TemporaryBlankFile {
    directory: PathBuf,
    path: PathBuf,
}

impl TemporaryBlankFile {
    pub fn create(file_kind: &str) -> Result<Self, String> {
        let (file_name, content): (&str, &[u8]) = match file_kind {
            "markdown" => ("新建 Markdown 文档.md", b""),
            "text" => ("新建文本文档.txt", b""),
            "csv" => ("新建 CSV 数据.csv", b"\xEF\xBB\xBF"),
            "readme" => ("README.md", b"# README\n"),
            "docx" => (
                "新建 Word 文档.docx",
                include_bytes!("../../templates/blank.docx"),
            ),
            "xlsx" => (
                "新建 Excel 工作簿.xlsx",
                include_bytes!("../../templates/blank.xlsx"),
            ),
            "pptx" => (
                "新建 PowerPoint 演示文稿.pptx",
                include_bytes!("../../templates/blank.pptx"),
            ),
            _ => return Err("不支持的新建文件类型".into()),
        };
        let directory =
            std::env::temp_dir().join(format!("g-research-cockpit-new-file-{}", Uuid::new_v4()));
        fs::create_dir(&directory).map_err(|error| format!("创建临时文件目录失败：{error}"))?;
        let path = directory.join(file_name);
        if let Err(error) = fs::write(&path, content) {
            let _ = fs::remove_dir(&directory);
            return Err(format!("创建临时文件模板失败：{error}"));
        }
        Ok(Self { directory, path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TemporaryBlankFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        let _ = fs::remove_dir(&self.directory);
    }
}

#[derive(Debug, Clone)]
pub struct ImportDirectoryEntry {
    pub relative_path: PathBuf,
    pub name: String,
    pub depth: usize,
}

#[derive(Debug, Clone)]
pub struct ImportFileEntry {
    pub relative_parent: PathBuf,
    pub source_path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct ImportTree {
    pub root_name: String,
    pub directories: Vec<ImportDirectoryEntry>,
    pub files: Vec<ImportFileEntry>,
}

pub fn validate_file(source: &Path) -> Result<String, String> {
    let metadata = fs::symlink_metadata(source).map_err(|error| error.to_string())?;
    if !metadata.is_file() {
        return Err("导入路径不是普通文件".into());
    }
    ensure_not_link_or_reparse(source, &metadata)?;
    let name = source
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| "文件名无效".to_string())?;
    workspace::validate_component(name, "文件名")
}

pub fn numbered_component(base: &str, index: usize) -> Result<String, String> {
    if index == 0 {
        return workspace::validate_component(base, "文件夹名称");
    }
    let suffix = format!(" ({index})");
    let max_units = 96usize.saturating_sub(suffix.encode_utf16().count());
    let mut prefix = String::new();
    let mut units = 0usize;
    for ch in base.chars() {
        let next = ch.len_utf16();
        if units + next > max_units {
            break;
        }
        prefix.push(ch);
        units += next;
    }
    workspace::validate_component(&format!("{prefix}{suffix}"), "文件夹名称")
}

pub fn inspect_directory(
    source: &Path,
    existing_parent_depth: usize,
) -> Result<ImportTree, String> {
    let metadata = fs::symlink_metadata(source).map_err(|error| error.to_string())?;
    if !metadata.is_dir() {
        return Err("导入路径不是文件夹".into());
    }
    ensure_not_link_or_reparse(source, &metadata)?;

    let root_name = source
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| "文件夹名称无效".to_string())?;
    let root_name = workspace::validate_component(root_name, "文件夹名称")?;
    if existing_parent_depth + 1 > MAX_MANAGED_FOLDER_DEPTH {
        return Err(format!(
            "目标目录已达到最大 {} 层，无法继续导入文件夹",
            MAX_MANAGED_FOLDER_DEPTH
        ));
    }

    let mut directories = Vec::new();
    let mut files = Vec::new();
    for entry in WalkDir::new(source).follow_links(false).sort_by_file_name() {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry.depth() == 0 {
            continue;
        }
        let path = entry.path();
        let metadata = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
        ensure_not_link_or_reparse(path, &metadata)?;
        let relative = path
            .strip_prefix(source)
            .map_err(|error| error.to_string())?;
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or_else(|| format!("路径名称无效：{}", path.display()))?;
        let validated_name = workspace::validate_component(name, "导入路径名称")?;

        if metadata.is_dir() {
            let managed_depth = existing_parent_depth + 1 + entry.depth();
            if managed_depth > MAX_MANAGED_FOLDER_DEPTH {
                return Err(format!(
                    "文件夹层级超过 {} 层：{}",
                    MAX_MANAGED_FOLDER_DEPTH,
                    path.display()
                ));
            }
            directories.push(ImportDirectoryEntry {
                relative_path: relative.to_path_buf(),
                name: validated_name,
                depth: entry.depth(),
            });
        } else if metadata.is_file() {
            let parent_depth = existing_parent_depth + entry.depth();
            if parent_depth > MAX_MANAGED_FOLDER_DEPTH {
                return Err(format!(
                    "文件所在目录层级超过 {} 层：{}",
                    MAX_MANAGED_FOLDER_DEPTH,
                    path.display()
                ));
            }
            let relative_parent = relative
                .parent()
                .unwrap_or_else(|| Path::new(""))
                .to_path_buf();
            files.push(ImportFileEntry {
                relative_parent,
                source_path: path.to_path_buf(),
            });
        } else {
            return Err(format!("不支持导入此路径类型：{}", path.display()));
        }
    }

    directories.sort_by(|left, right| {
        left.depth
            .cmp(&right.depth)
            .then_with(|| left.relative_path.cmp(&right.relative_path))
    });
    files.sort_by(|left, right| left.source_path.cmp(&right.source_path));
    Ok(ImportTree {
        root_name,
        directories,
        files,
    })
}

fn ensure_not_link_or_reparse(path: &Path, metadata: &fs::Metadata) -> Result<(), String> {
    if metadata.file_type().is_symlink() || is_reparse_point(metadata) {
        return Err(format!(
            "为保证导入安全，不支持符号链接或重解析点：{}",
            path.display()
        ));
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(target_os = "windows"))]
fn is_reparse_point(_metadata: &fs::Metadata) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspects_nested_directory_tree_without_flattening() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let source = directory.path().join("src");
        fs::create_dir_all(source.join("models").join("utils")).expect("create nested folders");
        fs::write(source.join("main.py"), b"print('ok')").expect("write root file");
        fs::write(source.join("models").join("model.py"), b"model").expect("write nested file");
        fs::write(
            source.join("models").join("utils").join("helper.py"),
            b"helper",
        )
        .expect("write deep file");

        let tree = inspect_directory(&source, 0).expect("inspect directory");
        assert_eq!(tree.root_name, "src");
        assert_eq!(tree.directories.len(), 2);
        assert_eq!(tree.files.len(), 3);
        assert!(tree
            .directories
            .iter()
            .any(|entry| entry.relative_path.as_path() == Path::new("models")));
        let nested = Path::new("models").join("utils");
        assert!(tree
            .directories
            .iter()
            .any(|entry| entry.relative_path.as_path() == nested.as_path()));
        assert!(tree.files.iter().any(|entry| {
            entry.relative_parent.as_path() == nested.as_path()
                && entry.source_path.ends_with("helper.py")
        }));
    }

    #[test]
    fn rejects_directory_when_parent_is_already_at_depth_limit() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let source = directory.path().join("nested");
        fs::create_dir_all(&source).expect("create source directory");
        let error = inspect_directory(&source, MAX_MANAGED_FOLDER_DEPTH)
            .expect_err("depth limit should reject import");
        assert!(error.contains("最大"));
    }

    #[test]
    fn creates_supported_blank_document_templates() {
        let expectations = [
            ("markdown", "新建 Markdown 文档.md", false),
            ("text", "新建文本文档.txt", false),
            ("csv", "新建 CSV 数据.csv", false),
            ("readme", "README.md", false),
            ("docx", "新建 Word 文档.docx", true),
            ("xlsx", "新建 Excel 工作簿.xlsx", true),
            ("pptx", "新建 PowerPoint 演示文稿.pptx", true),
        ];

        for (kind, file_name, zipped) in expectations {
            let template = TemporaryBlankFile::create(kind).expect("supported template");
            assert_eq!(
                template.path().file_name().and_then(|value| value.to_str()),
                Some(file_name)
            );
            let bytes = fs::read(template.path()).expect("read generated template");
            if zipped {
                assert!(
                    bytes.starts_with(b"PK"),
                    "{kind} should be an OOXML package"
                );
                assert!(
                    bytes.len() > 1024,
                    "{kind} template should contain package parts"
                );
            }
        }
    }

    #[test]
    fn rejects_unknown_blank_document_template() {
        let error = TemporaryBlankFile::create("unknown")
            .err()
            .expect("unsupported template should fail");
        assert!(error.contains("不支持"));
    }
}
