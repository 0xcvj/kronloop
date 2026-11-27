//! "Full access, ask first" for the desktop: the requests the hook holds,
//! the owner's answers and the rules. Same store as `kronloopctl ask`; the
//! app is the owner, so nothing here is refused by the run marker.

use super::jobs::ApiError;
use crate::state::AppState;
use kronloop_core::ask::store::{AskDecision, AskRequest, AskState, DecideOutcome, StoredRule};
use kronloop_core::db::Repo;
use kronloop_core::job::Job;
use serde::Serialize;

type Res<T> = Result<T, ApiError>;

/// Who decided, as stored in `ask_requests.decided_by`.
const BY: &str = "app";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DecideReply {
    /// `decided`, `already_decided` or `not_found`.
    pub outcome: &'static str,
    pub request: Option<AskRequest>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunAgainReply {
    pub run_started: bool,
}

/// App start-up: pending requests whose run is no longer running become
/// `cancelled` (by `stop`). An error is logged, never fatal.
pub(crate) async fn cancel_orphans_at_start(repo: &Repo) {
    match repo.ask_cancel_orphans().await {
        Ok(0) => {}
        Ok(n) => tracing::info!("startup cancelled {n} orphaned ask-first request(s)"),
        Err(e) => tracing::warn!("startup ask-first clean-up failed: {e}"),
    }
}

pub(crate) async fn decide(repo: &Repo, id: &str, decision: &str) -> Res<DecideReply> {
    let decision = match decision {
        "allow" => AskDecision::Allowed,
        "deny" => AskDecision::Denied,
        _ => {
            return Err(ApiError::Validation {
                field: "decision".into(),
                message: "must be `allow` or `deny`".into(),
            })
        }
    };
    Ok(match repo.ask_decide(id, decision, BY).await? {
        DecideOutcome::Decided(r) => DecideReply {
            outcome: "decided",
            request: Some(r),
        },
        DecideOutcome::AlreadyDecided(r) => DecideReply {
            outcome: "already_decided",
            request: Some(r),
        },
        DecideOutcome::NotFound => DecideReply {
            outcome: "not_found",
            request: None,
        },
    })
}

/// The job to run again for request `id`, with the runner arguments. Only
/// a `denied` or `timed_out` request qualifies (as `kronloopctl ask again`).
pub(crate) async fn again_plan(repo: &Repo, id: &str) -> Res<(Job, Vec<String>)> {
    let request = repo.ask_get(id).await?.ok_or_else(|| ApiError::NotFound {
        message: format!("no request `{id}`"),
    })?;
    if !matches!(request.state, AskState::Denied | AskState::TimedOut) {
        return Err(ApiError::Validation {
            field: "id".into(),
            message: "run again only works for a request that was refused or timed out".into(),
        });
    }
    let run = repo.get_run(&request.run_id).await?;
    let job_id = run.job_id.ok_or_else(|| ApiError::Validation {
        field: "id".into(),
        message: "this request did not come from a job run".into(),
    })?;
    let job = repo.get_job(&job_id).await?;
    let args = vec![
        "--job-id".to_string(),
        job.id.clone(),
        "--preallow".to_string(),
        request.id,
    ];
    Ok((job, args))
}

#[tauri::command]
pub async fn ask_list_pending(state: tauri::State<'_, AppState>) -> Res<Vec<AskRequest>> {
    Ok(state.repo.ask_list_pending().await?)
}

#[tauri::command]
pub async fn ask_list_for_run(
    state: tauri::State<'_, AppState>,
    run_id: String,
) -> Res<Vec<AskRequest>> {
    Ok(state.repo.ask_list_for_run(&run_id).await?)
}

#[tauri::command]
pub async fn ask_decide(
    state: tauri::State<'_, AppState>,
    id: String,
    decision: String,
) -> Res<DecideReply> {
    decide(&state.repo, &id, &decision).await
}

#[tauri::command]
pub async fn ask_rules_list(state: tauri::State<'_, AppState>) -> Res<Vec<StoredRule>> {
    Ok(state.repo.ask_rules_list().await?)
}

#[tauri::command]
pub async fn ask_rule_set_enabled(
    state: tauri::State<'_, AppState>,
    key: String,
    enabled: bool,
) -> Res<()> {
    Ok(state.repo.ask_rule_set_enabled(&key, enabled).await?)
}

#[tauri::command]
pub async fn ask_rule_add_pattern(
    state: tauri::State<'_, AppState>,
    pattern: String,
) -> Res<StoredRule> {
    Ok(state.repo.ask_rule_add_pattern(&pattern).await?)
}

#[tauri::command]
pub async fn ask_rule_remove(state: tauri::State<'_, AppState>, key: String) -> Res<()> {
    Ok(state.repo.ask_rule_remove(&key).await?)
}

/// "Run again, allow this once": the request's job now, through the same
/// path as `run_now`, with `--job-id <job> --preallow <id>`.
#[tauri::command]
pub async fn ask_run_again(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    id: String,
) -> Res<RunAgainReply> {
    let (job, args) = again_plan(&state.repo, &id).await?;
    super::runs::spawn_manual_run(app, &state, job, args);
    Ok(RunAgainReply { run_started: true })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kronloop_core::ask::store::NewAsk;
    use kronloop_core::paths::Dirs;
    use kronloop_core::run::Trigger;

    struct Fx {
        root: std::path::PathBuf,
        dirs: Dirs,
        repo: Repo,
    }
    impl Drop for Fx {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    async fn fx() -> Fx {
        let root = std::env::temp_dir().join(format!("kronloop-ask-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let dirs = Dirs {
            data: root.clone(),
            prompts: root.join("prompts"),
            logs: root.join("logs"),
            runs: root.join("runs"),
            kronbots: root.join("kronbots"),
            backups: root.join("backups"),
        };
        let repo = Repo::open_file(&dirs.db_path()).await.unwrap();
        Fx { root, dirs, repo }
    }

    /// A running run of a new disabled job. Returns (job id, run id).
    async fn job_run(fx: &Fx, name: &str) -> (String, String) {
        let new: kronloop_core::job::NewJob = serde_json::from_value(serde_json::json!({
            "name": name, "cron": "0 * * * *", "prompt_body": "x", "enabled": false
        }))
        .unwrap();
        let job = fx.repo.create_job(&fx.dirs, new).await.unwrap();
        let run = fx
            .repo
            .start_run(&fx.dirs, &job.id, Trigger::Manual)
            .await
            .unwrap();
        (job.id, run.id)
    }

    async fn ask(fx: &Fx, run_id: &str, input: &str) -> String {
        fx.repo
            .ask_create(&NewAsk {
                run_id: run_id.into(),
                kronbot_id: None,
                chat_turn_id: None,
                tool: "Bash".into(),
                input: input.into(),
                input_hash: format!("hash-{input}"),
                rule_key: "push_git".into(),
                cwd: None,
                deadline_at: None,
            })
            .await
            .unwrap()
            .id
    }

    async fn get(fx: &Fx, id: &str) -> AskRequest {
        fx.repo.ask_get(id).await.unwrap().unwrap()
    }

    #[tokio::test]
    async fn app_start_cancels_orphans() {
        let fx = fx().await;
        let (_, live) = job_run(&fx, "live").await;
        let (_, dead) = job_run(&fx, "dead").await;
        fx.repo
            .finish_run(&dead, 1, 10, false, None, None)
            .await
            .unwrap();
        let waiting = ask(&fx, &live, "git push").await;
        let orphan = ask(&fx, &dead, "git push origin").await;

        cancel_orphans_at_start(&fx.repo).await;

        let o = get(&fx, &orphan).await;
        assert_eq!(o.state, AskState::Cancelled);
        assert_eq!(o.decided_by.as_deref(), Some("stop"));
        assert_eq!(get(&fx, &waiting).await.state, AskState::Pending);
        let pending = fx.repo.ask_list_pending().await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, waiting);

        // A second start changes nothing.
        cancel_orphans_at_start(&fx.repo).await;
        assert_eq!(get(&fx, &waiting).await.state, AskState::Pending);
    }

    #[tokio::test]
    async fn ask_decide_maps_outcomes() {
        let fx = fx().await;
        let (job_id, run) = job_run(&fx, "j").await;
        let id = ask(&fx, &run, "git push").await;

        let first = decide(&fx.repo, &id, "allow").await.unwrap();
        assert_eq!(first.outcome, "decided");
        let r = first.request.unwrap();
        assert_eq!(r.state, AskState::Allowed);
        assert_eq!(r.decided_by.as_deref(), Some("app"));

        let second = decide(&fx.repo, &id, "deny").await.unwrap();
        assert_eq!(second.outcome, "already_decided");
        assert_eq!(second.request.unwrap().state, AskState::Allowed);

        let missing = decide(&fx.repo, "no-such-id", "allow").await.unwrap();
        assert_eq!(missing.outcome, "not_found");
        assert!(missing.request.is_none());
        let wire = serde_json::to_value(&missing).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({"outcome": "not_found", "request": null})
        );

        let other = ask(&fx, &run, "git push --force").await;
        assert!(matches!(
            decide(&fx.repo, &other, "maybe").await,
            Err(ApiError::Validation { .. })
        ));
        assert_eq!(get(&fx, &other).await.state, AskState::Pending);

        // Denied: "run again" plans the job with the request pre-allowed;
        // an allowed or pending request is refused.
        let denied = decide(&fx.repo, &other, "deny").await.unwrap();
        assert_eq!(denied.outcome, "decided");
        let (job, args) = again_plan(&fx.repo, &other).await.unwrap();
        assert_eq!(job.id, job_id);
        assert_eq!(args, ["--job-id", job_id.as_str(), "--preallow", &other]);
        assert!(matches!(
            again_plan(&fx.repo, &id).await,
            Err(ApiError::Validation { .. })
        ));
    }
}
