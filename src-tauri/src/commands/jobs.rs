use crate::state::AppState;
use relay_core::job::{Job, JobPatch, NewJob};
use serde::Serialize;

#[derive(Debug, Serialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ApiError {
    #[error("validation failed on `{field}`: {message}")]
    Validation { field: String, message: String },
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    Internal(String),
}

impl From<relay_core::CoreError> for ApiError {
    fn from(e: relay_core::CoreError) -> Self {
        use relay_core::CoreError as C;
        match e {
            C::Validation { field, message } => ApiError::Validation { field, message },
            C::JobNotFound(n) | C::RunNotFound(n) => ApiError::NotFound(n),
            C::DuplicateName(n) => ApiError::Conflict(format!("name `{n}` already exists")),
            other => ApiError::Internal(other.to_string()),
        }
    }
}

#[tauri::command]
pub async fn list_jobs(state: tauri::State<'_, AppState>) -> Result<Vec<Job>, ApiError> {
    Ok(state.repo.list_jobs(false).await?)
}

#[tauri::command]
pub async fn get_job(state: tauri::State<'_, AppState>, id: String) -> Result<Job, ApiError> {
    Ok(state.repo.get_job(&id).await?)
}

#[tauri::command]
pub async fn create_job(state: tauri::State<'_, AppState>, new: NewJob) -> Result<Job, ApiError> {
    let job = state.repo.create_job(&state.dirs, new).await?;
    if job.enabled {
        state
            .scheduler
            .install(&job, &state.runner_path)
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    }
    Ok(job)
}

#[tauri::command]
pub async fn update_job(
    state: tauri::State<'_, AppState>,
    id: String,
    patch: JobPatch,
) -> Result<Job, ApiError> {
    let before = state.repo.get_job(&id).await?;
    let updated = state.repo.update_job(&state.dirs, &id, patch).await?;
    let was_enabled = before.enabled;
    let now_enabled = updated.enabled;
    if was_enabled {
        state.scheduler.uninstall(&id).ok();
    }
    if now_enabled {
        state
            .scheduler
            .install(&updated, &state.runner_path)
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    }
    Ok(updated)
}

#[tauri::command]
pub async fn delete_job(state: tauri::State<'_, AppState>, id: String) -> Result<(), ApiError> {
    state
        .scheduler
        .uninstall(&id)
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    state.repo.soft_delete_job(&state.dirs, &id).await?;
    Ok(())
}
