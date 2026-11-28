//! The runner's watcher for an ask-first job (spec §6, Notification row).
//!
//! It runs beside the CLI in the runner process, which keeps the real
//! desktop environment (the hook runs in the CLI's clean one, without a
//! session bus). Every poll it lists its own run's requests; each new
//! pending one gets one notification with the buttons Deny and Allow once
//! ([`ask_command`]). A button press decides with `by = "notification"`
//! through the same compare-and-swap as the app, so the first answer wins.
//! A request decided elsewhere has its notification closed (the tool's
//! process is killed). Nothing is shown when the notifier is `none`.

use kronloop_core::ask::matcher::RuleKey;
use kronloop_core::ask::rule_verb;
use kronloop_core::ask::store::{AskDecision, AskRequest, AskState};
use kronloop_core::db::Repo;
use kronloop_core::memory::localtime;
use kronloop_core::memory::notifier::{ask_command, NOTIFIER_KEY};
use kronloop_core::memory::sleep::now_ms;
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::process::Stdio;
use std::time::Duration;
use tokio::task::JoinHandle;

/// How often the runner's watcher looks for new requests.
pub const WATCH_POLL: Duration = Duration::from_secs(1);

#[derive(Debug, Clone)]
pub struct WatchConfig {
    pub run_id: String,
    /// The bot's name (or the job's) for the title.
    pub bot_name: String,
    /// As `std::env::consts::OS`.
    pub os: &'static str,
    /// `PATH` for the tool lookup; `None` uses this process's `PATH`.
    pub path: Option<OsString>,
    pub poll: Duration,
}

impl WatchConfig {
    pub fn new(run_id: &str, bot_name: &str) -> WatchConfig {
        WatchConfig {
            run_id: run_id.into(),
            bot_name: bot_name.into(),
            os: std::env::consts::OS,
            path: None,
            poll: WATCH_POLL,
        }
    }
}

pub struct Watch {
    stop: tokio::sync::watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl Watch {
    /// Starts watching, or `None` when the owner's notifier is not
    /// `desktop` or this OS has no ask notification.
    pub async fn start(repo: Repo, config: WatchConfig) -> Option<Watch> {
        let notifier = repo.settings_get(NOTIFIER_KEY).await.ok().flatten();
        if notifier.as_deref() != Some("desktop") {
            return None;
        }
        if let Err(error) = ask_command(config.os, "", "", 1) {
            tracing::info!("ask first: no notification: {error}");
            return None;
        }
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let task = tokio::spawn(watch_loop(repo, config, stopped));
        Some(Watch { stop, task })
    }

    /// Stops the watcher and closes every notification it still shows.
    pub async fn stop(self) {
        let _ = self.stop.send(true);
        let _ = self.task.await;
    }
}

async fn watch_loop(
    repo: Repo,
    config: WatchConfig,
    mut stopped: tokio::sync::watch::Receiver<bool>,
) {
    let mut seen: HashSet<String> = HashSet::new();
    let mut live: HashMap<String, JoinHandle<()>> = HashMap::new();
    loop {
        match repo.ask_list_for_run(&config.run_id).await {
            Ok(rows) => {
                for row in rows {
                    if row.state != AskState::Pending {
                        // Decided elsewhere (or by this notification): close it.
                        if let Some(handle) = live.remove(&row.id) {
                            handle.abort();
                        }
                        continue;
                    }
                    if seen.insert(row.id.clone()) {
                        if let Some(handle) = notify(&repo, &config, &row).await {
                            live.insert(row.id.clone(), handle);
                        }
                    }
                }
            }
            Err(error) => tracing::warn!("ask first: watcher read failed: {error}"),
        }
        live.retain(|_, handle| !handle.is_finished());
        tokio::select! {
            _ = stopped.changed() => break,
            _ = tokio::time::sleep(config.poll) => {}
        }
    }
    for (_, handle) in live {
        handle.abort();
    }
}

/// Title, body and give-up time of one request's notification.
pub fn texts(
    bot_name: &str,
    row: &AskRequest,
    pattern: Option<&str>,
    now: i64,
) -> (String, String, u64) {
    let verb = RuleKey::parse(&row.rule_key)
        .map(|key| rule_verb(&key, pattern))
        .unwrap_or_else(|| "do something that needs your answer".into());
    let title = format!("{bot_name} wants to {verb}");
    let deadline = row
        .deadline_at
        .unwrap_or(now + (crate::ask_hook::ASK_JOB_WAIT_S as i64) * 1000);
    let by = localtime::clock_hm(deadline).unwrap_or_else(|| "soon".into());
    let body = format!("{}\nanswer by {by}", row.input);
    let give_up_s = ((deadline - now).max(1000) / 1000) as u64;
    (title, body, give_up_s)
}

/// What the tool printed: Linux `allow` / `deny`, macOS
/// `button returned:Allow once` / `button returned:Deny`. Anything else
/// (dismissed, expired, `gave up:true`) decides nothing.
pub fn parse_choice(stdout: &str) -> Option<AskDecision> {
    let text = stdout.trim().to_ascii_lowercase();
    if text == "allow" || text.contains("button returned:allow once") {
        Some(AskDecision::Allowed)
    } else if text == "deny" || text.contains("button returned:deny") {
        Some(AskDecision::Denied)
    } else {
        None
    }
}

async fn notify(repo: &Repo, config: &WatchConfig, row: &AskRequest) -> Option<JoinHandle<()>> {
    let pattern = match repo.ask_rules_list().await {
        Ok(rules) => rules
            .into_iter()
            .find(|r| r.key == row.rule_key)
            .and_then(|r| r.pattern),
        Err(_) => None,
    };
    let (title, body, give_up_s) = texts(&config.bot_name, row, pattern.as_deref(), now_ms());
    let (program, args) = match ask_command(config.os, &title, &body, give_up_s) {
        Ok(command) => command,
        Err(error) => {
            tracing::info!("ask first: no notification: {error}");
            return None;
        }
    };
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if let Some(path) = &config.path {
        cmd.env("PATH", path);
    }
    let repo = repo.clone();
    let id = row.id.clone();
    Some(tokio::spawn(async move {
        // Aborting this task drops the child, which kills the tool.
        let out = match cmd.output().await {
            Ok(out) => out,
            Err(error) => {
                tracing::warn!("ask first: `{program}` did not start: {error}");
                return;
            }
        };
        let Some(decision) = parse_choice(&String::from_utf8_lossy(&out.stdout)) else {
            return;
        };
        if let Err(error) = repo.ask_decide(&id, decision, "notification").await {
            tracing::warn!("ask first: notification answer not saved: {error}");
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_from_both_tools() {
        assert_eq!(parse_choice("allow\n"), Some(AskDecision::Allowed));
        assert_eq!(parse_choice("deny\n"), Some(AskDecision::Denied));
        assert_eq!(
            parse_choice("button returned:Allow once, gave up:false\n"),
            Some(AskDecision::Allowed)
        );
        assert_eq!(
            parse_choice("button returned:Deny, gave up:false"),
            Some(AskDecision::Denied)
        );
        assert_eq!(parse_choice(""), None);
        assert_eq!(parse_choice("button returned:, gave up:true"), None);
    }

    #[test]
    fn protected_name_title_says_git_or_tool_settings() {
        let row = AskRequest {
            id: "a".into(),
            run_id: "r".into(),
            kronbot_id: None,
            chat_turn_id: None,
            runtime: "claude".into(),
            tool: "Write".into(),
            input: "/w/.git/hooks/x".into(),
            input_hash: "h".into(),
            rule_key: "protected_name".into(),
            cwd: None,
            state: AskState::Pending,
            created_at: 0,
            deadline_at: Some(60_000),
            decided_at: None,
            decided_by: None,
        };
        let (title, body, _) = texts("Smoke Bot", &row, None, 0);
        assert_eq!(title, "Smoke Bot wants to change git or tool settings");
        assert!(body.starts_with("/w/.git/hooks/x\n"), "{body}");
    }
}
