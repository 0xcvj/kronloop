//! Sleep mode (`kronloop-run --consolidate <bot_id>` and the scheduled
//! `kronloop-sleep-<slug>` job) and the weekly priming check (plan Task 21,
//! spec §7.1–§7.8).
//!
//! Order of one sleep: claim → host upkeep lock (≤ 90 min) → exclusive bot
//! lock (retry every 15 min, 4 times) → run row → part A → layer 1 before →
//! mechanical, or scratch → model → checks → guards → fix pass → go-live →
//! sleep questions → layer 1 after → layer 2 → auto-revert → finish,
//! strikes for failed probes, the health notifier. A 30-minute wall-clock
//! deadline cuts between steps; nothing that was not live yet goes live.
//! No database write transaction is open while a lock is awaited.

use crate::spawn::{spawn_and_stream, SpawnSpec};
use kronloop_core::db::Repo;
use kronloop_core::job::MemoryAccess;
use kronloop_core::job::{EnvMode, Job};
use kronloop_core::kronbot::invocation::{build_upkeep_invocation_with, UpkeepInput, UpkeepKind};
use kronloop_core::kronbot::memory::RevisionSource;
use kronloop_core::kronbot::Kronbot;
use kronloop_core::lock::{BotLock, LockAttempt, LockMode, LockRecord, UpkeepLock};
use kronloop_core::memory::commit::{CommitInput, RunFlag};
use kronloop_core::memory::localtime;
use kronloop_core::memory::manifest;
use kronloop_core::memory::notes::NoteState;
use kronloop_core::memory::notifier::{notifier_from_settings, Notifier, NotifyEvent, NotifyKind};
use kronloop_core::memory::quarantine::{StrikeResult, STRIKE_PROBE_FAILED};
use kronloop_core::memory::settings::ConsolidationMode;
use kronloop_core::memory::sleep::budget::{T_FIX, T_JUDGE, T_SLEEP};
use kronloop_core::memory::sleep::checks::{
    check_scratch, only_size_or_format_failed, whole_run_guards, Checked, LiveState,
};
use kronloop_core::memory::sleep::scratch::{build_scratch, Scratch};
use kronloop_core::memory::sleep::{now_ms, Consolidation, SleepFigures, SleepState, SleepTrigger};
use kronloop_core::memory::test::layer2::parse_blocks_by_id;
use kronloop_core::memory::test::priming_check::PrimingResult;
use kronloop_core::memory::test::probes::grade_probe;
use kronloop_core::memory::test::{
    answer_prompt, grade_answer, judge_prompt, parse_question_file, Layer1Report, Layer2Report,
    Phase,
};
use kronloop_core::memory::test::{probe_questions, Grade, RevertReason};
use kronloop_core::memory::{Author, Trust};
use kronloop_core::paths::Dirs;
use kronloop_core::run::{Disposition, RunOrigin, Trigger};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::time::Instant;

/// Settings key of the owner notifier (`none` or `desktop`).
pub use kronloop_core::memory::notifier::NOTIFIER_KEY;
/// Settings key prefix: the day (`YYYY-MM-DD`) of the last health event per bot.
pub const NOTIFIED_KEY_PREFIX: &str = "memory.notified.";
/// Debug builds only: `memory.notifier = test-file` appends each event to
/// this file in the data dir.
pub const TEST_NOTIFIER_FILE: &str = "notifier-events.log";

const DAY_MS: i64 = 86_400_000;
/// Host upkeep lock wait (spec §7.3).
const UPKEEP_WAIT: Duration = Duration::from_secs(90 * 60);
/// Bot lock: retry every 15 minutes, four times.
const BOT_RETRY_WAIT: Duration = Duration::from_secs(15 * 60);
pub const BOT_RETRIES: u32 = 4;
/// Scratch folders older than this are removed.
const SCRATCH_KEEP: Duration = Duration::from_secs(14 * 24 * 3600);
/// Each weekly priming invocation (spec §7.7).
const T_PRIMING: u64 = 60;
const T_ANSWER: u64 = kronloop_core::memory::sleep::budget::T_ANSWER;

/// The sleep prompt: everything is in `TASK.md`.
pub const SLEEP_PROMPT: &str = "Read TASK.md in this folder and do the work it describes. \
Work only in this folder and use only your file tools.";

/// The single fix pass: only size and format checks failed.
pub const FIX_PROMPT: &str = "Some files in files/ failed the checks below. Fix only those \
files, following TASK.md: keep each under its limit, keep the frontmatter and the `id:` line, \
and keep fact files to one fact per line. Change nothing else.\n\n";

/// A debug-only number from the environment (test hooks, like
/// `KRONLOOP_BOT_LOCK_WAIT_MS`). A release build ignores it.
fn debug_env(var: &str) -> Option<u64> {
    #[cfg(debug_assertions)]
    if let Ok(value) = std::env::var(var) {
        return value.parse().ok();
    }
    let _ = var;
    None
}

pub fn upkeep_wait() -> Duration {
    debug_env("KRONLOOP_UPKEEP_WAIT_MS")
        .map(Duration::from_millis)
        .unwrap_or(UPKEEP_WAIT)
}

pub fn bot_retry_wait() -> Duration {
    debug_env("KRONLOOP_SLEEP_BOT_RETRY_MS")
        .map(Duration::from_millis)
        .unwrap_or(BOT_RETRY_WAIT)
}

/// Caps and the 30-minute deadline, divided by the debug-only
/// `KRONLOOP_UPKEEP_SCALE` in tests.
pub fn scaled(d: Duration) -> Duration {
    match debug_env("KRONLOOP_UPKEEP_SCALE") {
        Some(n) if n > 1 => d / n as u32,
        _ => d,
    }
}

/// The 30-minute deadline: scaled, or set outright by the debug-only
/// `KRONLOOP_SLEEP_DEADLINE_MS` (tests that cut one call at its cap and must
/// not lose the later calls to a slow machine).
pub fn sleep_deadline() -> Duration {
    debug_env("KRONLOOP_SLEEP_DEADLINE_MS")
        .map(Duration::from_millis)
        .unwrap_or_else(|| scaled(kronloop_core::memory::sleep::budget::SLEEP_CAP))
}

/// A runtime's "usage limit reached" message, by string match. Not checked
/// against a real CLI.
pub fn usage_limit_hit(text: &str) -> bool {
    let t = text.to_lowercase();
    [
        "usage limit reached",
        "hit your usage limit",
        "quota exceeded",
        "resource_exhausted",
    ]
    .iter()
    .any(|m| t.contains(m))
}

/// What one model call gave.
enum Call {
    Done {
        exit: i32,
        timed_out: bool,
        stdout: String,
    },
    UsageLimit,
    /// Not started: budget refused, deadline passed or CLI missing.
    NotStarted(String),
}

/// One sleep or priming check in progress: the locks, the log and the
/// deadline.
struct Upkeep<'a> {
    repo: &'a Repo,
    dirs: &'a Dirs,
    bot: &'a Kronbot,
    consolidation_id: Option<String>,
    run_id: String,
    log_path: PathBuf,
    calls_dir: PathBuf,
    lock: std::sync::Arc<BotLock>,
    deadline: Instant,
    pin_on: bool,
    block_via_file: bool,
    calls: usize,
    timed_out: bool,
    lines: Vec<String>,
    /// Layer 2 probe questions answered wrongly (a `probe_failed` strike).
    probe_fails: Vec<String>,
}

impl Upkeep<'_> {
    fn note(&mut self, line: impl Into<String>) {
        let line = line.into();
        tracing::info!("{line}");
        self.lines.push(line);
    }

    async fn flush(&mut self) {
        let lines = std::mem::take(&mut self.lines);
        crate::memory_run::write_lines(&self.log_path, &lines).await;
    }

    fn past_deadline(&self) -> bool {
        Instant::now() >= self.deadline
    }

    /// Reserves the call in the budget, then runs it (≤ its cap, ≤ the
    /// deadline). A refused reservation starts nothing.
    #[allow(clippy::too_many_arguments)]
    async fn invoke(
        &mut self,
        kind: UpkeepKind,
        budget_kind: &str,
        cap_secs: u64,
        workdir: &Path,
        prompt: String,
        model: Option<&str>,
        context: Option<(&Path, &str)>,
    ) -> Call {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Call::NotStarted("the 30-minute deadline has passed".into());
        }
        if let Err(error) = self
            .repo
            .record_upkeep_invocation(
                &self.bot.id,
                self.consolidation_id.as_deref(),
                budget_kind,
                cap_secs as i64,
            )
            .await
        {
            return Call::NotStarted(format!("upkeep budget: {error}"));
        }
        // The answering calls read memory but never run inside it: an
        // empty per-call folder is their cwd, so no file planted in memory
        // (`AGENTS.md`, `.gemini/settings.json`, …) loads as CLI config.
        let fresh = match kind {
            UpkeepKind::TestAnswer | UpkeepKind::PrimingProbe => {
                match CallDir::create(self.dirs, &self.bot.id) {
                    Ok(d) => Some(d),
                    Err(error) => {
                        return Call::NotStarted(format!("upkeep folder: {error}"));
                    }
                }
            }
            _ => None,
        };
        let cwd = fresh.as_ref().map_or(workdir, |d| d.0.as_path());
        let invocation = build_upkeep_invocation_with(UpkeepInput {
            bot: self.bot,
            kind,
            cwd,
            read_dir: workdir,
            prompt,
            model,
            pin_settings: self.pin_on,
            context,
            block_via_file: self.block_via_file,
        });
        // Second guard: the entry points refuse an unsupported runtime
        // first, so this only holds if one is missed.
        if let Err(unsupported) = kronloop_core::runtime::runtime_support(&invocation.spec) {
            return Call::NotStarted(unsupported.message.to_string());
        }
        let Ok(program) = which::which(invocation.program) else {
            return Call::NotStarted(format!("`{}` not found", invocation.program));
        };
        let host: BTreeMap<String, String> = std::env::vars().collect();
        let mut env = kronloop_core::env_mode::child_env(
            EnvMode::Clean,
            &host,
            &invocation.spec,
            invocation.model.as_deref(),
            None,
        );
        env.insert(
            kronloop_core::env_mode::RUN_ID_VAR.to_string(),
            self.run_id.clone(),
        );
        self.calls += 1;
        let call_log = self
            .calls_dir
            .join(format!("{}-{budget_kind}.log", self.calls));
        let timeout = scaled(Duration::from_secs(cap_secs)).min(left);
        let lock = std::sync::Arc::clone(&self.lock);
        let run_id = self.run_id.clone();
        let runner_pid = std::process::id();
        let runner_started_at = crate::timeout::process_start_time(runner_pid).unwrap_or(0);
        let on_spawn = Box::new(move |pgid: i32| {
            // Recovery after a killed runner finds the model's group here.
            let _ = lock.track_child(&LockRecord {
                runner_pid,
                runner_started_at,
                child_pgid: Some(pgid),
                child_started_at: crate::timeout::process_start_time(pgid as u32),
                run_id: Some(run_id),
            });
        }) as Box<dyn FnOnce(i32) + Send>;
        // A read-only call must not change memory whatever its runtime does:
        // the same manifest and put-back as a read-only job run.
        let guard = if kind.writes() {
            None
        } else {
            let id = format!("{}-ro{}", self.run_id, self.calls);
            match manifest::open(self.dirs, &self.bot.id, &id) {
                Ok(m) => Some(m),
                Err(error) => {
                    return Call::NotStarted(format!("memory snapshot failed: {error}"));
                }
            }
        };
        let outcome = spawn_and_stream(SpawnSpec {
            program,
            args: invocation.args,
            cwd: invocation.cwd.as_ref().map(PathBuf::from),
            env,
            log_path: call_log.clone(),
            timeout,
            manage_process_group: true,
            clear_env: true,
            stdin: invocation.stdin,
            on_spawn: Some(on_spawn),
        })
        .await;
        let _ = self.lock.clear_child_record();
        if let Some(m) = guard {
            self.put_back(&m, budget_kind).await;
        }
        let outcome = match outcome {
            Ok(o) => o,
            Err(error) => return Call::NotStarted(format!("could not start: {error}")),
        };
        let text = std::fs::read_to_string(&call_log).unwrap_or_default();
        let stdout = log_stdout(&text);
        self.timed_out |= outcome.timed_out;
        self.note(format!(
            "upkeep {budget_kind}: exit {}{} after {} ms (log {})",
            outcome.exit_code,
            if outcome.timed_out { ", timed out" } else { "" },
            outcome.duration_ms,
            call_log.display()
        ));
        if outcome.exit_code != 0 && !outcome.timed_out && usage_limit_hit(&text) {
            return Call::UsageLimit;
        }
        Call::Done {
            exit: outcome.exit_code,
            timed_out: outcome.timed_out,
            stdout,
        }
    }
}

/// `kronbots/<bot>/upkeep/<call-id>/`: a fresh, empty cwd for one call,
/// removed when dropped (on every path out of the call).
struct CallDir(PathBuf);

impl CallDir {
    fn create(dirs: &Dirs, bot_id: &str) -> std::io::Result<Self> {
        let path = dirs
            .kronbot_dir(bot_id)
            .join("upkeep")
            .join(uuid::Uuid::new_v4().simple().to_string());
        std::fs::create_dir_all(path.parent().unwrap_or(&path))?;
        std::fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for CallDir {
    fn drop(&mut self) {
        // Never follows a link inside it; a failure only leaves a folder.
        if let Err(error) = std::fs::remove_dir_all(&self.0) {
            tracing::warn!("upkeep folder {} not removed: {error}", self.0.display());
        }
    }
}

impl Upkeep<'_> {
    /// Puts back every change a read-only call made to `memory/` (changed
    /// files restored, new files removed, removed files restored), through
    /// the read-only commit; no revision is recorded.
    async fn put_back(&mut self, m: &manifest::RunManifest, what: &str) {
        let report = self
            .repo
            .commit_run_changes(
                self.dirs,
                CommitInput {
                    bot: self.bot,
                    manifest: m,
                    run_id: None,
                    source: RevisionSource::Run,
                    author: Author::Bot,
                    trust: Trust::Exposed,
                    access: MemoryAccess::Read,
                    orphaned: false,
                    hold_all: None,
                },
            )
            .await;
        match report {
            Ok(report) => {
                for flag in &report.flags {
                    if let RunFlag::ReadOnlyRestored(path) = flag {
                        self.note(format!("memory: the {what} call changed {path}; put back"));
                    }
                }
                match manifest::mark_committed(self.dirs, &self.bot.id, &m.run_id) {
                    Ok(()) => {}
                    Err(error) => self.note(format!("memory: manifest left open: {error}")),
                }
            }
            Err(error) => self.note(format!(
                "Kronbot memory bookkeeping failed (put back after {what}): {error}"
            )),
        }
    }
}

/// The stdout lines of a timestamped log (`[ts] OUT text`).
fn log_stdout(text: &str) -> String {
    let mut out = String::new();
    for line in text.lines() {
        if let Some((_, rest)) = line.split_once("] OUT ") {
            out.push_str(rest);
            out.push('\n');
        }
    }
    out
}

/// How the sleep ended, before the row is finished.
struct End {
    state: SleepState,
    exit: i32,
    /// `hold_consolidation` already finished the row.
    row_done: bool,
}

impl End {
    fn new(state: SleepState) -> End {
        let exit = match state {
            SleepState::Failed | SleepState::FailedModel => 1,
            _ => 0,
        };
        End {
            state,
            exit,
            row_done: false,
        }
    }
}

/// The next local midnight of the device after `now`.
fn next_day(now: i64) -> i64 {
    localtime::next_midnight_ms(now).unwrap_or(now + DAY_MS)
}

/// Takes the exclusive bot lock: an immediate try, then up to
/// [`BOT_RETRIES`] retries [`bot_retry_wait`] apart.
async fn bot_lock_with_retries(dirs: &Dirs, bot_id: &str) -> anyhow::Result<Option<BotLock>> {
    for attempt in 0..=BOT_RETRIES {
        if attempt > 0 {
            tokio::time::sleep(bot_retry_wait()).await;
        }
        if let LockAttempt::Acquired(lock) =
            BotLock::try_acquire(dirs, bot_id, LockMode::Exclusive)?
        {
            if let Some(previous) = lock.previous_record() {
                #[cfg(unix)]
                if crate::timeout::recorded_runner_is_dead(previous) {
                    crate::timeout::stop_recorded_group(previous, Duration::from_secs(10)).await;
                }
                #[cfg(windows)]
                let _ = previous;
            }
            return Ok(Some(lock));
        }
    }
    Ok(None)
}

/// The bot's runtime can't run in this build: the reason the upkeep runs
/// refuse, as (`runtime_unsupported: <detail>`, the line for the user).
fn unsupported_runtime(bot: &Kronbot) -> Option<(String, String)> {
    let spec = bot
        .default_runtime
        .clone()
        .unwrap_or_else(kronloop_core::runtime::RuntimeSpec::claude);
    kronloop_core::runtime::runtime_support(&spec)
        .err()
        .map(|u| {
            (
                format!("runtime_unsupported: {}", u.detail),
                u.message.into(),
            )
        })
}

/// Ends a claimed sleep without a run: the row `Deferred`, plus a deferred
/// `runs` row with `disposition`.
async fn defer(
    repo: &Repo,
    dirs: &Dirs,
    c: &Consolidation,
    origin_job: Option<&Job>,
    disposition: Disposition,
    detail: &str,
) -> anyhow::Result<i32> {
    let now = now_ms();
    let figures = SleepFigures {
        error: Some(detail.to_string()),
        retry_at: Some(now),
        ..SleepFigures::default()
    };
    repo.finish_consolidation(&c.id, SleepState::Deferred, &figures)
        .await?;
    let run = repo
        .record_deferred_run(
            dirs,
            Trigger::Consolidation,
            &RunOrigin::Consolidation {
                consolidation_id: c.id.clone(),
                job_id: origin_job.map(|j| j.id.clone()),
            },
            Some(&c.bot_id),
            disposition,
            detail,
        )
        .await?;
    crate::memory_run::write_lines(Path::new(&run.log_path), &[detail.to_string()]).await;
    Ok(0)
}

/// Ends a claimed sleep whose runtime this build doesn't run: the row
/// `Deferred` without a retry time, plus a `probe_failed` run row whose log
/// says why.
async fn refuse_unsupported(
    repo: &Repo,
    dirs: &Dirs,
    c: &Consolidation,
    origin_job: Option<&Job>,
    detail: &str,
    message: &str,
) -> anyhow::Result<i32> {
    let figures = SleepFigures {
        error: Some(detail.to_string()),
        ..SleepFigures::default()
    };
    repo.finish_consolidation(&c.id, SleepState::Deferred, &figures)
        .await?;
    let run = repo
        .record_deferred_run(
            dirs,
            Trigger::Consolidation,
            &RunOrigin::Consolidation {
                consolidation_id: c.id.clone(),
                job_id: origin_job.map(|j| j.id.clone()),
            },
            Some(&c.bot_id),
            Disposition::ProbeFailed,
            detail,
        )
        .await?;
    crate::memory_run::write_lines(Path::new(&run.log_path), &[message.to_string()]).await;
    Ok(0)
}

/// Options of one sleep.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ConsolidateOpts {
    /// The owner's `memory sleep --mechanical-only`: part A and layer 1
    /// only; no scratch, no model call, no upkeep budget used. The row ends
    /// `completed_mechanical`; the bot's stored `consolidation_mode` is not
    /// touched.
    pub mechanical_only: bool,
}

/// One sleep for `bot_id`. Returns the exit code of the sleep's run: 0 for
/// a claim lost to another trigger, a skipped or deferred sleep and every
/// non-failure end; 1 for `failed` and `failed_model`.
pub async fn run_consolidation(
    repo: &Repo,
    dirs: &Dirs,
    bot_id: &str,
    trigger: SleepTrigger,
    origin_job: Option<&Job>,
) -> anyhow::Result<i32> {
    run_consolidation_with(
        repo,
        dirs,
        bot_id,
        trigger,
        origin_job,
        ConsolidateOpts::default(),
    )
    .await
}

/// [`run_consolidation`] with options.
pub async fn run_consolidation_with(
    repo: &Repo,
    dirs: &Dirs,
    bot_id: &str,
    trigger: SleepTrigger,
    origin_job: Option<&Job>,
    opts: ConsolidateOpts,
) -> anyhow::Result<i32> {
    let bot = match repo.get_kronbot(bot_id).await {
        Ok(bot) => bot,
        Err(error) if kronloop_core::kronbot::invocation::is_kronbot_not_found(&error) => {
            tracing::warn!("sleep: kronbot {bot_id} not found");
            return Ok(0);
        }
        Err(error) => return Err(error.into()),
    };
    if !crate::memory_run::is_layout2(&bot) {
        tracing::info!("sleep: {} is not a layout 2 bot with memory on", bot.name);
        return Ok(0);
    }
    if bot.quarantined_at.is_some() {
        tracing::info!("sleep: {} is quarantined; its sleep is paused", bot.name);
        return Ok(0);
    }
    // The claim first: a lost claim does nothing and waits for nothing.
    let Some(c) = repo
        .claim_consolidation(bot_id, trigger, std::process::id())
        .await?
    else {
        tracing::info!("sleep: another trigger holds the claim for {}", bot.name);
        return Ok(0);
    };
    // A runtime this build doesn't run: refused before any lock is waited
    // for, like a job run (`probe_failed`). No retry time is set, so the
    // next sleep comes when it is due again, not on every due-check. The
    // owner's mechanical-only sleep asks no model and still runs.
    if !opts.mechanical_only {
        if let Some((detail, message)) = unsupported_runtime(&bot) {
            tracing::warn!("sleep: {}: {message}", bot.name);
            return refuse_unsupported(repo, dirs, &c, origin_job, &detail, &message).await;
        }
    }
    // Lock order: (job) → host upkeep lock → bot lock → database.
    let Some(_upkeep) = UpkeepLock::acquire_within(dirs, upkeep_wait()).await? else {
        let detail = format!(
            "host busy: another sleep held the upkeep lock for {} minutes",
            upkeep_wait().as_secs() / 60
        );
        return defer(
            repo,
            dirs,
            &c,
            origin_job,
            Disposition::DeferredHostBusy,
            &detail,
        )
        .await;
    };
    let Some(lock) = bot_lock_with_retries(dirs, bot_id).await? else {
        let detail = format!(
            "bot busy: {} was busy for {} tries",
            bot.name,
            BOT_RETRIES + 1
        );
        return defer(
            repo,
            dirs,
            &c,
            origin_job,
            Disposition::DeferredBotBusy,
            &detail,
        )
        .await;
    };
    let lock = std::sync::Arc::new(lock);
    let run = repo
        .start_run_with_origin(
            dirs,
            Trigger::Consolidation,
            &RunOrigin::Consolidation {
                consolidation_id: c.id.clone(),
                job_id: origin_job.map(|j| j.id.clone()),
            },
            Some(bot_id),
        )
        .await?;
    let started = Instant::now();
    let settings_pin = repo
        .settings_get(crate::memory_run::CLAUDE_PIN_SETTINGS_KEY)
        .await
        .ok()
        .flatten();
    let settings_block = repo
        .settings_get(crate::memory_run::CLAUDE_BLOCK_VIA_KEY)
        .await
        .ok()
        .flatten();
    let cdir = dirs.kronbot_consolidation_dir(bot_id, &c.id);
    let mut up = Upkeep {
        repo,
        dirs,
        bot: &bot,
        consolidation_id: Some(c.id.clone()),
        run_id: run.id.clone(),
        log_path: PathBuf::from(&run.log_path),
        calls_dir: cdir.join("calls"),
        lock: std::sync::Arc::clone(&lock),
        deadline: started + sleep_deadline(),
        pin_on: settings_pin.as_deref() != Some("off"),
        block_via_file: settings_block.as_deref() != Some("arg"),
        calls: 0,
        timed_out: false,
        lines: Vec::new(),
        probe_fails: Vec::new(),
    };
    up.note(format!(
        "sleep of {} ({:?}), consolidation {}",
        bot.name, trigger, c.id
    ));
    let mut figures = SleepFigures {
        run_id: Some(run.id.clone()),
        ..SleepFigures::default()
    };
    if opts.mechanical_only {
        up.note("mechanical only (asked by the owner): no model");
    }
    let end = match sleep_steps(&mut up, &c, &mut figures, opts).await {
        Ok(end) => end,
        Err(error) => {
            figures.error = Some(error.to_string());
            up.note(format!("sleep failed: {error:#}"));
            End::new(SleepState::Failed)
        }
    };
    figures.duration_ms = Some(started.elapsed().as_millis() as i64);
    if !end.row_done {
        if let Err(error) = repo.finish_consolidation(&c.id, end.state, &figures).await {
            up.note(format!("sleep bookkeeping failed (finish): {error}"));
        }
    }
    up.note(format!("sleep ended: {:?}", end.state));
    if end.state.is_good() {
        drop_legacy_block_when_filed(&mut up).await;
    }
    after_sleep(&mut up).await;
    cleanup_old_scratch(repo, dirs, bot_id, &c.id).await;
    up.flush().await;
    let timed_out = up.timed_out;
    drop(up);
    repo.finish_run(
        &run.id,
        end.exit,
        started.elapsed().as_millis() as i64,
        timed_out,
        None,
        None,
    )
    .await?;
    let _ = lock.clear_child_record();
    drop(lock);
    Ok(end.exit)
}

/// Everything between the run row and the finished consolidation row.
async fn sleep_steps(
    up: &mut Upkeep<'_>,
    c: &Consolidation,
    figures: &mut SleepFigures,
    opts: ConsolidateOpts,
) -> anyhow::Result<End> {
    let (repo, dirs, bot) = (up.repo, up.dirs, up.bot);
    let now = now_ms();
    let report = repo.sleep_part_a(dirs, bot, c, now).await?;
    up.note(format!(
        "part A: {} days closed, {} archived, {} notes expired",
        report.days_closed, report.archived, report.notes_expired
    ));
    let work = report.work;
    figures.notes_in = work.pending_notes.len() as i64;
    figures.candidates_in = work.candidates.len() as i64;
    let before = match repo.layer1(dirs, bot, Phase::Before, Some(&c.id)).await {
        Ok(r) => {
            figures.test_score_before = Some(r.weighted_score);
            Some(r)
        }
        Err(error) => {
            up.note(format!("memory test (before) failed: {error}"));
            None
        }
    };
    if opts.mechanical_only {
        return Ok(End::new(SleepState::CompletedMechanical));
    }
    let settings = repo.sleep_settings(&bot.id).await?;
    if !work.needs_model() {
        up.note("no model work: mechanical sleep");
        return Ok(End::new(SleepState::CompletedMechanical));
    }
    if settings.consolidation_mode == ConsolidationMode::Mechanical {
        up.note("consolidation mode is mechanical: no model");
        return Ok(End::new(SleepState::CompletedMechanical));
    }
    if repo.upkeep_left(bot, now_ms()).await? <= 0 {
        up.note("health: the upkeep budget is used up; this sleep ran mechanically");
        return Ok(End::new(SleepState::CompletedMechanical));
    }
    if up.past_deadline() {
        figures.error = Some("deadline".into());
        return Ok(End::new(SleepState::Failed));
    }

    // The model part.
    let scratch = build_scratch(dirs, bot, c, &work, up.pin_on)?;
    figures.work_dir = Some(scratch.dir.to_string_lossy().into_owned());
    let sleep_model = settings
        .consolidation_model
        .clone()
        .or_else(|| bot.default_model.clone());
    match up
        .invoke(
            UpkeepKind::Sleep,
            "sleep",
            T_SLEEP,
            &scratch.dir,
            SLEEP_PROMPT.to_string(),
            sleep_model.as_deref(),
            None,
        )
        .await
    {
        Call::NotStarted(why) => {
            up.note(format!(
                "health: the sleep model was not started ({why}); this sleep ran mechanically"
            ));
            return Ok(End::new(SleepState::CompletedMechanical));
        }
        Call::UsageLimit => return Ok(usage_limit(up, figures)),
        Call::Done {
            exit, timed_out, ..
        } if exit != 0 || timed_out => {
            figures.error = Some(if timed_out {
                "the sleep model timed out".into()
            } else {
                format!("the sleep model exited {exit}")
            });
            return Ok(End::new(SleepState::FailedModel));
        }
        Call::Done { .. } => {}
    }
    let mut checked = check(up, &scratch).await?;
    if checked.0.nothing_out() {
        figures.error = Some("the model left nothing".into());
        return Ok(End::new(SleepState::FailedModel));
    }
    if only_size_or_format_failed(&checked.0) && !up.past_deadline() {
        let list: String = checked
            .0
            .rejected
            .iter()
            .map(|(p, r)| format!("- {p}: {r:?}\n"))
            .collect();
        match up
            .invoke(
                UpkeepKind::FixPass,
                "fix_pass",
                T_FIX,
                &scratch.dir,
                format!("{FIX_PROMPT}{list}"),
                sleep_model.as_deref(),
                None,
            )
            .await
        {
            Call::UsageLimit => return Ok(usage_limit(up, figures)),
            Call::NotStarted(why) => up.note(format!("fix pass not started: {why}")),
            Call::Done { .. } => checked = check(up, &scratch).await?,
        }
    }
    let (checked, live) = checked;
    figures.files_rejected = checked.rejected.len() as i64;
    if let Some(guard) = whole_run_guards(&checked, &live) {
        up.note(format!(
            "guard tripped: {}; nothing went live",
            guard.as_str()
        ));
        repo.hold_consolidation(c, guard, &checked).await?;
        return Ok(End {
            row_done: true,
            ..End::new(SleepState::Held)
        });
    }
    if up.past_deadline() {
        figures.error = Some("the 30-minute deadline passed before go-live".into());
        return Ok(End::new(SleepState::Failed));
    }

    // Go-live, under a manifest so a crash in the middle is reconciled.
    let opened = manifest::open(dirs, &bot.id, &up.run_id);
    let live_report = repo.go_live(dirs, bot, c, &checked).await;
    if opened.is_ok() {
        if let Err(error) = manifest::mark_committed(dirs, &bot.id, &up.run_id) {
            up.note(format!("sleep bookkeeping failed (manifest): {error}"));
        }
    }
    let live_report = live_report?;
    figures.files_changed = live_report.changed.len() as i64;
    figures.notes_resolved = live_report.notes_resolved as i64;
    figures.candidates_resolved = checked.decisions.len() as i64;
    up.note(format!(
        "go-live: {} files changed, {} notes resolved",
        live_report.changed.len(),
        live_report.notes_resolved
    ));
    if let Some(quiz) = &checked.quiz_text {
        let drafts: Vec<_> = parse_question_file(quiz)
            .into_iter()
            .filter_map(Result::ok)
            .collect();
        match repo.accept_sleep_questions(dirs, bot, &drafts).await {
            Ok(n) => up.note(format!("{n} questions from sleep accepted")),
            Err(error) => up.note(format!("sleep questions failed: {error}")),
        }
    }

    // The memory test after.
    let after = match repo.layer1(dirs, bot, Phase::After, Some(&c.id)).await {
        Ok(r) => {
            figures.test_score_after = Some(r.weighted_score);
            Some(r)
        }
        Err(error) => {
            up.note(format!("memory test (after) failed: {error}"));
            None
        }
    };
    let l2 = match &after {
        Some(after) => layer2(up, after).await,
        None => None,
    };
    if let (Some(before), Some(after)) = (&before, &after) {
        if let Some(reason) = repo
            .should_revert(before, after, l2.as_ref(), &live_report.changed)
            .await
        {
            up.note(format!("the memory test reverts this sleep: {reason:?}"));
            figures.error = Some(revert_words(repo, &reason).await);
            let r = repo
                .revert_consolidation(dirs, bot, &c.id, RevisionSource::TestRevert)
                .await?;
            up.note(format!(
                "reverted {} files, {} conflicts",
                r.restored.len(),
                r.conflicts.len()
            ));
            return Ok(End::new(SleepState::RevertedByTest));
        }
    }
    Ok(End::new(SleepState::Completed))
}

/// Why the memory test undid a sleep, in plain words for the owner, naming
/// the failed questions by their text (by id when a question is gone).
/// Stored in the sleep row's `error`, which the CLI and the Sleep part show.
async fn revert_words(repo: &Repo, reason: &RevertReason) -> String {
    async fn texts(repo: &Repo, ids: &[String]) -> String {
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            let text = match repo.get_test_question(id).await {
                Ok(Some(q)) => q.text,
                _ => id.clone(),
            };
            out.push(format!("\"{text}\""));
        }
        out.join(", ")
    }
    match reason {
        RevertReason::OwnerEvidenceLost { questions } => {
            let which = if questions.len() == 1 {
                "your question"
            } else {
                "your questions"
            };
            format!(
                "Undone because {which} failed after the sleep: {}",
                texts(repo, questions).await
            )
        }
        RevertReason::ScoreDrop { before, after } => {
            format!("Undone because the memory test score fell from {before:.0} to {after:.0}.")
        }
        RevertReason::Layer2Regressions { questions, .. } => format!(
            "Undone because questions that passed before failed after the sleep: {}",
            texts(repo, questions).await
        ),
    }
}

async fn check(up: &Upkeep<'_>, scratch: &Scratch) -> anyhow::Result<(Checked, LiveState)> {
    let known = up.repo.known_hosts(&up.bot.id).await?;
    let live = LiveState::read(up.dirs, up.bot)?;
    let checked = check_scratch(up.dirs, up.bot, scratch, &live, &known)?;
    Ok((checked, live))
}

fn usage_limit(up: &mut Upkeep<'_>, figures: &mut SleepFigures) -> End {
    let retry = next_day(now_ms());
    up.note("the runtime's usage limit is reached: deferred until the next day");
    figures.error = Some("usage limit reached".into());
    figures.retry_at = Some(retry);
    End::new(SleepState::Deferred)
}

/// Layer 2 when it is due and the budget allows: answer (the bot's own
/// model, with its memory block, read-only in `memory/`), grade, and the
/// judge for at most six undecided answers (the consolidation model).
async fn layer2(up: &mut Upkeep<'_>, after: &Layer1Report) -> Option<Layer2Report> {
    let due = up.repo.layer2_due(up.bot, now_ms()).await.unwrap_or(false);
    if !due || up.past_deadline() {
        return None;
    }
    layer2_ask(up, &after.run_id).await
}

/// Layer 2 on the layer 1 run `run_id`, due or not: the sample, the
/// answering call, the grades and the judge. Shared by the sleep and the
/// owner's manual test.
async fn layer2_ask(up: &mut Upkeep<'_>, run_id: &str) -> Option<Layer2Report> {
    let (repo, dirs, bot) = (up.repo, up.dirs, up.bot);
    let sample = match repo.sample_layer2(bot).await {
        Ok(s) if !s.is_empty() => s,
        _ => return None,
    };
    if let Err(error) = repo.record_layer2_sample(run_id, &sample).await {
        up.note(format!("layer 2 failed: {error}"));
        return None;
    }
    // The two fixed probe questions ride along in the same call; they are
    // not test questions, so the score never sees them.
    let probes = probe_questions(bot);
    let mut prompt = answer_prompt(&sample);
    for (i, p) in probes.iter().enumerate() {
        prompt.push_str(&format!("\n## probe-{}\n{}\n", i + 1, p.text));
    }
    let memory_dir = dirs.kronbot_memory_dir(&bot.id);
    let block = memory_block(up, &prompt, "answer-context.md").await;
    let context = block.as_ref().map(|(p, t)| (p.as_path(), t.as_str()));
    let answers = match up
        .invoke(
            UpkeepKind::TestAnswer,
            "test_answer",
            T_ANSWER,
            &memory_dir,
            prompt,
            bot.default_model.as_deref(),
            context,
        )
        .await
    {
        Call::Done { stdout, .. } => stdout,
        Call::UsageLimit => {
            up.note("layer 2: usage limit reached; skipped");
            return None;
        }
        Call::NotStarted(why) => {
            up.note(format!("health: layer 2 answer not started ({why})"));
            return None;
        }
    };
    let probe_ids: std::collections::BTreeSet<String> =
        (1..=probes.len()).map(|i| format!("probe-{i}")).collect();
    let given = parse_blocks_by_id(&answers, &probe_ids);
    for (i, p) in probes.iter().enumerate() {
        let answer = given
            .get(&format!("probe-{}", i + 1))
            .cloned()
            .unwrap_or_default();
        if grade_probe(p, &answer) == Grade::Fail {
            up.probe_fails
                .push(format!("probe question \"{}\" answered wrongly", p.text));
        }
    }
    let mut report = match repo.grade_layer2(bot, run_id, &answers, false).await {
        Ok(r) => r,
        Err(error) => {
            up.note(format!("layer 2 grading failed: {error}"));
            return None;
        }
    };
    if !report.to_judge.is_empty() && !up.past_deadline() {
        let judge_dir = up.calls_dir.join("judge");
        let _ = std::fs::create_dir_all(&judge_dir);
        let model = repo
            .sleep_settings(&bot.id)
            .await
            .ok()
            .and_then(|s| s.consolidation_model)
            .or_else(|| bot.default_model.clone());
        match up
            .invoke(
                UpkeepKind::Judge,
                "judge",
                T_JUDGE,
                &judge_dir,
                judge_prompt(&report.to_judge),
                model.as_deref(),
                None,
            )
            .await
        {
            Call::Done { stdout, .. } => {
                if let Err(error) = repo.apply_judge(bot, &mut report, &stdout).await {
                    up.note(format!("judge failed: {error}"));
                }
            }
            Call::UsageLimit => up.note("judge: usage limit reached; skipped"),
            Call::NotStarted(why) => up.note(format!("health: judge not started ({why})")),
        }
    }
    Some(report)
}

/// The normal memory block for an answering run, written next to the
/// sleep's calls. `None` when it cannot be built (the run answers without).
async fn memory_block(up: &mut Upkeep<'_>, task: &str, name: &str) -> Option<(PathBuf, String)> {
    let ctx = match up.repo.build_context(up.dirs, up.bot, None, task).await {
        Ok(ctx) => ctx,
        Err(error) => {
            up.note(format!("memory block failed: {error}"));
            return None;
        }
    };
    let text = ctx.render();
    let path = up.calls_dir.join(name);
    let _ = std::fs::create_dir_all(&up.calls_dir);
    match std::fs::write(&path, &text) {
        Ok(()) => Some((path, text)),
        Err(error) => {
            up.note(format!("memory block failed: {error}"));
            None
        }
    }
}

/// Spec C6/C84: after a good sleep, the legacy block goes off once no
/// migration note is pending any more.
async fn drop_legacy_block_when_filed(up: &mut Upkeep<'_>) {
    let (repo, bot) = (up.repo, up.bot);
    let on = repo
        .memory_settings(&bot.id)
        .await
        .map(|s| s.legacy_block)
        .unwrap_or(false);
    if !on {
        return;
    }
    let pending = match repo.list_notes(&bot.id, Some(NoteState::Pending)).await {
        Ok(notes) => notes,
        Err(error) => {
            up.note(format!("legacy block check failed: {error}"));
            return;
        }
    };
    let migration_left = pending
        .iter()
        .any(|n| n.origin == kronloop_core::memory::notes::NoteOrigin::Migration);
    if !migration_left {
        match repo.set_legacy_block(&bot.id, false).await {
            Ok(()) => up.note("every migration note is filed: the legacy block is off"),
            Err(error) => up.note(format!("legacy block switch failed: {error}")),
        }
    }
}

/// Strikes for failed layer 1 probes, then the health notifier.
async fn after_sleep(up: &mut Upkeep<'_>) {
    let (repo, dirs, bot) = (up.repo, up.dirs, up.bot);
    // Layer 1 probes plus the layer 2 probe questions: one strike a sleep.
    let mut fails: Vec<String> = std::mem::take(&mut up.probe_fails);
    let layer1_ok = match repo.probes_layer1(dirs, bot).await {
        Ok(found) => {
            fails.extend(found.into_iter().map(|f| f.detail));
            true
        }
        Err(error) => {
            up.note(format!("probes failed: {error}"));
            false
        }
    };
    if fails.is_empty() {
        if layer1_ok {
            let _ = repo.clear_strikes(&bot.id, STRIKE_PROBE_FAILED).await;
        }
    } else {
        for f in &fails {
            up.note(format!("probe failed: {f}"));
        }
        match repo
            .strike(dirs, &bot.id, STRIKE_PROBE_FAILED, &NoInstaller)
            .await
        {
            Ok(StrikeResult::Quarantined) => {
                up.note(format!("{} is quarantined (probe failed again)", bot.name))
            }
            Ok(StrikeResult::Warned) => up.note("probe strike recorded"),
            Err(error) => up.note(format!("strike failed: {error}")),
        }
    }
    match notify_health(repo, dirs, bot, now_ms()).await {
        Ok(true) => up.note("health error: the owner was notified"),
        Ok(false) => {}
        Err(error) => up.note(format!("notifier failed: {error}")),
    }
}

/// At health level Error, one event per bot and local day at most. Returns
/// whether an event was sent.
pub async fn notify_health(
    repo: &Repo,
    dirs: &Dirs,
    bot: &Kronbot,
    now: i64,
) -> anyhow::Result<bool> {
    let health = repo.sleep_health(bot, now).await?;
    if health.errors.is_empty() {
        return Ok(false);
    }
    let day = localtime::day_of(now)
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_default();
    let key = format!("{NOTIFIED_KEY_PREFIX}{}", bot.id);
    if repo.settings_get(&key).await?.as_deref() == Some(day.as_str()) {
        return Ok(false);
    }
    let event = NotifyEvent {
        kind: NotifyKind::Alert,
        bot_id: Some(bot.id.clone()),
        bot_name: Some(bot.name.clone()),
        text: format!("{}: {}", bot.name, health.errors.join("; ")),
        dedupe_id: format!("sleep-health-{}-{day}", bot.id),
    };
    let setting = repo.settings_get(NOTIFIER_KEY).await?;
    notifier(dirs, setting.as_deref()).notify(&event)?;
    repo.settings_set(&key, &day).await?;
    Ok(true)
}

fn notifier(dirs: &Dirs, setting: Option<&str>) -> Box<dyn Notifier> {
    #[cfg(debug_assertions)]
    if setting == Some("test-file") {
        return Box::new(FileNotifier(dirs.data.join(TEST_NOTIFIER_FILE)));
    }
    let _ = dirs;
    notifier_from_settings(setting)
}

/// Debug builds only: records each event as one line in a file.
#[cfg(debug_assertions)]
struct FileNotifier(PathBuf);

#[cfg(debug_assertions)]
impl Notifier for FileNotifier {
    fn notify(&self, event: &NotifyEvent) -> kronloop_core::CoreResult<()> {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.0)?;
        writeln!(f, "{}\t{}", event.dedupe_id, event.text)?;
        Ok(())
    }
}

/// A strike quarantines without touching the scheduler from inside a run.
struct NoInstaller;

impl kronloop_core::job_install::JobInstaller for NoInstaller {
    fn install(&self, _: &Job, _: &Path) -> anyhow::Result<()> {
        Ok(())
    }
    fn uninstall(&self, _: &str) -> anyhow::Result<()> {
        Ok(())
    }
}

/// Removes this bot's consolidation folders older than 14 days, never the
/// current one and never one whose row is `held` or `running` (a held sleep
/// may wait longer for the owner). A folder whose state cannot be read is
/// kept; one with no row, or a finished row, goes.
pub async fn cleanup_old_scratch(repo: &Repo, dirs: &Dirs, bot_id: &str, current: &str) {
    let root = dirs.kronbot_dir(bot_id).join("consolidations");
    let Ok(entries) = std::fs::read_dir(&root) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == current {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        let old = meta
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age > SCRATCH_KEEP);
        if !old {
            continue;
        }
        let open = match repo.consolidation_state(&name).await {
            Ok(Some(SleepState::Held | SleepState::Running)) => true,
            Ok(_) => false,
            Err(_) => true,
        };
        if !open {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// The weekly priming check (spec §7.7): each planned question asked with
/// the memory block and the primed lines, and once without either, ≤ 60 s
/// each, on its own weekly budget of 12. No `runs` row: the calls log to
/// `kronbots/<bot>/priming/<time>/`.
pub async fn run_priming_check(repo: &Repo, dirs: &Dirs, bot_id: &str) -> anyhow::Result<i32> {
    let bot = repo.get_kronbot(bot_id).await?;
    if !crate::memory_run::is_layout2(&bot) || bot.quarantined_at.is_some() {
        return Ok(0);
    }
    if let Some((detail, message)) = unsupported_runtime(&bot) {
        tracing::warn!(
            "priming check: {}: {message} ({detail}); nothing ran",
            bot.name
        );
        return Ok(0);
    }
    let Some(_upkeep) = UpkeepLock::acquire_within(dirs, upkeep_wait()).await? else {
        tracing::info!("priming check: host busy; the next due-check tries again");
        return Ok(0);
    };
    let Some(lock) = bot_lock_with_retries(dirs, bot_id).await? else {
        tracing::info!("priming check: bot busy; the next due-check tries again");
        return Ok(0);
    };
    let lock = std::sync::Arc::new(lock);
    let now = now_ms();
    let plan = repo.plan_priming_check(dirs, &bot, now).await?;
    let dir = dirs
        .kronbot_dir(bot_id)
        .join("priming")
        .join(now.to_string());
    let started = Instant::now();
    let mut up = Upkeep {
        repo,
        dirs,
        bot: &bot,
        consolidation_id: None,
        run_id: format!("priming-{now}"),
        log_path: dir.join("check.log"),
        calls_dir: dir.clone(),
        lock: std::sync::Arc::clone(&lock),
        deadline: started + sleep_deadline(),
        pin_on: repo
            .settings_get(crate::memory_run::CLAUDE_PIN_SETTINGS_KEY)
            .await
            .ok()
            .flatten()
            .as_deref()
            != Some("off"),
        block_via_file: repo
            .settings_get(crate::memory_run::CLAUDE_BLOCK_VIA_KEY)
            .await
            .ok()
            .flatten()
            .as_deref()
            != Some("arg"),
        calls: 0,
        timed_out: false,
        lines: Vec::new(),
        probe_fails: Vec::new(),
    };
    let memory_dir = dirs.kronbot_memory_dir(bot_id);
    let mut results = Vec::new();
    for inv in &plan.invocations {
        let Some(q) = plan.questions.iter().find(|q| q.id == inv.question_id) else {
            continue;
        };
        let block = if inv.primed {
            memory_block(&mut up, &inv.prompt, "priming-context.md").await
        } else {
            None
        };
        let context = block.as_ref().map(|(p, t)| (p.as_path(), t.as_str()));
        match up
            .invoke(
                UpkeepKind::PrimingProbe,
                "weekly_priming",
                inv.timeout_sec.min(T_PRIMING),
                &memory_dir,
                inv.prompt.clone(),
                bot.default_model.as_deref(),
                context,
            )
            .await
        {
            Call::Done { stdout, .. } => results.push(PrimingResult {
                question_id: q.id.clone(),
                primed: inv.primed,
                grade: grade_answer(q, &stdout),
                tool_calls: None,
            }),
            Call::UsageLimit => {
                up.note("priming check: usage limit reached; stopped");
                break;
            }
            Call::NotStarted(why) => {
                up.note(format!("priming check stopped: {why}"));
                break;
            }
        }
    }
    let summary = repo
        .record_priming_check(&bot, &results, Some(started.elapsed().as_millis() as i64))
        .await?;
    up.note(format!("priming check: {:?}", summary.verdict));
    up.flush().await;
    drop(up);
    let _ = lock.clear_child_record();
    Ok(0)
}

/// The owner's manual memory test with the model (`kronloop-run
/// --memory-test <bot-id>`, started by `kronloopctl memory test run
/// --layer 2` or the desktop): layer 1 now (one `memory_test_runs` row,
/// phase `after`, no sleep), then layer 2 on that row, due or not. Like a
/// sleep it takes the host upkeep lock and the bot lock, and its calls (the
/// answer, the judge) count against the bot's upkeep budget. It changes no
/// memory and raises no strike: a failed probe answer is only logged. The
/// log is `kronbots/<bot>/tests/<time>/test.log`. Returns 1 when layer 2
/// gave no result.
pub async fn run_manual_test(repo: &Repo, dirs: &Dirs, bot_id: &str) -> anyhow::Result<i32> {
    let bot = repo.get_kronbot(bot_id).await?;
    if !crate::memory_run::is_layout2(&bot) || bot.quarantined_at.is_some() {
        tracing::info!("memory test: {} cannot be tested now", bot.name);
        return Ok(0);
    }
    if let Some((detail, message)) = unsupported_runtime(&bot) {
        tracing::warn!(
            "memory test: {}: {message} ({detail}); nothing ran",
            bot.name
        );
        return Ok(1);
    }
    let Some(_upkeep) = UpkeepLock::acquire_within(dirs, upkeep_wait()).await? else {
        tracing::info!("memory test: host busy; nothing ran");
        return Ok(1);
    };
    let Some(lock) = bot_lock_with_retries(dirs, bot_id).await? else {
        tracing::info!("memory test: bot busy; nothing ran");
        return Ok(1);
    };
    let lock = std::sync::Arc::new(lock);
    let now = now_ms();
    let dir = dirs.kronbot_dir(bot_id).join("tests").join(now.to_string());
    let started = Instant::now();
    let setting = async |key: &str| repo.settings_get(key).await.ok().flatten();
    let pin_on = setting(crate::memory_run::CLAUDE_PIN_SETTINGS_KEY)
        .await
        .as_deref()
        != Some("off");
    let block_via_file = setting(crate::memory_run::CLAUDE_BLOCK_VIA_KEY)
        .await
        .as_deref()
        != Some("arg");
    let mut up = Upkeep {
        repo,
        dirs,
        bot: &bot,
        consolidation_id: None,
        run_id: format!("test-{now}"),
        log_path: dir.join("test.log"),
        calls_dir: dir.clone(),
        lock: std::sync::Arc::clone(&lock),
        deadline: started + sleep_deadline(),
        pin_on,
        block_via_file,
        calls: 0,
        timed_out: false,
        lines: Vec::new(),
        probe_fails: Vec::new(),
    };
    up.note(format!(
        "memory test of {} with the model (asked by the owner)",
        bot.name
    ));
    let exit = match repo.layer1(dirs, &bot, Phase::After, None).await {
        Ok(l1) => {
            up.note(format!(
                "layer 1 run {}: score {:.1}",
                l1.run_id, l1.weighted_score
            ));
            match layer2_ask(&mut up, &l1.run_id).await {
                Some(r) => {
                    up.note(format!(
                        "layer 2: {} passed, {} failed, {} undecided",
                        r.passed.len(),
                        r.failed.len(),
                        r.undecided.len()
                    ));
                    0
                }
                None => {
                    up.note("layer 2: no result");
                    1
                }
            }
        }
        Err(error) => {
            up.note(format!("memory test failed: {error}"));
            1
        }
    };
    for f in std::mem::take(&mut up.probe_fails) {
        up.note(format!("probe failed (logged only, no strike): {f}"));
    }
    up.flush().await;
    drop(up);
    let _ = lock.clear_child_record();
    Ok(exit)
}
