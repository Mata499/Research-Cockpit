use crate::state::AppState;
use tauri::State;

#[tauri::command]
pub fn long_task_cancel(state: State<'_, AppState>, task_id: String) -> Result<bool, String> {
    if task_id.trim().is_empty() {
        return Err("任务编号不能为空".into());
    }
    Ok(state.task_coordinator().cancel(&task_id))
}
