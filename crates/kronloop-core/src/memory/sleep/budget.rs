//! Persist reservations before launching a model. A crashed runner still
//! consumes its reservation, and a mechanical run consumes none.

use super::now_ms;
use crate::db::Repo;
use crate::kronbot::Kronbot;
use crate::{CoreError, CoreResult};
use sqlx::SqliteConnection;
use std::time::Duration;

pub const NIGHTLY_INVOCATIONS: i64 = 4;
pub const WINDOW_MS: i64 = 24 * 3_600_000;
pub const SLEEP_CAP: Duration = Duration::from_secs(1_800);
pub const T_SLEEP: u64 = 600;
pub const T_FIX: u64 = 300;
pub const T_ANSWER: u64 = 300;
pub const T_JUDGE: u64 = 120;

const WEEKLY_INVOCATIONS: i64 = 12;
const WEEKLY_PRIMING: &str = "weekly_priming";
const HOUR_MS: i64 = 3_600_000;

async fn nightly_remaining(
    conn: &mut SqliteConnection,
    bot_id: &str,
    now: i64,
) -> CoreResult<(i64, i64)> {
    let remaining = sqlx::query_as::<_, (i64, i64)>(
        "SELECT MAX(b.upkeep_invocations_per_day - count(i.bot_id), 0),
                MAX(b.upkeep_seconds_per_day - coalesce(sum(i.reserved_seconds), 0), 0)
         FROM kronbots b LEFT JOIN memory_upkeep_invocations i
           ON b.id = i.bot_id AND i.started_at > ?2 AND i.started_at <= ?3
           AND i.kind != 'weekly_priming'
         WHERE b.id = ?1 AND b.deleted_at IS NULL AND b.memory_enabled = 1
           AND b.memory_layout = 2 AND b.quarantined_at IS NULL
         GROUP BY b.id",
    )
    .bind(bot_id)
    .bind(now.saturating_sub(WINDOW_MS))
    .bind(now)
    .fetch_optional(conn)
    .await?;
    Ok(remaining.unwrap_or_default())
}

fn validation(field: &str, message: &str) -> CoreError {
    CoreError::Validation {
        field: field.into(),
        message: message.into(),
    }
}

impl Repo {
    pub async fn upkeep_left(&self, bot: &Kronbot, now: i64) -> CoreResult<i64> {
        let (invocations, seconds) =
            nightly_remaining(&mut *self.pool.acquire().await?, &bot.id, now).await?;
        Ok(if seconds > 0 { invocations } else { 0 })
    }

    /// Reserve one invocation and its timeout in seconds, before it starts.
    /// The check, reservation and consolidation counter update commit together.
    pub async fn record_upkeep_invocation(
        &self,
        bot_id: &str,
        consolidation_id: Option<&str>,
        kind: &str,
        seconds: i64,
    ) -> CoreResult<()> {
        self.reserve_upkeep_at(bot_id, consolidation_id, kind, seconds, now_ms())
            .await
    }

    async fn reserve_upkeep_at(
        &self,
        bot_id: &str,
        consolidation_id: Option<&str>,
        kind: &str,
        seconds: i64,
        now: i64,
    ) -> CoreResult<()> {
        let max_seconds = match kind {
            "sleep" | "draft" => T_SLEEP,
            "fix_pass" => T_FIX,
            "test_answer" => T_ANSWER,
            "judge" => T_JUDGE,
            WEEKLY_PRIMING => 60,
            _ => return Err(validation("upkeep_kind", "unknown upkeep invocation")),
        };
        if !(1..=max_seconds as i64).contains(&seconds) {
            return Err(validation("upkeep_seconds", "invalid invocation timeout"));
        }

        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let has_budget = if kind == WEEKLY_PRIMING {
            if consolidation_id.is_some() {
                return Err(validation(
                    "consolidation_id",
                    "weekly priming runs separately",
                ));
            }
            sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (
                     SELECT 1 FROM kronbots b
                     WHERE b.id = ?1 AND b.deleted_at IS NULL AND b.memory_enabled = 1
                       AND b.memory_layout = 2 AND b.quarantined_at IS NULL
                       AND (SELECT count(*) FROM memory_upkeep_invocations i
                            WHERE i.bot_id = b.id AND i.kind = 'weekly_priming'
                              AND i.started_at > ?2 AND i.started_at <= ?3) < ?4
                 )",
            )
            .bind(bot_id)
            .bind(now.saturating_sub(7 * WINDOW_MS))
            .bind(now)
            .bind(WEEKLY_INVOCATIONS)
            .fetch_one(&mut *tx)
            .await?
        } else {
            let (slots, remaining_seconds) = nightly_remaining(&mut tx, bot_id, now).await?;
            slots > 0 && seconds <= remaining_seconds
        };
        if !has_budget {
            return Err(validation(
                "upkeep_budget",
                "upkeep budget exhausted or memory paused",
            ));
        }

        if let Some(id) = consolidation_id {
            let updated = sqlx::query(
                "UPDATE memory_consolidations SET invocations_used = invocations_used + 1
                 WHERE id = ? AND bot_id = ? AND state = 'running'",
            )
            .bind(id)
            .bind(bot_id)
            .execute(&mut *tx)
            .await?;
            if updated.rows_affected() == 0 {
                return Err(validation("consolidation_id", "no live claim for this bot"));
            }
        }
        sqlx::query(
            "INSERT INTO memory_upkeep_invocations(bot_id,consolidation_id,kind,reserved_seconds,started_at)
             VALUES(?,?,?,?,?)",
        )
        .bind(bot_id)
        .bind(consolidation_id)
        .bind(kind)
        .bind(seconds)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn consecutive_model_failures(&self, bot_id: &str) -> CoreResult<i64> {
        consecutive_failures(&mut *self.pool.acquire().await?, bot_id).await
    }

    pub async fn failure_backoff(&self, bot_id: &str, now: i64) -> CoreResult<Option<i64>> {
        Ok(retry_after(
            self.consecutive_model_failures(bot_id).await?,
            now,
        ))
    }
}

pub(super) async fn consecutive_failures(
    conn: &mut SqliteConnection,
    bot_id: &str,
) -> CoreResult<i64> {
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM memory_consolidations
         WHERE bot_id = ?1 AND state IN ('failed_model','reverted_by_test')
           AND rowid > coalesce((SELECT max(rowid) FROM memory_consolidations
                                 WHERE bot_id = ?1 AND state = 'completed'), 0)",
    )
    .bind(bot_id)
    .fetch_one(conn)
    .await?)
}

pub(super) fn retry_after(failures: i64, now: i64) -> Option<i64> {
    let delay = match failures {
        0 => return None,
        1 => HOUR_MS,
        2 => 4 * HOUR_MS,
        _ => WINDOW_MS,
    };
    Some(now.saturating_add(delay))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::sleep::tests::setup;
    use crate::memory::sleep::{SleepFigures, SleepState, SleepTrigger};

    #[tokio::test]
    async fn fifth_invocation_in_24h_refused() {
        let (_temp, repo, bot) = setup().await;
        let now = 2 * WINDOW_MS;
        assert_eq!(
            repo.upkeep_left(&bot, now).await.unwrap(),
            NIGHTLY_INVOCATIONS
        );
        for (kind, seconds) in [
            ("sleep", 600),
            ("fix_pass", 300),
            ("test_answer", 300),
            ("judge", 120),
        ] {
            repo.reserve_upkeep_at(&bot.id, None, kind, seconds, now)
                .await
                .unwrap();
        }
        assert_eq!(repo.upkeep_left(&bot, now).await.unwrap(), 0);
        let extra = repo
            .reserve_upkeep_at(&bot.id, None, "draft", 1, now + WINDOW_MS - 1)
            .await;
        assert!(
            matches!(extra, Err(CoreError::Validation { field, .. }) if field == "upkeep_budget")
        );
        assert_eq!(
            repo.upkeep_left(&bot, now + WINDOW_MS).await.unwrap(),
            NIGHTLY_INVOCATIONS
        );
    }

    #[tokio::test]
    async fn simultaneous_reservations_cannot_exceed_the_cap() {
        let (_temp, repo, bot) = setup().await;
        let now = 2 * WINDOW_MS;
        for _ in 0..3 {
            repo.reserve_upkeep_at(&bot.id, None, "draft", 1, now)
                .await
                .unwrap();
        }
        let (first, second) = tokio::join!(
            repo.reserve_upkeep_at(&bot.id, None, "test_answer", 1, now),
            repo.reserve_upkeep_at(&bot.id, None, "judge", 1, now),
        );
        assert!(first.is_ok() ^ second.is_ok());
        assert_eq!(repo.upkeep_left(&bot, now).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn nightly_seconds_are_capped_independently_of_slots() {
        let (_temp, repo, bot) = setup().await;
        let now = 2 * WINDOW_MS;
        repo.reserve_upkeep_at(&bot.id, None, "sleep", 600, now)
            .await
            .unwrap();
        repo.reserve_upkeep_at(&bot.id, None, "sleep", 600, now)
            .await
            .unwrap();
        assert!(repo
            .reserve_upkeep_at(&bot.id, None, "test_answer", 300, now)
            .await
            .is_err());
        repo.reserve_upkeep_at(&bot.id, None, "judge", 120, now)
            .await
            .unwrap();
        assert_eq!(repo.upkeep_left(&bot, now).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn weekly_priming_not_counted() {
        let (_temp, repo, bot) = setup().await;
        let now = WINDOW_MS;
        for _ in 0..WEEKLY_INVOCATIONS {
            repo.reserve_upkeep_at(&bot.id, None, WEEKLY_PRIMING, 60, now)
                .await
                .unwrap();
        }
        assert!(repo
            .reserve_upkeep_at(&bot.id, None, WEEKLY_PRIMING, 60, now)
            .await
            .is_err());
        assert_eq!(
            repo.upkeep_left(&bot, now).await.unwrap(),
            NIGHTLY_INVOCATIONS
        );
    }

    #[tokio::test]
    async fn closed_claim_refuses_reservation_without_spending_budget() {
        let (_temp, repo, bot) = setup().await;
        let claim = repo
            .claim_consolidation(&bot.id, SleepTrigger::Manual, std::process::id())
            .await
            .unwrap()
            .unwrap();
        repo.record_upkeep_invocation(&bot.id, Some(&claim.id), "sleep", 600)
            .await
            .unwrap();
        repo.finish_consolidation(&claim.id, SleepState::FailedModel, &SleepFigures::default())
            .await
            .unwrap();
        assert!(repo
            .record_upkeep_invocation(&bot.id, Some(&claim.id), "fix_pass", 300)
            .await
            .is_err());
        assert_eq!(
            repo.upkeep_left(&bot, now_ms()).await.unwrap(),
            NIGHTLY_INVOCATIONS - 1
        );
        let used: i64 =
            sqlx::query_scalar("SELECT invocations_used FROM memory_consolidations WHERE id=?")
                .bind(claim.id)
                .fetch_one(&repo.pool)
                .await
                .unwrap();
        assert_eq!(used, 1);
    }
}
