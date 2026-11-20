//! Use events, skill outcomes and the usage score (spec §4.5, §5.4).
//!
//! A use is: primed into a run, read through the tool, edited by a run, or
//! cited in an answer. Reads by sleep and by the memory test do not count;
//! those callers simply never call [`Repo::record_use`].

use super::index::{scope_of, select_index};
use super::Status;
use crate::db::Repo;
use crate::errors::{CoreError, CoreResult};
use std::collections::BTreeMap;

const DAY_MS: i64 = 86_400_000;
/// Uses older than this do not count towards `ln(1 + uses)`.
pub const USE_WINDOW_DAYS: i64 = 90;

/// What kind of use an event records (`memory_use_events.kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UseKind {
    Primed,
    Read,
    Edited,
    Cited,
}

impl UseKind {
    pub fn as_str(self) -> &'static str {
        match self {
            UseKind::Primed => "primed",
            UseKind::Read => "read",
            UseKind::Edited => "edited",
            UseKind::Cited => "cited",
        }
    }
}

/// How the run that used a skill ended (spec §4.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Outcome {
    Good,
    WeakGood,
    Bad,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Good => "good",
            Outcome::WeakGood => "weak_good",
            Outcome::Bad => "bad",
        }
    }
}

/// Counters of one skill: all-time uses and outcomes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SkillCount {
    pub uses: u32,
    pub good: u32,
    pub weak_good: u32,
    pub bad: u32,
}

/// The counters shown on index lines: per skill its uses and outcomes, per
/// fact topic its number of fact rows (lines with an `f-` id).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillCounters {
    pub skills: BTreeMap<String, SkillCount>,
    pub fact_lines: BTreeMap<String, u32>,
}

/// Spec §5.4, exactly:
/// `importance × ( ln(1 + uses in the last 90 days) + 2 × 0.5^(days since last use / 30) )`.
/// Never used: pass `f64::INFINITY` for `days_since_last_use` (the recency
/// term is then 0).
pub fn score(importance: u8, uses_90d: u32, days_since_last_use: f64) -> f64 {
    let recency = if days_since_last_use.is_finite() {
        2.0 * 0.5f64.powf(days_since_last_use.max(0.0) / 30.0)
    } else {
        0.0
    };
    f64::from(importance) * ((1.0 + f64::from(uses_90d)).ln() + recency)
}

impl Repo {
    /// Finds the scope of an entity: the run's bot when the run is known,
    /// else the one scope that holds this id.
    async fn scope_for_entity(&self, entity_id: &str, run_id: &str) -> CoreResult<String> {
        let bot: Option<(Option<String>,)> =
            sqlx::query_as("SELECT kronbot_id FROM runs WHERE id = ?1")
                .bind(run_id)
                .fetch_optional(&self.pool)
                .await?;
        if let Some((Some(bot),)) = bot {
            return Ok(scope_of(&bot));
        }
        let scopes: Vec<(String,)> =
            sqlx::query_as("SELECT scope FROM memory_entities WHERE id = ?1 ORDER BY scope")
                .bind(entity_id)
                .fetch_all(&self.pool)
                .await?;
        match scopes.as_slice() {
            [(scope,)] => Ok(scope.clone()),
            [] => Err(CoreError::Validation {
                field: "entity_id".into(),
                message: format!("unknown memory entity `{entity_id}`"),
            }),
            _ => Err(CoreError::Validation {
                field: "entity_id".into(),
                message: format!("memory entity `{entity_id}` is in more than one scope"),
            }),
        }
    }

    /// Records one use. A dormant thing becomes active again at once
    /// (spec §5.4: "One use brings it back").
    pub async fn record_use(
        &self,
        entity_id: &str,
        run_id: &str,
        kind: UseKind,
        at: i64,
    ) -> CoreResult<()> {
        let scope = self.scope_for_entity(entity_id, run_id).await?;
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO memory_use_events(scope, entity_id, run_id, kind, at) VALUES (?1, ?2, ?3, ?4, ?5)",
        )
        .bind(&scope)
        .bind(entity_id)
        .bind(run_id)
        .bind(kind.as_str())
        .bind(at)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE memory_entities SET \
               status = CASE WHEN status = 'dormant' THEN 'active' ELSE status END, \
               last_used_at = MAX(COALESCE(last_used_at, ?3), ?3) \
             WHERE scope = ?1 AND id = ?2",
        )
        .bind(&scope)
        .bind(entity_id)
        .bind(at)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Records how a run that used a skill ended.
    pub async fn record_skill_outcome(
        &self,
        skill_id: &str,
        run_id: &str,
        outcome: Outcome,
        at: i64,
    ) -> CoreResult<()> {
        let scope = self.scope_for_entity(skill_id, run_id).await?;
        sqlx::query(
            "INSERT INTO memory_skill_outcomes(scope, skill_id, run_id, outcome, at) VALUES (?1, ?2, ?3, ?4, ?5)",
        )
        .bind(&scope)
        .bind(skill_id)
        .bind(run_id)
        .bind(outcome.as_str())
        .bind(at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The counters shown on index lines for `bot_id`.
    pub async fn skill_counters(&self, bot_id: &str) -> CoreResult<SkillCounters> {
        let scope = scope_of(bot_id);
        let mut counters = SkillCounters::default();
        let uses: Vec<(String, i64)> = sqlx::query_as(
            "SELECT u.entity_id, count(*) FROM memory_use_events u \
             JOIN memory_entities e ON e.scope = u.scope AND e.id = u.entity_id \
             WHERE u.scope = ?1 AND e.kind = 'skill' GROUP BY u.entity_id",
        )
        .bind(&scope)
        .fetch_all(&self.pool)
        .await?;
        for (id, n) in uses {
            counters.skills.entry(id).or_default().uses = n as u32;
        }
        let outcomes: Vec<(String, String, i64)> = sqlx::query_as(
            "SELECT skill_id, outcome, count(*) FROM memory_skill_outcomes \
             WHERE scope = ?1 GROUP BY skill_id, outcome",
        )
        .bind(&scope)
        .fetch_all(&self.pool)
        .await?;
        for (id, outcome, n) in outcomes {
            let c = counters.skills.entry(id).or_default();
            match outcome.as_str() {
                "good" => c.good = n as u32,
                "weak_good" => c.weak_good = n as u32,
                _ => c.bad = n as u32,
            }
        }
        let facts: Vec<(String, i64)> = sqlx::query_as(
            "SELECT entity_id, count(*) FROM memory_facts WHERE scope = ?1 GROUP BY entity_id",
        )
        .bind(&scope)
        .fetch_all(&self.pool)
        .await?;
        for (id, n) in facts {
            counters.fact_lines.insert(id, n as u32);
        }
        Ok(counters)
    }

    /// Recomputes every score of `bot_id` at `now` (epoch ms), then marks
    /// what falls off the index `dormant` and what is on it `active`.
    /// Superseded, retired and archived things keep their status.
    pub async fn recompute_scores(&self, bot_id: &str, now: i64) -> CoreResult<()> {
        let scope = scope_of(bot_id);
        let since = now - USE_WINDOW_DAYS * DAY_MS;
        let rows: Vec<(String, i64, Option<i64>)> = sqlx::query_as(
            "SELECT e.id, \
               (SELECT count(*) FROM memory_use_events u \
                  WHERE u.scope = e.scope AND u.entity_id = e.id AND u.at > ?2 AND u.at <= ?3), \
               (SELECT max(u.at) FROM memory_use_events u \
                  WHERE u.scope = e.scope AND u.entity_id = e.id AND u.at <= ?3) \
             FROM memory_entities e WHERE e.scope = ?1",
        )
        .bind(&scope)
        .bind(since)
        .bind(now)
        .fetch_all(&self.pool)
        .await?;
        let entities = self.list_entities(bot_id, None, true).await?;
        let importance: BTreeMap<&str, u8> = entities
            .iter()
            .map(|e| (e.id.as_str(), e.importance))
            .collect();
        let mut tx = self.pool.begin().await?;
        for (id, uses, last) in &rows {
            let days = match last {
                Some(last) => (now - last) as f64 / DAY_MS as f64,
                None => f64::INFINITY,
            };
            let imp = importance.get(id.as_str()).copied().unwrap_or(1);
            let s = score(imp, *uses as u32, days);
            sqlx::query(
                "UPDATE memory_entities SET score = ?3, last_used_at = ?4 WHERE scope = ?1 AND id = ?2",
            )
            .bind(&scope)
            .bind(id)
            .bind(s)
            .bind(last)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;

        let entities = self.list_entities(bot_id, None, true).await?;
        let counters = self.skill_counters(bot_id).await?;
        let on_index: std::collections::BTreeSet<&str> = select_index(&entities, &counters, now)
            .into_iter()
            .map(|e| e.id.as_str())
            .collect();
        let mut tx = self.pool.begin().await?;
        for e in &entities {
            if !matches!(e.status, Status::Active | Status::Dormant) {
                continue;
            }
            let want = if on_index.contains(e.id.as_str()) {
                Status::Active
            } else {
                Status::Dormant
            };
            if want != e.status {
                sqlx::query("UPDATE memory_entities SET status = ?3 WHERE scope = ?1 AND id = ?2")
                    .bind(&scope)
                    .bind(&e.id)
                    .bind(want.as_str())
                    .execute(&mut *tx)
                    .await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::index::test_support::*;

    #[test]
    fn score_formula_values() {
        // Never used: only the use term, which is ln(1) = 0.
        assert_eq!(score(1, 0, f64::INFINITY), 0.0);
        // Used once, today, normal: ln 2 + 2 × 0.5^0 = 0.693147… + 2.
        assert!((score(1, 1, 0.0) - 2.693_147_180_6).abs() < 1e-9);
        // Rank owner (2), 3 uses, last 30 days ago: 2 × (ln 4 + 2 × 0.5) = 4.772588722.
        assert!((score(2, 3, 30.0) - 4.772_588_722_2).abs() < 1e-9);
        // Pinned (3), 9 uses, last 60 days ago: 3 × (ln 10 + 2 × 0.25) = 8.407755278.
        assert!((score(3, 9, 60.0) - 8.407_755_278_9).abs() < 1e-9);
    }

    #[tokio::test]
    async fn one_use_restores_dormant() {
        let fx = Fixture::new().await;
        let old = "2026-01-01T00:00:00Z";
        let now = ms("2026-11-20T00:00:00Z");
        let mut changed = Vec::new();
        for i in 0..45 {
            let rel = format!("decisions/d{i:02}.md");
            fx.write(
                &rel,
                &fm(
                    &format!("dec-d{i:02}-0000"),
                    "decision",
                    &format!("D {i}"),
                    old,
                    "",
                ),
                "",
            );
            changed.push(rel);
        }
        fx.write(
            "decisions/target.md",
            &fm("dec-target-0000", "decision", "Target", old, ""),
            "",
        );
        changed.push("decisions/target.md".into());
        fx.refresh(&changed, now).await;
        // Everyone else was used once, 200 days ago: a small positive score.
        for i in 0..45 {
            fx.repo
                .record_use(
                    &format!("dec-d{i:02}-0000"),
                    "run-x",
                    UseKind::Read,
                    now - 200 * DAY_MS,
                )
                .await
                .unwrap();
        }
        fx.repo.recompute_scores(&fx.bot.id, now).await.unwrap();
        let t = fx
            .repo
            .get_entity(&fx.bot.id, "dec-target-0000")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(t.status, Status::Dormant);
        assert!(!fx.index().contains("dec-target-0000"));
        // Files are never removed.
        assert!(fx.memory_dir().join("decisions/target.md").exists());

        fx.repo
            .record_use("dec-target-0000", "run-y", UseKind::Read, now)
            .await
            .unwrap();
        let t = fx
            .repo
            .get_entity(&fx.bot.id, "dec-target-0000")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(t.status, Status::Active);
        fx.refresh(&[], now).await;
        let t = fx
            .repo
            .get_entity(&fx.bot.id, "dec-target-0000")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(t.status, Status::Active);
        assert_eq!(t.last_used_at, Some(now));
        assert!(fx.index().contains("dec-target-0000"));
    }
}
