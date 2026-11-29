use crate::commands::jobs::ApiError;
use crate::state::AppState;

#[tauri::command]
pub async fn detect_claude_binary(
    _state: tauri::State<'_, AppState>,
) -> Result<Option<String>, ApiError> {
    Ok(which::which("claude")
        .ok()
        .map(|p| p.to_string_lossy().into_owned()))
}
#[tauri::command]
pub async fn pick_directory(_app: tauri::AppHandle) -> Result<Option<String>, ApiError> {
    // Dialog plugin invocation — filled in Task 42 (UI side uses dialog plugin directly).
    Ok(None)
}
#[tauri::command]
pub async fn prepare_for_uninstall(state: tauri::State<'_, AppState>) -> Result<u64, ApiError> {
    let entries = state.scheduler.list().map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })?;
    let mut n = 0;
    for e in &entries {
        let _ = state.scheduler.uninstall(&e.job_uuid);
        n += 1;
    }
    Ok(n)
}

#[tauri::command]
pub async fn health_check(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<kronloop_core::health::HealthReport, ApiError> {
    use kronloop_core::health::ProbeResult;
    use tauri::Manager;
    let version = app.package_info().version.to_string();
    let scheduler_app = app.clone();
    let scheduler = async move {
        match tokio::task::spawn_blocking(move || {
            scheduler_app
                .state::<AppState>()
                .scheduler
                .list()
                .map(|entries| entries.len())
        })
        .await
        {
            Ok(Ok(count)) => ProbeResult::Ok(count),
            _ => ProbeResult::Failed("Scheduler list failed".into()),
        }
    };
    Ok(kronloop_core::health::run_probes(&state.repo, &state.dirs, scheduler, &version).await)
}
