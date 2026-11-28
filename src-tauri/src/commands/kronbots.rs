use super::jobs::ApiError;
use crate::state::AppState;
use kronloop_core::{
    audit::{kronbot_events, AuditContext},
    kronbot::{Kronbot, KronbotPatch, NewKronbot},
    CoreError,
};
use tauri::Emitter;

fn api_error(error: CoreError) -> ApiError {
    match error {
        CoreError::Db(sqlx::Error::RowNotFound) => ApiError::NotFound {
            message: "Kronbot not found".into(),
        },
        other => other.into(),
    }
}

fn ui_edit(state: &AppState) -> AuditContext {
    AuditContext::UiEdit {
        session_id: state.session_id,
    }
}

#[tauri::command]
pub async fn list_kronbots(state: tauri::State<'_, AppState>) -> Result<Vec<Kronbot>, ApiError> {
    state.repo.list_kronbots().await.map_err(api_error)
}

#[tauri::command]
pub async fn get_kronbot(
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<Kronbot, ApiError> {
    state.repo.get_kronbot(&id).await.map_err(api_error)
}

#[tauri::command]
pub async fn create_kronbot(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    new: NewKronbot,
) -> Result<Kronbot, ApiError> {
    let bot = state
        .repo
        .create_kronbot(&state.dirs, new)
        .await
        .map_err(api_error)?;
    kronbot_events::emit_kronbot_create(&*state.audit_sink, &bot, &ui_edit(&state));
    let _ = app.emit("jobs_changed", ());
    Ok(bot)
}

// The core patch types read a missing key as "no change" and an explicit
// null as "clear" (see `kronloop_core::job::double_option`).
fn decode_patch<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> Result<T, ApiError> {
    serde_json::from_value(value).map_err(|e| ApiError::Validation {
        field: "patch".into(),
        message: e.to_string(),
    })
}
fn kronbot_patch(value: serde_json::Value) -> Result<KronbotPatch, ApiError> {
    decode_patch(value)
}

#[tauri::command]
pub async fn update_kronbot(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    id: String,
    patch: serde_json::Value,
) -> Result<Kronbot, ApiError> {
    let patch = kronbot_patch(patch)?;
    let before = state.repo.get_kronbot(&id).await.map_err(api_error)?;
    let bot = state
        .repo
        .update_kronbot(&state.dirs, &before.id, patch, "gui")
        .await
        .map_err(api_error)?;
    kronbot_events::emit_kronbot_update(&*state.audit_sink, &before, &bot, &ui_edit(&state));
    let _ = app.emit("jobs_changed", ());
    Ok(bot)
}

#[tauri::command]
pub async fn delete_kronbot(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<(), ApiError> {
    let bot = state.repo.get_kronbot(&id).await.map_err(api_error)?;
    state
        .repo
        .soft_delete_kronbot(&bot.id)
        .await
        .map_err(api_error)?;
    kronbot_events::emit_kronbot_delete(&*state.audit_sink, &bot, &ui_edit(&state));
    let _ = app.emit("jobs_changed", ());
    Ok(())
}

pub(super) fn job_patch(
    value: serde_json::Value,
) -> Result<kronloop_core::job::JobPatch, ApiError> {
    decode_patch(value)
}

// Retain the existing job command's scheduling and auditing behavior.
#[tauri::command]
pub async fn update_job_with_kronbot(
    state: tauri::State<'_, AppState>,
    id: String,
    patch: serde_json::Value,
) -> Result<kronloop_core::job::Job, ApiError> {
    super::jobs::update_job(state, id, job_patch(patch)?).await
}

// Preserve the public IPC name while giving Tauri's exported macro a unique name.
pub use __cmd__update_job_with_kronbot as __cmd__update_job;
pub use update_job_with_kronbot as update_job;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_json_null_clears_omitted_preserves() {
        assert_eq!(job_patch(serde_json::json!({})).unwrap().runtime, None);
        assert_eq!(
            job_patch(serde_json::json!({"runtime": null}))
                .unwrap()
                .runtime,
            Some(None)
        );
        assert_eq!(
            kronbot_patch(serde_json::json!({}))
                .unwrap()
                .default_runtime,
            None
        );
        assert_eq!(
            kronbot_patch(serde_json::json!({"default_runtime": null}))
                .unwrap()
                .default_runtime,
            Some(None)
        );
        let patch = job_patch(
            serde_json::json!({"runtime": {"kind": "claude", "local_provider": "ollama"}}),
        )
        .unwrap();
        assert_eq!(
            patch.runtime.unwrap().unwrap(),
            kronloop_core::runtime::RuntimeSpec::ollama()
        );
        // An old Codex row still parses (the save is refused later).
        let patch = job_patch(serde_json::json!({"runtime": {"kind": "codex"}})).unwrap();
        assert_eq!(
            patch.runtime.unwrap().unwrap().kind,
            kronloop_core::runtime::RuntimeKind::Codex
        );
    }

    #[test]
    fn kronbot_row_not_found_is_api_not_found() {
        assert!(matches!(
            api_error(CoreError::Db(sqlx::Error::RowNotFound)),
            ApiError::NotFound { .. }
        ));
    }

    #[test]
    fn job_assignment_json_null_clears_omitted_preserves() {
        assert_eq!(job_patch(serde_json::json!({})).unwrap().kronbot_id, None);
        assert_eq!(
            job_patch(serde_json::json!({"kronbot_id": null}))
                .unwrap()
                .kronbot_id,
            Some(None)
        );
        assert_eq!(
            job_patch(serde_json::json!({"kronbot_id": "b1"}))
                .unwrap()
                .kronbot_id,
            Some(Some("b1".into()))
        );
    }

    #[test]
    fn job_cwd_json_null_clears_omitted_preserves() {
        assert_eq!(job_patch(serde_json::json!({})).unwrap().cwd, None);
        let patch = job_patch(
            serde_json::json!({"cwd": null, "mcp": null, "env": null, "post_run_hook": null}),
        )
        .unwrap();
        assert_eq!(patch.cwd, Some(None));
        assert_eq!(patch.mcp, Some(None));
        assert_eq!(patch.env, Some(None));
        assert_eq!(patch.post_run_hook, Some(None));
    }

    #[test]
    fn profile_json_null_clears_defaults() {
        let patch = kronbot_patch(
            serde_json::json!({"default_model": null, "default_tools": null, "default_cwd": null}),
        )
        .unwrap();
        assert_eq!(patch.default_model, Some(None));
        assert_eq!(patch.default_tools, Some(None));
        assert_eq!(patch.default_cwd, Some(None));
        assert_eq!(
            kronbot_patch(serde_json::json!({})).unwrap().default_model,
            None
        );
    }
}

#[derive(serde::Serialize)]
pub struct MemoryContent {
    memory: String,
    history: String,
    char_limit: i64,
}

#[tauri::command]
pub async fn get_memory(
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<MemoryContent, ApiError> {
    let bot = state.repo.get_kronbot(&id).await.map_err(api_error)?;
    state.dirs.ensure_kronbot(&bot.id).map_err(api_error)?;
    Ok(MemoryContent {
        memory: kronloop_core::kronbot::memory::read_memory(&state.dirs, &bot.id)
            .map_err(api_error)?,
        history: kronloop_core::kronbot::memory::read_history(&state.dirs, &bot.id)
            .map_err(api_error)?,
        char_limit: bot.memory_char_limit,
    })
}

#[tauri::command]
pub async fn save_memory(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    id: String,
    content: String,
) -> Result<Option<kronloop_core::kronbot::memory::Revision>, ApiError> {
    let revision = state
        .repo
        .write_memory_manual(&state.dirs, &id, &content)
        .await
        .map_err(api_error)?;
    if let Some(r) = &revision {
        kronbot_events::emit_kronbot_memory_set(
            &*state.audit_sink,
            &r.kronbot_id,
            &r.id,
            &ui_edit(&state),
        );
    }
    let _ = app.emit("jobs_changed", ());
    Ok(revision)
}

#[tauri::command]
pub async fn list_memory_revisions(
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<Vec<kronloop_core::kronbot::memory::Revision>, ApiError> {
    let bot = state.repo.get_kronbot(&id).await.map_err(api_error)?;
    state
        .repo
        .list_memory_revisions(&bot.id, 1000)
        .await
        .map_err(api_error)
}

#[tauri::command]
pub async fn revert_memory(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    revision_id: String,
) -> Result<kronloop_core::kronbot::memory::Revision, ApiError> {
    let revision = state
        .repo
        .revert_memory(&state.dirs, &revision_id)
        .await
        .map_err(api_error)?;
    kronbot_events::emit_kronbot_memory_revert(
        &*state.audit_sink,
        &revision.kronbot_id,
        &revision.id,
        &revision_id,
        &ui_edit(&state),
    );
    let _ = app.emit("jobs_changed", ());
    Ok(revision)
}

#[tauri::command]
pub async fn list_run_memory_revisions(
    state: tauri::State<'_, AppState>,
    run_id: String,
) -> Result<Vec<kronloop_core::kronbot::memory::Revision>, ApiError> {
    state
        .repo
        .list_run_memory_revisions(&run_id)
        .await
        .map_err(api_error)
}
