use crate::state::AppState;
use kronloop_core::audit::{AuditContext, AuditEvent, AuditSink};
use kronloop_core::db::Repo;
use kronloop_core::job::{Job, JobPatch, NewJob};
use kronloop_core::secrets;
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

/// `job` as the UI sees it: secret-named env values masked
/// (`kronloop_core::secrets::ENV_MASK`), like `kronloopctl job get`.
pub(crate) async fn shown(repo: &Repo, job: Job) -> Result<Job, ApiError> {
    Ok(secrets::masked_job(repo, &job).await?)
}

/// Every job the UI lists, masked.
pub(crate) async fn list_shown(repo: &Repo) -> Result<Vec<Job>, ApiError> {
    let mut out = Vec::new();
    for job in repo.list_jobs(false).await? {
        out.push(shown(repo, job).await?);
    }
    Ok(out)
}

#[tauri::command]
pub async fn list_jobs(state: tauri::State<'_, AppState>) -> Result<Vec<Job>, ApiError> {
    list_shown(&state.repo).await
}

#[tauri::command]
pub async fn get_job(state: tauri::State<'_, AppState>, id: String) -> Result<Job, ApiError> {
    let job = state.repo.get_job(&id).await?;
    shown(&state.repo, job).await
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
pub async fn create_job(
    state: tauri::State<'_, AppState>,
    mut new: NewJob,
) -> Result<Job, ApiError> {
    // A new job has no stored env, so a masked value can't be kept.
    if let Some(env) = new.env.as_mut() {
        secrets::unmask_env(env, None)?;
    }
    let installer = crate::state::SchedulerInstaller(state.scheduler.as_ref());
    let job = kronloop_core::job_install::create_job_with_schedule(
        &state.repo,
        &state.dirs,
        new,
        &installer,
        &state.runner_path,
    )
    .await?;
    shown(&state.repo, job).await
}

#[tauri::command]
pub async fn update_job(
    state: tauri::State<'_, AppState>,
    id: String,
    patch: JobPatch,
) -> Result<Job, ApiError> {
    let (before, updated) = save_patch(&state.repo, &state.dirs, &id, patch).await?;
    let old_keys = before.secret_keys.clone();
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
    shown(&state.repo, updated).await
}

/// Writes `patch` to job `id` and returns the job before and after (real
/// values, never masked). An env value the UI sends back masked keeps the
/// stored value; a masked value for a key with no stored value is refused.
pub(crate) async fn save_patch(
    repo: &Repo,
    dirs: &kronloop_core::paths::Dirs,
    id: &str,
    mut patch: JobPatch,
) -> Result<(Job, Job), ApiError> {
    let before = repo.get_job(id).await?;
    if let Some(Some(env)) = patch.env.as_mut() {
        secrets::unmask_env(env, before.env.as_ref())?;
    }
    let updated = repo.update_job(dirs, id, patch).await?;
    Ok((before, updated))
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

    /// A job whose env holds a secret-named value (`TOKEN`, in `secret_keys`)
    /// and a plain one, in a throwaway data dir and in-memory database.
    async fn job_with_secret_env() -> (
        std::path::PathBuf,
        kronloop_core::paths::Dirs,
        kronloop_core::db::Repo,
        Job,
    ) {
        let root = std::env::temp_dir().join(format!("kl-tauri-mask-{}", Uuid::new_v4()));
        let data = root.join("data");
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
            "env_mode": null, "name": "m", "cron": "0 * * * *", "prompt_body": "hi",
            "enabled": false, "model": null, "cwd": null, "allowed_tools": null,
            "mcp": null, "env": {"TOKEN": "real-token", "PLAIN": "plain"},
            "timeout_sec": null, "post_run_hook": null, "secret_keys": ["TOKEN"],
        }))
        .unwrap();
        let job = repo.create_job(&dirs, new).await.unwrap();
        (root, dirs, repo, job)
    }

    #[tokio::test]
    async fn returned_job_masks_secret_env_values() {
        let (root, _dirs, repo, job) = job_with_secret_env().await;
        let one = shown(&repo, job.clone()).await.unwrap();
        let env = one.env.unwrap();
        assert_eq!(env["TOKEN"], secrets::ENV_MASK);
        assert_eq!(env["PLAIN"], "plain");
        let all = list_shown(&repo).await.unwrap();
        assert_eq!(all[0].env.as_ref().unwrap()["TOKEN"], secrets::ENV_MASK);
        // The stored row keeps the real value.
        let stored = repo.get_job(&job.id).await.unwrap();
        assert_eq!(stored.env.unwrap()["TOKEN"], "real-token");
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn unchanged_save_of_a_masked_job_keeps_the_stored_value() {
        let (root, dirs, repo, job) = job_with_secret_env().await;
        // What the editor sends back: the env it was shown, one plain edit.
        let mut env = shown(&repo, job.clone()).await.unwrap().env.unwrap();
        env.insert("PLAIN".into(), "edited".into());
        let patch = super::super::kronbots::job_patch(serde_json::json!({ "env": env })).unwrap();
        let (_, updated) = save_patch(&repo, &dirs, &job.id, patch).await.unwrap();
        let stored = updated.env.unwrap();
        assert_eq!(stored["TOKEN"], "real-token");
        assert_eq!(stored["PLAIN"], "edited");
        let again = repo.get_job(&job.id).await.unwrap().env.unwrap();
        assert_eq!(again["TOKEN"], "real-token");
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn masked_value_for_a_new_key_is_refused() {
        let (root, dirs, repo, job) = job_with_secret_env().await;
        let patch = super::super::kronbots::job_patch(serde_json::json!({
            "env": {"TOKEN": secrets::ENV_MASK, "NEW_KEY": secrets::ENV_MASK},
        }))
        .unwrap();
        let err = save_patch(&repo, &dirs, &job.id, patch).await.unwrap_err();
        match err {
            ApiError::Validation { field, message } => {
                assert_eq!(field, "env");
                assert!(message.contains("NEW_KEY"), "{message}");
                assert!(message.contains("Settings → Secrets"), "{message}");
            }
            other => panic!("expected a validation error, got {other:?}"),
        }
        // Nothing was written.
        let stored = repo.get_job(&job.id).await.unwrap().env.unwrap();
        assert_eq!(stored["TOKEN"], "real-token");
        assert!(!stored.contains_key("NEW_KEY"));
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
