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
use kronloop_core::memory::{limits, Author, Rank, Trust};
use kronloop_core::paths::Dirs;
use kronloop_core::{CoreError, CoreResult};
use serde_json::{json, Value};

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

pub(crate) async fn list_notes(repo: &Repo, bot: &str, state: Option<&str>) -> CoreResult<Vec<Note>> {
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
    repo.memory_health(dirs, bot_id.as_deref(), chrono::Utc::now().timestamp_millis())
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

/// A stale proposal comes back with state `superseded` (nothing written).
pub(crate) async fn approve_proposal(
    repo: &Repo,
    dirs: &Dirs,
    id: &str,
    in_run: bool,
) -> CoreResult<Proposal> {
    memory_ops::refuse_in_run(in_run, "approving a proposal")?;
    repo.approve_proposal(dirs, id, "gui").await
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

pub(crate) async fn upgrade(repo: &Repo, dirs: &Dirs, bot: &str, in_run: bool) -> CoreResult<Value> {
    memory_ops::refuse_in_run(in_run, "upgrading memory")?;
    let bot = memory_ops::bot(repo, bot).await?;
    let report = repo.upgrade_to_layout2(dirs, &bot).await?;
    let after = repo.get_kronbot(&bot.id).await?;
    Ok(json!({ "memory_layout": after.memory_layout, "report": report }))
}

pub(crate) async fn downgrade(repo: &Repo, dirs: &Dirs, bot: &str, in_run: bool) -> CoreResult<Value> {
    memory_ops::refuse_in_run(in_run, "downgrading memory")?;
    let bot = memory_ops::bot(repo, bot).await?;
    repo.downgrade_to_layout1(dirs, &bot).await?;
    let after = repo.get_kronbot(&bot.id).await?;
    Ok(json!({ "memory_layout": after.memory_layout }))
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
pub async fn memory_list_entities(state: tauri::State<'_, AppState>, bot: String) -> Res<Vec<Value>> {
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
pub async fn memory_related(state: tauri::State<'_, AppState>, bot: String, id: String) -> Res<Value> {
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

#[tauri::command]
pub async fn memory_list_notes(
    state: tauri::State<'_, AppState>,
    bot: String,
    note_state: Option<String>,
) -> Res<Vec<Note>> {
    api(list_notes(&state.repo, &bot, note_state.as_deref()).await)
}

#[tauri::command]
pub async fn memory_add_note(state: tauri::State<'_, AppState>, bot: String, text: String) -> Res<Note> {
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
pub async fn memory_approve_proposal(state: tauri::State<'_, AppState>, id: String) -> Res<Proposal> {
    api(approve_proposal(&state.repo, &state.dirs, &id, in_run()).await)
}

#[tauri::command]
pub async fn memory_reject_proposal(state: tauri::State<'_, AppState>, id: String) -> Res<Proposal> {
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
    api(upgrade(&state.repo, &state.dirs, &bot, in_run()).await)
}

#[tauri::command]
pub async fn memory_downgrade(state: tauri::State<'_, AppState>, bot: String) -> Res<Value> {
    api(downgrade(&state.repo, &state.dirs, &bot, in_run()).await)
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
pub async fn memory_restore_at(state: tauri::State<'_, AppState>, bot: String, at: String) -> Res<Value> {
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
