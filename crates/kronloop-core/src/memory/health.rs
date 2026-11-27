//! Memory health (spec §12.6, §13): one summary per bot, the status bar's
//! Memory segment, and the collision warning when two jobs of one bot will
//! often wait for each other (spec §6.5).
//!
//! Levels in M1: `Error` while the bot is quarantined; `Warn` on more than
//! 40 pending notes, any knowledge file over its limit, any review item
//! (proposal, held edit, suspect revision) older than 7 days, the legacy
//! `MEMORY.md` block still loaded, or a run manifest open for over a day.
//!
//! M2 adds the sleep levels of spec §7.6 for layout 2 bots with memory on
//! (see [`SleepHealth`]), the test score trend, and two recommendations that
//! never raise the level: embeddings (spec §8.5, C44: recommended, never
//! enabled here) and "priming does not help" (spec §7.7).

use super::limits::limit;
use super::manifest;
use super::notes::bot_scope;
use crate::db::Repo;
use crate::health::{Level, Segment};
use crate::kronbot::Kronbot;
use crate::paths::Dirs;
use crate::CoreResult;
use chrono::{TimeZone, Utc};
use serde::Serialize;

const DAY_MS: i64 = 86_400_000;
/// More pending notes than this is a warning.
pub const PENDING_NOTES_WARN: i64 = 40;
/// A review item older than this is a warning.
pub const REVIEW_ITEM_WARN_MS: i64 = 7 * DAY_MS;
/// A run manifest open longer than this is a warning.
pub const OPEN_MANIFEST_WARN_MS: i64 = DAY_MS;

/// The health line of a put-back whose retries stopped. The desktop shows a
/// Try again button next to a line with this start.
pub const PUT_BACK_FAILED_PREFIX: &str = "put-back failed";

pub fn put_back_failed_line(file: &str, slug: &str) -> String {
    format!(
        "{PUT_BACK_FAILED_PREFIX} {} times for {file}; fix its permissions, then press Try again (or run `kronloopctl memory recover --bot {slug}`)",
        manifest::MAX_PUT_BACK_FAILURES
    )
}
/// The health line of a layout 2 bot without its sleep schedule.
pub const SLEEP_SCHEDULE_MISSING: &str = "no sleep schedule — install it";
/// How far ahead `job_collisions` looks.
pub const COLLISION_WINDOW_MS: i64 = 7 * DAY_MS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BotMemoryHealth {
    pub bot_id: String,
    pub slug: String,
    pub level: Level,
    /// One plain sentence per finding, worst first.
    pub lines: Vec<String>,
    pub pending_notes: i64,
    pub over_limit_files: i64,
    /// Open proposals (held edits included) and suspect revisions not yet cleared.
    pub review_items: i64,
    pub quarantined: bool,
    pub legacy_block: bool,
    /// `standard` or `strict` ("Edits by this bot" on the Memory tab).
    pub trust_policy: String,
    /// A layout 2 bot with memory on has no sleep job (or the host no
    /// due-check job): it never sleeps on its own until it is installed.
    pub sleep_schedule_missing: bool,
}

/// Two fire times of the same bot that start inside each other's timeout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Collision {
    /// The other job's id.
    pub other_job: String,
    /// The first colliding fire time of the job asked about (epoch ms).
    pub at: i64,
    /// How long the two runs' timeout windows overlap then, in seconds.
    pub overlap_sec: i64,
}

fn rank(level: &Level) -> u8 {
    match level {
        Level::Ok => 0,
        Level::Warn => 1,
        Level::Error => 2,
    }
}

/// The worst level across bots. The detail names every quarantined bot
/// ("<slug> is quarantined: <reason>"), else the bots that need a look.
pub fn memory_segment(all: &[BotMemoryHealth]) -> Segment {
    let worst = all
        .iter()
        .map(|h| h.level.clone())
        .max_by_key(rank)
        .unwrap_or(Level::Ok);
    match worst {
        Level::Ok => Segment {
            level: Level::Ok,
            label: "Memory".into(),
            detail: None,
        },
        Level::Error => {
            // Quarantined bots first, then bots with a failed check.
            let mut names: Vec<String> = all
                .iter()
                .filter(|h| h.quarantined)
                .map(|h| match h.lines.first() {
                    Some(line) => format!("{} {line}", h.slug),
                    None => format!("{} is quarantined", h.slug),
                })
                .collect();
            names.extend(
                all.iter()
                    .filter(|h| !h.quarantined && h.level == Level::Error)
                    .map(|h| format!("{}: {}", h.slug, h.lines.join(", "))),
            );
            Segment {
                level: Level::Error,
                label: if all.iter().any(|h| h.quarantined) {
                    "Memory: bot quarantined".into()
                } else {
                    "Memory: a check failed".into()
                },
                detail: Some(names.join("; ")),
            }
        }
        Level::Warn => {
            let names: Vec<String> = all
                .iter()
                .filter(|h| h.level == Level::Warn)
                .map(|h| format!("{}: {}", h.slug, h.lines.join(", ")))
                .collect();
            Segment {
                level: Level::Warn,
                label: "Memory needs a look".into(),
                detail: Some(names.join("; ")),
            }
        }
    }
}

/// Fire times of `cron` in `[from, to)`, epoch ms.
fn fires(cron: &str, from: i64, to: i64) -> Vec<i64> {
    let mut out = Vec::new();
    let Some(mut t) = Utc.timestamp_millis_opt(from - 1).single() else {
        return out;
    };
    while let Ok(next) = crate::cron::next_fire_after(cron, t) {
        let ms = next.timestamp_millis();
        if ms >= to {
            break;
        }
        out.push(ms);
        t = next;
    }
    out
}

/// The first pair (a from `mine`, b from `theirs`) where one starts inside
/// the other's timeout window. Both lists are sorted.
fn first_overlap(mine: &[i64], my_ms: i64, theirs: &[i64], their_ms: i64) -> Option<(i64, i64)> {
    for &a in mine {
        // Candidates: b in (a - their_ms, a + my_ms).
        let start = theirs.partition_point(|&b| b <= a - their_ms);
        if let Some(&b) = theirs.get(start) {
            if b < a + my_ms {
                let overlap = (a + my_ms).min(b + their_ms) - a.max(b);
                return Some((a, overlap / 1000));
            }
        }
    }
    None
}

/// Sleep levels of spec §7.6.
pub const OVERDUE_WARN_MS: i64 = 36 * 3_600_000;
pub const OVERDUE_ERROR_MS: i64 = 72 * 3_600_000;
pub const FAILURES_ERROR: i64 = 3;
pub const HELD_ERROR_MS: i64 = 7 * DAY_MS;
/// Nights of test scores kept in the trend.
pub const TREND_NIGHTS: i64 = 14;
/// The embeddings gate of spec §8.5.
pub const EMBEDDINGS_MIN_QUESTIONS: usize = 30;
pub const EMBEDDINGS_FTS_BELOW: f64 = 0.80;
pub const EMBEDDINGS_ORIGINALS_AT_LEAST: f64 = 0.95;

/// What the embeddings gate measured (spec §8.5). Health recommends; it
/// never enables anything and never downloads anything (C44).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EmbeddingsAdvice {
    /// `paraphrase` / `cross_language` questions with a known original.
    pub questions: usize,
    /// FTS recall@5 of those questions (0–1).
    pub fts_recall: f64,
    /// FTS recall@5 of their originals (0–1).
    pub originals_recall: f64,
    pub recommend: bool,
}

/// The sleep part of a bot's health (spec §7.6), for layout 2 bots with
/// memory on. "Overdue" is wall-clock time since the last good sleep (or
/// since the first sleep row when none was good yet); host-up time is not
/// recorded anywhere.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SleepHealth {
    /// Epoch ms.
    pub last_good_sleep: Option<i64>,
    pub failures_in_a_row: i64,
    pub overdue_ms: Option<i64>,
    pub held_over_7_days: i64,
    /// Weighted layer 1 scores of the last nights' "after" tests, oldest first.
    pub score_trend: Vec<f64>,
    pub score_down_two_nights: bool,
    pub embeddings: Option<EmbeddingsAdvice>,
    /// Four clear weekly checks said priming does not help.
    pub priming_no_help: bool,
    pub errors: Vec<String>,
    pub warns: Vec<String>,
    /// Recommendations: shown, never raise the level.
    pub notes: Vec<String>,
}

fn hours(ms: i64) -> i64 {
    ms / 3_600_000
}

impl Repo {
    /// The sleep part of a bot's health. Reads only.
    pub async fn sleep_health(&self, bot: &Kronbot, now: i64) -> CoreResult<SleepHealth> {
        let mut h = SleepHealth::default();
        if bot.memory_layout != 2 || !bot.memory_enabled {
            return Ok(h);
        }
        let rows: Vec<(String, i64, Option<i64>)> = sqlx::query_as(
            "SELECT state, started_at, ended_at FROM memory_consolidations WHERE bot_id = ?1 \
             ORDER BY started_at DESC, id DESC",
        )
        .bind(&bot.id)
        .fetch_all(&self.pool)
        .await?;
        // In mechanical mode the model part is paused, so a mechanical night
        // says nothing about the model: only a `completed` sleep ends the run
        // of failures (the rule of the mode switch). In full mode a
        // mechanical night is a quiet, healthy night and resets it.
        let mechanical = self.sleep_settings(&bot.id).await?.consolidation_mode
            == crate::memory::settings::ConsolidationMode::Mechanical;
        for (state, _, _) in &rows {
            match state.as_str() {
                "completed" => break,
                "completed_mechanical" if !mechanical => break,
                "failed_model" | "failed" | "reverted_by_test" => h.failures_in_a_row += 1,
                _ => {}
            }
        }
        h.last_good_sleep = rows
            .iter()
            .filter(|(s, _, _)| s == "completed" || s == "completed_mechanical")
            .map(|(_, start, end)| end.unwrap_or(*start))
            .max();
        let since = h
            .last_good_sleep
            .or_else(|| rows.iter().map(|(_, start, _)| *start).min());
        h.overdue_ms = since.map(|t| (now - t).max(0));
        h.held_over_7_days = rows
            .iter()
            .filter(|(s, start, _)| s == "held" && *start < now - HELD_ERROR_MS)
            .count() as i64;
        let pending: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM memory_notes WHERE target_scope=? AND state='pending'",
        )
        .bind(bot_scope(&bot.id))
        .fetch_one(&self.pool)
        .await?;

        if h.failures_in_a_row >= FAILURES_ERROR {
            h.errors
                .push(format!("{} sleep failures in a row", h.failures_in_a_row));
        } else if h.failures_in_a_row > 0 {
            h.warns.push(format!(
                "{} sleep failure{} in a row",
                h.failures_in_a_row,
                if h.failures_in_a_row == 1 { "" } else { "s" }
            ));
        }
        if mechanical {
            let line = "the model part of sleep is paused: mechanical mode";
            let model_failures = self.consecutive_model_failures(&bot.id).await?;
            if model_failures >= FAILURES_ERROR {
                h.errors.push(format!(
                    "{line} after {model_failures} model failures since the last completed sleep"
                ));
            } else {
                h.warns.push(line.to_string());
            }
        }
        match h.overdue_ms {
            Some(o) if o > OVERDUE_ERROR_MS => h.errors.push(format!(
                "sleep overdue: {} h since the last good sleep",
                hours(o)
            )),
            Some(o) if o > OVERDUE_WARN_MS && pending > 0 => h.warns.push(format!(
                "sleep overdue: {} h since the last good sleep, {pending} notes waiting",
                hours(o)
            )),
            _ => {}
        }
        if h.held_over_7_days > 0 {
            h.errors.push(format!(
                "{} held sleep{} older than 7 days",
                h.held_over_7_days,
                if h.held_over_7_days == 1 { "" } else { "s" }
            ));
        }

        let mut trend: Vec<f64> = sqlx::query_scalar(
            "SELECT weighted_score FROM memory_test_runs WHERE bot_id = ?1 AND phase = 'after' \
             AND weighted_score IS NOT NULL ORDER BY created_at DESC, id DESC LIMIT ?2",
        )
        .bind(&bot.id)
        .bind(TREND_NIGHTS)
        .fetch_all(&self.pool)
        .await?;
        trend.reverse();
        let n = trend.len();
        h.score_down_two_nights =
            n >= 3 && trend[n - 1] < trend[n - 2] && trend[n - 2] < trend[n - 3];
        if h.score_down_two_nights {
            h.warns.push(format!(
                "test score down two nights in a row ({:.0} → {:.0} → {:.0})",
                trend[n - 3],
                trend[n - 2],
                trend[n - 1]
            ));
        }
        h.score_trend = trend;

        let advice = self.embeddings_advice(bot).await?;
        if let Some(a) = advice.as_ref().filter(|a| a.recommend) {
            h.notes.push(format!(
                "embeddings recommended: FTS finds {:.0}% of {} reworded or Dutch questions, {:.0}% of their originals",
                a.fts_recall * 100.0,
                a.questions,
                a.originals_recall * 100.0
            ));
        }
        h.embeddings = advice;
        if self.priming_result_clear(&bot.id).await?
            == Some(crate::memory::test::priming_check::PrimingVerdict::NoHelp)
        {
            h.priming_no_help = true;
            h.notes
                .push("priming did not help in the last four weekly checks".into());
        }
        Ok(h)
    }

    /// The embeddings gate (spec §8.5), measured live with FTS on the bot's
    /// active `paraphrase` / `cross_language` questions that name their
    /// original. `None` below 30 such questions.
    pub async fn embeddings_advice(&self, bot: &Kronbot) -> CoreResult<Option<EmbeddingsAdvice>> {
        let questions = self.list_test_questions(&bot.id, Some("active")).await?;
        let tagged: Vec<_> = questions
            .iter()
            .filter(|q| {
                q.tags
                    .iter()
                    .any(|t| t == "paraphrase" || t == "cross_language")
                    && !q.evidence.is_empty()
            })
            .filter_map(|q| {
                let of = q.paraphrase_of.as_deref()?;
                let original = questions.iter().find(|o| o.id == of)?.clone();
                Some((q, original))
            })
            .collect();
        if tagged.len() < EMBEDDINGS_MIN_QUESTIONS {
            return Ok(None);
        }
        let mut found = 0.0;
        let mut found_original = 0.0;
        for (q, original) in &tagged {
            found += self.fts_recall_at_5(&bot.id, q).await?;
            found_original += self.fts_recall_at_5(&bot.id, original).await?;
        }
        let n = tagged.len() as f64;
        let fts_recall = found / n;
        let originals_recall = found_original / n;
        Ok(Some(EmbeddingsAdvice {
            questions: tagged.len(),
            fts_recall,
            originals_recall,
            recommend: fts_recall < EMBEDDINGS_FTS_BELOW
                && originals_recall >= EMBEDDINGS_ORIGINALS_AT_LEAST,
        }))
    }

    /// Share of `q`'s evidence ids that FTS returns in the top 5 for its text.
    async fn fts_recall_at_5(
        &self,
        bot_id: &str,
        q: &crate::memory::test::Question,
    ) -> CoreResult<f64> {
        let hits: Vec<String> = self
            .fts_search(bot_id, &q.text, &[], 5)
            .await?
            .into_iter()
            .map(|h| h.entity_id)
            .collect();
        let ids = q.evidence_ids();
        if ids.is_empty() {
            return Ok(1.0);
        }
        Ok(ids.iter().filter(|id| hits.contains(id)).count() as f64 / ids.len() as f64)
    }
}

impl Repo {
    async fn bot_memory_health(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
        now: i64,
    ) -> CoreResult<BotMemoryHealth> {
        let mut errors = Vec::new();
        let mut warns = Vec::new();
        let quarantined = bot.quarantined_at.is_some();
        if quarantined {
            errors.push(format!(
                "is quarantined: {}",
                bot.quarantine_reason
                    .as_deref()
                    .unwrap_or("no reason given")
            ));
        } else {
            // Spec §12.6, C80: one failed check puts health at Error until
            // the check passes again (or a repeat quarantines the bot).
            for (trigger, n) in self.strikes(&bot.id).await? {
                if n > 0 {
                    errors.push(format!(
                        "{trigger} check failed once; a repeat quarantines this bot"
                    ));
                }
            }
        }
        let pending_notes: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM memory_notes WHERE target_scope=? AND state='pending'",
        )
        .bind(bot_scope(&bot.id))
        .fetch_one(&self.pool)
        .await?;
        if pending_notes > PENDING_NOTES_WARN {
            warns.push(format!("{pending_notes} pending notes"));
        }
        let over_limit_files = self
            .list_entities(&bot.id, None, false)
            .await?
            .iter()
            .filter(|e| e.chars > limit(e.kind).chars as i64)
            .count() as i64;
        if over_limit_files > 0 {
            warns.push(format!("{over_limit_files} files over their limit"));
        }
        let (proposals, old_proposals): (i64, i64) = sqlx::query_as(
            "SELECT count(*), coalesce(sum(created_at < ?2), 0) FROM memory_proposals WHERE kronbot_id=?1 AND state='proposed'",
        )
        .bind(&bot.id)
        .bind(now - REVIEW_ITEM_WARN_MS)
        .fetch_one(&self.pool)
        .await?;
        let (suspects, old_suspects): (i64, i64) = sqlx::query_as(
            "SELECT count(*), coalesce(sum(created_at < ?2), 0) FROM kronbot_memory_revisions WHERE kronbot_id=?1 AND suspect != '[]' AND trust_cleared_at IS NULL AND purged_at IS NULL",
        )
        .bind(&bot.id)
        .bind(now - REVIEW_ITEM_WARN_MS)
        .fetch_one(&self.pool)
        .await?;
        let review_items = proposals + suspects;
        let old = old_proposals + old_suspects;
        if old > 0 {
            warns.push(format!("{old} review items older than 7 days"));
        }
        let settings = self.memory_settings(&bot.id).await?;
        let legacy_block = settings.legacy_block;
        if legacy_block {
            warns.push("the legacy MEMORY.md block is still loaded".into());
        }
        let open = manifest::list_open(dirs, &bot.id)?;
        // Retries stopped after three failed put-backs: one line per file.
        for m in open.iter().filter(|m| m.put_back_capped()) {
            for file in &m.unresolved {
                errors.push(put_back_failed_line(file, &bot.slug));
            }
        }
        let stale = open
            .iter()
            .filter(|m| m.runner_started_at < now - OPEN_MANIFEST_WARN_MS)
            .count();
        if stale > 0 {
            warns.push(format!("{stale} run manifests open for more than a day"));
        }
        let sleep_schedule_missing = bot.memory_enabled && self.sleep_schedule_missing(bot).await?;
        if sleep_schedule_missing {
            warns.push(SLEEP_SCHEDULE_MISSING.into());
        }
        // Sleep and test pause while a bot is quarantined, so overdue and
        // failure counts would only repeat the quarantine.
        let mut notes = Vec::new();
        if !quarantined {
            let sleep = self.sleep_health(bot, now).await?;
            errors.extend(sleep.errors);
            warns.extend(sleep.warns);
            notes.extend(sleep.notes);
        }
        let level = if !errors.is_empty() {
            Level::Error
        } else if !warns.is_empty() {
            Level::Warn
        } else {
            Level::Ok
        };
        errors.extend(warns);
        errors.extend(notes);
        Ok(BotMemoryHealth {
            bot_id: bot.id.clone(),
            slug: bot.slug.clone(),
            level,
            lines: errors,
            pending_notes,
            over_limit_files,
            review_items,
            quarantined,
            legacy_block,
            trust_policy: settings.trust_policy.as_str().into(),
            sleep_schedule_missing,
        })
    }

    /// Health of one bot (id or slug) or of every bot.
    pub async fn memory_health(
        &self,
        dirs: &Dirs,
        bot_id: Option<&str>,
        now: i64,
    ) -> CoreResult<Vec<BotMemoryHealth>> {
        let bots = match bot_id {
            Some(id) => vec![self.get_kronbot(id).await?],
            None => self.list_kronbots().await?,
        };
        let mut out = Vec::with_capacity(bots.len());
        for bot in &bots {
            out.push(self.bot_memory_health(dirs, bot, now).await?);
        }
        Ok(out)
    }

    /// Next fire times of `job_id` over 7 days against its bot's other
    /// enabled jobs. One entry per other job that will start inside this
    /// job's timeout, or this job inside its. A job with no bot has none.
    pub async fn job_collisions(&self, job_id: &str, now: i64) -> CoreResult<Vec<Collision>> {
        let job = self.get_job(job_id).await?;
        let Some(bot_id) = job.kronbot_id.as_deref() else {
            return Ok(vec![]);
        };
        let end = now + COLLISION_WINDOW_MS;
        let mine = fires(&job.cron, now, end);
        let my_ms = job.timeout_sec.max(0) * 1000;
        let mut out = Vec::new();
        for other in self.list_jobs(false).await? {
            if other.id == job.id
                || !other.enabled
                || other.deleted_at.is_some()
                || other.kronbot_id.as_deref() != Some(bot_id)
            {
                continue;
            }
            let theirs = fires(&other.cron, now, end);
            if let Some((at, overlap_sec)) =
                first_overlap(&mine, my_ms, &theirs, other.timeout_sec.max(0) * 1000)
            {
                out.push(Collision {
                    other_job: other.id,
                    at,
                    overlap_sec,
                });
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::JobPatch;
    use crate::kronbot::Kronbot;
    use crate::memory::index::test_support::Fixture;
    use crate::memory::notes::{NewNote, NoteKind, NoteOrigin};
    use crate::memory::quarantine::tests::{bot_job, FakeInstaller};
    use crate::memory::{Author, Rank, Trust};

    // 2025-11-16 00:00 UTC.
    const NOW: i64 = 1_763_251_200_000;

    fn health(slug: &str, level: Level, quarantined: bool, lines: &[&str]) -> BotMemoryHealth {
        BotMemoryHealth {
            bot_id: format!("id-{slug}"),
            slug: slug.into(),
            level,
            lines: lines.iter().map(|l| l.to_string()).collect(),
            pending_notes: 0,
            over_limit_files: 0,
            review_items: 0,
            quarantined,
            legacy_block: false,
            trust_policy: "standard".into(),
            sleep_schedule_missing: false,
        }
    }

    #[test]
    fn memory_segment_names_quarantined_bot() {
        let ok = health("calm", Level::Ok, false, &[]);
        let warn = health("busy", Level::Warn, false, &["41 pending notes"]);
        let bad = health(
            "scout",
            Level::Error,
            true,
            &["is quarantined: identity pin failed"],
        );
        assert_eq!(memory_segment(&[]).level, Level::Ok);
        assert_eq!(memory_segment(std::slice::from_ref(&ok)).level, Level::Ok);
        let s = memory_segment(&[ok.clone(), warn.clone()]);
        assert_eq!(s.level, Level::Warn);
        assert!(s.detail.unwrap().contains("busy: 41 pending notes"));
        let s = memory_segment(&[ok, warn, bad]);
        assert_eq!(s.level, Level::Error);
        let detail = s.detail.unwrap();
        assert_eq!(detail, "scout is quarantined: identity pin failed");
    }

    #[tokio::test]
    async fn memory_health_levels() {
        let f = Fixture::new().await;
        let r = &f.repo;
        let h = &r
            .memory_health(&f.dirs, Some(&f.bot.id), NOW)
            .await
            .unwrap()[0];
        assert_eq!(h.level, Level::Ok, "{:?}", h.lines);
        assert!(h.lines.is_empty());

        // 41 pending notes: Warn.
        for i in 0..41 {
            r.add_note(NewNote {
                bot_id: &f.bot.id,
                kind: NoteKind::Fact,
                text: &format!("fact number {i}"),
                about: None,
                author: Author::Owner,
                rank: Rank::Owner,
                trust: Trust::Owner,
                origin: NoteOrigin::Owner,
                run_id: None,
            })
            .await
            .unwrap();
        }
        let h = &r
            .memory_health(&f.dirs, Some(&f.bot.slug), NOW)
            .await
            .unwrap()[0];
        assert_eq!((h.level.clone(), h.pending_notes), (Level::Warn, 41));
        sqlx::query("UPDATE memory_notes SET state='merged'")
            .execute(&r.pool)
            .await
            .unwrap();

        // A file over its limit: Warn.
        let big = format!(
            "---\nid: dec-big-0001\ntitle: Big\n---\n{}\n",
            "x".repeat(1_600)
        );
        f.write("decisions/big.md", "", &big);
        f.refresh(&["decisions/big.md".into()], NOW).await;
        let h = &r.memory_health(&f.dirs, None, NOW).await.unwrap()[0];
        assert_eq!((h.level.clone(), h.over_limit_files), (Level::Warn, 1));
        std::fs::remove_file(f.memory_dir().join("decisions/big.md")).unwrap();
        f.refresh(&["decisions/big.md".into()], NOW).await;

        // A suspect revision: a review item; Warn only once it is 8 days old.
        sqlx::query("INSERT INTO kronbot_memory_revisions (id,kronbot_id,source,file,snapshot_path,diff,created_at,suspect) VALUES ('rev-s',?,'run','projects/p.md','x','',?,'[\"r1\"]')")
            .bind(&f.bot.id)
            .bind(NOW - DAY_MS)
            .execute(&r.pool)
            .await
            .unwrap();
        let h = &r.memory_health(&f.dirs, None, NOW).await.unwrap()[0];
        assert_eq!((h.level.clone(), h.review_items), (Level::Ok, 1));
        let h = &r
            .memory_health(&f.dirs, None, NOW + 7 * DAY_MS)
            .await
            .unwrap()[0];
        assert_eq!(h.level, Level::Warn);
        assert!(h.lines[0].contains("older than 7 days"));
        sqlx::query("DELETE FROM kronbot_memory_revisions WHERE id='rev-s'")
            .execute(&r.pool)
            .await
            .unwrap();

        // Legacy block loaded: Warn.
        r.set_legacy_block(&f.bot.id, true).await.unwrap();
        let h = &r.memory_health(&f.dirs, None, NOW).await.unwrap()[0];
        assert!(h.legacy_block && h.level == Level::Warn);
        r.set_legacy_block(&f.bot.id, false).await.unwrap();

        // A run manifest open for more than a day: Warn.
        manifest::open_at(&f.dirs, &f.bot.id, "run-old", NOW - 2 * DAY_MS).unwrap();
        let h = &r.memory_health(&f.dirs, None, NOW).await.unwrap()[0];
        assert_eq!(h.level, Level::Warn, "{:?}", h.lines);
        manifest::close(&f.dirs, &f.bot.id, "run-old").unwrap();
        let h = &r.memory_health(&f.dirs, None, NOW).await.unwrap()[0];
        assert_eq!(h.level, Level::Ok, "{:?}", h.lines);

        // One failed check: Error until it passes again (spec C80).
        r.strike(&f.dirs, &f.bot.id, "identity_pin", &FakeInstaller)
            .await
            .unwrap();
        let all = r.memory_health(&f.dirs, None, NOW).await.unwrap();
        assert_eq!(all[0].level, Level::Error);
        assert!(!all[0].quarantined);
        assert_eq!(
            all[0].lines,
            vec!["identity_pin check failed once; a repeat quarantines this bot"]
        );
        let seg = memory_segment(&all);
        assert_eq!(seg.level, Level::Error);
        assert!(seg.detail.unwrap().contains(&f.bot.slug));
        r.clear_strikes(&f.bot.id, "identity_pin").await.unwrap();
        let h = &r.memory_health(&f.dirs, None, NOW).await.unwrap()[0];
        assert_eq!(h.level, Level::Ok, "{:?}", h.lines);

        // Quarantine: Error, and it outranks warnings.
        r.set_legacy_block(&f.bot.id, true).await.unwrap();
        r.quarantine(&f.dirs, &f.bot.id, "owner looked", false, &FakeInstaller)
            .await
            .unwrap();
        let h = &r.memory_health(&f.dirs, None, NOW).await.unwrap()[0];
        assert_eq!(h.level, Level::Error);
        assert!(h.quarantined);
        assert_eq!(h.lines[0], "is quarantined: owner looked");
        let seg = memory_segment(&r.memory_health(&f.dirs, None, NOW).await.unwrap());
        assert_eq!(seg.level, Level::Error);
        assert_eq!(
            seg.detail.unwrap(),
            format!("{} is quarantined: owner looked", f.bot.slug)
        );
    }

    #[tokio::test]
    async fn two_jobs_same_bot_overlapping_reports_collision() {
        let f = Fixture::new().await;
        let a = bot_job(&f, "morning", "0 9 * * *", 1800).await;
        let b = bot_job(&f, "soon-after", "10 9 * * *", 600).await;
        let far = bot_job(&f, "evening", "0 21 * * *", 600).await;
        let got = f.repo.job_collisions(&a.id, NOW).await.unwrap();
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].other_job, b.id);
        // 2025-11-16 09:00 UTC; windows 09:00–09:30 and 09:10–09:20.
        assert_eq!(got[0].at, NOW + 9 * 3_600_000);
        assert_eq!(got[0].overlap_sec, 600);
        // Seen from the other side too.
        let back = f.repo.job_collisions(&b.id, NOW).await.unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].other_job, a.id);
        assert!(f
            .repo
            .job_collisions(&far.id, NOW)
            .await
            .unwrap()
            .is_empty());
        // A disabled other job is not counted.
        f.repo
            .update_job(
                &f.dirs,
                &b.id,
                JobPatch {
                    enabled: Some(false),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(f.repo.job_collisions(&a.id, NOW).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn jobs_of_different_bots_never_collide() {
        let f = Fixture::new().await;
        let mine = bot_job(&f, "same-time", "0 9 * * *", 1800).await;
        // Same repo, another bot, same schedule.
        let other_bot = f
            .repo
            .create_kronbot(
                &f.dirs,
                crate::kronbot::NewKronbot {
                    name: "Other".into(),
                    role: "".into(),
                    instructions: "".into(),
                    working_style: "".into(),
                    default_runtime: None,
                    default_model: None,
                    default_tools: None,
                    default_secret_keys: vec![],
                    default_cwd: None,
                    memory_enabled: None,
                    memory_char_limit: None,
                },
            )
            .await
            .unwrap();
        let theirs = bot_job(&f, "same-time-2", "0 9 * * *", 1800).await;
        f.repo
            .update_job(
                &f.dirs,
                &theirs.id,
                JobPatch {
                    kronbot_id: Some(Some(other_bot.id.clone())),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        // And a plain job (no bot) on the same schedule.
        let plain = f
            .repo
            .create_job(
                &f.dirs,
                serde_json::from_value(serde_json::json!({
                    "name": "plain", "cron": "0 9 * * *", "prompt_body": "x", "enabled": true
                }))
                .unwrap(),
            )
            .await
            .unwrap();
        assert!(f
            .repo
            .job_collisions(&mine.id, NOW)
            .await
            .unwrap()
            .is_empty());
        assert!(f
            .repo
            .job_collisions(&theirs.id, NOW)
            .await
            .unwrap()
            .is_empty());
        assert!(f
            .repo
            .job_collisions(&plain.id, NOW)
            .await
            .unwrap()
            .is_empty());
    }
    /// A layout 2 bot with memory on and its sleep schedule installed.
    async fn layout2(f: &Fixture) -> Kronbot {
        sqlx::query("UPDATE kronbots SET memory_layout = 2, memory_enabled = 1 WHERE id = ?1")
            .bind(&f.bot.id)
            .execute(&f.repo.pool)
            .await
            .unwrap();
        let bot = f.repo.get_kronbot(&f.bot.id).await.unwrap();
        f.repo
            .install_sleep_schedule(
                &f.dirs,
                &bot,
                &FakeInstaller,
                std::path::Path::new("/opt/kronloop-run"),
            )
            .await
            .unwrap();
        bot
    }

    #[tokio::test]
    async fn layout2_bot_without_sleep_job_warns_with_the_fix() {
        let f = Fixture::new().await;
        sqlx::query("UPDATE kronbots SET memory_layout = 2, memory_enabled = 1 WHERE id = ?1")
            .bind(&f.bot.id)
            .execute(&f.repo.pool)
            .await
            .unwrap();
        let h = &f
            .repo
            .memory_health(&f.dirs, Some(&f.bot.id), NOW)
            .await
            .unwrap()[0];
        assert_eq!(h.level, Level::Warn);
        assert!(h.sleep_schedule_missing);
        assert_eq!(h.lines, vec![SLEEP_SCHEDULE_MISSING]);
        let bot = layout2(&f).await;
        let h = &f
            .repo
            .memory_health(&f.dirs, Some(&bot.id), NOW)
            .await
            .unwrap()[0];
        assert_eq!(h.level, Level::Ok, "{:?}", h.lines);
        assert!(!h.sleep_schedule_missing);
    }

    async fn sleep_row(f: &Fixture, id: &str, state: &str, started_at: i64) {
        sqlx::query(
            "INSERT INTO memory_consolidations(id, scope, bot_id, trigger, state, started_at, ended_at) \
             VALUES (?1, ?2, ?3, 'schedule', ?4, ?5, ?5)",
        )
        .bind(id)
        .bind(crate::memory::index::scope_of(&f.bot.id))
        .bind(&f.bot.id)
        .bind(state)
        .bind(started_at)
        .execute(&f.repo.pool)
        .await
        .unwrap();
    }

    async fn level(f: &Fixture, now: i64) -> (Level, Vec<String>) {
        let h = &f
            .repo
            .memory_health(&f.dirs, Some(&f.bot.id), now)
            .await
            .unwrap()[0];
        (h.level.clone(), h.lines.clone())
    }

    #[tokio::test]
    async fn sleep_health_levels() {
        let f = Fixture::new().await;
        let bot = layout2(&f).await;
        const H: i64 = 3_600_000;
        assert_eq!(level(&f, NOW).await.0, Level::Ok, "no sleep yet");
        sleep_row(&f, "s1", "completed", NOW - 40 * H).await;
        assert_eq!(
            level(&f, NOW).await.0,
            Level::Ok,
            "overdue but no work waiting"
        );
        f.repo
            .add_note(NewNote {
                bot_id: &f.bot.id,
                kind: NoteKind::Fact,
                text: "a fact",
                about: None,
                author: Author::Owner,
                rank: Rank::Owner,
                trust: Trust::Owner,
                origin: NoteOrigin::Owner,
                run_id: None,
            })
            .await
            .unwrap();
        let (l, lines) = level(&f, NOW).await;
        assert_eq!(l, Level::Warn);
        assert!(lines[0].starts_with("sleep overdue: 40 h"), "{lines:?}");
        let (l, lines) = level(&f, NOW + 33 * H).await;
        assert_eq!(l, Level::Error, "overdue > 72 h");
        assert!(lines[0].contains("73 h"));
        // Failures in a row: one or two warn, three are an error. Deferred
        // rows count toward overdue only.
        sleep_row(&f, "s2", "failed_model", NOW - 30 * H).await;
        sleep_row(&f, "s3", "deferred", NOW - 20 * H).await;
        let h = f.repo.sleep_health(&bot, NOW).await.unwrap();
        assert_eq!(h.failures_in_a_row, 1);
        assert_eq!(h.warns.len(), 2);
        sleep_row(&f, "s4", "failed", NOW - 10 * H).await;
        sleep_row(&f, "s5", "reverted_by_test", NOW - 5 * H).await;
        let (l, lines) = level(&f, NOW).await;
        assert_eq!(l, Level::Error);
        assert_eq!(lines[0], "3 sleep failures in a row");
        // A good sleep resets both.
        sleep_row(&f, "s6", "completed_mechanical", NOW - H).await;
        assert_eq!(level(&f, NOW).await.0, Level::Ok);
        // A held run older than 7 days.
        sleep_row(&f, "s0", "held", NOW - 8 * DAY_MS).await;
        let (l, lines) = level(&f, NOW).await;
        assert_eq!(l, Level::Error);
        assert_eq!(lines[0], "1 held sleep older than 7 days");
    }

    async fn set_mode(f: &Fixture, mode: &str) {
        sqlx::query("UPDATE kronbots SET consolidation_mode = ?1 WHERE id = ?2")
            .bind(mode)
            .bind(&f.bot.id)
            .execute(&f.repo.pool)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn mechanical_mode_after_three_failures_stays_error() {
        let f = Fixture::new().await;
        let bot = layout2(&f).await;
        const H: i64 = 3_600_000;
        sleep_row(&f, "s1", "failed_model", NOW - 72 * H).await;
        sleep_row(&f, "s2", "failed_model", NOW - 48 * H).await;
        sleep_row(&f, "s3", "failed_model", NOW - 24 * H).await;
        set_mode(&f, "mechanical").await;
        sleep_row(&f, "s4", "completed_mechanical", NOW - H).await;
        let h = f.repo.sleep_health(&bot, NOW).await.unwrap();
        assert_eq!(h.last_good_sleep, Some(NOW - H), "still a good sleep");
        assert!(
            h.errors.iter().any(|e| e.contains("mechanical mode")),
            "{h:?}"
        );
        let (l, lines) = level(&f, NOW).await;
        assert_eq!(l, Level::Error);
        assert!(
            lines.iter().any(|l| l.contains("mechanical mode")),
            "{lines:?}"
        );
    }

    #[tokio::test]
    async fn owner_chosen_mechanical_mode_is_warn_not_error() {
        let f = Fixture::new().await;
        let bot = layout2(&f).await;
        set_mode(&f, "mechanical").await;
        sleep_row(&f, "s1", "completed_mechanical", NOW - 3_600_000).await;
        let h = f.repo.sleep_health(&bot, NOW).await.unwrap();
        assert!(h.errors.is_empty(), "{h:?}");
        assert!(
            h.warns
                .iter()
                .any(|w| w == "the model part of sleep is paused: mechanical mode"),
            "{h:?}"
        );
        assert_eq!(level(&f, NOW).await.0, Level::Warn);
    }

    #[tokio::test]
    async fn score_down_two_nights_warns() {
        let f = Fixture::new().await;
        let bot = layout2(&f).await;
        for (i, score) in [90.0, 95.0, 80.0, 70.0].iter().enumerate() {
            sqlx::query(
                "INSERT INTO memory_test_runs(id, bot_id, phase, weighted_score, created_at) \
                 VALUES (?1, ?2, 'after', ?3, ?4)",
            )
            .bind(format!("t{i}"))
            .bind(&bot.id)
            .bind(score)
            .bind(NOW - (4 - i as i64) * DAY_MS)
            .execute(&f.repo.pool)
            .await
            .unwrap();
        }
        let h = f.repo.sleep_health(&bot, NOW).await.unwrap();
        assert_eq!(h.score_trend, vec![90.0, 95.0, 80.0, 70.0]);
        assert!(h.score_down_two_nights);
        let (l, lines) = level(&f, NOW).await;
        assert_eq!(l, Level::Warn);
        assert!(lines[0].starts_with("test score down two nights in a row"));
    }

    #[tokio::test]
    async fn thirty_dutch_questions_below_80_recommend_embeddings_nothing_enabled() {
        use crate::memory::index::test_support::fm;
        use crate::memory::test::{Category, NewQuestion, Origin};
        let f = Fixture::new().await;
        let bot = layout2(&f).await;
        let mut changed = Vec::new();
        for i in 0..30 {
            let rel = format!("decisions/d{i:02}.md");
            f.write(
                &rel,
                &fm(
                    &format!("dec-window-{i:02}-0000"),
                    "decision",
                    &format!("Release window kw{i}x"),
                    "2026-01-01T00:00:00Z",
                    "",
                ),
                &format!("## Decision\nThe kw{i}x release ships on Friday.\n"),
            );
            changed.push(rel);
        }
        f.refresh(&changed, NOW).await;
        let add = |text: String, lang: &str, tags: Vec<String>, of: Option<String>, i: usize| {
            NewQuestion {
                category: Category::SingleFact,
                tags,
                lang: lang.into(),
                text,
                answer: "Friday.".into(),
                key_terms: vec!["Friday".into()],
                evidence: vec![(format!("dec-window-{i:02}-0000"), String::new())],
                origin: Origin::Seeded,
                seeded_kind: None,
                paraphrase_of: of,
            }
        };
        let proposals = |f: &Fixture| {
            let pool = f.repo.pool.clone();
            async move {
                sqlx::query_scalar::<_, i64>("SELECT count(*) FROM memory_proposals")
                    .fetch_one(&pool)
                    .await
                    .unwrap()
            }
        };
        let settings_before: Vec<(String, String)> =
            sqlx::query_as("SELECT key, value FROM settings ORDER BY key")
                .fetch_all(&f.repo.pool)
                .await
                .unwrap();
        let bot_before = f.repo.get_kronbot(&bot.id).await.unwrap();
        for i in 0..30 {
            let original = f
                .repo
                .store_question(
                    &bot.id,
                    add(
                        format!("When does the kw{i}x release ship?"),
                        "en",
                        vec![],
                        None,
                        i,
                    ),
                    NOW,
                )
                .await
                .unwrap()
                .unwrap();
            f.repo
                .store_question(
                    &bot.id,
                    add(
                        format!("Wanneer gaat de nl{i}y uitgave live?"),
                        "nl",
                        vec!["cross_language".into()],
                        Some(original),
                        i,
                    ),
                    NOW,
                )
                .await
                .unwrap();
            if i == 28 {
                assert_eq!(
                    f.repo.embeddings_advice(&bot).await.unwrap(),
                    None,
                    "29 is too few"
                );
            }
        }
        let advice = f.repo.embeddings_advice(&bot).await.unwrap().unwrap();
        assert_eq!(advice.questions, 30);
        assert!(advice.fts_recall < 0.80, "{advice:?}");
        assert!(advice.originals_recall >= 0.95, "{advice:?}");
        assert!(advice.recommend);
        let h = &f
            .repo
            .memory_health(&f.dirs, Some(&bot.id), NOW)
            .await
            .unwrap()[0];
        assert_eq!(h.level, Level::Ok, "a recommendation is not a warning");
        assert!(
            h.lines
                .iter()
                .any(|l| l.starts_with("embeddings recommended")),
            "{:?}",
            h.lines
        );
        // Nothing enabled: no proposal, no setting, no bot field changed.
        assert_eq!(proposals(&f).await, 0);
        let settings_after: Vec<(String, String)> =
            sqlx::query_as("SELECT key, value FROM settings ORDER BY key")
                .fetch_all(&f.repo.pool)
                .await
                .unwrap();
        assert_eq!(settings_before, settings_after);
        assert_eq!(f.repo.get_kronbot(&bot.id).await.unwrap(), bot_before);
    }
}
