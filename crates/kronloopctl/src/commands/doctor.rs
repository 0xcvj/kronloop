//! `kronloopctl doctor`: one read-only check of everything a scheduled job
//! needs. One line per check (`ok` / `info` / `warn` / `fail`), each problem
//! with the exact command that fixes it. Exit 0 when nothing fails, 1 when
//! anything does. It never fixes anything itself.
//!
//! The Claude Code checks run `claude` the way the scheduler does: with only
//! the unit's `PATH` and `HOME`, not this shell's environment, so a login or
//! token exported in `.bashrc` can't make the check pass.
use crate::runtime::Runtime;
use kronloop_core::audit::{AuditContext, AuditingBackend};
use kronloop_core::health::{self, ProbeResult};
use kronloop_core::job::Job;
use kronloop_core::kronbot::Kronbot;
use kronloop_core::secrets::{self, SecretState, StoreKind};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// The longest doctor waits for the secret store or the scheduler to answer.
const ANSWER_LIMIT: Duration = Duration::from_secs(3);

/// The secret that gives unattended runs their own Claude login.
pub const TOKEN_SECRET: &str = "CLAUDE_CODE_OAUTH_TOKEN";
/// A job secret with this name switches Claude Code to API billing.
const API_KEY_SECRET: &str = "ANTHROPIC_API_KEY";
/// Claude Code's own install command (puts `claude` in `~/.local/bin`).
const CLAUDE_INSTALL: &str = "curl -fsSL https://claude.ai/install.sh | bash";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Ok,
    Info,
    Warn,
    Fail,
}

impl Level {
    fn word(self) -> &'static str {
        match self {
            Level::Ok => "ok",
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Fail => "fail",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Check {
    pub level: Level,
    /// Stable id of the check (`claude`, `claude_login`, `linger`, `job_cwd`, …).
    pub check: &'static str,
    /// The job this line is about, if any.
    pub job: Option<String>,
    pub message: String,
    /// The command (or step) that fixes it; `None` when nothing to fix.
    pub fix: Option<String>,
}

fn check(level: Level, id: &'static str, message: impl Into<String>) -> Check {
    Check {
        level,
        check: id,
        job: None,
        message: message.into(),
        fix: None,
    }
}

impl Check {
    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "level": self.level.word(),
            "check": self.check,
            "job": self.job,
            "message": self.message,
            "fix": self.fix,
        })
    }
    fn fix(mut self, fix: impl Into<String>) -> Self {
        self.fix = Some(fix.into());
        self
    }
    fn job(mut self, name: &str) -> Self {
        self.job = Some(name.to_string());
        self
    }
}

/// The `PATH` template of the scheduler's job units (`%h` = home).
fn unit_path_template() -> String {
    // Debug builds only: tests point it at a folder of fake programs, so they
    // never find the real `claude`, `loginctl`, `bwrap` or `socat`.
    #[cfg(debug_assertions)]
    if let Some(v) = std::env::var_os("KRONLOOP_TEST_UNIT_PATH").filter(|v| !v.is_empty()) {
        return v.to_string_lossy().into_owned();
    }
    if cfg!(target_os = "macos") {
        // launchd's default for user agents: the plist sets no PATH.
        "/usr/bin:/bin:/usr/sbin:/sbin".into()
    } else {
        kronloop_scheduler::systemd_driver::UNIT_PATH.into()
    }
}

/// The environment a scheduled run starts from: the unit's `PATH` (with `%h`
/// expanded) and `HOME`, nothing else.
pub struct UnitEnv {
    pub path: String,
    pub home: PathBuf,
}

impl UnitEnv {
    pub fn from_env() -> anyhow::Result<Self> {
        let home = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| anyhow::anyhow!("HOME is not set"))?;
        let path = unit_path_template().replace("%h", &home.to_string_lossy());
        Ok(Self { path, home })
    }
    fn vars(&self) -> Vec<(String, String)> {
        vec![
            ("PATH".into(), self.path.clone()),
            ("HOME".into(), self.home.to_string_lossy().into_owned()),
        ]
    }
    fn find(&self, name: &str) -> Option<PathBuf> {
        health::find_program_in(name, OsStr::new(&self.path))
    }
}

/// Everything doctor needs to know about one enabled job.
struct JobView<'a> {
    job: &'a Job,
    bot: Option<&'a Kronbot>,
    /// The job's secrets plus its Kronbot's defaults, as a run gets them.
    secrets: Vec<String>,
    local: bool,
}

pub async fn collect(rt: &Runtime) -> anyhow::Result<Vec<Check>> {
    let env = UnitEnv::from_env()?;
    let jobs = rt.repo.list_jobs(false).await?;
    let bots = rt.repo.list_kronbots().await?;
    let enabled: Vec<JobView> = jobs
        .iter()
        .filter(|j| j.enabled && j.deleted_at.is_none())
        .map(|job| {
            let bot = job
                .kronbot_id
                .as_deref()
                .and_then(|id| bots.iter().find(|b| b.id == id));
            let mut secrets = job.secret_keys.clone();
            for key in bot.map(|b| b.default_secret_keys.as_slice()).unwrap_or(&[]) {
                if !secrets.contains(key) {
                    secrets.push(key.clone());
                }
            }
            let local = kronloop_core::kronbot::invocation::effective_runtime(job, bot).is_local();
            JobView {
                job,
                bot,
                secrets,
                local,
            }
        })
        .collect();

    let mut out = Vec::new();
    let store = secrets::store_kind(&rt.repo).await?;
    let backend = Arc::new(AuditingBackend::new(
        secrets::open_backend(&rt.repo, &rt.dirs).await?,
        rt.audit_sink.clone(),
        secrets::known_name_lookup(rt.repo.pool.clone()),
    ));

    claude_checks(&env, &enabled, &*backend, rt, &mut out).await;
    out.push(scheduler_check(rt, enabled.len()).await);
    out.extend(unit_drift_checks(rt, &jobs));
    if cfg!(target_os = "linux") {
        out.push(linger_check(&env).await);
    }
    out.push(store_check(rt, store).await);
    out.push(data_check(&rt.dirs.data));
    if cfg!(target_os = "linux") {
        out.extend(box_tool_checks(&env, &enabled));
    }
    let known = rt.repo.list_known_secret_names().await?;
    // After one read gets no answer, the store is stuck: later jobs don't
    // wait again.
    let mut store_stuck = false;
    for view in &enabled {
        let states = if store_stuck {
            None
        } else {
            secret_states_within(
                backend.clone(),
                view.secrets.clone(),
                rt.ctx.clone(),
                ANSWER_LIMIT,
            )
            .await
        };
        store_stuck = states.is_none();
        out.extend(job_checks(view, states, &known));
    }
    out.extend(token_info(&enabled));
    // Run logs and failure alerts (runner lane).
    out.push(super::runs::doctor_check(rt).await);
    out.push(super::alerts::doctor_check(rt, &jobs).await);
    Ok(out)
}

async fn claude_checks(
    env: &UnitEnv,
    jobs: &[JobView<'_>],
    backend: &dyn secrets::SecretBackend,
    rt: &Runtime,
    out: &mut Vec<Check>,
) {
    let vars = env.vars();
    let Some(claude) = env.find("claude") else {
        let shell = std::env::var_os("PATH").and_then(|p| health::find_program_in("claude", &p));
        let c = check(
            Level::Fail,
            "claude",
            "Claude Code is not on the PATH scheduled jobs use",
        );
        out.push(match shell {
            Some(found) => Check {
                message: format!(
                    "Claude Code is at {}, which scheduled jobs don't search ({})",
                    found.display(),
                    env.path
                ),
                ..c
            }
            .fix(format!(
                "mkdir -p ~/.local/bin && ln -s {} ~/.local/bin/claude",
                found.display()
            )),
            None => Check {
                message: format!("{} ({})", c.message, env.path),
                ..c
            }
            .fix(CLAUDE_INSTALL),
        });
        return;
    };
    let version = health::claude_version_in(&claude, Some(&vars)).await;
    out.push(check(
        Level::Ok,
        "claude",
        format!(
            "Claude Code {} at {}",
            version.as_deref().unwrap_or("(version unknown)"),
            claude.display()
        ),
    ));

    let token_jobs: Vec<&str> = jobs
        .iter()
        .filter(|v| !v.local && v.secrets.iter().any(|s| s == TOKEN_SECRET))
        .map(|v| v.job.name.as_str())
        .collect();
    let subscription_jobs = jobs.iter().filter(|v| !v.local).count();
    match health::claude_auth_in(&claude, Some(&vars)).await {
        ProbeResult::Ok(auth) if auth.logged_in => {
            let mut message = "Claude Code is logged in (as scheduled jobs see it)".to_string();
            if let Some(end) = auth.expires_at.as_deref().and_then(local_time) {
                message.push_str(&format!("; the login ends {end}"));
            }
            out.push(check(Level::Ok, "claude_login", message));
        }
        ProbeResult::Ok(_) => {
            // Every job that needs Claude carries its own token: the stored
            // login is not used by any of them.
            let covered = subscription_jobs > 0 && token_jobs.len() == subscription_jobs;
            let c = check(
                if covered { Level::Info } else { Level::Fail },
                "claude_login",
                if covered {
                    "Claude Code is not logged in; every enabled job uses CLAUDE_CODE_OAUTH_TOKEN instead"
                } else {
                    "Claude Code is not logged in (as scheduled jobs see it)"
                },
            );
            out.push(if covered {
                c
            } else {
                c.fix("run `claude` and log in (for unattended runs: `claude setup-token`, see `kronloopctl setup`)")
            });
        }
        ProbeResult::Failed(message) => out.push(
            check(
                Level::Warn,
                "claude_login",
                format!("Could not read the Claude Code login: {message}"),
            )
            .fix("claude auth status"),
        ),
        ProbeResult::TimedOut => out.push(
            check(
                Level::Warn,
                "claude_login",
                "Could not read the Claude Code login: no answer in 3 seconds",
            )
            .fix("claude auth status"),
        ),
    }

    // The token's own check: Claude Code with the unit env plus the token.
    if token_jobs.is_empty() {
        return;
    }
    let token = match backend.get_with_context(TOKEN_SECRET, &rt.ctx) {
        Ok(Some(value)) => value,
        // Missing or unreadable: the per-job secret lines report it.
        _ => return,
    };
    let mut with_token = vars;
    with_token.push((TOKEN_SECRET.into(), token));
    let used_by = token_jobs.join(", ");
    match health::claude_auth_in(&claude, Some(&with_token)).await {
        ProbeResult::Ok(auth) if auth.logged_in => out.push(check(
            Level::Ok,
            "claude_token",
            format!(
                "Claude Code takes CLAUDE_CODE_OAUTH_TOKEN (used by {used_by}); doctor can't tell whether it is still valid"
            ),
        )),
        _ => out.push(
            check(
                Level::Fail,
                "claude_token",
                format!("Claude Code does not take CLAUDE_CODE_OAUTH_TOKEN (used by {used_by})"),
            )
            .fix("claude setup-token, then: kronloopctl secret set CLAUDE_CODE_OAUTH_TOKEN"),
        ),
    }
}

/// An RFC 3339 instant as local device time.
fn local_time(text: &str) -> Option<String> {
    let t = chrono::DateTime::parse_from_rfc3339(text).ok()?;
    kronloop_core::memory::localtime::rfc3339_local(t.timestamp_millis())
}

async fn scheduler_check(rt: &Runtime, enabled: usize) -> Check {
    let name = if cfg!(target_os = "macos") {
        "launchd"
    } else {
        "systemd user timers"
    };
    // Reading the unit folder works even when no user manager runs; a real
    // call proves timers can fire.
    if cfg!(target_os = "linux") {
        if let Err(problem) = systemd_user_manager_answers().await {
            return check(
                Level::Fail,
                "scheduler",
                format!("The systemd user manager doesn't answer ({problem}): timers can't fire"),
            )
            .fix(format!(
                "systemctl --user status   (on a server, also: sudo loginctl enable-linger {})",
                user_name()
            ));
        }
    }
    match tokio::task::block_in_place(|| rt.scheduler.list()) {
        Ok(units) => check(
            Level::Ok,
            "scheduler",
            format!(
                "Scheduler ({name}): {} Kronloop timer(s), {enabled} enabled job(s)",
                units.len()
            ),
        ),
        Err(e) => check(
            Level::Fail,
            "scheduler",
            format!("Can't read the scheduler ({name}): {e:#}"),
        )
        .fix(if cfg!(target_os = "macos") {
            "launchctl list | grep app.relay"
        } else {
            "systemctl --user status"
        }),
    }
}

/// `systemctl --user show-environment`, the same `systemctl` the scheduler
/// driver calls (this process's PATH), within [`ANSWER_LIMIT`]. Its output
/// is the manager's environment, which can hold secrets: never read.
async fn systemd_user_manager_answers() -> Result<(), String> {
    let run = tokio::process::Command::new("systemctl")
        .args(["--user", "show-environment"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(ANSWER_LIMIT, run).await {
        Ok(Ok(out)) if out.status.success() => Ok(()),
        Ok(Ok(out)) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            Err(stderr
                .lines()
                .next()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("systemctl exited with {}", out.status)))
        }
        Ok(Err(e)) => Err(format!("can't run systemctl: {e}")),
        Err(_) => Err("no answer in 3 seconds".into()),
    }
}

/// P3: units on disk that differ from what this version writes (after an
/// upgrade, or when the runner moved). `reconcile` rewrites them.
fn unit_drift_checks(rt: &Runtime, jobs: &[Job]) -> Vec<Check> {
    let drift = match tokio::task::block_in_place(|| rt.scheduler.unit_drift(jobs, &rt.runner_path))
    {
        Ok(Some(drift)) => drift,
        // This scheduler has no drift check (launchd).
        Ok(None) => return Vec::new(),
        Err(e) => {
            return vec![check(
                Level::Warn,
                "job_unit",
                format!("Couldn't compare the scheduler units with this version: {e:#}"),
            )
            .fix("kronloopctl reconcile")]
        }
    };
    if drift.is_empty() {
        let any = jobs.iter().any(|j| j.enabled && j.deleted_at.is_none());
        return if any {
            vec![check(
                Level::Ok,
                "job_unit",
                "Scheduler units match this version of Kronloop",
            )]
        } else {
            Vec::new()
        };
    }
    drift
        .into_iter()
        .map(|d| {
            let what = if d.missing {
                "is missing"
            } else {
                "differs from what this version writes"
            };
            let c = match d.name.as_deref() {
                Some(name) => check(
                    Level::Warn,
                    "job_unit",
                    format!("{name}: its scheduler unit {what}"),
                )
                .job(name),
                None => check(
                    Level::Warn,
                    "job_unit",
                    format!("The shared failure recorder ({}) {what}", d.unit),
                ),
            };
            c.fix("kronloopctl reconcile")
        })
        .collect()
}

/// S3: a job's secret reads, within `limit` like the store check. `None`
/// when the store gave no answer in time.
async fn secret_states_within(
    backend: Arc<dyn secrets::SecretBackend>,
    names: Vec<String>,
    ctx: AuditContext,
    limit: Duration,
) -> Option<Vec<(String, SecretState)>> {
    if names.is_empty() {
        return Some(Vec::new());
    }
    let read = tokio::task::spawn_blocking(move || secrets::secret_states(&*backend, &names, &ctx));
    match tokio::time::timeout(limit, read).await {
        Ok(Ok(states)) => Some(states),
        // The read panicked: report it like a store without an answer.
        Ok(Err(_)) | Err(_) => None,
    }
}

/// The user name for `loginctl` and the fix line.
fn user_name() -> String {
    for var in ["USER", "LOGNAME"] {
        if let Ok(v) = std::env::var(var) {
            if !v.is_empty() {
                return v;
            }
        }
    }
    #[cfg(unix)]
    {
        // SAFETY: getuid has no preconditions.
        unsafe { libc::getuid() }.to_string()
    }
    #[cfg(not(unix))]
    {
        "$USER".into()
    }
}

async fn linger_check(env: &UnitEnv) -> Check {
    let Some(loginctl) = env.find("loginctl") else {
        return check(
            Level::Info,
            "linger",
            "loginctl not found: skipped the linger check",
        );
    };
    let user = user_name();
    let fix = format!("sudo loginctl enable-linger {user}");
    let run = tokio::process::Command::new(&loginctl)
        .args(["show-user", &user, "-p", "Linger"])
        .env_clear()
        .envs(env.vars())
        .kill_on_drop(true)
        .output();
    let output = match tokio::time::timeout(Duration::from_secs(3), run).await {
        Ok(Ok(out)) if out.status.success() => String::from_utf8_lossy(&out.stdout).into_owned(),
        _ => {
            return check(
                Level::Warn,
                "linger",
                format!(
                    "Could not read linger for {user}: if it is off, jobs stop when you log out"
                ),
            )
            .fix(fix)
        }
    };
    let value = output
        .lines()
        .find_map(|l| l.trim().strip_prefix("Linger="))
        .unwrap_or("")
        .trim();
    if value == "yes" {
        check(
            Level::Ok,
            "linger",
            "Linger is on: jobs run while you are logged out",
        )
    } else {
        check(
            Level::Fail,
            "linger",
            "Linger is off: jobs stop when you log out",
        )
        .fix(fix)
    }
}

async fn store_check(rt: &Runtime, store: StoreKind) -> Check {
    let (probe, _) = match tokio::time::timeout(
        Duration::from_secs(3),
        health::probe_secrets(&rt.repo, &rt.dirs),
    )
    .await
    {
        Ok(result) => result,
        Err(_) => (ProbeResult::TimedOut, Some(store)),
    };
    let problem = match probe {
        ProbeResult::Ok(()) => {
            let label = match store {
                StoreKind::Keyring => store.label().to_string(),
                StoreKind::File => format!(
                    "file {} (only you can read it)",
                    rt.dirs.secrets_path().display()
                ),
            };
            return check(Level::Ok, "secrets", format!("Secret store: {label}"));
        }
        ProbeResult::Failed(message) => message,
        ProbeResult::TimedOut => "no answer in 3 seconds".into(),
    };
    match store {
        StoreKind::Keyring if cfg!(target_os = "linux") => check(
            Level::Warn,
            "secrets",
            format!("The system keyring can't be read ({problem}): jobs with secrets wait until it is unlocked"),
        )
        .fix("log in to a desktop session, or on a server: kronloopctl secret backend file --move --yes"),
        StoreKind::Keyring => check(
            Level::Warn,
            "secrets",
            format!("The system keyring can't be read ({problem})"),
        )
        .fix("log in to unlock your keychain"),
        StoreKind::File => check(
            Level::Fail,
            "secrets",
            format!("The secrets file can't be used: {problem}"),
        )
        .fix(format!("chmod 600 {}", rt.dirs.secrets_path().display())),
    }
}

fn data_check(data: &Path) -> Check {
    if !data.is_dir() {
        return check(
            Level::Fail,
            "data",
            format!("Data folder {} is missing", data.display()),
        )
        .fix(format!("mkdir -p {}", data.display()));
    }
    if writable(data) {
        check(
            Level::Ok,
            "data",
            format!("Data folder {} is writable", data.display()),
        )
    } else {
        check(
            Level::Fail,
            "data",
            format!("Data folder {} is not writable by you", data.display()),
        )
        .fix(format!("sudo chown -R {} {}", user_name(), data.display()))
    }
}

#[cfg(unix)]
fn writable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: a valid NUL-terminated path; access only reads.
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}

#[cfg(not(unix))]
fn writable(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|m| !m.permissions().readonly())
        .unwrap_or(false)
}

/// Boxed jobs need `bwrap` and `socat` on the unit's PATH (Linux).
fn box_tool_checks(env: &UnitEnv, jobs: &[JobView<'_>]) -> Vec<Check> {
    let boxed: Vec<&str> = jobs
        .iter()
        .filter(|v| v.job.boxed)
        .map(|v| v.job.name.as_str())
        .collect();
    if boxed.is_empty() {
        return Vec::new();
    }
    let names = boxed.join(", ");
    let mut out = Vec::new();
    for (tool, package) in [("bwrap", "bubblewrap"), ("socat", "socat")] {
        if env.find(tool).is_none() {
            out.push(
                check(
                    Level::Warn,
                    "box_tools",
                    format!("{tool} is not on the PATH jobs use: boxed jobs can't start ({names})"),
                )
                .fix(format!("sudo apt install {package}")),
            );
        }
    }
    if out.is_empty() {
        out.push(check(
            Level::Ok,
            "box_tools",
            format!("bwrap and socat found for boxed jobs ({names})"),
        ));
    }
    out
}

fn job_checks(
    view: &JobView<'_>,
    secret_states: Option<Vec<(String, SecretState)>>,
    known: &[String],
) -> Vec<Check> {
    let job = view.job;
    let name = job.name.as_str();
    let mut out = Vec::new();
    let prompt = Path::new(&job.prompt_path);
    if !prompt.is_file() {
        out.push(
            check(
                Level::Fail,
                "job_prompt",
                format!("{name}: prompt file {} is missing", prompt.display()),
            )
            .job(name)
            .fix(format!(
                "kronloopctl job update {name} --prompt-file <FILE>"
            )),
        );
    }
    if let Some(cwd) = job.cwd.as_deref() {
        if !Path::new(cwd).is_dir() {
            out.push(
                check(
                    Level::Fail,
                    "job_cwd",
                    format!("{name}: working folder {cwd} is not a folder"),
                )
                .job(name)
                .fix(format!(
                    "mkdir -p {cwd}   (or: kronloopctl job update {name} --cwd <FOLDER>)"
                )),
            );
        }
    }
    if let Some(hook) = job.post_run_hook.as_deref() {
        let path = Path::new(hook);
        if !path.is_file() {
            out.push(
                check(
                    Level::Fail,
                    "job_hook",
                    format!("{name}: after-run hook {hook} is missing"),
                )
                .job(name)
                .fix(format!(
                    "create {hook}, or change the job's after-run hook in the app"
                )),
            );
        } else if !executable(path) {
            out.push(
                check(
                    Level::Fail,
                    "job_hook",
                    format!("{name}: after-run hook {hook} can't be run"),
                )
                .job(name)
                .fix(format!("chmod +x {hook}")),
            );
        }
    }
    if job.kronbot_id.is_some() && view.bot.is_none() {
        out.push(
            check(
                Level::Fail,
                "job_kronbot",
                format!("{name}: its Kronbot no longer exists"),
            )
            .job(name)
            .fix(format!(
                "kronloopctl job update {name} --kronbot <SLUG>   (or --kronbot none)"
            )),
        );
    }
    if secret_states.is_none() {
        out.push(
            check(
                Level::Warn,
                "job_secret",
                format!(
                    "{name}: can't check secret {}: the store gave no answer in 3 seconds",
                    view.secrets.join(", ")
                ),
            )
            .job(name),
        );
    }
    for (secret, state) in secret_states.unwrap_or_default() {
        let line = match state {
            SecretState::Set => continue,
            SecretState::Missing => check(
                Level::Fail,
                "job_secret",
                format!("{name}: secret {secret} is not set"),
            )
            .fix(format!("kronloopctl secret set {secret}")),
            SecretState::StoreLocked => check(
                Level::Warn,
                "job_secret",
                format!("{name}: can't check secret {secret}: the store is locked"),
            ),
            SecretState::Error(e) => check(
                Level::Fail,
                "job_secret",
                format!("{name}: secret {secret} can't be read: {e}"),
            )
            .fix(format!("kronloopctl secret set {secret}")),
        };
        out.push(line.job(name));
    }
    let names = super::secret_env::names_for(job, view.bot, known);
    let plain: Vec<&str> = super::secret_env::plain_values(job, &names)
        .into_iter()
        .map(|(k, _)| k)
        .collect();
    if !plain.is_empty() {
        out.push(
            check(
                Level::Warn,
                "job_env_secret",
                format!(
                    "{name}: secret {} {} a plain value in the job's environment (jobs.env)",
                    plain.join(", "),
                    if plain.len() == 1 { "holds" } else { "hold" },
                ),
            )
            .job(name)
            .fix(format!("kronloopctl secret adopt {name}")),
        );
    }
    let api_key_in_env = job
        .env
        .as_ref()
        .is_some_and(|env| env.contains_key(API_KEY_SECRET));
    if !view.local && (view.secrets.iter().any(|s| s == API_KEY_SECRET) || api_key_in_env) {
        let rest: Vec<&str> = job
            .secret_keys
            .iter()
            .map(String::as_str)
            .filter(|s| *s != API_KEY_SECRET)
            .collect();
        let fix = if api_key_in_env {
            format!("remove ANTHROPIC_API_KEY from {name}'s environment in the app")
        } else {
            format!(
                "kronloopctl job update {name} --secrets {}",
                if rest.is_empty() {
                    "none".to_string()
                } else {
                    rest.join(",")
                }
            )
        };
        out.push(
            check(
                Level::Warn,
                "job_api_key",
                format!("{name}: ANTHROPIC_API_KEY makes its runs bill your API account, not your subscription"),
            )
            .job(name)
            .fix(fix),
        );
    }
    if out.is_empty() {
        out.push(check(Level::Ok, "job", format!("{name}: ready")).job(name));
    }
    out
}

#[cfg(unix)]
fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .map(|m| m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn executable(path: &Path) -> bool {
    path.is_file()
}

/// E4: enabled jobs on the stored login (it can end) get an `info` line with
/// the command that gives them their own token.
fn token_info(jobs: &[JobView<'_>]) -> Vec<Check> {
    jobs.iter()
        .filter(|v| !v.local && !v.secrets.iter().any(|s| s == TOKEN_SECRET))
        .map(|v| {
            let name = v.job.name.as_str();
            // The job's own secrets, without the API key doctor warns about.
            let mut list: Vec<&str> = v
                .job
                .secret_keys
                .iter()
                .map(String::as_str)
                .filter(|s| *s != API_KEY_SECRET)
                .collect();
            list.push(TOKEN_SECRET);
            check(
                Level::Info,
                "job_token",
                format!("{name}: uses your stored Claude login, which can end; a token keeps unattended runs going"),
            )
            .job(name)
            .fix(format!(
                "kronloopctl job update {name} --secrets {}   (after `claude setup-token` and `kronloopctl secret set CLAUDE_CODE_OAUTH_TOKEN`)",
                list.join(",")
            ))
        })
        .collect()
}

pub fn failed(checks: &[Check]) -> bool {
    checks.iter().any(|c| c.level == Level::Fail)
}

pub fn print_text(checks: &[Check]) {
    for c in checks {
        println!("{:<4}  {}", c.level.word(), c.message);
        if let Some(fix) = &c.fix {
            println!("      fix: {fix}");
        }
    }
    let fails = checks.iter().filter(|c| c.level == Level::Fail).count();
    let warns = checks.iter().filter(|c| c.level == Level::Warn).count();
    println!();
    match (fails, warns) {
        (0, 0) => println!("All checks passed."),
        (0, w) => println!("No failures, {w} warning(s)."),
        (f, w) => println!(
            "{f} problem(s) to fix, {w} warning(s). Jobs may not run until the failures are fixed."
        ),
    }
}

pub fn to_json(checks: &[Check], env: &UnitEnv) -> serde_json::Value {
    serde_json::json!({
        "ok": !failed(checks),
        "unit_path": env.path,
        "checks": checks.iter().map(Check::to_json).collect::<Vec<_>>(),
    })
}

pub async fn run(rt: &Runtime, json: bool) -> anyhow::Result<()> {
    let checks = collect(rt).await?;
    if json {
        let env = UnitEnv::from_env()?;
        println!("{}", serde_json::to_string_pretty(&to_json(&checks, &env))?);
    } else {
        print_text(&checks);
    }
    exit_for(&checks)
}

/// Exit 1 when any check failed (after flushing what was printed).
pub fn exit_for(checks: &[Check]) -> anyhow::Result<()> {
    if failed(checks) {
        use std::io::Write as _;
        std::io::stdout().flush()?;
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kronloop_core::secrets::{SecretBackend, SecretResult};
    use std::sync::mpsc;
    use std::sync::Mutex;

    /// A store whose reads wait until the test lets them go.
    struct Stuck(Mutex<mpsc::Receiver<()>>);

    impl SecretBackend for Stuck {
        fn set_with_context(&self, _: &str, _: &str, _: &AuditContext) -> SecretResult<()> {
            Ok(())
        }
        fn get_with_context(&self, _: &str, _: &AuditContext) -> SecretResult<Option<String>> {
            let _ = self.0.lock().unwrap().recv();
            Ok(None)
        }
        fn delete_with_context(&self, _: &str, _: &AuditContext) -> SecretResult<()> {
            Ok(())
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn secret_reads_give_up_when_the_store_does_not_answer() {
        let (release, wait) = mpsc::channel();
        let backend: Arc<dyn SecretBackend> = Arc::new(Stuck(Mutex::new(wait)));
        let states = secret_states_within(
            backend,
            vec!["NTFY_TOPIC".into()],
            AuditContext::Unknown,
            Duration::from_millis(50),
        )
        .await;
        assert!(states.is_none());
        // Let the stuck read end so the runtime can shut down.
        release.send(()).unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn secret_reads_that_answer_are_returned() {
        let backend: Arc<dyn SecretBackend> =
            Arc::new(kronloop_core::secrets::InMemoryBackend::new());
        backend.set("SET", "x").unwrap();
        let states = secret_states_within(
            backend,
            vec!["SET".into(), "MISSING".into()],
            AuditContext::Unknown,
            ANSWER_LIMIT,
        )
        .await
        .unwrap();
        assert!(matches!(states[0], (ref n, SecretState::Set) if n == "SET"));
        assert!(matches!(states[1], (ref n, SecretState::Missing) if n == "MISSING"));
    }
}
