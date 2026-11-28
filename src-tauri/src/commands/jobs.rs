use crate::state::AppState;
use kronloop_core::audit::{AuditContext, AuditEvent, AuditSink};
use kronloop_core::job::{Job, JobPatch, NewJob};
use serde::Serialize;
use uuid::Uuid;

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

/// Emits an `allow_list_change` audit event when `old` and `new` differ.
/// Extracted as a free function so the unit tests in `mod tests` can exercise
/// the same code path without spinning up a full `AppState`.
fn emit_allow_list_change_if_changed(
    sink: &dyn AuditSink,
    session_id: Uuid,
    job_id: &str,
    old: &[String],
    new: &[String],
) {
    if old == new {
        return;
    }
    let event = AuditEvent {
        ts: chrono::Utc::now(),
        action: "allow_list_change".into(),
        key_name: None,
        principal: "local".into(),
        context: AuditContext::UiEdit { session_id },
        detail: Some(serde_json::json!({
            "job_id": job_id,
            "old": old,
            "new": new,
        })),
        success: true,
        error: None,
    };
    if let Err(e) = sink.record(event) {
        tracing::warn!(error = %e, "allow_list_change audit emit failed");
    }
}

impl From<kronloop_core::CoreError> for ApiError {
    fn from(e: kronloop_core::CoreError) -> Self {
        use kronloop_core::CoreError as C;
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
    let installer = crate::state::SchedulerInstaller(state.scheduler.as_ref());
    let job = kronloop_core::job_install::create_job_with_schedule(
        &state.repo,
        &state.dirs,
        new,
        &installer,
        &state.runner_path,
    )
    .await?;
    Ok(job)
}

#[tauri::command]
pub async fn update_job(
    state: tauri::State<'_, AppState>,
    id: String,
    patch: JobPatch,
) -> Result<Job, ApiError> {
    let before = state.repo.get_job(&id).await?;
    let old_keys = before.secret_keys.clone();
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
    emit_allow_list_change_if_changed(
        &*state.audit_sink,
        state.session_id,
        &updated.id,
        &old_keys,
        &updated.secret_keys,
    );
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
    use kronloop_core::audit::InMemoryAuditSink;
    use std::sync::Arc;
    use uuid::Uuid;

    #[test]
    fn allow_list_change_emits_event_when_keys_differ() {
        let sink = Arc::new(InMemoryAuditSink::new());
        let sid = Uuid::new_v4();
        emit_allow_list_change_if_changed(
            &*sink,
            sid,
            "job-1",
            &["A".to_string()],
            &["A".to_string(), "B".to_string()],
        );
        let events = sink.events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].action, "allow_list_change");
        assert!(events[0].key_name.is_none());
        let detail = events[0].detail.as_ref().unwrap();
        assert_eq!(detail["job_id"], "job-1");
        assert_eq!(detail["old"], serde_json::json!(["A"]));
        assert_eq!(detail["new"], serde_json::json!(["A", "B"]));
    }

    #[test]
    fn allow_list_change_emits_nothing_when_keys_unchanged() {
        let sink = Arc::new(InMemoryAuditSink::new());
        let sid = Uuid::new_v4();
        emit_allow_list_change_if_changed(
            &*sink,
            sid,
            "job-1",
            &["A".to_string()],
            &["A".to_string()],
        );
        assert_eq!(sink.events().len(), 0);
    }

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

    /// `boxed` and `box_folders` go both ways through the IPC shapes: a new
    /// job from the editor's JSON, a patch through `job_patch` (plain serde)
    /// and the job sent back.
    #[cfg(not(windows))]
    #[tokio::test]
    async fn boxed_fields_round_trip_through_create_and_update() {
        let root = std::env::temp_dir().join(format!("kl-tauri-boxed-{}", Uuid::new_v4()));
        let data = root.join("data");
        let folder = root.join("work");
        std::fs::create_dir_all(&folder).unwrap();
        let folder = std::fs::canonicalize(&folder)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        // A boxed job needs a working folder outside the data dir.
        let cwd = root.join("cwd");
        std::fs::create_dir_all(&cwd).unwrap();
        let cwd = std::fs::canonicalize(&cwd)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let dirs = kronloop_core::paths::Dirs {
            prompts: data.join("prompts"),
            logs: data.join("logs"),
            runs: data.join("runs"),
            backups: data.join("backups"),
            kronbots: data.join("kronbots"),
            data: data.clone(),
        };
        dirs.ensure().unwrap();
        let repo = kronloop_core::db::Repo::open_in_memory().await.unwrap();

        let new: NewJob = serde_json::from_value(serde_json::json!({
            "env_mode": null, "name": "b", "cron": "0 * * * *", "prompt_body": "hi",
            "enabled": false, "model": null, "cwd": cwd, "allowed_tools": null,
            "mcp": null, "env": null, "timeout_sec": null, "post_run_hook": null,
            "ask_first": true, "boxed": true, "box_folders": [folder],
        }))
        .unwrap();
        let job = repo.create_job(&dirs, new).await.unwrap();
        let sent = serde_json::to_value(&job).unwrap();
        {
            assert_eq!(sent["boxed"], true);
            assert_eq!(sent["box_folders"], serde_json::json!([folder]));

            // Full access: boxed off, folders kept unless sent.
            let patch =
                super::super::kronbots::job_patch(serde_json::json!({"boxed": false})).unwrap();
            assert_eq!(
                (patch.boxed, patch.box_folders.clone()),
                (Some(false), None)
            );
            let job = repo.update_job(&dirs, &job.id, patch).await.unwrap();
            let sent = serde_json::to_value(&job).unwrap();
            assert_eq!(sent["boxed"], false);
            assert_eq!(sent["box_folders"], serde_json::json!([folder]));

            // Boxed again with the list cleared.
            let patch = super::super::kronbots::job_patch(
                serde_json::json!({"boxed": true, "box_folders": []}),
            )
            .unwrap();
            let job = repo.update_job(&dirs, &job.id, patch).await.unwrap();
            let sent = serde_json::to_value(&job).unwrap();
            assert_eq!(sent["boxed"], true);
            assert_eq!(sent["box_folders"], serde_json::json!([]));
        }
        std::fs::remove_dir_all(&root).ok();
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
