//! Layout 2 memory for the desktop: one command per core method, the same
//! steps as `kronloopctl memory` (both use `memory_ops`). Writes never wait
//! for the bot lock: while a run holds it they return that error at once.
//! Every write is refused inside a run.
//!
//! Each command is a thin wrapper over a plain `async fn` taking the repo,
//! the folders and `in_run`, so the in-module tests drive the same code.

use super::jobs::ApiError;
use super::memory_ops;
use crate::state::{AppState, SchedulerInstaller};
use kronloop_core::db::Repo;
use kronloop_core::job_install::JobInstaller;
use kronloop_core::kronbot::memory::Revision;
use kronloop_core::kronbot::Kronbot;
use kronloop_core::memory::health::{BotMemoryHealth, Collision};
use kronloop_core::memory::notes::{NewNote, Note, NoteKind, NoteOrigin, NoteState};
use kronloop_core::memory::owner::OwnerProfileRevision;
use kronloop_core::memory::proposals::{Proposal, ProposalState};
use kronloop_core::memory::trust::TrustPolicy;
use kronloop_core::memory::{limits, Author, Rank, Trust};
use kronloop_core::paths::Dirs;
use kronloop_core::{CoreError, CoreResult};
use serde_json::{json, Value};
use std::path::Path;

type Res<T> = Result<T, ApiError>;

fn in_run() -> bool {
    kronloop_core::env_mode::in_run()
}

fn ms_rfc3339(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .unwrap_or_else(|| ms.to_string())
}

// ---- reads ----

pub(crate) async fn context_preview(
    repo: &Repo,
    dirs: &Dirs,
    bot: &str,
    job: Option<&str>,
) -> CoreResult<Value> {
    let (bot, ctx) = memory_ops::context_preview(repo, dirs, bot, job).await?;
    let budget = repo.memory_settings(&bot.id).await?.budget_chars;
    Ok(memory_ops::context_json(&ctx, budget))
}

pub(crate) async fn list_entities(repo: &Repo, bot: &str) -> CoreResult<Vec<Value>> {
    let bot = memory_ops::layout2_bot(repo, bot).await?;
    let list = repo.list_entities(&bot.id, None, false).await?;
    Ok(list.iter().map(memory_ops::entity_json).collect())
}

pub(crate) async fn get_entity(
    repo: &Repo,
    dirs: &Dirs,
    bot: &str,
    target: &str,
) -> CoreResult<Value> {
    let bot = memory_ops::layout2_bot(repo, bot).await?;
    let rel = memory_ops::resolve_rel(repo, &bot, target).await?;
    let text = std::fs::read_to_string(dirs.kronbot_memory_dir(&bot.id).join(&rel))?;
    let entity = repo
        .list_entities(&bot.id, None, true)
        .await?
        .into_iter()
        .find(|e| e.path == rel);
    Ok(json!({
        "path": rel, "text": text, "entity": entity.as_ref().map(memory_ops::entity_json),
    }))
}

pub(crate) async fn related(repo: &Repo, bot: &str, id: &str) -> CoreResult<Value> {
    let bot = memory_ops::layout2_bot(repo, bot).await?;
    if repo.get_entity(&bot.id, id).await?.is_none() {
        return Err(memory_ops::invalid("id", format!("no memory entry `{id}`")));
    }
    Ok(memory_ops::related_json(&repo.related(&bot.id, id).await?))
}

pub(crate) async fn list_revisions(
    repo: &Repo,
    bot: &str,
    overrides: bool,
) -> CoreResult<Vec<Revision>> {
    let bot = memory_ops::bot(repo, bot).await?;
    Ok(repo
        .list_memory_revisions(&bot.id, 1000)
        .await?
        .into_iter()
        .filter(|r| !overrides || r.r#override)
        .collect())
}

pub(crate) async fn list_notes(
    repo: &Repo,
    bot: &str,
    state: Option<&str>,
) -> CoreResult<Vec<Note>> {
    let bot = memory_ops::bot(repo, bot).await?;
    let state = match state {
        None => None,
        Some(s) => Some(
            NoteState::parse(s)
                .ok_or_else(|| memory_ops::invalid("state", format!("unknown note state `{s}`")))?,
        ),
    };
    repo.list_notes(&bot.id, state).await
}

pub(crate) async fn review_list(repo: &Repo, bot: &str) -> CoreResult<Value> {
    let bot = memory_ops::bot(repo, bot).await?;
    let (revisions, proposals) = memory_ops::review_list(repo, &bot).await?;
    Ok(json!({ "revisions": revisions, "proposals": proposals }))
}

pub(crate) async fn list_proposals(repo: &Repo, bot: Option<&str>) -> CoreResult<Vec<Proposal>> {
    let bot_id = match bot {
        Some(b) => Some(memory_ops::bot(repo, b).await?.id),
        None => None,
    };
    repo.list_proposals(bot_id.as_deref(), Some(ProposalState::Proposed))
        .await
}

pub(crate) async fn owner_profile(repo: &Repo) -> CoreResult<Value> {
    let approved = repo.list_owner_profile_revisions(1).await?.pop();
    let text = approved
        .as_ref()
        .map(|r| r.after_text.clone())
        .unwrap_or_default();
    Ok(json!({
        "chars": text.chars().count(), "text": text,
        "limit": limits::OWNER_PROFILE_CHARS, "revision": approved,
    }))
}

pub(crate) async fn health(
    repo: &Repo,
    dirs: &Dirs,
    bot: Option<&str>,
) -> CoreResult<Vec<BotMemoryHealth>> {
    let bot_id = match bot {
        Some(b) => Some(memory_ops::bot(repo, b).await?.id),
        None => None,
    };
    repo.memory_health(
        dirs,
        bot_id.as_deref(),
        chrono::Utc::now().timestamp_millis(),
    )
    .await
}

pub(crate) async fn job_collisions(repo: &Repo, job: &str) -> CoreResult<Vec<Collision>> {
    let job = memory_ops::job(repo, job).await?;
    repo.job_collisions(&job.id, chrono::Utc::now().timestamp_millis())
        .await
}

// ---- writes (each refused inside a run; the lock is never waited for) ----

pub(crate) async fn save_entity(
    repo: &Repo,
    dirs: &Dirs,
    bot: &str,
    target: &str,
    text: &str,
    in_run: bool,
) -> CoreResult<Value> {
    let saved = memory_ops::save_entity(repo, dirs, bot, target, text, in_run).await?;
    Ok(json!({
        "path": saved.path, "text": saved.text, "revision": saved.revision,
        "flags": saved.report.flags, "held": saved.report.held,
    }))
}

pub(crate) async fn add_note(repo: &Repo, bot: &str, text: &str, in_run: bool) -> CoreResult<Note> {
    memory_ops::refuse_in_run(in_run, "adding an owner note")?;
    let bot = memory_ops::bot(repo, bot).await?;
    let note = repo
        .add_note(NewNote {
            bot_id: &bot.id,
            kind: NoteKind::Fact,
            text: text.trim_end_matches('\n'),
            about: None,
            author: Author::Owner,
            rank: Rank::Owner,
            trust: Trust::Owner,
            origin: NoteOrigin::Owner,
            run_id: None,
        })
        .await?;
    repo.list_notes(&bot.id, None)
        .await?
        .into_iter()
        .find(|n| n.id == note.id)
        .ok_or_else(|| memory_ops::invalid("note", "the note was not stored"))
}

/// A stale proposal is an error here (field `superseded`, nothing written),
/// never a success: the same as the CLI and a stale held sleep.
pub(crate) async fn approve_proposal(
    repo: &Repo,
    dirs: &Dirs,
    id: &str,
    in_run: bool,
) -> CoreResult<Proposal> {
    memory_ops::refuse_in_run(in_run, "approving a proposal")?;
    let after = repo.approve_proposal(dirs, id, "gui").await?;
    if after.state == ProposalState::Superseded {
        return Err(memory_ops::invalid(
            "superseded",
            format!(
                "proposal {id} is superseded: a file changed since it was held; nothing was written"
            ),
        ));
    }
    Ok(after)
}

pub(crate) async fn reject_proposal(repo: &Repo, id: &str, in_run: bool) -> CoreResult<Proposal> {
    memory_ops::refuse_in_run(in_run, "rejecting a proposal")?;
    repo.reject_proposal(id, "gui").await
}

pub(crate) async fn save_owner_profile(
    repo: &Repo,
    dirs: &Dirs,
    text: &str,
    in_run: bool,
) -> CoreResult<OwnerProfileRevision> {
    memory_ops::refuse_in_run(in_run, "saving the owner profile")?;
    let saved = repo.save_owner_profile(dirs, text, "gui").await?;
    repo.list_owner_profile_revisions(1)
        .await?
        .pop()
        .filter(|r| r.id == saved.id)
        .ok_or_else(|| memory_ops::invalid("owner_profile", "the owner profile was not stored"))
}

/// Installs the bot's sleep job (and the first due-check) through
/// `installer` before the switch; a failed install leaves the bot as it was.
pub(crate) async fn upgrade(
    repo: &Repo,
    dirs: &Dirs,
    bot: &str,
    installer: &dyn JobInstaller,
    runner_path: &Path,
    in_run: bool,
) -> CoreResult<Value> {
    memory_ops::refuse_in_run(in_run, "upgrading memory")?;
    let bot = memory_ops::bot(repo, bot).await?;
    let report = repo
        .upgrade_to_layout2_scheduled(dirs, &bot, installer, runner_path)
        .await?;
    let after = repo.get_kronbot(&bot.id).await?;
    Ok(json!({ "memory_layout": after.memory_layout, "report": report }))
}

/// Uninstalls the bot's sleep job (and the last due-check) after the switch.
pub(crate) async fn downgrade(
    repo: &Repo,
    dirs: &Dirs,
    bot: &str,
    installer: &dyn JobInstaller,
    in_run: bool,
) -> CoreResult<Value> {
    memory_ops::refuse_in_run(in_run, "downgrading memory")?;
    let bot = memory_ops::bot(repo, bot).await?;
    repo.downgrade_to_layout1_scheduled(dirs, &bot, installer)
        .await?;
    let after = repo.get_kronbot(&bot.id).await?;
    Ok(json!({ "memory_layout": after.memory_layout }))
}

/// "Edits by this bot": `standard` or `strict` (A11). A change writes one
/// `kronbot_update` row naming `memory_trust_policy`, like `kronloopctl
/// kronbot update --trust-policy`.
pub(crate) async fn set_trust_policy(
    repo: &Repo,
    bot: &str,
    policy: &str,
    in_run: bool,
    sink: &dyn kronloop_core::audit::AuditSink,
    ctx: &kronloop_core::audit::AuditContext,
) -> CoreResult<Value> {
    memory_ops::refuse_in_run(in_run, "changing the trust policy")?;
    let policy = TrustPolicy::parse(policy).ok_or_else(|| CoreError::Validation {
        field: "trust_policy".into(),
        message: format!("must be standard or strict; got {policy:?}"),
    })?;
    let bot = repo.get_kronbot(bot).await?;
    let before = repo.memory_settings(&bot.id).await?.trust_policy;
    repo.set_trust_policy(&bot.id, policy).await?;
    if policy != before {
        kronloop_core::audit::kronbot_events::emit_kronbot_fields(
            sink,
            &bot.id,
            &["memory_trust_policy"],
            ctx,
        );
    }
    Ok(json!({ "trust_policy": policy.as_str() }))
}

pub(crate) async fn dismiss_legacy(repo: &Repo, bot: &str, in_run: bool) -> CoreResult<Value> {
    memory_ops::refuse_in_run(in_run, "dismissing the legacy block")?;
    let bot = memory_ops::layout2_bot(repo, bot).await?;
    repo.dismiss_legacy_block(&bot.id).await?;
    let on = repo.memory_settings(&bot.id).await?.legacy_block;
    Ok(json!({ "legacy_block": on }))
}

pub(crate) async fn quarantine(
    repo: &Repo,
    dirs: &Dirs,
    bot: &str,
    reason: Option<&str>,
    stop_jobs: bool,
    installer: &dyn JobInstaller,
    in_run: bool,
) -> CoreResult<Kronbot> {
    memory_ops::refuse_in_run(in_run, "quarantining a bot")?;
    let bot = memory_ops::bot(repo, bot).await?;
    let reason = reason
        .filter(|r| !r.trim().is_empty())
        .unwrap_or("quarantined by the owner");
    repo.quarantine(dirs, &bot.id, reason, stop_jobs, installer)
        .await?;
    repo.get_kronbot(&bot.id).await
}

pub(crate) async fn release(repo: &Repo, bot: &str, in_run: bool) -> CoreResult<Kronbot> {
    memory_ops::refuse_in_run(in_run, "releasing a quarantine")?;
    let bot = memory_ops::bot(repo, bot).await?;
    repo.release_quarantine(&bot.id, "gui").await?;
    repo.get_kronbot(&bot.id).await
}

pub(crate) async fn restore_at(
    repo: &Repo,
    dirs: &Dirs,
    bot: &str,
    at: &str,
    in_run: bool,
) -> CoreResult<Value> {
    memory_ops::refuse_in_run(in_run, "restoring memory")?;
    let at_ms = chrono::DateTime::parse_from_rfc3339(at)
        .map_err(|e| memory_ops::invalid("at", format!("`{at}` is not an RFC 3339 time: {e}")))?
        .timestamp_millis();
    let bot = memory_ops::layout2_bot(repo, bot).await?;
    let report = repo.restore_at(dirs, &bot, at_ms).await?;
    Ok(json!({
        "at": ms_rfc3339(report.at),
        "undo_at": report.undo_at.map(ms_rfc3339),
        "report": report,
    }))
}

// ---- sleep and the memory test (plan Task 22); the steps are memory_ops' ----

pub(crate) async fn list_sleeps(repo: &Repo, bot: &str, limit: i64) -> CoreResult<Vec<Value>> {
    Ok(memory_ops::list_sleeps(repo, bot, limit)
        .await?
        .iter()
        .map(|c| memory_ops::sleep_json(c, None))
        .collect())
}

pub(crate) async fn get_sleep(repo: &Repo, id: &str) -> CoreResult<Value> {
    let (c, revisions) = memory_ops::get_sleep(repo, id).await?;
    Ok(memory_ops::sleep_json(&c, Some(&revisions)))
}

/// A stale held sleep is an error here (`superseded`), never a success.
pub(crate) async fn sleep_apply(
    repo: &Repo,
    dirs: &Dirs,
    id: &str,
    in_run: bool,
    audit: &memory_ops::Audit<'_>,
) -> CoreResult<Value> {
    let state = memory_ops::sleep_apply(repo, dirs, id, in_run, audit).await?;
    Ok(json!({ "id": id, "state": state }))
}

pub(crate) async fn sleep_discard(
    repo: &Repo,
    dirs: &Dirs,
    id: &str,
    in_run: bool,
    audit: &memory_ops::Audit<'_>,
) -> CoreResult<Value> {
    let state = memory_ops::sleep_discard(repo, dirs, id, in_run, audit).await?;
    Ok(json!({ "id": id, "state": state }))
}

/// One owner question from the desktop form.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct QuestionForm {
    pub category: String,
    #[serde(default)]
    pub lang: Option<String>,
    pub question: String,
    pub answer: String,
    #[serde(default)]
    pub must_contain: Option<String>,
    #[serde(default)]
    pub sources: Vec<String>,
}

impl QuestionForm {
    fn input(self) -> memory_ops::QuestionInput {
        memory_ops::QuestionInput {
            category: self.category,
            lang: self.lang.unwrap_or_else(|| "en".into()),
            question: self.question,
            answer: self.answer,
            must_contain: self.must_contain.filter(|m| !m.trim().is_empty()),
            sources: self.sources,
        }
    }
}

/// The import report, one entry per block (`new`, `already_there`,
/// `skipped`, `rejected` with `reason`), plus the rejected count.
pub(crate) async fn test_import(
    repo: &Repo,
    dirs: &Dirs,
    bot: &str,
    path: &str,
    dry_run: bool,
    in_run: bool,
    audit: &memory_ops::Audit<'_>,
) -> CoreResult<Value> {
    let lines =
        memory_ops::test_import(repo, dirs, bot, Path::new(path), dry_run, in_run, audit).await?;
    let rejected = lines.iter().filter(|l| l.result.is_err()).count();
    Ok(json!({
        "dry_run": dry_run, "rejected": rejected, "blocks": memory_ops::import_json(&lines),
    }))
}

pub(crate) async fn test_export(
    repo: &Repo,
    dirs: &Dirs,
    bot: &str,
    path: Option<&str>,
    in_run: bool,
    audit: &memory_ops::Audit<'_>,
) -> CoreResult<Value> {
    let (path, n) =
        memory_ops::test_export(repo, dirs, bot, path.map(Path::new), in_run, audit).await?;
    Ok(json!({ "path": path.to_string_lossy(), "questions": n }))
}

/// The desktop's one due-check at start, in the background: never blocks
/// or delays start-up; an error is logged only.
pub(crate) fn spawn_startup_due_check<F>(check: F) -> tokio::task::JoinHandle<()>
where
    F: std::future::Future<Output = anyhow::Result<kronloop_run::due::DueReport>> + Send + 'static,
{
    tokio::spawn(async move {
        match check.await {
            Ok(r) => tracing::info!(
                "startup due-check: {} sleep(s), {} priming check(s) started",
                r.sleeps_started.len(),
                r.priming_checks_started.len()
            ),
            Err(e) => tracing::warn!("startup due-check failed: {e:#}"),
        }
    })
}

fn ui_ctx(state: &AppState) -> kronloop_core::audit::AuditContext {
    kronloop_core::audit::AuditContext::UiEdit {
        session_id: state.session_id,
    }
}

fn api<T>(r: CoreResult<T>) -> Res<T> {
    r.map_err(|e: CoreError| e.into())
}

// ---- Tauri commands ----

#[tauri::command]
pub async fn memory_context_preview(
    state: tauri::State<'_, AppState>,
    bot: String,
    job: Option<String>,
) -> Res<Value> {
    api(context_preview(&state.repo, &state.dirs, &bot, job.as_deref()).await)
}

#[tauri::command]
pub async fn memory_list_entities(
    state: tauri::State<'_, AppState>,
    bot: String,
) -> Res<Vec<Value>> {
    api(list_entities(&state.repo, &bot).await)
}

#[tauri::command]
pub async fn memory_get_entity(
    state: tauri::State<'_, AppState>,
    bot: String,
    target: String,
) -> Res<Value> {
    api(get_entity(&state.repo, &state.dirs, &bot, &target).await)
}

#[tauri::command]
pub async fn memory_save_entity(
    state: tauri::State<'_, AppState>,
    bot: String,
    target: String,
    text: String,
) -> Res<Value> {
    api(save_entity(&state.repo, &state.dirs, &bot, &target, &text, in_run()).await)
}

#[tauri::command]
pub async fn memory_related(
    state: tauri::State<'_, AppState>,
    bot: String,
    id: String,
) -> Res<Value> {
    api(related(&state.repo, &bot, &id).await)
}

#[tauri::command]
pub async fn memory_list_revisions(
    state: tauri::State<'_, AppState>,
    bot: String,
    overrides: Option<bool>,
) -> Res<Vec<Revision>> {
    api(list_revisions(&state.repo, &bot, overrides.unwrap_or(false)).await)
}

#[tauri::command]
pub async fn memory_revert_revision(
    state: tauri::State<'_, AppState>,
    bot: String,
    revision: String,
) -> Res<Revision> {
    api(memory_ops::revert_revision(&state.repo, &state.dirs, &bot, &revision, in_run()).await)
}

#[tauri::command]
pub async fn memory_trust_revision(
    state: tauri::State<'_, AppState>,
    bot: String,
    revision: String,
) -> Res<Revision> {
    api(memory_ops::trust_revision(&state.repo, &bot, &revision, in_run()).await)
}

#[tauri::command]
pub async fn memory_clear_host(
    state: tauri::State<'_, AppState>,
    bot: String,
    host: String,
) -> Res<bool> {
    api(memory_ops::clear_host(&state.repo, &bot, &host, in_run()).await)
}

/// One more try to put back what a run's commit could not (the health
/// line's Try again). A file that still fails is a refusal naming it.
pub(crate) async fn recover(
    repo: &Repo,
    dirs: &Dirs,
    bot: &str,
    in_run: bool,
) -> CoreResult<Vec<kronloop_core::memory::commit::PutBackRetry>> {
    let out = memory_ops::recover(repo, dirs, bot, in_run).await?;
    let failing: Vec<&str> = out
        .iter()
        .flat_map(|r| r.still_failing.iter().map(String::as_str))
        .collect();
    if !failing.is_empty() {
        return Err(memory_ops::invalid(
            "put_back",
            format!(
                "put-back failed again for {}; fix its permissions and try again",
                failing.join(", ")
            ),
        ));
    }
    Ok(out)
}

#[tauri::command]
pub async fn memory_recover(
    state: tauri::State<'_, AppState>,
    bot: String,
) -> Res<Vec<kronloop_core::memory::commit::PutBackRetry>> {
    api(recover(&state.repo, &state.dirs, &bot, in_run()).await)
}

/// The bot's first-seen hosts (not cleared yet). Reads only.
#[tauri::command]
pub async fn memory_seen_hosts(
    state: tauri::State<'_, AppState>,
    bot: String,
) -> Res<Vec<kronloop_core::memory::trust::SeenHost>> {
    api(memory_ops::seen_hosts(&state.repo, &bot).await)
}

#[tauri::command]
pub async fn memory_list_notes(
    state: tauri::State<'_, AppState>,
    bot: String,
    note_state: Option<String>,
) -> Res<Vec<Note>> {
    api(list_notes(&state.repo, &bot, note_state.as_deref()).await)
}

#[tauri::command]
pub async fn memory_add_note(
    state: tauri::State<'_, AppState>,
    bot: String,
    text: String,
) -> Res<Note> {
    api(add_note(&state.repo, &bot, &text, in_run()).await)
}

#[tauri::command]
pub async fn memory_review_list(state: tauri::State<'_, AppState>, bot: String) -> Res<Value> {
    api(review_list(&state.repo, &bot).await)
}

#[tauri::command]
pub async fn memory_list_proposals(
    state: tauri::State<'_, AppState>,
    bot: Option<String>,
) -> Res<Vec<Proposal>> {
    api(list_proposals(&state.repo, bot.as_deref()).await)
}

#[tauri::command]
pub async fn memory_approve_proposal(
    state: tauri::State<'_, AppState>,
    id: String,
) -> Res<Proposal> {
    api(approve_proposal(&state.repo, &state.dirs, &id, in_run()).await)
}

#[tauri::command]
pub async fn memory_reject_proposal(
    state: tauri::State<'_, AppState>,
    id: String,
) -> Res<Proposal> {
    api(reject_proposal(&state.repo, &id, in_run()).await)
}

#[tauri::command]
pub async fn owner_profile_get(state: tauri::State<'_, AppState>) -> Res<Value> {
    api(owner_profile(&state.repo).await)
}

#[tauri::command]
pub async fn owner_profile_save(
    state: tauri::State<'_, AppState>,
    text: String,
) -> Res<OwnerProfileRevision> {
    api(save_owner_profile(&state.repo, &state.dirs, &text, in_run()).await)
}

#[tauri::command]
pub async fn memory_upgrade(state: tauri::State<'_, AppState>, bot: String) -> Res<Value> {
    let installer = SchedulerInstaller(state.scheduler.as_ref());
    api(upgrade(
        &state.repo,
        &state.dirs,
        &bot,
        &installer,
        &state.runner_path,
        in_run(),
    )
    .await)
}

#[tauri::command]
pub async fn memory_downgrade(state: tauri::State<'_, AppState>, bot: String) -> Res<Value> {
    let installer = SchedulerInstaller(state.scheduler.as_ref());
    api(downgrade(&state.repo, &state.dirs, &bot, &installer, in_run()).await)
}

#[tauri::command]
pub async fn memory_set_trust_policy(
    state: tauri::State<'_, AppState>,
    bot_id: String,
    policy: String,
) -> Res<Value> {
    let ctx = kronloop_core::audit::AuditContext::UiEdit {
        session_id: state.session_id,
    };
    api(set_trust_policy(
        &state.repo,
        &bot_id,
        &policy,
        in_run(),
        &*state.audit_sink,
        &ctx,
    )
    .await)
}

#[tauri::command]
pub async fn memory_dismiss_legacy(state: tauri::State<'_, AppState>, bot: String) -> Res<Value> {
    api(dismiss_legacy(&state.repo, &bot, in_run()).await)
}

#[tauri::command]
pub async fn memory_quarantine(
    state: tauri::State<'_, AppState>,
    bot: String,
    reason: Option<String>,
    stop_jobs: Option<bool>,
) -> Res<Kronbot> {
    let installer = SchedulerInstaller(state.scheduler.as_ref());
    api(quarantine(
        &state.repo,
        &state.dirs,
        &bot,
        reason.as_deref(),
        stop_jobs.unwrap_or(false),
        &installer,
        in_run(),
    )
    .await)
}

#[tauri::command]
pub async fn memory_release(state: tauri::State<'_, AppState>, bot: String) -> Res<Kronbot> {
    api(release(&state.repo, &bot, in_run()).await)
}

#[tauri::command]
pub async fn memory_restore_at(
    state: tauri::State<'_, AppState>,
    bot: String,
    at: String,
) -> Res<Value> {
    api(restore_at(&state.repo, &state.dirs, &bot, &at, in_run()).await)
}

#[tauri::command]
pub async fn memory_health(
    state: tauri::State<'_, AppState>,
    bot: Option<String>,
) -> Res<Vec<BotMemoryHealth>> {
    api(health(&state.repo, &state.dirs, bot.as_deref()).await)
}

#[tauri::command]
pub async fn memory_job_collisions(
    state: tauri::State<'_, AppState>,
    job: String,
) -> Res<Vec<Collision>> {
    api(job_collisions(&state.repo, &job).await)
}

#[tauri::command]
pub async fn memory_sleep_now(
    state: tauri::State<'_, AppState>,
    bot: String,
    mechanical_only: Option<bool>,
) -> Res<String> {
    let ctx = ui_ctx(&state);
    let audit = memory_ops::Audit {
        sink: &*state.audit_sink,
        ctx: &ctx,
    };
    api(memory_ops::sleep_now(
        &state.repo,
        &bot,
        mechanical_only.unwrap_or(false),
        &kronloop_scheduler::RealCommandRunner,
        kronloop_scheduler::DriverKind::current(),
        &state.runner_path,
        in_run(),
        &audit,
    )
    .await)
}

#[tauri::command]
pub async fn memory_list_sleeps(
    state: tauri::State<'_, AppState>,
    bot: String,
    limit: Option<i64>,
) -> Res<Vec<Value>> {
    api(list_sleeps(&state.repo, &bot, limit.unwrap_or(50)).await)
}

#[tauri::command]
pub async fn memory_get_sleep(state: tauri::State<'_, AppState>, id: String) -> Res<Value> {
    api(get_sleep(&state.repo, &id).await)
}

#[tauri::command]
pub async fn memory_sleep_revert(
    state: tauri::State<'_, AppState>,
    id: String,
) -> Res<kronloop_core::memory::sleep::revert::RevertReport> {
    let ctx = ui_ctx(&state);
    let audit = memory_ops::Audit {
        sink: &*state.audit_sink,
        ctx: &ctx,
    };
    api(memory_ops::sleep_revert(&state.repo, &state.dirs, &id, in_run(), &audit).await)
}

#[tauri::command]
pub async fn memory_sleep_apply(state: tauri::State<'_, AppState>, id: String) -> Res<Value> {
    let ctx = ui_ctx(&state);
    let audit = memory_ops::Audit {
        sink: &*state.audit_sink,
        ctx: &ctx,
    };
    api(sleep_apply(&state.repo, &state.dirs, &id, in_run(), &audit).await)
}

#[tauri::command]
pub async fn memory_sleep_discard(state: tauri::State<'_, AppState>, id: String) -> Res<Value> {
    let ctx = ui_ctx(&state);
    let audit = memory_ops::Audit {
        sink: &*state.audit_sink,
        ctx: &ctx,
    };
    api(sleep_discard(&state.repo, &state.dirs, &id, in_run(), &audit).await)
}

#[tauri::command]
pub async fn memory_set_sleep_time(
    state: tauri::State<'_, AppState>,
    bot: String,
    time: String,
) -> Res<Value> {
    let ctx = ui_ctx(&state);
    let audit = memory_ops::Audit {
        sink: &*state.audit_sink,
        ctx: &ctx,
    };
    let installer = SchedulerInstaller(state.scheduler.as_ref());
    api(memory_ops::set_sleep_time(
        &state.repo,
        &bot,
        &time,
        &installer,
        &state.runner_path,
        in_run(),
        &audit,
    )
    .await)
}

/// Installs a layout 2 bot's missing sleep job (and the host's due-check);
/// both there is a no-op that says so. A failed install leaves nothing.
#[tauri::command]
pub async fn memory_sleep_install(state: tauri::State<'_, AppState>, bot: String) -> Res<Value> {
    let ctx = ui_ctx(&state);
    let audit = memory_ops::Audit {
        sink: &*state.audit_sink,
        ctx: &ctx,
    };
    let installer = SchedulerInstaller(state.scheduler.as_ref());
    api(memory_ops::install_sleep_schedule(
        &state.repo,
        &state.dirs,
        &bot,
        &installer,
        &state.runner_path,
        in_run(),
        &audit,
    )
    .await)
}

#[tauri::command]
pub async fn memory_test_history(
    state: tauri::State<'_, AppState>,
    bot: String,
    limit: Option<i64>,
) -> Res<Vec<kronloop_core::memory::test::questions::TestRunRow>> {
    api(memory_ops::test_history(&state.repo, &bot, limit.unwrap_or(60), in_run()).await)
}

/// The questions that failed in the newest test run with results (no answers).
#[tauri::command]
pub async fn memory_test_failing(
    state: tauri::State<'_, AppState>,
    bot: String,
) -> Res<Vec<kronloop_core::memory::test::questions::FailingQuestion>> {
    api(memory_ops::test_failing(&state.repo, &bot, in_run()).await)
}

#[tauri::command]
pub async fn memory_test_list(
    state: tauri::State<'_, AppState>,
    bot: String,
    status: Option<String>,
) -> Res<Vec<kronloop_core::memory::test::Question>> {
    api(memory_ops::test_list(&state.repo, &bot, status.as_deref(), in_run()).await)
}

#[tauri::command]
pub async fn memory_test_save_question(
    state: tauri::State<'_, AppState>,
    bot: String,
    replace: Option<String>,
    question: QuestionForm,
) -> Res<kronloop_core::memory::test::Question> {
    let ctx = ui_ctx(&state);
    let audit = memory_ops::Audit {
        sink: &*state.audit_sink,
        ctx: &ctx,
    };
    api(memory_ops::test_save_question(
        &state.repo,
        &state.dirs,
        &bot,
        replace.as_deref(),
        &question.input(),
        in_run(),
        &audit,
    )
    .await)
}

#[tauri::command]
pub async fn memory_test_retire_question(
    state: tauri::State<'_, AppState>,
    bot: String,
    id: String,
) -> Res<kronloop_core::memory::test::Question> {
    let ctx = ui_ctx(&state);
    let audit = memory_ops::Audit {
        sink: &*state.audit_sink,
        ctx: &ctx,
    };
    api(memory_ops::test_retire_question(&state.repo, &bot, &id, in_run(), &audit).await)
}

/// `path` comes from the desktop's file dialog.
#[tauri::command]
pub async fn memory_test_import(
    state: tauri::State<'_, AppState>,
    bot: String,
    path: String,
    dry_run: Option<bool>,
) -> Res<Value> {
    let ctx = ui_ctx(&state);
    let audit = memory_ops::Audit {
        sink: &*state.audit_sink,
        ctx: &ctx,
    };
    api(test_import(
        &state.repo,
        &state.dirs,
        &bot,
        &path,
        dry_run.unwrap_or(false),
        in_run(),
        &audit,
    )
    .await)
}

/// `path` from a save dialog, or `None` for the default draft folder.
#[tauri::command]
pub async fn memory_test_export(
    state: tauri::State<'_, AppState>,
    bot: String,
    path: Option<String>,
) -> Res<Value> {
    let ctx = ui_ctx(&state);
    let audit = memory_ops::Audit {
        sink: &*state.audit_sink,
        ctx: &ctx,
    };
    api(test_export(
        &state.repo,
        &state.dirs,
        &bot,
        path.as_deref(),
        in_run(),
        &audit,
    )
    .await)
}

// ---- run the memory test now; preview tonight's sleep ----

/// `memory_test_run`: layer 1 now, in this process (as `kronloopctl memory
/// test run --layer 1`), its result returned; with `layer2` the model test
/// is started as its own unit and this returns at once with `started`. Its
/// result lands as a test run row later.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn test_run<R: kronloop_scheduler::CommandRunner>(
    repo: &Repo,
    dirs: &Dirs,
    bot: &str,
    layer2: bool,
    runner: &R,
    kind: kronloop_scheduler::DriverKind,
    runner_path: &Path,
    in_run: bool,
    audit: &memory_ops::Audit<'_>,
) -> CoreResult<Value> {
    if layer2 {
        let unit = memory_ops::test_run_layer2(repo, bot, runner, kind, runner_path, in_run, audit)
            .await?;
        return Ok(json!({ "layer": 2, "started": true, "unit": unit }));
    }
    let r = memory_ops::test_run_layer1(repo, dirs, bot, in_run, audit).await?;
    // The summary only: no answers or evidence go to the page.
    Ok(json!({
        "layer": 1, "started": false, "run_id": r.run_id,
        "weighted_score": r.weighted_score, "revert_score": r.revert_score,
        "per_category": r.per_category,
        "owner_evidence_lost": r.owner_evidence_lost.len(),
    }))
}

/// `memory_sleep_dry_run`: the work a sleep would do now (as `kronloopctl
/// memory sleep --dry-run`); changes and starts nothing. Refused inside a
/// run like the other sleep commands.
pub(crate) async fn sleep_dry_run(
    repo: &Repo,
    dirs: &Dirs,
    bot: &str,
    in_run: bool,
) -> CoreResult<Value> {
    memory_ops::refuse_in_run(in_run, "previewing a sleep")?;
    memory_ops::sleep_dry_run(repo, dirs, bot).await
}

#[tauri::command]
pub async fn memory_test_run(
    state: tauri::State<'_, AppState>,
    bot: String,
    layer2: Option<bool>,
) -> Res<Value> {
    let ctx = ui_ctx(&state);
    let audit = memory_ops::Audit {
        sink: &*state.audit_sink,
        ctx: &ctx,
    };
    api(test_run(
        &state.repo,
        &state.dirs,
        &bot,
        layer2.unwrap_or(false),
        &kronloop_scheduler::RealCommandRunner,
        kronloop_scheduler::DriverKind::current(),
        &state.runner_path,
        in_run(),
        &audit,
    )
    .await)
}

#[tauri::command]
pub async fn memory_sleep_dry_run(state: tauri::State<'_, AppState>, bot: String) -> Res<Value> {
    api(sleep_dry_run(&state.repo, &state.dirs, &bot, in_run()).await)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kronloop_core::kronbot::NewKronbot;
    use kronloop_core::memory::proposals::ProposalKind;
    use std::collections::BTreeMap;

    struct NoInstaller;
    impl JobInstaller for NoInstaller {
        fn install(&self, _: &kronloop_core::job::Job, _: &std::path::Path) -> anyhow::Result<()> {
            Ok(())
        }
        fn uninstall(&self, _: &str) -> anyhow::Result<()> {
            Ok(())
        }
    }

    fn rp() -> &'static Path {
        Path::new("/opt/kronloop-run")
    }

    /// Records installed job names; fails every install when `fail`.
    #[derive(Default)]
    struct RecInstaller {
        names: std::sync::Mutex<Vec<String>>,
        fail: bool,
    }
    impl JobInstaller for RecInstaller {
        fn install(&self, job: &kronloop_core::job::Job, _: &Path) -> anyhow::Result<()> {
            if self.fail {
                anyhow::bail!("fake installer failure");
            }
            self.names.lock().unwrap().push(job.name.clone());
            Ok(())
        }
        fn uninstall(&self, _: &str) -> anyhow::Result<()> {
            Ok(())
        }
    }

    /// A scheduler command runner that records calls (never runs anything).
    #[derive(Default)]
    struct FakeRunner {
        calls: std::sync::Mutex<Vec<Vec<String>>>,
    }
    impl kronloop_scheduler::CommandRunner for FakeRunner {
        fn run(
            &self,
            program: &str,
            args: &[&str],
            _: Option<&str>,
        ) -> anyhow::Result<kronloop_scheduler::CmdOutput> {
            let mut call = vec![program.to_string()];
            call.extend(args.iter().map(|a| a.to_string()));
            self.calls.lock().unwrap().push(call);
            Ok(kronloop_scheduler::CmdOutput {
                stdout: String::new(),
                stderr: String::new(),
                code: 0,
            })
        }
    }

    struct Ui {
        sink: kronloop_core::audit::InMemoryAuditSink,
        ctx: kronloop_core::audit::AuditContext,
    }
    impl Ui {
        fn new() -> Ui {
            Ui {
                sink: kronloop_core::audit::InMemoryAuditSink::new(),
                ctx: kronloop_core::audit::AuditContext::UiEdit {
                    session_id: uuid::Uuid::new_v4(),
                },
            }
        }
        fn audit(&self) -> memory_ops::Audit<'_> {
            memory_ops::Audit {
                sink: &self.sink,
                ctx: &self.ctx,
            }
        }
        /// (action, success) of every audit row, all with the UI context.
        fn rows(&self) -> Vec<(String, bool)> {
            self.sink
                .events()
                .into_iter()
                .map(|e| {
                    assert_eq!(e.context.kind_str(), "ui_edit");
                    (e.action, e.success)
                })
                .collect()
        }
    }

    async fn insert_sleep(f: &Fx, id: &str, state: &str, base: &str) {
        sqlx::query(
            "INSERT INTO memory_consolidations(id,scope,bot_id,trigger,state,started_at,base_hashes) \
             VALUES(?1,?2,?3,'manual',?4,1,?5)",
        )
        .bind(id)
        .bind(format!("bot:{}", f.bot))
        .bind(&f.bot)
        .bind(state)
        .bind(base)
        .execute(&f.repo.pool)
        .await
        .unwrap();
    }

    /// The id of `skills/hooks.md` after an owner save of `body`.
    async fn hooks_id(f: &Fx, body: &str) -> String {
        saved_rev(f, body).await;
        f.repo
            .list_entities(&f.bot, None, false)
            .await
            .unwrap()
            .into_iter()
            .find(|e| e.path == "skills/hooks.md")
            .unwrap()
            .id
    }

    fn form(question: &str, sources: Vec<String>) -> memory_ops::QuestionInput {
        QuestionForm {
            category: "single_fact".into(),
            lang: None,
            question: question.into(),
            answer: "In Rotterdam.".into(),
            must_contain: Some("Rotterdam".into()),
            sources,
        }
        .input()
    }

    #[tokio::test]
    async fn upgrade_installs_sleep_and_due_check_and_failed_install_keeps_layout1() {
        let f = fx(false).await;
        let failing = RecInstaller {
            fail: true,
            ..RecInstaller::default()
        };
        let err = upgrade(&f.repo, &f.dirs, "bot", &failing, rp(), false)
            .await
            .unwrap_err();
        assert!(msg(err).contains("scheduler install"));
        assert_eq!(f.repo.get_kronbot(&f.bot).await.unwrap().memory_layout, 1);
        let rec = RecInstaller::default();
        upgrade(&f.repo, &f.dirs, "bot", &rec, rp(), false)
            .await
            .unwrap();
        let names = rec.names.lock().unwrap().clone();
        assert!(
            names.contains(&"kronloop-sleep-bot".to_string()),
            "{names:?}"
        );
        assert!(
            names.contains(&"kronloop-due-check".to_string()),
            "{names:?}"
        );
    }

    #[tokio::test]
    async fn sleep_now_starts_unit_and_refuses_running_or_quarantined() {
        let f = fx(true).await;
        let ui = Ui::new();
        let runner = FakeRunner::default();
        let kind = kronloop_scheduler::DriverKind::Systemd;
        let unit = memory_ops::sleep_now(
            &f.repo,
            "bot",
            true,
            &runner,
            kind,
            rp(),
            false,
            &ui.audit(),
        )
        .await
        .unwrap();
        assert!(unit.starts_with("kronloop-sleep-bot-"));
        {
            let calls = runner.calls.lock().unwrap();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0][0], "systemd-run");
            assert!(calls[0].ends_with(&[
                "--consolidate".to_string(),
                f.bot.clone(),
                "--trigger".into(),
                "manual".into(),
                "--mechanical-only".into()
            ]));
        }
        insert_sleep(&f, "s-run", "running", "{}").await;
        let err = memory_ops::sleep_now(
            &f.repo,
            "bot",
            false,
            &runner,
            kind,
            rp(),
            false,
            &ui.audit(),
        )
        .await
        .unwrap_err();
        assert!(msg(err).contains("a sleep is running"));
        sqlx::query("DELETE FROM memory_consolidations")
            .execute(&f.repo.pool)
            .await
            .unwrap();
        quarantine(&f.repo, &f.dirs, "bot", None, false, &NoInstaller, false)
            .await
            .unwrap();
        let err = memory_ops::sleep_now(
            &f.repo,
            "bot",
            false,
            &runner,
            kind,
            rp(),
            false,
            &ui.audit(),
        )
        .await
        .unwrap_err();
        assert!(msg(err).contains("quarantined"));
        assert_eq!(
            runner.calls.lock().unwrap().len(),
            1,
            "nothing more started"
        );
        assert_eq!(
            ui.rows(),
            [
                ("memory_sleep_now".to_string(), true),
                ("memory_sleep_now".to_string(), false),
                ("memory_sleep_now".to_string(), false)
            ]
        );
    }

    #[tokio::test]
    async fn sleep_list_get_revert_apply_discard_success_and_refusal() {
        let f = fx(true).await;
        let ui = Ui::new();
        hooks_id(&f, "Hooks.\n").await;
        insert_sleep(&f, "s-done", "completed", "{}").await;
        insert_sleep(&f, "s-held", "held", r#"{"skills/hooks.md":"0000"}"#).await;
        insert_sleep(&f, "s-held2", "held", "{}").await;
        assert_eq!(list_sleeps(&f.repo, "bot", 10).await.unwrap().len(), 3);
        assert_eq!(
            get_sleep(&f.repo, "s-done").await.unwrap()["state"],
            "completed"
        );
        assert!(get_sleep(&f.repo, "nope").await.is_err());

        // Revert: a completed sleep becomes `reverted`; a second revert is refused.
        let r = memory_ops::sleep_revert(&f.repo, &f.dirs, "s-done", false, &ui.audit())
            .await
            .unwrap();
        assert!(r.conflicts.is_empty());
        assert_eq!(
            get_sleep(&f.repo, "s-done").await.unwrap()["state"],
            "reverted"
        );
        assert!(
            memory_ops::sleep_revert(&f.repo, &f.dirs, "s-done", false, &ui.audit())
                .await
                .is_err()
        );

        // Apply of a stale held sleep: an error saying superseded.
        let err = sleep_apply(&f.repo, &f.dirs, "s-held", false, &ui.audit())
            .await
            .unwrap_err();
        assert!(msg(err).contains("superseded"));
        assert_eq!(
            get_sleep(&f.repo, "s-held").await.unwrap()["state"],
            "superseded"
        );

        // Discard: held → discarded; not held → refused.
        let v = sleep_discard(&f.repo, &f.dirs, "s-held2", false, &ui.audit())
            .await
            .unwrap();
        assert_eq!(v["state"], "discarded");
        assert!(
            sleep_discard(&f.repo, &f.dirs, "s-held2", false, &ui.audit())
                .await
                .is_err()
        );
        let rows: Vec<(String, bool)> = ui.rows();
        assert_eq!(
            rows.iter()
                .map(|(a, ok)| (a.as_str(), *ok))
                .collect::<Vec<_>>(),
            [
                ("memory_sleep_revert", true),
                ("memory_sleep_revert", false),
                ("memory_sleep_apply", false),
                ("memory_sleep_discard", true),
                ("memory_sleep_discard", false)
            ]
        );
    }

    #[tokio::test]
    async fn sleep_apply_held_success_goes_live() {
        use kronloop_core::memory::sleep::checks::{check_scratch, scratch_path, Guard, LiveState};
        use kronloop_core::memory::sleep::scratch::build_scratch;
        use kronloop_core::memory::sleep::{ModelWork, SleepTrigger};
        let f = fx(true).await;
        let ui = Ui::new();
        // A bot-rank file written by hand, so a sleep may change it.
        let rel = "projects/move.md";
        let live_path = f.dirs.kronbot_memory_dir(&f.bot).join(rel);
        std::fs::create_dir_all(live_path.parent().unwrap()).unwrap();
        std::fs::write(
            &live_path,
            "---\nkind: project\ntitle: Move\nsummary: Where the office moves\n---\n## State\nThe office moves to Rotterdam in March.\n\n## Next\n\n## Constraints\n\n## Open questions\n",
        )
        .unwrap();
        let bot = f.repo.get_kronbot(&f.bot).await.unwrap();
        f.repo.commit_hand_edits(&f.dirs, &bot).await.unwrap();

        // A real held sleep: claimed, scratch built, its copy changed,
        // checked, then held (guard forced, as the core tests do).
        let c = f
            .repo
            .claim_consolidation(&f.bot, SleepTrigger::Manual, std::process::id())
            .await
            .unwrap()
            .unwrap();
        let work = ModelWork {
            over_limit: vec![rel.into()],
            ..ModelWork::default()
        };
        let s = build_scratch(&f.dirs, &bot, &c, &work, true).unwrap();
        let copy = scratch_path(&s, rel);
        let text = std::fs::read_to_string(&copy).unwrap();
        std::fs::write(&copy, text.replace("Rotterdam", "Amsterdam")).unwrap();
        let live = LiveState::read(&f.dirs, &bot).unwrap();
        let checked = check_scratch(&f.dirs, &bot, &s, &live, &Default::default()).unwrap();
        assert!(checked.accepted.iter().any(|a| a.rel == rel));
        f.repo
            .hold_consolidation(&c, Guard::ReadPathCollapses, &checked)
            .await
            .unwrap();
        assert_eq!(get_sleep(&f.repo, &c.id).await.unwrap()["state"], "held");
        assert!(read(&f, rel).unwrap().contains("Rotterdam"));

        let v = sleep_apply(&f.repo, &f.dirs, &c.id, false, &ui.audit())
            .await
            .unwrap();
        assert_eq!(v["state"], "completed");
        assert_eq!(
            get_sleep(&f.repo, &c.id).await.unwrap()["state"],
            "completed"
        );
        let now = read(&f, rel).unwrap();
        assert!(
            now.contains("Amsterdam") && !now.contains("Rotterdam"),
            "{now}"
        );
        let revs: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM kronbot_memory_revisions WHERE consolidation_id=? AND file=?",
        )
        .bind(&c.id)
        .bind(rel)
        .fetch_one(&f.repo.pool)
        .await
        .unwrap();
        assert_eq!(revs, 1);
        // Applied once: a second apply is refused.
        assert!(sleep_apply(&f.repo, &f.dirs, &c.id, false, &ui.audit())
            .await
            .is_err());
        assert_eq!(
            ui.rows(),
            [
                ("memory_sleep_apply".to_string(), true),
                ("memory_sleep_apply".to_string(), false)
            ]
        );
    }

    #[tokio::test]
    async fn set_sleep_time_reinstalls_and_failed_install_keeps_old_time() {
        let f = fx(false).await;
        let rec = RecInstaller::default();
        upgrade(&f.repo, &f.dirs, "bot", &rec, rp(), false)
            .await
            .unwrap();
        let ui = Ui::new();
        let v = memory_ops::set_sleep_time(&f.repo, "bot", "03:15", &rec, rp(), false, &ui.audit())
            .await
            .unwrap();
        assert_eq!(v["cron"], "15 3 * * *");
        assert_eq!(
            rec.names.lock().unwrap().last().unwrap(),
            "kronloop-sleep-bot"
        );
        let failing = RecInstaller {
            fail: true,
            ..RecInstaller::default()
        };
        let err =
            memory_ops::set_sleep_time(&f.repo, "bot", "04:00", &failing, rp(), false, &ui.audit())
                .await
                .unwrap_err();
        assert!(msg(err).contains("stays 03:15"));
        assert!(memory_ops::set_sleep_time(
            &f.repo,
            "bot",
            "24:00",
            &rec,
            rp(),
            false,
            &ui.audit()
        )
        .await
        .is_err());
        let s = f.repo.sleep_settings(&f.bot).await.unwrap();
        assert_eq!(s.consolidation_cron, "15 3 * * *");
        let job = f
            .repo
            .get_job_by_name("kronloop-sleep-bot")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(job.cron, "15 3 * * *");
    }

    #[tokio::test]
    async fn sleep_install_installs_missing_and_refusals_change_nothing() {
        let f = fx(false).await;
        let ui = Ui::new();
        // Layout 1: refused, nothing installed.
        let rec = RecInstaller::default();
        let err = memory_ops::install_sleep_schedule(
            &f.repo,
            &f.dirs,
            "bot",
            &rec,
            rp(),
            false,
            &ui.audit(),
        )
        .await
        .unwrap_err();
        assert!(msg(err).contains("layout 1"));
        // Upgraded the old way: no schedules yet.
        let bot = f.repo.get_kronbot(&f.bot).await.unwrap();
        f.repo.upgrade_to_layout2(&f.dirs, &bot).await.unwrap();
        let h = &health(&f.repo, &f.dirs, Some("bot")).await.unwrap()[0];
        assert!(h.sleep_schedule_missing);
        // Inside a run: refused.
        assert!(memory_ops::install_sleep_schedule(
            &f.repo,
            &f.dirs,
            "bot",
            &rec,
            rp(),
            true,
            &ui.audit()
        )
        .await
        .is_err());
        // A failing installer: refused with the reason, nothing left.
        let failing = RecInstaller {
            fail: true,
            ..RecInstaller::default()
        };
        let err = memory_ops::install_sleep_schedule(
            &f.repo,
            &f.dirs,
            "bot",
            &failing,
            rp(),
            false,
            &ui.audit(),
        )
        .await
        .unwrap_err();
        assert!(msg(err).contains("scheduler install"));
        assert!(f
            .repo
            .get_job_by_name("kronloop-sleep-bot")
            .await
            .unwrap()
            .is_none());
        assert!(rec.names.lock().unwrap().is_empty());
        // Success, then a no-op.
        let v = memory_ops::install_sleep_schedule(
            &f.repo,
            &f.dirs,
            "bot",
            &rec,
            rp(),
            false,
            &ui.audit(),
        )
        .await
        .unwrap();
        assert_eq!(v["already_installed"], false);
        assert_eq!(
            *rec.names.lock().unwrap(),
            vec![
                "kronloop-sleep-bot".to_string(),
                "kronloop-due-check".to_string()
            ]
        );
        let h = &health(&f.repo, &f.dirs, Some("bot")).await.unwrap()[0];
        assert!(!h.sleep_schedule_missing);
        let v = memory_ops::install_sleep_schedule(
            &f.repo,
            &f.dirs,
            "bot",
            &rec,
            rp(),
            false,
            &ui.audit(),
        )
        .await
        .unwrap();
        assert_eq!(v["already_installed"], true);
        assert_eq!(rec.names.lock().unwrap().len(), 2);
        let rows = ui.rows();
        assert!(
            rows.iter().all(|(a, _)| a == "memory_sleep_install"),
            "{rows:?}"
        );
        assert_eq!(rows.iter().filter(|(_, ok)| *ok).count(), 2);
    }

    #[tokio::test]
    async fn test_questions_save_retire_import_export_success_and_refusal() {
        let f = fx(true).await;
        let ui = Ui::new();
        let id = hooks_id(&f, "Hooks work in Rotterdam.\n").await;
        let q = memory_ops::test_save_question(
            &f.repo,
            &f.dirs,
            "bot",
            None,
            &form("Where do hooks work?", vec![id.clone()]),
            false,
            &ui.audit(),
        )
        .await
        .unwrap();
        assert_eq!(q.origin.as_str(), "owner");
        let err = memory_ops::test_save_question(
            &f.repo,
            &f.dirs,
            "bot",
            None,
            &form("Where else?", vec!["skl-nope".into()]),
            false,
            &ui.audit(),
        )
        .await
        .unwrap_err();
        assert!(msg(err).contains("unknown id"));
        let edited = memory_ops::test_save_question(
            &f.repo,
            &f.dirs,
            "bot",
            Some(&q.id),
            &form("Where do the hooks work?", vec![id.clone()]),
            false,
            &ui.audit(),
        )
        .await
        .unwrap();
        assert_ne!(edited.id, q.id);
        assert_eq!(
            f.repo
                .get_test_question(&q.id)
                .await
                .unwrap()
                .unwrap()
                .status,
            "retired"
        );
        let r = memory_ops::test_retire_question(&f.repo, "bot", &edited.id, false, &ui.audit())
            .await
            .unwrap();
        assert_eq!(r.status, "retired");
        assert!(
            memory_ops::test_retire_question(&f.repo, "bot", &edited.id, false, &ui.audit())
                .await
                .is_err()
        );

        let file = f.root.join("q.md");
        std::fs::write(
            &file,
            format!("## Q1\ncategory: single_fact\nlang: en\nquestion: Which city?\nanswer: Rotterdam it is.\nmust_contain: Rotterdam\nsources: {id}\n\n## Q2\ncategory: wrong\n"),
        )
        .unwrap();
        let v = test_import(
            &f.repo,
            &f.dirs,
            "bot",
            file.to_str().unwrap(),
            false,
            false,
            &ui.audit(),
        )
        .await
        .unwrap();
        assert_eq!(v["rejected"], 1);
        assert_eq!(v["blocks"][0]["result"], "new");
        assert_eq!(v["blocks"][1]["result"], "rejected");
        assert!(test_import(
            &f.repo,
            &f.dirs,
            "bot",
            "/no/such/file.md",
            false,
            false,
            &ui.audit()
        )
        .await
        .is_err());

        let out = f.root.join("export.md");
        let v = test_export(&f.repo, &f.dirs, "bot", out.to_str(), false, &ui.audit())
            .await
            .unwrap();
        assert_eq!(v["questions"], 1);
        assert!(std::fs::read_to_string(&out)
            .unwrap()
            .contains("Which city?"));
        assert!(test_export(
            &f.repo,
            &f.dirs,
            "bot",
            Some("/proc/no/x.md"),
            false,
            &ui.audit()
        )
        .await
        .is_err());
        assert_eq!(
            memory_ops::test_list(&f.repo, "bot", Some("active"), false)
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(memory_ops::test_history(&f.repo, "bot", 10, false)
            .await
            .unwrap()
            .is_empty());
        assert!(ui
            .rows()
            .iter()
            .any(|(a, ok)| a == "memory_test_import" && *ok));
    }

    #[tokio::test]
    async fn sleep_and_test_writes_refused_for_layout1_and_inside_a_run() {
        let f = fx(false).await;
        let ui = Ui::new();
        let err = memory_ops::list_sleeps(&f.repo, "bot", 10)
            .await
            .unwrap_err();
        assert!(msg(err).contains("upgrade it first"));
        let runner = FakeRunner::default();
        let errs = vec![
            memory_ops::sleep_now(
                &f.repo,
                "bot",
                false,
                &runner,
                kronloop_scheduler::DriverKind::Systemd,
                rp(),
                true,
                &ui.audit(),
            )
            .await
            .unwrap_err(),
            memory_ops::sleep_revert(&f.repo, &f.dirs, "x", true, &ui.audit())
                .await
                .unwrap_err(),
            memory_ops::sleep_apply(&f.repo, &f.dirs, "x", true, &ui.audit())
                .await
                .unwrap_err(),
            memory_ops::sleep_discard(&f.repo, &f.dirs, "x", true, &ui.audit())
                .await
                .unwrap_err(),
            memory_ops::set_sleep_time(
                &f.repo,
                "bot",
                "03:00",
                &NoInstaller,
                rp(),
                true,
                &ui.audit(),
            )
            .await
            .unwrap_err(),
            memory_ops::test_retire_question(&f.repo, "bot", "x", true, &ui.audit())
                .await
                .unwrap_err(),
        ];
        for e in errs {
            assert!(msg(e).contains("refused inside a run"));
        }
        assert!(runner.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn test_reads_refused_inside_a_run() {
        let f = fx(true).await;
        let ui = Ui::new();
        let id = hooks_id(&f, "Hooks work in Rotterdam.\n").await;
        memory_ops::test_save_question(
            &f.repo,
            &f.dirs,
            "bot",
            None,
            &form("Where do hooks work?", vec![id]),
            false,
            &ui.audit(),
        )
        .await
        .unwrap();
        let out = f.root.join("leak.md");
        let errs = vec![
            memory_ops::test_list(&f.repo, "bot", None, true)
                .await
                .unwrap_err(),
            memory_ops::test_history(&f.repo, "bot", 10, true)
                .await
                .unwrap_err(),
            test_export(&f.repo, &f.dirs, "bot", out.to_str(), true, &ui.audit())
                .await
                .unwrap_err(),
        ];
        for e in errs {
            let m = msg(e);
            assert!(m.contains("refused inside a run"), "{m}");
            assert!(!m.contains("Rotterdam"), "{m}");
        }
        assert!(!out.exists(), "export wrote no file");
        // Sleeps stay readable.
        assert!(list_sleeps(&f.repo, "bot", 10).await.is_ok());
    }

    #[tokio::test]
    async fn test_failing_lists_newest_fails_and_is_refused_inside_a_run() {
        let f = fx(true).await;
        let ui = Ui::new();
        let id = hooks_id(&f, "Hooks work in Rotterdam.\n").await;
        let q = memory_ops::test_save_question(
            &f.repo,
            &f.dirs,
            "bot",
            None,
            &form("Where do hooks work?", vec![id]),
            false,
            &ui.audit(),
        )
        .await
        .unwrap();
        assert!(memory_ops::test_failing(&f.repo, "bot", false)
            .await
            .unwrap()
            .is_empty());
        sqlx::query(
            "INSERT INTO memory_test_runs(id, bot_id, phase, created_at) VALUES ('tr1', ?1, 'after', 5)",
        )
        .bind(&f.bot)
        .execute(&f.repo.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO memory_test_results(test_run_id, question_id, layer, pass, graded_on, grader) \
             VALUES ('tr1', ?1, 1, 0, 'answer_only', 'rule')",
        )
        .bind(&q.id)
        .execute(&f.repo.pool)
        .await
        .unwrap();
        let failing = memory_ops::test_failing(&f.repo, "bot", false)
            .await
            .unwrap();
        assert_eq!(failing.len(), 1);
        assert_eq!(failing[0].question_id, q.id);
        assert_eq!(failing[0].text, "Where do hooks work?");
        assert_eq!(failing[0].layer, 1);
        let json = serde_json::to_string(&failing).unwrap();
        assert!(!json.contains("Rotterdam"), "{json}");
        // Inside a run: refused, and nothing of the question leaks into the reason.
        let m = msg(memory_ops::test_failing(&f.repo, "bot", true)
            .await
            .unwrap_err());
        assert!(m.contains("refused inside a run"), "{m}");
        assert!(!m.contains("hooks"), "{m}");
    }

    #[tokio::test]
    async fn desktop_start_due_check_error_does_not_block_startup() {
        let started = std::time::Instant::now();
        let handle = spawn_startup_due_check(async {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            anyhow::bail!("scheduler unreachable")
        });
        // Start-up goes on at once; the check runs in the background.
        assert!(started.elapsed() < std::time::Duration::from_millis(100));
        assert!(!handle.is_finished());
        // Its error is logged only: the task ends without a panic.
        handle.await.unwrap();
    }

    struct Fx {
        root: std::path::PathBuf,
        dirs: Dirs,
        repo: Repo,
        bot: String,
    }
    impl Drop for Fx {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// A temp data dir with one Kronbot (`bot`), on layout 1 or 2.
    async fn fx(layout2: bool) -> Fx {
        let root = std::env::temp_dir().join(format!("kronloop-memcmd-{}", uuid::Uuid::new_v4()));
        let dirs = Dirs {
            data: root.clone(),
            prompts: root.join("prompts"),
            logs: root.join("logs"),
            runs: root.join("runs"),
            backups: root.join("backups"),
            kronbots: root.join("kronbots"),
        };
        dirs.ensure().unwrap();
        let repo = Repo::open_file(&dirs.db_path()).await.unwrap();
        let bot = repo
            .create_kronbot(
                &dirs,
                NewKronbot {
                    name: "Bot".into(),
                    role: "Writer".into(),
                    instructions: "Write clearly.".into(),
                    working_style: String::new(),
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
        let f = Fx {
            root,
            dirs,
            repo,
            bot: bot.id,
        };
        if layout2 {
            upgrade(&f.repo, &f.dirs, "bot", &NoInstaller, rp(), false)
                .await
                .unwrap();
        }
        f
    }

    fn skill(body: &str) -> String {
        format!("---\nid: hooks\nkind: skill\ntitle: Hooks\nrecorded_at: 2026-11-20T09:00:00Z\n---\n{body}")
    }

    fn read(f: &Fx, rel: &str) -> Option<String> {
        std::fs::read_to_string(f.dirs.kronbot_memory_dir(&f.bot).join(rel)).ok()
    }

    async fn saved_rev(f: &Fx, body: &str) -> String {
        let v = save_entity(
            &f.repo,
            &f.dirs,
            "bot",
            "skills/hooks.md",
            &skill(body),
            false,
        )
        .await
        .unwrap();
        v["revision"]["id"].as_str().unwrap().to_string()
    }

    fn msg(e: CoreError) -> String {
        e.to_string()
    }

    #[tokio::test]
    async fn save_entity_writes_owner_revision_and_refuses_over_limit() {
        let f = fx(true).await;
        let v = save_entity(
            &f.repo,
            &f.dirs,
            "bot",
            "skills/hooks.md",
            &skill("Hi.\n"),
            false,
        )
        .await
        .unwrap();
        assert_eq!(v["revision"]["author"], "owner");
        let file = get_entity(&f.repo, &f.dirs, "bot", "skills/hooks.md")
            .await
            .unwrap();
        assert!(file["text"].as_str().unwrap().contains("Hi."));
        let before = read(&f, "skills/hooks.md");
        let err = save_entity(
            &f.repo,
            &f.dirs,
            "bot",
            "skills/hooks.md",
            &skill(&"x".repeat(2_600)),
            false,
        )
        .await
        .unwrap_err();
        assert!(msg(err).contains("at most 2500"));
        let err = save_entity(
            &f.repo,
            &f.dirs,
            "bot",
            "skills/hooks.md",
            "---\nid: x\nbroken\n",
            false,
        )
        .await
        .unwrap_err();
        assert!(msg(err).contains("nothing was changed"));
        assert_eq!(read(&f, "skills/hooks.md"), before);
    }

    #[tokio::test]
    async fn revert_revision_restores_and_reports_conflict() {
        let f = fx(true).await;
        saved_rev(&f, "One.\n").await;
        let two = saved_rev(&f, "Two.\n").await;
        let r = memory_ops::revert_revision(&f.repo, &f.dirs, "bot", &two, false)
            .await
            .unwrap();
        assert_eq!(
            r.source,
            kronloop_core::kronbot::memory::RevisionSource::Revert
        );
        assert!(read(&f, "skills/hooks.md").unwrap().contains("One."));
        saved_rev(&f, "Three.\n").await;
        let err = memory_ops::revert_revision(&f.repo, &f.dirs, "bot", &two, false)
            .await
            .unwrap_err();
        assert!(msg(err).contains("changed since that revision"));
        assert!(read(&f, "skills/hooks.md").unwrap().contains("Three."));
    }

    #[tokio::test]
    async fn trust_revision_clears_label_and_refuses_unknown_id() {
        let f = fx(true).await;
        saved_rev(&f, "Owner.\n").await;
        std::fs::write(
            f.dirs.kronbot_memory_dir(&f.bot).join("skills/hooks.md"),
            skill("By hand.\n"),
        )
        .unwrap();
        let bot = f.repo.get_kronbot(&f.bot).await.unwrap();
        f.repo.commit_hand_edits(&f.dirs, &bot).await.unwrap();
        let review = review_list(&f.repo, "bot").await.unwrap();
        let id = review["revisions"][0]["id"].as_str().unwrap().to_string();
        let r = memory_ops::trust_revision(&f.repo, "bot", &id, false)
            .await
            .unwrap();
        assert!(r.trust_cleared_at.is_some());
        let err = memory_ops::trust_revision(&f.repo, "bot", "nope", false)
            .await
            .unwrap_err();
        assert!(msg(err).contains("no revision"));
    }

    #[tokio::test]
    async fn clear_host_makes_host_known_and_refuses_empty() {
        let f = fx(true).await;
        assert!(memory_ops::clear_host(&f.repo, "bot", "Example.com", false)
            .await
            .unwrap());
        assert!(memory_ops::clear_host(&f.repo, "bot", "  ", false)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn recover_puts_back_and_refuses_while_blocked() {
        use kronloop_core::memory::manifest;
        let f = fx(true).await;
        let rel = "digests/day/2026-11-19.md";
        let path = f.dirs.kronbot_memory_dir(&f.bot).join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "a digest\n").unwrap();
        let m = manifest::open(&f.dirs, &f.bot, "run-x").unwrap();
        let file = f.dirs.kronbot_dir(&f.bot).join("run/run-x/manifest.json");
        let mut capped = m.clone();
        capped.unresolved = vec![rel.to_string()];
        capped.put_back_failures = manifest::MAX_PUT_BACK_FAILURES;
        std::fs::write(&file, serde_json::to_string(&capped).unwrap()).unwrap();
        // Forced failure: a folder where the file belongs.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(recover(&f.repo, &f.dirs, "bot", true).await.is_err());
        let err = recover(&f.repo, &f.dirs, "bot", false).await.unwrap_err();
        assert!(msg(err).contains("put-back failed again for digests/day/2026-11-19.md"));
        std::fs::remove_dir(&path).unwrap();
        let out = recover(&f.repo, &f.dirs, "bot", false).await.unwrap();
        assert_eq!(out[0].put_back, vec![rel.to_string()]);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "a digest\n");
        assert!(manifest::list_open(&f.dirs, &f.bot).unwrap().is_empty());
    }

    #[tokio::test]
    async fn seen_hosts_lists_first_seen_and_refuses_unknown_bot() {
        let f = fx(true).await;
        f.repo
            .note_hosts(
                &f.bot,
                &["evil.example.net".into()],
                Trust::Exposed,
                "rev-1",
            )
            .await
            .unwrap();
        let hosts = memory_ops::seen_hosts(&f.repo, "bot").await.unwrap();
        assert_eq!(hosts.len(), 1);
        assert_eq!(hosts[0].host, "evil.example.net");
        memory_ops::clear_host(&f.repo, "bot", "evil.example.net", false)
            .await
            .unwrap();
        assert!(memory_ops::seen_hosts(&f.repo, "bot")
            .await
            .unwrap()
            .is_empty());
        let err = memory_ops::seen_hosts(&f.repo, "no-such-bot")
            .await
            .unwrap_err();
        assert!(!msg(err).is_empty());
    }

    #[tokio::test]
    async fn add_note_stores_owner_note_and_refuses_over_500() {
        let f = fx(true).await;
        let n = add_note(&f.repo, "bot", "Posts go out at 9.\n", false)
            .await
            .unwrap();
        assert_eq!(n.rank, Rank::Owner);
        assert_eq!(n.text, "Posts go out at 9.");
        assert_eq!(list_notes(&f.repo, "bot", None).await.unwrap().len(), 1);
        assert!(add_note(&f.repo, "bot", &"x".repeat(501), false)
            .await
            .is_err());
        assert_eq!(list_notes(&f.repo, "bot", None).await.unwrap().len(), 1);
    }

    async fn hold(f: &Fx, rel: &str, base: Option<String>, after: &str) -> String {
        f.repo
            .hold(
                ProposalKind::HeldEdit,
                Some(&f.bot),
                json!({"files": [{"path": rel, "after": after}]}),
                BTreeMap::from([(rel.to_string(), base)]),
            )
            .await
            .unwrap()
            .id
    }

    #[tokio::test]
    async fn approve_proposal_applies_and_stale_is_superseded() {
        let f = fx(true).await;
        let after = skill("Approved.\n");
        let p = hold(&f, "skills/new.md", None, &after).await;
        let out = approve_proposal(&f.repo, &f.dirs, &p, false).await.unwrap();
        assert_eq!(out.state, ProposalState::Approved);
        assert_eq!(read(&f, "skills/new.md").as_deref(), Some(after.as_str()));

        let stale = hold(&f, "skills/late.md", None, &skill("Bot.\n")).await;
        std::fs::write(
            f.dirs.kronbot_memory_dir(&f.bot).join("skills/late.md"),
            "mine",
        )
        .unwrap();
        let err = approve_proposal(&f.repo, &f.dirs, &stale, false)
            .await
            .unwrap_err();
        assert!(
            matches!(&err, CoreError::Validation { field, .. } if field == "superseded"),
            "{err:?}"
        );
        assert!(err.to_string().contains("superseded"));
        assert_eq!(read(&f, "skills/late.md").as_deref(), Some("mine"));
        let stored = f.repo.list_proposals(None, None).await.unwrap();
        assert_eq!(
            stored.iter().find(|p| p.id == stale).unwrap().state,
            ProposalState::Superseded
        );
    }

    #[tokio::test]
    async fn reject_proposal_writes_nothing_and_refuses_twice() {
        let f = fx(true).await;
        let p = hold(&f, "skills/new.md", None, &skill("No.\n")).await;
        assert_eq!(
            reject_proposal(&f.repo, &p, false).await.unwrap().state,
            ProposalState::Rejected
        );
        assert_eq!(read(&f, "skills/new.md"), None);
        assert!(reject_proposal(&f.repo, &p, false).await.is_err());
    }

    #[tokio::test]
    async fn owner_profile_save_reads_back_and_refuses_over_1500() {
        let f = fx(false).await;
        let r = save_owner_profile(&f.repo, &f.dirs, "Short sentences.\n", false)
            .await
            .unwrap();
        assert_eq!(r.actor, "gui");
        let shown = owner_profile(&f.repo).await.unwrap();
        assert_eq!(shown["text"], "Short sentences.\n");
        assert!(
            save_owner_profile(&f.repo, &f.dirs, &"x".repeat(1_501), false)
                .await
                .is_err()
        );
        assert_eq!(
            owner_profile(&f.repo).await.unwrap()["text"],
            "Short sentences.\n"
        );
    }

    #[tokio::test]
    async fn upgrade_downgrade_roundtrip_and_refusals() {
        let f = fx(false).await;
        assert_eq!(
            upgrade(&f.repo, &f.dirs, "bot", &NoInstaller, rp(), false)
                .await
                .unwrap()["memory_layout"],
            2
        );
        assert!(
            msg(upgrade(&f.repo, &f.dirs, "bot", &NoInstaller, rp(), false)
                .await
                .unwrap_err())
            .contains("already on layout 2")
        );
        assert_eq!(
            downgrade(&f.repo, &f.dirs, "bot", &NoInstaller, false)
                .await
                .unwrap()["memory_layout"],
            1
        );
        assert!(downgrade(&f.repo, &f.dirs, "bot", &NoInstaller, false)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn set_trust_policy_saves_audits_and_refuses() {
        use kronloop_core::memory::trust::TrustPolicy;
        let f = fx(false).await;
        let ui = Ui::new();
        let policy = |f: &Fx| {
            let repo = f.repo.clone();
            let bot = f.bot.clone();
            async move { repo.memory_settings(&bot).await.unwrap().trust_policy }
        };
        assert_eq!(policy(&f).await, TrustPolicy::Standard);
        // Inside a run and with a bad value: refused, nothing written.
        assert!(
            set_trust_policy(&f.repo, &f.bot, "strict", true, &ui.sink, &ui.ctx)
                .await
                .is_err()
        );
        assert!(
            set_trust_policy(&f.repo, &f.bot, "loose", false, &ui.sink, &ui.ctx)
                .await
                .is_err()
        );
        assert!(
            set_trust_policy(&f.repo, "nope", "strict", false, &ui.sink, &ui.ctx)
                .await
                .is_err()
        );
        assert_eq!(policy(&f).await, TrustPolicy::Standard);
        assert!(ui.rows().is_empty());
        let v = set_trust_policy(&f.repo, &f.bot, "strict", false, &ui.sink, &ui.ctx)
            .await
            .unwrap();
        assert_eq!(v["trust_policy"], "strict");
        assert_eq!(policy(&f).await, TrustPolicy::Strict);
        assert_eq!(ui.rows(), vec![("kronbot_update".to_string(), true)]);
        let detail = ui.sink.events()[0].detail.clone().unwrap();
        assert_eq!(detail["extra"]["fields"], json!(["memory_trust_policy"]));
        // Same value: no second row. The health read shows the policy.
        set_trust_policy(&f.repo, &f.bot, "strict", false, &ui.sink, &ui.ctx)
            .await
            .unwrap();
        assert_eq!(ui.rows().len(), 1);
        let h = health(&f.repo, &f.dirs, Some(&f.bot)).await.unwrap();
        assert_eq!(h[0].trust_policy, "strict");
    }

    #[tokio::test]
    async fn dismiss_legacy_turns_block_off_and_refuses_when_off() {
        let f = fx(false).await;
        let memory_md = f.dirs.kronbot_memory_dir(&f.bot).join("MEMORY.md");
        let long: String = (0..60)
            .map(|i| format!("- fact {i}: posts about hooks do well on weekday mornings\n"))
            .collect();
        std::fs::write(&memory_md, long).unwrap();
        upgrade(&f.repo, &f.dirs, "bot", &NoInstaller, rp(), false)
            .await
            .unwrap();
        assert_eq!(
            dismiss_legacy(&f.repo, "bot", false).await.unwrap()["legacy_block"],
            false
        );
        assert!(dismiss_legacy(&f.repo, "bot", false).await.is_err());
    }

    #[tokio::test]
    async fn quarantine_release_and_already_in_that_state() {
        let f = fx(true).await;
        let b = quarantine(&f.repo, &f.dirs, "bot", None, false, &NoInstaller, false)
            .await
            .unwrap();
        assert!(b.quarantined_at.is_some());
        let h = health(&f.repo, &f.dirs, Some("bot")).await.unwrap();
        assert_eq!(h[0].level, kronloop_core::health::Level::Error);
        assert!(
            quarantine(&f.repo, &f.dirs, "bot", None, false, &NoInstaller, false)
                .await
                .is_err()
        );
        assert!(release(&f.repo, "bot", false)
            .await
            .unwrap()
            .quarantined_at
            .is_none());
        assert!(msg(release(&f.repo, "bot", false).await.unwrap_err()).contains("not quarantined"));
    }

    #[tokio::test]
    async fn quarantine_does_not_wait_for_the_bot_lock() {
        let f = fx(true).await;
        let _lock = match kronloop_core::lock::BotLock::try_acquire(
            &f.dirs,
            &f.bot,
            kronloop_core::lock::LockMode::Exclusive,
        )
        .unwrap()
        {
            kronloop_core::lock::LockAttempt::Acquired(l) => l,
            _ => panic!("busy"),
        };
        let started = std::time::Instant::now();
        let err = quarantine(&f.repo, &f.dirs, "bot", None, false, &NoInstaller, false)
            .await
            .unwrap_err();
        assert!(memory_ops::is_lock_busy(&err), "{err}");
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[tokio::test]
    async fn restore_at_and_undo_and_refuses_before_first_revision() {
        let f = fx(true).await;
        saved_rev(&f, "Early.\n").await;
        tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
        let at = chrono::Utc::now().to_rfc3339();
        tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
        saved_rev(&f, "Late.\n").await;
        let r = restore_at(&f.repo, &f.dirs, "bot", &at, false)
            .await
            .unwrap();
        assert!(read(&f, "skills/hooks.md").unwrap().contains("Early."));
        let undo = r["undo_at"].as_str().unwrap().to_string();
        restore_at(&f.repo, &f.dirs, "bot", &undo, false)
            .await
            .unwrap();
        assert!(read(&f, "skills/hooks.md").unwrap().contains("Late."));
        assert!(
            restore_at(&f.repo, &f.dirs, "bot", "2001-01-01T00:00:00Z", false)
                .await
                .is_err()
        );
        assert!(read(&f, "skills/hooks.md").unwrap().contains("Late."));
    }

    #[tokio::test]
    async fn context_preview_totals_and_refuses_unknown_job() {
        let f = fx(true).await;
        saved_rev(&f, "Hooks.\n").await;
        let v = context_preview(&f.repo, &f.dirs, "bot", None)
            .await
            .unwrap();
        assert!(v["total_chars"].as_u64().unwrap() <= v["budget_chars"].as_u64().unwrap());
        assert!(context_preview(&f.repo, &f.dirs, "bot", Some("nope"))
            .await
            .is_err());
    }

    #[tokio::test]
    async fn every_write_is_refused_inside_a_run() {
        let f = fx(true).await;
        let p = hold(&f, "skills/new.md", None, &skill("x\n")).await;
        let rev = saved_rev(&f, "x\n").await;
        let errs: Vec<CoreError> = vec![
            save_entity(
                &f.repo,
                &f.dirs,
                "bot",
                "skills/hooks.md",
                &skill("y\n"),
                true,
            )
            .await
            .unwrap_err(),
            memory_ops::revert_revision(&f.repo, &f.dirs, "bot", &rev, true)
                .await
                .unwrap_err(),
            memory_ops::trust_revision(&f.repo, "bot", &rev, true)
                .await
                .unwrap_err(),
            memory_ops::clear_host(&f.repo, "bot", "a.com", true)
                .await
                .unwrap_err(),
            add_note(&f.repo, "bot", "x", true).await.unwrap_err(),
            approve_proposal(&f.repo, &f.dirs, &p, true)
                .await
                .unwrap_err(),
            reject_proposal(&f.repo, &p, true).await.unwrap_err(),
            save_owner_profile(&f.repo, &f.dirs, "x", true)
                .await
                .unwrap_err(),
            upgrade(&f.repo, &f.dirs, "bot", &NoInstaller, rp(), true)
                .await
                .unwrap_err(),
            downgrade(&f.repo, &f.dirs, "bot", &NoInstaller, true)
                .await
                .unwrap_err(),
            dismiss_legacy(&f.repo, "bot", true).await.unwrap_err(),
            quarantine(&f.repo, &f.dirs, "bot", None, false, &NoInstaller, true)
                .await
                .unwrap_err(),
            release(&f.repo, "bot", true).await.unwrap_err(),
            restore_at(&f.repo, &f.dirs, "bot", "2026-11-20T00:00:00Z", true)
                .await
                .unwrap_err(),
        ];
        for e in errs {
            assert!(msg(e).contains("refused inside a run"));
        }
        assert!(read(&f, "skills/hooks.md").unwrap().contains("x"));
        assert!(f
            .repo
            .get_kronbot(&f.bot)
            .await
            .unwrap()
            .quarantined_at
            .is_none());
    }

    // ---- run the memory test now; preview tonight's sleep ----

    async fn owner_question(f: &Fx) {
        use kronloop_core::memory::test::{Category, NewQuestion, Origin};
        f.repo
            .store_question(
                &f.bot,
                NewQuestion {
                    category: Category::Abstention,
                    tags: vec![],
                    lang: "en".into(),
                    text: "What is the name of the owner's cat?".into(),
                    answer: "I don't know.".into(),
                    key_terms: vec![],
                    evidence: vec![],
                    origin: Origin::Owner,
                    seeded_kind: None,
                    paraphrase_of: None,
                },
                kronloop_core::memory::sleep::now_ms(),
            )
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn test_run_layer1_now_layer2_started_and_refusals() {
        let f = fx(true).await;
        owner_question(&f).await;
        let ui = Ui::new();
        let runner = FakeRunner::default();
        let kind = kronloop_scheduler::DriverKind::Systemd;
        let audit = ui.audit();
        let run = |layer2: bool, in_run: bool| {
            test_run(
                &f.repo,
                &f.dirs,
                "bot",
                layer2,
                &runner,
                kind,
                rp(),
                in_run,
                &audit,
            )
        };
        // Layer 1: the result now, in this process; nothing started.
        let v = run(false, false).await.unwrap();
        assert_eq!(v["layer"], 1);
        assert_eq!(v["started"], false);
        assert!(v["run_id"].as_str().is_some(), "{v}");
        assert!(runner.calls.lock().unwrap().is_empty());
        // Layer 2: its own unit, back at once.
        let v = run(true, false).await.unwrap();
        assert_eq!(v["started"], true);
        assert!(v["unit"]
            .as_str()
            .unwrap()
            .starts_with("kronloop-test-bot-"));
        {
            let calls = runner.calls.lock().unwrap();
            assert_eq!(calls.len(), 1);
            assert!(calls[0].ends_with(&["--memory-test".to_string(), f.bot.clone()]));
        }
        // Inside a run: refused, both layers.
        for layer2 in [false, true] {
            let err = run(layer2, true).await.unwrap_err();
            assert!(msg(err).contains("refused inside a run"));
        }
        // The upkeep budget used up: layer 2 refused with the reason.
        let now = kronloop_core::memory::sleep::now_ms();
        for i in 1..=4 {
            sqlx::query(
                "INSERT INTO memory_upkeep_invocations(bot_id,kind,reserved_seconds,started_at) \
                 VALUES(?1,'judge',1,?2)",
            )
            .bind(&f.bot)
            .bind(now - i * 60_000)
            .execute(&f.repo.pool)
            .await
            .unwrap();
        }
        let err = run(true, false).await.unwrap_err();
        assert!(msg(err).contains("are used up"));
        assert_eq!(
            runner.calls.lock().unwrap().len(),
            1,
            "nothing more started"
        );
        // Layout 1: refused, nothing started.
        let f1 = fx(false).await;
        for layer2 in [false, true] {
            let err = test_run(
                &f1.repo,
                &f1.dirs,
                "bot",
                layer2,
                &runner,
                kind,
                rp(),
                false,
                &ui.audit(),
            )
            .await
            .unwrap_err();
            assert!(msg(err).contains("upgrade it first"));
        }
        assert_eq!(runner.calls.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn sleep_dry_run_lists_work_starts_nothing_and_refusals() {
        let f = fx(true).await;
        add_note(&f.repo, "bot", "The CI runs on Fridays.", false)
            .await
            .unwrap();
        let v = sleep_dry_run(&f.repo, &f.dirs, "bot", false).await.unwrap();
        assert_eq!(v["needs_model"], true);
        assert_eq!(v["pending_notes"][0]["text"], "The CI runs on Fridays.");
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM memory_consolidations")
            .fetch_one(&f.repo.pool)
            .await
            .unwrap();
        assert_eq!(n, 0, "no sleep row");
        let err = sleep_dry_run(&f.repo, &f.dirs, "bot", true)
            .await
            .unwrap_err();
        assert!(msg(err).contains("refused inside a run"));
        let f1 = fx(false).await;
        let err = sleep_dry_run(&f1.repo, &f1.dirs, "bot", false)
            .await
            .unwrap_err();
        assert!(msg(err).contains("upgrade it first"));
    }
}
