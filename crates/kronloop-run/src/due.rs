//! Due-check mode (`kronloop-run --due-check`, the `kronloop-due-check`
//! system job, every 15 minutes) and the end-of-run due check (spec §7.1).
//!
//! No model, no bot lock, a few queries. Dead consolidations are reaped
//! first. A due sleep is started as its own unit (`kronloop-sleep-<slug>-
//! <time>`), the weekly priming check likewise; the started runner takes the
//! claim, so two due-checks in the same second start at most one sleep. The
//! due-check writes no `runs` row itself.

use kronloop_core::db::Repo;
use kronloop_core::kronbot::Kronbot;
use kronloop_core::memory::sleep::SleepTrigger;
use kronloop_core::paths::Dirs;
use kronloop_scheduler::{start_detached, CommandRunner, DriverKind, RealCommandRunner};
use std::path::Path;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DueReport {
    /// Bot ids whose sleep was started.
    pub sleeps_started: Vec<String>,
    /// Bot ids whose weekly priming check was started.
    pub priming_checks_started: Vec<String>,
}

/// The `--trigger` value a started sleep carries.
pub fn trigger_arg(trigger: SleepTrigger) -> &'static str {
    match trigger {
        SleepTrigger::Schedule => "schedule",
        SleepTrigger::DueCheck => "due_check",
        SleepTrigger::Size => "size",
        SleepTrigger::Manual => "manual",
    }
}

pub fn parse_trigger(s: &str) -> Option<SleepTrigger> {
    Some(match s {
        "schedule" => SleepTrigger::Schedule,
        "due_check" => SleepTrigger::DueCheck,
        "size" => SleepTrigger::Size,
        "manual" => SleepTrigger::Manual,
        _ => return None,
    })
}

fn stamp(now: i64) -> String {
    chrono::DateTime::from_timestamp_millis(now)
        .map(|t| t.format("%Y%m%dT%H%M%S").to_string())
        .unwrap_or_else(|| now.to_string())
}

/// `kronloop-sleep-<slug>-<time>`.
pub fn sleep_unit(bot: &Kronbot, now: i64) -> String {
    format!("kronloop-sleep-{}-{}", bot.slug, stamp(now))
}

/// `kronloop-priming-<slug>-<time>`.
pub fn priming_unit(bot: &Kronbot, now: i64) -> String {
    format!("kronloop-priming-{}-{}", bot.slug, stamp(now))
}

/// `kronloop-test-<slug>-<time>`: the owner's memory test with the model.
pub fn test_unit(bot: &Kronbot, now: i64) -> String {
    format!("kronloop-test-{}-{}", bot.slug, stamp(now))
}

/// The due-check with this host's scheduler.
pub async fn run_due_check(
    repo: &Repo,
    dirs: &Dirs,
    runner_path: &Path,
    now: i64,
) -> anyhow::Result<DueReport> {
    run_due_check_with(
        repo,
        dirs,
        &RealCommandRunner,
        DriverKind::current(),
        runner_path,
        now,
    )
    .await
}

/// [`run_due_check`] with a given command runner and driver (tests use a
/// fake runner).
pub async fn run_due_check_with<R: CommandRunner>(
    repo: &Repo,
    dirs: &Dirs,
    runner: &R,
    kind: DriverKind,
    runner_path: &Path,
    now: i64,
) -> anyhow::Result<DueReport> {
    let _ = dirs;
    let reaped = repo.reap_dead_consolidations().await?;
    if reaped > 0 {
        tracing::info!("due-check: {reaped} dead sleeps reaped");
    }
    let mut report = DueReport::default();
    for bot in repo.list_kronbots().await? {
        if !crate::memory_run::is_layout2(&bot) || bot.quarantined_at.is_some() {
            continue;
        }
        match repo.is_due(&bot, now).await {
            Ok(Some(trigger)) => {
                if start_sleep(runner, kind, runner_path, &bot, trigger, now) {
                    report.sleeps_started.push(bot.id.clone());
                    // One upkeep at a time per bot: the priming check waits.
                    continue;
                }
            }
            Ok(None) => {}
            Err(error) => tracing::warn!("due-check: {}: {error}", bot.name),
        }
        match repo.priming_check_due(&bot, now).await {
            Ok(true) => {
                let unit = priming_unit(&bot, now);
                match start_detached(
                    runner,
                    kind,
                    runner_path,
                    &unit,
                    &["--priming-check", &bot.id],
                ) {
                    Ok(()) => report.priming_checks_started.push(bot.id.clone()),
                    Err(error) => tracing::warn!("due-check: {unit}: {error:#}"),
                }
            }
            Ok(false) => {}
            Err(error) => tracing::warn!("due-check: {}: {error}", bot.name),
        }
    }
    Ok(report)
}

/// Starts one sleep as its own unit. `false` when the start failed (logged).
pub fn start_sleep<R: CommandRunner>(
    runner: &R,
    kind: DriverKind,
    runner_path: &Path,
    bot: &Kronbot,
    trigger: SleepTrigger,
    now: i64,
) -> bool {
    let unit = sleep_unit(bot, now);
    match start_detached(
        runner,
        kind,
        runner_path,
        &unit,
        &["--consolidate", &bot.id, "--trigger", trigger_arg(trigger)],
    ) {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!("sleep start {unit}: {error:#}");
            false
        }
    }
}
