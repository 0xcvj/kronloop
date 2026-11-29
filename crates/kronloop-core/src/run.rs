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
