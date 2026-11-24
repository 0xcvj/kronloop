//! Point-in-time restore (spec §12.6, C52).
//!
//! For each knowledge file, the first revision after the chosen time holds
//! its content as it was then (its before-copy). Files created after the
//! time are moved to `archive/<month>/`, files untouched since are left
//! alone. The restore is one new revision group: every file it changes gets
//! a revision (source `revert`, author `owner`) whose before-copy is the
//! file's current content, all recorded together, so the restore itself can
//! be undone by restoring to [`RestoreReport::undo_at`] (or by reverting
//! each of its revisions).
//!
//! Before-copies are shared, content-addressed objects: this code only
//! reads them and adds new ones through `store_object`; it never deletes or
//! overwrites an object file. No read or write goes through a symlinked
//! folder: every parent is checked with `manifest::real_dir` and must still
//! resolve inside the memory root right before the write (the same checks
//! the post-run commit uses).

use super::entity::kind_of_path;
use super::manifest::{self, object_path, read_object, sha256_hex, store_object};
use super::notes::bot_scope;
use crate::db::Repo;
use crate::kronbot::memory::{read_optional, safe_write, NewRevision, Revision, RevisionSource};
use crate::kronbot::Kronbot;
use crate::lock::{BotLock, LockAttempt, LockMode};
use crate::paths::Dirs;
use crate::{CoreError, CoreResult};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RestoreReport {
    /// The time restored to (epoch ms).
    pub at: i64,
    /// Ids of the revisions this restore recorded (one per changed file).
    pub revisions: Vec<String>,
    /// Files written back to their content at `at`.
    pub restored: Vec<String>,
    /// Files created after `at`: (live path, archive path).
    pub archived: Vec<(String, String)>,
    /// Notes created after `at`: listed, not deleted.
    pub notes_after: Vec<String>,
    /// Restore to this time (epoch ms) to undo this restore. `None` when
    /// nothing changed.
    pub undo_at: Option<i64>,
}

fn invalid(field: &str, message: impl Into<String>) -> CoreError {
    CoreError::Validation {
        field: field.into(),
        message: message.into(),
    }
}

fn plain_rel(rel: &str) -> bool {
    !rel.is_empty()
        && Path::new(rel)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

/// The folder that holds `root/rel`, checked: every part a real directory
/// (no symlink) that still resolves inside `canon`. `create` makes missing
/// parts; without it a missing part gives `Ok(None)`.
fn checked_parent(
    root: &Path,
    canon: &Path,
    rel: &str,
    create: bool,
) -> CoreResult<Option<PathBuf>> {
    if !plain_rel(rel) {
        return Err(invalid(
            "file",
            format!("`{rel}` is not a plain relative path"),
        ));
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
    let parent = match manifest::real_dir(root, &parts, create) {
        Ok(p) => p,
        Err(CoreError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound && !create => {
            return Ok(None)
        }
        Err(e) => return Err(e),
    };
    if !manifest::resolves_inside(&parent, canon) {
        return Err(invalid(
            "file",
            format!("`{rel}` is not inside the memory folder"),
        ));
    }
    Ok(Some(parent))
}

/// What is at `root/rel` now (`None`: absent). Refuses a path whose folder
/// is a link or a target that is not a regular file.
fn read_now(root: &Path, canon: &Path, rel: &str) -> CoreResult<Option<String>> {
    if checked_parent(root, canon, rel, false)?.is_none() {
        return Ok(None);
    }
    let path = root.join(rel);
    match std::fs::symlink_metadata(&path) {
        Ok(m) if m.file_type().is_symlink() || !m.is_file() => Err(invalid(
            "file",
            format!("`{rel}` is not a regular file; restore refused"),
        )),
        Ok(_) => read_optional(&path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Writes (`Some`) or removes (`None`) `root/rel` after the folder checks.
fn put(root: &Path, canon: &Path, rel: &str, content: Option<&str>) -> CoreResult<()> {
    let Some(_) = checked_parent(root, canon, rel, content.is_some())? else {
        return Ok(());
    };
    let path = root.join(rel);
    match std::fs::symlink_metadata(&path) {
        Ok(m) if m.file_type().is_symlink() => std::fs::remove_file(&path)?,
        Ok(m) if !m.is_file() => {
            return Err(invalid("file", format!("`{rel}` is not a regular file")))
        }
        _ => {}
    }
    match content {
        Some(text) => safe_write(&path, text),
        None => match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        },
    }
}

/// The before-content of `rev`, verified against its `before_hash`:
/// its snapshot path first (inside the bot's snapshot dir only), else the
/// object of that hash. `Ok(None)`: no exact copy exists.
fn before_text(dirs: &Dirs, bot_id: &str, rev: &Revision) -> CoreResult<Option<String>> {
    let Some(want) = rev.before_hash.as_deref() else {
        return Ok(None);
    };
    let snap = PathBuf::from(&rev.snapshot_path);
    if snap.starts_with(dirs.kronbot_snapshots_dir(bot_id)) {
        if let Some(text) = read_optional(&snap).ok().flatten() {
            if sha256_hex(text.as_bytes()) == want {
                return Ok(Some(text));
            }
        }
    }
    Ok(read_object(dirs, bot_id, want)?.filter(|t| sha256_hex(t.as_bytes()) == want))
}

/// What one file becomes.
enum Target {
    Write(String),
    Archive,
}

impl Repo {
    /// Brings every knowledge file of a layout 2 bot back to its content at
    /// `at` (epoch ms), as one new revision group. Takes the exclusive bot
    /// lock without waiting. Refused for a time before the bot's first
    /// layout 2 revision, while a run manifest is open, or when a needed
    /// before-copy is missing (nothing is written then).
    pub async fn restore_at(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
        at: i64,
    ) -> CoreResult<RestoreReport> {
        if bot.memory_layout != 2 {
            return Err(invalid("kronbot_id", "restore is for layout 2 memory only"));
        }
        let _lock = match BotLock::try_acquire(dirs, &bot.id, LockMode::Exclusive)? {
            LockAttempt::Acquired(lock) => lock,
            LockAttempt::Busy(_) => {
                return Err(invalid(
                    "kronbot_id",
                    "the bot is running; restore again when its run has ended",
                ))
            }
        };
        if !manifest::list_open(dirs, &bot.id)?.is_empty() {
            return Err(invalid(
                "manifest",
                "a run manifest is still open; recover it before a restore",
            ));
        }
        // Layout 2 revisions point at content-addressed objects.
        let objects = dirs.kronbot_objects_dir(&bot.id);
        let objects = objects.to_string_lossy();
        let first: Option<i64> = sqlx::query_scalar(
            "SELECT min(created_at) FROM kronbot_memory_revisions WHERE kronbot_id=? AND substr(snapshot_path,1,length(?))=?",
        )
        .bind(&bot.id)
        .bind(objects.as_ref())
        .bind(objects.as_ref())
        .fetch_one(&self.pool)
        .await?;
        match first {
            Some(first) if at >= first => {}
            _ => {
                return Err(invalid(
                    "at",
                    "that time is before the bot's first layout 2 revision",
                ))
            }
        }
        let later: Vec<Revision> = sqlx::query_as(
            "SELECT * FROM kronbot_memory_revisions WHERE kronbot_id=? AND created_at>? ORDER BY created_at ASC, id ASC",
        )
        .bind(&bot.id)
        .bind(at)
        .fetch_all(&self.pool)
        .await?;
        // The first revision after `at` per knowledge file.
        let mut firsts: BTreeMap<String, Revision> = BTreeMap::new();
        for rev in later {
            if kind_of_path(&rev.file).is_some() && !firsts.contains_key(&rev.file) {
                firsts.insert(rev.file.clone(), rev);
            }
        }

        let root = dirs.kronbot_memory_dir(&bot.id);
        std::fs::create_dir_all(&root)?;
        let canon = std::fs::canonicalize(&root)?;
        // Plan every file before anything is written.
        let mut plan: Vec<(String, Option<String>, Target, Option<String>)> = Vec::new();
        let mut missing = Vec::new();
        for (rel, rev) in &firsts {
            let now = read_now(&root, &canon, rel)?;
            let target = match rev.before_hash {
                None => Target::Archive,
                Some(_) => match before_text(dirs, &bot.id, rev)? {
                    Some(text) => Target::Write(text),
                    None => {
                        missing.push(rel.clone());
                        continue;
                    }
                },
            };
            match (&target, &now) {
                (Target::Write(text), Some(cur)) if text == cur => continue,
                (Target::Archive, None) => continue,
                _ => {}
            }
            plan.push((rel.clone(), now, target, rev.entity_id.clone()));
        }
        if !missing.is_empty() {
            return Err(invalid(
                "at",
                format!(
                    "no exact before-copy for: {}; nothing was restored",
                    missing.join(", ")
                ),
            ));
        }

        let month = chrono::Utc::now().format("%Y-%m").to_string();
        let mut report = RestoreReport {
            at,
            revisions: vec![],
            restored: vec![],
            archived: vec![],
            notes_after: vec![],
            undo_at: None,
        };
        let mut changed = Vec::new();
        for (rel, now, target, entity_id) in &plan {
            let after = match target {
                Target::Write(text) => {
                    put(&root, &canon, rel, Some(text))?;
                    report.restored.push(rel.clone());
                    Some(text.as_str())
                }
                Target::Archive => {
                    let text = now.as_deref().unwrap_or_default();
                    let arel = archive_rel(&root, &canon, &month, rel, text)?;
                    put(&root, &canon, &arel, Some(text))?;
                    put(&root, &canon, rel, None)?;
                    report.archived.push((rel.clone(), arel));
                    None
                }
            };
            let object = store_object(dirs, &bot.id, now.as_deref().unwrap_or(""))?;
            let rev = self
                .record_revision_with_snapshot(
                    dirs,
                    NewRevision {
                        bot,
                        file: rel,
                        before: now.as_deref(),
                        after,
                        source: RevisionSource::Revert,
                        run_id: None,
                        author: "owner",
                        rank: "owner",
                        source_trust: "owner",
                        suspect: &[],
                        over_limit: false,
                        r#override: false,
                        orphaned: false,
                        consolidation_id: None,
                        entity_id: entity_id.as_deref(),
                    },
                    Some(object_path(dirs, &bot.id, &object)?),
                )
                .await?;
            report.undo_at = Some(
                report
                    .undo_at
                    .map_or(rev.created_at, |u| u.min(rev.created_at)),
            );
            report.revisions.push(rev.id);
            changed.push(rel.clone());
        }
        report.undo_at = report.undo_at.map(|t| t - 1);
        // Kronloop-owned files: the index is regenerated, digests are left.
        if !changed.is_empty() {
            self.refresh_after_change(dirs, bot, &changed).await?;
        }
        report.notes_after = sqlx::query_scalar(
            "SELECT id FROM memory_notes WHERE target_scope=? AND created_at>? ORDER BY created_at, id",
        )
        .bind(bot_scope(&bot.id))
        .bind(at)
        .fetch_all(&self.pool)
        .await?;
        Ok(report)
    }
}

/// Nightly snapshots kept per bot: the newest 30 days (spec §12.6).
pub const SNAPSHOT_DAILY_KEEP: i64 = 30;
/// And the first snapshot of each of the newest 12 months.
pub const SNAPSHOT_MONTHLY_KEEP: i64 = 12;

/// Copies the regular files and real folders under `from` into `to`.
/// Symlinks and other special files are skipped. Returns the bytes copied.
fn copy_tree(from: &Path, to: &Path) -> CoreResult<u64> {
    std::fs::create_dir_all(to)?;
    let mut size = 0;
    let mut entries: Vec<_> = std::fs::read_dir(from)?.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let meta = std::fs::symlink_metadata(entry.path())?;
        let dest = to.join(entry.file_name());
        if meta.file_type().is_dir() {
            size += copy_tree(&entry.path(), &dest)?;
        } else if meta.file_type().is_file() {
            size += std::fs::copy(entry.path(), &dest)?;
        }
    }
    Ok(size)
}

impl Repo {
    /// The nightly snapshot of spec §12.6: one plain copy (no tar) of the
    /// bot's memory folder in `memory-snapshots/nightly/<date>/` (UTC date
    /// of `now`), recorded in `memory_snapshots` as that day's `daily` row
    /// and, for the first snapshot of a month, as the month's `monthly` row.
    /// A day that already has its snapshot is left as it is. Then only the
    /// newest [`SNAPSHOT_DAILY_KEEP`] daily and [`SNAPSHOT_MONTHLY_KEEP`]
    /// monthly rows are kept, and a `nightly/` folder no row points at is
    /// removed. `memory-snapshots/objects/` (the before-copies revisions
    /// point at) and every other folder are never touched. Takes no lock:
    /// sleep already holds the bot lock. Returns tonight's folder.
    pub async fn snapshot_nightly(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
        now: i64,
    ) -> CoreResult<PathBuf> {
        let day = chrono::DateTime::from_timestamp_millis(now)
            .ok_or_else(|| invalid("now", format!("{now} is not a time")))?
            .date_naive();
        let date = day.format("%Y-%m-%d").to_string();
        let month = day.format("%Y-%m").to_string();
        let scope = bot_scope(&bot.id);
        let memory = manifest::real_dir(&dirs.kronbot_dir(&bot.id), &["memory"], false)?;
        let nightly = manifest::real_dir(
            &dirs.kronbot_dir(&bot.id),
            &["memory-snapshots", "nightly"],
            true,
        )?;
        let folder = nightly.join(&date);
        let path = folder.to_string_lossy().into_owned();

        let have: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM memory_snapshots WHERE scope=? AND date=? AND kind='daily')",
        )
        .bind(&scope)
        .bind(&date)
        .fetch_one(&self.pool)
        .await?;
        if !(have && manifest::real_dir(&nightly, &[&date], false).is_ok()) {
            // Copy into a temporary folder first, so a crash never leaves a
            // half copy under tonight's name.
            let tmp = nightly.join(format!(".{date}.{}.tmp", uuid::Uuid::new_v4().simple()));
            let size = match copy_tree(&memory, &tmp) {
                Ok(size) => size,
                Err(e) => {
                    let _ = std::fs::remove_dir_all(&tmp);
                    return Err(e);
                }
            };
            match std::fs::symlink_metadata(&folder) {
                Ok(m) if m.file_type().is_dir() => std::fs::remove_dir_all(&folder)?,
                Ok(_) => std::fs::remove_file(&folder)?,
                Err(_) => {}
            }
            std::fs::rename(&tmp, &folder)?;
            let mut tx = self.pool.begin().await?;
            sqlx::query(
                "INSERT INTO memory_snapshots(scope,date,kind,path,size) VALUES(?1,?2,'daily',?3,?4)
                 ON CONFLICT(scope,date,kind) DO UPDATE SET path=excluded.path,size=excluded.size",
            )
            .bind(&scope)
            .bind(&date)
            .bind(&path)
            .bind(size as i64)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "INSERT OR IGNORE INTO memory_snapshots(scope,date,kind,path,size) VALUES(?1,?2,'monthly',?3,?4)",
            )
            .bind(&scope)
            .bind(&month)
            .bind(&path)
            .bind(size as i64)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
        }

        for (kind, keep) in [
            ("daily", SNAPSHOT_DAILY_KEEP),
            ("monthly", SNAPSHOT_MONTHLY_KEEP),
        ] {
            sqlx::query(
                "DELETE FROM memory_snapshots WHERE scope=?1 AND kind=?2 AND date NOT IN
                   (SELECT date FROM memory_snapshots WHERE scope=?1 AND kind=?2 ORDER BY date DESC LIMIT ?3)",
            )
            .bind(&scope)
            .bind(kind)
            .bind(keep)
            .execute(&self.pool)
            .await?;
        }
        // Kept by folder name, not by absolute path: a data directory that
        // was moved (a restored backup, another host) must not lose its
        // snapshots because the stored paths name the old place.
        let kept: Vec<String> = sqlx::query_scalar::<_, String>(
            "SELECT DISTINCT path FROM memory_snapshots WHERE scope=?",
        )
        .bind(&scope)
        .fetch_all(&self.pool)
        .await?
        .iter()
        .filter_map(|p| {
            Path::new(p)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
        })
        .collect();
        for entry in std::fs::read_dir(&nightly)?.filter_map(|e| e.ok()) {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let dated =
                name.len() == 10 && chrono::NaiveDate::parse_from_str(&name, "%Y-%m-%d").is_ok();
            let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
            if dated && is_dir && !kept.contains(&name) {
                std::fs::remove_dir_all(entry.path())?;
            }
        }
        Ok(folder)
    }
}

/// `archive/<month>/<rel>`, or a name with 4 hex added when another text
/// is already there.
fn archive_rel(
    root: &Path,
    canon: &Path,
    month: &str,
    rel: &str,
    text: &str,
) -> CoreResult<String> {
    let base = format!("archive/{month}/{rel}");
    match read_now(root, canon, &base) {
        Ok(None) => Ok(base),
        Ok(Some(t)) if t == text => Ok(base),
        _ => {
            let stem = base.trim_end_matches(".md");
            let hex = uuid::Uuid::new_v4().simple().to_string();
            Ok(format!("{stem}-{}.md", &hex[..4]))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::index::test_support::Fixture;

    const DAY: i64 = 86_400_000;

    async fn layout2(f: &Fixture) -> Kronbot {
        sqlx::query("UPDATE kronbots SET memory_layout=2 WHERE id=?")
            .bind(&f.bot.id)
            .execute(&f.repo.pool)
            .await
            .unwrap();
        f.repo.get_kronbot(&f.bot.id).await.unwrap()
    }

    fn file(id: &str, body: &str) -> String {
        format!("---\nid: {id}\ntitle: {id}\n---\n{body}")
    }

    fn rd(f: &Fixture, rel: &str) -> Option<String> {
        std::fs::read_to_string(f.memory_dir().join(rel)).ok()
    }

    /// Writes (or removes) a file and records its revision as at `ts`.
    async fn edit(f: &Fixture, bot: &Kronbot, rel: &str, text: Option<&str>, ts: i64) {
        let path = f.memory_dir().join(rel);
        let before = std::fs::read_to_string(&path).ok();
        match text {
            Some(t) => {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, t).unwrap();
            }
            None => std::fs::remove_file(&path).unwrap(),
        }
        let sha = store_object(&f.dirs, &bot.id, before.as_deref().unwrap_or("")).unwrap();
        let rev = f
            .repo
            .record_revision_with_snapshot(
                &f.dirs,
                NewRevision {
                    bot,
                    file: rel,
                    before: before.as_deref(),
                    after: text,
                    source: RevisionSource::Run,
                    run_id: None,
                    author: "bot",
                    rank: "bot",
                    source_trust: "exposed",
                    suspect: &[],
                    over_limit: false,
                    r#override: false,
                    orphaned: false,
                    consolidation_id: None,
                    entity_id: None,
                },
                Some(object_path(&f.dirs, &bot.id, &sha).unwrap()),
            )
            .await
            .unwrap();
        sqlx::query("UPDATE kronbot_memory_revisions SET created_at=? WHERE id=?")
            .bind(ts)
            .bind(&rev.id)
            .execute(&f.repo.pool)
            .await
            .unwrap();
        f.refresh(&[rel.to_string()], ts).await;
    }

    fn objects(f: &Fixture) -> BTreeMap<String, Vec<u8>> {
        std::fs::read_dir(f.dirs.kronbot_objects_dir(&f.bot.id))
            .unwrap()
            .flatten()
            .map(|e| {
                (
                    e.file_name().to_string_lossy().into_owned(),
                    std::fs::read(e.path()).unwrap(),
                )
            })
            .collect()
    }

    #[tokio::test]
    async fn restore_to_day_1_files_equal_later_files_archived_and_undoable() {
        let f = Fixture::new().await;
        let bot = layout2(&f).await;
        let t0 = 1_700_000_000_000;
        let (a, b, c, d) = (
            "projects/a.md",
            "decisions/b.md",
            "people/c.md",
            "facts/d.md",
        );
        // Day 1.
        edit(&f, &bot, a, Some(&file("prj-a-0001", "a day 1\n")), t0).await;
        edit(&f, &bot, b, Some(&file("dec-b-0001", "b day 1\n")), t0 + 1).await;
        edit(&f, &bot, d, Some(&file("fct-d-0001", "d day 1\n")), t0 + 2).await;
        let day1: BTreeMap<&str, Option<String>> =
            [a, b, c, d].into_iter().map(|r| (r, rd(&f, r))).collect();
        // Days 2 and 3.
        edit(
            &f,
            &bot,
            a,
            Some(&file("prj-a-0001", "a day 2\n")),
            t0 + DAY,
        )
        .await;
        edit(
            &f,
            &bot,
            c,
            Some(&file("per-c-0001", "c created day 2\n")),
            t0 + DAY + 1,
        )
        .await;
        edit(
            &f,
            &bot,
            a,
            Some(&file("prj-a-0001", "a day 3\n")),
            t0 + 2 * DAY,
        )
        .await;
        edit(&f, &bot, b, None, t0 + 2 * DAY + 1).await;
        let day3: BTreeMap<&str, Option<String>> =
            [a, b, c, d].into_iter().map(|r| (r, rd(&f, r))).collect();
        let objects_before = objects(&f);
        let index = std::fs::read_to_string(f.memory_dir().join("index.md")).unwrap();
        assert!(index.contains("per-c-0001"), "{index}");

        let r = &f.repo;
        assert!(r.restore_at(&f.dirs, &bot, t0 - 1).await.is_err());

        let rep = r.restore_at(&f.dirs, &bot, t0 + 3).await.unwrap();
        for rel in [a, b, c, d] {
            assert_eq!(rd(&f, rel), day1[rel], "{rel}");
        }
        assert_eq!(rep.restored, vec![b.to_string(), a.to_string()]);
        assert_eq!(rep.archived.len(), 1);
        let (live, arel) = &rep.archived[0];
        assert_eq!(live, c);
        assert!(arel.starts_with("archive/") && arel.ends_with("/people/c.md"));
        assert_eq!(rd(&f, arel), day3[c]);
        assert_eq!(rep.revisions.len(), 3);
        // The index was regenerated from the restored files.
        let index = std::fs::read_to_string(f.memory_dir().join("index.md")).unwrap();
        assert!(!index.contains("per-c-0001"));
        // Every object that existed is still there, byte for byte.
        let objects_after = objects(&f);
        for (name, bytes) in &objects_before {
            assert_eq!(objects_after.get(name), Some(bytes), "object {name}");
        }

        // Undo: restore to just before the restore's revision group.
        let undo = r
            .restore_at(&f.dirs, &bot, rep.undo_at.unwrap())
            .await
            .unwrap();
        for rel in [a, b, c, d] {
            assert_eq!(rd(&f, rel), day3[rel], "{rel}");
        }
        assert_eq!(undo.revisions.len(), 3);
        // Restoring to the present changes nothing.
        let none = r
            .restore_at(&f.dirs, &bot, undo.undo_at.unwrap() + 10 * DAY)
            .await
            .unwrap();
        assert!(none.revisions.is_empty() && none.undo_at.is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn restore_never_writes_through_a_symlinked_folder() {
        let f = Fixture::new().await;
        let bot = layout2(&f).await;
        let t0 = 1_700_000_000_000;
        edit(
            &f,
            &bot,
            "projects/a.md",
            Some(&file("prj-a-0001", "one\n")),
            t0,
        )
        .await;
        edit(
            &f,
            &bot,
            "projects/a.md",
            Some(&file("prj-a-0001", "two\n")),
            t0 + DAY,
        )
        .await;
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("a.md"), "outside\n").unwrap();
        let projects = f.memory_dir().join("projects");
        std::fs::remove_dir_all(&projects).unwrap();
        std::os::unix::fs::symlink(outside.path(), &projects).unwrap();
        assert!(f.repo.restore_at(&f.dirs, &bot, t0 + 1).await.is_err());
        assert_eq!(
            std::fs::read_to_string(outside.path().join("a.md")).unwrap(),
            "outside\n"
        );
    }
}
