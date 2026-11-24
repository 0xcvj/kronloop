//! The weekly priming check (spec §7.7 "Measuring priming", C33): 6
//! sampled questions, each asked twice (with and without the primed
//! block), one question per invocation of at most 60 s: at most 12
//! invocations, from its own weekly budget of 12, never from the nightly 4.
//! After four weeks with a clear result it drops to once a month.
//!
//! This module plans the check and keeps its books; the invocations are
//! made elsewhere (phase `weekly_priming`).

use super::grade::Grade;
use super::questions::{ensure_layout2, Category, Origin, Phase, Question, CURRENT_STATE};
use crate::db::Repo;
use crate::errors::CoreResult;
use crate::kronbot::Kronbot;
use crate::memory::prime::PRIMED_CAP;
use crate::memory::sleep::now_ms;
use crate::paths::Dirs;
use serde::{Deserialize, Serialize};

/// Questions per check.
pub const PRIMING_QUESTIONS: usize = 6;
/// Invocations per week, the check's own budget.
pub const WEEKLY_INVOCATIONS: i64 = 12;
/// Timeout of one invocation.
pub const PRIMING_TIMEOUT_SEC: u64 = 60;
/// Weeks of the same clear result before the check drops to monthly.
pub const CLEAR_WEEKS: usize = 4;
/// Priming "helps" when it adds at least this many points of accuracy.
pub const HELPS_POINTS: f64 = 10.0;
const DAY_MS: i64 = 86_400_000;
/// The weekly interval.
pub const WEEK_MS: i64 = 7 * DAY_MS;
/// The monthly interval, in whole weeks so it stays on the same weekday.
pub const MONTH_MS: i64 = 28 * DAY_MS;

/// The fixed prompt of one priming-check invocation.
pub const PRIMING_PROMPT: &str = "\
Answer the one question below from your memory. Do not change, create or delete any file.
Answer briefly: one or two sentences, with the dates, names and numbers that matter.
If the answer is not in your memory, write exactly: I don't know.
";

/// One planned invocation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PrimingInvocation {
    pub question_id: String,
    /// With the primed block (true) or without (false).
    pub primed: bool,
    pub prompt: String,
    pub timeout_sec: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PrimingCheckPlan {
    pub questions: Vec<Question>,
    /// Two per question, primed first; never more than the week's budget left.
    pub invocations: Vec<PrimingInvocation>,
}

/// One graded answer of the check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrimingResult {
    pub question_id: String,
    pub primed: bool,
    pub grade: Grade,
    /// Tool calls, when the runtime reports them.
    pub tool_calls: Option<i64>,
}

/// What one check showed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrimingVerdict {
    /// Priming adds at least 10 points of accuracy.
    Helps,
    /// Priming adds nothing (or costs accuracy).
    NoHelp,
    Unclear,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ArmSummary {
    pub passed: i64,
    pub total: i64,
    pub tool_calls: Option<i64>,
}

impl ArmSummary {
    pub fn accuracy(&self) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            100.0 * self.passed as f64 / self.total as f64
        }
    }
}

/// Stored as the `per_category` JSON of the check's `memory_test_runs` row.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PrimingSummary {
    pub with: ArmSummary,
    pub without: ArmSummary,
    pub verdict: PrimingVerdict,
}

fn arm(results: &[PrimingResult], primed: bool) -> ArmSummary {
    let mine: Vec<&PrimingResult> = results.iter().filter(|r| r.primed == primed).collect();
    let calls: Vec<i64> = mine.iter().filter_map(|r| r.tool_calls).collect();
    ArmSummary {
        passed: mine.iter().filter(|r| r.grade == Grade::Pass).count() as i64,
        total: mine.len() as i64,
        tool_calls: (!calls.is_empty()).then(|| calls.iter().sum()),
    }
}

fn verdict(with: &ArmSummary, without: &ArmSummary) -> PrimingVerdict {
    if with.total == 0 || without.total == 0 {
        return PrimingVerdict::Unclear;
    }
    let gain = with.accuracy() - without.accuracy();
    if gain >= HELPS_POINTS {
        PrimingVerdict::Helps
    } else if gain <= 0.0 {
        PrimingVerdict::NoHelp
    } else {
        PrimingVerdict::Unclear
    }
}

fn question_prompt(block: Option<&str>, q: &Question) -> String {
    let mut out = String::from(PRIMING_PROMPT);
    if let Some(block) = block.filter(|b| !b.trim().is_empty()) {
        out.push_str("\nWhat memory loaded for this question:\n");
        out.push_str(block.trim_end());
        out.push('\n');
    }
    out.push_str(&format!("\nQuestion: {}\n", q.text.trim()));
    out
}

impl Repo {
    /// Weekly-priming invocations reserved in the 7 days before `now`.
    async fn weekly_priming_used(&self, bot_id: &str, now: i64) -> CoreResult<i64> {
        Ok(sqlx::query_scalar(
            "SELECT count(*) FROM memory_upkeep_invocations WHERE bot_id = ?1 \
             AND kind = 'weekly_priming' AND started_at > ?2 AND started_at <= ?3",
        )
        .bind(bot_id)
        .bind(now - WEEK_MS)
        .bind(now)
        .fetch_one(&self.pool)
        .await?)
    }

    /// Plans this week's check: 6 evidence-bearing questions (owner first,
    /// rotating by week), each asked with and without its primed block.
    /// Never more invocations than the week's budget has left. Reads the
    /// memory folder like a run would, but records no use event.
    pub async fn plan_priming_check(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
        now: i64,
    ) -> CoreResult<PrimingCheckPlan> {
        ensure_layout2(bot)?;
        let left = (WEEKLY_INVOCATIONS - self.weekly_priming_used(&bot.id, now).await?).max(0);
        let mut pool: Vec<Question> = self
            .list_test_questions(&bot.id, Some("active"))
            .await?
            .into_iter()
            .filter(|q| {
                q.category != Category::Abstention
                    && q.seeded_kind.as_deref() != Some(CURRENT_STATE)
                    && !q.evidence.is_empty()
            })
            .collect();
        pool.sort_by_key(|q| (q.origin != Origin::Owner, q.created_at, q.id.clone()));
        let n = PRIMING_QUESTIONS.min((left / 2) as usize).min(pool.len());
        let start = if pool.is_empty() {
            0
        } else {
            ((now / WEEK_MS) as usize * PRIMING_QUESTIONS) % pool.len()
        };
        let questions: Vec<Question> = (0..n)
            .map(|i| pool[(start + i) % pool.len()].clone())
            .collect();
        let mut invocations = Vec::with_capacity(n * 2);
        for q in &questions {
            let block: String = self
                .prime(dirs, bot, None, &q.text, PRIMED_CAP)
                .await?
                .into_iter()
                .map(|p| p.text)
                .collect::<Vec<_>>()
                .join("\n");
            for primed in [true, false] {
                invocations.push(PrimingInvocation {
                    question_id: q.id.clone(),
                    primed,
                    prompt: question_prompt(primed.then_some(block.as_str()), q),
                    timeout_sec: PRIMING_TIMEOUT_SEC,
                });
            }
        }
        Ok(PrimingCheckPlan {
            questions,
            invocations,
        })
    }

    /// Stores one check: a `memory_test_runs` row with phase
    /// `weekly_priming`, the summary as its `per_category` JSON and the
    /// accuracy with priming as its weighted score.
    pub async fn record_priming_check(
        &self,
        bot: &Kronbot,
        results: &[PrimingResult],
        duration_ms: Option<i64>,
    ) -> CoreResult<PrimingSummary> {
        ensure_layout2(bot)?;
        let with = arm(results, true);
        let without = arm(results, false);
        let summary = PrimingSummary {
            with,
            without,
            verdict: verdict(&with, &without),
        };
        sqlx::query(
            "INSERT INTO memory_test_runs(id, bot_id, consolidation_id, phase, per_category, \
               weighted_score, duration_ms, created_at) VALUES (?1, ?2, NULL, ?3, ?4, ?5, ?6, ?7)",
        )
        .bind(uuid::Uuid::now_v7().to_string())
        .bind(&bot.id)
        .bind(Phase::WeeklyPriming.as_str())
        .bind(serde_json::to_string(&summary).unwrap_or_else(|_| "{}".into()))
        .bind(with.accuracy())
        .bind(duration_ms)
        .bind(now_ms())
        .execute(&self.pool)
        .await?;
        Ok(summary)
    }

    /// The stored checks, newest first, with their time (epoch ms).
    pub async fn priming_history(
        &self,
        bot_id: &str,
        limit: i64,
    ) -> CoreResult<Vec<(i64, PrimingSummary)>> {
        let rows: Vec<(i64, String)> = sqlx::query_as(
            "SELECT created_at, per_category FROM memory_test_runs WHERE bot_id = ?1 \
             AND phase = 'weekly_priming' ORDER BY created_at DESC, id DESC LIMIT ?2",
        )
        .bind(bot_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|(at, json)| serde_json::from_str(&json).ok().map(|s| (at, s)))
            .collect())
    }

    /// The last four checks gave the same clear result (`Helps` or `NoHelp`).
    pub async fn priming_result_clear(&self, bot_id: &str) -> CoreResult<Option<PrimingVerdict>> {
        let last = self.priming_history(bot_id, CLEAR_WEEKS as i64).await?;
        if last.len() < CLEAR_WEEKS {
            return Ok(None);
        }
        let first = last[0].1.verdict;
        let same = last.iter().all(|(_, s)| s.verdict == first);
        Ok((same && first != PrimingVerdict::Unclear).then_some(first))
    }

    /// Is the check due? Weekly; once a month after four weeks with a
    /// clear result. Never for layout 1 bots.
    pub async fn priming_check_due(&self, bot: &Kronbot, now: i64) -> CoreResult<bool> {
        if bot.memory_layout != 2 {
            return Ok(false);
        }
        let Some((last, _)) = self.priming_history(&bot.id, 1).await?.into_iter().next() else {
            return Ok(true);
        };
        let interval = if self.priming_result_clear(&bot.id).await?.is_some() {
            MONTH_MS
        } else {
            WEEK_MS
        };
        Ok(now < last || now - last >= interval)
    }
}

#[cfg(test)]
mod tests {
    use super::super::layer1::tests::with_owner_questions;
    use super::super::questions::NewQuestion;
    use super::*;

    async fn add_questions(fx: &crate::memory::index::test_support::Fixture, n: usize) {
        for i in 0..n {
            fx.repo
                .store_question(
                    &fx.bot.id,
                    NewQuestion {
                        category: Category::SingleFact,
                        tags: vec![],
                        lang: "en".into(),
                        text: format!("Is the Telegram decision {i} still the plan?"),
                        answer: "Yes, Telegram.".into(),
                        key_terms: vec!["Telegram".into()],
                        evidence: vec![("dec-telegram-first-3c1a".into(), String::new())],
                        origin: Origin::Sleep,
                        seeded_kind: None,
                        paraphrase_of: None,
                    },
                    now_ms(),
                )
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    async fn priming_check_is_12_invocations_max() {
        let fx = with_owner_questions().await;
        add_questions(&fx, 10).await;
        let now = now_ms();
        let uses: i64 = sqlx::query_scalar("SELECT count(*) FROM memory_use_events")
            .fetch_one(&fx.repo.pool)
            .await
            .unwrap();
        let plan = fx
            .repo
            .plan_priming_check(&fx.dirs, &fx.bot, now)
            .await
            .unwrap();
        assert_eq!(plan.questions.len(), PRIMING_QUESTIONS);
        assert_eq!(plan.invocations.len(), 12);
        assert!(plan.invocations.iter().all(|i| i.timeout_sec <= 60));
        for q in &plan.questions {
            let mine: Vec<_> = plan
                .invocations
                .iter()
                .filter(|i| i.question_id == q.id)
                .collect();
            assert_eq!(mine.len(), 2, "each question twice");
            assert!(mine[0].primed && !mine[1].primed);
            assert!(mine[1].prompt.ends_with(&format!("Question: {}\n", q.text)));
            assert!(!mine[1].prompt.contains("What memory loaded"));
        }
        // The decision is primed by FTS for the Telegram questions.
        assert!(plan
            .invocations
            .iter()
            .any(|i| i.primed && i.prompt.contains("What memory loaded")));
        let after: i64 = sqlx::query_scalar("SELECT count(*) FROM memory_use_events")
            .fetch_one(&fx.repo.pool)
            .await
            .unwrap();
        assert_eq!(uses, after, "planning records no use event");
        // Four invocations already used this week: only 8 are planned.
        for _ in 0..4 {
            fx.repo
                .record_upkeep_invocation(&fx.bot.id, None, "weekly_priming", 60)
                .await
                .unwrap();
        }
        let plan = fx
            .repo
            .plan_priming_check(&fx.dirs, &fx.bot, now_ms())
            .await
            .unwrap();
        assert_eq!(plan.invocations.len(), 8);
        // The budget is spent: nothing is planned.
        for _ in 0..8 {
            fx.repo
                .record_upkeep_invocation(&fx.bot.id, None, "weekly_priming", 60)
                .await
                .unwrap();
        }
        assert!(fx
            .repo
            .record_upkeep_invocation(&fx.bot.id, None, "weekly_priming", 60)
            .await
            .is_err());
        let plan = fx
            .repo
            .plan_priming_check(&fx.dirs, &fx.bot, now_ms())
            .await
            .unwrap();
        assert!(plan.invocations.is_empty());
    }

    #[tokio::test]
    async fn priming_check_drops_to_monthly_after_four_clear_weeks() {
        let fx = with_owner_questions().await;
        let results = |with_pass: bool| -> Vec<PrimingResult> {
            (0..6)
                .flat_map(|i| {
                    [
                        PrimingResult {
                            question_id: format!("q{i}"),
                            primed: true,
                            grade: if with_pass { Grade::Pass } else { Grade::Fail },
                            tool_calls: Some(1),
                        },
                        PrimingResult {
                            question_id: format!("q{i}"),
                            primed: false,
                            grade: Grade::Fail,
                            tool_calls: Some(3),
                        },
                    ]
                })
                .collect()
        };
        assert!(fx.repo.priming_check_due(&fx.bot, now_ms()).await.unwrap());
        let s = fx
            .repo
            .record_priming_check(&fx.bot, &results(true), Some(1_000))
            .await
            .unwrap();
        assert_eq!(s.verdict, PrimingVerdict::Helps);
        assert_eq!(
            (s.with.passed, s.with.total, s.with.tool_calls),
            (6, 6, Some(6))
        );
        assert_eq!(s.without.tool_calls, Some(18));
        let last = now_ms();
        assert!(!fx
            .repo
            .priming_check_due(&fx.bot, last + DAY_MS)
            .await
            .unwrap());
        assert!(fx
            .repo
            .priming_check_due(&fx.bot, last + WEEK_MS)
            .await
            .unwrap());
        for _ in 0..3 {
            fx.repo
                .record_priming_check(&fx.bot, &results(true), None)
                .await
                .unwrap();
        }
        assert_eq!(
            fx.repo.priming_result_clear(&fx.bot.id).await.unwrap(),
            Some(PrimingVerdict::Helps)
        );
        let last = now_ms();
        assert!(!fx
            .repo
            .priming_check_due(&fx.bot, last + WEEK_MS)
            .await
            .unwrap());
        assert!(fx
            .repo
            .priming_check_due(&fx.bot, last + MONTH_MS)
            .await
            .unwrap());
        // A different result breaks the run of clear weeks.
        fx.repo
            .record_priming_check(&fx.bot, &results(false), None)
            .await
            .unwrap();
        assert_eq!(
            fx.repo.priming_result_clear(&fx.bot.id).await.unwrap(),
            None
        );
    }
}
