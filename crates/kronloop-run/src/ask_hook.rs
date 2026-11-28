//! `kronloop-run --ask-first`: the checker Claude Code's `PreToolUse` hook
//! runs before every tool use of a "Full access, ask first" job (spec §4.1).
//!
//! It reads the tool call on stdin and finds its run through
//! `KRONLOOP_RUN_ID` and the data dir. No match: exit 0, nothing printed,
//! nothing stored. Match: a pending `ask_requests` row and a run log line,
//! then it waits for the owner's answer and prints Claude's deny answer
//! unless the call was allowed.
//!
//! **Fail closed.** Claude runs the tool when a hook outlives its `timeout`
//! (step 0, 2026-11-28), so the hook answers by itself a margin before that
//! timeout, and every error answers deny. The hook never notifies: it runs
//! inside the CLI's clean environment, without the desktop session bus; the
//! runner's watcher (`ask_watch`) does that.

use crate::log_writer::{self, Stream, TimestampingWriter};
use anyhow::{anyhow, Context, Result};
use kronloop_core::ask::boxing::{box_config, check_box, sandbox_settings, BoxConfig, BoxVerdict};
use kronloop_core::ask::matcher::{check, input_hash, RuleKey, ToolCall};
use kronloop_core::ask::store::{AskDecision, AskState, DecideOutcome, NewAsk};
use kronloop_core::ask::{rule_name, to_rules};
use kronloop_core::db::Repo;
use kronloop_core::job::Job;
use kronloop_core::kronbot::invocation::AskHook;
use kronloop_core::memory::sleep::now_ms;
use kronloop_core::paths::Dirs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long a job waits for the owner, at most (spec §4.5).
pub const ASK_JOB_WAIT_S: u64 = 900;
/// Added to the wait for the hook `timeout` Claude gets.
pub const ASK_HOOK_SLACK_S: u64 = 120;
/// Debug builds only: the hook `timeout` in seconds, for tests.
pub const HOOK_TIMEOUT_ENV: &str = "KRONLOOP_ASK_HOOK_TIMEOUT_S";

/// Hook input larger than this is refused.
const STDIN_CAP: usize = 1 << 20;
/// How often a waiting hook reads its request.
const POLL: Duration = Duration::from_millis(500);
/// A job with less time left than this refuses at once.
const TOO_LITTLE_LEFT_MS: i64 = 120_000;
/// The wait ends this long before the job's own timeout.
const JOB_END_MARGIN_MS: i64 = 60_000;

pub const REFUSED_BY_OWNER: &str = "Refused by your owner.";
pub const REFUSED_TOO_LITTLE_TIME: &str = "Refused: the job has too little time left to ask.";
pub const REFUSED_COULD_NOT_CHECK: &str = "Refused: Kronloop could not check this action.";
pub const REFUSED_OFF_LIMITS: &str = "Refused: that file is off limits to bots.";
pub const REFUSED_COMMAND_TOO_LONG: &str =
    "Refused: that command is too long to show for approval. Split it into shorter steps.";

/// A box summary is at most this many characters, like the matcher's. A
/// path is cut; a command to run outside the box must fit whole, because
/// "Allow once" runs all of it unboxed.
const BOX_SUMMARY_MAX_CHARS: usize = 500;

/// "Refused: no answer within <N> minutes."
pub fn refused_no_answer(minutes: i64) -> String {
    let minutes = minutes.max(1);
    let unit = if minutes == 1 { "minute" } else { "minutes" };
    format!("Refused: no answer within {minutes} {unit}.")
}

/// The hook `timeout` the runner writes into Claude's settings.
pub fn hook_timeout_s() -> u64 {
    #[cfg(debug_assertions)]
    if let Some(s) = std::env::var(HOOK_TIMEOUT_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|s| *s > 0)
    {
        return s;
    }
    ASK_JOB_WAIT_S + ASK_HOOK_SLACK_S
}

/// The hook answers this long before its own timeout: `min(30 s, timeout / 4)`.
pub fn hook_margin(timeout: Duration) -> Duration {
    (timeout / 4).min(Duration::from_secs(30))
}

/// The hook of this runner binary, for an `ask_first` job's invocation;
/// a boxed job's hook carries its `sandbox` settings. `None` (no full
/// access) when the runner cannot name its own path, or a boxed job's box
/// cannot be built.
pub fn job_hook(dirs: &Dirs, job: &Job) -> Option<AskHook> {
    let runner_path = std::env::current_exe().ok()?;
    let sandbox = if job.boxed {
        Some(sandbox_settings(&job_box(dirs, job).ok()?))
    } else {
        None
    };
    Some(AskHook {
        runner_path,
        timeout_s: hook_timeout_s(),
        sandbox,
    })
}

/// The box of a boxed job's run, built the same way by the runner (for
/// Claude's settings) and by the hook (for its checks): the real home, the
/// data dir, the bot's folder, the job's working folder, its
/// `box_folders`, and `/tmp` plus `$TMPDIR`. The working folder is the
/// run's ([`Job::run_cwd`]: a Kronbot job without one works in its bot's
/// folder); a job without a bot has its working folder as its own folder;
/// a job with neither has no box.
pub fn job_box(dirs: &Dirs, job: &Job) -> Result<BoxConfig> {
    let home = kronloop_core::paths::home_dir().context("home folder")?;
    let cwd = job
        .run_cwd(dirs)
        .map(PathBuf::from)
        .ok_or_else(|| anyhow!("the job has no working folder"))?;
    let bot_dir = job
        .kronbot_id
        .as_deref()
        .map(|id| dirs.kronbot_dir(id))
        .unwrap_or_else(|| cwd.clone());
    let folders: Vec<PathBuf> = job.box_folders.iter().map(PathBuf::from).collect();
    let mut tmp = vec![PathBuf::from("/tmp")];
    if let Some(dir) = std::env::var_os("TMPDIR").filter(|d| !d.is_empty()) {
        tmp.push(PathBuf::from(dir));
    }
    Ok(box_config(
        &home, &dirs.data, &bot_dir, &cwd, &folders, &tmp,
    ))
}

/// A path cut to the summary length.
fn path_summary(path: &str) -> String {
    path.chars().take(BOX_SUMMARY_MAX_CHARS).collect()
}

/// Claude's `PreToolUse` deny answer.
pub fn deny_json(reason: &str) -> String {
    serde_json::json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": reason,
        }
    })
    .to_string()
}

/// The hook mode: stdin in, Claude's answer out, always exit 0.
pub async fn run_mode() -> i32 {
    let mut input = Vec::new();
    let read = std::io::stdin()
        .lock()
        .take(STDIN_CAP as u64 + 1)
        .read_to_end(&mut input);
    let out = match read {
        Ok(_) if input.len() <= STDIN_CAP => answer(&input).await,
        _ => deny_json(REFUSED_COULD_NOT_CHECK),
    };
    if !out.is_empty() {
        use std::io::Write;
        let mut stdout = std::io::stdout().lock();
        let _ = writeln!(stdout, "{out}");
        let _ = stdout.flush();
    }
    0
}

/// What the hook prints for `input`: empty allows, anything else is the
/// deny answer. Reads `KRONLOOP_RUN_ID` and the data dir from this
/// process's environment.
pub async fn answer(input: &[u8]) -> String {
    let started = Instant::now();
    let timeout = Duration::from_secs(hook_timeout_s());
    let margin = hook_margin(timeout);
    let hook_limit = started + timeout - margin;
    // Safety net for a stuck database: still answered before the timeout.
    let net = timeout - margin / 2;
    match tokio::time::timeout(net, decide(input, hook_limit)).await {
        Ok(Ok(None)) => String::new(),
        Ok(Ok(Some(reason))) => deny_json(&reason),
        Ok(Err(error)) => {
            tracing::warn!("ask first: {error:#}");
            deny_json(REFUSED_COULD_NOT_CHECK)
        }
        Err(_) => deny_json(REFUSED_COULD_NOT_CHECK),
    }
}

/// `None` allows; `Some(reason)` denies.
async fn decide(input: &[u8], hook_limit: Instant) -> Result<Option<String>> {
    let value: serde_json::Value = serde_json::from_slice(input).context("hook input")?;
    let call = ToolCall::from_hook_json(&value).ok_or_else(|| anyhow!("no tool_name"))?;
    let run_id = std::env::var(kronloop_core::env_mode::RUN_ID_VAR)
        .ok()
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| anyhow!("no run id"))?;
    let dirs = Dirs::resolve().context("data dir")?;
    let db_path = dirs.db_path();
    if !db_path.is_file() {
        return Err(anyhow!("no database at {}", db_path.display()));
    }
    let repo = Repo::open_file(&db_path).await.context("open database")?;

    let run = repo.get_run(&run_id).await?;
    let job = match run.job_id.as_deref() {
        Some(id) => Some(repo.get_job(id).await?),
        None => None,
    };
    let bot = match run.kronbot_id.as_deref() {
        Some(id) => repo.get_kronbot(id).await.ok(),
        None => None,
    };
    let masks = secret_values(job.as_ref(), bot.as_ref());
    let log_path = Path::new(&run.log_path).to_path_buf();
    let log = |line: String| {
        let path = log_path.clone();
        let masks = masks.clone();
        async move { write_log(&path, &masks, &line).await }
    };

    // A boxed job: the box first (spec §4.4), then the ask-first matcher.
    let boxed = match job.as_ref().filter(|j| j.boxed) {
        Some(job) => check_box(&call, &job_box(&dirs, job)?),
        None => BoxVerdict::Inside,
    };
    let (rule_key, raw_summary, rule) = match boxed {
        BoxVerdict::OffLimits { path } => {
            let path = log_writer::mask_text(&path, &masks);
            log(format!("ask first: refused, off limits to bots: {path}")).await;
            return Ok(Some(REFUSED_OFF_LIMITS.into()));
        }
        BoxVerdict::AskOutsideFolders { path } => {
            let key = RuleKey::OutsideFolders;
            let name = rule_name(&key, None);
            (key, path_summary(&path), name)
        }
        BoxVerdict::AskProtectedName { path } => {
            let key = RuleKey::ProtectedName;
            let name = rule_name(&key, None);
            (key, path_summary(&path), name)
        }
        BoxVerdict::AskOutsideBox { command } => {
            // Fail closed: the owner approves exactly what runs unboxed, so
            // a command the card can't show whole is refused, not cut.
            let shown = log_writer::mask_text(&command, &masks);
            let total = shown.chars().count();
            if total > BOX_SUMMARY_MAX_CHARS {
                log(format!(
                    "ask first: refused, command to run outside its box too long to show ({total} characters)"
                ))
                .await;
                return Ok(Some(REFUSED_COMMAND_TOO_LONG.into()));
            }
            let key = RuleKey::OutsideBox;
            let name = rule_name(&key, None);
            (key, command, name)
        }
        BoxVerdict::Inside => {
            let stored = repo.ask_rules_list().await?;
            let Some(found) = check(&call, &to_rules(&stored)) else {
                return Ok(None);
            };
            let pattern = stored
                .iter()
                .find(|r| r.key == found.rule.as_str())
                .and_then(|r| r.pattern.clone());
            let name = rule_name(&found.rule, pattern.as_deref());
            (found.rule, found.summary, name)
        }
    };
    let summary = log_writer::mask_text(&raw_summary, &masks);
    let hash = input_hash(&call);

    let now = now_ms();
    let job_end = job
        .as_ref()
        .map(|j| run.started_at + j.timeout_sec.saturating_mul(1000));
    let mut deadline = now + (ASK_JOB_WAIT_S as i64) * 1000;
    if let Some(end) = job_end {
        deadline = deadline.min(end - JOB_END_MARGIN_MS);
    }
    let preallowed = repo.take_preallowed(&run_id, &hash).await?;
    let too_little = !preallowed && job_end.is_some_and(|end| end - now < TOO_LITTLE_LEFT_MS);
    let request = repo
        .ask_create(&NewAsk {
            run_id: run_id.clone(),
            kronbot_id: run.kronbot_id.clone(),
            chat_turn_id: run.chat_turn_id.clone(),
            tool: call.tool.clone(),
            input: summary.clone(),
            input_hash: hash,
            rule_key: rule_key.as_str(),
            cwd: call.cwd.as_ref().map(|c| c.to_string_lossy().into_owned()),
            deadline_at: Some(if too_little { now } else { deadline }),
        })
        .await?;
    log(format!("ask first: {summary}  (rule: {rule})")).await;

    if preallowed {
        repo.ask_decide(&request.id, AskDecision::Allowed, "preallowed")
            .await?;
        log("ask first: allowed once (run again, allow this once)".into()).await;
        return Ok(None);
    }
    if too_little {
        repo.ask_decide(&request.id, AskDecision::TimedOut, "timeout")
            .await?;
        log("ask first: timed out (too little time left to ask)".into()).await;
        return Ok(Some(REFUSED_TOO_LITTLE_TIME.into()));
    }

    let waited_from = Instant::now();
    loop {
        let row = repo
            .ask_get(&request.id)
            .await?
            .ok_or_else(|| anyhow!("ask request {} vanished", request.id))?;
        let by = row.decided_by.clone().unwrap_or_default();
        match row.state {
            AskState::Pending => {}
            AskState::Allowed => {
                log(format!("ask first: allowed by {by}")).await;
                return Ok(None);
            }
            AskState::Denied => {
                log(format!("ask first: denied by {by}")).await;
                return Ok(Some(REFUSED_BY_OWNER.into()));
            }
            AskState::TimedOut => {
                return Ok(Some(refused_no_answer(minutes(deadline - now))));
            }
            // The runner logs the cancel; the run is ending anyway.
            AskState::Cancelled => return Ok(Some(REFUSED_COULD_NOT_CHECK.into())),
        }
        let hook_out = Instant::now() >= hook_limit;
        if now_ms() >= deadline || hook_out {
            match repo
                .ask_decide(&request.id, AskDecision::TimedOut, "timeout")
                .await?
            {
                DecideOutcome::Decided(_) => {
                    log("ask first: timed out, refused".into()).await;
                    let waited = if hook_out {
                        waited_from.elapsed().as_millis() as i64
                    } else {
                        deadline - now
                    };
                    return Ok(Some(refused_no_answer(minutes(waited))));
                }
                // Answered in the meantime: read the answer.
                DecideOutcome::AlreadyDecided(_) => continue,
                DecideOutcome::NotFound => {
                    return Err(anyhow!("ask request {} vanished", request.id))
                }
            }
        }
        let left = hook_limit.saturating_duration_since(Instant::now());
        tokio::time::sleep(POLL.min(left).max(Duration::from_millis(10))).await;
    }
}

/// Whole minutes, rounded, at least one.
fn minutes(ms: i64) -> i64 {
    ((ms + 30_000) / 60_000).max(1)
}

/// The run's injected secret values, as they reach the CLI's environment
/// (and so this hook's): the job's keys plus the bot's.
fn secret_values(
    job: Option<&kronloop_core::job::Job>,
    bot: Option<&kronloop_core::kronbot::Kronbot>,
) -> Vec<String> {
    let mut keys: Vec<&String> = Vec::new();
    for key in job
        .map(|j| j.secret_keys.iter())
        .into_iter()
        .flatten()
        .chain(
            bot.map(|b| b.default_secret_keys.iter())
                .into_iter()
                .flatten(),
        )
    {
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys.into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .filter(|value| !value.is_empty())
        .collect()
}

/// One line in the run log; a failed write never changes the answer.
pub async fn write_log(path: &Path, masks: &[String], line: &str) {
    match TimestampingWriter::open(path).await {
        Ok(writer) => {
            let mut writer = writer.with_masks(masks.iter().cloned());
            if let Err(error) = writer.write_line(line.as_bytes(), Stream::Kronloop).await {
                tracing::warn!("ask first: log write failed: {error}");
            }
        }
        Err(error) => tracing::warn!("ask first: log open failed: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn margin_is_a_quarter_capped_at_thirty_seconds() {
        assert_eq!(
            hook_margin(Duration::from_secs(1020)),
            Duration::from_secs(30)
        );
        assert_eq!(
            hook_margin(Duration::from_secs(2)),
            Duration::from_millis(500)
        );
    }

    #[test]
    fn deny_json_is_claudes_exact_shape() {
        assert_eq!(
            deny_json(REFUSED_BY_OWNER),
            r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"Refused by your owner."}}"#
        );
    }

    #[test]
    fn no_answer_reason_counts_minutes() {
        assert_eq!(
            refused_no_answer(minutes(900_000)),
            "Refused: no answer within 15 minutes."
        );
        assert_eq!(
            refused_no_answer(minutes(1_500)),
            "Refused: no answer within 1 minute."
        );
    }
}
