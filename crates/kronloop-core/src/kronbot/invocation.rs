use super::{agent::agents_json, Kronbot};
use crate::job::Job;
use crate::runtime::{LocalProvider, RuntimeKind, RuntimeSpec};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    pub program: &'static str,
    pub runtime: RuntimeKind,
    pub ignored_tools: bool,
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

/// Job overrides the bot; absent runtime settings retain Claude behavior.
pub fn effective_runtime(job: &Job, kronbot: Option<&Kronbot>) -> RuntimeSpec {
    job.runtime
        .clone()
        .or_else(|| kronbot.and_then(|b| b.default_runtime.clone()))
        .unwrap_or(RuntimeSpec {
            kind: RuntimeKind::Claude,
            codex_profile: None,
            local_provider: None,
        })
}

pub fn compose_prompt(bot: &Kronbot, contract: Option<&str>, task: &str) -> String {
    let role = if bot.role.is_empty() {
        String::new()
    } else {
        format!(", {}", bot.role)
    };
    let mut prompt = format!("# You are {}{role}\n{}", bot.name, bot.instructions);
    if !bot.working_style.is_empty() {
        prompt.push_str(&format!("\n\n## Working style\n{}", bot.working_style));
    }
    if let Some(contract) = contract {
        prompt.push_str("\n\n");
        prompt.push_str(contract);
    }
    prompt.push_str("\n\n---\n\n# Task\n");
    prompt.push_str(task);
    prompt
}

pub fn build_invocation(
    job: &Job,
    prompt: String,
    kronbot: Option<&Kronbot>,
    memory_dir: Option<&Path>,
) -> Invocation {
    let spec = effective_runtime(job, kronbot);
    let bot_model = kronbot
        .filter(|b| effective_runtime_for_bot(b) == spec.kind)
        .and_then(|b| b.default_model.as_ref());
    let model = job.model.as_ref().or(bot_model);
    let tools = job
        .allowed_tools
        .as_ref()
        .or_else(|| kronbot.and_then(|b| b.default_tools.as_ref()));
    let ignored_tools = tools.is_some() && spec.kind != RuntimeKind::Claude;
    let mut args = Vec::new();
    let mut secret_keys = job.secret_keys.clone();
    if let Some(bot) = kronbot {
        secret_keys.clear();
        for key in job.secret_keys.iter().chain(&bot.default_secret_keys) {
            if !secret_keys.contains(key) {
                secret_keys.push(key.clone());
            }
        }
    }
    if spec.kind != RuntimeKind::Claude {
        if spec.kind == RuntimeKind::Codex {
            args.extend(["exec".into(), "--skip-git-repo-check".into()]);
        }
        if let Some(model) = model {
            args.extend(["-m".into(), model.clone()]);
        }
        if spec.kind == RuntimeKind::Codex {
            if let Some(profile) = &spec.codex_profile {
                args.extend(["--profile".into(), profile.clone()]);
            }
            if let Some(provider) = spec.local_provider {
                args.extend([
                    "--oss".into(),
                    "--local-provider".into(),
                    match provider {
                        LocalProvider::Ollama => "ollama",
                        LocalProvider::Lmstudio => "lmstudio",
                    }
                    .into(),
                ]);
            }
            // Fail closed: a Claude tool allowlist can't be enforced here, so a job that
            // has one runs read-only rather than with Codex's normal write access.
            // Skip-permissions stays the user's explicit choice for full access.
            if job.dangerously_skip_permissions {
                args.push("--dangerously-bypass-approvals-and-sandbox".into());
            } else if ignored_tools {
                args.extend(["-s".into(), "read-only".into()]);
            } else {
                args.extend(["-s".into(), "workspace-write".into()]);
            }
        } else if job.dangerously_skip_permissions {
            args.push("--yolo".into());
        } else if ignored_tools {
            // Gemini's plan mode is read-only (same fail-closed rule as Codex).
            args.extend(["--approval-mode".into(), "plan".into()]);
        } else {
            args.extend(["--approval-mode".into(), "auto_edit".into()]);
        }
        let memory = kronbot
            .filter(|b| b.memory_enabled)
            .and_then(|b| memory_dir.map(|dir| (b, dir)));
        let contract = memory.map(|(b, dir)| memory_contract(dir, b.memory_char_limit));
        if let Some((_, dir)) = memory {
            args.extend([
                if spec.kind == RuntimeKind::Codex {
                    "--add-dir"
                } else {
                    "--include-directories"
                }
                .into(),
                dir.to_string_lossy().into_owned(),
            ]);
        }
        let prompt = kronbot
            .map(|b| compose_prompt(b, contract.as_deref(), &prompt))
            .unwrap_or(prompt);
        if spec.kind == RuntimeKind::Codex {
            args.extend(["--".into(), prompt]);
        } else {
            args.push(format!("--prompt={prompt}"));
        }
        return Invocation {
            program: spec.kind.binary(),
            runtime: spec.kind,
            ignored_tools,
            args,
            secret_keys,
            cwd: job.cwd.clone(),
        };
    }
    if let Some(bot) = kronbot {
        args.extend([
            "--agents".into(),
            {
                let mut agent_bot = bot.clone();
                if effective_runtime_for_bot(bot) != spec.kind {
                    agent_bot.default_model = None;
                }
                agents_json(&agent_bot).to_string()
            },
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
    } else {
        args.extend(["-p".into(), prompt.clone()]);
    }
    if let Some(model) = model {
        args.extend(["--model".into(), model.clone()]);
    }
    if let Some(tools) = tools {
        args.extend(["--allowed-tools".into(), tools.join(",")]);
    }
    if job.dangerously_skip_permissions {
        args.push("--dangerously-skip-permissions".into());
    }
    if kronbot.is_some() {
        args.extend(["-p".into(), prompt]);
    }
    Invocation {
        program: "claude",
        runtime: spec.kind,
        ignored_tools,
        args,
        secret_keys,
        cwd: job.cwd.clone(),
    }
}

fn effective_runtime_for_bot(bot: &Kronbot) -> RuntimeKind {
    bot.default_runtime
        .as_ref()
        .map(|s| s.kind)
        .unwrap_or(RuntimeKind::Claude)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn job() -> Job {
        serde_json::from_value(serde_json::json!({
            "kind":"user", "memory_access":"write", "env_mode":"inherit",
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
            "memory_layout":1, "quarantined_at":null, "quarantine_reason":null, "identity_hash":null,
            "memory_enabled":true, "memory_char_limit":4000, "deleted_at":null,"created_at":0,"updated_at":0
        })).unwrap()
    }
    #[test]
    fn plain_job_args_unchanged_golden() {
        let i = build_invocation(&job(), "hello\nworld".into(), None, None);
        assert_eq!(i.program, "claude");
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
            let i = build_invocation(&j, "task".into(), Some(&b), Some(Path::new("/memory")));
            assert_eq!(i.program, "claude");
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
            build_invocation(&job(), "".into(), Some(&bot()), None).secret_keys,
            ["A", "B", "C"]
        );
    }
    #[test]
    fn memory_disabled_omits_contract_and_add_dir() {
        let mut b = bot();
        b.memory_enabled = false;
        let i = build_invocation(&job(), "".into(), Some(&b), Some(Path::new("/memory")));
        assert!(!i
            .args
            .iter()
            .any(|a| a == "--add-dir" || a == "--append-system-prompt"));
    }
    #[test]
    fn memory_contract_exact_text() {
        assert_eq!(memory_contract(Path::new("/memory dir"),500), "Your memory lives in `/memory dir`. Read MEMORY.md and HISTORY.md first. If you learn something durable (a preference, a fact, a guideline, a mistake to avoid), update MEMORY.md and keep it under 500 characters by merging or removing stale lines. Never store secrets. Don't edit HISTORY.md.");
    }
    fn runtime(kind: crate::runtime::RuntimeKind) -> crate::runtime::RuntimeSpec {
        crate::runtime::RuntimeSpec {
            kind,
            codex_profile: None,
            local_provider: None,
        }
    }
    fn runtime_job(kind: crate::runtime::RuntimeKind) -> Job {
        let mut j = job();
        j.runtime = Some(runtime(kind));
        j.model = None;
        j.allowed_tools = None; // plain: no Claude tool allowlist (that case fails closed, tested below)
        j.dangerously_skip_permissions = false;
        j
    }
    use crate::runtime::{LocalProvider, RuntimeKind};
    #[test]
    fn codex_plain_golden() {
        let mut j = runtime_job(RuntimeKind::Codex);
        j.model = Some("gpt-6.1-sol".into());
        let i = build_invocation(&j, "<prompt>".into(), None, None);
        assert_eq!(i.program, "codex");
        assert_eq!(i.runtime, RuntimeKind::Codex);
        assert_eq!(
            i.args,
            [
                "exec",
                "--skip-git-repo-check",
                "-m",
                "gpt-6.1-sol",
                "-s",
                "workspace-write",
                "--",
                "<prompt>"
            ]
        );
    }
    #[test]
    fn codex_local_ollama_golden() {
        let mut j = runtime_job(RuntimeKind::Codex);
        j.model = Some("qwen3:4b".into());
        j.runtime.as_mut().unwrap().local_provider = Some(LocalProvider::Ollama);
        assert_eq!(
            build_invocation(&j, "task".into(), None, None).args,
            [
                "exec",
                "--skip-git-repo-check",
                "-m",
                "qwen3:4b",
                "--oss",
                "--local-provider",
                "ollama",
                "-s",
                "workspace-write",
                "--",
                "task"
            ]
        );
        j.runtime.as_mut().unwrap().local_provider = Some(LocalProvider::Lmstudio);
        assert!(build_invocation(&j, "task".into(), None, None)
            .args
            .windows(2)
            .any(|a| a == ["--local-provider", "lmstudio"]));
    }
    #[test]
    fn codex_profile_golden() {
        let mut j = runtime_job(RuntimeKind::Codex);
        j.runtime.as_mut().unwrap().codex_profile = Some("open-router_1".into());
        assert_eq!(
            build_invocation(&j, "task".into(), None, None).args,
            [
                "exec",
                "--skip-git-repo-check",
                "--profile",
                "open-router_1",
                "-s",
                "workspace-write",
                "--",
                "task"
            ]
        );
    }
    #[test]
    fn codex_skip_permissions_uses_bypass_flag() {
        let mut j = runtime_job(RuntimeKind::Codex);
        j.dangerously_skip_permissions = true;
        assert_eq!(
            build_invocation(&j, "task".into(), None, None).args,
            [
                "exec",
                "--skip-git-repo-check",
                "--dangerously-bypass-approvals-and-sandbox",
                "--",
                "task"
            ]
        );
    }
    #[test]
    fn codex_normal_permissions() {
        assert_eq!(
            build_invocation(&runtime_job(RuntimeKind::Codex), "task".into(), None, None).args,
            [
                "exec",
                "--skip-git-repo-check",
                "-s",
                "workspace-write",
                "--",
                "task"
            ]
        );
    }
    #[test]
    fn gemini_plain_golden() {
        let mut j = runtime_job(RuntimeKind::Gemini);
        j.model = Some("gemini-2.5-pro".into());
        let i = build_invocation(&j, "<prompt>".into(), None, None);
        assert_eq!(i.program, "gemini");
        assert_eq!(i.runtime, RuntimeKind::Gemini);
        assert_eq!(
            i.args,
            [
                "-m",
                "gemini-2.5-pro",
                "--approval-mode",
                "auto_edit",
                "--prompt=<prompt>"
            ]
        );
    }
    #[test]
    fn gemini_skip_permissions_uses_yolo() {
        let mut j = runtime_job(RuntimeKind::Gemini);
        j.dangerously_skip_permissions = true;
        assert_eq!(
            build_invocation(&j, "task".into(), None, None).args,
            ["--yolo", "--prompt=task"]
        );
    }
    #[test]
    fn gemini_normal_permissions() {
        assert_eq!(
            build_invocation(&runtime_job(RuntimeKind::Gemini), "task".into(), None, None).args,
            ["--approval-mode", "auto_edit", "--prompt=task"]
        );
    }
    #[test]
    fn codex_kronbot_composes_prompt_and_add_dir() {
        let mut b = bot();
        b.working_style = "Concise.".into();
        b.default_tools = None; // a Codex bot has no Claude tool allowlist
        let j = runtime_job(RuntimeKind::Codex);
        let contract = memory_contract(Path::new("/memory dir"), 4000);
        let expected = format!("# You are Writer, Write\nBe brief\n\n## Working style\nConcise.\n\n{contract}\n\n---\n\n# Task\nDo this");
        let i = build_invocation(
            &j,
            "Do this".into(),
            Some(&b),
            Some(Path::new("/memory dir")),
        );
        assert_eq!(
            i.args,
            vec![
                "exec".to_owned(),
                "--skip-git-repo-check".into(),
                "-s".into(),
                "workspace-write".into(),
                "--add-dir".into(),
                "/memory dir".into(),
                "--".into(),
                expected
            ]
        );
        assert_eq!(i.secret_keys, ["A", "B", "C"]);
        assert_eq!(i.cwd, Some("/job".into()));
    }
    #[test]
    fn gemini_kronbot_uses_include_directories() {
        let mut b = bot();
        b.default_tools = None;
        let i = build_invocation(
            &runtime_job(RuntimeKind::Gemini),
            "task".into(),
            Some(&b),
            Some(Path::new("/memory")),
        );
        assert_eq!(
            i.args,
            vec![
                "--approval-mode".to_owned(),
                "auto_edit".into(),
                "--include-directories".into(),
                "/memory".into(),
                format!(
                    "--prompt=# You are Writer, Write\nBe brief\n\n{}\n\n---\n\n# Task\ntask",
                    memory_contract(Path::new("/memory"), 4000)
                )
            ]
        );
    }
    #[test]
    fn bot_model_not_leaked_across_runtimes() {
        let mut b = bot();
        b.default_model = Some("opus".into());
        for kind in [RuntimeKind::Codex, RuntimeKind::Gemini] {
            let i = build_invocation(&runtime_job(kind), "task".into(), Some(&b), None);
            assert!(!i.args.iter().any(|a| a == "opus" || a == "-m"));
        }
        b.default_runtime = Some(runtime(RuntimeKind::Codex));
        b.default_model = Some("gpt-6.1-sol".into());
        let mut j = runtime_job(RuntimeKind::Claude);
        let i = build_invocation(&j, "task".into(), Some(&b), None);
        assert!(!i.args.iter().any(|a| a.contains("gpt-6.1-sol")));
        j.runtime = Some(runtime(RuntimeKind::Codex));
        assert!(build_invocation(&j, "task".into(), Some(&b), None)
            .args
            .iter()
            .any(|a| a == "gpt-6.1-sol"));
    }
    #[test]
    fn bot_runtime_inherited_job_runtime_wins() {
        let mut j = job();
        let mut b = bot();
        assert_eq!(effective_runtime(&j, None).kind, RuntimeKind::Claude);
        b.default_runtime = Some(runtime(RuntimeKind::Codex));
        assert_eq!(effective_runtime(&j, Some(&b)).kind, RuntimeKind::Codex);
        j.runtime = Some(runtime(RuntimeKind::Gemini));
        assert_eq!(effective_runtime(&j, Some(&b)).kind, RuntimeKind::Gemini);
        j.runtime = Some(runtime(RuntimeKind::Claude));
        assert_eq!(effective_runtime(&j, Some(&b)).kind, RuntimeKind::Claude);
    }
    #[test]
    fn ignored_tools_flag_set_for_codex() {
        for kind in [RuntimeKind::Codex, RuntimeKind::Gemini] {
            let mut j = runtime_job(kind);
            j.allowed_tools = Some(vec!["Read".into(), "Bash".into()]);
            assert!(build_invocation(&j, "".into(), None, None).ignored_tools);
            j.allowed_tools = None;
            assert!(!build_invocation(&j, "".into(), None, None).ignored_tools);
            assert!(build_invocation(&j, "".into(), Some(&bot()), None).ignored_tools);
        }
        assert!(!build_invocation(&job(), "".into(), None, None).ignored_tools);
    }
    #[test]
    fn prompt_starting_with_dash_stays_a_prompt() {
        let i = build_invocation(
            &runtime_job(RuntimeKind::Codex),
            "- item one".into(),
            None,
            None,
        );
        assert_eq!(&i.args[i.args.len() - 2..], ["--", "- item one"]);
        let i = build_invocation(
            &runtime_job(RuntimeKind::Gemini),
            "- item one".into(),
            None,
            None,
        );
        assert_eq!(i.args.last().unwrap(), "--prompt=- item one");
    }
    #[test]
    fn compose_prompt_optional_sections() {
        let mut b = bot();
        b.role.clear();
        assert_eq!(
            compose_prompt(&b, None, "task"),
            "# You are Writer\nBe brief\n\n---\n\n# Task\ntask"
        );
        b.memory_enabled = false;
        for kind in [RuntimeKind::Codex, RuntimeKind::Gemini] {
            let i = build_invocation(
                &runtime_job(kind),
                "task".into(),
                Some(&b),
                Some(Path::new("/memory")),
            );
            assert!(!i.args.iter().any(|a| a.contains("/memory")));
        }
    }

    #[test]
    fn tool_allowlist_on_other_runtime_fails_closed_to_read_only() {
        let mut j = runtime_job(RuntimeKind::Codex);
        j.allowed_tools = Some(vec!["Read".into()]);
        j.dangerously_skip_permissions = false;
        let a = build_invocation(&j, "t".into(), None, None).args;
        assert!(a.windows(2).any(|w| w == ["-s", "read-only"]), "{a:?}");
        assert!(!a.iter().any(|x| x == "workspace-write"));
        let mut g = runtime_job(RuntimeKind::Gemini);
        g.allowed_tools = Some(vec!["Read".into()]);
        g.dangerously_skip_permissions = false;
        let a = build_invocation(&g, "t".into(), None, None).args;
        assert!(
            a.windows(2).any(|w| w == ["--approval-mode", "plan"]),
            "{a:?}"
        );
        // Explicit skip-permissions still wins.
        j.dangerously_skip_permissions = true;
        let a = build_invocation(&j, "t".into(), None, None).args;
        assert!(a
            .iter()
            .any(|x| x == "--dangerously-bypass-approvals-and-sandbox"));
    }
}
