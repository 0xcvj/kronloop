//! Consolidation scheduling, claims, and model usage accounting.

pub mod budget;
pub mod checks;
pub mod claim;
pub mod golive;
pub mod part_a;
pub mod reconcile;
pub mod revert;
pub mod scratch;

use super::{notes::Note, Rank, Trust};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(rename_all = "snake_case")]
pub enum SleepTrigger {
    Schedule,
    DueCheck,
    Size,
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(rename_all = "snake_case")]
pub enum SleepState {
    Running,
    Completed,
    CompletedMechanical,
    FailedModel,
    Failed,
    Held,
    Superseded,
    Discarded,
    Reverted,
    RevertedByTest,
    Deferred,
}

impl SleepState {
    pub fn is_good(self) -> bool {
        matches!(self, Self::Completed | Self::CompletedMechanical)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
pub struct Consolidation {
    pub id: String,
    pub bot_id: String,
    pub trigger: SleepTrigger,
    pub state: SleepState,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub invocations_used: i64,
    pub retry_at: Option<i64>,
    #[sqlx(json)]
    pub base_hashes: BTreeMap<String, Option<String>>,
    #[sqlx(flatten)]
    pub figures: SleepFigures,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
pub struct SleepFigures {
    pub run_id: Option<String>,
    pub notes_in: i64,
    pub notes_resolved: i64,
    pub candidates_in: i64,
    pub candidates_resolved: i64,
    pub files_changed: i64,
    pub files_rejected: i64,
    pub chars_before: Option<i64>,
    pub chars_after: Option<i64>,
    pub test_score_before: Option<f64>,
    pub test_score_after: Option<f64>,
    pub duration_ms: Option<i64>,
    pub tokens_in: Option<i64>,
    pub tokens_out: Option<i64>,
    pub guard_reason: Option<String>,
    pub error: Option<String>,
    pub retry_at: Option<i64>,
    pub work_dir: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ModelWork {
    pub pending_notes: Vec<Note>,
    pub candidates: Vec<ReconcileCandidate>,
    pub duplicate_skills: Vec<(String, String)>,
    pub over_limit: Vec<String>,
    pub overrides: Vec<String>,
    pub review_skills: Vec<String>,
    pub digests_to_polish: Vec<String>,
}

impl ModelWork {
    pub fn needs_model(&self) -> bool {
        !(self.pending_notes.is_empty()
            && self.candidates.is_empty()
            && self.duplicate_skills.is_empty()
            && self.over_limit.is_empty()
            && self.overrides.is_empty()
            && self.review_skills.is_empty())
    }
}

#[derive(Debug, Clone)]
pub struct ReconcileCandidate {
    pub id: String,
    pub text: String,
    pub rank: Rank,
    pub trust: Trust,
    /// Fact id, text, and topic id for each of at most five matches.
    pub similar: Vec<(String, String, String)>,
}

/// Sleep uses an injectable clock in debug builds so runner tests can advance
/// time without waiting for a schedule or retry.
pub fn now_ms() -> i64 {
    #[cfg(debug_assertions)]
    if let Ok(value) = std::env::var("KRONLOOP_FAKE_NOW_MS") {
        if let Ok(now) = value.parse() {
            return now;
        }
    }
    chrono::Utc::now().timestamp_millis()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Repo, kronbot::Kronbot};

    pub(super) async fn setup() -> (tempfile::TempDir, Repo, Kronbot) {
        let temp = tempfile::tempdir().unwrap();
        let repo = Repo::open_file(&temp.path().join("test.db")).await.unwrap();
        let bot = add_bot(&repo, "bot").await;
        (temp, repo, bot)
    }

    pub(super) async fn add_bot(repo: &Repo, id: &str) -> Kronbot {
        sqlx::query(
            "INSERT INTO kronbots(id,name,slug,avatar_color,created_at,updated_at,memory_layout)
             VALUES(?1,?1,?1,'#000000',1,1,2)",
        )
        .bind(id)
        .execute(&repo.pool)
        .await
        .unwrap();
        repo.get_kronbot(id).await.unwrap()
    }

    #[test]
    fn good_sleep_is_completed_or_mechanical_only() {
        assert!(SleepState::Completed.is_good());
        assert!(SleepState::CompletedMechanical.is_good());
        for state in [
            SleepState::Running,
            SleepState::FailedModel,
            SleepState::Failed,
            SleepState::Held,
            SleepState::Superseded,
            SleepState::Discarded,
            SleepState::Reverted,
            SleepState::RevertedByTest,
            SleepState::Deferred,
        ] {
            assert!(!state.is_good(), "{state:?}");
        }
    }

    #[test]
    fn model_work_with_only_digests_needs_no_model() {
        let mut work = ModelWork {
            digests_to_polish: vec!["digests/day/2026-11-20.md".into()],
            ..ModelWork::default()
        };
        assert!(!work.needs_model());
        work.over_limit.push("skills/safe-build.md".into());
        assert!(work.needs_model());
    }
}
