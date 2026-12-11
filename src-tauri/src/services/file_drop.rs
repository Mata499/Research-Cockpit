use serde::Serialize;
use tauri::{DragDropEvent, Emitter, Runtime, Webview, WebviewEvent};

pub const FRONTEND_EVENT: &str = "app-file-drop";

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeFileDropPayload {
    pub phase: &'static str,
    pub paths: Vec<String>,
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

fn stringify_paths(paths: &[std::path::PathBuf]) -> Vec<String> {
    paths
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect()
}
