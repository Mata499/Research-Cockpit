use crate::{services::workspace_file_sync, state::AppState};
use tauri::State;

#[tauri::command]
pub async fn personal_workspace_sync(state: State<'_, AppState>) -> Result<i64, String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = state.operation_guard();
        let (root, pool) = state.workspace_snapshot();
        workspace_file_sync::sync_personal_workspace(&root, &pool)
            .map(workspace_file_sync::WorkspaceSyncReport::total_changes)
    })
    .await
    .map_err(|error| format!("个人文件外部变更扫描后台任务异常：{error}"))?
}

#[tauri::command]
pub async fn competition_workspace_sync(
    state: State<'_, AppState>,
    competition_id: String,
) -> Result<i64, String> {
    let state = (*state).clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = state.operation_guard();
        let (root, pool) = state.workspace_snapshot();
        workspace_file_sync::sync_competition_workspace(&root, &pool, &competition_id)
            .map(workspace_file_sync::WorkspaceSyncReport::total_changes)
    })
    .await
    .map_err(|error| format!("竞赛文件外部变更扫描后台任务异常：{error}"))?
}
