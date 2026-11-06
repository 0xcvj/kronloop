use super::{agent::agents_json, Kronbot};
use crate::job::Job;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    pub args: Vec<String>,
    pub secret_keys: Vec<String>,
    pub cwd: Option<String>,
}

/// Only a missing or soft-deleted Kronbot permits plain-job fallback.
pub fn is_kronbot_not_found(error: &crate::CoreError) -> bool {
    matches!(error, crate::CoreError::Db(sqlx::Error::RowNotFound))
}

pub fn memory_contract(memory_dir: &Path, char_limit: i64) -> String {
    format!("Your memory lives in `{}`. Read MEMORY.md and HISTORY.md first. If you learn something durable (a preference, a fact, a guideline, a mistake to avoid), update MEMORY.md and keep it under {} characters by merging or removing stale lines. Never store secrets. Don't edit HISTORY.md.", memory_dir.display(), char_limit)
}

pub fn build_claude_args(
    job: &Job,
    prompt: String,
    kronbot: Option<&Kronbot>,
    memory_dir: Option<&Path>,
) -> Invocation {
    let mut args = Vec::new();
    let mut secret_keys = job.secret_keys.clone();
    if let Some(bot) = kronbot {
        args.extend([
            "--agents".into(),
            agents_json(bot).to_string(),
            "--agent".into(),
            bot.slug.clone(),
        ]);
        if bot.memory_enabled {
            if let Some(dir) = memory_dir {
                args.extend([
                    "--add-dir".into(),
                    dir.to_string_lossy().into_owned(),
                    "--append-system-prompt".into(),
                    memory_contract(dir, bot.memory_char_limit),
                ]);
            }
        }
        secret_keys.clear();
        for key in job.secret_keys.iter().chain(&bot.default_secret_keys) {
            if !secret_keys.contains(key) {
                secret_keys.push(key.clone());
            }
        }
    } else {
        args.extend(["-p".into(), prompt.clone()]);
    }
    if let Some(model) = job
        .model
        .as_ref()
        .or_else(|| kronbot.and_then(|b| b.default_model.as_ref()))
    {
        args.extend(["--model".into(), model.clone()]);
    }
    if let Some(tools) = job
        .allowed_tools
        .as_ref()
        .or_else(|| kronbot.and_then(|b| b.default_tools.as_ref()))
    {
        args.extend(["--allowed-tools".into(), tools.join(",")]);
    }
    if job.dangerously_skip_permissions {
        args.push("--dangerously-skip-permissions".into());
    }
    if kronbot.is_some() {
        args.extend(["-p".into(), prompt]);
    }
    Invocation {
        args,
        secret_keys,
        cwd: job.cwd.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn job() -> Job {
        serde_json::from_value(serde_json::json!({
            "id":"j", "name":"job", "cron":"* * * * *", "prompt_path":"prompt",
            "enabled":true, "model":"sonnet", "cwd":"/job", "allowed_tools":["Read","Bash"],
            "mcp":null, "env":null, "timeout_sec":60, "dangerously_skip_permissions":true,
            "post_run_hook":null, "secret_keys":["A","A","B"], "run_once":false,
            "kronbot_id":null, "deleted_at":null, "created_at":0, "updated_at":0
        }))
        .unwrap()
    }
    fn bot() -> Kronbot {
        serde_json::from_value(serde_json::json!({
            "id":"b", "name":"Writer", "slug":"writer", "role":"Write", "instructions":"Be brief",
            "working_style":"", "avatar_color":"#CC3300", "default_model":"haiku",
            "default_tools":["Read"], "default_secret_keys":["B","C","C"], "default_cwd":"/bot",
            "memory_enabled":true, "memory_char_limit":4000, "deleted_at":null,"created_at":0,"updated_at":0
        })).unwrap()
    }
    #[test]
    fn plain_job_args_unchanged_golden() {
        let i = build_claude_args(&job(), "hello\nworld".into(), None, None);
        assert_eq!(
            i.args,
            [
                "-p",
                "hello\nworld",
                "--model",
                "sonnet",
                "--allowed-tools",
                "Read,Bash",
                "--dangerously-skip-permissions"
            ]
        );
        assert_eq!(i.secret_keys, job().secret_keys);
        assert_eq!(i.cwd, job().cwd);
    }
    #[test]
    fn kronbot_inherits_model_and_tools_job_wins() {
        let b = bot();
        let mut j = job();
        for (model, tools) in [("sonnet", "Read,Bash"), ("haiku", "Read")] {
            let i = build_claude_args(&j, "task".into(), Some(&b), Some(Path::new("/memory")));
            assert_eq!(
                i.args,
                vec![
                    "--agents".to_string(),
                    super::super::agent::agents_json(&b).to_string(),
                    "--agent".into(),
                    "writer".into(),
                    "--add-dir".into(),
                    "/memory".into(),
                    "--append-system-prompt".into(),
                    memory_contract(Path::new("/memory"), 4000),
                    "--model".into(),
                    model.into(),
                    "--allowed-tools".into(),
                    tools.into(),
                    "--dangerously-skip-permissions".into(),
                    "-p".into(),
                    "task".into()
                ]
            );
            assert_eq!(i.cwd, Some("/job".into()));
            j.model = None;
            j.allowed_tools = None;
        }
    }
    #[test]
    fn secret_keys_union_dedup() {
        assert_eq!(
            build_claude_args(&job(), "".into(), Some(&bot()), None).secret_keys,
            ["A", "B", "C"]
        );
    }
    #[test]
    fn memory_disabled_omits_contract_and_add_dir() {
        let mut b = bot();
        b.memory_enabled = false;
        let i = build_claude_args(&job(), "".into(), Some(&b), Some(Path::new("/memory")));
        assert!(!i
            .args
            .iter()
            .any(|a| a == "--add-dir" || a == "--append-system-prompt"));
    }
    #[test]
    fn memory_contract_exact_text() {
        assert_eq!(memory_contract(Path::new("/memory dir"),500), "Your memory lives in `/memory dir`. Read MEMORY.md and HISTORY.md first. If you learn something durable (a preference, a fact, a guideline, a mistake to avoid), update MEMORY.md and keep it under 500 characters by merging or removing stale lines. Never store secrets. Don't edit HISTORY.md.");
    }
}
