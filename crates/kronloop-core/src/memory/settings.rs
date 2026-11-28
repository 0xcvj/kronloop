//! Per-bot memory settings and per-job pins (migration 0011 columns).
//!
//! `Kronbot` and `Job` do not carry these columns (their literals and the
//! golden fixtures stay frozen), so they are read and written here.

use super::index::is_valid_id;
use super::trust::TrustPolicy;
use crate::db::Repo;
use crate::errors::{CoreError, CoreResult};

/// Default `kronbots.memory_budget_chars` (spec §5.2).
pub const DEFAULT_BUDGET_CHARS: usize = 16_000;
/// Smallest budget a bot may set (spec §5.2).
pub const MIN_BUDGET_CHARS: usize = 6_000;
/// Largest budget a bot may set (spec §5.2).
pub const MAX_BUDGET_CHARS: usize = 32_000;

/// The memory columns of one bot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemorySettings {
    pub budget_chars: usize,
    pub trust_policy: TrustPolicy,
    /// `legacy/MEMORY.md` is loaded as one more block (spec §11.1 step 6).
    pub legacy_block: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(rename_all = "snake_case")]
pub enum ConsolidationMode {
    Full,
    Mechanical,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, sqlx::FromRow)]
pub struct SleepSettings {
    pub consolidation_cron: String,
    pub consolidation_mode: ConsolidationMode,
    #[sqlx(json(nullable))]
    pub consolidation_runtime: Option<crate::runtime::RuntimeSpec>,
    pub consolidation_model: Option<String>,
    pub upkeep_invocations_per_day: i64,
    pub upkeep_seconds_per_day: i64,
    pub priming_check_cron: String,
}

/// What a job pins for priming (spec §5.3 step 1).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JobPins {
    pub project_id: Option<String>,
    pub pinned_ids: Vec<String>,
}

fn unknown_bot(bot_id: &str) -> CoreError {
    CoreError::Validation {
        field: "kronbot_id".into(),
        message: format!("unknown kronbot `{bot_id}`"),
    }
}

fn bad_id(field: &str, id: &str) -> CoreError {
    CoreError::Validation {
        field: field.into(),
        message: format!("`{id}` is not a memory id"),
    }
}

impl Repo {
    pub async fn sleep_settings(&self, bot_id: &str) -> CoreResult<SleepSettings> {
        let row = sqlx::query_as(
            "SELECT consolidation_cron,consolidation_mode,consolidation_runtime,consolidation_model,
                    upkeep_invocations_per_day,upkeep_seconds_per_day,priming_check_cron
             FROM kronbots WHERE id=? AND deleted_at IS NULL",
        )
        .bind(bot_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| unknown_bot(bot_id))
    }

    pub async fn memory_settings(&self, bot_id: &str) -> CoreResult<MemorySettings> {
        let row: Option<(i64, String, i64)> = sqlx::query_as(
            "SELECT memory_budget_chars, memory_trust_policy, legacy_block FROM kronbots WHERE id = ?1",
        )
        .bind(bot_id)
        .fetch_optional(&self.pool)
        .await?;
        let (budget, policy, legacy) = row.ok_or_else(|| unknown_bot(bot_id))?;
        Ok(MemorySettings {
            budget_chars: usize::try_from(budget).unwrap_or(DEFAULT_BUDGET_CHARS),
            trust_policy: TrustPolicy::parse(&policy).unwrap_or(TrustPolicy::Strict),
            legacy_block: legacy != 0,
        })
    }

    /// 6,000–32,000 characters, else `Validation`.
    pub async fn set_memory_budget(&self, bot_id: &str, chars: usize) -> CoreResult<()> {
        if !(MIN_BUDGET_CHARS..=MAX_BUDGET_CHARS).contains(&chars) {
            return Err(CoreError::Validation {
                field: "memory_budget_chars".into(),
                message: format!(
                    "must be between {MIN_BUDGET_CHARS} and {MAX_BUDGET_CHARS}; got {chars}"
                ),
            });
        }
        self.set_bot_column(bot_id, "memory_budget_chars", chars as i64)
            .await
    }

    pub async fn set_trust_policy(&self, bot_id: &str, policy: TrustPolicy) -> CoreResult<()> {
        let done = sqlx::query("UPDATE kronbots SET memory_trust_policy = ?2 WHERE id = ?1")
            .bind(bot_id)
            .bind(policy.as_str())
            .execute(&self.pool)
            .await?;
        if done.rows_affected() == 0 {
            return Err(unknown_bot(bot_id));
        }
        Ok(())
    }

    /// The bot's sleep time (`consolidation_cron`, a 5-field cron
    /// expression), and in the same transaction the cron of the bot's sleep
    /// job (`kind = consolidation`) when it has one. An invalid expression
    /// is refused (`Cron`); an unknown bot is a `Validation` error. Nothing
    /// is installed: reinstalling the scheduler unit is the caller's.
    pub async fn set_consolidation_cron(&self, bot_id: &str, cron: &str) -> CoreResult<()> {
        let cron = crate::cron::normalize_expression(cron)?;
        let cron = cron.as_str();
        let mut tx = self.pool.begin().await?;
        let done = sqlx::query(
            "UPDATE kronbots SET consolidation_cron = ?2 WHERE id = ?1 AND deleted_at IS NULL",
        )
        .bind(bot_id)
        .bind(cron)
        .execute(&mut *tx)
        .await?;
        if done.rows_affected() == 0 {
            return Err(unknown_bot(bot_id));
        }
        sqlx::query(
            "UPDATE jobs SET cron = ?2, updated_at = ?3 \
             WHERE kronbot_id = ?1 AND kind = 'consolidation' AND deleted_at IS NULL",
        )
        .bind(bot_id)
        .bind(cron)
        .bind(chrono::Utc::now().timestamp_millis())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn set_legacy_block(&self, bot_id: &str, on: bool) -> CoreResult<()> {
        self.set_bot_column(bot_id, "legacy_block", on as i64).await
    }

    async fn set_bot_column(&self, bot_id: &str, column: &str, value: i64) -> CoreResult<()> {
        // `column` is one of this module's own literals, never caller input.
        let done = sqlx::query(&format!("UPDATE kronbots SET {column} = ?2 WHERE id = ?1"))
            .bind(bot_id)
            .bind(value)
            .execute(&self.pool)
            .await?;
        if done.rows_affected() == 0 {
            return Err(unknown_bot(bot_id));
        }
        Ok(())
    }

    /// The job's pins. A stored id that is not a valid memory id is dropped.
    pub async fn job_pins(&self, job_id: &str) -> CoreResult<JobPins> {
        let row: Option<(Option<String>, Option<String>)> =
            sqlx::query_as("SELECT project_id, pinned_ids FROM jobs WHERE id = ?1")
                .bind(job_id)
                .fetch_optional(&self.pool)
                .await?;
        let (project_id, pinned) = row.ok_or_else(|| CoreError::JobNotFound(job_id.into()))?;
        let pinned_ids: Vec<String> = pinned
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok())
            .unwrap_or_default();
        Ok(JobPins {
            project_id: project_id.filter(|id| is_valid_id(id)),
            pinned_ids: pinned_ids
                .into_iter()
                .filter(|id| is_valid_id(id))
                .collect(),
        })
    }

    /// Every id must pass `index::is_valid_id`, else `Validation`.
    pub async fn set_job_pins(&self, job_id: &str, pins: &JobPins) -> CoreResult<()> {
        if let Some(id) = pins.project_id.as_deref() {
            if !is_valid_id(id) {
                return Err(bad_id("project_id", id));
            }
        }
        if let Some(id) = pins.pinned_ids.iter().find(|id| !is_valid_id(id)) {
            return Err(bad_id("pinned_ids", id));
        }
        let pinned = if pins.pinned_ids.is_empty() {
            None
        } else {
            Some(serde_json::to_string(&pins.pinned_ids).expect("strings serialise"))
        };
        let done = sqlx::query("UPDATE jobs SET project_id = ?2, pinned_ids = ?3 WHERE id = ?1")
            .bind(job_id)
            .bind(pins.project_id.as_deref())
            .bind(pinned)
            .execute(&self.pool)
            .await?;
        if done.rows_affected() == 0 {
            return Err(CoreError::JobNotFound(job_id.into()));
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::job::{Job, NewJob};
    use crate::memory::trust::tests::setup;
    use crate::paths::Dirs;

    pub(crate) async fn make_job(repo: &Repo, dirs: &Dirs, name: &str) -> Job {
        repo.create_job(
            dirs,
            NewJob {
                env_mode: None,
                name: name.into(),
                cron: "0 3 * * *".into(),
                prompt_body: "do the thing".into(),
                enabled: true,
                model: None,
                cwd: None,
                allowed_tools: None,
                mcp: None,
                env: None,
                timeout_sec: Some(300),
                dangerously_skip_permissions: false,
                post_run_hook: None,
                secret_keys: vec![],
                run_once: false,
                kronbot_id: None,
                runtime: None,
                ask_first: None,
                boxed: None,
                box_folders: None,
            },
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn set_consolidation_cron_validates_and_stores() {
        let (_tmp, dirs, repo, bot) = setup().await;
        let job = make_job(&repo, &dirs, "kronloop-sleep-bot").await;
        sqlx::query("UPDATE jobs SET kind = 'consolidation', kronbot_id = ?2 WHERE id = ?1")
            .bind(&job.id)
            .bind(&bot.id)
            .execute(&repo.pool)
            .await
            .unwrap();
        let other = make_job(&repo, &dirs, "plain").await;
        repo.set_consolidation_cron(&bot.id, "15 3 * * *")
            .await
            .unwrap();
        assert_eq!(repo.get_job(&job.id).await.unwrap().cron, "15 3 * * *");
        assert_eq!(repo.get_job(&other.id).await.unwrap().cron, "0 3 * * *");
        assert_eq!(
            repo.sleep_settings(&bot.id)
                .await
                .unwrap()
                .consolidation_cron,
            "15 3 * * *"
        );
        for bad in ["", "61 3 * * *", "3 * *"] {
            assert!(matches!(
                repo.set_consolidation_cron(&bot.id, bad).await,
                Err(CoreError::Cron(_))
            ));
        }
        assert!(matches!(
            repo.set_consolidation_cron("nope", "0 22 * * *").await,
            Err(CoreError::Validation { .. })
        ));
        assert_eq!(
            repo.sleep_settings(&bot.id)
                .await
                .unwrap()
                .consolidation_cron,
            "15 3 * * *"
        );
    }

    #[tokio::test]
    async fn memory_settings_defaults() {
        let (_tmp, _dirs, repo, bot) = setup().await;
        let s = repo.memory_settings(&bot.id).await.unwrap();
        assert_eq!(
            s,
            MemorySettings {
                budget_chars: 16_000,
                trust_policy: TrustPolicy::Standard,
                legacy_block: false,
            }
        );
        assert!(repo.memory_settings("nope").await.is_err());
    }

    #[tokio::test]
    async fn set_memory_budget_bounds() {
        let (_tmp, _dirs, repo, bot) = setup().await;
        for bad in [0, 5_999, 32_001] {
            let err = repo.set_memory_budget(&bot.id, bad).await;
            assert!(matches!(err, Err(CoreError::Validation { .. })), "{bad}");
        }
        repo.set_memory_budget(&bot.id, 6_000).await.unwrap();
        assert_eq!(
            repo.memory_settings(&bot.id).await.unwrap().budget_chars,
            6_000
        );
        repo.set_memory_budget(&bot.id, 32_000).await.unwrap();
        assert_eq!(
            repo.memory_settings(&bot.id).await.unwrap().budget_chars,
            32_000
        );
        assert!(repo.set_memory_budget("nope", 8_000).await.is_err());
    }

    #[tokio::test]
    async fn set_trust_policy_round_trips() {
        let (_tmp, _dirs, repo, bot) = setup().await;
        repo.set_trust_policy(&bot.id, TrustPolicy::Standard)
            .await
            .unwrap();
        let s = repo.memory_settings(&bot.id).await.unwrap();
        assert_eq!(s.trust_policy, TrustPolicy::Standard);
        repo.set_trust_policy(&bot.id, TrustPolicy::Strict)
            .await
            .unwrap();
        let s = repo.memory_settings(&bot.id).await.unwrap();
        assert_eq!(s.trust_policy, TrustPolicy::Strict);
        assert!(repo
            .set_trust_policy("nope", TrustPolicy::Strict)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn set_legacy_block_round_trips() {
        let (_tmp, _dirs, repo, bot) = setup().await;
        repo.set_legacy_block(&bot.id, true).await.unwrap();
        assert!(repo.memory_settings(&bot.id).await.unwrap().legacy_block);
        repo.set_legacy_block(&bot.id, false).await.unwrap();
        assert!(!repo.memory_settings(&bot.id).await.unwrap().legacy_block);
    }

    #[tokio::test]
    async fn job_pins_round_trip_and_validate() {
        let (_tmp, dirs, repo, _bot) = setup().await;
        let job = make_job(&repo, &dirs, "pins").await;
        assert_eq!(repo.job_pins(&job.id).await.unwrap(), JobPins::default());
        let pins = JobPins {
            project_id: Some("prj-kronloop-7f3a".into()),
            pinned_ids: vec!["dec-telegram-first-3c1a".into(), "skl-notes-4d10".into()],
        };
        repo.set_job_pins(&job.id, &pins).await.unwrap();
        assert_eq!(repo.job_pins(&job.id).await.unwrap(), pins);

        let bad = JobPins {
            project_id: None,
            pinned_ids: vec!["../etc/passwd".into()],
        };
        let err = repo.set_job_pins(&job.id, &bad).await;
        assert!(matches!(err, Err(CoreError::Validation { .. })));
        let bad = JobPins {
            project_id: Some("Not An Id".into()),
            pinned_ids: vec![],
        };
        assert!(repo.set_job_pins(&job.id, &bad).await.is_err());
        // Unchanged after the refusals.
        assert_eq!(repo.job_pins(&job.id).await.unwrap(), pins);
        assert!(matches!(
            repo.job_pins("nope").await,
            Err(CoreError::JobNotFound(_))
        ));
    }
}
