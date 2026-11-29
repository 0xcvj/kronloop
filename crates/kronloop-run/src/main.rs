use kronloop_run::{
    ask_hook, ask_watch, boot_wait, box_probe, consolidate, due, hook, lock, log_writer,
    memory_run, run_end, spawn, timeout,
};

use anyhow::{Context, Result};
use kronloop_core::{db::Repo, paths::Dirs, run::Trigger};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

const EXIT_DB_UNAVAILABLE: u8 = 1;
const EXIT_JOB_NOT_FOUND: u8 = 2;
const EXIT_PROMPT_MISSING: u8 = 3;
#[allow(dead_code)]
const EXIT_LOG_UNWRITABLE: u8 = 4;
const EXIT_ALREADY_RUNNING: u8 = 5;
/// Layout 2: the identity row does not match its pin; no CLI was started.
const EXIT_IDENTITY_REFUSED: u8 = 6;
/// `--preallow` refused (started inside a run, or a request that cannot be
/// allowed once); no run row was written.
const EXIT_PREALLOW_REFUSED: u8 = 7;
const EXIT_CLAUDE_NOT_FOUND: u8 = 127;

fn usage() -> ! {
    eprintln!(
        "usage: kronloop-run <job-name> [--preallow <ask-id>]\n       \
         kronloop-run --job-id <uuid> [--preallow <ask-id>]\n       \
         kronloop-run --ask-first\n       \
         kronloop-run --record-failure <unit-prefix>\n       \
         kronloop-run --consolidate <bot-id> [--trigger schedule|due_check|size|manual] [--mechanical-only]\n       \
         kronloop-run --due-check\n       \
         kronloop-run --priming-check <bot-id>\n       \
         kronloop-run --memory-test <bot-id>"
    );
    std::process::exit(64);
}

/// How the job to run is identified on the command line.
#[derive(Debug, Clone, PartialEq, Eq)]
enum JobSelector {
    Name(String),
    Id(String),
}

impl JobSelector {
    fn ident(&self) -> &str {
        match self {
            JobSelector::Name(s) | JobSelector::Id(s) => s,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Mode {
    /// A job run; the second field is `--preallow <ask-id>` ("Run again,
    /// allow this once", spec §4.6).
    Run(JobSelector, Option<String>),
    /// Claude Code's `PreToolUse` hook of an ask-first run (stdin: the call).
    AskFirst,
    /// Invoked by the systemd `OnFailure=kronloop-failure@%p.service` handler
    /// with the failed unit's prefix name; records a failed run row when the
    /// runner itself never got to (e.g. 203/EXEC).
    RecordFailure(String),
    /// One sleep for a bot (started by a due-check, the end-of-run check
    /// or by hand).
    /// The bool is `--mechanical-only`: part A and layer 1, no model.
    Consolidate(String, kronloop_core::memory::sleep::SleepTrigger, bool),
    /// The 15-minute due-check.
    DueCheck,
    /// The weekly priming check for a bot.
    PrimingCheck(String),
    /// The owner's memory test with the model (layers 1 and 2) for a bot.
    MemoryTest(String),
}

fn parse_cli(args: &[String]) -> Option<Mode> {
    match args {
        [name] if !name.starts_with('-') => Some(Mode::Run(JobSelector::Name(name.clone()), None)),
        [name, flag, ask] if !name.starts_with('-') && flag == "--preallow" && !ask.is_empty() => {
            Some(Mode::Run(
                JobSelector::Name(name.clone()),
                Some(ask.clone()),
            ))
        }
        [flag, id] if flag == "--job-id" => Some(Mode::Run(JobSelector::Id(id.clone()), None)),
        [flag, id, pre, ask] if flag == "--job-id" && pre == "--preallow" && !ask.is_empty() => {
            Some(Mode::Run(JobSelector::Id(id.clone()), Some(ask.clone())))
        }
        [flag] if flag == "--ask-first" => Some(Mode::AskFirst),
        [flag, unit] if flag == "--record-failure" => Some(Mode::RecordFailure(unit.clone())),
        [flag, bot, rest @ ..] if flag == "--consolidate" && !bot.starts_with('-') => {
            let mut trigger = kronloop_core::memory::sleep::SleepTrigger::Manual;
            let mut mechanical_only = false;
            let mut seen_trigger = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--trigger" if !seen_trigger && i + 1 < rest.len() => {
                        trigger = due::parse_trigger(&rest[i + 1])?;
                        seen_trigger = true;
                        i += 2;
                    }
                    "--mechanical-only" if !mechanical_only => {
                        mechanical_only = true;
                        i += 1;
                    }
                    _ => return None,
                }
            }
            Some(Mode::Consolidate(bot.clone(), trigger, mechanical_only))
        }
        [flag] if flag == "--due-check" => Some(Mode::DueCheck),
        [flag, bot] if flag == "--priming-check" && !bot.starts_with('-') => {
            Some(Mode::PrimingCheck(bot.clone()))
        }
        [flag, bot] if flag == "--memory-test" && !bot.starts_with('-') => {
            Some(Mode::MemoryTest(bot.clone()))
        }
        _ => None,
    }
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "kronloop_run=info".into()),
        )
        .with_writer(std::io::stderr)
        .init();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(mode) = parse_cli(&args) else {
        usage();
    };

    let result = match &mode {
        Mode::Run(selector, preallow) => run(selector, preallow.as_deref()).await,
        Mode::AskFirst => Ok(ask_hook::run_mode().await),
        Mode::RecordFailure(unit) => record_failure(unit).await,
        Mode::Consolidate(bot, trigger, mechanical_only) => {
            upkeep_mode(|repo, dirs| async move {
                let opts = consolidate::ConsolidateOpts {
                    mechanical_only: *mechanical_only,
                };
                consolidate::run_consolidation_with(&repo, &dirs, bot, *trigger, None, opts).await
            })
            .await
        }
        Mode::DueCheck => {
            upkeep_mode(|repo, dirs| async move {
                let runner = std::env::current_exe().context("runner path")?;
                let now = kronloop_core::memory::sleep::now_ms();
                due::run_due_check(&repo, &dirs, &runner, now).await?;
                Ok(0)
            })
            .await
        }
        Mode::PrimingCheck(bot) => {
            upkeep_mode(|repo, dirs| async move {
                consolidate::run_priming_check(&repo, &dirs, bot).await
            })
            .await
        }
        Mode::MemoryTest(bot) => {
            upkeep_mode(|repo, dirs| async move {
                consolidate::run_manual_test(&repo, &dirs, bot).await
            })
            .await
        }
    };
    match result {
        Ok(code) => ExitCode::from(code as u8),
        Err(e) => {
            eprintln!("kronloop-run error: {e:#}");
            ExitCode::from(101)
        }
    }
}

/// Opens the data dir and the database for a mode without a job.
async fn upkeep_mode<F, Fut>(f: F) -> Result<i32>
where
    F: FnOnce(Repo, Dirs) -> Fut,
    Fut: std::future::Future<Output = Result<i32>>,
{
    let dirs = Dirs::resolve().context("resolve data dir")?;
    dirs.ensure().context("create data dirs")?;
    let repo = match tokio::time::timeout(Duration::from_secs(5), Repo::open_file(&dirs.db_path()))
        .await
    {
        Ok(Ok(r)) => r,
        _ => return Ok(EXIT_DB_UNAVAILABLE as i32),
    };
    f(repo, dirs).await
}

/// System jobs (`kind = consolidation | due_check`) have no prompt file:
/// they dispatch here, under the job lock, before the prompt-file check.
async fn run_system_job(
    repo: &Repo,
    dirs: &Dirs,
    job: &kronloop_core::job::Job,
) -> Result<Option<i32>> {
    use kronloop_core::job::JobKind;
    if !matches!(job.kind, JobKind::Consolidation | JobKind::DueCheck) {
        return Ok(None);
    }
    let _lock = match lock::JobLock::try_acquire(&dirs.lock_path(&job.id))? {
        Some(l) => l,
        None => return Ok(Some(EXIT_ALREADY_RUNNING as i32)),
    };
    match job.kind {
        JobKind::Consolidation => {
            let Some(bot_id) = job.kronbot_id.as_deref() else {
                tracing::warn!("sleep job {} has no kronbot", job.name);
                return Ok(Some(0));
            };
            // "Run now" on the sleep job is a manual sleep; the timer's is scheduled.
            let trigger = match std::env::var("KRONLOOP_RUN_TRIGGER").as_deref() {
                Ok("manual") => kronloop_core::memory::sleep::SleepTrigger::Manual,
                _ => kronloop_core::memory::sleep::SleepTrigger::Schedule,
            };
            Ok(Some(
                consolidate::run_consolidation(repo, dirs, bot_id, trigger, Some(job)).await?,
            ))
        }
        _ => {
            let runner = std::env::current_exe().context("runner path")?;
            let now = kronloop_core::memory::sleep::now_ms();
            due::run_due_check(repo, dirs, &runner, now).await?;
            Ok(Some(0))
        }
    }
}

async fn run(selector: &JobSelector, preallow: Option<&str>) -> Result<i32> {
    // A bot must not start its own "run again, allow this once" (a
    // consistency check, not a wall: same OS user, spec §8).
    if preallow.is_some()
        && std::env::var(kronloop_core::env_mode::RUN_ID_VAR).is_ok_and(|id| !id.trim().is_empty())
    {
        eprintln!("kronloop-run: --preallow is refused inside a run");
        return Ok(EXIT_PREALLOW_REFUSED as i32);
    }
    let dirs = Dirs::resolve().context("resolve data dir")?;
    dirs.ensure().context("create data dirs")?;

    let db_path = dirs.db_path();
    let repo = match tokio::time::timeout(Duration::from_secs(5), Repo::open_file(&db_path)).await {
        Ok(Ok(r)) => r,
        _ => {
            let path = dirs.data.join(format!(
                "logs/orphan-{}.log",
                chrono::Utc::now().format("%Y%m%dT%H%M%S")
            ));
            let _ = std::fs::create_dir_all(path.parent().unwrap());
            let _ = std::fs::write(&path, format!("DB unreachable: {}\n", db_path.display()));
            return Ok(EXIT_DB_UNAVAILABLE as i32);
        }
    };

    let job = match lookup_job(&repo, selector).await? {
        Some(j) => j,
        None => {
            let path = dirs.data.join(format!(
                "logs/orphan-{}.log",
                chrono::Utc::now().format("%Y%m%dT%H%M%S")
            ));
            let _ = std::fs::write(&path, format!("Job not found: {}\n", selector.ident()));
            return Ok(EXIT_JOB_NOT_FOUND as i32);
        }
    };

    if let Some(ask_id) = preallow {
        if let Err(error) = repo.ask_check_preallow(ask_id, &job.id).await {
            eprintln!("kronloop-run: --preallow {ask_id} refused: {error}");
            return Ok(EXIT_PREALLOW_REFUSED as i32);
        }
    }

    if let Some(code) = run_system_job(&repo, &dirs, &job).await? {
        return Ok(code);
    }
    // A Kronbot job without a working folder works in its bot's folder: set
    // once here, so the invocation, the box, the hook and the spawn agree
    // (`jobs.cwd` stays as saved). The folder is made if it went missing.
    if let (None, Some(bot)) = (&job.cwd, &job.kronbot_id) {
        std::fs::create_dir_all(dirs.kronbot_dir(bot)).context("create the bot's folder")?;
    }
    let job = job.with_run_cwd(&dirs);

    let prompt_path = PathBuf::from(&job.prompt_path);
    if !prompt_path.exists() {
        let run_row = repo.start_run(&dirs, &job.id, Trigger::Scheduled).await?;
        let mut w = log_writer::TimestampingWriter::open(&PathBuf::from(run_row.log_path.clone()))
            .await
            .map_err(|_| anyhow::anyhow!("log write failed"))?;
        let _ = w
            .write_line(
                format!("prompt file missing: {}\n", prompt_path.display()).as_bytes(),
                log_writer::Stream::Kronloop,
            )
            .await;
        repo.finish_run(
            &run_row.id,
            EXIT_PROMPT_MISSING as i32,
            0,
            false,
            None,
            None,
        )
        .await?;
        run_end::finish_row(
            &repo,
            &dirs,
            &job,
            &run_row,
            Some(run_end::Failure::new(
                "prompt file missing",
                Some(EXIT_PROMPT_MISSING as i32),
            )),
        )
        .await;
        return Ok(EXIT_PROMPT_MISSING as i32);
    }

    let lock_path = dirs.lock_path(&job.id);
    let _lock = match lock::JobLock::try_acquire(&lock_path)? {
        Some(l) => l,
        None => return Ok(EXIT_ALREADY_RUNNING as i32),
    };
    // We hold the job lock, so no other run of this job is live: an open
    // run row of it is one whose runner stopped before recording an end
    // (killed by a suspend or a shutdown). Close it, so the job stops
    // showing as running. Best effort: it never stops this run.
    match repo
        .close_stale_job_runs(
            &job.id,
            &format!(
                "{}; closed by the next run of this job.",
                kronloop_core::run::STALE_RUN_REASON
            ),
        )
        .await
    {
        Ok(closed) => {
            for run in &closed {
                tracing::info!(run_id = %run.id, "closed a stale run row of this job");
            }
        }
        Err(error) => tracing::warn!(%error, "closing stale run rows failed"),
    }

    let trigger = match std::env::var("KRONLOOP_RUN_TRIGGER").as_deref() {
        Ok("manual") => Trigger::Manual,
        _ => Trigger::Scheduled,
    };
    // Boot catch-up (R4): just after boot, wait for the network and a random
    // delay. Under the job lock, so a second fire of this job during the
    // wait exits "already running"; its lines go to the run log.
    let mut warnings = boot_wait::after_boot().await;

    let prompt = std::fs::read_to_string(&prompt_path).context("read prompt")?;
    let kronbot = if let Some(id) = &job.kronbot_id {
        match repo.get_kronbot(id).await {
            Ok(bot) => Some(bot),
            Err(error) if kronloop_core::kronbot::invocation::is_kronbot_not_found(&error) => {
                warnings.push(format!("kronbot {id} not found; running as a plain job"));
                None
            }
            Err(error) => return Err(error.into()),
        }
    } else {
        None
    };
    // Lock order: job -> (host upkeep for upkeep only) -> bot -> DB write.
    // There is no in-flight run row and no write transaction while waiting.
    let bot_lock = if let Some(bot) = kronbot.as_ref().filter(|bot| bot.memory_enabled) {
        use kronloop_core::lock::{BotLock, LockAttempt, LockMode};
        // Layout 2 (M1): always exclusive, read-only runs included, so two
        // runs never hold open manifests at once.
        let mode = if job.memory_access == kronloop_core::job::MemoryAccess::Read
            && !memory_run::is_layout2(bot)
        {
            LockMode::Shared
        } else {
            LockMode::Exclusive
        };
        let attempt = match BotLock::try_acquire(&dirs, &bot.id, mode) {
            Ok(LockAttempt::Busy(record)) => {
                let detail = bot_busy_detail(&bot.name, record.as_ref());
                tracing::info!("{detail}");
                warnings.push(detail);
                BotLock::acquire_within(&dirs, &bot.id, mode, bot_lock_wait()).await
            }
            result => result,
        };
        match attempt {
            Ok(LockAttempt::Acquired(lock)) => {
                // A killed runner's child may still be writing. Stop it before
                // taking a snapshot, creating a row or starting another CLI.
                if let Some(previous) = lock.previous_record() {
                    recover_group(previous).await;
                }
                match lock.previous_readers() {
                    Ok(records) => {
                        for record in records {
                            if timeout::recorded_runner_is_dead(&record) {
                                recover_group(&record).await;
                                if let Err(error) = lock.clear_reader(&record) {
                                    warnings
                                        .push(format!("Kronbot lock bookkeeping failed: {error}"));
                                }
                            }
                        }
                    }
                    Err(error) => {
                        warnings.push(format!("Kronbot lock bookkeeping failed: {error}"))
                    }
                }
                Some(std::sync::Arc::new(lock))
            }
            Ok(LockAttempt::Busy(record)) => {
                let detail = deferred_bot_detail(&bot.name, record.as_ref());
                record_bot_deferral(&repo, &dirs, trigger, &job.id, &bot.id, &detail).await;
                run_end::prune_job_logs(&repo, &dirs, &job.id).await;
                return Ok(0);
            }
            // Layout 2 fails closed: a lock that cannot be taken is treated
            // like a busy one, so no CLI runs without it.
            Err(error) if memory_run::is_layout2(bot) => {
                let detail = format!("bot lock failed: {}: {error}", bot.name);
                record_bot_deferral(&repo, &dirs, trigger, &job.id, &bot.id, &detail).await;
                run_end::prune_job_logs(&repo, &dirs, &job.id).await;
                return Ok(0);
            }
            Err(error) => {
                warnings.push(format!(
                    "Kronbot lock bookkeeping failed; proceeding without bot lock: {error}"
                ));
                None
            }
        }
    } else {
        None
    };
    let memory_dir = kronbot.as_ref().map(|bot| dirs.kronbot_memory_dir(&bot.id));
    // Layout 2 builds its own invocation once the run row exists; this one
    // still decides the secret keys and the missing-binary check.
    let layout2 = kronbot.as_ref().filter(|bot| memory_run::is_layout2(bot));
    let task_text = layout2.map(|_| prompt.clone());
    let mut invocation = kronloop_core::kronbot::invocation::build_invocation_with_hook(
        &job,
        prompt,
        kronbot.as_ref(),
        memory_dir.as_deref(),
        ask_hook::job_hook(&dirs, &job).as_ref(),
    );

    // A runtime this build doesn't run (Gemini, Codex without the feature,
    // LM Studio, an unknown kind) never starts a CLI: refused like a box that
    // can't start, saying why (Claude/Ollama spec §4.5).
    if let Err(unsupported) = kronloop_core::runtime::runtime_support(&invocation.spec) {
        tracing::warn!("{}", unsupported.message);
        let refused = repo
            .record_deferred_run(
                &dirs,
                trigger,
                &kronloop_core::run::RunOrigin::Job {
                    job_id: job.id.clone(),
                },
                kronbot.as_ref().map(|bot| bot.id.as_str()),
                kronloop_core::run::Disposition::ProbeFailed,
                &format!("runtime_unsupported: {}", unsupported.detail),
            )
            .await;
        match refused {
            Ok(refused) => {
                memory_run::write_lines(
                    std::path::Path::new(&refused.log_path),
                    &[unsupported.message.to_string()],
                )
                .await;
                run_end::finish_row(
                    &repo,
                    &dirs,
                    &job,
                    &refused,
                    Some(run_end::Failure::new(
                        "refused: this runtime isn't supported",
                        None,
                    )),
                )
                .await;
            }
            Err(error) => tracing::warn!("Runtime refusal bookkeeping failed: {error}"),
        }
        return Ok(0);
    }

    // Boxed: the box must be able to start, or the CLI never does (spec
    // §4.5). Like a deferral, no half-open run row is left behind.
    if job.boxed {
        if let Some(refusal) = box_probe::boxed_run_refusal(&dirs, &job) {
            let box_probe::Refusal { detail, text } = refusal;
            tracing::warn!("{text}");
            let refused = repo
                .record_deferred_run(
                    &dirs,
                    trigger,
                    &kronloop_core::run::RunOrigin::Job {
                        job_id: job.id.clone(),
                    },
                    kronbot.as_ref().map(|bot| bot.id.as_str()),
                    kronloop_core::run::Disposition::ProbeFailed,
                    &detail,
                )
                .await;
            match refused {
                Ok(refused) => {
                    memory_run::write_lines(std::path::Path::new(&refused.log_path), &[text])
                        .await;
                    run_end::finish_row(
                        &repo,
                        &dirs,
                        &job,
                        &refused,
                        Some(run_end::Failure::new("refused: the box can't start", None)),
                    )
                    .await;
                }
                Err(error) => tracing::warn!("Box refusal bookkeeping failed: {error}"),
            }
            return Ok(0);
        }
    }

    // Locked secrets: a listed secret that cannot be read because the secret
    // backend is unavailable (not merely missing) defers the run — no CLI is
    // started, no exit code is invented, nothing falls back (spec §12.2, C58).
    // A missing key keeps today's behaviour (the run proceeds without it,
    // loudly). This check runs before `start_run` so a deferral never leaves a
    // half-open run row behind.
    // The store in use (`secrets_backend`), opened once for the deferral check
    // and the injection below. A store that can't be opened (bad setting, the
    // file store on a non-Unix OS) is not a lock: the run goes on without its
    // secrets, loudly, like any other store error.
    let secret_backend = if invocation.secret_keys.is_empty() {
        None
    } else {
        match kronloop_core::secrets::open_backend(&repo, &dirs).await {
            Ok(backend) => Some(backend),
            Err(error) => {
                let setting = repo
                    .settings_get(kronloop_core::secrets::STORE_SETTING)
                    .await
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| "keyring".into());
                tracing::warn!(
                    "secret store `{}={setting}` cannot be opened: {error}; job will run \
                     without its secrets. Fix: kronloopctl secret backend keyring|file",
                    kronloop_core::secrets::STORE_SETTING
                );
                None
            }
        }
    };
    if let Some(detail) =
        run_locked_secret_detail(&invocation.secret_keys, secret_backend.as_deref())
    {
        let deferred = repo
            .record_deferred_run(
                &dirs,
                trigger,
                &kronloop_core::run::RunOrigin::Job {
                    job_id: job.id.clone(),
                },
                kronbot.as_ref().map(|bot| bot.id.as_str()),
                kronloop_core::run::Disposition::DeferredSecretsLocked,
                &detail,
            )
            .await;
        match deferred {
            Ok(deferred) => {
                if let Ok(mut writer) =
                    log_writer::TimestampingWriter::open(std::path::Path::new(&deferred.log_path))
                        .await
                {
                    let _ = writer
                        .write_line(detail.as_bytes(), log_writer::Stream::Kronloop)
                        .await;
                }
                run_end::finish_row(
                    &repo,
                    &dirs,
                    &job,
                    &deferred,
                    Some(run_end::Failure::new(
                        "deferred: the secret store is locked",
                        None,
                    )),
                )
                .await;
            }
            Err(error) => tracing::warn!("Secret-locked deferral bookkeeping failed: {error}"),
        }
        return Ok(0);
    }

    let run_row = repo.start_run(&dirs, &job.id, trigger).await?;
    let log_path = PathBuf::from(&run_row.log_path);
    if let Some(ask_id) = preallow {
        if let Err(error) = repo.set_run_preallowed(&run_row.id, ask_id).await {
            warnings.push(format!(
                "ask first: run again, allow this once not set: {error}"
            ));
        }
    }
    if !warnings.is_empty() {
        if let Ok(mut writer) = log_writer::TimestampingWriter::open(&log_path).await {
            for warning in &warnings {
                let _ = writer
                    .write_line(warning.as_bytes(), log_writer::Stream::Kronloop)
                    .await;
            }
        }
    }

    if invocation.ignored_tools {
        let mut writer = log_writer::TimestampingWriter::open(&log_path).await?;
        writer
            .write_line(
                format!(
                    "runtime {}: allowed tools can't be enforced (Claude Code only); running read-only",
                    invocation.runtime.binary()
                )
                .as_bytes(),
                log_writer::Stream::Kronloop,
            )
            .await?;
    }

    let program = match which_program(invocation.program) {
        Some(p) => p,
        None => {
            let mut w = log_writer::TimestampingWriter::open(&log_path)
                .await
                .map_err(|_| anyhow::anyhow!("log open failed"))?;
            let path_env = std::env::var("PATH").unwrap_or_default();
            let _ = w
                .write_line(
                    format!("`{}` not found. PATH={path_env}\n", invocation.program).as_bytes(),
                    log_writer::Stream::Kronloop,
                )
                .await;
            repo.finish_run(
                &run_row.id,
                EXIT_CLAUDE_NOT_FOUND as i32,
                0,
                false,
                None,
                None,
            )
            .await?;
            run_end::finish(
                &repo,
                &dirs,
                &job,
                &run_row.id,
                &log_path,
                Some(run_end::Failure::new(
                    format!("`{}` not found", invocation.program),
                    Some(EXIT_CLAUDE_NOT_FOUND as i32),
                )),
            )
            .await;
            return Ok(EXIT_CLAUDE_NOT_FOUND as i32);
        }
    };

    let host_env: BTreeMap<String, String> = std::env::vars().collect();
    let mut env = kronloop_core::env_mode::child_env(
        job.env_mode,
        &host_env,
        &invocation.spec,
        invocation.model.as_deref(),
        job.env.as_ref(),
    );
    // The runner sets the run marker and keeps the trigger in both modes, after
    // child_env — clean mode dropped them along with the rest of the host env.
    env.insert(
        kronloop_core::env_mode::RUN_ID_VAR.to_string(),
        run_row.id.clone(),
    );
    if let Ok(trigger_var) = std::env::var("KRONLOOP_RUN_TRIGGER") {
        env.insert("KRONLOOP_RUN_TRIGGER".to_string(), trigger_var);
    }

    if let Some(store) = secret_backend {
        use kronloop_core::audit::{AuditSink, AuditingBackend, SqliteAuditSink};
        use std::sync::Arc;

        let raw_sink: Arc<dyn AuditSink> = Arc::new(SqliteAuditSink::new(repo.pool.clone()));
        // kronloop-run is a sidecar process with no AppHandle, so we use the raw sink
        // (no EmittingAuditSink wrapper). Audit rows are still persisted; the live
        // `audit_event_appended` Tauri event only fires for in-process writes.
        // For known_lookup: kronloop-run never writes secrets — only reads — so the
        // `create` vs `update` distinction is irrelevant here. Always-false is safe.
        let backend = AuditingBackend::new(store, raw_sink, Box::new(|_| false));
        let ctx = kronloop_core::audit::AuditContext::JobRun {
            job_id: job.id.clone(),
            run_id: run_row.id.clone(),
        };
        inject_secrets(&mut env, &invocation.secret_keys, &backend, &ctx);
    }
    // Every injected secret value is masked in the run log (taken here, before
    // layout 2 replaces the invocation).
    let secret_masks: Vec<String> = invocation
        .secret_keys
        .iter()
        .filter_map(|key| env.get(key).cloned())
        .collect();
    // The post-run hook gets the same values for the job's secrets as the
    // run did (E2): the owner configured the hook, so it is trusted like the
    // job. `None` = the run went without it (a stale `job.env` value must not
    // stand in for it in the hook either).
    let hook_secrets: Vec<(String, Option<String>)> = invocation
        .secret_keys
        .iter()
        .map(|key| (key.clone(), env.get(key).cloned()))
        .collect();

    // Layout 2: steps 1-5 (pins, recovery, manifest, block, invocation).
    let mut prepared = None;
    if let (Some(bot), Some(task)) = (layout2, task_text.as_deref()) {
        match memory_run::before_spawn(&repo, &dirs, &job, bot, &run_row.id, task, &log_path).await
        {
            memory_run::Before::Run(p) => {
                invocation = p.invocation.clone();
                prepared = Some(*p);
            }
            memory_run::Before::Refuse(detail) => {
                tracing::warn!("{detail}");
                memory_run::write_lines(&log_path, &[detail]).await;
                repo.finish_run(
                    &run_row.id,
                    EXIT_IDENTITY_REFUSED as i32,
                    0,
                    false,
                    None,
                    None,
                )
                .await?;
                run_end::finish(
                    &repo,
                    &dirs,
                    &job,
                    &run_row.id,
                    &log_path,
                    Some(run_end::Failure::new(
                        "refused: the Kronbot's identity doesn't match its pin",
                        Some(EXIT_IDENTITY_REFUSED as i32),
                    )),
                )
                .await;
                return Ok(EXIT_IDENTITY_REFUSED as i32);
            }
        }
    }

    // Layout 1 only: layout 2 must never recreate MEMORY.md / HISTORY.md.
    let memory_before = kronbot
        .as_ref()
        .filter(|bot| bot.memory_enabled && !memory_run::is_layout2(bot))
        .map(|bot| kronloop_core::kronbot::memory::snapshot(&dirs, &bot.id))
        .transpose()?;

    let invocation_ask_first = invocation.ask_first;
    // A local run's env map already holds the inherited host env minus the
    // names it reserves; the child must start from that map alone, or the
    // removed sign-in and provider variables come back from the process env.
    let clear_env =
        job.env_mode == kronloop_core::job::EnvMode::Clean || invocation.spec.is_local();
    let spec = spawn::SpawnSpec {
        program,
        args: invocation.args,
        cwd: invocation.cwd.as_ref().map(PathBuf::from),
        env,
        log_path: log_path.clone(),
        timeout: Duration::from_secs(job.timeout_sec as u64),
        manage_process_group: kronbot.as_ref().is_some_and(|bot| bot.memory_enabled),
        clear_env,
        stdin: invocation.stdin.clone(),
        on_spawn: bot_lock.as_ref().map(|lock| {
            let lock = std::sync::Arc::clone(lock);
            let run_id = run_row.id.clone();
            let log_path = log_path.clone();
            let runner_pid = std::process::id();
            let runner_started_at = timeout::process_start_time(runner_pid).unwrap_or(0);
            Box::new(move |pgid| {
                let record = kronloop_core::lock::LockRecord {
                    runner_pid,
                    runner_started_at,
                    child_pgid: Some(pgid),
                    child_started_at: timeout::process_start_time(pgid as u32),
                    run_id: Some(run_id),
                };
                if let Err(error) = lock.track_child(&record) {
                    // The callback is synchronous and cannot replace the CLI's exit code.
                    use std::io::Write;
                    if let Ok(mut file) = std::fs::OpenOptions::new().append(true).open(log_path) {
                        let _ = writeln!(file, "Kronbot lock bookkeeping failed: {error}");
                    }
                }
            }) as Box<dyn FnOnce(i32) + Send>
        }),
    };
    let watch = if invocation_ask_first {
        let name = kronbot
            .as_ref()
            .map(|bot| bot.name.clone())
            .unwrap_or_else(|| job.name.clone());
        ask_watch::Watch::start(
            repo.clone(),
            ask_watch::WatchConfig::new(&run_row.id, &name),
        )
        .await
    } else {
        None
    };
    let outcome = spawn::spawn_and_stream_masked(spec, secret_masks.clone()).await;
    if let Some(watch) = watch {
        watch.stop().await;
    }
    if invocation_ask_first {
        cancel_pending_asks(&repo, &run_row.id, &log_path, &secret_masks).await;
    }
    // spawn_and_stream stops the group even on a stream/wait failure. Forget
    // its identity while still holding the bot lock, including error returns.
    if let Some(lock) = bot_lock.as_ref() {
        if let Err(error) = lock.clear_child_record() {
            tracing::warn!("Kronbot lock bookkeeping failed: {error}");
        }
    }
    let outcome = outcome?;

    repo.finish_run(
        &run_row.id,
        outcome.exit_code,
        outcome.duration_ms,
        outcome.timed_out,
        None,
        None,
    )
    .await?;

    if let (Some(bot), Some(prepared)) = (layout2, prepared) {
        // Step 6; logs its own errors and never changes the exit code.
        memory_run::after_run(
            &repo,
            &dirs,
            &job,
            bot,
            &run_row.id,
            trigger,
            outcome.exit_code,
            prepared,
            &log_path,
        )
        .await;
    }

    if let (Some(bot), Some(before)) = (kronbot.as_ref(), memory_before.as_ref()) {
        use kronloop_core::audit::{AuditSink, SqliteAuditSink};
        use kronloop_core::kronbot::memory::{self, RevisionSource};
        // Memory bookkeeping must not replace Claude's exit status after finish_run.
        let memory_result: Result<()> = async {
            let revisions = repo
                .commit_memory_changes(&dirs, bot, before, RevisionSource::Run, Some(&run_row.id))
                .await?;
            let content = memory::read_memory(&dirs, &bot.id)?;
            let sink = SqliteAuditSink::new(repo.pool.clone());
            for event in
                memory::run_audit_events(&bot.id, &job.id, &run_row.id, &revisions, &content)
            {
                sink.record(event)?;
            }
            memory::prepend_history(
                &dirs,
                &bot.id,
                &format!(
                    "{} · {} · exit {} · {}s",
                    chrono::Utc::now().to_rfc3339(),
                    job.name,
                    outcome.exit_code,
                    outcome.duration_ms.max(0) / 1000
                ),
            )?;
            Ok(())
        }
        .await;
        if let Err(error) = memory_result {
            if let Ok(mut writer) = log_writer::TimestampingWriter::open(&log_path).await {
                let _ = writer
                    .write_line(
                        format!("Kronbot memory bookkeeping failed: {error}").as_bytes(),
                        log_writer::Stream::Kronloop,
                    )
                    .await;
            }
        }
    }

    // The memory commit is complete; hooks do not extend the bot lock span.
    drop(bot_lock);
    if let Some(bot) = layout2 {
        // After the lock is gone, so a started sleep does not wait for it.
        memory_run::end_of_run_due_check(&repo, bot, &log_path).await;
    }

    if let Some(hook_path) = job.post_run_hook.as_deref() {
        let duration_sec = (outcome.duration_ms / 1000).max(0) as u64;
        let hook_env = hook_env(job.env.as_ref(), &hook_secrets);
        hook::run(
            std::path::Path::new(hook_path),
            &job.name,
            outcome.exit_code,
            &log_path,
            duration_sec,
            &hook_env,
            &secret_masks,
        )
        .await;
    }

    // Prune this job's old logs and alert on a failure (R2, R3); neither
    // changes the exit code.
    run_end::finish(
        &repo,
        &dirs,
        &job,
        &run_row.id,
        &log_path,
        run_end::Failure::of_exit(outcome.exit_code, outcome.timed_out),
    )
    .await;

    Ok(outcome.exit_code)
}

/// The run ended: its pending ask-first requests become `cancelled`, one log
/// line each. Bookkeeping errors are logged, never returned.
async fn cancel_pending_asks(
    repo: &Repo,
    run_id: &str,
    log_path: &std::path::Path,
    masks: &[String],
) {
    let pending: Vec<_> = match repo.ask_list_for_run(run_id).await {
        Ok(rows) => rows
            .into_iter()
            .filter(|r| r.state == kronloop_core::ask::store::AskState::Pending)
            .collect(),
        Err(error) => {
            tracing::warn!("ask first: listing requests failed: {error}");
            Vec::new()
        }
    };
    match repo.ask_cancel_pending_for_run(run_id, "run_ended").await {
        Ok(0) => {}
        Ok(_) => {
            for row in pending {
                ask_hook::write_log(
                    log_path,
                    masks,
                    &format!("ask first: cancelled (run ended): {}", row.input),
                )
                .await;
            }
        }
        Err(error) => tracing::warn!("ask first: cancelling requests failed: {error}"),
    }
}

fn bot_lock_wait() -> Duration {
    #[cfg(debug_assertions)]
    if let Ok(value) = std::env::var("KRONLOOP_BOT_LOCK_WAIT_MS") {
        if let Ok(ms) = value.parse::<u64>() {
            return Duration::from_millis(ms);
        }
    }
    kronloop_core::lock::BOT_LOCK_WAIT
}

fn bot_busy_detail(bot: &str, record: Option<&kronloop_core::lock::LockRecord>) -> String {
    format!(
        "waiting for {bot} (held by run {})",
        record
            .and_then(|r| r.run_id.as_deref())
            .unwrap_or("unknown")
    )
}

/// Record a `deferred_bot_busy` run (no CLI started) and write its detail to
/// that run's log. Bookkeeping errors are logged, never returned.
async fn record_bot_deferral(
    repo: &Repo,
    dirs: &Dirs,
    trigger: Trigger,
    job_id: &str,
    bot_id: &str,
    detail: &str,
) {
    let deferred = repo
        .record_deferred_run(
            dirs,
            trigger,
            &kronloop_core::run::RunOrigin::Job {
                job_id: job_id.to_string(),
            },
            Some(bot_id),
            kronloop_core::run::Disposition::DeferredBotBusy,
            detail,
        )
        .await;
    match deferred {
        Ok(deferred) => {
            if let Ok(mut writer) =
                log_writer::TimestampingWriter::open(std::path::Path::new(&deferred.log_path)).await
            {
                let _ = writer
                    .write_line(detail.as_bytes(), log_writer::Stream::Kronloop)
                    .await;
            }
        }
        Err(error) => tracing::warn!("Kronbot deferral bookkeeping failed: {error}"),
    }
}

fn deferred_bot_detail(bot: &str, record: Option<&kronloop_core::lock::LockRecord>) -> String {
    match record.and_then(|r| r.run_id.as_deref()) {
        Some(run_id) => format!("bot busy: {bot} held by run {run_id}"),
        None => format!("bot busy: {bot}; holder could not be determined"),
    }
}

async fn recover_group(record: &kronloop_core::lock::LockRecord) {
    #[cfg(unix)]
    if timeout::recorded_runner_is_dead(record) {
        timeout::stop_recorded_group(record, Duration::from_secs(10)).await;
    }
    // Windows' kill-on-close job object stops the group when its runner dies.
    #[cfg(windows)]
    let _ = record;
}

async fn lookup_job(
    repo: &Repo,
    selector: &JobSelector,
) -> Result<Option<kronloop_core::job::Job>> {
    use kronloop_core::errors::CoreError;
    match selector {
        JobSelector::Name(name) => Ok(repo.get_job_by_name(name).await?),
        JobSelector::Id(id) => match repo.get_job(id).await {
            Ok(j) => Ok(Some(j)),
            Err(CoreError::JobNotFound(_)) => Ok(None),
            Err(e) => Err(e.into()),
        },
    }
}

/// Handler behind `OnFailure=kronloop-failure@%p.service`: the job's unit died
/// in a way systemd considers failed. If the runner already recorded the run
/// (ordinary nonzero claude exit) this is a no-op; if it never started
/// (203/EXEC and friends) we synthesize a failed run row and fire the job's
/// post-run hook so the failure is visible in History and notifications.
async fn record_failure(unit_prefix: &str) -> Result<i32> {
    let dirs = Dirs::resolve().context("resolve data dir")?;
    dirs.ensure().context("create data dirs")?;

    let db_path = dirs.db_path();
    let repo = match tokio::time::timeout(Duration::from_secs(5), Repo::open_file(&db_path)).await {
        Ok(Ok(r)) => r,
        _ => {
            eprintln!("record-failure: DB unreachable: {}", db_path.display());
            return Ok(EXIT_DB_UNAVAILABLE as i32);
        }
    };

    let unit_base = unit_prefix.trim_end_matches(".service");
    let Some(job_id) = job_id_from_unit(unit_base) else {
        eprintln!("record-failure: cannot extract job id from unit `{unit_prefix}`");
        return Ok(EXIT_JOB_NOT_FOUND as i32);
    };
    let job = match lookup_job(&repo, &JobSelector::Id(job_id.clone())).await? {
        Some(j) => j,
        None => {
            eprintln!("record-failure: job `{job_id}` not found (deleted?)");
            return Ok(EXIT_JOB_NOT_FOUND as i32);
        }
    };

    let unit = format!("{unit_base}.service");
    let status = query_unit_status(&unit);
    record_failure_for_job(&repo, &dirs, &job, &unit, status).await?;
    Ok(0)
}

/// Extract the job uuid from a unit prefix like
/// `kronloop-metrics-daily-0190a8c2-…` — the uuid is the trailing 36 chars
/// (job names may themselves contain hyphens).
fn job_id_from_unit(unit_base: &str) -> Option<String> {
    let base = unit_base.strip_suffix(".service").unwrap_or(unit_base);
    if !base.starts_with("kronloop-") || base.len() < 36 {
        return None;
    }
    let id = &base[base.len() - 36..];
    uuid::Uuid::parse_str(id).ok()?;
    Some(id.to_string())
}

/// Best-effort `systemctl --user show` query for the failed unit; `None` when
/// systemctl is unavailable or errors (the failure is still recorded, with an
/// unknown exit code).
fn query_unit_status(unit: &str) -> Option<kronloop_scheduler::UnitStatus> {
    let out = std::process::Command::new("systemctl")
        .args([
            "--user",
            "show",
            unit,
            "--timestamp=unix",
            "-p",
            kronloop_scheduler::SHOW_PROPERTIES,
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(kronloop_scheduler::parse_systemd_show(
        &String::from_utf8_lossy(&out.stdout),
    ))
}

async fn record_failure_for_job(
    repo: &Repo,
    dirs: &Dirs,
    job: &kronloop_core::job::Job,
    unit: &str,
    status: Option<kronloop_scheduler::UnitStatus>,
) -> Result<Option<kronloop_core::run::Run>> {
    let (exit_code, started_at_ms, exited_at_ms, result) = match &status {
        Some(s) => (
            s.exec_main_status.filter(|c| *c != 0).unwrap_or(-1),
            s.started_at_ms,
            s.exited_at_ms,
            s.result.clone(),
        ),
        None => (-1, None, None, "unknown".to_string()),
    };
    let reason = format!(
        "systemd reported failure for unit {unit}: Result={result} ExecMainStatus={exit_code}. \
         The runner did not record this run, so it likely failed before starting \
         (e.g. 203/EXEC from a missing/renamed kronloop-run binary)."
    );

    let inserted = repo
        .backfill_exec_failure_run(
            dirs,
            &job.id,
            exit_code,
            started_at_ms,
            exited_at_ms,
            &reason,
        )
        .await?;

    if let Some(run) = &inserted {
        if let Some(hook_path) = job.post_run_hook.as_deref() {
            let duration_sec = (run.duration_ms.unwrap_or(0).max(0) / 1000) as u64;
            let hook_env: BTreeMap<String, String> = job
                .env
                .as_ref()
                .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                .unwrap_or_default();
            // No secrets are read here; still mask any secret-named value a
            // stale `job.env` holds.
            let masks: Vec<String> = job
                .secret_keys
                .iter()
                .filter_map(|key| hook_env.get(key).cloned())
                .collect();
            hook::run(
                std::path::Path::new(hook_path),
                &job.name,
                exit_code,
                std::path::Path::new(&run.log_path),
                duration_sec,
                &hook_env,
                &masks,
            )
            .await;
        }
        // The runner never got to alert for this run: do it here.
        run_end::finish_row(
            repo,
            dirs,
            job,
            run,
            Some(run_end::Failure::new(
                "the runner did not start",
                Some(exit_code),
            )),
        )
        .await;
    }
    Ok(inserted)
}

fn which_program(name: &str) -> Option<PathBuf> {
    which::which(name).ok()
}

/// Decide whether a run must defer because a listed secret cannot be read.
///
/// Returns `Some("<key>: backend locked")` for the first listed secret whose
/// *store* is unreachable or locked. Every other outcome keeps today's
/// behaviour (the run proceeds without the secret, loudly) and returns `None`:
/// a missing entry (`Ok(None)`), and — crucially — a malformed, too-long,
/// invalid or ambiguous entry (`SecretError::Backend`), which means the store
/// is reachable but the one entry is bad, and must never defer the job forever.
fn locked_secret_detail(
    backend: &dyn kronloop_core::secrets::SecretBackend,
    secret_keys: &[String],
) -> Option<String> {
    for key in secret_keys {
        if let Err(error) = backend.get(key) {
            if error.is_backend_unavailable() {
                return Some(format!("{key}: backend locked"));
            }
            // Reachable store, bad entry: proceed without it, as today.
            tracing::warn!("secret `{key}`: {error}; proceeding without it");
        }
    }
    None
}

/// Resolve the locked-secrets decision for a run, including the debug-only test
/// hook that forces the backend to report as unavailable (so the deferral path
/// can be driven from an integration subprocess without a real keyring).
fn run_locked_secret_detail(
    secret_keys: &[String],
    backend: Option<&dyn kronloop_core::secrets::SecretBackend>,
) -> Option<String> {
    if secret_keys.is_empty() {
        return None;
    }
    #[cfg(debug_assertions)]
    if std::env::var("KRONLOOP_FAKE_SECRET_BACKEND").as_deref() == Ok("locked") {
        return secret_keys
            .first()
            .map(|key| format!("{key}: backend locked"));
    }
    locked_secret_detail(backend?, secret_keys)
}

/// The post-run hook's extra env: `job.env`, then the job's secrets as the
/// run got them (a secret the run went without is removed).
fn hook_env(
    job_env: Option<&BTreeMap<String, String>>,
    secrets: &[(String, Option<String>)],
) -> BTreeMap<String, String> {
    let mut env = job_env.cloned().unwrap_or_default();
    for (key, value) in secrets {
        match value {
            Some(v) => {
                env.insert(key.clone(), v.clone());
            }
            None => {
                env.remove(key);
            }
        }
    }
    env
}

fn inject_secrets(
    env: &mut BTreeMap<String, String>,
    secret_keys: &[String],
    backend: &dyn kronloop_core::secrets::SecretBackend,
    ctx: &kronloop_core::audit::AuditContext,
) {
    for key_name in secret_keys {
        match backend.get_with_context(key_name, ctx) {
            Ok(Some(value)) => {
                env.insert(key_name.clone(), value);
            }
            Ok(None) => {
                // A key in `secret_keys` is one the job owner explicitly asked
                // to be sourced from the keyring. If it's missing there, any
                // value already in `env` (e.g. from a `job.env` snapshot taken
                // at creation/edit time) must not silently stand in for it —
                // that's how a job kept running on a dead token for six weeks
                // with no visible error. Remove it so absence is loud.
                let had_stale_value = env.remove(key_name).is_some();
                tracing::warn!(
                    "secret `{}`: not present in keyring; job will run without it{}",
                    key_name,
                    if had_stale_value {
                        " (removed a stale value that was shadowing this miss)"
                    } else {
                        ""
                    }
                );
            }
            Err(e) => {
                tracing::warn!("secret `{}`: keyring fetch failed: {:#}", key_name, e);
            }
        }
    }
}

#[cfg(test)]
mod spawn_tests {
    use super::spawn::*;
    use std::path::PathBuf;

    fn fixture_sh() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/fake-claude/fake-claude.sh")
    }

    #[tokio::test]
    async fn spawn_captures_stdout_stderr_and_exit() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("run.log");
        let mut env = std::collections::BTreeMap::new();
        env.insert("FAKE_CLAUDE_STDOUT".into(), "hello world".into());
        env.insert("FAKE_CLAUDE_STDERR".into(), "a warning".into());
        env.insert("FAKE_CLAUDE_EXIT".into(), "7".into());

        let outcome = spawn_and_stream(SpawnSpec {
            manage_process_group: false,
            clear_env: false,
            stdin: None,
            on_spawn: None,
            program: fixture_sh(),
            args: vec!["-p".into(), "noop".into()],
            cwd: None,
            env,
            log_path: log.clone(),
            timeout: std::time::Duration::from_secs(5),
        })
        .await
        .unwrap();

        assert_eq!(outcome.exit_code, 7);
        assert!(!outcome.timed_out);
        let body = std::fs::read_to_string(&log).unwrap();
        assert!(body.contains("hello world"));
        assert!(body.contains("a warning"));
    }
}

#[cfg(test)]
mod timeout_tests {
    use super::spawn::*;
    use std::path::PathBuf;
    use std::time::Duration;

    fn fixture_sh() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/fake-claude/fake-claude.sh")
    }

    #[tokio::test]
    async fn timeout_produces_124() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("run.log");
        let mut env = std::collections::BTreeMap::new();
        env.insert("FAKE_CLAUDE_SLEEP".into(), "10".into());

        let outcome = spawn_and_stream(SpawnSpec {
            manage_process_group: false,
            clear_env: false,
            stdin: None,
            on_spawn: None,
            program: fixture_sh(),
            args: vec![],
            cwd: None,
            env,
            log_path: log,
            timeout: Duration::from_millis(300),
        })
        .await
        .unwrap();
        assert!(outcome.timed_out);
        assert_eq!(outcome.exit_code, 124);
    }
}

#[cfg(test)]
mod cli_tests {
    use super::{parse_cli, JobSelector, Mode};

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn positional_name_selects_run_by_name() {
        assert_eq!(
            parse_cli(&s(&["metrics-daily"])),
            Some(Mode::Run(JobSelector::Name("metrics-daily".into()), None))
        );
    }

    #[test]
    fn job_id_flag_selects_run_by_id() {
        assert_eq!(
            parse_cli(&s(&["--job-id", "0190a8c2-aaaa-7bbb-8ccc-ddddeeeeffff"])),
            Some(Mode::Run(
                JobSelector::Id("0190a8c2-aaaa-7bbb-8ccc-ddddeeeeffff".into()),
                None
            ))
        );
    }

    #[test]
    fn ask_first_and_preallow_parse() {
        assert_eq!(parse_cli(&s(&["--ask-first"])), Some(Mode::AskFirst));
        assert_eq!(
            parse_cli(&s(&["--job-id", "j1", "--preallow", "a1"])),
            Some(Mode::Run(JobSelector::Id("j1".into()), Some("a1".into())))
        );
        assert_eq!(
            parse_cli(&s(&["nightly", "--preallow", "a1"])),
            Some(Mode::Run(
                JobSelector::Name("nightly".into()),
                Some("a1".into())
            ))
        );
        assert_eq!(parse_cli(&s(&["--ask-first", "x"])), None);
        assert_eq!(parse_cli(&s(&["--job-id", "j1", "--preallow"])), None);
        assert_eq!(parse_cli(&s(&["--job-id", "j1", "--other", "a1"])), None);
        assert_eq!(parse_cli(&s(&["--preallow", "a1"])), None);
        assert_eq!(parse_cli(&s(&["nightly", "--preallow", ""])), None);
    }

    #[test]
    fn record_failure_flag_parses() {
        assert_eq!(
            parse_cli(&s(&["--record-failure", "kronloop-x-abc"])),
            Some(Mode::RecordFailure("kronloop-x-abc".into()))
        );
    }

    #[test]
    fn bad_usage_is_rejected() {
        assert_eq!(parse_cli(&s(&[])), None);
        assert_eq!(parse_cli(&s(&["--job-id"])), None);
        assert_eq!(parse_cli(&s(&["--unknown", "x"])), None);
        assert_eq!(parse_cli(&s(&["a", "b"])), None);
        assert_eq!(parse_cli(&s(&["--job-id", "x", "y"])), None);
        assert_eq!(parse_cli(&s(&["--consolidate"])), None);
        assert_eq!(
            parse_cli(&s(&["--consolidate", "b", "--trigger", "never"])),
            None
        );
    }

    #[test]
    fn upkeep_modes_parse() {
        use kronloop_core::memory::sleep::SleepTrigger;
        assert_eq!(
            parse_cli(&s(&["--consolidate", "bot-1"])),
            Some(Mode::Consolidate(
                "bot-1".into(),
                SleepTrigger::Manual,
                false
            ))
        );
        assert_eq!(
            parse_cli(&s(&["--consolidate", "bot-1", "--trigger", "due_check"])),
            Some(Mode::Consolidate(
                "bot-1".into(),
                SleepTrigger::DueCheck,
                false
            ))
        );
        assert_eq!(
            parse_cli(&s(&[
                "--consolidate",
                "bot-1",
                "--trigger",
                "manual",
                "--mechanical-only"
            ])),
            Some(Mode::Consolidate(
                "bot-1".into(),
                SleepTrigger::Manual,
                true
            ))
        );
        assert_eq!(
            parse_cli(&s(&["--consolidate", "bot-1", "--mechanical-only"])),
            Some(Mode::Consolidate(
                "bot-1".into(),
                SleepTrigger::Manual,
                true
            ))
        );
        assert_eq!(
            parse_cli(&s(&[
                "--consolidate",
                "bot-1",
                "--mechanical-only",
                "--mechanical-only"
            ])),
            None
        );
        assert_eq!(parse_cli(&s(&["--due-check"])), Some(Mode::DueCheck));
        assert_eq!(
            parse_cli(&s(&["--priming-check", "bot-1"])),
            Some(Mode::PrimingCheck("bot-1".into()))
        );
        assert_eq!(
            parse_cli(&s(&["--memory-test", "bot-1"])),
            Some(Mode::MemoryTest("bot-1".into()))
        );
        assert_eq!(parse_cli(&s(&["--memory-test"])), None);
        assert_eq!(parse_cli(&s(&["--memory-test", "--x"])), None);
    }

    #[test]
    fn job_id_from_unit_extracts_trailing_uuid() {
        let id = "0190a8c2-aaaa-7bbb-8ccc-ddddeeeeffff";
        assert_eq!(
            super::job_id_from_unit(&format!("kronloop-metrics-daily-{id}")),
            Some(id.to_string())
        );
        // Hyphenated job names must not confuse extraction.
        assert_eq!(
            super::job_id_from_unit(&format!("kronloop-a-b-c-d-{id}")),
            Some(id.to_string())
        );
        // Tolerates a stray .service suffix.
        assert_eq!(
            super::job_id_from_unit(&format!("kronloop-x-{id}.service")),
            Some(id.to_string())
        );
    }

    #[test]
    fn job_id_from_unit_rejects_garbage() {
        assert_eq!(super::job_id_from_unit("kronloop-short"), None);
        assert_eq!(super::job_id_from_unit("not-ours-whatever"), None);
        assert_eq!(
            super::job_id_from_unit("kronloop-job-this-is-not-a-uuid-but-is-36-chars-long!"),
            None
        );
    }
}

#[cfg(test)]
mod record_failure_tests {
    use kronloop_core::db::Repo;
    use kronloop_core::job::NewJob;
    use kronloop_core::paths::Dirs;
    use kronloop_core::run::RunFilters;
    use kronloop_scheduler::UnitStatus;

    fn test_dirs(tmp: &tempfile::TempDir) -> Dirs {
        let d = tmp.path().to_path_buf();
        Dirs {
            data: d.clone(),
            prompts: d.join("prompts"),
            logs: d.join("logs"),
            runs: d.join("runs"),
            backups: d.join("backups"),
            kronbots: d.join("kronbots"),
        }
    }

    fn new_job(name: &str, post_run_hook: Option<String>) -> NewJob {
        NewJob {
            env_mode: None,
            name: name.into(),
            cron: "30 6 * * *".into(),
            prompt_body: "body".into(),
            enabled: true,
            model: None,
            cwd: None,
            allowed_tools: None,
            mcp: None,
            env: None,
            timeout_sec: Some(60),
            dangerously_skip_permissions: false,
            post_run_hook,
            secret_keys: vec![],
            run_once: false,
            kronbot_id: None,
            runtime: None,
            ask_first: None,
            boxed: None,
            box_folders: None,
        }
    }

    fn failed_status(exit: i32) -> Option<UnitStatus> {
        Some(UnitStatus {
            active_state: "failed".into(),
            result: "exit-code".into(),
            exec_main_status: Some(exit),
            started_at_ms: Some(1_717_050_601_000),
            exited_at_ms: Some(1_717_050_602_000),
        })
    }

    #[tokio::test]
    async fn record_failure_inserts_failed_run_row() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(&tmp);
        dirs.ensure().unwrap();
        let repo = Repo::open_in_memory().await.unwrap();
        let job = repo
            .create_job(&dirs, new_job("metrics-daily", None))
            .await
            .unwrap();

        let run = super::record_failure_for_job(
            &repo,
            &dirs,
            &job,
            "kronloop-metrics-daily-x.service",
            failed_status(203),
        )
        .await
        .unwrap()
        .expect("run row must be inserted");

        assert_eq!(run.exit_code, Some(203));
        assert_eq!(run.job_id.as_deref(), Some(job.id.as_str()));
        let log = std::fs::read_to_string(&run.log_path).unwrap();
        assert!(log.contains("203"), "log must carry the exit status: {log}");
        assert!(log.contains("kronloop-metrics-daily-x.service"));
    }

    #[tokio::test]
    async fn record_failure_is_idempotent_per_invocation() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(&tmp);
        dirs.ensure().unwrap();
        let repo = Repo::open_in_memory().await.unwrap();
        let job = repo
            .create_job(&dirs, new_job("metrics-daily", None))
            .await
            .unwrap();

        let first =
            super::record_failure_for_job(&repo, &dirs, &job, "u.service", failed_status(203))
                .await
                .unwrap();
        assert!(first.is_some());
        let second =
            super::record_failure_for_job(&repo, &dirs, &job, "u.service", failed_status(203))
                .await
                .unwrap();
        assert!(second.is_none(), "same failure must not double-insert");

        let runs = repo
            .list_runs(RunFilters {
                job_id: Some(job.id.clone()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(runs.len(), 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn record_failure_fires_post_run_hook() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(&tmp);
        dirs.ensure().unwrap();

        let marker = tmp.path().join("hook-fired");
        let hook = tmp.path().join("hook.sh");
        std::fs::write(
            &hook,
            format!(
                "#!/usr/bin/env bash\necho \"$1 $2\" > {}\n",
                marker.display()
            ),
        )
        .unwrap();
        let mut perm = std::fs::metadata(&hook).unwrap().permissions();
        perm.set_mode(0o755);
        std::fs::set_permissions(&hook, perm).unwrap();

        let repo = Repo::open_in_memory().await.unwrap();
        let job = repo
            .create_job(
                &dirs,
                new_job("metrics-daily", Some(hook.to_string_lossy().into_owned())),
            )
            .await
            .unwrap();

        super::record_failure_for_job(&repo, &dirs, &job, "u.service", failed_status(203))
            .await
            .unwrap()
            .expect("inserted");

        let body = std::fs::read_to_string(&marker).expect("hook must have fired");
        assert!(
            body.contains("metrics-daily") && body.contains("203"),
            "hook got job name + exit code: {body}"
        );
    }

    #[tokio::test]
    async fn record_failure_without_status_uses_unknown_exit() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(&tmp);
        dirs.ensure().unwrap();
        let repo = Repo::open_in_memory().await.unwrap();
        let job = repo
            .create_job(&dirs, new_job("metrics-daily", None))
            .await
            .unwrap();

        let run = super::record_failure_for_job(&repo, &dirs, &job, "u.service", None)
            .await
            .unwrap()
            .expect("inserted");
        assert_eq!(run.exit_code, Some(-1));
    }
}

#[cfg(test)]
mod tests {
    use super::log_writer::*;
    use std::io::Read;

    // Exercises the production classification path (the one the debug test hook
    // bypasses): only a store that is unreachable/locked defers; a reachable
    // store with a bad entry, a present secret and a missing secret all proceed.
    #[test]
    fn locked_secret_detail_defers_only_on_backend_unavailable() {
        use kronloop_core::audit::AuditContext;
        use kronloop_core::secrets::{InMemoryBackend, SecretBackend, SecretError, SecretResult};

        struct ErrBackend(fn(&str) -> SecretError);
        impl SecretBackend for ErrBackend {
            fn set_with_context(&self, _: &str, _: &str, _: &AuditContext) -> SecretResult<()> {
                Ok(())
            }
            fn get_with_context(
                &self,
                name: &str,
                _: &AuditContext,
            ) -> SecretResult<Option<String>> {
                Err((self.0)(name))
            }
            fn delete_with_context(&self, _: &str, _: &AuditContext) -> SecretResult<()> {
                Ok(())
            }
        }

        let keys = vec!["SOME_SECRET".to_string()];

        // Store unreachable/locked -> defer.
        let unavailable = ErrBackend(|n| SecretError::Unavailable(format!("get({n}): down")));
        assert_eq!(
            super::locked_secret_detail(&unavailable, &keys).as_deref(),
            Some("SOME_SECRET: backend locked")
        );

        // Reachable store, malformed/ambiguous entry -> do NOT defer.
        let malformed = ErrBackend(|n| SecretError::Backend(format!("get({n}): bad encoding")));
        assert!(super::locked_secret_detail(&malformed, &keys).is_none());

        // Present secret -> no defer.
        let present = InMemoryBackend::new();
        present.set("SOME_SECRET", "value").unwrap();
        assert!(super::locked_secret_detail(&present, &keys).is_none());

        // Missing entry (Ok(None)) -> no defer (today's behaviour).
        let missing = InMemoryBackend::new();
        assert!(super::locked_secret_detail(&missing, &keys).is_none());

        // No listed secrets -> no defer.
        assert!(super::locked_secret_detail(&missing, &[]).is_none());
    }

    #[tokio::test]
    async fn writer_prefixes_timestamps_per_line() {
        let tmp = tempfile::NamedTempFile::new().unwrap();
        let path = tmp.path().to_path_buf();
        let mut w = TimestampingWriter::open(&path).await.unwrap();
        w.write_line(b"hello\n", Stream::Stdout).await.unwrap();
        w.write_line(b"oops\n", Stream::Stderr).await.unwrap();
        drop(w);

        let mut s = String::new();
        std::fs::File::open(&path)
            .unwrap()
            .read_to_string(&mut s)
            .unwrap();
        let lines: Vec<&str> = s.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("OUT") && lines[0].contains("hello"));
        assert!(lines[1].contains("ERR") && lines[1].contains("oops"));
    }

    #[test]
    fn hook_env_is_job_env_plus_the_runs_secrets() {
        let job_env: std::collections::BTreeMap<String, String> = [
            ("PLAIN".to_string(), "p".to_string()),
            ("NTFY_TOPIC".to_string(), "stale".to_string()),
            ("GONE".to_string(), "stale".to_string()),
        ]
        .into();
        let secrets = vec![
            ("NTFY_TOPIC".to_string(), Some("fresh".to_string())),
            ("GONE".to_string(), None),
            ("EXTRA".to_string(), Some("x".to_string())),
        ];
        let env = super::hook_env(Some(&job_env), &secrets);
        assert_eq!(env.get("PLAIN").map(String::as_str), Some("p"));
        assert_eq!(env.get("NTFY_TOPIC").map(String::as_str), Some("fresh"));
        assert_eq!(env.get("EXTRA").map(String::as_str), Some("x"));
        assert!(!env.contains_key("GONE"));
        assert!(super::hook_env(None, &[]).is_empty());
    }

    #[test]
    fn inject_secrets_adds_present_keys() {
        use kronloop_core::audit::AuditContext;
        use kronloop_core::secrets::{InMemoryBackend, SecretBackend};

        let backend = InMemoryBackend::new();
        backend
            .set_with_context("GITHUB_TOKEN", "abc", &AuditContext::Unknown)
            .unwrap();
        let mut env = std::collections::BTreeMap::new();
        let ctx = AuditContext::JobRun {
            job_id: "j1".into(),
            run_id: "r1".into(),
        };
        super::inject_secrets(&mut env, &["GITHUB_TOKEN".into()], &backend, &ctx);
        assert_eq!(env.get("GITHUB_TOKEN").map(String::as_str), Some("abc"));
    }

    #[test]
    fn inject_secrets_skips_missing_keys_without_failing() {
        use kronloop_core::audit::AuditContext;
        use kronloop_core::secrets::InMemoryBackend;

        let backend = InMemoryBackend::new();
        let mut env = std::collections::BTreeMap::new();
        let ctx = AuditContext::JobRun {
            job_id: "j1".into(),
            run_id: "r1".into(),
        };
        super::inject_secrets(&mut env, &["GITHUB_TOKEN".into()], &backend, &ctx);
        assert!(!env.contains_key("GITHUB_TOKEN"));
    }

    #[test]
    fn inject_secrets_removes_stale_value_on_keyring_miss() {
        // Regression test: `env` can already hold a value for `key_name`
        // before `inject_secrets` runs (e.g. from a `job.env` snapshot). A
        // keyring miss used to leave that stale value in place, making a
        // dead secret indistinguishable from a live one — this is exactly
        // how jobs kept running on a six-week-old Threads token with zero
        // errors. A miss must clear it, not shadow it.
        use kronloop_core::audit::AuditContext;
        use kronloop_core::secrets::InMemoryBackend;

        let backend = InMemoryBackend::new(); // deliberately empty: a miss
        let mut env = std::collections::BTreeMap::new();
        env.insert("GITHUB_TOKEN".to_string(), "stale-frozen-value".to_string());
        let ctx = AuditContext::JobRun {
            job_id: "j1".into(),
            run_id: "r1".into(),
        };
        super::inject_secrets(&mut env, &["GITHUB_TOKEN".into()], &backend, &ctx);
        assert!(
            !env.contains_key("GITHUB_TOKEN"),
            "a keyring miss must not leave a pre-existing value in place"
        );
    }

    #[test]
    fn inject_secrets_through_auditing_backend_produces_job_run_rows() {
        use kronloop_core::audit::{AuditContext, AuditSink, AuditingBackend, InMemoryAuditSink};
        use kronloop_core::secrets::{InMemoryBackend, SecretBackend};
        use std::sync::Arc;

        let inner_sink = Arc::new(InMemoryAuditSink::new());
        let sink: Arc<dyn AuditSink> = inner_sink.clone();
        let inner_backend = InMemoryBackend::new();
        inner_backend
            .set_with_context("GITHUB_TOKEN", "abc", &AuditContext::Unknown)
            .unwrap();
        inner_backend
            .set_with_context("THREADS_ACCESS_TOKEN", "def", &AuditContext::Unknown)
            .unwrap();
        let backend = AuditingBackend::new(inner_backend, sink, Box::new(|_| false));

        let mut env = std::collections::BTreeMap::new();
        let ctx = AuditContext::JobRun {
            job_id: "job-1".into(),
            run_id: "run-1".into(),
        };
        super::inject_secrets(
            &mut env,
            &["GITHUB_TOKEN".into(), "THREADS_ACCESS_TOKEN".into()],
            &backend,
            &ctx,
        );

        // env is populated
        assert_eq!(env.len(), 2);

        // 2 setup `set` events from the priming, then 2 `get` events from injection
        let events = inner_sink.events();
        let get_events: Vec<_> = events.iter().filter(|e| e.action == "get").collect();
        assert_eq!(get_events.len(), 2);
        for ev in &get_events {
            assert!(ev.success);
            assert_eq!(ev.context.kind_str(), "job_run");
            match &ev.context {
                AuditContext::JobRun { job_id, run_id } => {
                    assert_eq!(job_id, "job-1");
                    assert_eq!(run_id, "run-1");
                }
                _ => panic!("expected JobRun context"),
            }
        }
    }
}
