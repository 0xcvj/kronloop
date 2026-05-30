use crate::commands::jobs::ApiError;
use crate::state::AppState;
use kronloop_scheduler::InstalledEntry;

#[tauri::command]
pub async fn install_job(state: tauri::State<'_, AppState>, id: String) -> Result<(), ApiError> {
    let job = state.repo.get_job(&id).await?;
    state
        .scheduler
        .install(&job, &state.runner_path)
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })
}
#[tauri::command]
pub async fn uninstall_job(state: tauri::State<'_, AppState>, id: String) -> Result<(), ApiError> {
    state
        .scheduler
        .uninstall(&id)
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })
}
#[tauri::command]
pub async fn list_installed(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<InstalledEntry>, ApiError> {
    state.scheduler.list().map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })
}
#[tauri::command]
pub async fn repair_entries(state: tauri::State<'_, AppState>) -> Result<u64, ApiError> {
    reconcile_all(state.inner()).await
}

/// Install systemd units (or platform equivalent) for every enabled job.
/// Used by both the Settings → Repair button and the startup self-heal in `lib.rs`.
pub async fn reconcile_all(state: &AppState) -> Result<u64, ApiError> {
    let jobs = state.repo.list_jobs(false).await?;
    let mut n = 0;
    for j in jobs.iter().filter(|j| j.enabled) {
        state
            .scheduler
            .install(j, &state.runner_path)
            .map_err(|e| ApiError::Internal {
                message: e.to_string(),
            })?;
        n += 1;
    }
    Ok(n)
}
