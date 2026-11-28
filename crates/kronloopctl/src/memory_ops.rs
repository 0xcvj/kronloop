//! Owner-side memory operations shared by `kronloopctl memory` and the
//! desktop's memory commands. This one file is compiled into both crates
//! (`src-tauri` includes it with `#[path]`), so the CLI and the app run the
//! same steps and cannot drift. It uses `kronloop_core`, `kronloop_scheduler`,
//! `kronloop_run` (unit names), `uuid`, `chrono`, `serde_json`, `tracing`
//! and std: dependencies both crates have.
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

/// [`refuse_in_run`] with the real environment. Every job and Kronbot write
/// (add, update, enable, disable, run-now, delete; Kronbot create and delete)
/// calls it, plain jobs included, so all writes behave the same inside a run.
/// A consistency rule, not a security boundary: the run marker is an env var
/// the child controls.
pub fn refuse_here(what: &str) -> CoreResult<()> {
    refuse_in_run(kronloop_core::env_mode::in_run(), what)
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

/// `memory hosts` / `memory_seen_hosts`: the bot's first-seen hosts (not
/// cleared yet), by host name. Reads only.
pub async fn seen_hosts(
    repo: &Repo,
    bot_ident: &str,
) -> CoreResult<Vec<kronloop_core::memory::trust::SeenHost>> {
    let bot = bot(repo, bot_ident).await?;
    repo.memory_seen_hosts(&bot.id).await
}

/// `memory recover` / `memory_recover`: one more try to put back what a
/// run's commit could not (also after the retries stopped at three).
pub async fn recover(
    repo: &Repo,
    dirs: &Dirs,
    bot_ident: &str,
    in_run: bool,
) -> CoreResult<Vec<kronloop_core::memory::commit::PutBackRetry>> {
    refuse_in_run(in_run, "retrying a put-back")?;
    let bot = layout2_bot(repo, bot_ident).await?;
    let _lock = exclusive(dirs, &bot.id, "retry the put-back")?;
    repo.retry_put_back(dirs, &bot).await
}

/// One index entry as JSON (the core type has no serde); the CLI's `--json`
/// and the desktop return the same shape.
pub fn entity_json(e: &kronloop_core::memory::index::Entity) -> serde_json::Value {
    serde_json::json!({
        "id": e.id, "kind": e.kind, "path": e.path, "title": e.title, "summary": e.summary,
        "status": e.status, "importance": e.importance, "pinned": e.pinned, "rank": e.rank,
        "source_trust": e.source_trust, "chars": e.chars, "score": e.score,
        "last_used_at": e.last_used_at, "created_at": e.created_at, "author": e.author,
        "override": e.r#override, "conflict": e.conflict, "content_hash": e.content_hash,
    })
}

/// The context preview as JSON: blocks with size and cap, primed entries
/// with their reason, the total against the bot's budget, the rendered text.
pub fn context_json(ctx: &MemoryContext, budget_chars: usize) -> serde_json::Value {
    serde_json::json!({
        "blocks": ctx.blocks.iter().map(|b| serde_json::json!({
            "name": b.name, "cap": b.cap, "chars": b.text.chars().count(), "cut": b.cut, "text": b.text,
        })).collect::<Vec<_>>(),
        "primed": ctx.primed.iter().map(|p| serde_json::json!({
            "entity_id": p.entity_id, "reason": p.reason.as_str(), "chars": p.chars,
        })).collect::<Vec<_>>(),
        "total_chars": ctx.total_chars,
        "budget_chars": budget_chars,
        "cut_blocks": ctx.cut_blocks,
        "loaded_external": ctx.loaded_external,
        "rules": ctx.rules,
        "text": ctx.render(),
    })
}

/// What one entry links to and what links to it, as JSON.
pub fn related_json(r: &kronloop_core::memory::links::Related) -> serde_json::Value {
    use kronloop_core::memory::links::LinkDirection;
    serde_json::json!({
        "id": r.id,
        "items": r.items.iter().map(|i| serde_json::json!({
            "id": i.id,
            "direction": match i.direction {
                LinkDirection::Outgoing => "outgoing",
                LinkDirection::Backlink => "backlink",
            },
            "line": i.line, "title": i.title, "summary": i.summary, "status": i.status, "dangling": i.dangling,
        })).collect::<Vec<_>>(),
        "dangling": r.dangling, "truncated": r.truncated, "text": r.text,
    })
}

// ---- Sleep and the memory test (plan Task 22) ----

use kronloop_core::audit::{AuditContext, AuditEvent, AuditSink};
use kronloop_core::memory::sleep::revert::RevertReport;
use kronloop_core::memory::sleep::{Consolidation, SleepState};
use kronloop_core::memory::test::questions::{question_id, TestRunRow};
use kronloop_core::memory::test::{
    parse_question_file, render_question_file, ImportLine, Imported, Layer1Report, NewQuestion,
    Origin, Phase, Question,
};

/// Where an owner write is recorded: the audit sink and the surface's
/// context (`Cli { agent }` from kronloopctl, `UiEdit` from the desktop).
pub struct Audit<'a> {
    pub sink: &'a dyn AuditSink,
    pub ctx: &'a AuditContext,
}

impl Audit<'_> {
    /// One audit row for one owner write, refused or done. Never fails the
    /// write: a sink error is logged.
    pub fn record<T>(&self, action: &str, bot_id: Option<&str>, target: &str, r: &CoreResult<T>) {
        let mut detail = serde_json::json!({ "kronbot_id": bot_id, "target": target });
        if let AuditContext::Cli { agent } = self.ctx {
            detail["cli_agent"] = serde_json::Value::String(agent.clone());
        }
        let event = AuditEvent {
            ts: chrono::Utc::now(),
            action: action.into(),
            key_name: None,
            principal: "local".into(),
            context: self.ctx.clone(),
            detail: Some(detail),
            success: r.is_ok(),
            error: r.as_ref().err().map(|e| e.to_string()),
        };
        if let Err(e) = self.sink.record(event) {
            tracing::warn!(error = %e, "memory audit emit failed");
        }
    }
}

fn now_ms() -> i64 {
    kronloop_core::memory::sleep::now_ms()
}

/// A sleep row and its bot; an unknown id is a plain validation error.
pub async fn sleep_row(repo: &Repo, id: &str) -> CoreResult<(Kronbot, Consolidation)> {
    let row = repo
        .get_consolidation(id)
        .await?
        .ok_or_else(|| invalid("sleep", format!("no sleep with id `{id}`")))?;
    let bot = layout2_bot(repo, &row.bot_id).await?;
    Ok((bot, row))
}

/// `memory sleeps` / `memory_list_sleeps`: newest first.
pub async fn list_sleeps(
    repo: &Repo,
    bot_ident: &str,
    limit: i64,
) -> CoreResult<Vec<Consolidation>> {
    let bot = layout2_bot(repo, bot_ident).await?;
    repo.list_consolidations(&bot.id, limit).await
}

/// `memory sleep-show` / `memory_get_sleep`: the row and the revisions it
/// wrote (with their diffs), newest first.
pub async fn get_sleep(repo: &Repo, id: &str) -> CoreResult<(Consolidation, Vec<Revision>)> {
    let (bot, row) = sleep_row(repo, id).await?;
    let revisions = repo
        .list_memory_revisions(&bot.id, 1000)
        .await?
        .into_iter()
        .filter(|r| r.consolidation_id.as_deref() == Some(id))
        .collect();
    Ok((row, revisions))
}

/// One sleep row as JSON, with its revisions when given.
pub fn sleep_json(c: &Consolidation, revisions: Option<&[Revision]>) -> serde_json::Value {
    let mut v = serde_json::to_value(c).unwrap_or(serde_json::Value::Null);
    if let Some(revs) = revisions {
        v["revisions"] = serde_json::to_value(revs).unwrap_or(serde_json::Value::Null);
    }
    v
}

/// Refuses a manual sleep that could not start or would do nothing.
async fn sleepable(repo: &Repo, bot_ident: &str) -> CoreResult<Kronbot> {
    let bot = layout2_bot(repo, bot_ident).await?;
    if !bot.memory_enabled {
        return Err(invalid(
            "memory_enabled",
            format!("`{}` has memory off; nothing to consolidate", bot.slug),
        ));
    }
    if bot.quarantined_at.is_some() {
        return Err(invalid(
            "quarantined",
            format!(
                "`{}` is quarantined; its sleep is paused until you release it",
                bot.slug
            ),
        ));
    }
    if let Some(running) = repo
        .list_consolidations(&bot.id, 1)
        .await?
        .into_iter()
        .find(|c| c.state == SleepState::Running)
    {
        return Err(invalid(
            "sleep",
            format!(
                "a sleep is running for `{}` ({}); wait for it to end",
                bot.slug, running.id
            ),
        ));
    }
    Ok(bot)
}

/// `memory sleep` / `memory_sleep_now`: starts one sleep (trigger `manual`)
/// as its own scheduler unit, never in this process. Returns the unit name.
/// Refused (nothing started) while a sleep runs, for a quarantined bot, a
/// bot with memory off and a layout 1 bot.
#[allow(clippy::too_many_arguments)]
pub async fn sleep_now<R: kronloop_scheduler::CommandRunner>(
    repo: &Repo,
    bot_ident: &str,
    mechanical_only: bool,
    runner: &R,
    kind: kronloop_scheduler::DriverKind,
    runner_path: &Path,
    in_run: bool,
    audit: &Audit<'_>,
) -> CoreResult<String> {
    let result = async {
        refuse_in_run(in_run, "starting a sleep")?;
        let bot = sleepable(repo, bot_ident).await?;
        let unit = kronloop_run::due::sleep_unit(&bot, now_ms());
        let mut args = vec![
            "--consolidate",
            bot.id.as_str(),
            "--trigger",
            kronloop_run::due::trigger_arg(kronloop_core::memory::sleep::SleepTrigger::Manual),
        ];
        if mechanical_only {
            args.push("--mechanical-only");
        }
        kronloop_scheduler::start_detached(runner, kind, runner_path, &unit, &args)
            .map_err(|e| CoreError::Internal(format!("the sleep could not be started: {e:#}")))?;
        Ok((bot.id.clone(), unit))
    }
    .await;
    let bot_id = result.as_ref().ok().map(|(b, _)| b.clone());
    audit.record("memory_sleep_now", bot_id.as_deref(), bot_ident, &result);
    result.map(|(_, unit)| unit)
}

/// `memory sleep --dry-run`: the work part A would hand to the model now,
/// from the read-only work finder. Changes nothing and starts nothing.
pub async fn sleep_dry_run(
    repo: &Repo,
    dirs: &Dirs,
    bot_ident: &str,
) -> CoreResult<serde_json::Value> {
    let bot = layout2_bot(repo, bot_ident).await?;
    let w = repo.find_model_work(dirs, &bot, now_ms()).await?;
    Ok(serde_json::json!({
        "needs_model": w.needs_model(),
        "pending_notes": w.pending_notes.iter().map(|n| serde_json::json!({
            "id": n.id, "text": n.text,
        })).collect::<Vec<_>>(),
        "candidates": w.candidates.iter().map(|c| serde_json::json!({
            "id": c.id, "text": c.text, "similar": c.similar.len(),
        })).collect::<Vec<_>>(),
        "duplicate_skills": w.duplicate_skills,
        "over_limit": w.over_limit,
        "overrides": w.overrides,
        "review_skills": w.review_skills,
        "digests_to_polish": w.digests_to_polish,
    }))
}

/// `memory sleep-revert` / `memory_sleep_revert`: a `completed` sleep goes
/// back (row `reverted`); later-changed files are listed as conflicts.
pub async fn sleep_revert(
    repo: &Repo,
    dirs: &Dirs,
    id: &str,
    in_run: bool,
    audit: &Audit<'_>,
) -> CoreResult<RevertReport> {
    let mut bot_id = None;
    let result = async {
        refuse_in_run(in_run, "reverting a sleep")?;
        let (bot, _) = sleep_row(repo, id).await?;
        bot_id = Some(bot.id.clone());
        let _lock = exclusive(dirs, &bot.id, "revert the sleep")?;
        repo.revert_consolidation(dirs, &bot, id, RevisionSource::Revert)
            .await
    }
    .await;
    audit.record("memory_sleep_revert", bot_id.as_deref(), id, &result);
    result
}

/// `memory sleep-apply` / `memory_sleep_apply`: the compare-and-swap of a
/// held sleep. A stale one becomes `superseded` and is a refusal here.
pub async fn sleep_apply(
    repo: &Repo,
    dirs: &Dirs,
    id: &str,
    in_run: bool,
    audit: &Audit<'_>,
) -> CoreResult<SleepState> {
    let mut bot_id = None;
    let result = async {
        refuse_in_run(in_run, "applying a held sleep")?;
        let (bot, _) = sleep_row(repo, id).await?;
        bot_id = Some(bot.id.clone());
        let _lock = exclusive(dirs, &bot.id, "apply the sleep")?;
        match repo.apply_held(dirs, &bot, id).await? {
            SleepState::Superseded => Err(invalid(
                "superseded",
                format!(
                    "sleep {id} is superseded: a file changed since it was held; nothing was applied and the next sleep redoes the work"
                ),
            )),
            state => Ok(state),
        }
    }
    .await;
    audit.record("memory_sleep_apply", bot_id.as_deref(), id, &result);
    result
}

/// `memory sleep-discard` / `memory_sleep_discard`: a held sleep ends
/// `discarded`; nothing goes live.
pub async fn sleep_discard(
    repo: &Repo,
    dirs: &Dirs,
    id: &str,
    in_run: bool,
    audit: &Audit<'_>,
) -> CoreResult<SleepState> {
    let mut bot_id = None;
    let result = async {
        refuse_in_run(in_run, "discarding a held sleep")?;
        let (bot, row) = sleep_row(repo, id).await?;
        bot_id = Some(bot.id.clone());
        if row.state != SleepState::Held {
            return Err(invalid(
                "sleep",
                format!(
                    "sleep {id} is {:?}, not held; only a held sleep is discarded",
                    row.state
                ),
            ));
        }
        let _lock = exclusive(dirs, &bot.id, "discard the sleep")?;
        repo.discard_held(id).await?;
        repo.consolidation_state(id)
            .await?
            .ok_or_else(|| invalid("sleep", "the sleep row is gone"))
    }
    .await;
    audit.record("memory_sleep_discard", bot_id.as_deref(), id, &result);
    result
}

/// `HH:MM` (24 h) → the daily cron `M H * * *`.
pub fn sleep_time_cron(hhmm: &str) -> CoreResult<String> {
    let bad = || {
        invalid(
            "time",
            format!("`{hhmm}` is not a time; use HH:MM, 24 hours (e.g. 22:30)"),
        )
    };
    let (h, m) = hhmm.trim().split_once(':').ok_or_else(bad)?;
    let digits =
        |s: &str, n: usize| !s.is_empty() && s.len() <= n && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(h, 2) || m.len() != 2 || !digits(m, 2) {
        return Err(bad());
    }
    let (h, m): (u32, u32) = (h.parse().map_err(|_| bad())?, m.parse().map_err(|_| bad())?);
    if h > 23 || m > 59 {
        return Err(bad());
    }
    Ok(format!("{m} {h} * * *"))
}

/// A daily cron `M H * * *` as `HH:MM`; anything else as it is.
pub fn cron_time(cron: &str) -> String {
    let f: Vec<&str> = cron.split_whitespace().collect();
    match f.as_slice() {
        [m, h, "*", "*", "*"] => match (h.parse::<u32>(), m.parse::<u32>()) {
            (Ok(h), Ok(m)) => format!("{h:02}:{m:02}"),
            _ => cron.to_string(),
        },
        _ => cron.to_string(),
    }
}

/// `memory sleep-time` / `memory_set_sleep_time`: the new time goes into
/// `consolidation_cron` and the sleep job, and the job is installed again.
/// An installer failure puts the old time back (row and unit) and says so.
#[allow(clippy::too_many_arguments)]
pub async fn set_sleep_time(
    repo: &Repo,
    bot_ident: &str,
    hhmm: &str,
    installer: &dyn kronloop_core::job_install::JobInstaller,
    runner_path: &Path,
    in_run: bool,
    audit: &Audit<'_>,
) -> CoreResult<serde_json::Value> {
    let mut bot_id = None;
    let result = async {
        refuse_in_run(in_run, "changing the sleep time")?;
        let bot = layout2_bot(repo, bot_ident).await?;
        bot_id = Some(bot.id.clone());
        let cron = sleep_time_cron(hhmm)?;
        let old = repo.sleep_settings(&bot.id).await?.consolidation_cron;
        repo.set_consolidation_cron(&bot.id, &cron).await?;
        let name = kronloop_core::memory::upgrade::sleep_job_name(&bot);
        let job = repo.get_job_by_name(&name).await?;
        let mut installed = false;
        if let Some(job) = job.filter(|j| j.enabled) {
            if let Err(e) = installer.install(&job, runner_path) {
                repo.set_consolidation_cron(&bot.id, &old).await?;
                if let Ok(back) = repo.get_job(&job.id).await {
                    let _ = installer.install(&back, runner_path);
                }
                return Err(CoreError::Internal(format!(
                    "the scheduler could not install the new sleep time: {e}; the sleep time stays {}",
                    cron_time(&old)
                )));
            }
            installed = true;
        }
        let now = repo.sleep_settings(&bot.id).await?.consolidation_cron;
        Ok(serde_json::json!({
            "cron": now, "time": cron_time(&now), "job": name, "installed": installed,
        }))
    }
    .await;
    audit.record("memory_set_sleep_time", bot_id.as_deref(), hhmm, &result);
    result
}

/// `memory sleep-install` / `memory_sleep_install`: gives a layout 2 bot
/// the sleep job (and the host the due-check job) when missing, at the
/// bot's stored sleep time. Both there: nothing changes, `already_installed`.
/// A failed install leaves nothing installed and says why.
pub async fn install_sleep_schedule(
    repo: &Repo,
    dirs: &kronloop_core::paths::Dirs,
    bot_ident: &str,
    installer: &dyn kronloop_core::job_install::JobInstaller,
    runner_path: &Path,
    in_run: bool,
    audit: &Audit<'_>,
) -> CoreResult<serde_json::Value> {
    let mut bot_id = None;
    let result = async {
        refuse_in_run(in_run, "installing the sleep schedule")?;
        let bot = layout2_bot(repo, bot_ident).await?;
        bot_id = Some(bot.id.clone());
        let r = repo
            .install_sleep_schedule(dirs, &bot, installer, runner_path)
            .await?;
        Ok(serde_json::json!({
            "installed": r.installed, "already_installed": r.already_installed,
            "job": r.sleep_job, "cron": r.cron, "time": cron_time(&r.cron),
        }))
    }
    .await;
    audit.record(
        "memory_sleep_install",
        bot_id.as_deref(),
        bot_ident,
        &result,
    );
    result
}

/// `memory test list` / `memory_test_list`: `status` `None` = every status.
pub async fn test_list(
    repo: &Repo,
    bot_ident: &str,
    status: Option<&str>,
    in_run: bool,
) -> CoreResult<Vec<Question>> {
    // A bot must never read the answers it is graded on.
    refuse_in_run(in_run, "reading the memory test")?;
    let bot = layout2_bot(repo, bot_ident).await?;
    if let Some(s) = status {
        if !["active", "stale", "needs_confirm", "retired"].contains(&s) {
            return Err(invalid("status", format!("unknown question status `{s}`")));
        }
    }
    repo.list_test_questions(&bot.id, status).await
}

/// `memory test history` / `memory_test_history`: newest first.
pub async fn test_history(
    repo: &Repo,
    bot_ident: &str,
    limit: i64,
    in_run: bool,
) -> CoreResult<Vec<TestRunRow>> {
    refuse_in_run(in_run, "reading the memory test")?;
    let bot = layout2_bot(repo, bot_ident).await?;
    repo.list_test_runs(&bot.id, limit).await
}

/// `memory_test_failing`: the questions that failed in the newest test run
/// with results (no answers). Refused inside a run like every test read.
/// Desktop only: the `kronloopctl` binary has no command for it yet.
#[allow(dead_code)]
pub async fn test_failing(
    repo: &Repo,
    bot_ident: &str,
    in_run: bool,
) -> CoreResult<Vec<kronloop_core::memory::test::questions::FailingQuestion>> {
    refuse_in_run(in_run, "reading the memory test")?;
    let bot = layout2_bot(repo, bot_ident).await?;
    repo.latest_failing_questions(&bot.id).await
}

/// `memory test run --layer 1`: layer 1 now (Rust only, no model); one
/// `memory_test_runs` row (phase `after`, no sleep).
pub async fn test_run_layer1(
    repo: &Repo,
    dirs: &Dirs,
    bot_ident: &str,
    in_run: bool,
    audit: &Audit<'_>,
) -> CoreResult<Layer1Report> {
    let mut bot_id = None;
    let result = async {
        refuse_in_run(in_run, "running the memory test")?;
        let bot = layout2_bot(repo, bot_ident).await?;
        bot_id = Some(bot.id.clone());
        repo.layer1(dirs, &bot, Phase::After, None).await
    }
    .await;
    audit.record("memory_test_run", bot_id.as_deref(), "layer1", &result);
    result
}

/// `memory test import` / `memory_test_import`: one line per block. The
/// dry run checks everything and writes nothing. Refused inside a run.
pub async fn test_import(
    repo: &Repo,
    dirs: &Dirs,
    bot_ident: &str,
    path: &Path,
    dry_run: bool,
    in_run: bool,
    audit: &Audit<'_>,
) -> CoreResult<Vec<ImportLine>> {
    let mut bot_id = None;
    let result = async {
        // A dry run too: its report tells which answers check out.
        refuse_in_run(in_run, "importing test questions")?;
        let bot = layout2_bot(repo, bot_ident).await?;
        bot_id = Some(bot.id.clone());
        repo.import_questions(dirs, &bot, path, dry_run).await
    }
    .await;
    if !dry_run {
        let target = path.to_string_lossy();
        audit.record("memory_test_import", bot_id.as_deref(), &target, &result);
    }
    result
}

/// The import report as JSON: `result` is `new`, `already_there`,
/// `skipped` or `rejected` (with `reason`).
pub fn import_json(lines: &[ImportLine]) -> serde_json::Value {
    serde_json::Value::Array(
        lines
            .iter()
            .map(|l| {
                let (result, reason) = match &l.result {
                    Ok(Imported::New) => ("new", None),
                    Ok(Imported::AlreadyThere) => ("already_there", None),
                    Ok(Imported::Skipped) => ("skipped", None),
                    Err(why) => ("rejected", Some(why.clone())),
                };
                serde_json::json!({ "block": l.block, "line": l.line, "result": result, "reason": reason })
            })
            .collect(),
    )
}

/// `memory test export` / `memory_test_export`: the active owner questions
/// in the import format, to `out` or to
/// `<owner dir>/test-drafts/<slug>-export-<date>.md`. Returns the path and
/// the number of questions written.
pub async fn test_export(
    repo: &Repo,
    dirs: &Dirs,
    bot_ident: &str,
    out: Option<&Path>,
    in_run: bool,
    audit: &Audit<'_>,
) -> CoreResult<(std::path::PathBuf, usize)> {
    let mut bot_id = None;
    let result = async {
        refuse_in_run(in_run, "exporting the memory test")?;
        let bot = layout2_bot(repo, bot_ident).await?;
        bot_id = Some(bot.id.clone());
        let qs: Vec<Question> = repo
            .list_test_questions(&bot.id, Some("active"))
            .await?
            .into_iter()
            .filter(|q| q.origin == Origin::Owner)
            .collect();
        let text = render_question_file(&bot.slug, &qs);
        let path = match out {
            Some(p) => p.to_path_buf(),
            None => {
                let dir = dirs.owner_dir().join("test-drafts");
                std::fs::create_dir_all(&dir)?;
                let day = local_today();
                free_name(&dir, &format!("{}-export-{day}", bot.slug))
            }
        };
        std::fs::write(&path, text)
            .map_err(|e| invalid("path", format!("cannot write {}: {e}", path.display())))?;
        Ok((path, qs.len()))
    }
    .await;
    audit.record("memory_test_export", bot_id.as_deref(), bot_ident, &result);
    result
}

/// Today's local date of the device, `YYYY-MM-DD`, for file names.
pub fn local_today() -> String {
    kronloop_core::memory::localtime::date_of(&chrono::Utc::now())
        .format("%Y-%m-%d")
        .to_string()
}

/// `<dir>/<stem>.md`, or `<stem>-2.md`, … when taken.
pub fn free_name(dir: &Path, stem: &str) -> std::path::PathBuf {
    let mut p = dir.join(format!("{stem}.md"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{stem}-{n}.md"));
        n += 1;
    }
    p
}

/// One owner question as the owner writes it (CLI flags, desktop form),
/// in the fields of the import format (spec §7.7).
#[derive(Debug, Clone)]
pub struct QuestionInput {
    pub category: String,
    /// `en` or `nl`.
    pub lang: String,
    pub question: String,
    pub answer: String,
    pub must_contain: Option<String>,
    pub sources: Vec<String>,
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `memory test add | edit` / `memory_test_save_question`: the owner's
/// question, checked by the import's own strict parser and evidence check,
/// stored with origin `owner`. With `replace`, the old question is retired
/// after the new one is stored (the id follows the wording, so an edit
/// must change the wording).
#[allow(clippy::too_many_arguments)]
pub async fn test_save_question(
    repo: &Repo,
    dirs: &Dirs,
    bot_ident: &str,
    replace: Option<&str>,
    input: &QuestionInput,
    in_run: bool,
    audit: &Audit<'_>,
) -> CoreResult<Question> {
    let mut bot_id = None;
    let result = async {
        refuse_in_run(in_run, "saving a test question")?;
        let bot = layout2_bot(repo, bot_ident).await?;
        bot_id = Some(bot.id.clone());
        let block = format!(
            "## Q1\ncategory: {}\nlang: {}\nquestion: {}\nanswer: {}\nmust_contain: {}\nsources: {}\n",
            one_line(&input.category),
            one_line(&input.lang),
            one_line(&input.question),
            one_line(&input.answer),
            one_line(input.must_contain.as_deref().unwrap_or("")),
            input.sources.iter().map(|s| one_line(s)).collect::<Vec<_>>().join(", "),
        );
        let draft = match parse_question_file(&block).into_iter().next() {
            Some(Ok(d)) => d,
            Some(Err((_, why))) => return Err(invalid("question", why)),
            None => return Err(invalid("question", "empty question")),
        };
        let old = match replace {
            Some(id) => {
                let q = repo
                    .list_test_questions(&bot.id, None)
                    .await?
                    .into_iter()
                    .find(|q| q.id == id)
                    .ok_or_else(|| invalid("question", format!("no question `{id}` for this bot")))?;
                if q.status == "retired" {
                    return Err(invalid("question", format!("question `{id}` is retired")));
                }
                let scope = kronloop_core::memory::index::scope_of(&bot.id);
                if question_id(&scope, Origin::Owner, &draft.question) == q.id {
                    return Err(invalid(
                        "question",
                        "an edit must change the question's wording; to change only the answer, retire it and add it again",
                    ));
                }
                Some(q)
            }
            None => None,
        };
        let terms = draft.key_terms();
        let evidence = match repo.check_evidence(dirs, &bot, &draft.sources, &terms).await? {
            Ok(ev) => ev,
            Err(why) => return Err(invalid("evidence", why)),
        };
        let tags = if draft.lang == "nl" {
            vec!["cross_language".to_string()]
        } else {
            vec![]
        };
        let id = repo
            .store_question(
                &bot.id,
                NewQuestion {
                    category: draft.category,
                    tags,
                    lang: draft.lang.clone(),
                    text: draft.question.clone(),
                    answer: draft.answer.clone(),
                    key_terms: terms,
                    evidence,
                    origin: Origin::Owner,
                    seeded_kind: None,
                    paraphrase_of: None,
                },
                now_ms(),
            )
            .await?
            .ok_or_else(|| invalid("question", "the same question is already there"))?;
        if let Some(old) = old {
            repo.set_question_status(&old.id, "retired").await?;
        }
        repo.get_test_question(&id)
            .await?
            .ok_or_else(|| invalid("question", "the question was not stored"))
    }
    .await;
    audit.record(
        if replace.is_some() {
            "memory_test_edit_question"
        } else {
            "memory_test_add_question"
        },
        bot_id.as_deref(),
        replace.unwrap_or(&input.question),
        &result,
    );
    result
}

/// `memory test retire` / `memory_test_retire_question`.
pub async fn test_retire_question(
    repo: &Repo,
    bot_ident: &str,
    id: &str,
    in_run: bool,
    audit: &Audit<'_>,
) -> CoreResult<Question> {
    let mut bot_id = None;
    let result = async {
        refuse_in_run(in_run, "retiring a test question")?;
        let bot = layout2_bot(repo, bot_ident).await?;
        bot_id = Some(bot.id.clone());
        let q = repo
            .list_test_questions(&bot.id, None)
            .await?
            .into_iter()
            .find(|q| q.id == id)
            .ok_or_else(|| invalid("question", format!("no question `{id}` for this bot")))?;
        if q.status == "retired" {
            return Err(invalid(
                "question",
                format!("question `{id}` is already retired"),
            ));
        }
        repo.set_question_status(id, "retired").await?;
        repo.get_test_question(id)
            .await?
            .ok_or_else(|| invalid("question", "the question is gone"))
    }
    .await;
    audit.record(
        "memory_test_retire_question",
        bot_id.as_deref(),
        id,
        &result,
    );
    result
}

// ---- notifier (owner alerts) ----

/// The owner alert channel: `none` (default) or `desktop`.
pub async fn notifier_setting(repo: &Repo) -> CoreResult<String> {
    use kronloop_core::memory::notifier::{NOTIFIER_DEFAULT, NOTIFIER_KEY};
    Ok(repo
        .settings_get(NOTIFIER_KEY)
        .await?
        .unwrap_or_else(|| NOTIFIER_DEFAULT.into()))
}

/// Sets the alert channel; an unknown value is refused, and so is a change
/// from inside a run. Returns the stored value.
pub async fn set_notifier(repo: &Repo, value: &str, in_run: bool) -> CoreResult<String> {
    use kronloop_core::memory::notifier::{validate_notifier_setting, NOTIFIER_KEY};
    refuse_in_run(in_run, "changing the alert channel")?;
    validate_notifier_setting(value)?;
    repo.settings_set(NOTIFIER_KEY, value).await?;
    notifier_setting(repo).await
}

/// Sends one test alert through the configured channel. Refused while the
/// channel is `none`; a delivery failure comes back as the error.
pub async fn notify_test(repo: &Repo) -> CoreResult<String> {
    use kronloop_core::memory::notifier::notifier_from_settings;
    notify_test_via(repo, |channel| notifier_from_settings(Some(channel))).await
}

/// [`notify_test`] with the channel built by `make` (tests pass a desktop
/// notifier that looks its tool up in a temp dir).
pub async fn notify_test_via(
    repo: &Repo,
    make: impl Fn(&str) -> Box<dyn kronloop_core::memory::notifier::Notifier>,
) -> CoreResult<String> {
    use kronloop_core::memory::notifier::{NotifyEvent, NotifyKind};
    let channel = notifier_setting(repo).await?;
    if channel == "none" {
        return Err(invalid(
            "notifier",
            "alerts are off: choose the desktop channel first",
        ));
    }
    let event = NotifyEvent {
        kind: NotifyKind::Alert,
        bot_id: None,
        bot_name: None,
        text: "This is a test alert from Kronloop.".into(),
        dedupe_id: format!("notify-test-{}", chrono::Utc::now().timestamp_millis()),
    };
    make(&channel).notify(&event)?;
    Ok(channel)
}

// ---- the memory test with the model, started by the owner ----

/// A bot whose runtime this build doesn't run gets no model run (Gemini,
/// Codex without the feature, LM Studio): a validation error with the
/// user's line (`field: "runtime"`, exit 64 in the CLI).
pub fn refuse_unsupported_runtime(bot: &kronloop_core::kronbot::Kronbot) -> CoreResult<()> {
    let spec = bot
        .default_runtime
        .clone()
        .unwrap_or_else(kronloop_core::runtime::RuntimeSpec::claude);
    kronloop_core::runtime::runtime_support(&spec).map_err(|u| invalid("runtime", u.message))
}

/// `memory test run --layer 2` / `memory_test_run` with the model: starts
/// layer 1 and then layer 2 as its own scheduler unit (`kronloop-run
/// --memory-test`), never in this process, and returns the unit name at
/// once. The answer and the judge count against the bot's upkeep budget
/// (1–2 of its daily calls). Refused (nothing started) inside a run, for a
/// layout 1 bot, a bot with memory off or quarantined, while a sleep runs,
/// with no active question to ask, and when the budget is used up.
#[allow(clippy::too_many_arguments)]
pub async fn test_run_layer2<R: kronloop_scheduler::CommandRunner>(
    repo: &Repo,
    bot_ident: &str,
    runner: &R,
    kind: kronloop_scheduler::DriverKind,
    runner_path: &Path,
    in_run: bool,
    audit: &Audit<'_>,
) -> CoreResult<String> {
    let mut bot_id = None;
    let result = async {
        refuse_in_run(in_run, "running the memory test")?;
        let bot = layout2_bot(repo, bot_ident).await?;
        bot_id = Some(bot.id.clone());
        if !bot.memory_enabled {
            return Err(invalid(
                "memory_enabled",
                format!("`{}` has memory off; there is nothing to test", bot.slug),
            ));
        }
        if bot.quarantined_at.is_some() {
            return Err(invalid(
                "quarantined",
                format!(
                    "`{}` is quarantined; its test waits until you release it",
                    bot.slug
                ),
            ));
        }
        refuse_unsupported_runtime(&bot)?;
        if repo
            .list_consolidations(&bot.id, 1)
            .await?
            .iter()
            .any(|c| c.state == SleepState::Running)
        {
            return Err(invalid(
                "sleep",
                format!(
                    "a sleep is running for `{}`; test again when it ends",
                    bot.slug
                ),
            ));
        }
        if repo.sample_layer2(&bot).await?.is_empty() {
            return Err(invalid(
                "questions",
                format!(
                    "`{}` has no active test question to ask; add one first",
                    bot.slug
                ),
            ));
        }
        if repo.upkeep_left(&bot, now_ms()).await? < 1 {
            return Err(invalid(
                "budget",
                format!(
                    "today's upkeep runs for `{}` are used up (the limit counts the last 24 hours); try again later",
                    bot.slug
                ),
            ));
        }
        let unit = kronloop_run::due::test_unit(&bot, now_ms());
        kronloop_scheduler::start_detached(
            runner,
            kind,
            runner_path,
            &unit,
            &["--memory-test", bot.id.as_str()],
        )
        .map_err(|e| CoreError::Internal(format!("the test could not be started: {e:#}")))?;
        Ok(unit)
    }
    .await;
    audit.record("memory_test_run", bot_id.as_deref(), "layer2", &result);
    result
}
