use crate::{
    db::Repo,
    ollama::OllamaError,
    paths::Dirs,
    runner_path::{locate_runner_default, RunnerLocation},
    runtime::{RuntimeKind, RuntimeSpec, Unsupported},
    secrets::{SecretBackend, StoreKind},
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
    /// The secret store in use (the field keeps its old name; label "Secrets").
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
#[derive(Debug, Clone)]
pub struct ProbeInputs {
    pub used_runtimes: Vec<RuntimeSpec>,
    #[cfg(feature = "codex")]
    pub codex_path: Option<PathBuf>,
    #[cfg(feature = "codex")]
    pub codex_auth: ProbeResult<bool>,
    /// The installed Ollama models; `None` when no used spec is local.
    pub ollama_models: Option<Result<Vec<String>, OllamaError>>,
    /// Effective models of local jobs and bots, deduped.
    pub used_local_models: Vec<String>,
    /// Each runtime this build won't run, with the job and bot names using it.
    pub unsupported: Vec<(Unsupported, Vec<String>)>,
    pub claude_path: Option<PathBuf>,
    pub auth: ProbeResult<bool>,
    pub help_text: ProbeResult<String>,
    /// A read of the store in use (`secrets_backend`).
    pub keyring: ProbeResult<()>,
    /// The store in use; `None` when the setting could not be read.
    pub secrets_store: Option<StoreKind>,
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
    // Local runs don't use the subscription: only the CLI itself matters.
    let all_local =
        !i.used_runtimes.is_empty() && i.used_runtimes.iter().all(RuntimeSpec::is_local);
    let claude = if i.claude_path.is_none() {
        segment(Level::Error, "Claude Code not found", None)
    } else if all_local {
        segment(Level::Ok, "Claude Code", None)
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
    let keyring = match (problem(&i.keyring), i.secrets_store) {
        (Some(detail), Some(store)) => segment(
            Level::Warn,
            "Secrets",
            Some(format!("{}: {detail}", store.name())),
        ),
        (Some(detail), None) => segment(Level::Warn, "Secrets", Some(detail)),
        (None, store) => segment(Level::Ok, "Secrets", store.map(|s| s.label().into())),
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
    #[cfg(feature = "codex")]
    if i.used_runtimes
        .iter()
        .any(|spec| spec.kind == RuntimeKind::Codex)
    {
        let health = if i.codex_path.is_none() {
            segment(
                Level::Error,
                "Codex not found",
                Some("npm i -g @openai/codex".into()),
            )
        } else {
            match &i.codex_auth {
                ProbeResult::Ok(true) => segment(Level::Ok, "Codex", None),
                ProbeResult::Ok(false) => segment(
                    Level::Warn,
                    "Codex: not signed in",
                    Some("run `codex login`".into()),
                ),
                other => segment(Level::Warn, "Codex: auth unavailable", problem(other)),
            }
        };
        runtimes.push(RuntimeHealth {
            kind: RuntimeKind::Codex,
            segment: health,
        });
    }
    for (unsupported, names) in &i.unsupported {
        let kind = i
            .used_runtimes
            .iter()
            .find(|spec| crate::runtime::runtime_support(spec).err() == Some(*unsupported))
            .map_or(RuntimeKind::Claude, |spec| spec.kind);
        runtimes.push(RuntimeHealth {
            kind,
            segment: segment(
                Level::Error,
                unsupported.message,
                Some(format!(
                    "Used by {}. Open the job and choose Claude Code.",
                    names.join(", ")
                )),
            ),
        });
    }
    if let Some(models) = &i.ollama_models {
        for health in ollama_segments(models, &i.used_local_models) {
            runtimes.push(RuntimeHealth {
                kind: RuntimeKind::Claude,
                segment: health,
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

/// The Ollama segments for local runs. Every label contains "Ollama": the
/// editor's `ollamaDown` warning matches on it.
fn ollama_segments(models: &Result<Vec<String>, OllamaError>, used: &[String]) -> Vec<Segment> {
    let installed = match models {
        Err(OllamaError::NotRunning) => {
            return vec![segment(
                Level::Error,
                "Ollama is not running",
                Some("Start Ollama (`ollama serve`)".into()),
            )]
        }
        Err(OllamaError::BadResponse(detail)) => {
            return vec![segment(
                Level::Error,
                "Ollama: could not read the model list",
                Some(detail.clone()),
            )]
        }
        Ok(installed) => installed,
    };
    let missing: Vec<Segment> = used
        .iter()
        .filter(|model| !model_installed(model, installed))
        .map(|model| {
            segment(
                Level::Error,
                format!("Ollama: {model} is not installed"),
                Some(format!("`ollama pull {model}`")),
            )
        })
        .collect();
    if missing.is_empty() {
        vec![segment(Level::Ok, "Ollama", None)]
    } else {
        missing
    }
}

/// Exact name, or `<model>:latest` when `model` has no tag (Ollama lists the
/// default tag explicitly).
fn model_installed(model: &str, installed: &[String]) -> bool {
    installed.iter().any(|name| {
        name == model || (!model.contains(':') && name.strip_suffix(":latest") == Some(model))
    })
}

async fn bounded<T>(future: impl Future<Output = ProbeResult<T>>) -> ProbeResult<T> {
    match tokio::time::timeout(Duration::from_secs(3), future).await {
        Ok(result) => result,
        Err(_) => ProbeResult::TimedOut,
    }
}
async fn command(path: &std::path::Path, args: &[&str]) -> ProbeResult<String> {
    command_in(path, args, None).await
}
/// [`command`] with a clean environment: only `env` (when given), not the
/// caller's. `kronloopctl doctor` uses it to run `claude` the way the
/// scheduler does.
async fn command_in(
    path: &std::path::Path,
    args: &[&str],
    env: Option<&[(String, String)]>,
) -> ProbeResult<String> {
    bounded(async {
        let mut cmd = tokio::process::Command::new(path);
        cmd.args(args).kill_on_drop(true);
        if let Some(env) = env {
            cmd.env_clear()
                .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        }
        match cmd.output().await {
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
    find_program_in(name, &std::env::var_os("PATH")?)
}
/// The first executable `name` in the folders of `path` (a `PATH` value).
pub fn find_program_in(name: &str, path: &std::ffi::OsStr) -> Option<PathBuf> {
    let name = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    std::env::split_paths(path)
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

/// Each enabled job and live bot with its effective runtime and model.
fn runtime_uses<'a>(
    jobs: &'a [crate::job::Job],
    bots: &'a [crate::kronbot::Kronbot],
) -> Vec<(&'a str, RuntimeSpec, Option<&'a str>)> {
    let live_bots = || bots.iter().filter(|bot| bot.deleted_at.is_none());
    let bot_spec = |bot: &crate::kronbot::Kronbot| {
        bot.default_runtime
            .clone()
            .unwrap_or_else(RuntimeSpec::claude)
    };
    let mut uses = Vec::new();
    for bot in live_bots() {
        uses.push((
            bot.name.as_str(),
            bot_spec(bot),
            bot.default_model.as_deref(),
        ));
    }
    for job in jobs
        .iter()
        .filter(|job| job.enabled && job.deleted_at.is_none())
    {
        let bot = live_bots().find(|bot| Some(&bot.id) == job.kronbot_id.as_ref());
        let spec = crate::kronbot::invocation::effective_runtime(job, bot);
        // Same inheritance rule as saving a job (`db::check_job_runtime`).
        let bot_model = bot
            .filter(|b| crate::runtime::same_runtime(&bot_spec(b), &spec))
            .and_then(|b| b.default_model.as_deref());
        let model = job.model.as_deref().filter(|m| !m.is_empty()).or(bot_model);
        uses.push((job.name.as_str(), spec, model));
    }
    uses
}

fn used_runtime_specs(
    jobs: &[crate::job::Job],
    bots: &[crate::kronbot::Kronbot],
) -> Vec<RuntimeSpec> {
    let mut used = Vec::new();
    for (_, spec, _) in runtime_uses(jobs, bots) {
        if !used.contains(&spec) {
            used.push(spec);
        }
    }
    used
}

/// Effective models of local jobs and bots, deduped.
fn used_local_models(jobs: &[crate::job::Job], bots: &[crate::kronbot::Kronbot]) -> Vec<String> {
    let mut models: Vec<String> = Vec::new();
    for (_, spec, model) in runtime_uses(jobs, bots) {
        if let Some(model) = model.filter(|m| spec.is_local() && !m.is_empty()) {
            if !models.iter().any(|m| m == model) {
                models.push(model.to_owned());
            }
        }
    }
    models
}

/// Each runtime this build won't run, with the job and bot names using it.
fn unsupported_uses(
    jobs: &[crate::job::Job],
    bots: &[crate::kronbot::Kronbot],
) -> Vec<(Unsupported, Vec<String>)> {
    let mut out: Vec<(Unsupported, Vec<String>)> = Vec::new();
    for (name, spec, _) in runtime_uses(jobs, bots) {
        let Err(unsupported) = crate::runtime::runtime_support(&spec) else {
            continue;
        };
        let names = match out.iter_mut().find(|(u, _)| *u == unsupported) {
            Some((_, names)) => names,
            None => {
                out.push((unsupported, Vec::new()));
                &mut out.last_mut().expect("just pushed").1
            }
        };
        if !names.iter().any(|n| n == name) {
            names.push(name.to_owned());
        }
    }
    out
}

/// Reads the store in use once: the keyring (locked or not), or the secrets
/// file (mode `0600` or missing, readable JSON). Returns the probe result and
/// the store (`None` when the `secrets_backend` setting can't be read).
pub async fn probe_secrets(repo: &Repo, dirs: &Dirs) -> (ProbeResult<()>, Option<StoreKind>) {
    let kind = match crate::secrets::store_kind(repo).await {
        Ok(kind) => kind,
        Err(e) => return (ProbeResult::Failed(e.to_string()), None),
    };
    let dirs = dirs.clone();
    let result = tokio::task::spawn_blocking(move || {
        let backend = crate::secrets::open_store(kind, &dirs).map_err(|e| e.to_string())?;
        backend
            .get("__kronloop_health_probe")
            .map(|_| ())
            .map_err(|e| match (kind, e) {
                (StoreKind::File, crate::secrets::SecretError::Backend(message)) => message,
                _ => "locked or unreachable".to_string(),
            })
    })
    .await;
    let probe = match result {
        Ok(Ok(())) => ProbeResult::Ok(()),
        Ok(Err(message)) => ProbeResult::Failed(message),
        Err(_) => ProbeResult::Failed("probe failed".into()),
    };
    (probe, Some(kind))
}

/// The caller supplies an async scheduler-list adapter because the scheduler
/// crate depends on core. Blocking drivers must be run in spawn_blocking.
/// The adapter is polled inside the same three-second deadline as other probes.
pub async fn run_probes(
    repo: &Repo,
    dirs: &Dirs,
    scheduler: impl Future<Output = ProbeResult<usize>>,
    version: &str,
) -> HealthReport {
    let claude_path = find_program("claude");
    #[cfg(feature = "codex")]
    let codex_path = find_program("codex");
    let auth_probe = async {
        let Some(path) = claude_path.as_ref() else {
            return ProbeResult::Failed("Claude Code not found".into());
        };
        match claude_auth_in(path, None).await {
            ProbeResult::Ok(auth) => ProbeResult::Ok(auth.logged_in),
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
    let secrets_probe = async {
        match tokio::time::timeout(Duration::from_secs(3), probe_secrets(repo, dirs)).await {
            Ok(result) => result,
            Err(_) => (ProbeResult::TimedOut, None),
        }
    };
    let jobs_probe = tokio::time::timeout(Duration::from_secs(3), repo.list_jobs(false));
    let (auth, help_text, (keyring, secrets_store), mut scheduler, jobs) = tokio::join!(
        auth_probe,
        help_probe,
        secrets_probe,
        bounded(scheduler),
        jobs_probe
    );
    let bots = tokio::time::timeout(Duration::from_secs(3), repo.list_kronbots()).await;
    let (job_rows, bot_rows): (&[crate::job::Job], &[crate::kronbot::Kronbot]) = (
        match &jobs {
            Ok(Ok(jobs)) => jobs,
            _ => &[],
        },
        match &bots {
            Ok(Ok(bots)) => bots,
            _ => &[],
        },
    );
    let used_runtimes = used_runtime_specs(job_rows, bot_rows);
    let used_local_models = used_local_models(job_rows, bot_rows);
    let unsupported = unsupported_uses(job_rows, bot_rows);
    #[cfg(feature = "codex")]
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
        if used_runtimes.iter().any(RuntimeSpec::is_local) {
            Some(crate::ollama::list_models(Duration::from_secs(2)).await)
        } else {
            None
        }
    };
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
            Some(path) => claude_version_in(path, None).await,
            None => None,
        }
    };
    #[cfg(feature = "codex")]
    let (codex_auth, ollama_models, claude_version, box_unavailable) =
        tokio::join!(codex_probe, ollama_probe, version_probe, box_probe);
    #[cfg(not(feature = "codex"))]
    let (ollama_models, claude_version, box_unavailable) =
        tokio::join!(ollama_probe, version_probe, box_probe);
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
        #[cfg(feature = "codex")]
        codex_path,
        #[cfg(feature = "codex")]
        codex_auth,
        ollama_models,
        used_local_models,
        unsupported,
        claude_path,
        auth,
        help_text,
        keyring,
        secrets_store,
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

/// What `claude auth status --json` says, without account details.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClaudeAuth {
    pub logged_in: bool,
    /// `loginExpiresAt` (RFC 3339), when Claude Code reports one.
    pub expires_at: Option<String>,
}

/// `claude auth status --json`, with `env` only (a clean environment) when
/// given. Reads `loggedIn` and `loginExpiresAt`, never the other fields:
/// they include the email.
pub async fn claude_auth_in(
    path: &std::path::Path,
    env: Option<&[(String, String)]>,
) -> ProbeResult<ClaudeAuth> {
    match command_in(path, &["auth", "status", "--json"], env).await {
        ProbeResult::Ok(text) => match parse_claude_auth(&text) {
            Some(auth) => ProbeResult::Ok(auth),
            None => ProbeResult::Failed("Invalid auth status response".into()),
        },
        ProbeResult::Failed(message) => ProbeResult::Failed(message),
        ProbeResult::TimedOut => ProbeResult::TimedOut,
    }
}

fn parse_claude_auth(text: &str) -> Option<ClaudeAuth> {
    let value = serde_json::from_str::<serde_json::Value>(text).ok()?;
    Some(ClaudeAuth {
        logged_in: value.get("loggedIn")?.as_bool()?,
        expires_at: value
            .get("loginExpiresAt")
            .and_then(|v| v.as_str())
            .map(str::to_string),
    })
}

/// `claude --version` (first word), with `env` only when given.
pub async fn claude_version_in(
    path: &std::path::Path,
    env: Option<&[(String, String)]>,
) -> Option<String> {
    match command_in(path, &["--version"], env).await {
        ProbeResult::Ok(text) => parse_claude_version(&text),
        _ => None,
    }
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
            #[cfg(feature = "codex")]
            codex_path: Some("codex".into()),
            #[cfg(feature = "codex")]
            codex_auth: ProbeResult::Ok(true),
            ollama_models: None,
            used_local_models: Vec::new(),
            unsupported: Vec::new(),
            claude_path: Some("claude".into()),
            auth: ProbeResult::Ok(true),
            help_text: ProbeResult::Ok("--agents --append-system-prompt".into()),
            keyring: ProbeResult::Ok(()),
            secrets_store: Some(StoreKind::Keyring),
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
    fn secrets_segment_names_the_store() {
        let r = summarize(inputs());
        assert_eq!(r.keyring.level, Level::Ok);
        assert_eq!(r.keyring.label, "Secrets");
        assert_eq!(r.keyring.detail.as_deref(), Some("system keyring"));
        let mut i = inputs();
        i.secrets_store = Some(StoreKind::File);
        let r = summarize(i);
        assert_eq!(r.keyring.level, Level::Ok);
        assert_eq!(
            r.keyring.detail.as_deref(),
            Some("file (only you can read it)")
        );
        // Same levels as before: a failed probe warns, naming the store.
        let mut i = inputs();
        i.keyring = ProbeResult::Failed("locked or unreachable".into());
        let r = summarize(i);
        assert_eq!(r.keyring.level, Level::Warn);
        assert_eq!(r.keyring.label, "Secrets");
        assert_eq!(
            r.keyring.detail.as_deref(),
            Some("system keyring: locked or unreachable")
        );
        let mut i = inputs();
        i.secrets_store = Some(StoreKind::File);
        i.keyring = ProbeResult::Failed("secrets.json is readable by other users".into());
        let r = summarize(i);
        assert_eq!(r.keyring.level, Level::Warn);
        assert_eq!(
            r.keyring.detail.as_deref(),
            Some("file: secrets.json is readable by other users")
        );
    }
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn secrets_probe_checks_the_file_store() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().to_path_buf();
        let dirs = Dirs {
            prompts: d.join("prompts"),
            logs: d.join("logs"),
            runs: d.join("runs"),
            backups: d.join("backups"),
            kronbots: d.join("kronbots"),
            data: d,
        };
        let repo = Repo::open_in_memory().await.unwrap();
        repo.settings_set(crate::secrets::STORE_SETTING, "file")
            .await
            .unwrap();
        // Missing file: ok.
        let (probe, store) = probe_secrets(&repo, &dirs).await;
        assert!(matches!(probe, ProbeResult::Ok(())), "{probe:?}");
        assert_eq!(store, Some(StoreKind::File));
        // A 0644 file: warn with the chmod fix.
        std::fs::write(dirs.secrets_path(), "{}").unwrap();
        std::fs::set_permissions(dirs.secrets_path(), std::fs::Permissions::from_mode(0o644))
            .unwrap();
        let (probe, _) = probe_secrets(&repo, &dirs).await;
        assert!(
            matches!(&probe, ProbeResult::Failed(m) if m.contains("run chmod 600")),
            "{probe:?}"
        );
        // Broken JSON (mode fixed): warn, not a hang or a pass.
        std::fs::set_permissions(dirs.secrets_path(), std::fs::Permissions::from_mode(0o600))
            .unwrap();
        std::fs::write(dirs.secrets_path(), "{ nope").unwrap();
        let (probe, _) = probe_secrets(&repo, &dirs).await;
        assert!(matches!(&probe, ProbeResult::Failed(m) if m.contains("broken JSON")));
    }
    #[test]
    fn claude_auth_reads_login_and_expiry_only() {
        let auth = parse_claude_auth(
            r#"{"loggedIn":true,"email":"a@b.c","loginExpiresAt":"2026-12-04T13:13:46.728Z"}"#,
        )
        .unwrap();
        assert!(auth.logged_in);
        assert_eq!(auth.expires_at.as_deref(), Some("2026-12-04T13:13:46.728Z"));
        let auth = parse_claude_auth(r#"{"loggedIn":false}"#).unwrap();
        assert_eq!(auth.expires_at, None);
        assert_eq!(parse_claude_auth(r#"{"email":"a@b.c"}"#), None);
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
    #[cfg(feature = "codex")]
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
    #[cfg(feature = "codex")]
    #[test]
    fn codex_missing_is_error() {
        let mut i = using(crate::runtime::RuntimeKind::Codex);
        i.codex_path = None;
        let r = summarize(i);
        assert_eq!(r.runtimes[0].segment.level, Level::Error);
        assert_eq!(r.runtimes[0].segment.label, "Codex not found");
    }
    #[cfg(feature = "codex")]
    #[test]
    fn codex_logged_out_is_warn() {
        let mut i = using(crate::runtime::RuntimeKind::Codex);
        i.codex_auth = ProbeResult::Ok(false);
        let r = summarize(i);
        assert_eq!(r.runtimes[0].segment.level, Level::Warn);
        assert_eq!(r.runtimes[0].segment.label, "Codex: not signed in");
    }
    fn local(models: Option<Result<Vec<String>, OllamaError>>, used: &[&str]) -> ProbeInputs {
        let mut i = inputs();
        i.used_runtimes.push(RuntimeSpec::ollama());
        i.ollama_models = models;
        i.used_local_models = used.iter().map(|m| m.to_string()).collect();
        i
    }
    fn ollama_segments_of(r: &HealthReport) -> Vec<&Segment> {
        r.runtimes
            .iter()
            .filter(|h| h.kind == RuntimeKind::Claude)
            .map(|h| &h.segment)
            .collect()
    }
    #[test]
    fn ollama_not_running_is_error() {
        let r = summarize(local(Some(Err(OllamaError::NotRunning)), &["qwen3:4b"]));
        let s = ollama_segments_of(&r);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].level, Level::Error);
        assert_eq!(s[0].label, "Ollama is not running");
        assert_eq!(
            s[0].detail.as_deref(),
            Some("Start Ollama (`ollama serve`)")
        );
    }
    #[test]
    fn ollama_bad_list_is_error() {
        let r = summarize(local(
            Some(Err(OllamaError::BadResponse("body too large".into()))),
            &["qwen3:4b"],
        ));
        let s = ollama_segments_of(&r);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].level, Level::Error);
        assert_eq!(s[0].label, "Ollama: could not read the model list");
        assert_eq!(s[0].detail.as_deref(), Some("body too large"));
    }
    #[test]
    fn ollama_missing_model_is_error_with_pull_hint() {
        let r = summarize(local(
            Some(Ok(vec!["llama3.2:3b".into()])),
            &["qwen3:4b", "llama3.2:3b", "gemma3"],
        ));
        let s = ollama_segments_of(&r);
        assert_eq!(s.len(), 2);
        assert!(s.iter().all(|s| s.level == Level::Error));
        assert_eq!(s[0].label, "Ollama: qwen3:4b is not installed");
        assert_eq!(s[0].detail.as_deref(), Some("`ollama pull qwen3:4b`"));
        assert_eq!(s[1].label, "Ollama: gemma3 is not installed");
        assert_eq!(s[1].detail.as_deref(), Some("`ollama pull gemma3`"));
    }
    #[test]
    fn ollama_latest_tag_matches() {
        let r = summarize(local(Some(Ok(vec!["gemma3:latest".into()])), &["gemma3"]));
        assert_eq!(ollama_segments_of(&r)[0].level, Level::Ok);
        // A tagged name must match exactly.
        let r = summarize(local(
            Some(Ok(vec!["gemma3:latest".into()])),
            &["gemma3:1b"],
        ));
        assert_eq!(ollama_segments_of(&r)[0].level, Level::Error);
    }
    #[test]
    fn ollama_all_present_ok() {
        let r = summarize(local(
            Some(Ok(vec!["qwen3:4b".into(), "gemma3:latest".into()])),
            &["qwen3:4b", "gemma3"],
        ));
        let s = ollama_segments_of(&r);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].level, Level::Ok);
        assert_eq!(s[0].label, "Ollama");
        // No local spec: no Ollama segment at all.
        assert!(summarize(inputs()).runtimes.is_empty());
    }
    #[test]
    fn ollama_labels_contain_ollama() {
        for models in [
            Err(OllamaError::NotRunning),
            Err(OllamaError::BadResponse("x".into())),
            Ok(vec![]),
            Ok(vec!["m".into()]),
        ] {
            let r = summarize(local(Some(models), &["m"]));
            let s = ollama_segments_of(&r);
            assert!(!s.is_empty());
            assert!(s.iter().all(|s| s.label.contains("Ollama")));
        }
    }
    fn job(name: &str, runtime: serde_json::Value, model: Option<&str>) -> crate::job::Job {
        serde_json::from_value(serde_json::json!({
            "id":name, "name":name, "cron":"* * * * *", "prompt_path":"prompt", "enabled":true,
            "model":model,"cwd":null,"allowed_tools":null,"mcp":null,"env":null,"timeout_sec":60,
            "dangerously_skip_permissions":false,"post_run_hook":null,"secret_keys":[],"run_once":false,
            "kronbot_id":null,"runtime":runtime,"deleted_at":null,"created_at":0,"updated_at":0
        }))
        .unwrap()
    }
    #[test]
    fn unsupported_runtime_segment_names_jobs() {
        let gemini = serde_json::json!({"kind":"gemini"});
        let jobs = [
            job("inbox", gemini.clone(), None),
            job("digest", gemini, None),
            job("plain", serde_json::Value::Null, None),
        ];
        let mut i = inputs();
        i.used_runtimes = used_runtime_specs(&jobs, &[]);
        i.unsupported = unsupported_uses(&jobs, &[]);
        let r = summarize(i);
        assert_eq!(r.runtimes.len(), 1);
        let h = &r.runtimes[0];
        assert_eq!(
            h.kind,
            RuntimeKind::Retired(crate::runtime::RetiredRuntime::Gemini)
        );
        assert_eq!(h.segment.level, Level::Error);
        assert_eq!(h.segment.label, "Gemini is no longer supported");
        assert_eq!(
            h.segment.detail.as_deref(),
            Some("Used by inbox, digest. Open the job and choose Claude Code.")
        );
    }
    #[test]
    fn local_models_inherit_and_dedupe() {
        let ollama = serde_json::json!({"kind":"claude","local_provider":"ollama"});
        let jobs = [
            job("a", ollama.clone(), Some("qwen3:4b")),
            job("b", ollama.clone(), Some("qwen3:4b")),
            job("c", ollama, Some("gemma3")),
            job("d", serde_json::Value::Null, Some("opus")),
        ];
        assert_eq!(used_local_models(&jobs, &[]), ["qwen3:4b", "gemma3"]);
    }
    #[test]
    fn claude_signin_skipped_when_all_local() {
        let mut i = local(Some(Ok(vec!["m".into()])), &["m"]);
        i.auth = ProbeResult::Ok(false);
        let r = summarize(i.clone());
        assert_eq!(r.claude.level, Level::Ok);
        assert_eq!(r.claude.label, "Claude Code");
        // The CLI itself is still needed.
        i.claude_path = None;
        assert_eq!(summarize(i).claude.label, "Claude Code not found");
    }
    #[test]
    fn claude_signin_checked_when_any_subscription() {
        let mut i = local(Some(Ok(vec!["m".into()])), &["m"]);
        i.used_runtimes.push(RuntimeSpec::claude());
        i.auth = ProbeResult::Ok(false);
        assert_eq!(summarize(i).claude.label, "Claude Code: not signed in");
        // Nothing used yet: sign-in is checked as before.
        let mut i = inputs();
        i.auth = ProbeResult::Ok(false);
        assert_eq!(summarize(i).claude.label, "Claude Code: not signed in");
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
    #[cfg(feature = "codex")]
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
