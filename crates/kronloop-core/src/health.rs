use crate::{
    db::Repo,
    runner_path::{locate_runner_default, RunnerLocation},
    secrets::{KeyringBackend, SecretBackend},
};
use serde::Serialize;
use std::{future::Future, path::PathBuf, time::Duration};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Ok,
    Warn,
    Error,
}
#[derive(Debug, Clone, Serialize)]
pub struct Segment {
    pub level: Level,
    pub label: String,
    pub detail: Option<String>,
}
#[derive(Debug, Clone, Serialize)]
pub struct HealthReport {
    pub claude: Segment,
    pub keyring: Segment,
    pub scheduler: Segment,
    pub runner: Segment,
    pub next_fire_ms: Option<i64>,
    pub version: String,
    pub kronbot_ready: bool,
}
#[derive(Debug, Clone, Serialize)]
pub enum ProbeResult<T> {
    Ok(T),
    Failed(String),
    TimedOut,
}
#[derive(Debug, Clone, Serialize)]
pub struct ProbeInputs {
    pub claude_path: Option<PathBuf>,
    pub auth: ProbeResult<bool>,
    pub help_text: ProbeResult<String>,
    pub keyring: ProbeResult<()>,
    pub scheduler: ProbeResult<usize>,
    pub enabled_jobs: usize,
    pub runner: RunnerLocation,
    pub next_fire_ms: Option<i64>,
    pub version: String,
}
fn segment(level: Level, label: impl Into<String>, detail: Option<String>) -> Segment {
    Segment {
        level,
        label: label.into(),
        detail,
    }
}
fn problem<T>(probe: &ProbeResult<T>) -> Option<String> {
    match probe {
        ProbeResult::Ok(_) => None,
        ProbeResult::Failed(message) => Some(message.clone()),
        ProbeResult::TimedOut => Some("Probe timed out after 3 seconds".into()),
    }
}
pub fn summarize(i: ProbeInputs) -> HealthReport {
    let kronbot_ready = i.claude_path.is_some()
        && matches!(&i.help_text, ProbeResult::Ok(text) if text.contains("--agents") && text.contains("--append-system-prompt"));
    let claude = if i.claude_path.is_none() {
        segment(Level::Error, "Claude Code not found", None)
    } else if let Some(detail) = problem(&i.auth) {
        segment(Level::Warn, "Claude Code: auth unavailable", Some(detail))
    } else if matches!(i.auth, ProbeResult::Ok(false)) {
        segment(Level::Warn, "Claude Code: not signed in", None)
    } else if !kronbot_ready {
        segment(
            Level::Warn,
            "Claude Code: Kronbot support unavailable",
            problem(&i.help_text)
                .or_else(|| Some("Requires --agents and --append-system-prompt".into())),
        )
    } else {
        segment(Level::Ok, "Claude Code", None)
    };
    let keyring = match problem(&i.keyring) {
        Some(detail) => segment(Level::Warn, "Keyring locked", Some(detail)),
        None => segment(Level::Ok, "Keyring", None),
    };
    let scheduler = match i.scheduler {
        ProbeResult::Ok(n) if n == i.enabled_jobs => segment(Level::Ok, "Scheduler", None),
        ProbeResult::Ok(n) => segment(
            Level::Warn,
            format!("Scheduler out of sync ({n}/{})", i.enabled_jobs),
            None,
        ),
        other => segment(Level::Warn, "Scheduler unavailable", problem(&other)),
    };
    let runner = match i.runner {
        RunnerLocation::Found(_) => segment(Level::Ok, "Runner", None),
        RunnerLocation::Missing { expected } => segment(
            Level::Error,
            "Runner missing",
            Some(expected.display().to_string()),
        ),
    };
    HealthReport {
        claude,
        keyring,
        scheduler,
        runner,
        next_fire_ms: i.next_fire_ms,
        version: i.version,
        kronbot_ready,
    }
}

async fn bounded<T>(future: impl Future<Output = ProbeResult<T>>) -> ProbeResult<T> {
    match tokio::time::timeout(Duration::from_secs(3), future).await {
        Ok(result) => result,
        Err(_) => ProbeResult::TimedOut,
    }
}
async fn command(path: &std::path::Path, args: &[&str]) -> ProbeResult<String> {
    bounded(async {
        match tokio::process::Command::new(path)
            .args(args)
            .kill_on_drop(true)
            .output()
            .await
        {
            Ok(out) if out.status.success() => {
                ProbeResult::Ok(String::from_utf8_lossy(&out.stdout).into_owned())
            }
            // Never expose stdout/stderr from auth: they can contain account details.
            _ => ProbeResult::Failed("Claude Code probe failed".into()),
        }
    })
    .await
}
fn find_claude() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "claude.exe"
    } else {
        "claude"
    };
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|p| {
            if !p.is_file() {
                return false;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                return p
                    .metadata()
                    .map(|m| m.permissions().mode() & 0o111 != 0)
                    .unwrap_or(false);
            }
            #[cfg(not(unix))]
            {
                true
            }
        })
}

/// The caller supplies an async scheduler-list adapter because the scheduler
/// crate depends on core. Blocking drivers must be run in spawn_blocking.
/// The adapter is polled inside the same three-second deadline as other probes.
pub async fn run_probes(
    repo: &Repo,
    scheduler: impl Future<Output = ProbeResult<usize>>,
    version: &str,
) -> HealthReport {
    let claude_path = find_claude();
    let auth_probe = async {
        let Some(path) = claude_path.as_ref() else {
            return ProbeResult::Failed("Claude Code not found".into());
        };
        match command(path, &["auth", "status", "--json"]).await {
            ProbeResult::Ok(text) => match serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|v| v.get("loggedIn").and_then(|v| v.as_bool()))
            {
                Some(value) => ProbeResult::Ok(value),
                None => ProbeResult::Failed("Invalid auth status response".into()),
            },
            ProbeResult::Failed(message) => ProbeResult::Failed(message),
            ProbeResult::TimedOut => ProbeResult::TimedOut,
        }
    };
    let help_probe = async {
        match claude_path.as_ref() {
            Some(path) => command(path, &["--help"]).await,
            None => ProbeResult::Failed("Claude Code not found".into()),
        }
    };
    let keyring_probe = bounded(async {
        match tokio::task::spawn_blocking(|| {
            KeyringBackend::new()
                .get("__kronloop_health_probe")
                .map(|_| ())
        })
        .await
        {
            Ok(Ok(())) => ProbeResult::Ok(()),
            _ => ProbeResult::Failed("Keyring probe failed".into()),
        }
    });
    let jobs_probe = tokio::time::timeout(Duration::from_secs(3), repo.list_jobs(false));
    let (auth, help_text, keyring, mut scheduler, jobs) = tokio::join!(
        auth_probe,
        help_probe,
        keyring_probe,
        bounded(scheduler),
        jobs_probe
    );
    let now = chrono::Utc::now();
    let (enabled_jobs, next_fire_ms) = match jobs {
        Ok(Ok(jobs)) => {
            let enabled: Vec<_> = jobs.iter().filter(|j| j.enabled).collect();
            let next = enabled
                .iter()
                .filter_map(|j| crate::cron::next_fire_after(&j.cron, now).ok())
                .map(|t| t.timestamp_millis())
                .min();
            (enabled.len(), next)
        }
        _ => {
            scheduler = ProbeResult::Failed("Unable to read enabled jobs".into());
            (0, None)
        }
    };
    let runner = locate_runner_default().unwrap_or_else(|_| RunnerLocation::Missing {
        expected: "kronloop-run".into(),
    });
    summarize(ProbeInputs {
        claude_path,
        auth,
        help_text,
        keyring,
        scheduler,
        enabled_jobs,
        runner,
        next_fire_ms,
        version: version.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn inputs() -> ProbeInputs {
        ProbeInputs {
            claude_path: Some("claude".into()),
            auth: ProbeResult::Ok(true),
            help_text: ProbeResult::Ok("--agents --append-system-prompt".into()),
            keyring: ProbeResult::Ok(()),
            scheduler: ProbeResult::Ok(3),
            enabled_jobs: 3,
            runner: RunnerLocation::Found("runner".into()),
            next_fire_ms: Some(123),
            version: "0.5.1".into(),
        }
    }
    #[test]
    fn all_ok_is_ok() {
        let r = summarize(inputs());
        for s in [&r.claude, &r.keyring, &r.scheduler, &r.runner] {
            assert_eq!(s.level, Level::Ok);
        }
        assert!(r.kronbot_ready);
        assert_eq!(r.next_fire_ms, Some(123));
        assert_eq!(serde_json::to_value(Level::Ok).unwrap(), "ok");
    }
    #[test]
    fn missing_claude_is_error_with_copy() {
        let mut i = inputs();
        i.claude_path = None;
        let r = summarize(i);
        assert_eq!(r.claude.level, Level::Error);
        assert_eq!(r.claude.label, "Claude Code not found");
        assert!(!r.kronbot_ready);
    }
    #[test]
    fn logged_out_is_warn() {
        let mut i = inputs();
        i.auth = ProbeResult::Ok(false);
        let r = summarize(i);
        assert_eq!(r.claude.level, Level::Warn);
        assert_eq!(r.claude.label, "Claude Code: not signed in");
    }
    #[test]
    fn probe_timeout_yields_warning_not_hang() {
        let mut i = inputs();
        i.auth = ProbeResult::TimedOut;
        let r = summarize(i);
        assert_eq!(r.claude.level, Level::Warn);
        assert!(r.claude.detail.unwrap().contains("timed out"));
    }
    #[test]
    fn scheduler_mismatch_counts() {
        let mut i = inputs();
        i.scheduler = ProbeResult::Ok(2);
        let r = summarize(i);
        assert_eq!(r.scheduler.level, Level::Warn);
        assert_eq!(r.scheduler.label, "Scheduler out of sync (2/3)");
    }
    #[test]
    fn kronbot_ready_requires_both_flags() {
        for text in ["--agents", "--append-system-prompt", ""] {
            let mut i = inputs();
            i.help_text = ProbeResult::Ok(text.into());
            assert!(!summarize(i).kronbot_ready);
        }
        assert!(summarize(inputs()).kronbot_ready);
    }
}
