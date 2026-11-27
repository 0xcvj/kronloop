use crate::cli::JobRunNow;
use crate::commands::resolve::job_by_ident;
use crate::runtime::Runtime;
use kronloop_core::audit::job_events;
use kronloop_core::job::Job;
use std::process::{Command, Stdio};

pub async fn run(rt: &Runtime, args: JobRunNow) -> anyhow::Result<()> {
    crate::memory_ops::refuse_here("running a job now")?;
    let j = job_by_ident(&rt.repo, &args.ident).await?;
    run_job(rt, &j, &[])
}

/// Runs `j` now, in the foreground, as a manual run. `extra` follows
/// `--job-id <id>` on the runner's command line (`ask again` adds
/// `--preallow <ask_id>`).
pub(crate) fn run_job(rt: &Runtime, j: &Job, extra: &[&str]) -> anyhow::Result<()> {
    job_events::emit_job_run_manual(&*rt.audit_sink, &j.id, &j.name, &rt.ctx);
    // `--job-id` is first-class in kronloop-run (ids are stable where names
    // can be recycled). Env mirrors the GUI's run_now: mark the run as manual
    // and pin the runner to the same data dir this CLI resolved.
    let status = Command::new(&rt.runner_path)
        .args(["--job-id", &j.id])
        .args(extra)
        .env("KRONLOOP_RUN_TRIGGER", "manual")
        .env("KRONLOOP_DATA_DIR", &rt.dirs.data)
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()?;
    if !status.success() {
        anyhow::bail!("kronloop-run exited with {}", status);
    }
    Ok(())
}
