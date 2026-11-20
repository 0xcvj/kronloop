//! Owner-side memory operations shared by `kronloopctl memory` and the
//! desktop's memory commands. This one file is compiled into both crates
//! (`src-tauri` includes it with `#[path]`), so the CLI and the app run the
//! same steps and cannot drift. It uses only `kronloop_core`, `uuid` and std.
//!
//! Everything here composes core methods; nothing re-implements them.

use kronloop_core::db::Repo;
use kronloop_core::job::{Job, MemoryAccess};
use kronloop_core::kronbot::memory::{Revision, RevisionSource};
use kronloop_core::kronbot::Kronbot;
use kronloop_core::lock::{BotLock, LockAttempt, LockMode};
use kronloop_core::memory::commit::{CommitInput, CommitReport};
use kronloop_core::memory::entity::kind_of_path;
use kronloop_core::memory::loader::MemoryContext;
use kronloop_core::memory::{frontmatter, limits, manifest, Author, Trust};
use kronloop_core::paths::Dirs;
use kronloop_core::{CoreError, CoreResult};
use std::path::{Component, Path};

/// Settings key the runner reads: how the Claude memory block is passed.
pub const BLOCK_VIA_KEY: &str = "memory.claude_block_via";
/// Settings key the runner reads: pin Claude's settings sources for clean runs.
pub const PIN_SETTINGS_KEY: &str = "memory.claude_pin_settings";
pub const BLOCK_VIA_DEFAULT: &str = "file";
pub const PIN_SETTINGS_DEFAULT: &str = "on";

pub fn invalid(field: &str, message: impl Into<String>) -> CoreError {
    CoreError::Validation {
        field: field.into(),
        message: message.into(),
    }
}

/// The one refusal every owner write gives inside a run (a bot must not
/// approve its own proposals, edit as the owner, release its quarantine …).
pub fn refuse_in_run(in_run: bool, what: &str) -> CoreResult<()> {
    if in_run {
        return Err(invalid(
            "run",
            format!("{what} is refused inside a run; the owner does this"),
        ));
    }
    Ok(())
}

/// [`refuse_in_run`] with the real environment.
pub fn refuse_here(what: &str) -> CoreResult<()> {
    refuse_in_run(kronloop_core::env_mode::in_run(), what)
}

/// Job commands inside a run: a job that runs as a Kronbot (before or after
/// the change) is the bot's own configuration, so changing it from inside a
/// run is refused like an owner write. Plain jobs are left alone.
pub fn refuse_bot_job_here(
    before: Option<&str>,
    after: Option<&str>,
    what: &str,
) -> CoreResult<()> {
    if before.is_some() || after.is_some() {
        return refuse_here(what);
    }
    Ok(())
}

/// The error a core owner method gives when a run (or sleep) holds the bot
/// lock. The core methods never wait; the CLI retries on exactly this.
pub fn is_lock_busy(e: &CoreError) -> bool {
    matches!(e, CoreError::Validation { message, .. }
        if message.starts_with("the bot is running;") || message.starts_with("the bot is busy"))
}

/// The exclusive bot lock without waiting, for the owner writes whose core
/// method does not take it itself. Same message as the core methods.
pub fn exclusive(dirs: &Dirs, bot_id: &str, what: &str) -> CoreResult<BotLock> {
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

/// A bot by slug or id; an unknown one is a plain validation error.
pub async fn bot(repo: &Repo, ident: &str) -> CoreResult<Kronbot> {
    match repo.get_kronbot(ident).await {
        Err(CoreError::Db(sqlx_err)) if sqlx_err.to_string().contains("no rows") => Err(invalid(
            "kronbot",
            format!("no Kronbot with slug or id `{ident}`"),
        )),
        other => other,
    }
}

/// A layout 2 bot; a layout 1 bot is pointed at the upgrade.
pub async fn layout2_bot(repo: &Repo, ident: &str) -> CoreResult<Kronbot> {
    let b = bot(repo, ident).await?;
    if b.memory_layout != 2 {
        return Err(invalid(
            "memory_layout",
            format!(
                "`{}` uses layout 1 memory; upgrade it first (`kronloopctl memory upgrade --bot {}`)",
                b.slug, b.slug
            ),
        ));
    }
    Ok(b)
}

/// A job by id or name.
pub async fn job(repo: &Repo, ident: &str) -> CoreResult<Job> {
    if let Ok(j) = repo.get_job(ident).await {
        return Ok(j);
    }
    if let Some(j) = repo.get_job_by_name(ident).await? {
        return Ok(j);
    }
    Err(invalid("job", format!("no job with id or name `{ident}`")))
}

fn plain_rel(rel: &str) -> bool {
    !rel.is_empty()
        && Path::new(rel)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

/// An entry id or a path relative to `memory/` → the knowledge file's path.
pub async fn resolve_rel(repo: &Repo, bot: &Kronbot, target: &str) -> CoreResult<String> {
    if target.ends_with(".md") {
        if !plain_rel(target) || kind_of_path(target).is_none() {
            return Err(invalid(
                "path",
                format!("`{target}` is not a knowledge file (playbook.md or <kind dir>/<name>.md)"),
            ));
        }
        return Ok(target.to_string());
    }
    match repo.get_entity(&bot.id, target).await? {
        Some(e) => Ok(e.path),
        None => Err(invalid("id", format!("no memory entry `{target}`"))),
    }
}

/// Refuses a text the owner path would not keep: unparsable frontmatter or a
/// body over the per-file limit (spec §4.2; the body is counted).
pub fn check_text(rel: &str, text: &str) -> CoreResult<()> {
    let kind = kind_of_path(rel)
        .ok_or_else(|| invalid("path", format!("`{rel}` is not a knowledge file")))?;
    let (_, body) = frontmatter::parse(text)
        .map_err(|e| invalid("frontmatter", format!("{rel}: {e}; nothing was changed")))?;
    let lim = limits::limit(kind);
    let chars = body.chars().count();
    if chars > lim.chars {
        return Err(invalid(
            "limit",
            format!(
                "{rel}: the body has {chars} characters; a {} file is at most {}. Nothing was changed",
                kind.as_str(),
                lim.chars
            ),
        ));
    }
    let lines: Vec<&str> = body.lines().filter(|l| !l.trim().is_empty()).collect();
    if let Some(max) = lim.lines {
        if lines.len() > max {
            return Err(invalid(
                "limit",
                format!(
                    "{rel}: {} lines; a {} file is at most {max}. Nothing was changed",
                    lines.len(),
                    kind.as_str()
                ),
            ));
        }
    }
    if let Some(per) = lim.per_line {
        if let Some(long) = lines.iter().find(|l| l.chars().count() > per) {
            return Err(invalid(
                "limit",
                format!(
                    "{rel}: a line has {} characters; at most {per} per line. Nothing was changed",
                    long.chars().count()
                ),
            ));
        }
    }
    Ok(())
}

/// Writes (or with `None` removes) `rel` under `root` without following a
/// link: every folder on the way must be a real folder, the file is written
/// next to its target and renamed over it.
fn write_rel(root: &Path, rel: &str, text: Option<&str>) -> CoreResult<()> {
    if !plain_rel(rel) {
        return Err(invalid(
            "path",
            format!("`{rel}` is not a plain relative path"),
        ));
    }
    let path = root.join(rel);
    let mut dir = root.to_path_buf();
    let parts: Vec<_> = Path::new(rel).components().collect();
    for part in &parts[..parts.len() - 1] {
        dir.push(part.as_os_str());
        match std::fs::symlink_metadata(&dir) {
            Ok(m) if m.is_dir() && !m.file_type().is_symlink() => {}
            Ok(_) => {
                return Err(invalid(
                    "path",
                    format!("`{}` is not a regular folder", dir.display()),
                ))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && text.is_some() => {
                std::fs::create_dir(&dir)?
            }
            Err(e) => return Err(e.into()),
        }
    }
    if let Ok(m) = std::fs::symlink_metadata(&path) {
        if !m.is_file() || m.file_type().is_symlink() {
            return Err(invalid(
                "path",
                format!("`{rel}` is not a regular file; nothing was changed"),
            ));
        }
    }
    match text {
        Some(text) => {
            let tmp = path.with_file_name(format!(
                ".{}.owner-{}",
                path.file_name().unwrap_or_default().to_string_lossy(),
                uuid::Uuid::new_v4()
            ));
            std::fs::write(&tmp, text)?;
            if let Err(e) = std::fs::rename(&tmp, &path) {
                let _ = std::fs::remove_file(&tmp);
                return Err(e.into());
            }
        }
        None => match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        },
    }
    Ok(())
}

/// One owner change of one knowledge file, through the post-run commit as
/// the owner (author, rank and trust `owner`), so it gets a before-copy and
/// a revision. `expect`: the file's hash must still be this (`None` = absent)
/// or nothing is written and a conflict is reported. Caller holds the lock.
async fn owner_commit(
    repo: &Repo,
    dirs: &Dirs,
    bot: &Kronbot,
    rel: &str,
    after: Option<&str>,
    source: RevisionSource,
    expect: Option<Option<&str>>,
) -> CoreResult<CommitReport> {
    if let Some(open) = manifest::list_open(dirs, &bot.id)?.first() {
        return Err(invalid(
            "manifest",
            format!(
                "run `{}` has not been committed yet; try again after it is recovered",
                open.run_id
            ),
        ));
    }
    let run_id = format!("owner-{}", uuid::Uuid::new_v4());
    let m = manifest::open(dirs, &bot.id, &run_id)?;
    let current = m.files.get(rel).map(String::as_str);
    if let Some(expected) = expect {
        if current != expected {
            manifest::mark_committed(dirs, &bot.id, &run_id)?;
            return Err(invalid(
                "conflict",
                format!("`{rel}` changed since that revision; nothing was overwritten"),
            ));
        }
    }
    let root = dirs.kronbot_memory_dir(&bot.id);
    if let Err(e) = write_rel(&root, rel, after) {
        manifest::mark_committed(dirs, &bot.id, &run_id)?;
        return Err(e);
    }
    // The owner is not a quarantined run: the commit must not put the
    // owner's own change back because the bot is quarantined.
    let mut owner_view = bot.clone();
    owner_view.quarantined_at = None;
    let result = repo
        .commit_run_changes(
            dirs,
            CommitInput {
                bot: &owner_view,
                manifest: &m,
                run_id: None,
                source,
                author: Author::Owner,
                trust: Trust::Owner,
                access: MemoryAccess::Write,
                orphaned: false,
                hold_all: None,
            },
        )
        .await;
    if result.is_err() {
        // Put the file back as it was before this change.
        let before = match current {
            Some(sha) => manifest::read_object(dirs, &bot.id, sha)?,
            None => None,
        };
        let _ = write_rel(&root, rel, before.as_deref());
        let _ = manifest::mark_committed(dirs, &bot.id, &run_id);
    }
    result
}

/// What an owner save left on disk, read back after the commit.
pub struct Saved {
    pub path: String,
    /// The file as it is now (the commit sets the Kronloop-owned fields).
    pub text: String,
    pub revision: Option<Revision>,
    pub report: CommitReport,
}

/// `memory edit --set-file` / `memory_save_entity`: the owner replaces one
/// knowledge file. Refused (file unchanged) over the per-file limit or with
/// unparsable frontmatter.
pub async fn save_entity(
    repo: &Repo,
    dirs: &Dirs,
    bot_ident: &str,
    target: &str,
    text: &str,
    in_run: bool,
) -> CoreResult<Saved> {
    refuse_in_run(in_run, "editing memory as the owner")?;
    let bot = layout2_bot(repo, bot_ident).await?;
    let rel = resolve_rel(repo, &bot, target).await?;
    check_text(&rel, text)?;
    let _lock = exclusive(dirs, &bot.id, "save")?;
    let report = owner_commit(
        repo,
        dirs,
        &bot,
        &rel,
        Some(text),
        RevisionSource::Manual,
        None,
    )
    .await?;
    let on_disk =
        std::fs::read_to_string(dirs.kronbot_memory_dir(&bot.id).join(&rel)).unwrap_or_default();
    let revision = report.revisions.iter().find(|r| r.file == rel).cloned();
    if revision.is_none() && !report.held.is_empty() {
        return Err(invalid(
            "held",
            format!(
                "the change to `{rel}` was held for review (proposal {})",
                report.held.join(", ")
            ),
        ));
    }
    Ok(Saved {
        path: rel,
        text: on_disk,
        revision,
        report,
    })
}

/// `memory revisions revert` / `memory_revert_revision`. Layout 1 keeps its
/// own revert. Layout 2 writes the before-copy back through the owner commit
/// (a `revert` revision); a file changed since the revision is a conflict,
/// and a `migration` revision is refused (the way back is the downgrade).
pub async fn revert_revision(
    repo: &Repo,
    dirs: &Dirs,
    bot_ident: &str,
    revision_id: &str,
    in_run: bool,
) -> CoreResult<Revision> {
    refuse_in_run(in_run, "reverting memory")?;
    let bot = bot(repo, bot_ident).await?;
    let rev = repo
        .get_memory_revision(revision_id)
        .await
        .map_err(|_| invalid("revision", format!("no revision `{revision_id}`")))?;
    if rev.kronbot_id != bot.id {
        return Err(invalid(
            "revision",
            "the revision does not belong to this Kronbot",
        ));
    }
    if rev.source == RevisionSource::Migration {
        return Err(invalid(
            "revision",
            format!(
                "a migration revision is not reverted; use `kronloopctl memory downgrade --bot {}`",
                bot.slug
            ),
        ));
    }
    if bot.memory_layout != 2 {
        let _lock = exclusive(dirs, &bot.id, "revert")?;
        return repo.revert_memory(dirs, revision_id).await;
    }
    if kind_of_path(&rev.file).is_none() {
        return Err(invalid(
            "revision",
            format!("`{}` is not a knowledge file", rev.file),
        ));
    }
    let before =
        match &rev.before_hash {
            Some(sha) => Some(manifest::read_object(dirs, &bot.id, sha)?.ok_or_else(|| {
                invalid("revision", "the before-copy of this revision is missing")
            })?),
            None => None,
        };
    let _lock = exclusive(dirs, &bot.id, "revert")?;
    let report = owner_commit(
        repo,
        dirs,
        &bot,
        &rev.file,
        before.as_deref(),
        RevisionSource::Revert,
        Some(rev.after_hash.as_deref()),
    )
    .await?;
    report
        .revisions
        .into_iter()
        .find(|r| r.file == rev.file)
        .ok_or_else(|| invalid("revision", "the commit recorded no revert revision"))
}

/// The task text a job's run primes on: its prompt file ("" when absent).
pub fn job_task_text(dirs: &Dirs, job: &Job) -> String {
    std::fs::read_to_string(dirs.prompt_path(&job.id)).unwrap_or_default()
}

/// `memory show --context` / `memory_context_preview`: what the next run of
/// `job` (or of the bot with no job) gets. Reads only.
pub async fn context_preview(
    repo: &Repo,
    dirs: &Dirs,
    bot_ident: &str,
    job_ident: Option<&str>,
) -> CoreResult<(Kronbot, MemoryContext)> {
    let bot = layout2_bot(repo, bot_ident).await?;
    let job = match job_ident {
        Some(ident) => {
            let j = job(repo, ident).await?;
            if j.kronbot_id.as_deref() != Some(bot.id.as_str()) {
                return Err(invalid(
                    "job",
                    format!("job `{ident}` does not run as `{}`", bot.slug),
                ));
            }
            Some(j)
        }
        None => None,
    };
    let task = job
        .as_ref()
        .map(|j| job_task_text(dirs, j))
        .unwrap_or_default();
    let ctx = repo.build_context(dirs, &bot, job.as_ref(), &task).await?;
    Ok((bot, ctx))
}

/// The two runner settings: (`file`|`arg`, `on`|`off`).
pub async fn claude_config(repo: &Repo) -> CoreResult<(String, String)> {
    Ok((
        repo.settings_get(BLOCK_VIA_KEY)
            .await?
            .unwrap_or_else(|| BLOCK_VIA_DEFAULT.into()),
        repo.settings_get(PIN_SETTINGS_KEY)
            .await?
            .unwrap_or_else(|| PIN_SETTINGS_DEFAULT.into()),
    ))
}

/// The review list of one bot: revisions whose label is not cleared yet
/// (written by an `exposed` or `external` run, or flagged suspect), and
/// the bot's open proposals. Newest first.
pub async fn review_list(
    repo: &Repo,
    bot: &Kronbot,
) -> CoreResult<(
    Vec<Revision>,
    Vec<kronloop_core::memory::proposals::Proposal>,
)> {
    let revisions = repo
        .list_memory_revisions(&bot.id, 1000)
        .await?
        .into_iter()
        .filter(|r| {
            r.trust_cleared_at.is_none()
                && r.purged_at.is_none()
                && (!r.suspect.is_empty()
                    || r.source_trust == "exposed"
                    || r.source_trust == "external")
        })
        .collect();
    let proposals = repo
        .list_proposals(
            Some(&bot.id),
            Some(kronloop_core::memory::proposals::ProposalState::Proposed),
        )
        .await?;
    Ok((revisions, proposals))
}

/// `memory review --trust` / `memory_trust_revision`: clears the label and
/// returns the revision as stored afterwards.
pub async fn trust_revision(
    repo: &Repo,
    bot_ident: &str,
    revision_id: &str,
    in_run: bool,
) -> CoreResult<Revision> {
    refuse_in_run(in_run, "trusting a revision")?;
    let bot = bot(repo, bot_ident).await?;
    let rev = repo
        .get_memory_revision(revision_id)
        .await
        .map_err(|_| invalid("revision", format!("no revision `{revision_id}`")))?;
    if rev.kronbot_id != bot.id {
        return Err(invalid(
            "revision",
            "the revision does not belong to this Kronbot",
        ));
    }
    repo.trust_revision(revision_id).await?;
    repo.get_memory_revision(revision_id).await
}

/// `memory review --clear-host` / `memory_clear_host`: returns whether the
/// host is now known for the bot (read back).
pub async fn clear_host(
    repo: &Repo,
    bot_ident: &str,
    host: &str,
    in_run: bool,
) -> CoreResult<bool> {
    refuse_in_run(in_run, "clearing a host")?;
    let bot = bot(repo, bot_ident).await?;
    if host.trim().is_empty() {
        return Err(invalid("host", "a host is needed"));
    }
    repo.clear_host(&bot.id, host).await?;
    let known = repo.known_hosts(&bot.id).await?;
    let wanted = host.trim().trim_end_matches('.').to_ascii_lowercase();
    Ok(known.iter().any(|h| *h == wanted))
}
