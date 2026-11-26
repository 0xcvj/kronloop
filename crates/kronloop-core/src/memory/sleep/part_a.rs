//! Sleep part A (spec §7.2 steps 3–8, and the work list step 10 reads):
//! the Rust-only, model-free part of a nightly consolidation.
//!
//! In order: reconcile what the folder holds that the index does not (open
//! manifests of crashed runs, then hand edits, then leftover drop files);
//! close days; age out old digests and expire notes; retention (a read
//! brings an archived thing back, scores, `dormant`, `archived`); find the
//! work a model pass would do; regenerate the index. Last, the nightly
//! snapshot of spec §12.6.
//!
//! Part A takes no lock and no claim: the caller already holds the claim,
//! the host upkeep lock and the exclusive bot lock. It starts no model and
//! does not run the memory test. Every time decision uses `now`. Nothing is
//! hard-deleted from the memory folder: what leaves it goes to
//! `archive/<month>/`. Running it twice in a row changes nothing the second
//! time.

use super::{Consolidation, ModelWork, ReconcileCandidate};
use crate::db::Repo;
use crate::kronbot::memory::{read_optional, safe_write};
use crate::kronbot::Kronbot;
use crate::memory::digest::{age_out_digests, day_of_digest_name};
use crate::memory::entity::{kind_of_path, parse_fact_line};
use crate::memory::frontmatter;
use crate::memory::index::{is_valid_id, read_knowledge, scope_of};
use crate::memory::limits::limit;
use crate::memory::manifest::real_dir;
use crate::memory::notes::{bot_scope, Note, NoteKind, NoteState};
use crate::memory::{Author, Kind, Rank, Status, Trust};
use crate::paths::Dirs;
use crate::{CoreError, CoreResult};
use std::collections::BTreeSet;
use std::path::PathBuf;

const DAY_MS: i64 = 86_400_000;
/// Dormant with no use for this many days: archived (spec §5.4).
pub const ARCHIVE_AFTER_DAYS: i64 = 180;
/// A pending note offered to this many completed model passes and not
/// filed becomes `expired_unreviewed` (spec §7.2 step 5).
pub const NOTE_EXPIRY_PASSES: i64 = 14;
/// Similar existing fact lines shown per reconcile candidate (spec §7.4).
pub const MAX_SIMILAR: usize = 5;
/// Mechanical day digests offered for polishing (spec §7.2 step 11).
pub const MAX_POLISH_DAYS: usize = 7;
/// The skill "review" flag: at least this many uses …
const REVIEW_MIN_USES: u32 = 5;
/// … and fewer good outcomes than 2 in 5 (under 40%), spec §4.5.
const fn needs_review(uses: u32, good: u32) -> bool {
    uses >= REVIEW_MIN_USES && (good as u64) * 5 < (uses as u64) * 2
}
/// Two skills whose titles or bodies share at least this share of words
/// are listed as possible duplicates.
const NEAR_IDENTICAL: f64 = 0.8;

#[derive(Debug, Clone, Default)]
pub struct PartAReport {
    /// Day digests written or extended (closing marks included).
    pub days_closed: usize,
    /// Knowledge files moved to the archive by retention this time.
    pub archived: usize,
    /// Knowledge things that are `dormant` after the index was regenerated.
    pub dormant: usize,
    /// Notes that became `expired_unreviewed` this time.
    pub notes_expired: usize,
    pub work: ModelWork,
    /// Tonight's nightly snapshot folder.
    pub snapshot: Option<PathBuf>,
}

fn invalid(field: &str, message: impl Into<String>) -> CoreError {
    CoreError::Validation {
        field: field.into(),
        message: message.into(),
    }
}

fn to_time(ms: i64) -> CoreResult<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::from_timestamp_millis(ms)
        .ok_or_else(|| invalid("now", format!("{ms} is not a time")))
}

/// The local day of the device that `ms` falls on.
fn local_day(ms: i64) -> CoreResult<chrono::NaiveDate> {
    crate::memory::localtime::day_of(ms)
        .ok_or_else(|| invalid("now", format!("{ms} is not a time")))
}

/// Lower-case words of at least two characters.
fn words(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 2)
        .map(str::to_lowercase)
        .collect()
}

fn overlap(a: &BTreeSet<String>, b: &BTreeSet<String>) -> usize {
    a.intersection(b).count()
}

fn jaccard(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f64 {
    let union = a.union(b).count();
    if union == 0 {
        0.0
    } else {
        overlap(a, b) as f64 / union as f64
    }
}

/// One fact line with an id in a live topic file.
struct LiveFact {
    id: String,
    text: String,
    topic: String,
    rank: Option<Rank>,
}

/// A reconcile candidate before its similar lines are found: text, rank,
/// trust, its own fact id (a line, not a note) and its topic or `about`.
type RawCandidate = (String, Rank, Trust, Option<String>, Option<String>);

/// Writes `text` at `rel` under `memory/` through real folders only.
fn write_rel(memory: &std::path::Path, rel: &str, text: &str) -> CoreResult<()> {
    let parts: Vec<&str> = rel.split('/').collect();
    let (name, dirs) = parts
        .split_last()
        .ok_or_else(|| invalid("file", "empty path"))?;
    let dir = real_dir(memory, dirs, true)?;
    safe_write(&dir.join(name), text)
}

/// `archive/<month>/<rel>`, or a name with 4 hex added when other text is
/// already there.
fn free_archive_rel(
    memory: &std::path::Path,
    month: &str,
    rel: &str,
    text: &str,
) -> CoreResult<String> {
    let base = format!("archive/{month}/{rel}");
    match read_optional(&memory.join(&base)) {
        Ok(None) => Ok(base),
        Ok(Some(t)) if t == text => Ok(base),
        _ => {
            let hex = uuid::Uuid::new_v4().simple().to_string();
            Ok(format!("{}-{}.md", base.trim_end_matches(".md"), &hex[..4]))
        }
    }
}

impl Repo {
    /// Spec §7.2 steps 3–8 for one bot, then the nightly snapshot. The
    /// caller holds the claim `c`, the host upkeep lock and the exclusive
    /// bot lock. A bot with memory off gets an empty report and nothing
    /// written; a layout 1 bot is refused.
    pub async fn sleep_part_a(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
        c: &Consolidation,
        now: i64,
    ) -> CoreResult<PartAReport> {
        if !bot.memory_enabled {
            return Ok(PartAReport::default());
        }
        if bot.memory_layout != 2 {
            return Err(invalid("memory_layout", "sleep is for layout 2 bots only"));
        }
        if c.bot_id != bot.id {
            return Err(invalid(
                "consolidation_id",
                format!("{} is not this bot's sleep", c.id),
            ));
        }
        to_time(now)?;
        let mut report = PartAReport::default();

        // Step 3: crashed runs first, then hand edits, then drop files.
        self.recover_open_manifests(dirs, bot).await?;
        self.commit_hand_edits(dirs, bot).await?;
        self.take_leftover_drop_files(dirs, bot).await?;

        // Step 4.
        report.days_closed = self
            .close_days(dirs, bot, now)
            .await?
            .iter()
            .filter(|p| p.starts_with("digests/day/"))
            .count();

        // Step 5.
        age_out_digests(dirs, &bot.id, now)?;
        report.notes_expired = self.expire_notes(&bot.id, now).await?;

        // Step 6.
        self.restore_read_archived(dirs, bot, now).await?;
        self.recompute_scores(&bot.id, now).await?;
        report.archived = self.archive_unused(dirs, bot, now).await?;

        // Step 7.
        report.work = self.find_model_work(dirs, bot, now).await?;

        // Step 8.
        self.rebuild_memory_index_at(dirs, bot, now).await?;
        report.dormant = self
            .list_entities(&bot.id, None, false)
            .await?
            .iter()
            .filter(|e| e.status == Status::Dormant && e.kind != Kind::Playbook)
            .count();

        report.snapshot = Some(self.snapshot_nightly(dirs, bot, now).await?);
        Ok(report)
    }

    /// Drop files a crashed run never handed in (`run/<id>/notes.md`).
    async fn take_leftover_drop_files(&self, dirs: &Dirs, bot: &Kronbot) -> CoreResult<usize> {
        let runs = match real_dir(&dirs.kronbot_dir(&bot.id), &["run"], false) {
            Ok(dir) => dir,
            Err(CoreError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(e),
        };
        let mut ids: Vec<String> = std::fs::read_dir(&runs)?
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|id| {
                std::fs::symlink_metadata(runs.join(id).join("notes.md")).is_ok_and(|m| m.is_file())
            })
            .collect();
        ids.sort();
        let mut taken = 0;
        for id in ids {
            let trust: Option<Option<String>> =
                sqlx::query_scalar("SELECT source_trust FROM runs WHERE id=?")
                    .bind(&id)
                    .fetch_optional(&self.pool)
                    .await?;
            let trust = match trust.flatten().as_deref() {
                Some("external") => Trust::External,
                _ => Trust::Exposed,
            };
            taken += self.intake_drop_file(dirs, bot, &id, trust).await?;
        }
        Ok(taken)
    }

    /// Pending notes offered to 14 completed model passes become
    /// `expired_unreviewed`; notes from an upgrade never do. Part A never
    /// counts passes itself (go-live does), so a bot in mechanical mode
    /// loses no notes.
    async fn expire_notes(&self, bot_id: &str, now: i64) -> CoreResult<usize> {
        let done = sqlx::query(
            "UPDATE memory_notes SET state='expired_unreviewed', resolved_at=?3
             WHERE target_scope=?1 AND state='pending' AND passes_seen>=?2 AND origin!='migration'",
        )
        .bind(bot_scope(bot_id))
        .bind(NOTE_EXPIRY_PASSES)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(done.rows_affected() as usize)
    }

    /// "Reading it restores it" (spec §5.4): an archived knowledge file with
    /// a use recorded after it was archived goes back to its place.
    async fn restore_read_archived(&self, dirs: &Dirs, bot: &Kronbot, now: i64) -> CoreResult<()> {
        let memory = dirs.kronbot_memory_dir(&bot.id);
        let archive = match real_dir(&memory, &["archive"], false) {
            Ok(dir) => dir,
            Err(CoreError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        let mut found: Vec<(String, String)> = Vec::new();
        let mut months: Vec<String> = std::fs::read_dir(&archive)?
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        months.sort();
        for month in months {
            for kind in Kind::ALL {
                if kind == Kind::Playbook {
                    continue;
                }
                let Ok(dir) = real_dir(&archive, &[&month, kind.dir()], false) else {
                    continue;
                };
                let mut names: Vec<String> = std::fs::read_dir(&dir)?
                    .filter_map(|e| e.ok())
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                    .filter_map(|e| e.file_name().into_string().ok())
                    .collect();
                names.sort();
                for name in names {
                    found.push((
                        format!("archive/{month}/{}/{name}", kind.dir()),
                        format!("{}/{name}", kind.dir()),
                    ));
                }
            }
        }
        let scope = scope_of(&bot.id);
        let mut changed = Vec::new();
        for (arel, rel) in found {
            let Some(text) = read_optional(&memory.join(&arel))? else {
                continue;
            };
            let Ok((mut fm, body)) = frontmatter::parse(&text) else {
                continue;
            };
            let Some(id) = fm.id.clone().filter(|id| is_valid_id(id)) else {
                continue;
            };
            if fm.status != Some(Status::Archived) || kind_of_path(&rel).is_none() {
                continue;
            }
            let archived_at = fm.updated_at.map_or(0, |t| t.timestamp_millis());
            let read: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM memory_use_events
                 WHERE scope=?1 AND entity_id=?2 AND at>?3 AND at<=?4)",
            )
            .bind(&scope)
            .bind(&id)
            .bind(archived_at)
            .bind(now)
            .fetch_one(&self.pool)
            .await?;
            // A live file of the same name wins; the archived copy stays.
            if !read || std::fs::symlink_metadata(memory.join(&rel)).is_ok() {
                continue;
            }
            fm.status = Some(Status::Active);
            fm.updated_at = Some(to_time(now)?);
            write_rel(&memory, &rel, &frontmatter::render(&fm, &body))?;
            std::fs::remove_file(memory.join(&arel))?;
            changed.push(rel);
        }
        if !changed.is_empty() {
            self.refresh_after_change_at(dirs, bot, &changed, now)
                .await?;
        }
        Ok(())
    }

    /// Dormant with no use for 180 days: moved to `archive/<month>/` with
    /// status `archived` (spec §5.4). Pinned things and the playbook never
    /// leave. Returns how many files moved.
    async fn archive_unused(&self, dirs: &Dirs, bot: &Kronbot, now: i64) -> CoreResult<usize> {
        let memory = dirs.kronbot_memory_dir(&bot.id);
        let month = local_day(now)?.format("%Y-%m").to_string();
        let mut changed = Vec::new();
        for e in self.list_entities(&bot.id, None, false).await? {
            if e.status != Status::Dormant || e.pinned || e.conflict || e.kind == Kind::Playbook {
                continue;
            }
            let last = e.last_used_at.unwrap_or(e.created_at);
            if now.saturating_sub(last) < ARCHIVE_AFTER_DAYS * DAY_MS {
                continue;
            }
            let Some(p) = read_knowledge(&memory, &e.path) else {
                continue;
            };
            if p.fm.pinned {
                continue;
            }
            let mut fm = p.fm.clone();
            fm.status = Some(Status::Archived);
            fm.updated_at = Some(to_time(now)?);
            if fm.source_trust.is_none() {
                fm.source_trust = Some(Trust::External);
            }
            let text = frontmatter::render(&fm, &p.body);
            let arel = free_archive_rel(&memory, &month, &e.path, &text)?;
            write_rel(&memory, &arel, &text)?;
            std::fs::remove_file(memory.join(&e.path))?;
            changed.push(e.path);
        }
        if !changed.is_empty() {
            self.refresh_after_change_at(dirs, bot, &changed, now)
                .await?;
        }
        Ok(changed.len())
    }

    /// `max(ended_at)` of the bot's last good sleep.
    async fn last_good_sleep_end(&self, bot_id: &str) -> CoreResult<Option<i64>> {
        Ok(sqlx::query_scalar(
            "SELECT max(ended_at) FROM memory_consolidations
             WHERE bot_id=? AND state IN ('completed','completed_mechanical')",
        )
        .bind(bot_id)
        .fetch_one(&self.pool)
        .await?)
    }

    /// Spec §7.2 step 7.
    pub async fn find_model_work(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
        now: i64,
    ) -> CoreResult<ModelWork> {
        let memory = dirs.kronbot_memory_dir(&bot.id);
        let cutoff = self.last_good_sleep_end(&bot.id).await?.unwrap_or(i64::MIN);
        let pending_notes = self.list_notes(&bot.id, Some(NoteState::Pending)).await?;
        let candidates = self
            .reconcile_candidates(dirs, bot, &pending_notes, cutoff)
            .await?;

        let entities: Vec<_> = self
            .list_entities(&bot.id, None, false)
            .await?
            .into_iter()
            .filter(|e| matches!(e.status, Status::Active | Status::Dormant))
            .collect();

        // Possible duplicate skills: same `applies_to`, or near-identical
        // titles or bodies.
        let skills: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == Kind::Skill)
            .filter_map(|e| read_knowledge(&memory, &e.path).map(|p| (e, p)))
            .collect();
        let mut duplicate_skills = Vec::new();
        for (i, (a, pa)) in skills.iter().enumerate() {
            for (b, pb) in &skills[i + 1..] {
                let mut aa = a.applies_to.clone();
                let mut ab = b.applies_to.clone();
                aa.sort();
                ab.sort();
                let same_scope = !aa.is_empty() && aa == ab;
                let titles = jaccard(&words(&a.title), &words(&b.title)) >= NEAR_IDENTICAL;
                let bodies = jaccard(&words(&pa.body), &words(&pb.body)) >= NEAR_IDENTICAL;
                if same_scope || titles || bodies {
                    let (x, y) = if a.id <= b.id {
                        (&a.id, &b.id)
                    } else {
                        (&b.id, &a.id)
                    };
                    duplicate_skills.push((x.clone(), y.clone()));
                }
            }
        }
        duplicate_skills.sort();

        // Files over their limit: by size, or flagged by the post-run gate
        // (line limits) at the file's current content.
        let mut over: BTreeSet<String> = entities
            .iter()
            .filter(|e| e.chars > limit(e.kind).chars as i64)
            .map(|e| e.path.clone())
            .collect();
        let flagged: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT e.path FROM memory_entities e
             JOIN kronbot_memory_revisions r ON r.kronbot_id=?2 AND r.file=e.path
               AND r.after_hash=e.content_hash
             WHERE e.scope=?1 AND e.status IN ('active','dormant')
               AND r.over_limit=1 AND r.purged_at IS NULL",
        )
        .bind(scope_of(&bot.id))
        .bind(&bot.id)
        .fetch_all(&self.pool)
        .await?;
        over.extend(flagged);

        // Files (relative to `memory/`) with an uncleared `override`
        // revision since the last good sleep, still live knowledge files.
        let live_paths: BTreeSet<&str> = entities.iter().map(|e| e.path.as_str()).collect();
        let overrides: Vec<String> = sqlx::query_scalar::<_, String>(
            "SELECT DISTINCT file FROM kronbot_memory_revisions
             WHERE kronbot_id=?1 AND created_at>?2 AND \"override\"=1
               AND trust_cleared_at IS NULL AND purged_at IS NULL
             ORDER BY file",
        )
        .bind(&bot.id)
        .bind(cutoff)
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .filter(|file| live_paths.contains(file.as_str()))
        .collect();

        let counters = self.skill_counters(&bot.id).await?;
        let review_skills = entities
            .iter()
            .filter(|e| e.kind == Kind::Skill)
            .filter(|e| {
                counters
                    .skills
                    .get(&e.id)
                    .is_some_and(|c| needs_review(c.uses, c.good))
            })
            .map(|e| e.id.clone())
            .collect();

        Ok(ModelWork {
            pending_notes,
            candidates,
            duplicate_skills,
            over_limit: over.into_iter().collect(),
            overrides,
            review_skills,
            digests_to_polish: self.digests_to_polish(dirs, bot, now)?,
        })
    }

    /// Mechanical day digests of the last seven days, newest first. A
    /// digest sleep already rewrote (author `sleep`) is not offered again.
    fn digests_to_polish(&self, dirs: &Dirs, bot: &Kronbot, now: i64) -> CoreResult<Vec<String>> {
        let today = local_day(now)?;
        let first = today - chrono::Duration::days(MAX_POLISH_DAYS as i64 - 1);
        let dir = match real_dir(
            &dirs.kronbot_memory_dir(&bot.id),
            &["digests", "day"],
            false,
        ) {
            Ok(dir) => dir,
            Err(CoreError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Vec::new())
            }
            Err(e) => return Err(e),
        };
        let mut days: Vec<(chrono::NaiveDate, String)> = std::fs::read_dir(&dir)?
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .filter_map(|e| e.file_name().into_string().ok())
            .filter_map(|n| day_of_digest_name(&n).map(|d| (d, n)))
            .filter(|(d, _)| *d >= first && *d <= today)
            .collect();
        days.sort_by_key(|d| std::cmp::Reverse(d.0));
        let mut out = Vec::new();
        for (_, name) in days {
            let Some(text) = read_optional(&dir.join(&name))? else {
                continue;
            };
            let by_sleep =
                frontmatter::parse(&text).is_ok_and(|(fm, _)| fm.author == Some(Author::Sleep));
            if !by_sleep {
                out.push(format!("digests/day/{name}"));
            }
            if out.len() == MAX_POLISH_DAYS {
                break;
            }
        }
        Ok(out)
    }

    /// Spec §7.4: each pending fact note and each fact line a run added
    /// since the last good sleep, with up to five similar existing fact
    /// lines: same topic (or the note's `about`) first, then FTS5.
    async fn reconcile_candidates(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
        pending: &[Note],
        cutoff: i64,
    ) -> CoreResult<Vec<ReconcileCandidate>> {
        let memory = dirs.kronbot_memory_dir(&bot.id);
        let mut live: Vec<LiveFact> = Vec::new();
        for e in self.list_entities(&bot.id, Some(Kind::Fact), false).await? {
            if !matches!(e.status, Status::Active | Status::Dormant) {
                continue;
            }
            let Some(p) = read_knowledge(&memory, &e.path) else {
                continue;
            };
            for line in p.body.lines() {
                if let Ok(f) = parse_fact_line(line) {
                    if let Some(id) = f.id {
                        live.push(LiveFact {
                            id,
                            text: f.text,
                            topic: p.id.clone(),
                            rank: f.rank,
                        });
                    }
                }
            }
        }

        let mut raw: Vec<RawCandidate> = Vec::new();
        let mut notes: Vec<&Note> = pending
            .iter()
            .filter(|n| n.kind == NoteKind::Fact)
            .collect();
        notes.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
        for n in notes {
            raw.push((n.text.clone(), n.rank, n.trust, None, n.about.clone()));
        }
        // Fact lines added by a run since the last good sleep, read from the
        // revisions' diffs and still present in a live topic.
        let revs: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT diff, rank, source_trust FROM kronbot_memory_revisions
             WHERE kronbot_id=?1 AND created_at>?2 AND purged_at IS NULL
               AND source NOT IN ('consolidation','revert','test_revert','migration')
               AND file LIKE 'facts/%'
             ORDER BY created_at, id",
        )
        .bind(&bot.id)
        .bind(cutoff)
        .fetch_all(&self.pool)
        .await?;
        let mut seen = BTreeSet::new();
        for (diff, rank, trust) in revs {
            for line in diff.lines() {
                let Some(added) = line.strip_prefix('+').filter(|_| !line.starts_with("+++"))
                else {
                    continue;
                };
                let Some(id) = parse_fact_line(added).ok().and_then(|f| f.id) else {
                    continue;
                };
                let Some(fact) = live.iter().find(|f| f.id == id) else {
                    continue;
                };
                if !seen.insert(id.clone()) {
                    continue;
                }
                raw.push((
                    fact.text.clone(),
                    fact.rank
                        .or_else(|| Rank::parse(&rank))
                        .unwrap_or(Rank::Bot),
                    Trust::parse(&trust).unwrap_or(Trust::External),
                    Some(id),
                    Some(fact.topic.clone()),
                ));
            }
        }

        let mut out = Vec::new();
        for (i, (text, rank, trust, own, topic)) in raw.into_iter().enumerate() {
            let cw = words(&text);
            let mut similar: Vec<(String, String, String)> = Vec::new();
            let push = |f: &LiveFact, similar: &mut Vec<(String, String, String)>| {
                if similar.len() < MAX_SIMILAR
                    && own.as_deref() != Some(f.id.as_str())
                    && !similar.iter().any(|(id, _, _)| *id == f.id)
                {
                    similar.push((f.id.clone(), f.text.clone(), f.topic.clone()));
                }
            };
            let ranked = |topic: &str, only_overlap: bool| {
                let mut lines: Vec<(usize, usize, &LiveFact)> = live
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| f.topic == topic)
                    .map(|(at, f)| (overlap(&cw, &words(&f.text)), at, f))
                    .filter(|(n, _, _)| !only_overlap || *n > 0)
                    .collect();
                lines.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
                lines.into_iter().map(|(_, _, f)| f).collect::<Vec<_>>()
            };
            if let Some(topic) = &topic {
                for f in ranked(topic, false) {
                    push(f, &mut similar);
                }
            }
            if similar.len() < MAX_SIMILAR {
                for hit in self.fts_search(&bot.id, &text, &[Kind::Fact], 10).await? {
                    if Some(&hit.entity_id) == topic.as_ref() {
                        continue;
                    }
                    for f in ranked(&hit.entity_id, true) {
                        push(f, &mut similar);
                    }
                }
            }
            out.push(ReconcileCandidate {
                id: format!("c-{:02}", i + 1),
                text,
                rank,
                trust,
                similar,
            });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::digest::is_day_closed;
    use crate::memory::index::test_support::{fm, ms, Fixture};
    use crate::memory::manifest;
    use crate::memory::notes::{NewNote, NoteOrigin};
    use crate::memory::sleep::SleepTrigger;
    use crate::run::{RunOrigin, Trigger};
    use std::collections::BTreeMap;

    const DAY: i64 = DAY_MS;

    /// A layout 2 bot and a running claim for it.
    async fn layout2() -> (Fixture, Kronbot, Consolidation) {
        let f = Fixture::new().await;
        sqlx::query("UPDATE kronbots SET memory_layout=2 WHERE id=?")
            .bind(&f.bot.id)
            .execute(&f.repo.pool)
            .await
            .unwrap();
        let bot = f.repo.get_kronbot(&f.bot.id).await.unwrap();
        let c = f
            .repo
            .claim_consolidation(&bot.id, SleepTrigger::Manual, std::process::id())
            .await
            .unwrap()
            .unwrap();
        (f, bot, c)
    }

    async fn sleep(f: &Fixture, bot: &Kronbot, c: &Consolidation, now: i64) -> PartAReport {
        f.repo.sleep_part_a(&f.dirs, bot, c, now).await.unwrap()
    }

    fn rd(f: &Fixture, rel: &str) -> Option<String> {
        std::fs::read_to_string(f.memory_dir().join(rel)).ok()
    }

    fn put(f: &Fixture, rel: &str, text: &str) {
        let path = f.memory_dir().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    async fn job(f: &Fixture) -> String {
        crate::memory::settings::tests::make_job(&f.repo, &f.dirs, "nightly-report")
            .await
            .id
    }

    async fn add_run(f: &Fixture, job_id: &str, started: &str, exit: i32) {
        let at = ms(started);
        sqlx::query(
            "INSERT INTO runs (id,job_id,kronbot_id,trigger,started_at,ended_at,exit_code,log_path,source_trust) \
             VALUES (?1,?2,?3,'scheduled',?4,?5,?6,'x.log','clean')",
        )
        .bind(uuid::Uuid::now_v7().to_string())
        .bind(job_id)
        .bind(&f.bot.id)
        .bind(at)
        .bind(at + 60_000)
        .bind(exit)
        .execute(&f.repo.pool)
        .await
        .unwrap();
    }

    async fn used(f: &Fixture, id: &str, at: i64) {
        sqlx::query(
            "INSERT INTO memory_use_events(scope,entity_id,run_id,kind,at) VALUES(?1,?2,NULL,'read',?3)",
        )
        .bind(scope_of(&f.bot.id))
        .bind(id)
        .bind(at)
        .execute(&f.repo.pool)
        .await
        .unwrap();
    }

    async fn note(f: &Fixture, text: &str, about: Option<&str>, origin: NoteOrigin) -> Note {
        f.repo
            .add_note(NewNote {
                bot_id: &f.bot.id,
                kind: NoteKind::Fact,
                text,
                about,
                author: Author::Bot,
                rank: Rank::Bot,
                trust: Trust::Exposed,
                origin,
                run_id: None,
            })
            .await
            .unwrap()
    }

    fn project(f: &Fixture, slug: &str, recorded: &str, extra: &str) -> String {
        let rel = format!("projects/{slug}.md");
        f.write(
            &rel,
            &fm(
                &format!("prj-{slug}-0000"),
                "project",
                slug,
                recorded,
                extra,
            ),
            "## State\nok\n",
        );
        rel
    }

    fn day_digest(f: &Fixture, rel: &str) -> (Option<i64>, String) {
        let (fm, body) = frontmatter::parse(&rd(f, rel).unwrap()).unwrap();
        (fm.covered_until, body)
    }

    /// Every file under `dir`, by relative path.
    fn tree(dir: &std::path::Path) -> BTreeMap<String, Vec<u8>> {
        fn walk(
            root: &std::path::Path,
            dir: &std::path::Path,
            out: &mut BTreeMap<String, Vec<u8>>,
        ) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for e in entries.flatten() {
                let path = e.path();
                if path.is_dir() {
                    walk(root, &path, out);
                } else {
                    let rel = path
                        .strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned();
                    out.insert(rel, std::fs::read(&path).unwrap());
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(dir, dir, &mut out);
        out
    }

    #[tokio::test]
    async fn crashed_run_changes_reconciled_as_orphaned() {
        let (f, bot, c) = layout2().await;
        let rel = project(
            &f,
            "kron",
            "2026-11-01T00:00:00Z",
            "source_trust: exposed\n",
        );
        f.refresh(std::slice::from_ref(&rel), ms("2026-11-01T00:00:00Z"))
            .await;
        let run = f
            .repo
            .start_run_with_origin(
                &f.dirs,
                Trigger::Chat,
                &RunOrigin::ChatTurn {
                    chat_turn_id: uuid::Uuid::new_v4().to_string(),
                },
                Some(&bot.id),
            )
            .await
            .unwrap()
            .id;
        manifest::open(&f.dirs, &bot.id, &run).unwrap();
        put(&f, &rel, &rd(&f, &rel).unwrap().replace("ok", "half-done"));
        // The runner dies here: the manifest stays open.

        sleep(&f, &bot, &c, ms("2026-11-20T22:00:00Z")).await;
        let revs: Vec<(bool, String, String, String)> = sqlx::query_as(
            "SELECT orphaned,author,source_trust,source FROM kronbot_memory_revisions WHERE run_id=?",
        )
        .bind(&run)
        .fetch_all(&f.repo.pool)
        .await
        .unwrap();
        assert_eq!(
            revs,
            vec![(true, "bot".into(), "exposed".into(), "run".into())]
        );
        let manual: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM kronbot_memory_revisions WHERE source='manual_external'",
        )
        .fetch_one(&f.repo.pool)
        .await
        .unwrap();
        assert_eq!(manual, 0, "a crashed run's change is never a hand edit");
        assert!(manifest::list_open(&f.dirs, &bot.id).unwrap().is_empty());
        assert!(rd(&f, &rel).unwrap().contains("half-done"));

        // A hand edit after that is recorded as one.
        put(
            &f,
            &rel,
            &rd(&f, &rel).unwrap().replace("half-done", "owner text"),
        );
        sleep(&f, &bot, &c, ms("2026-11-21T22:00:00Z")).await;
        let manual: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM kronbot_memory_revisions WHERE source='manual_external'",
        )
        .fetch_one(&f.repo.pool)
        .await
        .unwrap();
        assert_eq!(manual, 1);
    }

    #[tokio::test]
    async fn missed_days_all_get_digests() {
        let (f, bot, c) = layout2().await;
        let job = job(&f).await;
        // The host was off for three days; nothing closed them.
        add_run(&f, &job, "2026-11-16T09:00:00Z", 0).await;
        add_run(&f, &job, "2026-11-17T09:00:00Z", 2).await;
        add_run(&f, &job, "2026-11-18T09:00:00Z", 0).await;
        let report = sleep(&f, &bot, &c, ms("2026-11-19T22:00:00Z")).await;
        assert_eq!(report.days_closed, 3);
        for day in ["2026-11-16", "2026-11-17", "2026-11-18"] {
            let (covered, body) = day_digest(&f, &format!("digests/day/{day}.md"));
            assert!(body.contains("1 run"), "{body}");
            let date = chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").unwrap();
            assert!(is_day_closed(date, covered), "{day} closed");
        }
        assert!(rd(&f, "digests/week/2026-W47.md").is_some());
        assert!(rd(&f, "digests/month/2026-11.md").is_some());
        let again = sleep(&f, &bot, &c, ms("2026-11-19T22:30:00Z")).await;
        assert_eq!(again.days_closed, 0);
    }

    #[tokio::test]
    async fn event_after_digest_extends_it_and_closes_day() {
        let (f, bot, c) = layout2().await;
        let job = job(&f).await;
        let day = chrono::NaiveDate::parse_from_str("2026-11-19", "%Y-%m-%d").unwrap();
        let rel = "digests/day/2026-11-19.md";
        add_run(&f, &job, "2026-11-19T21:00:00Z", 0).await;
        let first = sleep(&f, &bot, &c, ms("2026-11-19T22:00:00Z")).await;
        assert_eq!(first.days_closed, 1);
        let (covered, _) = day_digest(&f, rel);
        assert_eq!(covered, Some(ms("2026-11-19T21:01:00Z")));
        assert!(!is_day_closed(day, covered), "the evening is still open");

        // An event at 23:10, after the 22:00 sleep.
        add_run(&f, &job, "2026-11-19T23:10:00Z", 1).await;
        let next = sleep(&f, &bot, &c, ms("2026-11-20T22:00:00Z")).await;
        assert_eq!(next.days_closed, 1);
        let (covered, body) = day_digest(&f, rel);
        assert!(body.contains("2 runs: 1 ok, 1 failed"), "{body}");
        assert!(is_day_closed(day, covered), "closed only now");
    }

    #[tokio::test]
    async fn day_digests_older_than_30_days_archived() {
        let (f, bot, c) = layout2().await;
        let digest = |trust: &str| {
            format!("---\ntitle: Digest\n{trust}covered_until: 1\n---\n# x\nquiet.\n")
        };
        put(
            &f,
            "digests/day/2026-10-20.md",
            &digest("source_trust: clean\n"),
        );
        put(&f, "digests/day/2026-10-19.md", &digest(""));
        put(
            &f,
            "digests/day/2026-10-21.md",
            &digest("source_trust: clean\n"),
        );
        // W34 ends Sun 23 Aug (more than 12 weeks back); W36 ends Sun 6 Sep.
        put(
            &f,
            "digests/week/2026-W34.md",
            &digest("source_trust: clean\n"),
        );
        put(
            &f,
            "digests/week/2026-W36.md",
            &digest("source_trust: clean\n"),
        );
        sleep(&f, &bot, &c, ms("2026-11-20T22:00:00Z")).await;

        for gone in [
            "digests/day/2026-10-20.md",
            "digests/day/2026-10-19.md",
            "digests/week/2026-W34.md",
        ] {
            assert!(rd(&f, gone).is_none(), "{gone} aged out");
            let archived = rd(&f, &format!("archive/2026-11/{gone}")).unwrap();
            let (fm, _) = frontmatter::parse(&archived).unwrap();
            assert!(fm.source_trust.is_some(), "{gone} carries source_trust");
        }
        assert_eq!(
            frontmatter::parse(&rd(&f, "archive/2026-11/digests/day/2026-10-19.md").unwrap())
                .unwrap()
                .0
                .source_trust,
            Some(Trust::External)
        );
        assert!(rd(&f, "digests/day/2026-10-21.md").is_some());
        assert!(rd(&f, "digests/week/2026-W36.md").is_some());
    }

    /// 41 projects used yesterday and one never used, all recorded at `t0`.
    async fn crowded(f: &Fixture, t0: &str, now: i64, extra: &str) -> String {
        let mut changed = Vec::new();
        for i in 0..41 {
            changed.push(project(
                f,
                &format!("p{i:02}"),
                t0,
                "source_trust: exposed\n",
            ));
        }
        let target = project(f, "old", t0, &format!("source_trust: exposed\n{extra}"));
        changed.push(target.clone());
        f.refresh(&changed, ms(t0)).await;
        for i in 0..41 {
            used(f, &format!("prj-p{i:02}-0000"), now - DAY).await;
        }
        target
    }

    #[tokio::test]
    async fn unused_180_days_archived_read_restores() {
        let (f, bot, c) = layout2().await;
        let t0 = "2026-01-01T00:00:00Z";
        let now = ms(t0) + 200 * DAY;
        let target = crowded(&f, t0, now, "").await;
        let report = sleep(&f, &bot, &c, now).await;
        assert_eq!(report.archived, 1);
        assert!(report.dormant >= 2, "the others off the index stay dormant");
        assert!(rd(&f, &target).is_none());
        let arel = "archive/2026-07/projects/old.md";
        let (fm, _) = frontmatter::parse(&rd(&f, arel).expect("moved, not deleted")).unwrap();
        assert_eq!(fm.status, Some(Status::Archived));
        assert!(fm.source_trust.is_some());
        assert!(f
            .repo
            .get_entity(&bot.id, "prj-old-0000")
            .await
            .unwrap()
            .is_none());
        assert!(!rd(&f, "index.md").unwrap().contains("prj-old-0000"));

        // One read brings it back.
        used(&f, "prj-old-0000", now + 3_600_000).await;
        let report = sleep(&f, &bot, &c, now + 2 * 3_600_000).await;
        assert_eq!(report.archived, 0);
        assert!(rd(&f, arel).is_none());
        let (fm, _) = frontmatter::parse(&rd(&f, &target).unwrap()).unwrap();
        assert_eq!(fm.status, Some(Status::Active));
        let e = f
            .repo
            .get_entity(&bot.id, "prj-old-0000")
            .await
            .unwrap()
            .unwrap();
        assert_ne!(e.status, Status::Archived);
    }

    #[tokio::test]
    async fn pinned_never_archived() {
        let (f, bot, c) = layout2().await;
        let t0 = "2026-01-01T00:00:00Z";
        let now = ms(t0) + 400 * DAY;
        let target = crowded(&f, t0, now, "pinned: true\n").await;
        let report = sleep(&f, &bot, &c, now).await;
        assert_eq!(report.archived, 0);
        assert!(rd(&f, &target).is_some());
        let e = f
            .repo
            .get_entity(&bot.id, "prj-old-0000")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(e.status, Status::Active);
        assert!(rd(&f, "index.md").unwrap().contains("prj-old-0000"));
    }

    #[tokio::test]
    async fn notes_do_not_expire_in_mechanical_mode() {
        let (f, bot, c) = layout2().await;
        sqlx::query("UPDATE kronbots SET consolidation_mode='mechanical' WHERE id=?")
            .bind(&bot.id)
            .execute(&f.repo.pool)
            .await
            .unwrap();
        for text in [
            "CI is slow",
            "Deploys on Friday",
            "Jace prefers short notes",
        ] {
            note(&f, text, None, NoteOrigin::Run).await;
        }
        let t0 = ms("2026-11-01T22:00:00Z");
        for night in 0..30 {
            let report = sleep(&f, &bot, &c, t0 + night * DAY).await;
            assert_eq!(report.notes_expired, 0);
            assert_eq!(report.work.pending_notes.len(), 3);
        }
        let states: Vec<(String, i64)> =
            sqlx::query_as("SELECT state,passes_seen FROM memory_notes WHERE target_scope=?")
                .bind(bot_scope(&bot.id))
                .fetch_all(&f.repo.pool)
                .await
                .unwrap();
        assert_eq!(states, vec![("pending".to_string(), 0); 3]);
    }

    #[tokio::test]
    async fn migration_notes_never_expire() {
        let (f, bot, c) = layout2().await;
        let from_run = note(&f, "From a run", None, NoteOrigin::Run).await;
        let migrated = note(&f, "From MEMORY.md", None, NoteOrigin::Migration).await;
        sqlx::query("UPDATE memory_notes SET passes_seen=20")
            .execute(&f.repo.pool)
            .await
            .unwrap();
        let report = sleep(&f, &bot, &c, ms("2026-11-20T22:00:00Z")).await;
        assert_eq!(report.notes_expired, 1);
        let state = |id: String| {
            let pool = f.repo.pool.clone();
            async move {
                sqlx::query_scalar::<_, String>("SELECT state FROM memory_notes WHERE id=?")
                    .bind(id)
                    .fetch_one(&pool)
                    .await
                    .unwrap()
            }
        };
        assert_eq!(state(from_run.id).await, "expired_unreviewed");
        assert_eq!(state(migrated.id.clone()).await, "pending");
        let pending: Vec<String> = report
            .work
            .pending_notes
            .iter()
            .map(|n| n.id.clone())
            .collect();
        assert_eq!(pending, vec![migrated.id]);
    }

    #[tokio::test]
    async fn fact_candidates_have_up_to_five_similar() {
        let (f, bot, c) = layout2().await;
        let mut ci = String::new();
        for i in 1..=7 {
            ci.push_str(&format!(
                "- (f-000{i} \u{b7} since 2026-11-0{i} \u{b7} bot) CI step {i} takes {i} minutes on macOS\n"
            ));
        }
        f.write(
            "facts/ci.md",
            &fm(
                "fct-ci-0001",
                "fact",
                "CI",
                "2026-11-01T00:00:00Z",
                "source_trust: exposed\n",
            ),
            &ci,
        );
        f.write(
            "facts/release.md",
            &fm(
                "fct-release-0001",
                "fact",
                "Release",
                "2026-11-01T00:00:00Z",
                "source_trust: exposed\n",
            ),
            "- (f-00a1 \u{b7} since 2026-11-01 \u{b7} bot) Release notes ship on Friday\n\
             - (f-00a2 \u{b7} since 2026-11-01 \u{b7} bot) The macOS runner is slow\n",
        );
        f.refresh(
            &["facts/ci.md".into(), "facts/release.md".into()],
            ms("2026-11-01T00:00:00Z"),
        )
        .await;
        note(
            &f,
            "CI takes 14 minutes on macOS",
            Some("fct-ci-0001"),
            NoteOrigin::Run,
        )
        .await;
        note(
            &f,
            "The macOS runner needs a restart",
            None,
            NoteOrigin::Run,
        )
        .await;

        let work = sleep(&f, &bot, &c, ms("2026-11-20T22:00:00Z")).await.work;
        assert_eq!(work.candidates.len(), 2);
        let first = &work.candidates[0];
        assert_eq!(first.id, "c-01");
        assert_eq!(first.text, "CI takes 14 minutes on macOS");
        assert_eq!(first.similar.len(), 5);
        assert!(first
            .similar
            .iter()
            .all(|(_, _, topic)| topic == "fct-ci-0001"));
        let second = &work.candidates[1];
        assert_eq!(second.id, "c-02");
        assert!(
            (1..=5).contains(&second.similar.len()),
            "{:?}",
            second.similar
        );
        assert!(second.similar.iter().any(|(id, _, _)| id == "f-00a2"));
        assert!(work.needs_model());
    }

    fn skill(f: &Fixture, slug: &str, title: &str, body: &str) -> String {
        let rel = format!("skills/{slug}.md");
        f.write(
            &rel,
            &fm(
                &format!("skl-{slug}"),
                "skill",
                title,
                "2026-11-01T00:00:00Z",
                "source_trust: exposed\n",
            ),
            body,
        );
        rel
    }

    #[tokio::test]
    async fn near_identical_skills_listed_as_duplicates() {
        let (f, bot, c) = layout2().await;
        let body = "## When to use\nWriting release notes for Kronloop.\n\
                    ## Steps\n- Collect the merged changes\n- Group them by area\n- Keep it short\n";
        let changed = vec![
            skill(&f, "release-notes-0001", "Release notes for Kronloop", body),
            skill(
                &f,
                "release-notes-0002",
                "Release notes for the Kronloop app",
                &format!("{body}- Link the issues\n"),
            ),
            skill(
                &f,
                "deploy-0001",
                "Deploy the website",
                "## When to use\nShipping the site.\n## Steps\n- Build\n- Upload to the host\n",
            ),
        ];
        f.refresh(&changed, ms("2026-11-01T00:00:00Z")).await;
        let work = sleep(&f, &bot, &c, ms("2026-11-20T22:00:00Z")).await.work;
        assert_eq!(
            work.duplicate_skills,
            vec![(
                "skl-release-notes-0001".to_string(),
                "skl-release-notes-0002".to_string()
            )]
        );
        assert!(work.needs_model());
    }

    #[tokio::test]
    async fn override_revisions_listed_by_file_path() {
        use crate::kronbot::memory::{NewRevision, RevisionSource};
        let (f, bot, c) = layout2().await;
        let t0 = "2026-11-01T00:00:00Z";
        let changed = vec![
            project(&f, "a", t0, "source_trust: exposed\n"),
            project(&f, "b", t0, "source_trust: exposed\n"),
        ];
        f.refresh(&changed, ms(t0)).await;
        let last_good = ms("2026-11-10T22:00:00Z");
        sqlx::query(
            "INSERT INTO memory_consolidations(id,scope,bot_id,trigger,state,started_at,ended_at)
             VALUES('done',?1,?2,'schedule','completed',?3,?3)",
        )
        .bind(scope_of(&bot.id))
        .bind(&bot.id)
        .bind(last_good)
        .execute(&f.repo.pool)
        .await
        .unwrap();
        // a: two overrides after the last good sleep; b: one before it;
        // gone: one after it, but the file no longer exists.
        for (file, at) in [
            ("projects/a.md", last_good + 1),
            ("projects/a.md", last_good + 2),
            ("projects/b.md", last_good - 1),
            ("projects/gone.md", last_good + 3),
        ] {
            let rev = f
                .repo
                .record_revision(
                    &f.dirs,
                    NewRevision {
                        bot: &bot,
                        file,
                        before: Some("old"),
                        after: Some("new"),
                        source: RevisionSource::Run,
                        run_id: None,
                        author: "bot",
                        rank: "bot",
                        source_trust: "exposed",
                        suspect: &[],
                        over_limit: false,
                        r#override: true,
                        orphaned: false,
                        consolidation_id: None,
                        entity_id: None,
                    },
                )
                .await
                .unwrap();
            sqlx::query("UPDATE kronbot_memory_revisions SET created_at=? WHERE id=?")
                .bind(at)
                .bind(&rev.id)
                .execute(&f.repo.pool)
                .await
                .unwrap();
        }
        let work = sleep(&f, &bot, &c, ms("2026-11-20T22:00:00Z")).await.work;
        assert_eq!(work.overrides, vec!["projects/a.md".to_string()]);
        assert!(work.needs_model());
    }

    #[tokio::test]
    async fn skill_5_uses_1_good_flagged_review() {
        let (f, bot, c) = layout2().await;
        let changed = vec![
            skill(&f, "weak-0001", "Weak", "## Steps\n- Guess\n"),
            skill(&f, "fine-0001", "Fine", "## Steps\n- Measure twice\n"),
        ];
        f.refresh(&changed, ms("2026-11-01T00:00:00Z")).await;
        let at = ms("2026-11-10T00:00:00Z");
        for (id, good) in [("skl-weak-0001", 1), ("skl-fine-0001", 2)] {
            for i in 0..5 {
                used(&f, id, at + i).await;
                sqlx::query(
                    "INSERT INTO memory_skill_outcomes(scope,skill_id,run_id,outcome,at) VALUES(?1,?2,NULL,?3,?4)",
                )
                .bind(scope_of(&bot.id))
                .bind(id)
                .bind(if i < good { "good" } else { "bad" })
                .bind(at + i)
                .execute(&f.repo.pool)
                .await
                .unwrap();
            }
        }
        let work = sleep(&f, &bot, &c, ms("2026-11-20T22:00:00Z")).await.work;
        assert_eq!(work.review_skills, vec!["skl-weak-0001".to_string()]);
        assert!(work.needs_model());
    }

    #[tokio::test]
    async fn snapshot_prune_survives_moved_data_dir() {
        let (f, bot, _c) = layout2().await;
        project(
            &f,
            "kron",
            "2026-01-01T00:00:00Z",
            "source_trust: exposed\n",
        );
        let t0 = ms("2026-11-01T22:00:00Z");
        f.repo.snapshot_nightly(&f.dirs, &bot, t0).await.unwrap();
        f.repo
            .snapshot_nightly(&f.dirs, &bot, t0 + DAY)
            .await
            .unwrap();
        // The data directory was moved: every stored path names the old place.
        sqlx::query(
            "UPDATE memory_snapshots SET path = '/elsewhere/old-home/nightly/' || \
             substr(path, length(path) - 9)",
        )
        .execute(&f.repo.pool)
        .await
        .unwrap();
        f.repo
            .snapshot_nightly(&f.dirs, &bot, t0 + DAY + 60_000)
            .await
            .unwrap();
        let nightly = f.dirs.kronbot_snapshots_dir(&bot.id).join("nightly");
        for date in ["2026-11-01", "2026-11-02"] {
            assert!(
                nightly.join(date).join("projects/kron.md").is_file(),
                "{date} kept"
            );
        }
    }

    #[tokio::test]
    async fn snapshots_keep_30_daily_12_monthly() {
        let (f, bot, c) = layout2().await;
        project(
            &f,
            "kron",
            "2026-01-01T00:00:00Z",
            "source_trust: exposed\n",
        );
        let objects = f.dirs.kronbot_objects_dir(&bot.id);
        std::fs::create_dir_all(&objects).unwrap();
        std::fs::write(objects.join("0123abcd"), "before-copy").unwrap();

        let t0 = ms("2025-01-01T22:00:00Z");
        for d in 0..450 {
            f.repo
                .snapshot_nightly(&f.dirs, &bot, t0 + d * DAY)
                .await
                .unwrap();
        }
        let rows: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT kind,date,path FROM memory_snapshots WHERE scope=? ORDER BY kind,date",
        )
        .bind(bot_scope(&bot.id))
        .fetch_all(&f.repo.pool)
        .await
        .unwrap();
        let daily: Vec<&str> = rows
            .iter()
            .filter(|r| r.0 == "daily")
            .map(|r| r.1.as_str())
            .collect();
        let monthly: Vec<&str> = rows
            .iter()
            .filter(|r| r.0 == "monthly")
            .map(|r| r.1.as_str())
            .collect();
        assert_eq!(daily.len(), 30);
        assert_eq!(daily.first(), Some(&"2026-02-25"));
        assert_eq!(daily.last(), Some(&"2026-03-26"));
        assert_eq!(monthly.len(), 12);
        assert_eq!(monthly.first(), Some(&"2025-04"));
        assert_eq!(monthly.last(), Some(&"2026-03"));

        let nightly = f.dirs.kronbot_snapshots_dir(&bot.id).join("nightly");
        let on_disk: BTreeSet<String> = std::fs::read_dir(&nightly)
            .unwrap()
            .flatten()
            .map(|e| e.path().to_string_lossy().into_owned())
            .collect();
        let kept: BTreeSet<String> = rows.iter().map(|r| r.2.clone()).collect();
        assert_eq!(on_disk, kept);
        assert_eq!(on_disk.len(), 30 + 11);
        assert!(nightly.join("2025-04-01/projects/kron.md").is_file());
        // The before-copies are never touched.
        assert_eq!(
            std::fs::read_to_string(objects.join("0123abcd")).unwrap(),
            "before-copy"
        );

        let report = sleep(&f, &bot, &c, t0 + 450 * DAY).await;
        let snap = report.snapshot.unwrap();
        assert!(snap.join("projects/kron.md").is_file());
        assert!(snap.join("index.md").is_file());
    }

    #[tokio::test]
    async fn part_a_twice_is_idempotent() {
        let (f, bot, c) = layout2().await;
        let job = job(&f).await;
        let t0 = "2026-01-01T00:00:00Z";
        let now = ms("2026-07-20T22:00:00Z");
        crowded(&f, t0, now, "").await;
        add_run(&f, &job, "2026-07-18T09:00:00Z", 0).await;
        add_run(&f, &job, "2026-07-20T09:00:00Z", 1).await;
        put(
            &f,
            "digests/day/2026-05-01.md",
            "---\ntitle: Old\nsource_trust: clean\n---\n# old\n",
        );
        note(&f, "CI is slow", None, NoteOrigin::Run).await;

        let first = sleep(&f, &bot, &c, now).await;
        assert_eq!(first.archived, 1);
        assert!(first.days_closed >= 2);
        let kronbot_dir = f.dirs.kronbot_dir(&bot.id);
        let entities = || async {
            sqlx::query_as::<_, (String, String, String, String)>(
                "SELECT id,status,path,content_hash FROM memory_entities ORDER BY id",
            )
            .fetch_all(&f.repo.pool)
            .await
            .unwrap()
        };
        let counts = || async {
            sqlx::query_as::<_, (i64, i64, i64)>(
                "SELECT (SELECT count(*) FROM kronbot_memory_revisions),
                        (SELECT count(*) FROM memory_snapshots),
                        (SELECT count(*) FROM memory_notes WHERE state='pending')",
            )
            .fetch_one(&f.repo.pool)
            .await
            .unwrap()
        };
        let before = (tree(&kronbot_dir), entities().await, counts().await);

        let second = sleep(&f, &bot, &c, now + 60_000).await;
        assert_eq!(second.days_closed, 0);
        assert_eq!(second.archived, 0);
        assert_eq!(second.notes_expired, 0);
        assert_eq!(second.dormant, first.dormant);
        let after = (tree(&kronbot_dir), entities().await, counts().await);
        assert_eq!(
            before.0.keys().collect::<Vec<_>>(),
            after.0.keys().collect::<Vec<_>>()
        );
        assert!(before.0 == after.0, "no file changed");
        assert_eq!(before.1, after.1);
        assert_eq!(before.2, after.2);
    }

    #[tokio::test]
    async fn layout_1_refused_memory_off_untouched() {
        let f = Fixture::new().await;
        let (g, bot2, c) = layout2().await;
        assert!(f.repo.sleep_part_a(&f.dirs, &f.bot, &c, 0).await.is_err());
        let mut off = bot2.clone();
        off.memory_enabled = false;
        let report = g
            .repo
            .sleep_part_a(&g.dirs, &off, &c, ms("2026-11-20T22:00:00Z"))
            .await
            .unwrap();
        assert!(report.snapshot.is_none());
        assert!(rd(&g, "index.md").is_none());
    }
}
