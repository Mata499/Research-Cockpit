use crate::services::storage;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BootstrapConfig {
    pub configured: bool,
    pub data_root: PathBuf,
}

impl BootstrapConfig {
    pub fn load(path: &Path, default_root: PathBuf) -> Result<Self, String> {
        if !path.exists() {
            let backup = path.with_file_name(format!(
                "{}.backup",
                path.file_name()
                    .and_then(|value| value.to_str())
                    .unwrap_or("bootstrap.json")
            ));
            if !backup.exists() {
                return Ok(Self {
                    configured: false,
                    data_root: default_root,
                });
            }
        }
        storage::read_json(path)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        storage::atomic_write_json(path, self)
    }
}

pub fn recommended_data_root() -> PathBuf {
    dirs::document_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("G-Research-Workspace-Data")
}
