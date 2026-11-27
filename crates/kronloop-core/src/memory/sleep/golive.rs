//! Sleep part C, step 18 (spec §7.2, §7.6): checked files go live one by
//! one, each with `safe_write` and one revision (author `sleep`, source
//! `consolidation`, carrying the consolidation id). Notes are marked in the
//! same database transaction as their file's revision row. Nothing is
//! hard-deleted: a removed file moves to `archive/<month>/`, a removed fact
//! line to `archive/<month>/retired-facts.md`. Also: holding a run for the
//! owner, and applying or discarding a held run.
//!
//! These functions take no lock and no claim (the caller holds the claim
//! and the exclusive bot lock) and never start a process.

use super::checks::{check_scratch, Checked, Guard, LiveState, NoteMark, Reject, ScratchFile};
use super::scratch::{layout2_only, Scratch};
use super::{now_ms, Consolidation, SleepFigures, SleepState};
use crate::db::Repo;
use crate::kronbot::memory::{read_optional, safe_write, RevisionSource};
use crate::kronbot::Kronbot;
use crate::memory::frontmatter;
use crate::memory::manifest::{self, object_path, sha256_hex, store_object};
use crate::memory::Status;
use crate::paths::Dirs;
use crate::{CoreError, CoreResult};
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Component, Path};

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct GoLiveReport {
    /// Live paths written or moved to the archive.
    pub changed: Vec<String>,
    /// Archive paths written (moved files, retired fact lines).
    pub archived: Vec<String>,
    pub revision_ids: Vec<String>,
    /// Notes marked merged, dropped or conflict.
    pub notes_resolved: usize,
    /// Notes whose `passes_seen` went up.
    pub notes_seen: usize,
    pub conflicts_opened: Vec<String>,
    /// Accepted files left alone because the live file was no longer the
    /// one checked, or the write was refused.
    pub skipped: Vec<String>,
}

fn invalid(id: &str, message: &str) -> CoreError {
    CoreError::Validation {
        field: "consolidation_id".into(),
        message: format!("{id}: {message}"),
    }
}

fn plain_rel(rel: &str) -> bool {
    !rel.is_empty()
        && Path::new(rel)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

/// Writes (`Some`) or removes (`None`) `root/rel` without following a
/// link: every folder on the way must be a real directory inside the
/// resolved root. `Ok(false)`: refused, nothing touched.
pub(super) fn put_live(
    root: &Path,
    canon: &Path,
    rel: &str,
    content: Option<&str>,
) -> CoreResult<bool> {
    if !plain_rel(rel) {
        return Ok(false);
    }
    let parts: Vec<String> = Path::new(rel)
        .parent()
        .map(|p| {
            p.components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    let parent = match manifest::real_dir(root, &parts, content.is_some()) {
        Ok(p) => p,
        Err(CoreError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(content.is_none());
        }
        Err(_) => return Ok(false),
    };
    if !manifest::resolves_inside(&parent, canon) {
        return Ok(false);
    }
    let path = root.join(rel);
    match std::fs::symlink_metadata(&path) {
        Ok(m) if m.file_type().is_symlink() => std::fs::remove_file(&path)?,
        Ok(m) if !m.is_file() => return Ok(false),
        _ => {}
    }
    match content {
        Some(text) => safe_write(&path, text)?,
        None => match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        },
    }
    Ok(true)
}

/// The archived copy of a file leaving the live folder.
fn retire_text(
    text: &str,
    status: Status,
    superseded_by: Option<&str>,
    now: DateTime<Utc>,
) -> String {
    match frontmatter::parse(text) {
        Ok((mut fm, body)) => {
            fm.status = Some(status);
            fm.valid_until = fm
                .valid_until
                .or(Some(crate::memory::localtime::date_of(&now)));
            fm.updated_at = Some(now);
            if let Some(by) = superseded_by {
                fm.superseded_by = Some(by.to_string());
            }
            frontmatter::render(&fm, &body)
        }
        Err(_) => text.to_string(),
    }
}

/// `archive/<month>/<rel>`, or a name with 4 hex added when another text
/// is already there.
fn archive_rel(root: &Path, month: &str, rel: &str, text: &str) -> String {
    let base = format!("archive/{month}/{rel}");
    match read_optional(&root.join(&base)) {
        Ok(None) => base,
        Ok(Some(t)) if t == text => base,
        _ => {
            let stem = base.trim_end_matches(".md");
            let hex = &uuid::Uuid::new_v4().simple().to_string()[..4];
            format!("{stem}-{hex}.md")
        }
    }
}

pub(super) struct SleepRev<'a> {
    pub bot: &'a Kronbot,
    pub consolidation_id: &'a str,
    pub file: &'a str,
    pub before: Option<&'a str>,
    pub after: Option<&'a str>,
    pub source: RevisionSource,
    pub author: &'a str,
    pub rank: &'a str,
    pub trust: &'a str,
    pub entity_id: Option<&'a str>,
}

/// Inserts one revision row inside `tx`. The before-copy is the
/// content-addressed object of `before` (stored first, never removed).
pub(super) async fn insert_revision(
    tx: &mut sqlx::SqliteConnection,
    dirs: &Dirs,
    r: SleepRev<'_>,
) -> CoreResult<String> {
    let object = store_object(dirs, &r.bot.id, r.before.unwrap_or(""))?;
    let snapshot = object_path(dirs, &r.bot.id, &object)?;
    let id = uuid::Uuid::now_v7().to_string();
    let diff = similar::TextDiff::from_lines(r.before.unwrap_or(""), r.after.unwrap_or(""))
        .unified_diff()
        .header("before", "after")
        .to_string();
    let source = serde_json::to_value(r.source)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| "consolidation".into());
    sqlx::query(
        "INSERT INTO kronbot_memory_revisions (id,kronbot_id,run_id,source,file,before_hash,after_hash,
           snapshot_path,diff,over_limit,created_at,scope,author,rank,source_trust,suspect,consolidation_id,
           entity_id,\"override\",orphaned)
         VALUES (?,?,NULL,?,?,?,?,?,?,0,?,'bot',?,?,?,'[]',?,?,0,0)",
    )
    .bind(&id)
    .bind(&r.bot.id)
    .bind(source)
    .bind(r.file)
    .bind(r.before.map(|t| sha256_hex(t.as_bytes())))
    .bind(r.after.map(|t| sha256_hex(t.as_bytes())))
    .bind(snapshot.to_string_lossy().into_owned())
    .bind(diff)
    .bind(now_ms())
    .bind(r.author)
    .bind(r.rank)
    .bind(r.trust)
    .bind(r.consolidation_id)
    .bind(r.entity_id)
    .execute(&mut *tx)
    .await?;
    Ok(id)
}

fn now_dt() -> DateTime<Utc> {
    DateTime::from_timestamp_millis(now_ms()).unwrap_or_else(Utc::now)
}

impl Repo {
    /// Spec §7.2 step 18, then step 19 (index, links, search rows).
    pub async fn go_live(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
        c: &Consolidation,
        checked: &Checked,
    ) -> CoreResult<GoLiveReport> {
        layout2_only(bot)?;
        if c.bot_id != bot.id {
            return Err(invalid(&c.id, "belongs to another bot"));
        }
        let root = dirs.kronbot_memory_dir(&bot.id);
        let canon = std::fs::canonicalize(&root)?;
        let now = now_dt();
        let month = crate::memory::localtime::month_of_time(&now);
        let mut report = GoLiveReport::default();
        let mut retired_lines: Vec<String> = Vec::new();

        for a in &checked.accepted {
            let before = read_optional(&root.join(&a.rel))?;
            if before.as_deref().map(|t| sha256_hex(t.as_bytes())) != a.base_hash {
                report.skipped.push(a.rel.clone());
                continue;
            }
            let filed: Vec<&str> = match (&a.content, &a.entity_id) {
                (Some(_), Some(id)) => checked
                    .note_marks
                    .iter()
                    .filter_map(|m| match m {
                        NoteMark::Filed { note_id, into } if into == id => Some(note_id.as_str()),
                        _ => None,
                    })
                    .collect(),
                _ => vec![],
            };
            let rank = a.rank.as_str();
            let trust = a.trust.as_str();
            match &a.content {
                Some(text) => {
                    if !put_live(&root, &canon, &a.rel, Some(text))? {
                        report.skipped.push(a.rel.clone());
                        continue;
                    }
                    let result = self
                        .revision_with_notes(dirs, bot, c, a, before.as_deref(), Some(text), &filed)
                        .await;
                    match result {
                        Ok(id) => report.revision_ids.push(id),
                        Err(e) => {
                            put_live(&root, &canon, &a.rel, before.as_deref())?;
                            return Err(e);
                        }
                    }
                    report.notes_resolved += filed.len();
                    report.changed.push(a.rel.clone());
                }
                None => {
                    let Some(old) = before.as_deref() else {
                        report.skipped.push(a.rel.clone());
                        continue;
                    };
                    let status = a.archive_status.unwrap_or(Status::Retired);
                    let archived = retire_text(old, status, a.superseded_by.as_deref(), now);
                    let arel = archive_rel(&root, &month, &a.rel, &archived);
                    let aprev = read_optional(&root.join(&arel))?;
                    if !put_live(&root, &canon, &arel, Some(&archived))? {
                        report.skipped.push(a.rel.clone());
                        continue;
                    }
                    let mut tx = self.pool.begin().await?;
                    let rev = SleepRev {
                        bot,
                        consolidation_id: &c.id,
                        file: &arel,
                        before: aprev.as_deref(),
                        after: Some(&archived),
                        source: RevisionSource::Consolidation,
                        author: "sleep",
                        rank,
                        trust,
                        entity_id: a.entity_id.as_deref(),
                    };
                    let arev = insert_revision(&mut tx, dirs, rev).await?;
                    tx.commit().await?;
                    report.revision_ids.push(arev);
                    report.archived.push(arel);
                    if !put_live(&root, &canon, &a.rel, None)? {
                        report.skipped.push(a.rel.clone());
                        continue;
                    }
                    let id = self
                        .revision_with_notes(dirs, bot, c, a, Some(old), None, &[])
                        .await?;
                    report.revision_ids.push(id);
                    report.changed.push(a.rel.clone());
                }
            }
            retired_lines.extend(a.retired_facts.iter().cloned());
        }

        // Retired fact lines: appended, never dropped.
        if !retired_lines.is_empty() {
            let rel = format!("archive/{month}/retired-facts.md");
            let prev = read_optional(&root.join(&rel))?;
            let mut text = prev.clone().unwrap_or_default();
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            for line in &retired_lines {
                text.push_str(line);
                text.push('\n');
            }
            if put_live(&root, &canon, &rel, Some(&text))? {
                let mut tx = self.pool.begin().await?;
                let id = insert_revision(
                    &mut tx,
                    dirs,
                    SleepRev {
                        bot,
                        consolidation_id: &c.id,
                        file: &rel,
                        before: prev.as_deref(),
                        after: Some(&text),
                        source: RevisionSource::Consolidation,
                        author: "sleep",
                        rank: "bot",
                        trust: checked
                            .accepted
                            .iter()
                            .map(|a| a.trust)
                            .max_by_key(|t| match t {
                                crate::memory::Trust::Owner => 0,
                                crate::memory::Trust::Clean => 1,
                                crate::memory::Trust::Exposed => 2,
                                crate::memory::Trust::External => 3,
                            })
                            .unwrap_or(crate::memory::Trust::Exposed)
                            .as_str(),
                        entity_id: None,
                    },
                )
                .await?;
                tx.commit().await?;
                report.revision_ids.push(id);
                report.archived.push(rel);
            }
        }

        // Marks without a file, owner conflicts, passes seen.
        let now_ms = now_ms();
        let mut tx = self.pool.begin().await?;
        for m in &checked.note_marks {
            match m {
                NoteMark::Filed { .. } => {}
                NoteMark::Dropped { note_id } => {
                    report.notes_resolved += sqlx::query(
                        "UPDATE memory_notes SET state='dropped',resolved_by=?2,resolved_at=?3
                         WHERE id=?1 AND state='pending'",
                    )
                    .bind(note_id)
                    .bind(&c.id)
                    .bind(now_ms)
                    .execute(&mut *tx)
                    .await?
                    .rows_affected() as usize;
                }
                NoteMark::Question { note_id, text } => {
                    let n = sqlx::query(
                        "UPDATE memory_notes SET state='conflict',resolved_by=?2,resolved_at=?3
                         WHERE id=?1 AND state='pending'",
                    )
                    .bind(note_id)
                    .bind(&c.id)
                    .bind(now_ms)
                    .execute(&mut *tx)
                    .await?
                    .rows_affected();
                    if n > 0 {
                        report.notes_resolved += 1;
                        let id = uuid::Uuid::now_v7().to_string();
                        let question = if text.trim().is_empty() {
                            "Sleep found a conflict for this note.".to_string()
                        } else {
                            text.clone()
                        };
                        sqlx::query(
                            "INSERT INTO memory_conflicts(id,bot_id,note_id,question,created_at)
                             VALUES(?,?,?,?,?)",
                        )
                        .bind(&id)
                        .bind(&bot.id)
                        .bind(note_id)
                        .bind(question)
                        .bind(now_ms)
                        .execute(&mut *tx)
                        .await?;
                        report.conflicts_opened.push(id);
                    }
                }
            }
        }
        for (rel, why) in &checked.rejected {
            if *why != Reject::NeedsOwner {
                continue;
            }
            let entity = read_optional(&root.join(rel))
                .ok()
                .flatten()
                .and_then(|t| frontmatter::parse(&t).ok())
                .and_then(|(fm, _)| fm.id);
            let open: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM memory_conflicts
                 WHERE bot_id=? AND state='open' AND entity_id IS ? AND note_id IS NULL)",
            )
            .bind(&bot.id)
            .bind(&entity)
            .fetch_one(&mut *tx)
            .await?;
            if open {
                continue;
            }
            let id = uuid::Uuid::now_v7().to_string();
            sqlx::query(
                "INSERT INTO memory_conflicts(id,bot_id,entity_id,question,created_at)
                 VALUES(?,?,?,?,?)",
            )
            .bind(&id)
            .bind(&bot.id)
            .bind(&entity)
            .bind(format!(
                "Sleep wanted to change {rel}, which holds what you stated, without a note from you. Should it change?"
            ))
            .bind(now_ms)
            .execute(&mut *tx)
            .await?;
            report.conflicts_opened.push(id);
        }
        for note_id in &checked.offered_notes {
            report.notes_seen += sqlx::query(
                "UPDATE memory_notes SET passes_seen=passes_seen+1 WHERE id=? AND target_scope=?",
            )
            .bind(note_id)
            .bind(crate::memory::index::scope_of(&bot.id))
            .execute(&mut *tx)
            .await?
            .rows_affected() as usize;
        }
        tx.commit().await?;

        if !report.changed.is_empty() {
            self.refresh_after_change_at(dirs, bot, &report.changed, now_ms)
                .await?;
        }
        Ok(report)
    }

    /// One revision row for `a` plus its filed notes, in one transaction.
    #[allow(clippy::too_many_arguments)]
    async fn revision_with_notes(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
        c: &Consolidation,
        a: &ScratchFile,
        before: Option<&str>,
        after: Option<&str>,
        filed: &[&str],
    ) -> CoreResult<String> {
        let mut tx = self.pool.begin().await?;
        let id = insert_revision(
            &mut tx,
            dirs,
            SleepRev {
                bot,
                consolidation_id: &c.id,
                file: &a.rel,
                before,
                after,
                source: RevisionSource::Consolidation,
                author: "sleep",
                rank: a.rank.as_str(),
                trust: a.trust.as_str(),
                entity_id: a.entity_id.as_deref(),
            },
        )
        .await?;
        for note_id in filed {
            sqlx::query(
                "UPDATE memory_notes SET state='merged',resolved_by=?2,resolved_into=?3,resolved_at=?4
                 WHERE id=?1 AND state='pending'",
            )
            .bind(note_id)
            .bind(&c.id)
            .bind(&a.entity_id)
            .bind(now_ms())
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(id)
    }

    /// A guard tripped (spec §7.6): nothing goes live; the row keeps the
    /// base hash of every file the run wants to change and ends `held`.
    pub async fn hold_consolidation(
        &self,
        c: &Consolidation,
        guard: Guard,
        checked: &Checked,
    ) -> CoreResult<()> {
        let base: BTreeMap<String, Option<String>> = checked
            .accepted
            .iter()
            .map(|a| (a.rel.clone(), a.base_hash.clone()))
            .collect();
        let json = serde_json::to_string(&base).map_err(|e| CoreError::Internal(e.to_string()))?;
        let n = sqlx::query(
            "UPDATE memory_consolidations SET base_hashes=? WHERE id=? AND state='running'",
        )
        .bind(json)
        .bind(&c.id)
        .execute(&self.pool)
        .await?
        .rows_affected();
        if n == 0 {
            return Err(invalid(&c.id, "no running claim"));
        }
        let figures = SleepFigures {
            notes_in: checked.offered_notes.len() as i64,
            files_rejected: checked.rejected.len() as i64,
            guard_reason: Some(guard.as_str().into()),
            ..c.figures.clone()
        };
        self.finish_consolidation(&c.id, SleepState::Held, &figures)
            .await
    }

    /// The owner's `sleep-apply`: a compare-and-swap on the stored base
    /// hashes. Any live file changed since: nothing is written and the row
    /// becomes `superseded`. Otherwise the scratch output is checked again
    /// against the live folder and goes live; the row becomes `completed`.
    pub async fn apply_held(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
        consolidation_id: &str,
    ) -> CoreResult<SleepState> {
        layout2_only(bot)?;
        let row: Option<Consolidation> =
            sqlx::query_as("SELECT * FROM memory_consolidations WHERE id=? AND bot_id=?")
                .bind(consolidation_id)
                .bind(&bot.id)
                .fetch_optional(&self.pool)
                .await?;
        let row = row.ok_or_else(|| invalid(consolidation_id, "no such sleep for this bot"))?;
        if row.state != SleepState::Held {
            return Err(invalid(consolidation_id, "is not held"));
        }
        let live = LiveState::read(dirs, bot)?;
        let stale = row
            .base_hashes
            .iter()
            .any(|(rel, base)| live.hash(rel).map(str::to_string) != *base);
        let checked = if stale {
            None
        } else {
            let scratch = Scratch::load(dirs, &bot.id, consolidation_id)?;
            let known = self.known_hosts(&bot.id).await?;
            let checked = check_scratch(dirs, bot, &scratch, &live, &known)?;
            let changed_since = checked
                .rejected
                .iter()
                .any(|(_, r)| *r == Reject::ChangedDuringSleep);
            (!changed_since).then_some(checked)
        };
        let Some(checked) = checked else {
            self.end_held(consolidation_id, SleepState::Superseded, None)
                .await?;
            return Ok(SleepState::Superseded);
        };
        let report = self.go_live(dirs, bot, &row, &checked).await?;
        self.end_held(
            consolidation_id,
            SleepState::Completed,
            Some(report.changed.len() as i64),
        )
        .await?;
        Ok(SleepState::Completed)
    }

    /// The owner's `sleep-discard`: the held row ends `discarded`.
    pub async fn discard_held(&self, consolidation_id: &str) -> CoreResult<()> {
        self.end_held(consolidation_id, SleepState::Discarded, None)
            .await
    }

    async fn end_held(
        &self,
        id: &str,
        state: SleepState,
        files_changed: Option<i64>,
    ) -> CoreResult<()> {
        let n = sqlx::query(
            "UPDATE memory_consolidations SET state=?2,ended_at=?3,
                 files_changed=coalesce(?4,files_changed)
             WHERE id=?1 AND state='held'",
        )
        .bind(id)
        .bind(state)
        .bind(now_ms())
        .bind(files_changed)
        .execute(&self.pool)
        .await?
        .rows_affected();
        if n == 0 {
            return Err(invalid(id, "is not held"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::sleep::checks::tests::{
        bot_fixture, fact_body, note, scratch_with, sdel, seed_six, srd, sw, FxExt,
    };
    use crate::memory::sleep::checks::whole_run_guards;
    use crate::memory::sleep::scratch::NOTES_MD;
    use crate::memory::sleep::{ModelWork, ReconcileCandidate};
    use crate::memory::{Rank, Trust};

    async fn state_of(f: &crate::memory::index::test_support::Fixture, id: &str) -> String {
        sqlx::query_scalar("SELECT state FROM memory_consolidations WHERE id=?")
            .bind(id)
            .fetch_one(&f.repo.pool)
            .await
            .unwrap()
    }

    fn month() -> String {
        crate::memory::localtime::month_of_time(&now_dt())
    }

    #[tokio::test]
    async fn apply_held_after_change_is_superseded_writes_nothing() {
        let f = bot_fixture().await;
        seed_six(&f);
        let (c_row, s) = scratch_with(
            &f,
            ModelWork {
                over_limit: vec!["people/p1.md".into(), "people/p2.md".into()],
                ..ModelWork::default()
            },
        )
        .await;
        sw(
            &s,
            "people/p1.md",
            &srd(&s, "people/p1.md").replace("number 1", "one"),
        );
        sdel(&s, "people/p2.md");
        let live = LiveState::read(&f.dirs, &f.bot).unwrap();
        let checked = check_scratch(&f.dirs, &f.bot, &s, &live, &Default::default()).unwrap();
        // 1 of 7 active removed: under 25%, so force the hold.
        assert_eq!(whole_run_guards(&checked, &live), None);
        f.repo
            .hold_consolidation(&c_row, Guard::TooManyRemovals, &checked)
            .await
            .unwrap();
        assert_eq!(state_of(&f, &c_row.id).await, "held");

        // The owner edits p2 after the hold: apply is refused as a whole.
        let hand = f.read("people/p2.md").replace("number 2", "two (owner)");
        std::fs::write(f.memory_dir().join("people/p2.md"), &hand).unwrap();
        let p1 = f.read("people/p1.md");
        let revs_before: i64 = sqlx::query_scalar("SELECT count(*) FROM kronbot_memory_revisions")
            .fetch_one(&f.repo.pool)
            .await
            .unwrap();
        let state = f.repo.apply_held(&f.dirs, &f.bot, &c_row.id).await.unwrap();
        assert_eq!(state, SleepState::Superseded);
        assert_eq!(state_of(&f, &c_row.id).await, "superseded");
        assert_eq!(f.read("people/p1.md"), p1);
        assert_eq!(f.read("people/p2.md"), hand);
        let revs_after: i64 = sqlx::query_scalar("SELECT count(*) FROM kronbot_memory_revisions")
            .fetch_one(&f.repo.pool)
            .await
            .unwrap();
        assert_eq!(revs_before, revs_after);
        assert!(f.repo.apply_held(&f.dirs, &f.bot, &c_row.id).await.is_err());
    }

    #[tokio::test]
    async fn apply_held_unchanged_goes_live_and_discard_ends_row() {
        let f = bot_fixture().await;
        seed_six(&f);
        let (c_row, s) = scratch_with(
            &f,
            ModelWork {
                over_limit: vec!["people/p1.md".into()],
                ..ModelWork::default()
            },
        )
        .await;
        sw(
            &s,
            "people/p1.md",
            &srd(&s, "people/p1.md").replace("number 1", "one"),
        );
        let live = LiveState::read(&f.dirs, &f.bot).unwrap();
        let checked = check_scratch(&f.dirs, &f.bot, &s, &live, &Default::default()).unwrap();
        f.repo
            .hold_consolidation(&c_row, Guard::ReadPathCollapses, &checked)
            .await
            .unwrap();
        assert!(!f.read("people/p1.md").contains("one"));
        let state = f.repo.apply_held(&f.dirs, &f.bot, &c_row.id).await.unwrap();
        assert_eq!(state, SleepState::Completed);
        assert!(f.read("people/p1.md").contains("Person one"));
        assert_eq!(state_of(&f, &c_row.id).await, "completed");
        assert!(f.repo.discard_held(&c_row.id).await.is_err());

        let (c2, _) = scratch_with(&f, ModelWork::default()).await;
        f.repo
            .hold_consolidation(&c2, Guard::ScratchUnsafe, &checked)
            .await
            .unwrap();
        f.repo.discard_held(&c2.id).await.unwrap();
        assert_eq!(state_of(&f, &c2.id).await, "discarded");
    }

    #[tokio::test]
    async fn go_live_marks_notes_in_the_revision_tx_and_counts_passes() {
        let f = bot_fixture().await;
        seed_six(&f);
        f.file(
            "facts/ci.md",
            "fct-ci-0001",
            "fact",
            "clean",
            &fact_body(&[("f-0001", "bot", "CI is fast")]),
        );
        let n1 = note(&f, "n1", "CI runs on Ubuntu", Rank::Bot, Trust::Clean).await;
        let n2 = note(&f, "n2", "Lunch was nice", Rank::Bot, Trust::Clean).await;
        let n3 = note(&f, "n3", "Untouched note", Rank::Bot, Trust::Clean).await;
        let (c_row, s) = scratch_with(
            &f,
            ModelWork {
                pending_notes: vec![n1, n2, n3],
                over_limit: vec!["facts/ci.md".into()],
                ..ModelWork::default()
            },
        )
        .await;
        sw(
            &s,
            "facts/ci.md",
            &format!("{}- CI runs on Ubuntu\n", srd(&s, "facts/ci.md")),
        );
        let notes = std::fs::read_to_string(s.dir.join(NOTES_MD)).unwrap();
        sw(
            &s,
            NOTES_MD,
            &notes
                .replace("[ ] n-1", "[x] n-1 -> fct-ci-0001")
                .replace("[ ] n-2", "[drop] n-2"),
        );
        let live = LiveState::read(&f.dirs, &f.bot).unwrap();
        let checked = check_scratch(&f.dirs, &f.bot, &s, &live, &Default::default()).unwrap();
        let report = f
            .repo
            .go_live(&f.dirs, &f.bot, &c_row, &checked)
            .await
            .unwrap();
        assert_eq!(report.notes_resolved, 2);
        assert_eq!(report.notes_seen, 3);
        let rows: Vec<(String, String, i64, Option<String>)> = sqlx::query_as(
            "SELECT id,state,passes_seen,resolved_into FROM memory_notes ORDER BY id",
        )
        .fetch_all(&f.repo.pool)
        .await
        .unwrap();
        assert_eq!(
            rows[0],
            ("n1".into(), "merged".into(), 1, Some("fct-ci-0001".into()))
        );
        assert_eq!(rows[1].1, "dropped");
        assert_eq!(rows[2].1, "pending");
        let text = f.read("facts/ci.md");
        assert!(text.contains("author: sleep"));
        assert!(text.contains("source_trust: clean"));
        assert!(text.contains(" bot) CI runs on Ubuntu"));
        let (src, author, cid): (String, String, Option<String>) = sqlx::query_as(
            "SELECT source,author,consolidation_id FROM kronbot_memory_revisions WHERE file='facts/ci.md'",
        )
        .fetch_one(&f.repo.pool)
        .await
        .unwrap();
        assert_eq!((src.as_str(), author.as_str()), ("consolidation", "sleep"));
        assert_eq!(cid.as_deref(), Some(c_row.id.as_str()));
    }

    fn cand(id: &str, text: &str, similar: &[&str]) -> ReconcileCandidate {
        ReconcileCandidate {
            id: id.into(),
            text: text.into(),
            rank: Rank::Bot,
            trust: Trust::Clean,
            similar: similar
                .iter()
                .map(|f| (f.to_string(), "x".to_string(), "fct-ci-0001".to_string()))
                .collect(),
        }
    }

    #[tokio::test]
    async fn reconcile_add_update_supersede_noop() {
        let f = bot_fixture().await;
        seed_six(&f);
        f.file(
            "facts/ci.md",
            "fct-ci-0001",
            "fact",
            "clean",
            &fact_body(&[
                ("f-0a01", "bot", "CI takes 9 minutes on macOS"),
                ("f-0a02", "bot", "Releases go out on Fridays"),
                ("f-0a03", "bot", "The cache lives in S3"),
                // Lines a run added since the last sleep: the candidates.
                ("f-0b01", "bot", "CI takes 14 minutes on macOS"),
                ("f-0b02", "bot", "Releases ship on Friday"),
                ("f-0b03", "bot", "The cache is stored in S3"),
                ("f-0b04", "bot", "Docs build with mdBook"),
            ]),
        );
        let work = ModelWork {
            candidates: vec![
                cand("c-01", "CI takes 14 minutes on macOS", &["f-0a01"]),
                cand("c-02", "Releases ship on Friday", &["f-0a02"]),
                cand("c-03", "The cache is stored in S3", &["f-0a03"]),
                cand("c-04", "Docs build with mdBook", &[]),
            ],
            ..ModelWork::default()
        };
        let (c_row, s) = scratch_with(&f, work).await;
        assert!(s.base_hashes.contains_key("facts/ci.md"));
        let mut reconcile = std::fs::read_to_string(s.dir.join("RECONCILE.md")).unwrap();
        for name in ["supersede", "update", "noop", "add"] {
            let fixture = std::fs::read_to_string(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/fixtures/sleep")
                    .join(format!("reconcile_{name}.md")),
            )
            .unwrap();
            let (cid, decide) = fixture.trim().split_once(' ').unwrap();
            let block_start = reconcile.find(&format!("{cid} (")).unwrap();
            let decide_at = block_start + reconcile[block_start..].find("decide:").unwrap();
            let end = decide_at + reconcile[decide_at..].find('\n').unwrap();
            reconcile.replace_range(decide_at..end, &format!("decide: {decide}"));
        }
        sw(&s, "RECONCILE.md", &reconcile);
        let objects_before: Vec<_> = std::fs::read_dir(f.dirs.kronbot_objects_dir(&f.bot.id))
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        let live = LiveState::read(&f.dirs, &f.bot).unwrap();
        let checked = check_scratch(&f.dirs, &f.bot, &s, &live, &Default::default()).unwrap();
        assert_eq!(checked.decisions.len(), 4, "{:?}", checked.rejected);
        assert_eq!(whole_run_guards(&checked, &live), None);
        f.repo
            .go_live(&f.dirs, &f.bot, &c_row, &checked)
            .await
            .unwrap();

        let text = f.read("facts/ci.md");
        // SUPERSEDE: the old line is retired, the new one stays.
        assert!(!text.contains("9 minutes"));
        assert!(text
            .contains("(f-0b01 \u{b7} since 2026-10-02 \u{b7} bot) CI takes 14 minutes on macOS"));
        // UPDATE: rewritten in place with the same id; the candidate line goes.
        assert!(
            text.contains("(f-0a02 \u{b7} since 2026-10-02 \u{b7} bot) Releases ship on Friday")
        );
        assert!(!text.contains("f-0b02"));
        // NOOP: the duplicate candidate goes, the original stays.
        assert!(text.contains("(f-0a03 \u{b7} since 2026-10-02 \u{b7} bot) The cache lives in S3"));
        assert!(!text.contains("The cache is stored in S3"));
        // ADD: kept.
        assert!(text.contains("Docs build with mdBook"));

        // Nothing deleted from disk: removed lines sit in retired-facts.md.
        let retired = f.read(&format!("archive/{}/retired-facts.md", month()));
        assert!(retired.contains("CI takes 9 minutes on macOS"));
        assert!(retired.contains("until "));
        assert!(retired.contains("replaced by f-0b01"));
        assert!(retired.contains("f-0b02"));
        assert!(retired.contains("The cache is stored in S3"));
        let objects_after: Vec<_> = std::fs::read_dir(f.dirs.kronbot_objects_dir(&f.bot.id))
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert!(objects_before.iter().all(|o| objects_after.contains(o)));
    }

    #[tokio::test]
    async fn duplicate_skills_merged_absorbed_archived_superseded_by() {
        let f = bot_fixture().await;
        seed_six(&f);
        f.file(
            "skills/release-notes.md",
            "skl-release-0001",
            "skill",
            "clean",
            "## When to use\nWriting release notes.\n## Steps\n1. List changes.\n",
        );
        f.file(
            "skills/notes-for-release.md",
            "skl-notes-0002",
            "skill",
            "clean",
            "## When to use\nWriting release notes.\n## Steps\n1. List the changes.\n2. Link issues.\n",
        );
        let (c_row, s) = scratch_with(
            &f,
            ModelWork {
                duplicate_skills: vec![(
                    "skl-release-0001".into(),
                    "skills/notes-for-release.md".into(),
                )],
                ..ModelWork::default()
            },
        )
        .await;
        sw(
            &s,
            "skills/release-notes.md",
            &srd(&s, "skills/release-notes.md")
                .replace("1. List changes.", "1. List changes.\n2. Link issues."),
        );
        sdel(&s, "skills/notes-for-release.md");
        let live = LiveState::read(&f.dirs, &f.bot).unwrap();
        let checked = check_scratch(&f.dirs, &f.bot, &s, &live, &Default::default()).unwrap();
        assert_eq!(checked.accepted.len(), 2, "{:?}", checked.rejected);
        assert_eq!(whole_run_guards(&checked, &live), None);
        f.repo
            .go_live(&f.dirs, &f.bot, &c_row, &checked)
            .await
            .unwrap();
        assert!(f
            .read("skills/release-notes.md")
            .contains("2. Link issues."));
        assert!(!f.exists("skills/notes-for-release.md"));
        let archived = f.read(&format!("archive/{}/skills/notes-for-release.md", month()));
        assert!(archived.contains("status: superseded"));
        assert!(archived.contains("superseded_by: skl-release-0001"));
        assert!(archived.contains("valid_until:"));
    }

    #[tokio::test]
    async fn digest_rewrite_and_question_mark_go_live() {
        let f = bot_fixture().await;
        seed_six(&f);
        let day = "digests/day/2026-11-20.md";
        let path = f.memory_dir().join(day);
        std::fs::write(
            &path,
            "---\ntitle: 2026-11-20\nsource_trust: clean\ncovered_until: 1763679599000\n---\nruns: 3; notes: 2\n",
        )
        .unwrap();
        let n1 = note(&f, "n1", "CI moved to Linux", Rank::Bot, Trust::Clean).await;
        let (c_row, s) = scratch_with(
            &f,
            ModelWork {
                pending_notes: vec![n1],
                digests_to_polish: vec![day.into()],
                ..ModelWork::default()
            },
        )
        .await;
        sw(
            &s,
            day,
            &srd(&s, day).replace("runs: 3; notes: 2", "Three runs. Two notes about CI."),
        );
        let notes = std::fs::read_to_string(s.dir.join(NOTES_MD)).unwrap();
        sw(
            &s,
            NOTES_MD,
            &notes.replace(
                "[ ] n-1",
                "[?] n-1 conflicts with f-0001: Is CI on Linux now?",
            ),
        );
        let live = LiveState::read(&f.dirs, &f.bot).unwrap();
        let checked = check_scratch(&f.dirs, &f.bot, &s, &live, &Default::default()).unwrap();
        assert_eq!(whole_run_guards(&checked, &live), None);
        let report = f
            .repo
            .go_live(&f.dirs, &f.bot, &c_row, &checked)
            .await
            .unwrap();
        let text = f.read(day);
        assert!(text.contains("Three runs. Two notes about CI."));
        assert!(text.contains("covered_until: 1763679599000"));
        assert!(text.contains("author: sleep"));
        assert_eq!(report.conflicts_opened.len(), 1);
        let (state, q): (String, String) = sqlx::query_as(
            "SELECT n.state, c.question FROM memory_notes n JOIN memory_conflicts c ON c.note_id=n.id",
        )
        .fetch_one(&f.repo.pool)
        .await
        .unwrap();
        assert_eq!(state, "conflict");
        assert!(q.contains("Is CI on Linux now?"));

        // A digest over its limit is rejected alone.
        let (c2, s2) = {
            f.repo
                .finish_consolidation(&c_row.id, SleepState::Completed, &SleepFigures::default())
                .await
                .unwrap();
            scratch_with(
                &f,
                ModelWork {
                    digests_to_polish: vec![day.into()],
                    ..ModelWork::default()
                },
            )
            .await
        };
        sw(&s2, day, &format!("{}{}", srd(&s2, day), "z".repeat(700)));
        let live = LiveState::read(&f.dirs, &f.bot).unwrap();
        let checked = check_scratch(&f.dirs, &f.bot, &s2, &live, &Default::default()).unwrap();
        assert_eq!(checked.rejected, vec![(day.to_string(), Reject::OverLimit)]);
        let _ = c2;
    }

    #[tokio::test]
    async fn apply_held_refuses_when_superseded_target_changed() {
        let f = bot_fixture().await;
        seed_six(&f);
        f.file(
            "decisions/old.md",
            "dec-old-0001",
            "decision",
            "clean",
            "## Decision\nIn-app chat only.\n",
        );
        let (c_row, s) = scratch_with(&f, ModelWork::default()).await;
        sw(
            &s,
            "decisions/new.md",
            "---\nkind: decision\ntitle: Telegram first\nsupersedes: dec-old-0001\n---\n## Decision\nTelegram first.\n",
        );
        let live = LiveState::read(&f.dirs, &f.bot).unwrap();
        let checked = check_scratch(&f.dirs, &f.bot, &s, &live, &Default::default()).unwrap();
        assert!(checked
            .accepted
            .iter()
            .any(|a| a.rel == "decisions/old.md" && a.content.is_none()));
        f.repo
            .hold_consolidation(&c_row, Guard::TooManyRemovals, &checked)
            .await
            .unwrap();
        let hand = f
            .read("decisions/old.md")
            .replace("In-app chat only.", "In-app chat only, for now.");
        std::fs::write(f.memory_dir().join("decisions/old.md"), &hand).unwrap();
        let state = f.repo.apply_held(&f.dirs, &f.bot, &c_row.id).await.unwrap();
        assert_eq!(state, SleepState::Superseded);
        assert_eq!(f.read("decisions/old.md"), hand);
        assert!(!f.exists("decisions/new.md"));
        assert!(!f.exists(&format!("archive/{}/decisions/old.md", month())));
    }

    #[tokio::test]
    async fn layout_1_bot_is_never_touched() {
        let mut f = bot_fixture().await;
        seed_six(&f);
        let (c_row, s) = scratch_with(&f, ModelWork::default()).await;
        f.bot.memory_layout = 1;
        let live = LiveState::read(&f.dirs, &f.bot).unwrap();
        assert!(check_scratch(&f.dirs, &f.bot, &s, &live, &Default::default()).is_err());
        assert!(crate::memory::sleep::scratch::build_scratch(
            &f.dirs,
            &f.bot,
            &c_row,
            &ModelWork::default(),
            true
        )
        .is_err());
        assert!(f.repo.apply_held(&f.dirs, &f.bot, &c_row.id).await.is_err());
        assert!(f
            .repo
            .revert_consolidation(&f.dirs, &f.bot, &c_row.id, RevisionSource::Revert)
            .await
            .is_err());
    }
}
