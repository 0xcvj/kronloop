//! `kronloopctl ask …`: the owner's answers to "Full access, ask first"
//! requests, and the rules the hook checks. Allowing, denying, running again
//! and rule changes are refused inside a run (consistency, not a boundary:
//! the run marker is an env var the child controls).

use crate::cli::{AskCmd, AskRules};
use crate::exit::UsageError;
use crate::runtime::Runtime;
use kronloop_core::ask::matcher::RuleKey;
use kronloop_core::ask::store::{AskDecision, AskRequest, AskState, DecideOutcome, StoredRule};

/// Who decided, as stored in `ask_requests.decided_by`.
const BY: &str = "cli";

pub async fn run(rt: &Runtime, cmd: AskCmd, json: bool) -> anyhow::Result<()> {
    match cmd {
        AskCmd::List => list(rt, json).await,
        AskCmd::Allow { id } => decide(rt, &id, AskDecision::Allowed, json).await,
        AskCmd::Deny { id } => decide(rt, &id, AskDecision::Denied, json).await,
        AskCmd::Rules(args) => rules(rt, args, json).await,
        AskCmd::Again { id } => {
            if json {
                return Err(anyhow::Error::new(UsageError::new(
                    "`ask again` has no --json output",
                )));
            }
            again(rt, &id).await
        }
    }
}

fn refuse_in_run(what: &str) -> anyhow::Result<()> {
    crate::memory_ops::refuse_in_run(kronloop_core::env_mode::in_run(), what)?;
    Ok(())
}

fn time(ms: i64) -> String {
    super::memory_common::time(ms)
}

/// The rule's name for people: the built-in label, or the own pattern.
fn rule_label(key: &str, rules: &[StoredRule]) -> String {
    match RuleKey::parse(key) {
        Some(RuleKey::Custom(_)) => match rules
            .iter()
            .find(|r| r.key == key)
            .and_then(|r| r.pattern.as_deref())
        {
            Some(p) => format!("Own pattern: {p}"),
            None => "Own pattern (removed)".into(),
        },
        Some(k) => k.label().to_string(),
        None => key.to_string(),
    }
}

fn state_word(state: AskState) -> &'static str {
    match state {
        AskState::Pending => "waiting",
        AskState::Allowed => "allowed",
        AskState::Denied => "denied",
        AskState::TimedOut => "timed out",
        AskState::Cancelled => "cancelled",
    }
}

async fn list(rt: &Runtime, json: bool) -> anyhow::Result<()> {
    let pending = rt.repo.ask_list_pending().await?;
    if json {
        println!("{}", serde_json::to_string(&pending)?);
        return Ok(());
    }
    if pending.is_empty() {
        println!("No requests waiting.");
        return Ok(());
    }
    let rules = rt.repo.ask_rules_list().await?;
    for r in &pending {
        let until = r
            .deadline_at
            .map(|d| format!("  until {}", time(d)))
            .unwrap_or_default();
        println!(
            "{}  {}  {}{}\n    {}: {}",
            r.id,
            time(r.created_at),
            rule_label(&r.rule_key, &rules),
            until,
            r.tool,
            r.input
        );
    }
    Ok(())
}

async fn decide(rt: &Runtime, id: &str, decision: AskDecision, json: bool) -> anyhow::Result<()> {
    let what = match decision {
        AskDecision::Allowed => "allowing a request",
        _ => "denying a request",
    };
    refuse_in_run(what)?;
    let (outcome, request) = match rt.repo.ask_decide(id, decision, BY).await? {
        DecideOutcome::Decided(r) => ("decided", r),
        DecideOutcome::AlreadyDecided(r) => ("already_decided", r),
        DecideOutcome::NotFound => anyhow::bail!("no request `{id}`"),
    };
    if json {
        let v = serde_json::json!({ "outcome": outcome, "request": request });
        println!("{}", serde_json::to_string(&v)?);
    } else if outcome == "decided" {
        let verb = match decision {
            AskDecision::Allowed => "Allowed once",
            _ => "Denied",
        };
        println!("{verb}: {}: {}", request.tool, request.input);
    } else {
        println!("{}", already_answered(&request));
    }
    Ok(())
}

fn already_answered(r: &AskRequest) -> String {
    let by = r.decided_by.as_deref().unwrap_or("?");
    match r.decided_at {
        Some(at) => format!(
            "Already answered: {} by {by} at {}.",
            state_word(r.state),
            time(at)
        ),
        None => format!("Already answered: {} by {by}.", state_word(r.state)),
    }
}

async fn rules(rt: &Runtime, args: AskRules, json: bool) -> anyhow::Result<()> {
    let changes = args.enable.is_some()
        || args.disable.is_some()
        || args.add_pattern.is_some()
        || args.remove.is_some();
    if changes {
        refuse_in_run("changing ask-first rules")?;
    }
    if let Some(key) = &args.enable {
        rt.repo.ask_rule_set_enabled(key, true).await?;
    }
    if let Some(key) = &args.disable {
        rt.repo.ask_rule_set_enabled(key, false).await?;
    }
    if let Some(pattern) = &args.add_pattern {
        let added = rt.repo.ask_rule_add_pattern(pattern).await?;
        if !json {
            println!(
                "Added {} ({})",
                added.key,
                added.pattern.as_deref().unwrap_or("")
            );
        }
    }
    if let Some(key) = &args.remove {
        rt.repo.ask_rule_remove(key).await?;
    }
    let all = rt.repo.ask_rules_list().await?;
    if json {
        println!("{}", serde_json::to_string(&all)?);
        return Ok(());
    }
    let width = all.iter().map(|r| r.key.len()).max().unwrap_or(0);
    for r in &all {
        println!(
            "{:<3}  {:<width$}  {}",
            if r.enabled { "on" } else { "off" },
            r.key,
            rule_label(&r.key, &all),
        );
    }
    Ok(())
}

async fn again(rt: &Runtime, id: &str) -> anyhow::Result<()> {
    refuse_in_run("running a job again")?;
    let request = rt
        .repo
        .ask_get(id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("no request `{id}`"))?;
    if !matches!(request.state, AskState::Denied | AskState::TimedOut) {
        return Err(UsageError::new(format!(
            "run again only works for a request that was refused or timed out; this one is {}",
            state_word(request.state)
        ))
        .into());
    }
    let run = rt.repo.get_run(&request.run_id).await?;
    let job_id = run
        .job_id
        .ok_or_else(|| anyhow::anyhow!("request `{id}` did not come from a job run"))?;
    let job = rt.repo.get_job(&job_id).await?;
    super::job_run_now::run_job(rt, &job, &["--preallow", &request.id])
}
