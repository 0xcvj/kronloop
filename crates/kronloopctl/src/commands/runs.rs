//! `kronloopctl runs [--job NAME] [--limit N]`, `runs prune [--dry-run]`,
//! `runs retention [DAYS]` and `kronloopctl logs <RUN_ID> | --job NAME
//! [--tail N]`. Run logs are masked by the runner when they are written, so
//! they are printed as they are.
use super::resolve::job_by_ident;
use crate::runtime::Runtime;
use kronloop_core::memory::localtime;
use kronloop_core::run::{Disposition, Run, RunFilters};
use kronloop_core::run_logs::{self, PruneScope, KEEP_LAST_RUNS, RETENTION_KEY};
use std::collections::HashMap;

#[derive(Debug, clap::Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct RunsArgs {
    #[command(subcommand)]
    pub cmd: Option<RunsCmd>,
    /// Only this job's runs (name or id).
    #[arg(long, value_name = "NAME")]
    pub job: Option<String>,
    /// How many runs to show, newest first.
    #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(i64).range(1..=1000))]
    pub limit: i64,
}

#[derive(Debug, clap::Subcommand)]
pub enum RunsCmd {
    /// Delete run logs older than the retention (`runs retention`). The
    /// newest 20 runs of each job keep their logs; run rows always stay.
    Prune {
        /// List what would be deleted and delete nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Show the log retention in days, or set it (0 = keep every log).
    Retention {
        /// Days to keep run logs; 0 = forever. None = print the setting.
        days: Option<String>,
    },
}

#[derive(Debug, clap::Args)]
pub struct LogsArgs {
    /// The run's id (from `kronloopctl runs`).
    #[arg(required_unless_present = "job", conflicts_with = "job")]
    pub run_id: Option<String>,
    /// The newest run of this job (name or id).
    #[arg(long, value_name = "NAME")]
    pub job: Option<String>,
    /// Only the last N lines.
    #[arg(long, value_name = "N")]
    pub tail: Option<usize>,
}

pub async fn run(rt: &Runtime, args: RunsArgs, json: bool) -> anyhow::Result<()> {
    match args.cmd {
        Some(RunsCmd::Prune { dry_run }) => prune(rt, dry_run, json).await,
        Some(RunsCmd::Retention { days }) => retention(rt, days.as_deref(), json).await,
        None => list(rt, args.job.as_deref(), args.limit, json).await,
    }
}

/// `ok`, `failed`, `timed out`, `running`, `interrupted`, `refused`,
/// `skipped`, `deferred (…)`.
pub fn status(run: &Run) -> &'static str {
    match run.disposition {
        Disposition::DeferredBotBusy => "deferred (bot busy)",
        Disposition::DeferredHostBusy => "deferred (host busy)",
        Disposition::DeferredSecretsLocked => "deferred (secrets locked)",
        Disposition::SkippedUnchanged => "skipped",
        Disposition::ProbeFailed => "refused",
        Disposition::Interrupted => "interrupted",
        Disposition::Executed => match (run.ended_at, run.exit_code) {
            (None, _) => "running",
            _ if run.timed_out => "timed out",
            (_, Some(0)) => "ok",
            (_, Some(kronloop_core::run::INTERRUPTED_EXIT_CODE)) => "interrupted",
            _ => "failed",
        },
    }
}

/// The job's name, or what started a run without a job.
fn who(run: &Run, names: &HashMap<String, String>) -> String {
    if let Some(id) = &run.job_id {
        return names.get(id).cloned().unwrap_or_else(|| id.clone());
    }
    let kind = if run.consolidation_id.is_some() {
        "sleep"
    } else if run.test_run_id.is_some() {
        "memory test"
    } else if run.chat_turn_id.is_some() {
        "chat"
    } else if run.task_attempt_id.is_some() {
        "task"
    } else if run.intention_id.is_some() {
        "intention"
    } else {
        "-"
    };
    format!("({kind})")
}

fn duration_text(ms: Option<i64>) -> String {
    let Some(ms) = ms else {
        return "-".into();
    };
    let s = ms.max(0) / 1000;
    if s < 60 {
        format!("{:.1}s", ms.max(0) as f64 / 1000.0)
    } else if s < 3600 {
        format!("{}m{:02}s", s / 60, s % 60)
    } else {
        format!("{}h{:02}m", s / 3600, (s % 3600) / 60)
    }
}

fn trigger_text(run: &Run) -> String {
    serde_json::to_value(run.trigger)
        .ok()
        .and_then(|v| v.as_str().map(str::to_lowercase))
        .unwrap_or_else(|| format!("{:?}", run.trigger).to_lowercase())
}

async fn list(rt: &Runtime, job: Option<&str>, limit: i64, json: bool) -> anyhow::Result<()> {
    let job_id = match job {
        Some(ident) => Some(job_by_ident(&rt.repo, ident).await?.id),
        None => None,
    };
    let runs = rt
        .repo
        .list_runs(RunFilters {
            job_id,
            limit,
            ..Default::default()
        })
        .await?;
    let names: HashMap<String, String> = rt
        .repo
        .list_jobs(true)
        .await?
        .into_iter()
        .map(|j| (j.id, j.name))
        .collect();
    if json {
        let rows: Vec<serde_json::Value> = runs
            .iter()
            .map(|r| {
                serde_json::json!({
                    "id": r.id,
                    "job_id": r.job_id,
                    "job": who(r, &names),
                    "trigger": trigger_text(r),
                    "started_at": r.started_at,
                    "started": localtime::rfc3339_local(r.started_at),
                    "ended_at": r.ended_at,
                    "duration_ms": r.duration_ms,
                    "exit_code": r.exit_code,
                    "timed_out": r.timed_out,
                    "disposition": r.disposition,
                    "detail": r.disposition_detail,
                    "status": status(r),
                    "log_path": r.log_path,
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&rows)?);
        return Ok(());
    }
    if runs.is_empty() {
        println!("no runs");
        return Ok(());
    }
    let rows: Vec<[String; 7]> = runs
        .iter()
        .map(|r| {
            [
                r.id.clone(),
                who(r, &names),
                trigger_text(r),
                localtime::rfc3339_local(r.started_at).unwrap_or_else(|| r.started_at.to_string()),
                duration_text(r.duration_ms),
                r.exit_code
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "-".into()),
                status(r).to_string(),
            ]
        })
        .collect();
    let header = ["ID", "JOB", "TRIGGER", "START", "DURATION", "EXIT", "STATUS"];
    let mut widths = header.map(str::len);
    for row in &rows {
        for (w, cell) in widths.iter_mut().zip(row) {
            *w = (*w).max(cell.chars().count());
        }
    }
    let line = |cells: &[&str]| {
        let mut out = String::new();
        for (i, cell) in cells.iter().enumerate() {
            if i + 1 == cells.len() {
                out.push_str(cell);
            } else {
                out.push_str(&format!("{cell:<w$}  ", w = widths[i]));
            }
        }
        println!("{out}");
    };
    line(&header);
    for row in &rows {
        line(&row.iter().map(String::as_str).collect::<Vec<_>>());
    }
    Ok(())
}

pub async fn logs(rt: &Runtime, args: LogsArgs) -> anyhow::Result<()> {
    let run = match (&args.run_id, &args.job) {
        (Some(id), _) => rt.repo.get_run(id.trim()).await?,
        (None, Some(ident)) => {
            let job = job_by_ident(&rt.repo, ident).await?;
            rt.repo
                .list_runs(RunFilters {
                    job_id: Some(job.id.clone()),
                    limit: 1,
                    ..Default::default()
                })
                .await?
                .into_iter()
                .next()
                .ok_or_else(|| anyhow::anyhow!("job `{}` has no runs yet", job.name))?
        }
        (None, None) => unreachable!("clap requires a run id or --job"),
    };
    let path = std::path::Path::new(&run.log_path);
    let text = match std::fs::read(path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let days = run_logs::retention_days(&rt.repo).await?;
            let now = chrono::Utc::now().timestamp_millis();
            if run_logs::removed_by_retention(run.started_at, days, now) {
                println!("log removed (older than {days} days)");
                return Ok(());
            }
            anyhow::bail!("the log of run {} is missing: {}", run.id, path.display());
        }
        Err(e) => return Err(anyhow::anyhow!("reading {}: {e}", path.display())),
    };
    let shown: String = match args.tail {
        Some(n) => {
            let lines: Vec<&str> = text.lines().collect();
            let start = lines.len().saturating_sub(n);
            lines[start..]
                .iter()
                .map(|l| format!("{l}\n"))
                .collect()
        }
        None => text,
    };
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    out.write_all(shown.as_bytes())?;
    out.flush()?;
    Ok(())
}

fn size_text(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

async fn prune(rt: &Runtime, dry_run: bool, json: bool) -> anyhow::Result<()> {
    if !dry_run {
        crate::memory_ops::refuse_here("deleting run logs")?;
    }
    let now = chrono::Utc::now().timestamp_millis();
    let report = run_logs::prune_logs(&rt.repo, &rt.dirs, PruneScope::All, now, dry_run).await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else if report.retention_days == 0 {
        println!("log retention is off ({RETENTION_KEY} = 0): every log is kept");
    } else {
        let verb = if dry_run { "would remove" } else { "removed" };
        if dry_run {
            for log in &report.removed {
                println!("{}", log.path);
            }
        }
        println!(
            "{verb} {} run log(s), {} (older than {} days; the newest {KEEP_LAST_RUNS} runs of each job keep theirs, run rows stay)",
            report.removed.len(),
            size_text(report.bytes),
            report.retention_days
        );
    }
    for (path, why) in &report.failed {
        eprintln!("could not remove {path}: {why}");
    }
    if !report.failed.is_empty() {
        anyhow::bail!("{} run log(s) could not be removed", report.failed.len());
    }
    Ok(())
}

async fn retention(rt: &Runtime, days: Option<&str>, json: bool) -> anyhow::Result<()> {
    if let Some(value) = days {
        crate::memory_ops::refuse_here("changing the log retention")?;
        let days = run_logs::parse_retention(value)?;
        rt.repo.settings_set(RETENTION_KEY, &days.to_string()).await?;
    }
    let days = run_logs::retention_days(&rt.repo).await?;
    if json {
        println!("{}", serde_json::json!({ RETENTION_KEY: days }));
    } else if days == 0 {
        println!("{RETENTION_KEY} = 0 (every run log is kept)");
    } else {
        println!(
            "{RETENTION_KEY} = {days} (logs older than {days} days are deleted; the newest {KEEP_LAST_RUNS} runs of each job keep theirs)"
        );
    }
    Ok(())
}

/// The `doctor` line for the log retention (`info`).
pub async fn doctor_check(rt: &Runtime) -> super::doctor::Check {
    use super::doctor::{Check, Level};
    let (level, message) = match run_logs::retention_days(&rt.repo).await {
        Ok(0) => (Level::Info, "Run logs: kept forever (runs.log_retention_days = 0)".to_string()),
        Ok(days) => (
            Level::Info,
            format!(
                "Run logs: kept {days} days, the newest {KEEP_LAST_RUNS} runs of each job always (runs.log_retention_days)"
            ),
        ),
        Err(e) => (Level::Warn, format!("Run logs: {e}")),
    };
    Check {
        level,
        check: "log_retention",
        job: None,
        fix: (level == Level::Warn).then(|| "kronloopctl runs retention 90".to_string()),
        message,
    }
}
