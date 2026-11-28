//! Upgrade a bot from layout 1 to layout 2 and back (spec §11.1).
//!
//! Owner actions, under the exclusive bot lock, with no model call:
//!
//! - **Upgrade:** the layout 2 folders are created; `MEMORY.md` and
//!   `HISTORY.md` move to `memory/legacy/` (read-only there). A
//!   `MEMORY.md` of at most 2,000 characters becomes `playbook.md` as is; a
//!   longer one is split by paragraph into pending notes with origin
//!   `migration`, the playbook stays empty and the legacy block is switched
//!   on. The whole upgrade is one revision with source `migration`.
//!   `HISTORY.md` is not imported: its lines already exist in `runs`.
//!   `upgrade_to_layout2_scheduled` also installs the sleep job and, for
//!   the first layout 2 bot, the due-check job (plan Task 21).
//! - **Downgrade:** both files come back byte for byte, the bot is on
//!   layout 1 again and the legacy block is off. Layout 2 files stay on
//!   disk, unused; nothing is deleted.

use super::entity::mint_id;
use super::frontmatter::{self, Frontmatter};
use super::limits::{limit, NOTE_CHARS};
use super::manifest::{self, real_dir};
use super::notes::{NewNote, NoteKind, NoteOrigin};
use super::proposals::refuse_in_run;
use super::{Author, Kind, Rank, Status, Trust};
use crate::db::Repo;
use crate::job::{EnvMode, JobKind, NewJob};
use crate::job_install::{create_job_with_schedule, JobInstaller};
use crate::kronbot::memory::{read_optional, safe_write, NewRevision, RevisionSource};
use crate::kronbot::Kronbot;
use crate::lock::{BotLock, LockAttempt, LockMode};
use crate::paths::Dirs;
use crate::{CoreError, CoreResult};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The host's due-check job (spec §7.1).
pub const DUE_CHECK_JOB: &str = "kronloop-due-check";
const DUE_CHECK_CRON: &str = "*/15 * * * *";
const DUE_CHECK_TIMEOUT: i64 = 120;
const SLEEP_JOB_TIMEOUT: i64 = 1_800;

/// The bot's sleep job: `kronloop-sleep-<slug>`.
pub fn sleep_job_name(bot: &Kronbot) -> String {
    format!("kronloop-sleep-{}", bot.slug)
}

/// The two layout 1 files, in the order they are moved.
const LAYOUT1_FILES: [&str; 2] = ["MEMORY.md", "HISTORY.md"];

/// What an upgrade did, for the owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpgradeReport {
    /// `MEMORY.md` became `playbook.md` as is.
    pub playbook_seeded: bool,
    /// Pending notes made from a `MEMORY.md` over 2,000 characters.
    pub notes_created: usize,
    /// `legacy/MEMORY.md` is loaded as one more block until the notes are
    /// filed or the owner dismisses it.
    pub legacy_block: bool,
    /// Plain-language next steps for the owner.
    pub next_steps: Vec<String>,
}

/// What [`Repo::install_sleep_schedule`] did, for the owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SleepInstallReport {
    /// Names of the jobs installed now (sleep job first); empty when both
    /// were already there.
    pub installed: Vec<String>,
    /// Both schedules existed; nothing was changed.
    pub already_installed: bool,
    /// The bot's sleep job name.
    pub sleep_job: String,
    /// The bot's sleep time as a cron expression.
    pub cron: String,
}

fn invalid(field: &str, message: impl Into<String>) -> CoreError {
    CoreError::Validation {
        field: field.into(),
        message: message.into(),
    }
}

/// The exclusive bot lock, without waiting: an owner action never queues
/// behind a running job.
fn exclusive(dirs: &Dirs, bot_id: &str, what: &str) -> CoreResult<BotLock> {
    match BotLock::try_acquire(dirs, bot_id, LockMode::Exclusive)? {
        LockAttempt::Acquired(lock) => Ok(lock),
        LockAttempt::Busy(_) => Err(invalid(
            "kronbot_id",
            format!(
                "the bot is busy (a run or sleep holds its lock); {what} again when it has ended"
            ),
        )),
    }
}

/// Refused while a run of the bot has an open manifest: its post-run
/// commit has not happened (or the run crashed and is not reconciled yet).
fn refuse_open_runs(dirs: &Dirs, bot_id: &str, what: &str) -> CoreResult<()> {
    let open = manifest::list_open(dirs, bot_id)?;
    if let Some(m) = open.first() {
        return Err(invalid(
            "kronbot_id",
            format!(
                "run {} of this bot is still open; {what} after its memory is committed",
                m.run_id
            ),
        ));
    }
    Ok(())
}

fn is_regular_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .map(|m| m.file_type().is_file())
        .unwrap_or(false)
}

/// Clears (`false`) or restores the owner's (`true`) write permission.
fn set_writable(path: &Path, writable: bool) -> std::io::Result<()> {
    let mut perms = std::fs::metadata(path)?.permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = perms.mode();
        perms.set_mode(if writable {
            mode | 0o200
        } else {
            mode & !0o222
        });
    }
    #[cfg(not(unix))]
    {
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(!writable);
    }
    std::fs::set_permissions(path, perms)
}

/// Moves `memory/<rel>` into `archive/<month>/`, keeping its name unless
/// one is there already. Nothing is hard-deleted.
fn archive(memory: &Path, rel: &str, now: i64) -> CoreResult<PathBuf> {
    let month = crate::memory::localtime::month_of_time(
        &chrono::DateTime::from_timestamp_millis(now).unwrap_or_default(),
    );
    let dir = real_dir(memory, &["archive", &month], true)?;
    let mut dest = dir.join(rel);
    if std::fs::symlink_metadata(&dest).is_ok() {
        let stem = rel.trim_end_matches(".md");
        dest = dir.join(format!("{stem}-{now}.md"));
    }
    std::fs::rename(memory.join(rel), &dest)?;
    Ok(dest)
}

/// Splits `MEMORY.md` into note texts of at most 500 characters: one per
/// paragraph; a longer paragraph by lines, a longer line by sentences, a
/// longer sentence at the last space before the limit. Pieces are packed
/// back together up to the limit, in order, so no text is lost.
pub(crate) fn split_for_notes(text: &str) -> Vec<String> {
    let text = text.replace("\r\n", "\n");
    let mut paragraphs: Vec<String> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            if !current.is_empty() {
                paragraphs.push(current.join("\n"));
                current.clear();
            }
        } else {
            current.push(line.trim_end());
        }
    }
    if !current.is_empty() {
        paragraphs.push(current.join("\n"));
    }

    let len = |s: &str| s.chars().count();
    let mut out = Vec::new();
    for para in paragraphs {
        if len(&para) <= NOTE_CHARS {
            out.push(para);
            continue;
        }
        // (piece, joiner before it)
        let mut pieces: Vec<(String, &str)> = Vec::new();
        for line in para.lines() {
            if len(line) <= NOTE_CHARS {
                pieces.push((line.to_string(), "\n"));
                continue;
            }
            let mut first = true;
            for sentence in sentences(line) {
                let joiner = if first { "\n" } else { " " };
                first = false;
                if len(&sentence) <= NOTE_CHARS {
                    pieces.push((sentence, joiner));
                } else {
                    for (i, chunk) in hard_chunks(&sentence).into_iter().enumerate() {
                        pieces.push((chunk, if i == 0 { joiner } else { " " }));
                    }
                }
            }
        }
        let mut note = String::new();
        for (piece, joiner) in pieces {
            if note.is_empty() {
                note = piece;
            } else if len(&note) + len(joiner) + len(&piece) <= NOTE_CHARS {
                note.push_str(joiner);
                note.push_str(&piece);
            } else {
                out.push(std::mem::replace(&mut note, piece));
            }
        }
        if !note.is_empty() {
            out.push(note);
        }
    }
    out
}

/// A line cut after `.`, `!` or `?` followed by a space; trimmed pieces.
fn sentences(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0;
    let bytes = line.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if matches!(b, b'.' | b'!' | b'?') && bytes.get(i + 1) == Some(&b' ') {
            let s = line[start..=i].trim();
            if !s.is_empty() {
                out.push(s.to_string());
            }
            start = i + 1;
        }
    }
    let rest = line[start..].trim();
    if !rest.is_empty() {
        out.push(rest.to_string());
    }
    out
}

/// Chunks of at most 500 characters, cut at the last space when there is
/// one in the chunk.
fn hard_chunks(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest: Vec<char> = s.chars().collect();
    while rest.len() > NOTE_CHARS {
        let window = &rest[..NOTE_CHARS];
        let cut = window
            .iter()
            .rposition(|c| c.is_whitespace())
            .filter(|&p| p > 0)
            .unwrap_or(NOTE_CHARS);
        let chunk: String = rest[..cut].iter().collect();
        out.push(chunk.trim().to_string());
        rest = rest[cut..].to_vec();
        while rest.first().is_some_and(|c| c.is_whitespace()) {
            rest.remove(0);
        }
    }
    let last: String = rest.into_iter().collect();
    if !last.trim().is_empty() {
        out.push(last.trim().to_string());
    }
    out
}

/// The seeded playbook: full frontmatter, `MEMORY.md` as the body. Layout 1
/// memory was written by runs nobody classified: `exposed`.
fn playbook_text(body: &str, now: i64) -> (String, String) {
    let hex = &uuid::Uuid::new_v4().simple().to_string()[..4];
    let id = mint_id(Kind::Playbook, "playbook", hex);
    let at = chrono::DateTime::from_timestamp_millis(now).unwrap_or_default();
    let fm = Frontmatter {
        id: Some(id.clone()),
        kind: Some(Kind::Playbook),
        title: Some("Playbook".into()),
        status: Some(Status::Active),
        valid_from: Some(crate::memory::localtime::date_of(&at)),
        recorded_at: Some(at),
        updated_at: Some(at),
        author: Some(Author::Bot),
        rank: Some(Rank::Bot),
        source_trust: Some(Trust::Exposed),
        ..Frontmatter::default()
    };
    (id, frontmatter::render(&fm, body))
}

/// What the upgrade changed on disk, so a failure can put it back.
#[derive(Default)]
struct Undo {
    /// (original path, legacy path) of moved files.
    moved: Vec<(PathBuf, PathBuf)>,
    /// Empty legacy files written for a layout 1 file that did not exist.
    created: Vec<PathBuf>,
    /// The previous playbook moved to the archive: (archived, original).
    archived_playbook: Option<(PathBuf, PathBuf)>,
    /// The seeded playbook.
    playbook: Option<PathBuf>,
}

impl Undo {
    fn run(self) {
        if let Some(p) = &self.playbook {
            let _ = std::fs::remove_file(p);
        }
        if let Some((archived, original)) = &self.archived_playbook {
            let _ = std::fs::rename(archived, original);
        }
        for p in &self.created {
            let _ = set_writable(p, true);
            let _ = std::fs::remove_file(p);
        }
        for (original, legacy) in self.moved.iter().rev() {
            let _ = set_writable(legacy, true);
            let _ = std::fs::rename(legacy, original);
        }
    }
}

impl Repo {
    /// Spec §11.1 steps 1–6 for one bot, under the exclusive bot lock, no
    /// model. Refused when the bot is not on layout 1, while one of its runs
    /// is open, when its lock is busy, and inside a run.
    pub async fn upgrade_to_layout2(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
    ) -> CoreResult<UpgradeReport> {
        let now = chrono::Utc::now().timestamp_millis();
        self.upgrade_to_layout2_at(dirs, bot, now).await
    }

    /// [`Repo::upgrade_to_layout2`] that also installs the bot's sleep job
    /// (`kronloop-sleep-<slug>`, at the first free slot of
    /// [`Repo::next_free_sleep_slot`]) and, for the first layout 2 bot, the
    /// host's `kronloop-due-check` job, through `installer`. The jobs are
    /// installed before the bot is switched to layout 2; a failed install
    /// undoes the whole upgrade.
    pub async fn upgrade_to_layout2_scheduled(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
        installer: &dyn JobInstaller,
        runner_path: &Path,
    ) -> CoreResult<UpgradeReport> {
        let now = chrono::Utc::now().timestamp_millis();
        self.upgrade_with(dirs, bot, now, Some((installer, runner_path)))
            .await
    }

    /// [`Repo::upgrade_to_layout2`] at a given time (epoch ms).
    pub(crate) async fn upgrade_to_layout2_at(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
        now: i64,
    ) -> CoreResult<UpgradeReport> {
        self.upgrade_with(dirs, bot, now, None).await
    }

    async fn upgrade_with(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
        now: i64,
        schedule: Option<(&dyn JobInstaller, &Path)>,
    ) -> CoreResult<UpgradeReport> {
        refuse_in_run(crate::env_mode::in_run(), "upgrading memory")?;
        let bot = self.get_kronbot(&bot.id).await?;
        match bot.memory_layout {
            1 => {}
            2 => return Err(invalid("memory_layout", "the bot is already on layout 2")),
            n => return Err(invalid("memory_layout", format!("unknown layout {n}"))),
        }
        let _lock = exclusive(dirs, &bot.id, "upgrade")?;
        refuse_open_runs(dirs, &bot.id, "upgrade")?;

        // 1. The layout 2 folders.
        dirs.ensure_kronbot_layout2(&bot.id)?;
        let memory = dirs.kronbot_memory_dir(&bot.id);
        let legacy = real_dir(&memory, &["legacy"], true)?;
        for name in LAYOUT1_FILES {
            if std::fs::symlink_metadata(legacy.join(name)).is_ok() {
                return Err(invalid(
                    "legacy",
                    format!("memory/legacy/{name} already exists; nothing was changed"),
                ));
            }
        }
        let old_memory = read_optional(&memory.join("MEMORY.md"))?;
        // Read (and a planted link removed) before anything moves.
        read_optional(&memory.join("HISTORY.md"))?;
        let text = old_memory.clone().unwrap_or_default();

        // 3. Seed: as is, or split into notes.
        let as_playbook = text.chars().count() <= limit(Kind::Playbook).chars;
        let seed = as_playbook && !text.trim().is_empty();
        let pieces = if as_playbook {
            Vec::new()
        } else {
            split_for_notes(&text)
        };

        let mut undo = Undo::default();
        let mut note_ids: Vec<String> = Vec::new();
        let mut revision_id: Option<String> = None;
        // Picked while the bot is still on layout 1, so it is not counted.
        let slot = match schedule {
            Some(_) => Some(self.next_free_sleep_slot().await?),
            None => None,
        };
        let mut installed: Vec<(String, bool)> = Vec::new();
        let result: CoreResult<Option<String>> = async {
            // 2. Move the layout 1 files to legacy/ (read-only there).
            for name in LAYOUT1_FILES {
                let src = memory.join(name);
                let dest = legacy.join(name);
                if is_regular_file(&src) {
                    std::fs::rename(&src, &dest)?;
                    undo.moved.push((src, dest.clone()));
                } else {
                    safe_write(&dest, "")?;
                    undo.created.push(dest.clone());
                }
                set_writable(&dest, false)?;
            }

            let mut playbook_id = None;
            if seed {
                let path = memory.join("playbook.md");
                if std::fs::symlink_metadata(&path).is_ok() {
                    let archived = archive(&memory, "playbook.md", now)?;
                    undo.archived_playbook = Some((archived, path.clone()));
                }
                let (id, body) = playbook_text(&text, now);
                safe_write(&path, &body)?;
                undo.playbook = Some(path);
                playbook_id = Some(id);
            }

            for piece in &pieces {
                let note = self
                    .add_note(NewNote {
                        bot_id: &bot.id,
                        kind: NoteKind::Fact,
                        text: piece,
                        about: None,
                        author: Author::Bot,
                        rank: Rank::Bot,
                        trust: Trust::Exposed,
                        origin: NoteOrigin::Migration,
                        run_id: None,
                    })
                    .await?;
                note_ids.push(note.id);
            }

            // One revision for the whole upgrade.
            let revision = self
                .record_revision(
                    dirs,
                    NewRevision {
                        bot: &bot,
                        file: "MEMORY.md",
                        before: old_memory.as_deref(),
                        after: None,
                        source: RevisionSource::Migration,
                        run_id: None,
                        author: Author::Bot.as_str(),
                        rank: Rank::Bot.as_str(),
                        source_trust: Trust::Exposed.as_str(),
                        suspect: &[],
                        over_limit: false,
                        r#override: false,
                        orphaned: false,
                        consolidation_id: None,
                        entity_id: playbook_id.as_deref(),
                    },
                )
                .await?;
            revision_id = Some(revision.id);

            // The schedules, before the switch (plan Task 21).
            if let (Some((installer, runner_path)), Some(slot)) = (schedule, slot.as_deref()) {
                let job = self
                    .install_system_job(
                        dirs,
                        &sleep_job_name(&bot),
                        slot,
                        SLEEP_JOB_TIMEOUT,
                        JobKind::Consolidation,
                        Some(&bot.id),
                        installer,
                        runner_path,
                    )
                    .await?;
                installed.push(job);
                if self
                    .get_job_by_name(DUE_CHECK_JOB)
                    .await?
                    .is_none_or(|j| !j.enabled)
                {
                    let job = self
                        .install_system_job(
                            dirs,
                            DUE_CHECK_JOB,
                            DUE_CHECK_CRON,
                            DUE_CHECK_TIMEOUT,
                            JobKind::DueCheck,
                            None,
                            installer,
                            runner_path,
                        )
                        .await?;
                    installed.push(job);
                }
            }

            // 5. Layout 2; 6. the legacy block.
            sqlx::query(
                "UPDATE kronbots SET memory_layout = 2, legacy_block = ?2,
                 consolidation_cron = coalesce(?3, consolidation_cron) WHERE id = ?1",
            )
            .bind(&bot.id)
            .bind(!as_playbook)
            .bind(slot.as_deref())
            .execute(&self.pool)
            .await?;
            Ok(playbook_id)
        }
        .await;

        if let Err(e) = result {
            if let Some((installer, _)) = schedule {
                for (id, created) in installed.iter().rev() {
                    let _ = installer.uninstall(id);
                    let _ = self.remove_system_job_row(id, *created).await;
                }
            }
            undo.run();
            for id in &note_ids {
                let _ = sqlx::query("DELETE FROM memory_notes WHERE id = ?1")
                    .bind(id)
                    .execute(&self.pool)
                    .await;
            }
            if let Some(id) = &revision_id {
                let _ = sqlx::query("DELETE FROM kronbot_memory_revisions WHERE id = ?1")
                    .bind(id)
                    .execute(&self.pool)
                    .await;
            }
            return Err(e);
        }

        let bot = self.get_kronbot(&bot.id).await?;
        if let Err(e) = self.rebuild_memory_index_at(dirs, &bot, now).await {
            // Derived data: the next run's commit regenerates it.
            tracing::warn!(kronbot = %bot.id, "index after upgrade not rebuilt: {e}");
        }

        let legacy_block = !as_playbook;
        let mut next_steps = Vec::new();
        if seed {
            next_steps.push(
                "Your old MEMORY.md is now the playbook (memory/playbook.md). Read it once and \
                 move anything that is about one project, decision, person or skill to its own file."
                    .to_string(),
            );
        } else if legacy_block {
            next_steps.push(format!(
                "Your old MEMORY.md was longer than 2,000 characters, so it became {} pending \
                 notes. The whole old file is still loaded into every run as a legacy block until \
                 those notes are filed into knowledge files, or until you dismiss the block.",
                note_ids.len()
            ));
        } else {
            next_steps.push(
                "The old MEMORY.md was empty; the bot starts layout 2 with an empty playbook."
                    .to_string(),
            );
        }
        next_steps.push(
            "The original MEMORY.md and HISTORY.md are kept read-only in memory/legacy/. A \
             downgrade puts them back exactly as they were."
                .to_string(),
        );
        match slot {
            Some(slot) => next_steps.push(format!(
                "Sleep is scheduled (`{slot}`): each night Kronloop tidies this bot's memory and \
                 tests it. Kronloop writes the day, week and month digests after each run."
            )),
            None => next_steps.push(
                "No sleep schedule was installed. Kronloop writes the day, week and month digests \
                 after each run."
                    .to_string(),
            ),
        }
        next_steps.push(
            "Draft this bot's memory test questions with Claude and edit them; they are imported \
             once the memory test is available."
                .to_string(),
        );
        Ok(UpgradeReport {
            playbook_seeded: seed,
            notes_created: note_ids.len(),
            legacy_block,
            next_steps,
        })
    }

    /// Puts `MEMORY.md` and `HISTORY.md` back from `legacy/` byte for byte,
    /// sets layout 1 and switches the legacy block off. Layout 2 files stay
    /// where they are. Refused when the bot is not on layout 2, when
    /// `legacy/MEMORY.md` is missing, while one of its runs is open, when its
    /// lock is busy, and inside a run.
    pub async fn downgrade_to_layout1(&self, dirs: &Dirs, bot: &Kronbot) -> CoreResult<()> {
        refuse_in_run(crate::env_mode::in_run(), "downgrading memory")?;
        let bot = self.get_kronbot(&bot.id).await?;
        if bot.memory_layout != 2 {
            return Err(invalid("memory_layout", "the bot is not on layout 2"));
        }
        let memory = dirs.kronbot_memory_dir(&bot.id);
        let legacy = match real_dir(&memory, &["legacy"], false) {
            Ok(p) => p,
            Err(CoreError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(invalid(
                    "legacy",
                    "memory/legacy/ is missing; nothing to restore",
                ))
            }
            Err(e) => return Err(e),
        };
        if !is_regular_file(&legacy.join("MEMORY.md")) {
            return Err(invalid(
                "legacy",
                "memory/legacy/MEMORY.md is missing; nothing to restore",
            ));
        }
        let _lock = exclusive(dirs, &bot.id, "downgrade")?;
        refuse_open_runs(dirs, &bot.id, "downgrade")?;

        let now = chrono::Utc::now().timestamp_millis();
        let before = read_optional(&memory.join("MEMORY.md"))?;
        let restored = read_optional(&legacy.join("MEMORY.md"))?;
        for name in LAYOUT1_FILES {
            let src = legacy.join(name);
            if !is_regular_file(&src) {
                continue;
            }
            let dest = memory.join(name);
            // A file in the way (an empty one recreated by layout 1 code, or
            // anything else) is archived unless it is empty or the same.
            if is_regular_file(&dest) {
                let current = std::fs::read(&dest)?;
                if !current.is_empty() && current != std::fs::read(&src)? {
                    archive(&memory, name, now)?;
                }
            } else if std::fs::symlink_metadata(&dest).is_ok() {
                crate::kronbot::memory::neutralize(&dest)?;
            }
            set_writable(&src, true)?;
            std::fs::rename(&src, &dest)?;
        }

        self.record_revision(
            dirs,
            NewRevision {
                bot: &bot,
                file: "MEMORY.md",
                before: before.as_deref(),
                after: restored.as_deref(),
                source: RevisionSource::Migration,
                run_id: None,
                author: Author::Bot.as_str(),
                rank: Rank::Bot.as_str(),
                source_trust: Trust::Exposed.as_str(),
                suspect: &[],
                over_limit: false,
                r#override: false,
                orphaned: false,
                consolidation_id: None,
                entity_id: None,
            },
        )
        .await?;
        sqlx::query("UPDATE kronbots SET memory_layout = 1, legacy_block = 0 WHERE id = ?1")
            .bind(&bot.id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// [`Repo::downgrade_to_layout1`], then the bot's sleep job is
    /// uninstalled and switched off, and with the last layout 2 bot the
    /// host's due-check job too. The rows stay (disabled) so the sleeps'
    /// history is kept; a later upgrade switches them on again.
    pub async fn downgrade_to_layout1_scheduled(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
        installer: &dyn JobInstaller,
    ) -> CoreResult<()> {
        self.downgrade_to_layout1(dirs, bot).await?;
        let bot = self.get_kronbot(&bot.id).await?;
        let mut errors = Vec::new();
        if let Some(job) = self.get_job_by_name(&sleep_job_name(&bot)).await? {
            if let Err(e) = self.switch_off_system_job(&job.id, installer).await {
                errors.push(e.to_string());
            }
        }
        let left: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM kronbots WHERE memory_layout = 2 AND deleted_at IS NULL",
        )
        .fetch_one(&self.pool)
        .await?;
        if left == 0 {
            if let Some(job) = self.get_job_by_name(DUE_CHECK_JOB).await? {
                if let Err(e) = self.switch_off_system_job(&job.id, installer).await {
                    errors.push(e.to_string());
                }
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(CoreError::Internal(format!(
                "downgraded, but a schedule could not be removed: {}",
                errors.join("; ")
            )))
        }
    }

    /// Whether a layout 2 bot lacks its sleep job, or the host its due-check
    /// job (no row, or a row switched off). Always `false` for layout 1.
    /// Reads only.
    pub async fn sleep_schedule_missing(&self, bot: &Kronbot) -> CoreResult<bool> {
        if bot.memory_layout != 2 {
            return Ok(false);
        }
        Ok(self.missing_schedules(bot).await?.iter().any(|m| *m))
    }

    /// (sleep job missing, due-check missing).
    async fn missing_schedules(&self, bot: &Kronbot) -> CoreResult<[bool; 2]> {
        let off = |j: Option<crate::job::Job>| j.is_none_or(|j| !j.enabled);
        Ok([
            off(self.get_job_by_name(&sleep_job_name(bot)).await?),
            off(self.get_job_by_name(DUE_CHECK_JOB).await?),
        ])
    }

    /// Gives a layout 2 bot the schedules an upgrade installs, for a bot
    /// upgraded before the upgrade installed them: its sleep job (at the
    /// bot's stored sleep time) and the host's due-check job, each only when
    /// it is missing, with the same steps as the upgrade. When both exist
    /// nothing changes and the report says so. Refused for a layout 1 bot
    /// and inside a run. A failed install removes what this call installed,
    /// so nothing is left half-installed.
    pub async fn install_sleep_schedule(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
        installer: &dyn JobInstaller,
        runner_path: &Path,
    ) -> CoreResult<SleepInstallReport> {
        refuse_in_run(crate::env_mode::in_run(), "installing the sleep schedule")?;
        let bot = self.get_kronbot(&bot.id).await?;
        if bot.memory_layout != 2 {
            return Err(invalid(
                "memory_layout",
                "the bot is not on layout 2; upgrading it installs the sleep schedule",
            ));
        }
        let sleep_job = sleep_job_name(&bot);
        let cron = self.sleep_settings(&bot.id).await?.consolidation_cron;
        let [sleep_missing, due_missing] = self.missing_schedules(&bot).await?;
        let mut installed: Vec<(String, bool)> = Vec::new();
        let mut names = Vec::new();
        let result: CoreResult<()> = async {
            if sleep_missing {
                installed.push(
                    self.install_system_job(
                        dirs,
                        &sleep_job,
                        &cron,
                        SLEEP_JOB_TIMEOUT,
                        JobKind::Consolidation,
                        Some(&bot.id),
                        installer,
                        runner_path,
                    )
                    .await?,
                );
                names.push(sleep_job.clone());
            }
            if due_missing {
                installed.push(
                    self.install_system_job(
                        dirs,
                        DUE_CHECK_JOB,
                        DUE_CHECK_CRON,
                        DUE_CHECK_TIMEOUT,
                        JobKind::DueCheck,
                        None,
                        installer,
                        runner_path,
                    )
                    .await?,
                );
                names.push(DUE_CHECK_JOB.to_string());
            }
            Ok(())
        }
        .await;
        if let Err(e) = result {
            for (id, created) in installed.iter().rev() {
                let _ = installer.uninstall(id);
                let _ = self.remove_system_job_row(id, *created).await;
            }
            return Err(e);
        }
        Ok(SleepInstallReport {
            already_installed: names.is_empty(),
            installed: names,
            sleep_job,
            cron,
        })
    }

    /// Creates (or switches back on) one system job and installs it. The row
    /// is created disabled through `create_job_with_schedule`, gets its kind
    /// and bot, and only then is enabled and installed, so the scheduler
    /// never fires it as a plain job. Returns the job id and whether the row
    /// is new.
    #[allow(clippy::too_many_arguments)]
    async fn install_system_job(
        &self,
        dirs: &Dirs,
        name: &str,
        cron: &str,
        timeout_sec: i64,
        kind: JobKind,
        bot_id: Option<&str>,
        installer: &dyn JobInstaller,
        runner_path: &Path,
    ) -> CoreResult<(String, bool)> {
        let (id, created) = match self.get_job_by_name(name).await? {
            Some(job) => (job.id, false),
            None => {
                let job = create_job_with_schedule(
                    self,
                    dirs,
                    NewJob {
                        env_mode: Some(EnvMode::Clean),
                        name: name.to_string(),
                        cron: cron.to_string(),
                        prompt_body: "Kronloop system job: no prompt is used.".into(),
                        enabled: false,
                        model: None,
                        cwd: None,
                        allowed_tools: None,
                        mcp: None,
                        env: None,
                        timeout_sec: Some(timeout_sec),
                        dangerously_skip_permissions: false,
                        post_run_hook: None,
                        secret_keys: vec![],
                        run_once: false,
                        kronbot_id: None,
                        runtime: None,
                        // Maintenance runs never get the ask-first hook.
                        ask_first: Some(false),
                        boxed: Some(false),
                        box_folders: None,
                    },
                    installer,
                    runner_path,
                )
                .await?;
                (job.id, true)
            }
        };
        sqlx::query(
            "UPDATE jobs SET kind = ?2, kronbot_id = ?3, cron = ?4, timeout_sec = ?5,
             env_mode = 'clean', enabled = 1 WHERE id = ?1",
        )
        .bind(&id)
        .bind(kind)
        .bind(bot_id)
        .bind(cron)
        .bind(timeout_sec)
        .execute(&self.pool)
        .await?;
        let job = self.get_job(&id).await?;
        if let Err(e) = installer.install(&job, runner_path) {
            let _ = self.remove_system_job_row(&id, created).await;
            return Err(CoreError::Internal(format!(
                "scheduler install of {name} failed: {e}"
            )));
        }
        Ok((id, created))
    }

    /// Undo of [`Repo::install_system_job`]: a new row is deleted, an
    /// existing one is switched off again.
    async fn remove_system_job_row(&self, id: &str, created: bool) -> CoreResult<()> {
        if created {
            self.hard_delete_job(id).await
        } else {
            sqlx::query("UPDATE jobs SET enabled = 0 WHERE id = ?1")
                .bind(id)
                .execute(&self.pool)
                .await?;
            Ok(())
        }
    }

    async fn switch_off_system_job(
        &self,
        id: &str,
        installer: &dyn JobInstaller,
    ) -> CoreResult<()> {
        sqlx::query("UPDATE jobs SET enabled = 0 WHERE id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        installer
            .uninstall(id)
            .map_err(|e| CoreError::Internal(format!("scheduler uninstall failed: {e}")))
    }

    /// The owner switches the legacy block off. An error when it is not on.
    pub async fn dismiss_legacy_block(&self, bot_id: &str) -> CoreResult<()> {
        if !self.memory_settings(bot_id).await?.legacy_block {
            return Err(invalid("legacy_block", "the legacy block is not on"));
        }
        self.set_legacy_block(bot_id, false).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::index::test_support::{ms, Fixture};
    use crate::memory::loader::{CUT_LEGACY, LEGACY, LEGACY_CAP};
    use crate::memory::notes::NoteState;

    const NOW: &str = "2026-11-20T10:00:00Z";

    /// `n` single-line paragraphs of exactly `len` characters, each unique.
    fn paragraphs(n: usize, len: usize) -> Vec<String> {
        (0..n)
            .map(|i| {
                let mut p = format!("P{i:02} remembers");
                let mut w = 0;
                while p.len() < len {
                    p.push_str(&format!(" w{i}x{w}"));
                    w += 1;
                }
                p.truncate(len);
                p.trim_end().to_string()
            })
            .collect()
    }

    fn write_layout1(f: &Fixture, memory: &str, history: &str) {
        std::fs::write(f.memory_dir().join("MEMORY.md"), memory).unwrap();
        std::fs::write(f.memory_dir().join("HISTORY.md"), history).unwrap();
    }

    async fn upgrade(f: &Fixture) -> CoreResult<UpgradeReport> {
        f.repo.upgrade_to_layout2_at(&f.dirs, &f.bot, ms(NOW)).await
    }

    async fn migration_notes(f: &Fixture) -> Vec<String> {
        let mut notes = f
            .repo
            .list_notes(&f.bot.id, Some(NoteState::Pending))
            .await
            .unwrap();
        notes.retain(|n| n.origin == NoteOrigin::Migration);
        notes.reverse(); // oldest first = file order
        notes.into_iter().map(|n| n.text).collect()
    }

    #[tokio::test]
    async fn upgrade_3800_chars_first_run_loads_all_of_it() {
        let f = Fixture::new().await;
        let paras = paragraphs(19, 198);
        let text = paras.join("\n\n");
        assert!((3_750..=3_850).contains(&text.chars().count()));
        write_layout1(&f, &text, "2026-11-01 run ok\n");

        let report = upgrade(&f).await.unwrap();
        assert!(!report.playbook_seeded);
        assert!(report.legacy_block);
        assert_eq!(report.notes_created, 19);
        assert!(!report.next_steps.is_empty());

        let bot = f.repo.get_kronbot(&f.bot.id).await.unwrap();
        assert_eq!(bot.memory_layout, 2);
        let ctx = f
            .repo
            .build_context(&f.dirs, &bot, None, "the first run")
            .await
            .unwrap();
        let rendered = ctx.render();
        let legacy = &ctx.blocks.iter().find(|b| b.name == LEGACY).unwrap().text;
        assert!(!legacy.is_empty(), "legacy block is loaded");
        for p in &paras {
            assert!(rendered.contains(p.as_str()), "paragraph missing: {p}");
        }
        // Every paragraph is also a pending note.
        assert_eq!(migration_notes(&f).await, paras);
    }

    #[tokio::test]
    async fn upgrade_1500_chars_becomes_playbook_no_legacy_block() {
        let f = Fixture::new().await;
        let text = format!("- {}\n", paragraphs(8, 200).join("\n- "));
        let text = &text[..1_500];
        write_layout1(&f, text, "history\n");

        let report = upgrade(&f).await.unwrap();
        assert!(report.playbook_seeded);
        assert!(!report.legacy_block);
        assert_eq!(report.notes_created, 0);

        let playbook = std::fs::read_to_string(f.memory_dir().join("playbook.md")).unwrap();
        let (fm, body) = frontmatter::parse(&playbook).unwrap();
        assert_eq!(body, text, "the playbook is MEMORY.md as is");
        assert_eq!(fm.kind, Some(Kind::Playbook));
        assert!(fm.id.as_deref().unwrap().starts_with("pbk-playbook-"));
        assert_eq!(fm.status, Some(Status::Active));
        assert_eq!(fm.author, Some(Author::Bot));
        assert_eq!(fm.rank, Some(Rank::Bot));
        assert_eq!(fm.source_trust, Some(Trust::Exposed));
        assert_eq!(fm.recorded_at.unwrap().timestamp_millis(), ms(NOW));

        let settings = f.repo.memory_settings(&f.bot.id).await.unwrap();
        assert!(!settings.legacy_block);
        assert!(!f.memory_dir().join("MEMORY.md").exists());
        assert_eq!(
            std::fs::read_to_string(f.memory_dir().join("legacy/MEMORY.md")).unwrap(),
            text
        );
        assert!(migration_notes(&f).await.is_empty());
        let bot = f.repo.get_kronbot(&f.bot.id).await.unwrap();
        let ctx = f
            .repo
            .build_context(&f.dirs, &bot, None, "t")
            .await
            .unwrap();
        let legacy = &ctx.blocks.iter().find(|b| b.name == LEGACY).unwrap().text;
        assert!(legacy.is_empty(), "not loaded twice: {legacy}");
        // The playbook is indexed.
        assert!(f
            .repo
            .get_entity(&f.bot.id, fm.id.as_deref().unwrap())
            .await
            .unwrap()
            .is_some());
    }

    #[tokio::test]
    async fn upgrade_9000_chars_legacy_block_capped() {
        let f = Fixture::new().await;
        let mut paras = paragraphs(42, 200);
        // One paragraph over the note limit: split on sentences, nothing lost.
        let long: Vec<String> = (0..30)
            .map(|i| format!("Sentence {i} of the long one."))
            .collect();
        paras.insert(5, long.join(" "));
        let text = paras.join("\n\n");
        assert!(text.chars().count() >= 9_000, "{}", text.chars().count());
        write_layout1(&f, &text, "");

        let report = upgrade(&f).await.unwrap();
        assert!(report.legacy_block);
        assert!(
            !f.memory_dir().join("playbook.md").exists(),
            "playbook starts empty"
        );

        let bot = f.repo.get_kronbot(&f.bot.id).await.unwrap();
        let ctx = f
            .repo
            .build_context(&f.dirs, &bot, None, "t")
            .await
            .unwrap();
        let legacy = &ctx.blocks.iter().find(|b| b.name == LEGACY).unwrap().text;
        assert!(
            legacy.chars().count() <= LEGACY_CAP,
            "{}",
            legacy.chars().count()
        );
        assert!(legacy.contains(CUT_LEGACY), "{legacy}");
        assert!(ctx.total_chars <= 16_000);

        let notes = migration_notes(&f).await;
        assert_eq!(notes.len(), report.notes_created);
        assert!(notes.iter().all(|n| n.chars().count() <= NOTE_CHARS));
        let all = notes.join("\n");
        for p in paras.iter().filter(|p| p.len() <= NOTE_CHARS) {
            assert!(notes.contains(p), "paragraph is one note: {p}");
        }
        for s in &long {
            assert!(all.contains(s.as_str()), "sentence lost: {s}");
        }
    }

    #[tokio::test]
    async fn downgrade_restores_both_files_byte_for_byte() {
        let f = Fixture::new().await;
        let memory = "- Line one  \r\n- Line two\r\n\r\n\ttabbed, no final newline";
        let history = "2026-11-01 ok\n2026-11-02 exit 1\n";
        write_layout1(&f, memory, history);
        upgrade(&f).await.unwrap();
        // Layout 1 code may recreate an empty MEMORY.md in the meantime.
        std::fs::write(f.memory_dir().join("MEMORY.md"), "").unwrap();

        f.repo.downgrade_to_layout1(&f.dirs, &f.bot).await.unwrap();
        assert_eq!(
            std::fs::read(f.memory_dir().join("MEMORY.md")).unwrap(),
            memory.as_bytes()
        );
        assert_eq!(
            std::fs::read(f.memory_dir().join("HISTORY.md")).unwrap(),
            history.as_bytes()
        );
        let meta = std::fs::metadata(f.memory_dir().join("MEMORY.md")).unwrap();
        assert!(!meta.permissions().readonly(), "writable again");
        let bot = f.repo.get_kronbot(&f.bot.id).await.unwrap();
        assert_eq!(bot.memory_layout, 1);
        assert!(!f.repo.memory_settings(&bot.id).await.unwrap().legacy_block);
        // Layout 2 files stay.
        assert!(f.memory_dir().join("playbook.md").exists());
        assert!(f.memory_dir().join("index.md").exists());

        // Not on layout 2 any more: refused.
        assert!(f.repo.downgrade_to_layout1(&f.dirs, &bot).await.is_err());
        // And the bot can be upgraded again.
        upgrade(&f).await.unwrap();
    }

    #[tokio::test]
    async fn downgrade_without_legacy_is_refused() {
        let f = Fixture::new().await;
        write_layout1(&f, &"x ".repeat(1_500), "");
        upgrade(&f).await.unwrap();
        let legacy = f.memory_dir().join("legacy");
        for name in LAYOUT1_FILES {
            set_writable(&legacy.join(name), true).unwrap();
            std::fs::remove_file(legacy.join(name)).unwrap();
        }
        let err = f
            .repo
            .downgrade_to_layout1(&f.dirs, &f.bot)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("legacy"), "{err}");
        assert_eq!(
            f.repo.get_kronbot(&f.bot.id).await.unwrap().memory_layout,
            2
        );
    }

    #[tokio::test]
    async fn upgrade_is_one_migration_revision() {
        let f = Fixture::new().await;
        write_layout1(&f, &paragraphs(30, 150).join("\n\n"), "h\n");
        let before = f.repo.list_memory_revisions(&f.bot.id, 1000).await.unwrap();
        upgrade(&f).await.unwrap();
        let after = f.repo.list_memory_revisions(&f.bot.id, 1000).await.unwrap();
        assert_eq!(after.len(), before.len() + 1);
        let rev = &after[0];
        assert_eq!(rev.source, RevisionSource::Migration);
        assert_eq!(rev.file, "MEMORY.md");
        assert_eq!(rev.source_trust, "exposed");
        assert!(rev.before_hash.is_some());
        assert_eq!(
            after
                .iter()
                .filter(|r| r.source == RevisionSource::Migration)
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn upgrade_twice_is_refused() {
        let f = Fixture::new().await;
        write_layout1(&f, "- keep it short\n", "h\n");
        upgrade(&f).await.unwrap();
        let playbook = std::fs::read(f.memory_dir().join("playbook.md")).unwrap();
        let err = upgrade(&f).await.unwrap_err();
        assert!(err.to_string().contains("already on layout 2"), "{err}");
        assert_eq!(
            std::fs::read(f.memory_dir().join("playbook.md")).unwrap(),
            playbook
        );
        assert_eq!(
            std::fs::read_to_string(f.memory_dir().join("legacy/MEMORY.md")).unwrap(),
            "- keep it short\n"
        );
        let revisions = f.repo.list_memory_revisions(&f.bot.id, 1000).await.unwrap();
        assert_eq!(
            revisions
                .iter()
                .filter(|r| r.source == RevisionSource::Migration)
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn upgrade_refused_while_run_open_or_lock_busy() {
        let f = Fixture::new().await;
        write_layout1(&f, "- short\n", "");

        let lock = match BotLock::try_acquire(&f.dirs, &f.bot.id, LockMode::Shared).unwrap() {
            LockAttempt::Acquired(l) => l,
            LockAttempt::Busy(_) => panic!("free"),
        };
        let err = upgrade(&f).await.unwrap_err();
        assert!(err.to_string().contains("busy"), "{err}");
        drop(lock);

        manifest::open(&f.dirs, &f.bot.id, "run-1").unwrap();
        let err = upgrade(&f).await.unwrap_err();
        assert!(err.to_string().contains("still open"), "{err}");
        assert_eq!(
            std::fs::read_to_string(f.memory_dir().join("MEMORY.md")).unwrap(),
            "- short\n",
            "nothing moved"
        );
        assert_eq!(
            f.repo.get_kronbot(&f.bot.id).await.unwrap().memory_layout,
            1
        );
    }

    #[tokio::test]
    async fn dismiss_legacy_block_only_when_on() {
        let f = Fixture::new().await;
        assert!(f.repo.dismiss_legacy_block(&f.bot.id).await.is_err());
        write_layout1(&f, &paragraphs(12, 200).join("\n\n"), "");
        upgrade(&f).await.unwrap();
        f.repo.dismiss_legacy_block(&f.bot.id).await.unwrap();
        assert!(
            !f.repo
                .memory_settings(&f.bot.id)
                .await
                .unwrap()
                .legacy_block
        );
        assert!(f.repo.dismiss_legacy_block(&f.bot.id).await.is_err());
    }

    /// Installs all but the job named `fail`; records installs and uninstalls.
    #[derive(Default)]
    struct NameInstaller {
        fail: Option<&'static str>,
        installed: std::sync::Mutex<Vec<String>>,
        uninstalled: std::sync::Mutex<Vec<String>>,
    }
    impl JobInstaller for NameInstaller {
        fn install(&self, job: &crate::job::Job, _: &Path) -> anyhow::Result<()> {
            if self.fail == Some(job.name.as_str()) {
                anyhow::bail!("fake install failure");
            }
            self.installed.lock().unwrap().push(job.name.clone());
            Ok(())
        }
        fn uninstall(&self, id: &str) -> anyhow::Result<()> {
            self.uninstalled.lock().unwrap().push(id.to_string());
            Ok(())
        }
    }

    async fn enabled_system_jobs(f: &Fixture) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM jobs WHERE enabled = 1 AND kind != 'job'")
            .fetch_one(&f.repo.pool)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn install_sleep_schedule_installs_missing_then_is_a_no_op() {
        let f = Fixture::new().await;
        let runner = Path::new("/opt/kronloop-run");
        // Upgraded without schedules, as before plan Task 21.
        upgrade(&f).await.unwrap();
        let bot = f.repo.get_kronbot(&f.bot.id).await.unwrap();
        assert!(f.repo.sleep_schedule_missing(&bot).await.unwrap());
        f.repo
            .set_consolidation_cron(&bot.id, "15 3 * * *")
            .await
            .unwrap();
        let rec = NameInstaller::default();
        let r = f
            .repo
            .install_sleep_schedule(&f.dirs, &bot, &rec, runner)
            .await
            .unwrap();
        let name = sleep_job_name(&bot);
        assert!(!r.already_installed);
        assert_eq!(r.installed, vec![name.clone(), DUE_CHECK_JOB.to_string()]);
        assert_eq!(*rec.installed.lock().unwrap(), r.installed);
        let job = f.repo.get_job_by_name(&name).await.unwrap().unwrap();
        assert_eq!(
            (job.kind, job.cron.as_str(), job.enabled),
            (JobKind::Consolidation, "15 3 * * *", true)
        );
        assert_eq!(job.kronbot_id.as_deref(), Some(bot.id.as_str()));
        assert!(!f.repo.sleep_schedule_missing(&bot).await.unwrap());

        // Both there: nothing changes, and it says so.
        let again = NameInstaller::default();
        let r = f
            .repo
            .install_sleep_schedule(&f.dirs, &bot, &again, runner)
            .await
            .unwrap();
        assert!(r.already_installed && r.installed.is_empty());
        assert!(again.installed.lock().unwrap().is_empty());
        assert_eq!(enabled_system_jobs(&f).await, 2);
    }

    #[tokio::test]
    async fn install_sleep_schedule_refused_on_layout1_and_failure_leaves_nothing() {
        let f = Fixture::new().await;
        let runner = Path::new("/opt/kronloop-run");
        let err = f
            .repo
            .install_sleep_schedule(&f.dirs, &f.bot, &NameInstaller::default(), runner)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("not on layout 2"), "{err}");
        assert!(!f.repo.sleep_schedule_missing(&f.bot).await.unwrap());

        upgrade(&f).await.unwrap();
        // The sleep job installs, the due-check fails: the sleep job goes too.
        let rec = NameInstaller {
            fail: Some(DUE_CHECK_JOB),
            ..NameInstaller::default()
        };
        let err = f
            .repo
            .install_sleep_schedule(&f.dirs, &f.bot, &rec, runner)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("scheduler install"), "{err}");
        assert_eq!(rec.uninstalled.lock().unwrap().len(), 1);
        assert_eq!(enabled_system_jobs(&f).await, 0);
        let bot = f.repo.get_kronbot(&f.bot.id).await.unwrap();
        assert!(f
            .repo
            .get_job_by_name(&sleep_job_name(&bot))
            .await
            .unwrap()
            .is_none());
        assert!(f.repo.sleep_schedule_missing(&bot).await.unwrap());
    }

    #[test]
    fn split_keeps_every_character_of_text() {
        let word_soup = "a".repeat(1_200);
        let pieces = split_for_notes(&format!("short\n\n{word_soup}\n\nend"));
        assert!(pieces.iter().all(|p| p.chars().count() <= NOTE_CHARS));
        assert_eq!(pieces.first().map(String::as_str), Some("short"));
        assert_eq!(pieces.last().map(String::as_str), Some("end"));
        let joined: usize = pieces.iter().map(|p| p.matches('a').count()).sum();
        assert_eq!(joined, 1_200);
    }
}
