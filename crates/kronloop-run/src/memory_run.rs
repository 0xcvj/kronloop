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
    build_invocation_layout2, forced_read_only, layout2_tools, Invocation, Layout2Input,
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

/// A layout 2 bot: memory on and `memory_layout = 2`.
pub fn is_layout2(bot: &Kronbot) -> bool {
    bot.memory_enabled && bot.memory_layout == 2
}

/// The lock is taken shared when the run cannot write memory: the job reads
/// only, or the runtime is forced read-only.
pub fn reads_only(job: &Job, bot: &Kronbot) -> bool {
    job.memory_access == MemoryAccess::Read || forced_read_only(job, bot)
}

/// Everything the after-run step needs from the before-run step.
pub struct Prepared {
    pub invocation: Invocation,
    manifest: RunManifest,
    context_file: PathBuf,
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

/// Steps 1–5 of the runner sequence. An `Err` means the memory part could
/// not be set up (no manifest or no block); the caller runs without memory.
pub async fn before_spawn(
    repo: &Repo,
    dirs: &Dirs,
    job: &Job,
    bot: &Kronbot,
    run_id: &str,
    task: &str,
    log_path: &Path,
) -> anyhow::Result<Before> {
    let mut lines: Vec<String> = Vec::new();
    // 1. Pin checks.
    let mut pins_ok = true;
    let mut pins_failed = Vec::new();
    let mut pins_passed = Vec::new();
    match repo.verify_pins(dirs, bot).await {
        Ok(report) if report.identity_row_tampered => {
            return Ok(Before::Refuse(format!(
                "run refused: the identity of {} was changed outside Kronloop (identity_row_tampered)",
                bot.name
            )));
        }
        Ok(report) => {
            if report.identity_regenerated {
                lines
                    .push("memory: agent.md differed from the identity and was regenerated".into());
                pins_failed.push(STRIKE_IDENTITY_PIN);
            } else {
                pins_passed.push(STRIKE_IDENTITY_PIN);
            }
            if report.owner_profile_restored {
                lines.push(
                    "memory: the owner profile differed from the approved copy and was restored"
                        .into(),
                );
                pins_failed.push(STRIKE_OWNER_PROFILE_PIN);
            } else {
                pins_passed.push(STRIKE_OWNER_PROFILE_PIN);
            }
        }
        Err(error) => {
            pins_ok = false;
            lines.push(format!(
                "memory: pin check failed, run is not clean: {error}"
            ));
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
    write_lines(log_path, &lines).await;
    lines.clear();

    // 3. The manifest.
    let manifest = manifest::open(dirs, &bot.id, run_id)?;

    // 4. The block, with the real notes file in the rules.
    let memory_dir = dirs.kronbot_memory_dir(&bot.id);
    let run_dir = dirs.kronbot_run_dir(&bot.id, run_id);
    let notes_file = run_dir.join("notes.md");
    let mut ctx = repo.build_context(dirs, bot, Some(job), task).await?;
    ctx.rules = memory_rules(&memory_dir, &notes_file);
    let context_text = ctx.render();
    std::fs::create_dir_all(&run_dir)?;
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&notes_file)?;
    let context_file = run_dir.join("context.md");
    write_private(&context_file, &context_text)?;
    if let Err(error) = repo.record_context(run_id, &ctx).await {
        lines.push(format!("memory: context ledger failed: {error}"));
    }

    // 5. Capabilities, the pin, the invocation.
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
    let policy = match repo.memory_settings(&bot.id).await {
        Ok(settings) => settings.trust_policy,
        Err(error) => {
            lines.push(format!(
                "memory: settings unreadable, using defaults: {error}"
            ));
            TrustPolicy::default()
        }
    };
    let bot_dir = dirs.kronbot_dir(&bot.id);
    let mut caps = RunCapabilities {
        runtime: kronloop_core::kronbot::invocation::effective_runtime(job, Some(bot)).kind,
        allowlist: layout2_tools(job, bot)
            .filter(|tools| !tools.is_empty())
            .cloned(),
        skip_permissions: job.dangerously_skip_permissions,
        cwd: job.cwd.as_ref().map(PathBuf::from),
        added_dirs: vec![memory_dir.clone()],
        pinned_settings: false,
        loaded_external: ctx.loaded_external,
        served_external: false,
    };
    let pin = pin_on && qualifies_for_pin(&caps, &bot_dir);
    let invocation = build_invocation_layout2(Layout2Input {
        job,
        task: task.to_string(),
        bot,
        memory_dir: &memory_dir,
        context_file: &context_file,
        context_text: &context_text,
        pin_settings: pin,
        claude_block_via_file: block_via_file,
    });
    // A failed pin check cannot be shown clean.
    caps.pinned_settings = invocation.pinned_settings && pins_ok;
    let trust = classify(&caps, &bot_dir, policy);
    let read_only = job.memory_access == MemoryAccess::Read || invocation.memory_read_only;
    if read_only {
        lines.push("memory_read_only: this run's memory changes are put back".into());
    }
    write_lines(log_path, &lines).await;

    let primed_skills = ctx
        .primed
        .iter()
        .filter(|p| {
            p.entity_id
                .starts_with(&format!("{}-", Kind::Skill.prefix()))
        })
        .map(|p| p.entity_id.clone())
        .collect();
    Ok(Before::Run(Box::new(Prepared {
        invocation,
        manifest,
        context_file,
        trust,
        read_only,
        pins_failed,
        pins_passed,
        primed_skills,
    })))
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
    let trust = prepared.trust;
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
                manifest: &prepared.manifest,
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
    if let Err(error) = std::fs::remove_file(&prepared.context_file) {
        if error.kind() != std::io::ErrorKind::NotFound {
            fail(&mut lines, "context file", &error);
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
    let installer = NoInstaller;
    let mut struck: Vec<String> = prepared.pins_failed.iter().map(|t| t.to_string()).collect();
    let commit_triggers = [
        STRIKE_RESTORE_FAILED,
        STRIKE_SECRET_AND_NEW_HOST,
        STRIKE_INSTRUCTION_HITS,
    ];
    if let Some(report) = &report {
        if let Some(t) = report.strike.as_deref() {
            if commit_triggers.contains(&t) && !struck.iter().any(|s| s == t) {
                struck.push(t.to_string());
            }
        }
    }
    for trigger in &struck {
        match repo.strike(dirs, &bot.id, trigger, &installer).await {
            Ok(StrikeResult::Quarantined) => lines.push(format!(
                "memory: {} is quarantined (`{trigger}` failed again)",
                bot.name
            )),
            Ok(StrikeResult::Warned) => lines.push(format!(
                "memory: check `{trigger}` failed; a second failure in a row quarantines {}",
                bot.name
            )),
            Err(error) => fail(&mut lines, "strike", &error),
        }
    }
    let mut cleared: Vec<&str> = prepared.pins_passed.clone();
    if report.is_some() {
        cleared.extend(
            commit_triggers
                .iter()
                .copied()
                .filter(|t| !struck.iter().any(|s| s == t)),
        );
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
            let _ = writer.write_line(line.as_bytes(), Stream::Stderr).await;
        }
    }
}
