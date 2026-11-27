use crate::commands::jobs::ApiError;
use crate::state::AppState;
use kronloop_core::run::{HeatmapDay, Run, RunFilters};
use tauri::Emitter;

#[tauri::command]
pub async fn list_runs(
    state: tauri::State<'_, AppState>,
    filters: RunFilters,
) -> Result<Vec<Run>, ApiError> {
    Ok(state.repo.list_runs(filters).await?)
}

#[tauri::command]
pub async fn run_now(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<(), ApiError> {
    let job = state.repo.get_job(&id).await?;
    let args = vec![job.name.clone()];
    spawn_manual_run(app, &state, job, args);
    Ok(())
}

/// Starts the runner for `job` as a manual run with `args`, in the
/// background, and emits `run_started` / `run_finished`. Shared by
/// `run_now` and `ask_run_again`.
pub(crate) fn spawn_manual_run(
    app: tauri::AppHandle,
    state: &AppState,
    job: kronloop_core::job::Job,
    args: Vec<String>,
) {
    let runner = state.runner_path.clone();
    let data_dir = state.dirs.data.clone();
    // The runner owns the run row; after it exits we read back the disposition so
    // a deferral (process exit 0, but a `deferred_*` row) is not shown as success.
    let repo = state.repo.clone();
    let _ = app.emit("run_started", serde_json::json!({ "job_id": job.id }));
    tokio::spawn(async move {
        let mut cmd = tokio::process::Command::new(&runner);
        cmd.args(&args)
            .env("KRONLOOP_RUN_TRIGGER", "manual")
            .env("KRONLOOP_DATA_DIR", &data_dir);
        let status = cmd.status().await;
        let disposition = repo
            .list_runs(RunFilters {
                job_id: Some(job.id.clone()),
                limit: 1,
                ..RunFilters::default()
            })
            .await
            .ok()
            .and_then(|runs| runs.into_iter().next())
            .map(|run| run.disposition);
        let _ = app.emit(
            "run_finished",
            serde_json::json!({
                "job_id": job.id,
                "exit_code": status.ok().and_then(|s| s.code()),
                "disposition": disposition,
            }),
        );
    });
}

#[tauri::command]
pub async fn tail_log(
    state: tauri::State<'_, AppState>,
    run_id: String,
) -> Result<String, ApiError> {
    let run = state.repo.get_run(&run_id).await?;
    match tokio::fs::read_to_string(&run.log_path).await {
        Ok(s) => Ok(s),
        Err(_) => Ok(String::new()),
    }
}

#[tauri::command]
pub async fn heatmap(
    state: tauri::State<'_, AppState>,
    days: i64,
) -> Result<Vec<HeatmapDay>, ApiError> {
    Ok(state.repo.heatmap(days).await?)
}
