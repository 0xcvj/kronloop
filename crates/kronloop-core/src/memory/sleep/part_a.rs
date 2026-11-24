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
    chrono::DateTime::from_timestamp_millis(ms).ok_or_else(|| invalid("now", format!("{ms} is not a time")))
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

/// Writes `text` at `rel` under `memory/` through real folders only.
fn write_rel(memory: &std::path::Path, rel: &str, text: &str) -> CoreResult<()> {
    let parts: Vec<&str> = rel.split('/').collect();
    let (name, dirs) = parts.split_last().ok_or_else(|| invalid("file", "empty path"))?;
    let dir = real_dir(memory, dirs, true)?;
    safe_write(&dir.join(name), text)
}

/// `archive/<month>/<rel>`, or a name with 4 hex added when other text is
/// already there.
fn free_archive_rel(memory: &std::path::Path, month: &str, rel: &str, text: &str) -> CoreResult<String> {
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
            return Err(invalid("consolidation_id", format!("{} is not this bot's sleep", c.id)));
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
                    found.push((format!("archive/{month}/{}/{name}", kind.dir()), format!("{}/{name}", kind.dir())));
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
            self.refresh_after_change_at(dirs, bot, &changed, now).await?;
        }
        Ok(())
    }

    /// Dormant with no use for 180 days: moved to `archive/<month>/` with
    /// status `archived` (spec §5.4). Pinned things and the playbook never
    /// leave. Returns how many files moved.
    async fn archive_unused(&self, dirs: &Dirs, bot: &Kronbot, now: i64) -> CoreResult<usize> {
        let memory = dirs.kronbot_memory_dir(&bot.id);
        let month = to_time(now)?.format("%Y-%m").to_string();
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
            self.refresh_after_change_at(dirs, bot, &changed, now).await?;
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
    async fn find_model_work(&self, dirs: &Dirs, bot: &Kronbot, now: i64) -> CoreResult<ModelWork> {
        let memory = dirs.kronbot_memory_dir(&bot.id);
        let cutoff = self.last_good_sleep_end(&bot.id).await?.unwrap_or(i64::MIN);
        let pending_notes = self.list_notes(&bot.id, Some(NoteState::Pending)).await?;
        let candidates = self.reconcile_candidates(dirs, bot, &pending_notes, cutoff).await?;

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
                    let (x, y) = if a.id <= b.id { (&a.id, &b.id) } else { (&b.id, &a.id) };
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

        let overrides: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM kronbot_memory_revisions
             WHERE kronbot_id=?1 AND created_at>?2 AND \"override\"=1
               AND trust_cleared_at IS NULL AND purged_at IS NULL
             ORDER BY created_at, id",
        )
        .bind(&bot.id)
        .bind(cutoff)
        .fetch_all(&self.pool)
        .await?;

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
        let today = to_time(now)?.date_naive();
        let first = today - chrono::Duration::days(MAX_POLISH_DAYS as i64 - 1);
        let dir = match real_dir(&dirs.kronbot_memory_dir(&bot.id), &["digests", "day"], false) {
            Ok(dir) => dir,
            Err(CoreError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut days: Vec<(chrono::NaiveDate, String)> = std::fs::read_dir(&dir)?
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .filter_map(|e| e.file_name().into_string().ok())
            .filter_map(|n| day_of_digest_name(&n).map(|d| (d, n)))
            .filter(|(d, _)| *d >= first && *d <= today)
            .collect();
        days.sort_by(|a, b| b.0.cmp(&a.0));
        let mut out = Vec::new();
        for (_, name) in days {
            let Some(text) = read_optional(&dir.join(&name))? else {
                continue;
            };
            let by_sleep = frontmatter::parse(&text).is_ok_and(|(fm, _)| fm.author == Some(Author::Sleep));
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

        // (text, rank, trust, own fact id, topic)
        let mut raw: Vec<(String, Rank, Trust, Option<String>, Option<String>)> = Vec::new();
        let mut notes: Vec<&Note> = pending.iter().filter(|n| n.kind == NoteKind::Fact).collect();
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
                let Some(added) = line.strip_prefix('+').filter(|_| !line.starts_with("+++")) else {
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
                    fact.rank.or_else(|| Rank::parse(&rank)).unwrap_or(Rank::Bot),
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
