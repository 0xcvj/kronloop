use crate::state::AppState;
use relay_core::job::{Job, JobPatch, NewJob};
use serde::Serialize;

#[derive(Debug, Serialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ApiError {
    #[error("validation failed on `{field}`: {message}")]
    Validation { field: String, message: String },
    #[error("{message}")]
    NotFound { message: String },
    #[error("{message}")]
    Conflict { message: String },
    #[error("{message}")]
    Internal { message: String },
}

impl From<relay_core::CoreError> for ApiError {
    fn from(e: relay_core::CoreError) -> Self {
        use relay_core::CoreError as C;
        match e {
            C::Validation { field, message } => ApiError::Validation { field, message },
            C::JobNotFound(n) | C::RunNotFound(n) => ApiError::NotFound { message: n },
            C::DuplicateName(n) => ApiError::Conflict {
                message: format!("name `{n}` already exists"),
            },
            other => ApiError::Internal {
                message: other.to_string(),
            },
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
pub async fn get_prompt(state: tauri::State<'_, AppState>, id: String) -> Result<String, ApiError> {
    // Confirms the job exists (and isn't soft-deleted) before touching the fs.
    let _ = state.repo.get_job(&id).await?;
    let path = state.dirs.prompt_path(&id);
    match std::fs::read_to_string(&path) {
        Ok(body) => Ok(body),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(ApiError::Internal {
            message: format!("read prompt {}: {e}", path.display()),
        }),
    }
}

#[tauri::command]
pub async fn create_job(state: tauri::State<'_, AppState>, new: NewJob) -> Result<Job, ApiError> {
    let job = state.repo.create_job(&state.dirs, new).await?;
    if job.enabled {
        state
            .scheduler
            .install(&job, &state.runner_path)
            .map_err(|e| ApiError::Internal {
                message: e.to_string(),
            })?;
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
            .map_err(|e| ApiError::Internal {
                message: e.to_string(),
            })?;
    }
    Ok(updated)
}

#[tauri::command]
pub async fn delete_job(state: tauri::State<'_, AppState>, id: String) -> Result<(), ApiError> {
    // Best-effort uninstall: a stale or missing OS entry must never block
    // deletion, otherwise the user is stuck with a "ghost" job they can't
    // remove. We log the failure and continue to the DB soft-delete.
    if let Err(e) = state.scheduler.uninstall(&id) {
        tracing::warn!("scheduler uninstall failed for {id}: {e}; continuing with soft-delete");
    }
    state.repo.soft_delete_job(&state.dirs, &id).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_error_not_found_serializes() {
        let e = ApiError::NotFound {
            message: "nope".into(),
        };
        let s = serde_json::to_string(&e).unwrap();
        assert!(s.contains("\"kind\":\"not_found\""));
        assert!(s.contains("\"message\":\"nope\""));
    }

    #[test]
    fn api_error_conflict_serializes() {
        let e = ApiError::Conflict {
            message: "dup".into(),
        };
        let s = serde_json::to_string(&e).unwrap();
        assert!(s.contains("\"kind\":\"conflict\""));
    }

    #[test]
    fn api_error_internal_serializes() {
        let e = ApiError::Internal {
            message: "boom".into(),
        };
        let s = serde_json::to_string(&e).unwrap();
        assert!(s.contains("\"kind\":\"internal\""));
    }

    #[test]
    fn api_error_validation_serializes() {
        let e = ApiError::Validation {
            field: "name".into(),
            message: "bad".into(),
        };
        let s = serde_json::to_string(&e).unwrap();
        assert!(s.contains("\"kind\":\"validation\""));
        assert!(s.contains("\"field\":\"name\""));
    }
}
