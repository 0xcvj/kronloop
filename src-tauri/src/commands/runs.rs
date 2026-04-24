use crate::state::AppState;
use relay_core::run::{Run, RunFilters, HeatmapDay};
use crate::commands::jobs::ApiError;

#[tauri::command]
pub async fn list_runs(state: tauri::State<'_, AppState>, filters: RunFilters) -> Result<Vec<Run>, ApiError> {
    Ok(state.repo.list_runs(filters).await?)
}
#[tauri::command]
pub async fn run_now(_state: tauri::State<'_, AppState>, _id: String) -> Result<(), ApiError> { Ok(()) }
#[tauri::command]
pub async fn tail_log(_state: tauri::State<'_, AppState>, _run_id: String) -> Result<String, ApiError> { Ok(String::new()) }
#[tauri::command]
pub async fn heatmap(state: tauri::State<'_, AppState>, days: i64) -> Result<Vec<HeatmapDay>, ApiError> {
    Ok(state.repo.heatmap(days).await?)
}
