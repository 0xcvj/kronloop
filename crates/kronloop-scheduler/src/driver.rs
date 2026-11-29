use anyhow::Result;
use kronloop_core::job::Job;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledEntry {
    pub job_uuid: String,
    pub name: String,
    pub cron: String,
}

/// A unit whose on-disk content no longer matched the freshly-rendered
/// content (wrong runner path, stale template, missing file, …) and was
/// rewritten during `reconcile`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairedUnit {
    pub job_uuid: String,
    pub name: String,
}

/// A scheduler-level failure observed during `reconcile` for which the
/// runner may never have started (e.g. systemd `203/EXEC`). The caller is
/// responsible for backfilling a failed run row if none covers it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailedUnitObservation {
    pub job_uuid: String,
    pub name: String,
    /// Full scheduler unit name (e.g. `kronloop-metrics-daily-<uuid>.service`).
    pub unit: String,
    /// systemd `Result=` (e.g. `exit-code`, `signal`).
    pub result: String,
    /// Main-process exit status as reported by the scheduler; `-1` when unknown.
    pub exit_code: i32,
    /// Wall-clock timestamps of the failed invocation, when the scheduler
    /// exposes them (`--timestamp=unix`); `None` when unparseable.
    pub started_at_ms: Option<i64>,
    pub exited_at_ms: Option<i64>,
}

/// A unit observed in a *settled* (definitely not running) state during
/// `reconcile`. Any `runs` row of this job still missing `ended_at` cannot be
/// in flight — the runner was killed before recording completion (machine
/// suspended/rebooted mid-run) — so the caller may close it as interrupted.
/// Units whose state is active/activating, or unknown (probe failed), are
/// deliberately never reported here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InactiveUnitObservation {
    pub job_uuid: String,
    pub name: String,
    /// Full scheduler unit name (e.g. `kronloop-metrics-daily-<uuid>.service`).
    pub unit: String,
    /// The settled state observed (`inactive` or `failed`).
    pub active_state: String,
}

/// An enabled job whose scheduler files on disk differ from what this
/// version would write (an older template or runner path after an upgrade,
/// or a missing file). `reconcile` rewrites them. With `job_uuid` `None` it
/// is a file shared by all jobs (systemd's failure-handler template).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitDrift {
    pub job_uuid: Option<String>,
    pub name: Option<String>,
    /// Unit name without the folder (`kronloop-<slug>-<uuid>`, or the template file name).
    pub unit: String,
    /// True when a file is missing; false when it is there with other content.
    pub missing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconcileError {
    pub job_uuid: String,
    pub name: String,
    pub message: String,
}

/// An enabled job whose cron expression could not be translated to the
/// scheduler's native schedule format. Per the "translation fails ⇒ no unit
/// written" contract the job is NOT scheduled, so callers must surface this
/// loudly — an enabled job that silently never fires is exactly the failure
/// mode this field exists to prevent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UntranslatableJob {
    pub job_uuid: String,
    pub name: String,
    pub cron: String,
    pub message: String,
}

/// Summary of a `reconcile` pass, for logging/audit by the caller.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconcileReport {
    pub repaired: Vec<RepairedUnit>,
    pub failed_units: Vec<FailedUnitObservation>,
    /// Units in a settled state: their open run rows are orphans to reap.
    pub inactive_units: Vec<InactiveUnitObservation>,
    /// Enabled jobs whose cron failed to translate — they have NO scheduler
    /// unit and will never fire until the cron is fixed.
    pub untranslatable: Vec<UntranslatableJob>,
    pub errors: Vec<ReconcileError>,
}

pub trait SchedulerDriver: Send + Sync {
    fn install(&self, job: &Job, runner_path: &Path) -> Result<()>;
    fn uninstall(&self, job_uuid: &str) -> Result<()>;
    fn list(&self) -> Result<Vec<InstalledEntry>>;
    fn is_installed(&self, job_uuid: &str) -> Result<bool> {
        Ok(self.list()?.iter().any(|e| e.job_uuid == job_uuid))
    }
    /// Re-render every enabled, non-deleted job's scheduler entry with the
    /// currently-resolved `runner_path` and rewrite any whose on-disk content
    /// drifted. Also scans for exec-layer failures the runner never recorded.
    ///
    /// Default is a no-op so drivers without drift semantics (cron, launchd,
    /// Task Scheduler) keep compiling; the systemd driver overrides this.
    fn reconcile(&self, _jobs: &[Job], _runner_path: &Path) -> Result<ReconcileReport> {
        Ok(ReconcileReport::default())
    }
    /// Read-only: which enabled, non-deleted jobs' units on disk differ from
    /// what `reconcile` would write now. Writes nothing. `None` when the
    /// driver has no drift check (same drivers as `reconcile`'s no-op).
    fn unit_drift(&self, _jobs: &[Job], _runner_path: &Path) -> Result<Option<Vec<UnitDrift>>> {
        Ok(None)
    }
    /// Removes what the driver shares between jobs (systemd's failure-handler
    /// template), for `kronloopctl uninstall` after every job's unit is gone.
    /// Default: nothing shared.
    fn remove_shared_units(&self) -> Result<()> {
        Ok(())
    }
}

/// Abstraction over `std::process::Command` so tests can supply fake output.
pub trait CommandRunner: Send + Sync {
    fn run(&self, program: &str, args: &[&str], stdin: Option<&str>) -> Result<CmdOutput>;
}

#[derive(Debug, Clone)]
pub struct CmdOutput {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
}

pub struct RealCommandRunner;
impl CommandRunner for RealCommandRunner {
    fn run(&self, program: &str, args: &[&str], stdin: Option<&str>) -> Result<CmdOutput> {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let mut cmd = Command::new(program);
        cmd.args(args);
        if stdin.is_some() {
            cmd.stdin(Stdio::piped());
        }
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn()?;
        if let Some(s) = stdin {
            child.stdin.as_mut().unwrap().write_all(s.as_bytes())?;
        }
        let out = child.wait_with_output()?;
        Ok(CmdOutput {
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            code: out.status.code().unwrap_or(-1),
        })
    }
}
