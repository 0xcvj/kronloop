use crate::{
    db::Repo,
    runner_path::{locate_runner_default, RunnerLocation},
    runtime::{LocalProvider, RuntimeKind, RuntimeSpec},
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
pub struct RuntimeHealth {
    pub kind: RuntimeKind,
    pub segment: Segment,
}
#[derive(Debug, Clone, Serialize)]
pub struct HealthReport {
    pub runtimes: Vec<RuntimeHealth>,
    pub claude: Segment,
    pub keyring: Segment,
    pub scheduler: Segment,
    pub runner: Segment,
    /// Kronbot memory: the worst level across bots; names quarantined bots.
    pub memory: Segment,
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
    pub used_runtimes: Vec<RuntimeSpec>,
    pub codex_path: Option<PathBuf>,
    pub gemini_path: Option<PathBuf>,
    pub codex_auth: ProbeResult<bool>,
    pub ollama_up: ProbeResult<bool>,
    pub gemini_auth: ProbeResult<Option<bool>>,
    pub claude_path: Option<PathBuf>,
    pub auth: ProbeResult<bool>,
    pub help_text: ProbeResult<String>,
    pub keyring: ProbeResult<()>,
    pub scheduler: ProbeResult<usize>,
    pub enabled_jobs: usize,
    pub runner: RunnerLocation,
    pub memory: Segment,
    pub next_fire_ms: Option<i64>,
    pub version: String,
    /// `claude --version`, first word (`2.1.332`); `None` when unknown.
    pub claude_version: Option<String>,
    /// An enabled job runs with "Full access, ask first".
    pub ask_first_jobs: bool,
    /// An enabled boxed job exists and the box probe failed: its reason.
    pub box_unavailable: Option<String>,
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
    let mut runtimes = Vec::new();
    for kind in [
        RuntimeKind::Codex,
        RuntimeKind::Retired(crate::runtime::RetiredRuntime::Gemini),
    ] {
        if !i.used_runtimes.iter().any(|spec| spec.kind == kind) {
            continue;
        }
        let health = match kind {
            RuntimeKind::Codex if i.codex_path.is_none() => segment(
                Level::Error,
                "Codex not found",
                Some("npm i -g @openai/codex".into()),
            ),
            RuntimeKind::Codex => match &i.codex_auth {
                ProbeResult::Ok(true) => segment(Level::Ok, "Codex", None),
                ProbeResult::Ok(false) => segment(
                    Level::Warn,
                    "Codex: not signed in",
                    Some("run `codex login`".into()),
                ),
                other => segment(Level::Warn, "Codex: auth unavailable", problem(other)),
            },
            RuntimeKind::Retired(crate::runtime::RetiredRuntime::Gemini)
                if i.gemini_path.is_none() =>
            {
                segment(
                    Level::Error,
                    "Gemini not found",
                    Some("npm i -g @google/gemini-cli".into()),
                )
            }
            RuntimeKind::Retired(crate::runtime::RetiredRuntime::Gemini) => match &i.gemini_auth {
                ProbeResult::Ok(Some(true)) => segment(Level::Ok, "Gemini", None),
                ProbeResult::Ok(Some(false)) => segment(
                    Level::Warn,
                    "Gemini: not signed in",
                    Some("run `gemini` to sign in".into()),
                ),
                ProbeResult::Ok(None) => {
                    segment(Level::Ok, "Gemini", Some("auth not checked".into()))
                }
                other => segment(Level::Warn, "Gemini: auth unavailable", problem(other)),
            },
            _ => unreachable!(),
        };
        runtimes.push(RuntimeHealth {
            kind,
            segment: health,
        });
        if kind == RuntimeKind::Codex
            && i.used_runtimes
                .iter()
                .any(|spec| spec.kind == kind && spec.local_provider == Some(LocalProvider::Ollama))
            && !matches!(i.ollama_up, ProbeResult::Ok(true))
        {
            runtimes.push(RuntimeHealth {
                kind,
                segment: segment(
                    Level::Warn,
                    "Ollama not running",
                    Some("run `ollama serve`".into()),
                ),
            });
        }
    }
    if i.ask_first_jobs && i.claude_path.is_some() {
        let checked = i
            .claude_version
            .as_deref()
            .is_some_and(|v| crate::ask::ASK_FIRST_CHECKED_CLAUDE.contains(&v));
        if !checked {
            let version = i.claude_version.as_deref().unwrap_or("(version unknown)");
            runtimes.push(RuntimeHealth {
                kind: RuntimeKind::Claude,
                segment: segment(
                    Level::Warn,
                    format!("Claude Code {version} not checked with Ask me first"),
                    Some(format!(
                        "Checked versions: {}",
                        crate::ask::ASK_FIRST_CHECKED_CLAUDE.join(", ")
                    )),
                ),
            });
        }
    }
    if let Some(reason) = i.box_unavailable.as_deref() {
        runtimes.push(RuntimeHealth {
            kind: RuntimeKind::Claude,
            segment: segment(
                Level::Error,
                crate::box_probe::unavailable_text(reason),
                None,
            ),
        });
    }
    HealthReport {
        runtimes,
        claude,
        keyring,
        scheduler,
        runner,
        memory: i.memory,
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
fn find_program(name: &str) -> Option<PathBuf> {
    let name = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(&name))
        .find(|p| {
            if !p.is_file() {
                return false;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                p.metadata()
                    .map(|m| m.permissions().mode() & 0o111 != 0)
                    .unwrap_or(false)
            }
            #[cfg(not(unix))]
            {
                true
            }
        })
}

async fn probe_ollama() -> ProbeResult<bool> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let probe = async {
        let mut stream = tokio::net::TcpStream::connect("127.0.0.1:11434").await?;
        stream
            .write_all(b"GET /api/version HTTP/1.0\r\n\r\n")
            .await?;
        let mut response = Vec::new();
        stream.take(4096).read_to_end(&mut response).await?;
        let response = String::from_utf8_lossy(&response);
        Ok::<_, std::io::Error>(
            response.starts_with("HTTP/1.")
                && response
                    .lines()
                    .next()
                    .is_some_and(|line| line.contains(" 200 ")),
        )
    };
    match tokio::time::timeout(Duration::from_secs(2), probe).await {
        Ok(Ok(up)) => ProbeResult::Ok(up),
        _ => ProbeResult::Ok(false),
    }
}

fn used_runtime_specs(
    jobs: &[crate::job::Job],
    bots: &[crate::kronbot::Kronbot],
) -> Vec<RuntimeSpec> {
    let mut used = Vec::new();
    for bot in bots.iter().filter(|bot| bot.deleted_at.is_none()) {
        let spec = bot.default_runtime.clone().unwrap_or(RuntimeSpec {
            kind: RuntimeKind::Claude,
            codex_profile: None,
            local_provider: None,
        });
        if !used.contains(&spec) {
            used.push(spec);
        }
    }
    for job in jobs
        .iter()
        .filter(|job| job.enabled && job.deleted_at.is_none())
    {
        let bot = bots
            .iter()
            .find(|bot| bot.deleted_at.is_none() && Some(&bot.id) == job.kronbot_id.as_ref());
        let spec = crate::kronbot::invocation::effective_runtime(job, bot);
        if !used.contains(&spec) {
            used.push(spec);
        }
    }
    used
}

/// The caller supplies an async scheduler-list adapter because the scheduler
/// crate depends on core. Blocking drivers must be run in spawn_blocking.
/// The adapter is polled inside the same three-second deadline as other probes.
pub async fn run_probes(
    repo: &Repo,
    scheduler: impl Future<Output = ProbeResult<usize>>,
    version: &str,
) -> HealthReport {
    let claude_path = find_program("claude");
    let codex_path = find_program("codex");
    let gemini_path = find_program("gemini");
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
    let bots = tokio::time::timeout(Duration::from_secs(3), repo.list_kronbots()).await;
    let used_runtimes = used_runtime_specs(
        match &jobs {
            Ok(Ok(jobs)) => jobs,
            _ => &[],
        },
        match &bots {
            Ok(Ok(bots)) => bots,
            _ => &[],
        },
    );
    let codex_probe = async {
        if !used_runtimes
            .iter()
            .any(|spec| spec.kind == RuntimeKind::Codex)
        {
            return ProbeResult::Ok(true);
        }
        let Some(path) = &codex_path else {
            return ProbeResult::Ok(false);
        };
        bounded(async {
            match tokio::process::Command::new(path)
                .args(["login", "status"])
                .kill_on_drop(true)
                .output()
                .await
            {
                Ok(out) => ProbeResult::Ok(
                    out.status.success()
                        && [out.stdout, out.stderr]
                            .iter()
                            .any(|text| String::from_utf8_lossy(text).contains("Logged in")),
                ),
                Err(_) => ProbeResult::Failed("Codex auth probe failed".into()),
            }
        })
        .await
    };
    let ollama_probe = async {
        if used_runtimes.iter().any(|spec| {
            spec.kind == RuntimeKind::Codex && spec.local_provider == Some(LocalProvider::Ollama)
        }) {
            probe_ollama().await
        } else {
            ProbeResult::Ok(true)
        }
    };
    let gemini_probe = bounded(async {
        if !used_runtimes
            .iter()
            .any(|spec| spec.kind == RuntimeKind::Retired(crate::runtime::RetiredRuntime::Gemini))
        {
            return ProbeResult::Ok(None);
        }
        if std::env::var("GEMINI_API_KEY").is_ok_and(|key| !key.is_empty()) {
            return ProbeResult::Ok(Some(true));
        }
        let Some(home) = std::env::var_os("HOME") else {
            return ProbeResult::Ok(None);
        };
        let selected = tokio::fs::read(PathBuf::from(home).join(".gemini/settings.json"))
            .await
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .is_some_and(|value| {
                value
                    .pointer("/security/auth/selectedType")
                    .and_then(|v| v.as_str())
                    .is_some_and(|v| !v.is_empty())
            });
        ProbeResult::Ok(if selected { Some(true) } else { None })
    });
    let ask_first_jobs = match &jobs {
        Ok(Ok(jobs)) => jobs
            .iter()
            .any(|j| j.enabled && j.deleted_at.is_none() && j.ask_first),
        _ => false,
    };
    let boxed_jobs = match &jobs {
        Ok(Ok(jobs)) => jobs
            .iter()
            .any(|j| j.enabled && j.deleted_at.is_none() && j.boxed),
        _ => false,
    };
    // At most 5 s (the probe's own cap); only while a boxed job exists.
    let box_probe = async {
        if !boxed_jobs {
            return None;
        }
        match tokio::task::spawn_blocking(crate::box_probe::probe).await {
            Ok(result) => result.err(),
            Err(error) => Some(format!("the check could not run: {error}")),
        }
    };
    let version_probe = async {
        match claude_path.as_ref().filter(|_| ask_first_jobs) {
            Some(path) => match command(path, &["--version"]).await {
                ProbeResult::Ok(text) => parse_claude_version(&text),
                _ => None,
            },
            None => None,
        }
    };
    let (codex_auth, ollama_up, gemini_auth, claude_version, box_unavailable) = tokio::join!(
        codex_probe,
        ollama_probe,
        gemini_probe,
        version_probe,
        box_probe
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
    let memory = match crate::paths::Dirs::resolve() {
        Ok(dirs) => match tokio::time::timeout(
            Duration::from_secs(3),
            repo.memory_health(&dirs, None, now.timestamp_millis()),
        )
        .await
        {
            Ok(Ok(all)) => crate::memory::health::memory_segment(&all),
            Ok(Err(e)) => segment(
                Level::Warn,
                "Memory health unavailable",
                Some(e.to_string()),
            ),
            Err(_) => segment(
                Level::Warn,
                "Memory health unavailable",
                Some("Probe timed out after 3 seconds".into()),
            ),
        },
        Err(e) => segment(
            Level::Warn,
            "Memory health unavailable",
            Some(e.to_string()),
        ),
    };
    summarize(ProbeInputs {
        used_runtimes,
        codex_path,
        gemini_path,
        codex_auth,
        ollama_up,
        gemini_auth,
        claude_path,
        auth,
        help_text,
        keyring,
        scheduler,
        enabled_jobs,
        runner,
        memory,
        next_fire_ms,
        version: version.into(),
        claude_version,
        ask_first_jobs,
        box_unavailable,
    })
}

/// `2.1.332 (Claude Code)` → `2.1.332`.
fn parse_claude_version(text: &str) -> Option<String> {
    text.split_whitespace()
        .next()
        .filter(|v| v.chars().next().is_some_and(|c| c.is_ascii_digit()))
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn inputs() -> ProbeInputs {
        ProbeInputs {
            used_runtimes: Vec::new(),
            codex_path: Some("codex".into()),
            gemini_path: Some("gemini".into()),
            codex_auth: ProbeResult::Ok(true),
            ollama_up: ProbeResult::Ok(true),
            gemini_auth: ProbeResult::Ok(None),
            claude_path: Some("claude".into()),
            auth: ProbeResult::Ok(true),
            help_text: ProbeResult::Ok("--agents --append-system-prompt".into()),
            keyring: ProbeResult::Ok(()),
            scheduler: ProbeResult::Ok(3),
            enabled_jobs: 3,
            runner: RunnerLocation::Found("runner".into()),
            memory: segment(Level::Ok, "Memory", None),
            next_fire_ms: Some(123),
            version: "0.5.1".into(),
            claude_version: Some("2.1.332".into()),
            ask_first_jobs: false,
            box_unavailable: None,
        }
    }
    #[test]
    fn health_warns_on_unchecked_claude_version() {
        // No ask-first job: no warning, whatever the version.
        let mut i = inputs();
        i.claude_version = Some("9.9.9".into());
        assert!(summarize(i).runtimes.is_empty());
        // A checked version: no warning.
        let mut i = inputs();
        i.ask_first_jobs = true;
        assert!(summarize(i).runtimes.is_empty());
        // An unchecked one warns; Claude itself stays ok (runs go on).
        let mut i = inputs();
        i.ask_first_jobs = true;
        i.claude_version = Some("2.2.0".into());
        let r = summarize(i);
        assert_eq!(r.claude.level, Level::Ok);
        assert_eq!(r.runtimes.len(), 1);
        assert_eq!(r.runtimes[0].kind, RuntimeKind::Claude);
        assert_eq!(r.runtimes[0].segment.level, Level::Warn);
        assert_eq!(
            r.runtimes[0].segment.label,
            "Claude Code 2.2.0 not checked with Ask me first"
        );
        assert_eq!(
            parse_claude_version("2.1.332 (Claude Code)\n").as_deref(),
            Some("2.1.332")
        );
        assert_eq!(parse_claude_version("oops"), None);
    }
    #[test]
    fn health_errors_when_box_unavailable() {
        // No boxed job, or the box works: nothing.
        assert!(summarize(inputs()).runtimes.is_empty());
        // A boxed job and a failed probe: one Error with the exact text.
        let mut i = inputs();
        i.box_unavailable = Some("x".into());
        let r = summarize(i);
        assert_eq!(r.runtimes.len(), 1);
        assert_eq!(r.runtimes[0].kind, RuntimeKind::Claude);
        assert_eq!(r.runtimes[0].segment.level, Level::Error);
        assert_eq!(
            r.runtimes[0].segment.label,
            crate::box_probe::unavailable_text("x")
        );
        if cfg!(target_os = "linux") {
            assert_eq!(
                crate::box_probe::unavailable_text("x"),
                "Box unavailable: x. Add bubblewrap's AppArmor profile (code.claude.com/docs/en/sandboxing) or install bubblewrap."
            );
        }
    }
    #[test]
    fn memory_segment_reaches_the_report() {
        let mut i = inputs();
        i.memory = segment(
            Level::Error,
            "Memory: bot quarantined",
            Some("scout is quarantined: x".into()),
        );
        let r = summarize(i);
        assert_eq!(r.memory.level, Level::Error);
        assert_eq!(r.memory.detail.as_deref(), Some("scout is quarantined: x"));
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
    fn using(kind: crate::runtime::RuntimeKind) -> ProbeInputs {
        let mut i = inputs();
        i.used_runtimes.push(crate::runtime::RuntimeSpec {
            kind,
            codex_profile: None,
            local_provider: None,
        });
        i
    }
    #[test]
    fn codex_hidden_when_unused() {
        assert!(summarize(inputs()).runtimes.is_empty());
    }
    #[test]
    fn codex_missing_is_error() {
        let mut i = using(crate::runtime::RuntimeKind::Codex);
        i.codex_path = None;
        let r = summarize(i);
        assert_eq!(r.runtimes[0].segment.level, Level::Error);
        assert_eq!(r.runtimes[0].segment.label, "Codex not found");
    }
    #[test]
    fn codex_logged_out_is_warn() {
        let mut i = using(crate::runtime::RuntimeKind::Codex);
        i.codex_auth = ProbeResult::Ok(false);
        let r = summarize(i);
        assert_eq!(r.runtimes[0].segment.level, Level::Warn);
        assert_eq!(r.runtimes[0].segment.label, "Codex: not signed in");
    }
    #[test]
    fn ollama_down_warns_only_for_ollama_jobs() {
        let mut i = using(crate::runtime::RuntimeKind::Codex);
        i.ollama_up = ProbeResult::Ok(false);
        assert_eq!(summarize(i.clone()).runtimes[0].segment.level, Level::Ok);
        i.used_runtimes[0].local_provider = Some(crate::runtime::LocalProvider::Lmstudio);
        assert_eq!(summarize(i.clone()).runtimes[0].segment.level, Level::Ok);
        i.used_runtimes[0].local_provider = Some(crate::runtime::LocalProvider::Ollama);
        let r = summarize(i);
        assert_eq!(r.runtimes[1].segment.level, Level::Warn);
        assert_eq!(r.runtimes[1].segment.label, "Ollama not running");
    }
    #[test]
    fn gemini_unknown_auth_is_ok_with_detail() {
        let r = summarize(using(crate::runtime::RuntimeKind::Retired(
            crate::runtime::RetiredRuntime::Gemini,
        )));
        assert_eq!(r.runtimes[0].segment.level, Level::Ok);
        assert_eq!(r.runtimes[0].segment.label, "Gemini");
        assert_eq!(
            r.runtimes[0].segment.detail.as_deref(),
            Some("auth not checked")
        );
    }
    #[test]
    fn runtime_usage_inherits_deduplicates_and_excludes_disabled_and_deleted() {
        let mut job: crate::job::Job = serde_json::from_value(serde_json::json!({
            "id":"j", "name":"job", "cron":"* * * * *", "prompt_path":"prompt", "enabled":true,
            "model":null,"cwd":null,"allowed_tools":null,"mcp":null,"env":null,"timeout_sec":60,
            "dangerously_skip_permissions":false,"post_run_hook":null,"secret_keys":[],"run_once":false,
            "kronbot_id":"b","deleted_at":null,"created_at":0,"updated_at":0
        })).unwrap();
        let mut bot: crate::kronbot::Kronbot = serde_json::from_value(serde_json::json!({
            "id":"b","name":"Writer","slug":"writer","role":"","instructions":"","working_style":"",
            "avatar_color":"#CC3300","default_model":null,"default_tools":null,"default_secret_keys":[],
            "default_cwd":null,"default_runtime":{"kind":"codex","local_provider":"ollama"},
            "memory_enabled":true,"memory_char_limit":4000,"deleted_at":null,"created_at":0,"updated_at":0
        })).unwrap();
        let specs = used_runtime_specs(&[job.clone(), job.clone()], std::slice::from_ref(&bot));
        assert_eq!(specs, [bot.default_runtime.clone().unwrap()]);
        job.runtime = Some(RuntimeSpec {
            kind: RuntimeKind::Retired(crate::runtime::RetiredRuntime::Gemini),
            codex_profile: None,
            local_provider: None,
        });
        assert_eq!(
            used_runtime_specs(std::slice::from_ref(&job), std::slice::from_ref(&bot)).len(),
            2
        );
        job.enabled = false;
        assert_eq!(
            used_runtime_specs(std::slice::from_ref(&job), std::slice::from_ref(&bot)).len(),
            1
        );
        bot.deleted_at = Some(1);
        assert!(
            used_runtime_specs(std::slice::from_ref(&job), std::slice::from_ref(&bot)).is_empty()
        );
        job.enabled = true;
        job.runtime = None;
        assert_eq!(
            used_runtime_specs(std::slice::from_ref(&job), &[bot])
                .first()
                .unwrap()
                .kind,
            RuntimeKind::Claude
        );
        job.deleted_at = Some(1);
        assert!(used_runtime_specs(&[job], &[]).is_empty());
    }
    #[test]
    fn gemini_missing_is_error() {
        let mut i = using(RuntimeKind::Retired(crate::runtime::RetiredRuntime::Gemini));
        i.gemini_path = None;
        let r = summarize(i);
        assert_eq!(r.runtimes[0].segment.level, Level::Error);
        assert_eq!(r.runtimes[0].segment.label, "Gemini not found");
    }
    #[test]
    fn runtime_probe_timeout_warns_without_hiding_other_segments() {
        let mut i = using(RuntimeKind::Codex);
        i.codex_auth = ProbeResult::TimedOut;
        let r = summarize(i);
        assert_eq!(r.runtimes[0].segment.level, Level::Warn);
        assert!(r.runtimes[0]
            .segment
            .detail
            .as_ref()
            .unwrap()
            .contains("3 seconds"));
        assert_eq!(r.claude.level, Level::Ok);
    }
}
