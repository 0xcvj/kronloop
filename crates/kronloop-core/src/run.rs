use serde::{Deserialize, Serialize};

/// Sentinel exit code for runs closed by the reconcile orphan reap: the
/// runner was SIGKILLed (machine suspended/rebooted mid-run) before it could
/// write its completion row, so the real exit status is unknowable. Distinct
/// from a clean success — the UI renders it as a failed run, never `ok`.
pub const INTERRUPTED_EXIT_CODE: i32 = -1;

/// The log line for a run row closed because its runner stopped before
/// recording an end (see `Repo::close_stale_job_runs`); the closer adds who
/// closed it.
pub const STALE_RUN_REASON: &str = "run interrupted: the runner stopped before recording an end \
     (killed by a suspend, a shutdown or a crash)";

/// What `kronloopctl reconcile` and the app's reconcile write as the audit
/// row's `unit` for a run closed by [`close_stale_runs_unlocked`].
pub const LOCK_FREE_UNIT: &str = "none (job lock was free)";

/// Closes the open plain run rows the unit scan can't see (a disabled job has
/// no unit; a manual run never had one): for every job with an open row, take
/// its job lock without waiting; a free lock proves no runner of that job is
/// live, so its open rows are closed ([`crate::db::Repo::close_stale_job_runs`]).
/// A held lock (or one that can't be opened) leaves the rows alone. The lock is
/// held only while closing. Each closed row gets a `run_reap_interrupted`
/// audit row with unit [`LOCK_FREE_UNIT`], and its log the line
/// [`STALE_RUN_REASON`]`; closed by {closer} (no runner held the job lock).`
pub async fn close_stale_runs_unlocked(
    repo: &crate::db::Repo,
    dirs: &crate::paths::Dirs,
    sink: &dyn crate::audit::AuditSink,
    ctx: &crate::audit::AuditContext,
    closer: &str,
) -> crate::CoreResult<Vec<Run>> {
    let mut job_ids: Vec<String> = Vec::new();
    for run in repo.list_open_runs().await? {
        if let Some(id) = run.job_id {
            if !job_ids.contains(&id) {
                job_ids.push(id);
            }
        }
    }
    let reason = format!("{STALE_RUN_REASON}; closed by {closer} (no runner held the job lock).");
    let mut closed = Vec::new();
    for job_id in job_ids {
        let lock = match crate::lock::JobLock::try_acquire(&dirs.lock_path(&job_id)) {
            Ok(Some(lock)) => lock,
            // Held: a runner may be live. Or the lock can't be opened: unsure.
            Ok(None) => continue,
            Err(e) => {
                tracing::warn!(job = %job_id, error = %e, "job lock check failed");
                continue;
            }
        };
        let runs = repo.close_stale_job_runs(&job_id, &reason).await;
        drop(lock);
        for run in runs? {
            crate::audit::job_events::emit_run_reap_interrupted(
                sink,
                &job_id,
                &run.id,
                LOCK_FREE_UNIT,
                ctx,
            );
            closed.push(run);
        }
    }
    Ok(closed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
pub enum Trigger {
    Scheduled,
    Manual,
    Consolidation,
    Test,
    Intention,
    Chat,
    Task,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
pub enum Disposition {
    Executed,
    DeferredBotBusy,
    DeferredHostBusy,
    DeferredSecretsLocked,
    SkippedUnchanged,
    ProbeFailed,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RunOrigin {
    Job {
        job_id: String,
    },
    Consolidation {
        consolidation_id: String,
        job_id: Option<String>,
    },
    Test {
        test_run_id: String,
    },
    Intention {
        intention_id: String,
        job_id: Option<String>,
    },
    ChatTurn {
        chat_turn_id: String,
    },
    TaskAttempt {
        task_attempt_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct Run {
    pub id: String,
    pub job_id: Option<String>,
    pub kronbot_id: Option<String>,
    pub disposition: Disposition,
    pub disposition_detail: Option<String>,
    pub source_trust: Option<String>,
    pub consolidation_id: Option<String>,
    pub test_run_id: Option<String>,
    pub intention_id: Option<String>,
    pub chat_turn_id: Option<String>,
    pub task_attempt_id: Option<String>,
    pub trigger: Trigger,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub exit_code: Option<i32>,
    pub duration_ms: Option<i64>,
    pub tokens_in: Option<i64>,
    pub tokens_out: Option<i64>,
    pub timed_out: bool,
    pub log_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunFilters {
    pub job_id: Option<String>,
    pub since: Option<i64>,
    pub until: Option<i64>,
    pub only_failed: bool,
    pub limit: i64,
    pub offset: i64,
}

impl Default for RunFilters {
    fn default() -> Self {
        Self {
            job_id: None,
            since: None,
            until: None,
            only_failed: false,
            limit: 100,
            offset: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct HeatmapDay {
    pub day: String, // "YYYY-MM-DD"
    pub total: i64,
    pub failures: i64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::{AuditContext, InMemoryAuditSink};
    use crate::db::Repo;
    use crate::paths::Dirs;

    /// A disabled job (no scheduler unit) with one open manual run row.
    async fn disabled_job_with_open_run(root: &std::path::Path) -> (Dirs, Repo, String, String) {
        let dirs = Dirs {
            data: root.into(),
            prompts: root.join("prompts"),
            logs: root.join("logs"),
            runs: root.join("runs"),
            backups: root.join("backups"),
            kronbots: root.join("kronbots"),
        };
        dirs.ensure().unwrap();
        let repo = Repo::open_in_memory().await.unwrap();
        let new: crate::job::NewJob = serde_json::from_value(serde_json::json!({
            "env_mode": null, "name": "off", "cron": "0 * * * *", "prompt_body": "hi",
            "enabled": false, "model": null, "cwd": null, "allowed_tools": null,
            "mcp": null, "env": null, "timeout_sec": null, "post_run_hook": null,
        }))
        .unwrap();
        let job = repo.create_job(&dirs, new).await.unwrap();
        let run = repo
            .start_run(&dirs, &job.id, Trigger::Manual)
            .await
            .unwrap();
        (dirs, repo, job.id, run.id)
    }

    fn ctx() -> AuditContext {
        AuditContext::Cli {
            agent: "test".into(),
        }
    }

    #[tokio::test]
    async fn stale_row_of_a_disabled_job_closes_when_its_lock_is_free() {
        let td = tempfile::tempdir().unwrap();
        let (dirs, repo, job_id, run_id) = disabled_job_with_open_run(td.path()).await;
        let sink = InMemoryAuditSink::new();
        let closed = close_stale_runs_unlocked(&repo, &dirs, &sink, &ctx(), "a test")
            .await
            .unwrap();
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].id, run_id);
        assert_eq!(closed[0].exit_code, Some(INTERRUPTED_EXIT_CODE));
        assert!(repo.get_run(&run_id).await.unwrap().ended_at.is_some());
        let events = sink.events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].action, "run_reap_interrupted");
        let detail = events[0].detail.as_ref().unwrap();
        assert_eq!(detail["job_id"], job_id.as_str());
        assert_eq!(detail["extra"]["run_id"], run_id.as_str());
        assert_eq!(detail["extra"]["unit"], LOCK_FREE_UNIT);
        let log = std::fs::read_to_string(&closed[0].log_path).unwrap();
        assert!(
            log.contains("closed by a test (no runner held the job lock)."),
            "{log}"
        );
        // The lock was given back.
        assert!(crate::lock::JobLock::try_acquire(&dirs.lock_path(&job_id))
            .unwrap()
            .is_some());
    }

    #[tokio::test]
    async fn stale_row_is_left_alone_while_its_job_lock_is_held() {
        let td = tempfile::tempdir().unwrap();
        let (dirs, repo, job_id, run_id) = disabled_job_with_open_run(td.path()).await;
        let lock = crate::lock::JobLock::try_acquire(&dirs.lock_path(&job_id))
            .unwrap()
            .expect("the test takes the lock");
        let sink = InMemoryAuditSink::new();
        let closed = close_stale_runs_unlocked(&repo, &dirs, &sink, &ctx(), "a test")
            .await
            .unwrap();
        assert!(closed.is_empty());
        assert!(repo.get_run(&run_id).await.unwrap().ended_at.is_none());
        assert!(sink.events().is_empty());
        drop(lock);
    }
}
