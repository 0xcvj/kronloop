//! Layout 2 memory around one run (spec §5.1, §6.2, §12.1; plan Task 11).
//!
//! Before the CLI starts: pin checks, recovery of open manifests and hand
//! edits, the run manifest, the memory block in `run/<id>/context.md`, the
//! trust decision and the invocation. After the run: the drop file, the
//! trust label, the commit, digests, skill outcomes, strikes and audit
//! events. Nothing after the run can change its exit code: every error is
//! one line in the run log.
//!
//! Layout 2 bots never go through the layout 1 paths (`ensure_kronbot`,
//! `snapshot`, `commit_memory_changes`): those recreate `MEMORY.md` and
//! `HISTORY.md`.

use crate::log_writer::{Stream, TimestampingWriter};
use kronloop_core::db::Repo;
use kronloop_core::job::{Job, MemoryAccess};
use kronloop_core::kronbot::invocation::{
    build_invocation_layout2, build_invocation_with_hook, effective_runtime, layout2_tools,
    Invocation, Layout2Input,
};
use kronloop_core::kronbot::memory::RevisionSource;
use kronloop_core::kronbot::Kronbot;
use kronloop_core::memory::commit::{
    CommitInput, CommitReport, RunFlag, STRIKE_INSTRUCTION_HITS, STRIKE_RESTORE_FAILED,
    STRIKE_SECRET_AND_NEW_HOST,
};
use kronloop_core::memory::manifest::{self, RunManifest};
use kronloop_core::memory::quarantine::{
    StrikeResult, STRIKE_IDENTITY_PIN, STRIKE_OWNER_PROFILE_PIN,
};
use kronloop_core::memory::rules::memory_rules;
use kronloop_core::memory::trust::{classify, qualifies_for_pin, RunCapabilities, TrustPolicy};
use kronloop_core::memory::usage::Outcome;
use kronloop_core::memory::{Author, Kind, Trust};
use kronloop_core::paths::Dirs;
use kronloop_core::run::Trigger;
use kronloop_core::CoreError;
use std::path::{Path, PathBuf};

/// Settings key: `file` (default) or `arg`.
pub const CLAUDE_BLOCK_VIA_KEY: &str = "memory.claude_block_via";
/// Settings key: `on` (default) or `off`. With `off`, no run is `clean`.
pub const CLAUDE_PIN_SETTINGS_KEY: &str = "memory.claude_pin_settings";

/// A layout 2 bot: memory on and `memory_layout = 2`. In M1 every such run
/// takes the bot lock exclusive, read-only runs included: two runs under a
/// shared lock could undo each other's put-backs or recover a live manifest.
pub fn is_layout2(bot: &Kronbot) -> bool {
    bot.memory_enabled && bot.memory_layout == 2
}

/// Everything the after-run step needs from the before-run step.
pub struct Prepared {
    pub invocation: Invocation,
    /// `None`: no manifest could be opened; the next run's
    /// `commit_hand_edits` checks whatever this run changed.
    manifest: Option<RunManifest>,
    context_file: Option<PathBuf>,
    trust: Trust,
    read_only: bool,
    /// Pin checks that failed this run: struck after the commit, and the
    /// commit holds everything.
    pins_failed: Vec<&'static str>,
    /// Pin checks that passed: their strikes are cleared.
    pins_passed: Vec<&'static str>,
    primed_skills: Vec<String>,
}

pub enum Before {
    Run(Box<Prepared>),
    /// The identity row does not match its pin: no CLI is started.
    Refuse(String),
}

/// What the pin checks found.
struct Pins {
    failed: Vec<&'static str>,
    passed: Vec<&'static str>,
    /// `verify_pins` could not complete: memory is read-only this run.
    error: Option<String>,
}

/// The memory block, written to `run/<id>/context.md`.
struct Block {
    text: String,
    file: PathBuf,
    loaded_external: bool,
    primed_skills: Vec<String>,
}

/// Steps 1–5 of the runner sequence. Never fails: when the manifest or the
/// block cannot be built, the run starts with identity only (see
/// [`fallback`]).
pub async fn before_spawn(
    repo: &Repo,
    dirs: &Dirs,
    job: &Job,
    bot: &Kronbot,
    run_id: &str,
    task: &str,
    log_path: &Path,
) -> Before {
    let mut lines: Vec<String> = Vec::new();
    // 1. Pin checks.
    let mut pins = Pins {
        failed: Vec::new(),
        passed: Vec::new(),
        error: None,
    };
    match repo.verify_pins(dirs, bot).await {
        Ok(report) if report.identity_row_tampered => {
            return Before::Refuse(format!(
                "run refused: the identity of {} was changed outside Kronloop (identity_row_tampered)",
                bot.name
            ));
        }
        Ok(report) => {
            if report.identity_regenerated {
                lines
                    .push("memory: agent.md differed from the identity and was regenerated".into());
                pins.failed.push(STRIKE_IDENTITY_PIN);
            } else {
                pins.passed.push(STRIKE_IDENTITY_PIN);
            }
            if report.owner_profile_restored {
                lines.push(
                    "memory: the owner profile differed from the approved copy and was restored"
                        .into(),
                );
                pins.failed.push(STRIKE_OWNER_PROFILE_PIN);
            } else {
                pins.passed.push(STRIKE_OWNER_PROFILE_PIN);
            }
        }
        Err(error) => {
            // A pin check that could not complete is not a pass: the run
            // starts, but cannot be clean and cannot write memory.
            lines.push(format!(
                "memory: pin check could not complete, memory is read-only for this run: {error}"
            ));
            pins.error = Some(error.to_string());
        }
    }
    // 2. Changes from a crashed run, then hand edits.
    if let Err(error) = repo.recover_open_manifests(dirs, bot).await {
        lines.push(format!(
            "memory: recovering an open manifest failed: {error}"
        ));
    }
    if let Err(error) = repo.commit_hand_edits(dirs, bot).await {
        lines.push(format!("memory: recording hand edits failed: {error}"));
    }

    let policy = policy_or_strict(repo.memory_settings(&bot.id).await, &mut lines);
    let memory_dir = dirs.kronbot_memory_dir(&bot.id);
    let bot_dir = dirs.kronbot_dir(&bot.id);
    let mut caps = RunCapabilities {
        runtime: effective_runtime(job, Some(bot)).kind,
        // An empty allowlist is no allowlist (T8 reads `Some([])` as enforced).
        allowlist: layout2_tools(job, bot)
            .filter(|tools| !tools.is_empty())
            .cloned(),
        skip_permissions: job.dangerously_skip_permissions,
        cwd: job.cwd.as_ref().map(PathBuf::from),
        added_dirs: vec![memory_dir.clone()],
        pinned_settings: false,
        loaded_external: false,
        // M1 has no memory tool yet, so nothing outside was served.
        served_external: false,
    };

    // 3. The manifest. 4. The block, with the real notes file in the rules.
    let manifest = manifest::open(dirs, &bot.id, run_id);
    let block = match &manifest {
        Ok(_) => write_block(repo, dirs, bot, job, run_id, task, &mut lines).await,
        Err(error) => Err(anyhow::anyhow!("manifest: {error}")),
    };
    let (manifest, block) = match (manifest, block) {
        (Ok(manifest), Ok(block)) => (manifest, block),
        (manifest, block) => {
            let error = match (&manifest, block) {
                (Err(error), _) => format!("manifest: {error}"),
                (Ok(_), Err(error)) => error.to_string(),
                (Ok(_), Ok(_)) => unreachable!(),
            };
            let prepared = fallback(
                repo,
                dirs,
                job,
                bot,
                run_id,
                task,
                manifest.ok(),
                classify(&caps, &bot_dir, policy),
                pins,
                &error,
                &mut lines,
            )
            .await;
            write_lines(log_path, &lines).await;
            return Before::Run(Box::new(prepared));
        }
    };

    // 5. Capabilities, the pin, the invocation, the trust label.
    let block_via_file = !matches!(
        repo.settings_get(CLAUDE_BLOCK_VIA_KEY)
            .await
            .ok()
            .flatten()
            .as_deref(),
        Some("arg")
    );
    let pin_on = !matches!(
        repo.settings_get(CLAUDE_PIN_SETTINGS_KEY)
            .await
            .ok()
            .flatten()
            .as_deref(),
        Some("off")
    );
    caps.loaded_external = block.loaded_external;
    // A pin mismatch or an incomplete pin check: never `clean`.
    let pin = pin_on
        && pins.error.is_none()
        && pins.failed.is_empty()
        && qualifies_for_pin(&caps, &bot_dir);
    let ask_hook = crate::ask_hook::job_hook(dirs, job);
    let invocation = build_invocation_layout2(Layout2Input {
        job,
        task: task.to_string(),
        bot,
        memory_dir: &memory_dir,
        context_file: &block.file,
        context_text: &block.text,
        pin_settings: pin,
        claude_block_via_file: block_via_file,
        ask_hook: ask_hook.as_ref(),
    });
    caps.pinned_settings = invocation.pinned_settings;
    let trust = classify(&caps, &bot_dir, policy);
    // Saved before the CLI starts, so recovery after a killed runner finds it.
    if let Err(error) = repo.set_run_trust(run_id, trust.as_str()).await {
        lines.push(format!("memory: saving the trust label failed: {error}"));
    }
    let read_only = job.memory_access == MemoryAccess::Read
        || invocation.memory_read_only
        || pins.error.is_some();
    if read_only {
        lines.push("memory_read_only: this run's memory changes are put back".into());
    }
    write_lines(log_path, &lines).await;
    Before::Run(Box::new(Prepared {
        invocation,
        manifest: Some(manifest),
        context_file: Some(block.file),
        trust,
        read_only,
        pins_failed: pins.failed,
        pins_passed: pins.passed,
        primed_skills: block.primed_skills,
    }))
}

/// The bot's trust policy, or `Strict` when its settings cannot be read:
/// an error never loosens the gate (the default policy is `Standard`).
fn policy_or_strict(
    settings: kronloop_core::CoreResult<kronloop_core::memory::settings::MemorySettings>,
    lines: &mut Vec<String>,
) -> TrustPolicy {
    match settings {
        Ok(settings) => settings.trust_policy,
        Err(error) => {
            lines.push(format!(
                "memory: settings unreadable, using strict: {error}"
            ));
            TrustPolicy::Strict
        }
    }
}

/// Step 4: build the block, point its rules at the real notes file, create
/// `run/<id>/notes.md`, write `context.md` (0600) and record the ledger.
async fn write_block(
    repo: &Repo,
    dirs: &Dirs,
    bot: &Kronbot,
    job: &Job,
    run_id: &str,
    task: &str,
    lines: &mut Vec<String>,
) -> anyhow::Result<Block> {
    let memory_dir = dirs.kronbot_memory_dir(&bot.id);
    let run_dir = dirs.kronbot_run_dir(&bot.id, run_id);
    let notes_file = run_dir.join("notes.md");
    // Test hook (debug builds only, like `KRONLOOP_BOT_LOCK_WAIT_MS`): the
    // block fails after the manifest was opened.
    #[cfg(debug_assertions)]
    if std::env::var_os("KRONLOOP_TEST_FAIL_MEMORY_BLOCK").is_some() {
        anyhow::bail!("test hook: the memory block failed");
    }
    let mut ctx = repo.build_context(dirs, bot, Some(job), task).await?;
    ctx.rules = memory_rules(&memory_dir, &notes_file);
    let text = ctx.render();
    std::fs::create_dir_all(&run_dir)?;
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&notes_file)?;
    let file = run_dir.join("context.md");
    write_private(&file, &text)?;
    if let Err(error) = repo.record_context(run_id, &ctx).await {
        lines.push(format!("memory: context ledger failed: {error}"));
    }
    let skill_prefix = format!("{}-", Kind::Skill.prefix());
    let primed_skills = ctx
        .primed
        .iter()
        .filter(|p| p.entity_id.starts_with(&skill_prefix))
        .map(|p| p.entity_id.clone())
        .collect();
    Ok(Block {
        text,
        file,
        loaded_external: ctx.loaded_external,
        primed_skills,
    })
}

/// The manifest or the block could not be built. The pin strikes are
/// recorded now (and none is cleared); the run starts with identity only
/// and never through the layout 1 memory paths. With a manifest, the
/// after-run commit puts back everything the run wrote (`Read`); without
/// one, the next run's hand-edit check picks up any change.
#[allow(clippy::too_many_arguments)]
async fn fallback(
    repo: &Repo,
    dirs: &Dirs,
    job: &Job,
    bot: &Kronbot,
    run_id: &str,
    task: &str,
    manifest: Option<RunManifest>,
    trust: Trust,
    pins: Pins,
    error: &str,
    lines: &mut Vec<String>,
) -> Prepared {
    record_strikes(repo, dirs, bot, &pins.failed, lines).await;
    if manifest.is_some() {
        lines.push(format!(
            "memory: the memory block could not be built, memory is read-only for this run: {error}"
        ));
    } else {
        lines.push(format!(
            "memory: unavailable for this run, changes will be checked at the next run: {error}"
        ));
    }
    if let Err(error) = repo.set_run_trust(run_id, trust.as_str()).await {
        lines.push(format!("memory: saving the trust label failed: {error}"));
    }
    // Identity only: no memory folder, no contract, no memory block.
    let invocation = build_invocation_with_hook(
        job,
        task.to_string(),
        Some(bot),
        None,
        crate::ask_hook::job_hook(dirs, job).as_ref(),
    );
    // Leave nothing behind from a half-built block.
    let _ = std::fs::remove_file(dirs.kronbot_run_dir(&bot.id, run_id).join("context.md"));
    Prepared {
        invocation,
        manifest,
        context_file: None,
        trust,
        read_only: true,
        pins_failed: Vec::new(),
        pins_passed: Vec::new(),
        primed_skills: Vec::new(),
    }
}

async fn record_strikes(
    repo: &Repo,
    dirs: &Dirs,
    bot: &Kronbot,
    triggers: &[impl AsRef<str>],
    lines: &mut Vec<String>,
) {
    let installer = NoInstaller;
    for trigger in triggers {
        let trigger = trigger.as_ref();
        match repo.strike(dirs, &bot.id, trigger, &installer).await {
            Ok(StrikeResult::Quarantined) => lines.push(format!(
                "memory: {} is quarantined (`{trigger}` failed again)",
                bot.name
            )),
            Ok(StrikeResult::Warned) => lines.push(format!(
                "memory: check `{trigger}` failed; a second failure in a row quarantines {}",
                bot.name
            )),
            Err(error) => lines.push(format!(
                "Kronbot memory bookkeeping failed (strike): {error}"
            )),
        }
    }
}

/// The only `JobInstaller` a run needs: a strike quarantines without
/// stopping jobs, so the scheduler is never touched from inside a run.
struct NoInstaller;

impl kronloop_core::job_install::JobInstaller for NoInstaller {
    fn install(&self, _: &Job, _: &Path) -> anyhow::Result<()> {
        Ok(())
    }
    fn uninstall(&self, _: &str) -> anyhow::Result<()> {
        Ok(())
    }
}

/// Step 6, after `finish_run` and the group stop. Never fails: each error is
/// one line in the run log.
#[allow(clippy::too_many_arguments)]
pub async fn after_run(
    repo: &Repo,
    dirs: &Dirs,
    job: &Job,
    bot: &Kronbot,
    run_id: &str,
    trigger: Trigger,
    exit_code: i32,
    prepared: Prepared,
    log_path: &Path,
) {
    let mut lines: Vec<String> = Vec::new();
    let fail = |lines: &mut Vec<String>, what: &str, error: &dyn std::fmt::Display| {
        lines.push(format!(
            "Kronbot memory bookkeeping failed ({what}): {error}"
        ));
    };
    let Some(manifest) = prepared.manifest.as_ref() else {
        // No manifest: nothing to commit here; the next run's hand-edit
        // check sees what this run changed.
        write_lines(log_path, &lines).await;
        return;
    };
    let trust = prepared.trust;
    // Notes still work on a read-only run (spec §6.5); core files a
    // quarantined bot's notes as `Quarantined` itself.
    if let Err(error) = repo.intake_drop_file(dirs, bot, run_id, trust).await {
        fail(&mut lines, "notes", &error);
    }
    if let Err(error) = repo.set_run_trust(run_id, trust.as_str()).await {
        fail(&mut lines, "trust", &error);
    }
    let report = repo
        .commit_run_changes(
            dirs,
            CommitInput {
                bot,
                manifest,
                run_id: Some(run_id),
                source: RevisionSource::Run,
                author: Author::Bot,
                trust,
                access: if prepared.read_only {
                    MemoryAccess::Read
                } else {
                    MemoryAccess::Write
                },
                orphaned: false,
                hold_all: prepared.pins_failed.first().copied(),
            },
        )
        .await;
    let report = match report {
        Ok(report) => {
            // The commit closes the manifest itself; `Validation` here means
            // unresolved paths, which the next run retries.
            match manifest::mark_committed(dirs, &bot.id, run_id) {
                Ok(()) => {}
                Err(CoreError::Validation { message, .. }) => {
                    lines.push(format!("memory: manifest left open: {message}"))
                }
                Err(error) => fail(&mut lines, "manifest", &error),
            }
            Some(report)
        }
        Err(error) => {
            fail(&mut lines, "commit", &error);
            None
        }
    };
    if let Some(context_file) = &prepared.context_file {
        if let Err(error) = std::fs::remove_file(context_file) {
            if error.kind() != std::io::ErrorKind::NotFound {
                fail(&mut lines, "context file", &error);
            }
        }
    }
    if let Err(error) = repo
        .close_days(dirs, bot, chrono::Utc::now().timestamp_millis())
        .await
    {
        fail(&mut lines, "digests", &error);
    }
    let outcome = match (exit_code, trigger) {
        (0, Trigger::Scheduled) => Some(Outcome::WeakGood),
        (0, _) => None,
        _ => Some(Outcome::Bad),
    };
    if let Some(outcome) = outcome {
        let at = chrono::Utc::now().timestamp_millis();
        for skill in &prepared.primed_skills {
            if let Err(error) = repo.record_skill_outcome(skill, run_id, outcome, at).await {
                fail(&mut lines, "skill outcome", &error);
            }
        }
    }

    // Strikes: the pin report, then the commit's own trigger.
    let mut struck: Vec<&str> = prepared.pins_failed.clone();
    let commit_triggers = [
        STRIKE_RESTORE_FAILED,
        STRIKE_SECRET_AND_NEW_HOST,
        STRIKE_INSTRUCTION_HITS,
    ];
    if let Some(t) = report.as_ref().and_then(|r| r.strike.as_deref()) {
        if let Some(t) = commit_triggers.iter().find(|c| **c == t) {
            if !struck.contains(t) {
                struck.push(t);
            }
        }
    }
    record_strikes(repo, dirs, bot, &struck, &mut lines).await;
    let mut cleared: Vec<&str> = prepared.pins_passed.clone();
    if report.is_some() {
        cleared.extend(commit_triggers.iter().filter(|t| !struck.contains(t)));
    }
    for trigger in cleared {
        if let Err(error) = repo.clear_strikes(&bot.id, trigger).await {
            fail(&mut lines, "strike", &error);
        }
    }

    if let Some(report) = &report {
        if let Err(error) = write_audit(repo, dirs, job, bot, run_id, report) {
            fail(&mut lines, "audit", &error);
        }
    }
    write_lines(log_path, &lines).await;
}

/// `kronbot_memory_changed` per revision and, for each `SecretSuspect`
/// flag, the layout 1 secret warning (`kronbot_memory_secret_suspect`, line
/// numbers only, never the text) for that file.
fn write_audit(
    repo: &Repo,
    dirs: &Dirs,
    job: &Job,
    bot: &Kronbot,
    run_id: &str,
    report: &CommitReport,
) -> anyhow::Result<()> {
    use kronloop_core::audit::{AuditSink, SqliteAuditSink};
    use kronloop_core::kronbot::memory::run_audit_events;
    let sink = SqliteAuditSink::new(repo.pool.clone());
    for event in run_audit_events(&bot.id, &job.id, run_id, &report.revisions, "") {
        sink.record(event)?;
    }
    let memory_dir = dirs.kronbot_memory_dir(&bot.id);
    for flag in &report.flags {
        let RunFlag::SecretSuspect(path) = flag else {
            continue;
        };
        let content = std::fs::read_to_string(memory_dir.join(path)).unwrap_or_default();
        let revision: Vec<_> = report
            .revisions
            .iter()
            .rev()
            .find(|r| r.file == *path)
            .cloned()
            .into_iter()
            .collect();
        for event in run_audit_events(&bot.id, &job.id, run_id, &revision, &content)
            .into_iter()
            .filter(|e| e.action == "kronbot_memory_secret_suspect")
        {
            sink.record(event)?;
        }
    }
    Ok(())
}

/// Spec §7.1: the due check at the end of every run of a layout 2 bot. Only
/// for a bot whose sleep job (`kronloop-sleep-<slug>`) is installed: before
/// that, sleep is not scheduled for it. A due sleep starts as its own unit;
/// the claim decides between this and any other trigger. Called after the
/// bot lock is released. Never fails: an error is one line in the run log.
pub async fn end_of_run_due_check(repo: &Repo, bot: &Kronbot, log_path: &Path) {
    use kronloop_core::job::JobKind;
    let name = format!("kronloop-sleep-{}", bot.slug);
    match repo.get_job_by_name(&name).await {
        Ok(Some(job))
            if job.kind == JobKind::Consolidation
                && job.kronbot_id.as_deref() == Some(bot.id.as_str()) => {}
        _ => return,
    }
    let now = kronloop_core::memory::sleep::now_ms();
    let line = match repo.is_due(bot, now).await {
        Ok(Some(trigger)) => match std::env::current_exe() {
            Ok(runner) => {
                let started = crate::due::start_sleep(
                    &kronloop_scheduler::RealCommandRunner,
                    kronloop_scheduler::DriverKind::current(),
                    &runner,
                    bot,
                    trigger,
                    now,
                );
                if started {
                    format!("memory: {} is due for sleep; started", bot.name)
                } else {
                    format!("memory: {} is due for sleep; the start failed", bot.name)
                }
            }
            Err(error) => format!("memory: sleep start failed: {error}"),
        },
        Ok(None) => return,
        Err(error) => format!("Kronbot memory bookkeeping failed (due check): {error}"),
    };
    write_lines(log_path, &[line]).await;
}

/// `context.md`: readable by this user only (spec §5.1).
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let _ = std::fs::remove_file(path);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(text.as_bytes())
}

pub async fn write_lines(log_path: &Path, lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    if let Ok(mut writer) = TimestampingWriter::open(log_path).await {
        for line in lines {
            let _ = writer.write_line(line.as_bytes(), Stream::Kronloop).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unreadable_settings_fall_back_to_strict() {
        let mut lines = Vec::new();
        let err = CoreError::Validation {
            field: "kronbot".into(),
            message: "database is locked".into(),
        };
        assert_eq!(policy_or_strict(Err(err), &mut lines), TrustPolicy::Strict);
        assert_eq!(lines.len(), 1);
        assert!(
            lines[0].starts_with("memory: settings unreadable, using strict: "),
            "{lines:?}"
        );
        // A readable setting is used as it is.
        let mut lines = Vec::new();
        let ok = kronloop_core::memory::settings::MemorySettings {
            budget_chars: 16_000,
            trust_policy: TrustPolicy::Standard,
            legacy_block: false,
        };
        assert_eq!(policy_or_strict(Ok(ok), &mut lines), TrustPolicy::Standard);
        assert!(lines.is_empty());
    }
}
