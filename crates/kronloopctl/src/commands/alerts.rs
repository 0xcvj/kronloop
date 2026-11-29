//! `kronloopctl alerts set webhook|desktop|none`, `alerts show`,
//! `alerts test`: where failure alerts go (the owner notifier, settings key
//! `memory.notifier`). The webhook URL is the secret `KRONLOOP_ALERT_URL` in
//! the store in use; nothing here prints it.
use crate::exit::UsageError;
use crate::runtime::Runtime;
use kronloop_core::job::Job;
use kronloop_core::memory::notifier::{
    self, DesktopNotifier, Notifier, NotifyEvent, NotifyKind, WebhookNotifier, ALERT_URL_SECRET,
};
use kronloop_core::secrets::{self, SecretBackend, SecretState};

#[derive(Debug, clap::Subcommand)]
pub enum AlertsCmd {
    /// Choose where alerts go: `webhook` (asks for the URL: stdin, or a
    /// hidden prompt on a terminal), `desktop` or `none`.
    Set {
        #[arg(value_parser = ["webhook", "desktop", "none"])]
        channel: String,
    },
    /// The channel in use (never the URL).
    Show,
    /// Send one test alert through the channel in use.
    Test,
}

fn usage(message: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(UsageError::new(message))
}

pub async fn run(rt: &Runtime, cmd: AlertsCmd, json: bool) -> anyhow::Result<()> {
    match cmd {
        AlertsCmd::Set { channel } => set(rt, &channel, json).await,
        AlertsCmd::Show => show(rt, json).await,
        AlertsCmd::Test => test(rt, json).await,
    }
}

async fn channel(rt: &Runtime) -> anyhow::Result<String> {
    Ok(crate::memory_ops::notifier_setting(&rt.repo).await?)
}

/// Whether the webhook URL is set in the store in use (never the value).
async fn url_state(rt: &Runtime) -> SecretState {
    match super::secret::audited(rt).await {
        Ok(backend) => {
            let ctx = rt.ctx.clone();
            let read = tokio::task::spawn_blocking(move || {
                SecretState::of(&backend.get_with_context(ALERT_URL_SECRET, &ctx))
            });
            match tokio::time::timeout(std::time::Duration::from_secs(5), read).await {
                Ok(Ok(state)) => state,
                Ok(Err(e)) => SecretState::Error(e.to_string()),
                Err(_) => SecretState::StoreLocked,
            }
        }
        Err(e) => SecretState::Error(e.to_string()),
    }
}

async fn set(rt: &Runtime, channel: &str, json: bool) -> anyhow::Result<()> {
    crate::memory_ops::refuse_here("changing the alert channel")?;
    if channel == "webhook" {
        let url = super::secret::read_value(ALERT_URL_SECRET)?;
        let url = url.trim();
        if url.is_empty() {
            return Err(usage("refusing an empty URL"));
        }
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err(usage(
                "the webhook URL must start with https:// (or http://)",
            ));
        }
        let backend = super::secret::audited(rt).await?;
        secrets::store_secret(&backend, &rt.repo, ALERT_URL_SECRET, url, &rt.ctx).await?;
    }
    let stored =
        crate::memory_ops::set_notifier(&rt.repo, channel, kronloop_core::env_mode::in_run())
            .await?;
    if json {
        println!("{}", serde_json::json!({ "channel": stored }));
        return Ok(());
    }
    match stored.as_str() {
        "webhook" => {
            let kind = secrets::store_kind(&rt.repo).await?;
            println!(
                "alerts: webhook (URL stored as the secret {ALERT_URL_SECRET} in the {})",
                kind.name()
            );
            println!("Send a test alert: kronloopctl alerts test");
        }
        "desktop" => {
            println!("alerts: desktop notification");
            println!("Send a test alert: kronloopctl alerts test");
        }
        _ => println!("alerts: off"),
    }
    Ok(())
}

async fn show(rt: &Runtime, json: bool) -> anyhow::Result<()> {
    let channel = channel(rt).await?;
    let url = (channel == "webhook").then_some(());
    let state = match url {
        Some(()) => Some(url_state(rt).await),
        None => None,
    };
    if json {
        let mut out = serde_json::json!({ "channel": channel });
        if let Some(state) = &state {
            out["url_set"] = serde_json::Value::Bool(*state == SecretState::Set);
            out["url"] = serde_json::to_value(state)?;
        }
        println!("{out}");
        return Ok(());
    }
    match (channel.as_str(), state) {
        ("webhook", Some(SecretState::Set)) => println!("webhook (URL set)"),
        ("webhook", Some(state)) => println!(
            "webhook (URL {}: run `kronloopctl alerts set webhook`)",
            state.text()
        ),
        ("desktop", _) => println!("desktop notification"),
        _ => println!("off (none)"),
    }
    Ok(())
}

async fn test(rt: &Runtime, json: bool) -> anyhow::Result<()> {
    let channel = channel(rt).await?;
    let sender: Box<dyn Notifier> = match channel.as_str() {
        "webhook" => Box::new(WebhookNotifier::new(
            notifier::read_alert_url(&rt.repo, &rt.dirs, &rt.ctx).await?,
        )),
        "desktop" => Box::new(DesktopNotifier::new()),
        _ => {
            return Err(usage(
                "alerts are off: choose a channel first (kronloopctl alerts set webhook)",
            ))
        }
    };
    let event = NotifyEvent {
        kind: NotifyKind::Alert,
        bot_id: None,
        bot_name: None,
        text: format!(
            "Kronloop on {}: test alert. A failing scheduled job reports here.",
            notifier::host_name()
        ),
        dedupe_id: format!("alerts-test-{}", chrono::Utc::now().timestamp_millis()),
    };
    tokio::task::spawn_blocking(move || sender.notify(&event)).await??;
    if json {
        println!(
            "{}",
            serde_json::json!({ "sent": true, "channel": channel })
        );
    } else {
        println!("Test alert sent ({channel}).");
    }
    Ok(())
}

/// The `doctor` line for the alert channel: `warn` on `none` when at least
/// one job is enabled and none of them has a post-run hook (a failing job
/// then tells no one); with no enabled job it is `info`.
pub async fn doctor_check(rt: &Runtime, jobs: &[Job]) -> super::doctor::Check {
    use super::doctor::{Check, Level};
    let line = |level, message: String, fix: Option<&str>| Check {
        level,
        check: "alerts",
        job: None,
        message,
        fix: fix.map(str::to_string),
    };
    let channel = match channel(rt).await {
        Ok(c) => c,
        Err(e) => return line(Level::Warn, format!("Alerts: {e}"), None),
    };
    match channel.as_str() {
        "webhook" => {
            let state = url_state(rt).await;
            if state != SecretState::Set {
                return line(
                    Level::Warn,
                    format!(
                        "Alerts: webhook, but its URL ({ALERT_URL_SECRET}) is {}",
                        state.text()
                    ),
                    Some("kronloopctl alerts set webhook"),
                );
            }
            let has_curl = super::doctor::UnitEnv::from_env()
                .ok()
                .and_then(|env| {
                    kronloop_core::health::find_program_in("curl", std::ffi::OsStr::new(&env.path))
                })
                .is_some();
            if !has_curl {
                return line(
                    Level::Warn,
                    "Alerts: webhook, but `curl` is not on the scheduler's PATH".into(),
                    Some("sudo apt install curl"),
                );
            }
            line(
                Level::Ok,
                "Alerts: webhook (URL in the secret store)".into(),
                None,
            )
        }
        "desktop" => line(Level::Ok, "Alerts: desktop notification".into(), None),
        _ => {
            let enabled: Vec<&Job> = jobs
                .iter()
                .filter(|j| j.enabled && j.deleted_at.is_none())
                .collect();
            if enabled.is_empty() {
                line(
                    Level::Info,
                    "Alerts: off (no job is enabled yet)".into(),
                    Some("kronloopctl alerts set webhook   (or: kronloopctl alerts set desktop)"),
                )
            } else if enabled.iter().any(|j| j.post_run_hook.is_some()) {
                line(
                    Level::Info,
                    "Alerts: off (jobs with a post-run hook report on their own)".into(),
                    None,
                )
            } else {
                line(
                    Level::Warn,
                    "Alerts: off, and no enabled job has a post-run hook: a failing job tells no one"
                        .into(),
                    Some("kronloopctl alerts set webhook   (or: kronloopctl alerts set desktop)"),
                )
            }
        }
    }
}
