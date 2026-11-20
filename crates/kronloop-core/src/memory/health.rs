//! Memory health (spec §12.6, §13): one summary per bot, the status bar's
//! Memory segment, and the collision warning when two jobs of one bot will
//! often wait for each other (spec §6.5).
//!
//! Levels in M1: `Error` while the bot is quarantined; `Warn` on more than
//! 40 pending notes, any knowledge file over its limit, any review item
//! (proposal, held edit, suspect revision) older than 7 days, the legacy
//! `MEMORY.md` block still loaded, or a run manifest open for over a day.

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
        let legacy_block = self.memory_settings(&bot.id).await?.legacy_block;
        if legacy_block {
            warns.push("the legacy MEMORY.md block is still loaded".into());
        }
        let stale = manifest::list_open(dirs, &bot.id)?
            .iter()
            .filter(|m| m.runner_started_at < now - OPEN_MANIFEST_WARN_MS)
            .count();
        if stale > 0 {
            warns.push(format!("{stale} run manifests open for more than a day"));
        }
        let level = if !errors.is_empty() {
            Level::Error
        } else if !warns.is_empty() {
            Level::Warn
        } else {
            Level::Ok
        };
        errors.extend(warns);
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
}
