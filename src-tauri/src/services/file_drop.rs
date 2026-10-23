use crate::services::external_process;
use serde::Serialize;
use tauri::{DragDropEvent, Emitter, Runtime, Webview, WebviewEvent};

pub const FRONTEND_EVENT: &str = "app-file-drop";

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeFileDropPayload {
    pub phase: &'static str,
    pub paths: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DragDropDiagnostics {
    pub platform: &'static str,
    pub native_handler_enabled: bool,
    pub process_elevated: Option<bool>,
    pub warning: Option<String>,
}

pub fn handle_webview_event<R: Runtime>(webview: &Webview<R>, event: &WebviewEvent) {
    if webview.label() != "main" {
        return;
    }

    let payload = match event {
        WebviewEvent::DragDrop(event) => match event {
            DragDropEvent::Enter { paths, .. } => Some(NativeFileDropPayload {
                phase: "enter",
                paths: stringify_paths(paths),
            }),
            DragDropEvent::Over { .. } => Some(NativeFileDropPayload {
                phase: "over",
                paths: Vec::new(),
            }),
            DragDropEvent::Drop { paths, .. } => Some(NativeFileDropPayload {
                phase: "drop",
                paths: stringify_paths(paths),
            }),
            DragDropEvent::Leave => Some(NativeFileDropPayload {
                phase: "leave",
                paths: Vec::new(),
            }),
            _ => None,
        },
        _ => None,
    };

    if let Some(payload) = payload {
        if let Err(error) = webview.emit(FRONTEND_EVENT, payload) {
            eprintln!("failed to forward native file drop event: {error}");
        }
    }
}

pub fn diagnostics() -> DragDropDiagnostics {
    let process_elevated = process_is_elevated();
    let warning = match process_elevated {
        Some(true) => Some(
            "当前应用以管理员权限运行。Windows 可能阻止从普通权限的资源管理器向高权限窗口拖入文件；请关闭应用和终端，并以普通用户方式重新运行 npm run tauri:dev。"
                .to_string(),
        ),
        _ => None,
    };

    DragDropDiagnostics {
        platform: std::env::consts::OS,
        native_handler_enabled: true,
        process_elevated,
        warning,
    }
}

fn stringify_paths(paths: &[std::path::PathBuf]) -> Vec<String> {
    paths
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect()
}

#[cfg(target_os = "windows")]
fn process_is_elevated() -> Option<bool> {
    let output = external_process::hidden_command("whoami")
        .args(["/groups", "/fo", "csv", "/nh"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Some(contains_high_integrity_sid(&stdout))
}

#[cfg(not(target_os = "windows"))]
fn process_is_elevated() -> Option<bool> {
    None
}

fn contains_high_integrity_sid(value: &str) -> bool {
    value.contains("S-1-16-12288") || value.contains("S-1-16-16384")
}

#[cfg(test)]
mod tests {
    use super::contains_high_integrity_sid;

    #[test]
    fn detects_windows_high_integrity_sids() {
        assert!(contains_high_integrity_sid("group,S-1-16-12288,enabled"));
        assert!(contains_high_integrity_sid("group,S-1-16-16384,enabled"));
        assert!(!contains_high_integrity_sid("group,S-1-16-8192,enabled"));
    }
}
