//! The end of a job run: prune this job's old logs (best effort) and, when
//! the run failed, alert the owner through the notifier. Neither ever
//! changes the run's exit code or fails the run.

use kronloop_core::audit::AuditContext;
use kronloop_core::db::Repo;
use kronloop_core::job::Job;
use kronloop_core::memory::notifier::{self, Notifier, NotifyEvent, NotifyKind, NOTIFIER_KEY};
use kronloop_core::paths::Dirs;
use kronloop_core::run_logs::{self, PruneScope};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Why a run counts as failed, for the alert text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub reason: String,
    /// The run's exit code, when it has one (a deferred or refused run has
    /// none).
    pub exit: Option<i32>,
}

impl Failure {
    pub fn new(reason: impl Into<String>, exit: Option<i32>) -> Failure {
        Failure {
            reason: reason.into(),
            exit,
        }
    }

    /// A finished run: `None` when it succeeded.
    pub fn of_exit(exit_code: i32, timed_out: bool) -> Option<Failure> {
        if timed_out {
            Some(Failure::new("timed out", Some(exit_code)))
        } else if exit_code != 0 {
            Some(Failure::new("non-zero exit", Some(exit_code)))
        } else {
            None
        }
    }
}

/// "Kronloop on <host>: <job> failed (<reason>, exit N). Log: kronloopctl logs <run-id>"
pub fn alert_text(host: &str, job: &str, failure: &Failure, run_id: &str) -> String {
    let what = match failure.exit {
        Some(code) => format!("{}, exit {code}", failure.reason),
        None => failure.reason.clone(),
    };
    format!("Kronloop on {host}: {job} failed ({what}). Log: kronloopctl logs {run_id}")
}

/// The owner's notifier for `setting` (the value of [`NOTIFIER_KEY`]); the
/// webhook URL is read from the store in use with `ctx`.
///
/// Debug builds only: `test-file` appends each event to
/// `<data>/notifier-events.log` (see `consolidate::TEST_NOTIFIER_FILE`).
pub async fn notifier_for(
    repo: &Repo,
    dirs: &Dirs,
    setting: Option<&str>,
    ctx: &AuditContext,
) -> Box<dyn Notifier> {
    #[cfg(debug_assertions)]
    if setting == Some("test-file") {
        return Box::new(FileNotifier(
            dirs.data.join(crate::consolidate::TEST_NOTIFIER_FILE),
        ));
    }
    notifier::open_notifier(repo, dirs, setting, ctx).await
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

/// Deletes this job's run logs past the retention. Best effort: errors are
/// logged.
pub async fn prune_job_logs(repo: &Repo, dirs: &Dirs, job_id: &str) {
    let now = chrono::Utc::now().timestamp_millis();
    match run_logs::prune_logs(repo, dirs, PruneScope::Job(job_id), now, false).await {
        Ok(report) => {
            if !report.removed.is_empty() {
                tracing::info!(
                    removed = report.removed.len(),
                    bytes = report.bytes,
                    "removed old run logs of this job (older than {} days)",
                    report.retention_days
                );
            }
            for (path, why) in &report.failed {
                tracing::warn!("could not remove old run log {path}: {why}");
            }
        }
        Err(error) => tracing::warn!(%error, "pruning old run logs failed"),
    }
}

/// The wait for one alert, the webhook's own 10 s included.
const ALERT_WAIT: Duration = Duration::from_secs(15);

/// Sends the failure alert of a run through the owner's channel and writes
/// the outcome to the run log. `none` sends nothing and writes nothing.
pub async fn alert_failure(
    repo: &Repo,
    dirs: &Dirs,
    job: &Job,
    run_id: &str,
    log_path: &Path,
    failure: &Failure,
) {
    let setting = match repo.settings_get(NOTIFIER_KEY).await {
        Ok(v) => v,
        Err(error) => {
            tracing::warn!(%error, "alert not sent: the notifier setting can't be read");
            return;
        }
    };
    let channel = setting.as_deref().unwrap_or(notifier::NOTIFIER_DEFAULT);
    if channel == "none" {
        return;
    }
    let ctx = AuditContext::JobRun {
        job_id: job.id.clone(),
        run_id: run_id.to_string(),
    };
    let notifier = notifier_for(repo, dirs, Some(channel), &ctx).await;
    let event = NotifyEvent {
        kind: NotifyKind::Alert,
        bot_id: job.kronbot_id.clone(),
        bot_name: Some(job.name.clone()),
        text: alert_text(&notifier::host_name(), &job.name, failure, run_id),
        dedupe_id: format!("run-failed-{run_id}"),
    };
    let sent = tokio::time::timeout(
        ALERT_WAIT,
        tokio::task::spawn_blocking(move || notifier.notify(&event)),
    )
    .await;
    let line = match sent {
        Ok(Ok(Ok(()))) => format!("failure alert sent ({channel})"),
        Ok(Ok(Err(error))) => format!("failure alert not sent ({channel}): {error}"),
        Ok(Err(error)) => format!("failure alert not sent ({channel}): {error}"),
        Err(_) => format!(
            "failure alert not sent ({channel}): no answer within {} s",
            ALERT_WAIT.as_secs()
        ),
    };
    if line.contains("not sent") {
        tracing::warn!("{line}");
    } else {
        tracing::info!("{line}");
    }
    crate::memory_run::write_lines(log_path, &[line]).await;
}

/// Everything at the end of a job run: prune, then alert on a failure.
pub async fn finish(
    repo: &Repo,
    dirs: &Dirs,
    job: &Job,
    run_id: &str,
    log_path: &Path,
    failure: Option<Failure>,
) {
    prune_job_logs(repo, dirs, &job.id).await;
    if let Some(failure) = failure {
        alert_failure(repo, dirs, job, run_id, log_path, &failure).await;
    }
}

/// [`finish`] for a run row the runner just wrote (a deferred or refused run).
pub async fn finish_row(
    repo: &Repo,
    dirs: &Dirs,
    job: &Job,
    run: &kronloop_core::run::Run,
    failure: Option<Failure>,
) {
    finish(
        repo,
        dirs,
        job,
        &run.id,
        &PathBuf::from(&run.log_path),
        failure,
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alert_text_names_host_job_reason_exit_and_the_log_command() {
        let f = Failure::of_exit(3, false).unwrap();
        assert_eq!(
            alert_text("grndlab", "metrics-daily", &f, "run-1"),
            "Kronloop on grndlab: metrics-daily failed (non-zero exit, exit 3). \
             Log: kronloopctl logs run-1"
        );
        let f = Failure::new("deferred: the secret store is locked", None);
        assert_eq!(
            alert_text("h", "j", &f, "r"),
            "Kronloop on h: j failed (deferred: the secret store is locked). Log: kronloopctl logs r"
        );
        assert_eq!(
            Failure::of_exit(124, true).unwrap().reason,
            "timed out",
            "a timeout wins over the exit code"
        );
        assert!(Failure::of_exit(0, false).is_none());
    }
}
