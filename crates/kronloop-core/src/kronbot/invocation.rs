use super::{agent::agents_json, Kronbot};
use crate::job::Job;
#[cfg(feature = "codex")]
use crate::runtime::LocalProvider;
use crate::runtime::{same_runtime, RuntimeKind, RuntimeSpec};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    pub program: &'static str,
    /// `spec.kind`.
    pub runtime: RuntimeKind,
    /// The effective runtime of this run (job over bot over Claude). The
    /// runner checks it with [`crate::runtime::runtime_support`] before
    /// starting anything, and hands it to [`crate::env_mode::child_env`].
    pub spec: RuntimeSpec,
    /// The effective model passed to the CLI (`--model` / `-m`), if any.
    pub model: Option<String>,
    pub ignored_tools: bool,
    pub args: Vec<String>,
    pub secret_keys: Vec<String>,
    pub cwd: Option<String>,
    /// Layout 2: text written to the CLI's stdin (Codex: the whole prompt).
    /// `None`: stdin as before.
    pub stdin: Option<String>,
    /// The runtime itself cannot write memory this run (Codex
    /// `-s read-only`). Layout 2 and upkeep only.
    pub memory_read_only: bool,
    /// `--strict-mcp-config` and `--setting-sources ""` were added (Claude,
    /// layout 2, a run that qualifies for `clean`).
    pub pinned_settings: bool,
    /// "Full access, ask first": the CLI runs with `bypassPermissions` and
    /// Kronloop's `PreToolUse` hook ([`ask_first_args`]) instead of a tool
    /// list or a skip flag.
    pub ask_first: bool,
}

/// Where the runner's hook mode lives and how long Claude waits for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskHook {
    pub runner_path: PathBuf,
    /// The hook `timeout` in seconds (the wait plus a margin).
    pub timeout_s: u64,
    /// The `sandbox` object of a boxed job
    /// ([`crate::ask::boxing::sandbox_settings`]); used only when the job
    /// is `boxed`.
    pub sandbox: Option<serde_json::Value>,
}

/// One shell word: always single-quoted, a `'` written as `'\''`.
fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// The Claude arguments of "Full access, ask first": full access, plus a
/// `PreToolUse` hook on every tool that runs `<runner> --ask-first`.
/// Only user settings load (`--setting-sources user`): a project or local
/// settings file in the bot's folder could otherwise switch hooks off.
/// The `--settings` JSON still applies and says `disableAllHooks: false`.
/// A boxed job's `sandbox` object goes in that JSON too; without one the
/// arguments are exactly those of an unboxed job.
pub fn ask_first_args(
    runner_path: &Path,
    hook_timeout_s: u64,
    sandbox: Option<&serde_json::Value>,
) -> Vec<String> {
    let command = format!(
        "{} --ask-first",
        shell_quote(&runner_path.to_string_lossy())
    );
    let mut settings = serde_json::json!({
        "disableAllHooks": false,
        "hooks": {
            "PreToolUse": [{
                "matcher": "*",
                "hooks": [{
                    "type": "command",
                    "command": command,
                    "timeout": hook_timeout_s,
                }],
            }],
        },
    });
    if let Some(sandbox) = sandbox {
        settings["sandbox"] = sandbox.clone();
    }
    vec![
        "--permission-mode".into(),
        "bypassPermissions".into(),
        "--setting-sources".into(),
        "user".into(),
        "--settings".into(),
        settings.to_string(),
    ]
}

/// Put `env` into the run's one `--settings` JSON (spec §4.9): when `args`
/// already hold `--settings <json object>` (ask first, Boxed), its `"env"`
/// object gets the keys added or overwritten; otherwise `--settings
/// {"env": …}` is appended. Exactly one `--settings` afterwards.
pub fn merge_settings_env(args: &mut Vec<String>, env: serde_json::Map<String, serde_json::Value>) {
    // The flag is followed by a JSON object; a prompt that happens to read
    // `--settings` is followed by something else and is skipped.
    let found = args.windows(2).position(|w| {
        w[0] == "--settings"
            && serde_json::from_str::<serde_json::Value>(&w[1]).is_ok_and(|v| v.is_object())
    });
    match found {
        Some(i) => {
            let mut settings: serde_json::Value =
                serde_json::from_str(&args[i + 1]).expect("checked above");
            let object = settings.as_object_mut().expect("checked above");
            let merged = object
                .entry("env")
                .or_insert_with(|| serde_json::Value::Object(Default::default()));
            if !merged.is_object() {
                *merged = serde_json::Value::Object(Default::default());
            }
            let merged = merged.as_object_mut().expect("set above");
            for (key, value) in env {
                merged.insert(key, value);
            }
            args[i + 1] = settings.to_string();
        }
        None => {
            args.push("--settings".into());
            args.push(serde_json::json!({ "env": env }).to_string());
        }
    }
}

/// A local spec gets the Ollama env block in its `--settings` (flag
/// settings beat the user's settings files); a subscription run is left as is.
fn add_local_settings_env(args: &mut Vec<String>, spec: &RuntimeSpec, model: Option<&str>) {
    if spec.is_local() {
        merge_settings_env(args, crate::ollama::settings_env(model.unwrap_or("")));
    }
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
    effective_runtime_of(job.runtime.as_ref(), kronbot)
}

/// [`effective_runtime`] from a job's runtime setting alone (used before the
/// job row exists).
pub fn effective_runtime_of(
    runtime: Option<&RuntimeSpec>,
    kronbot: Option<&Kronbot>,
) -> RuntimeSpec {
    runtime
        .cloned()
        .or_else(|| kronbot.and_then(|b| b.default_runtime.clone()))
        .unwrap_or_else(RuntimeSpec::claude)
}

pub fn compose_prompt(bot: &Kronbot, contract: Option<&str>, task: &str) -> String {
    let mut prompt = compose_identity(bot, contract);
    prompt.push_str("\n\n---\n\n# Task\n");
    prompt.push_str(task);
    prompt
}

/// [`compose_prompt`] without the task part: identity, then `contract`.
pub fn compose_identity(bot: &Kronbot, contract: Option<&str>) -> String {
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
    prompt
}

pub fn build_invocation(
    job: &Job,
    prompt: String,
    kronbot: Option<&Kronbot>,
    memory_dir: Option<&Path>,
) -> Invocation {
    build_invocation_with_hook(job, prompt, kronbot, memory_dir, None)
}

/// [`build_invocation`] for a run that can hand Claude the ask-first hook:
/// a Claude job with `ask_first` gets [`ask_first_args`] instead of its tool
/// list and skip flag. Without `hook` (or on another runtime) nothing changes.
pub fn build_invocation_with_hook(
    job: &Job,
    prompt: String,
    kronbot: Option<&Kronbot>,
    memory_dir: Option<&Path>,
    hook: Option<&AskHook>,
) -> Invocation {
    let spec = effective_runtime(job, kronbot);
    let bot_model = kronbot
        .filter(|b| same_runtime(&effective_runtime_for_bot(b), &spec))
        .and_then(|b| b.default_model.as_ref());
    let model = job.model.as_ref().or(bot_model);
    let tools = job
        .allowed_tools
        .as_ref()
        .or_else(|| kronbot.and_then(|b| b.default_tools.as_ref()));
    let ignored_tools = is_codex(&spec) && tools.is_some();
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
    #[cfg(feature = "codex")]
    if spec.kind == RuntimeKind::Codex {
        args.extend(["exec".into(), "--skip-git-repo-check".into()]);
        if let Some(model) = model {
            args.extend(["-m".into(), model.clone()]);
        }
        codex_runtime_args(&mut args, &spec);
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
        let memory = kronbot
            .filter(|b| b.memory_enabled)
            .and_then(|b| memory_dir.map(|dir| (b, dir)));
        let contract = memory.map(|(b, dir)| memory_contract(dir, b.memory_char_limit));
        if let Some((_, dir)) = memory {
            args.extend(["--add-dir".into(), dir.to_string_lossy().into_owned()]);
        }
        let prompt = kronbot
            .map(|b| compose_prompt(b, contract.as_deref(), &prompt))
            .unwrap_or(prompt);
        args.extend(["--".into(), prompt]);
        return Invocation {
            program: spec.kind.binary(),
            runtime: spec.kind,
            model: model.cloned(),
            spec,
            ignored_tools,
            args,
            secret_keys,
            cwd: job.cwd.clone(),
            stdin: None,
            memory_read_only: false,
            pinned_settings: false,
            ask_first: false,
        };
    }
    // Claude Code (subscription or local). Without the `codex` feature a
    // Codex or retired spec builds this shape too, but the runner refuses
    // it before anything starts.
    if let Some(bot) = kronbot {
        args.extend([
            "--agents".into(),
            {
                let mut agent_bot = bot.clone();
                if !same_runtime(&effective_runtime_for_bot(bot), &spec) {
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
    let ask = hook.filter(|_| job.ask_first);
    if let Some(hook) = ask {
        args.extend(ask_first_args(
            &hook.runner_path,
            hook.timeout_s,
            hook.sandbox.as_ref().filter(|_| job.boxed),
        ));
    } else {
        if let Some(tools) = tools {
            args.extend(["--allowed-tools".into(), tools.join(",")]);
        }
        if job.dangerously_skip_permissions {
            args.push("--dangerously-skip-permissions".into());
        }
    }
    add_local_settings_env(&mut args, &spec, model.map(String::as_str));
    if kronbot.is_some() {
        args.extend(["-p".into(), prompt]);
    }
    Invocation {
        program: "claude",
        runtime: spec.kind,
        model: model.cloned(),
        spec,
        ignored_tools,
        args,
        secret_keys,
        cwd: job.cwd.clone(),
        stdin: None,
        memory_read_only: false,
        pinned_settings: false,
        ask_first: ask.is_some(),
    }
}

/// A Codex spec (only ever true with the `codex` feature).
fn is_codex(spec: &RuntimeSpec) -> bool {
    cfg!(feature = "codex") && spec.kind == RuntimeKind::Codex
}

/// Codex `--profile` and `--oss --local-provider` from the spec.
#[cfg(feature = "codex")]
fn codex_runtime_args(args: &mut Vec<String>, spec: &RuntimeSpec) {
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
}

/// What a layout 2 run hands its CLI. The memory block (`context_text`) is
/// already written to `context_file` (`run/<id>/context.md`).
pub struct Layout2Input<'a> {
    pub job: &'a Job,
    pub task: String,
    pub bot: &'a Kronbot,
    pub memory_dir: &'a Path,
    pub context_file: &'a Path,
    pub context_text: &'a str,
    /// The run qualifies for `clean` and pinning is on: Claude gets
    /// `--strict-mcp-config --setting-sources ""` and path-scoped file tools.
    pub pin_settings: bool,
    /// `memory.claude_block_via = file` (default): `--append-system-prompt-file`;
    /// otherwise the text goes in `--append-system-prompt`.
    pub claude_block_via_file: bool,
    /// The runner's hook for an `ask_first` Claude job; `None` runs as before.
    pub ask_hook: Option<&'a AskHook>,
}

/// The tool allowlist of a layout 2 run: the job's own list, else the bot's.
pub fn layout2_tools<'a>(job: &'a Job, bot: &'a Kronbot) -> Option<&'a Vec<String>> {
    job.allowed_tools.as_ref().or(bot.default_tools.as_ref())
}

/// The runtime cannot write memory this run: a Claude tool allowlist on
/// Codex fails closed to read-only (`-s read-only`), unless the job asked
/// for skip-permissions.
pub fn forced_read_only(job: &Job, bot: &Kronbot) -> bool {
    is_codex(&effective_runtime(job, Some(bot)))
        && layout2_tools(job, bot).is_some()
        && !job.dangerously_skip_permissions
}

/// A path written into a Claude permission rule as `//<abs path>/**`. Only
/// absolute, plain paths qualify: no `.` / `..` components and nothing
/// that a rule list or a glob could read differently (spaces, commas,
/// quotes, glob or escape characters, parentheses). `None`: not expressible.
fn rule_path(path: &Path) -> Option<String> {
    use std::path::Component;
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return None;
    }
    let text = path.to_str()?;
    let plain = text
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | '+' | '@' | '=' | ':'));
    if !plain {
        return None;
    }
    let text = text.trim_end_matches('/');
    if text.is_empty() {
        return None;
    }
    // `/home/x` → `//home/x/**`: Claude Code's absolute-path form.
    Some(format!("/{text}/**"))
}

/// The `--allowed-tools` entries of a pinned (`clean`) Claude run: the bare
/// file tools are replaced by rules scoped to the bot's own folders, so the
/// CLI refuses a path outside them. Read side (`Read` rules also govern
/// `Glob`/`Grep`/`LS`): `Read(//<bot_dir>/**)`. Write side (`Edit` rules
/// govern `Write`/`MultiEdit`/`NotebookEdit`): `Edit(//<memory_dir>/**)`,
/// `Edit(//<run_dir>/**)`, plus `Edit(//<cwd>/**)` when the cwd is inside
/// the bot dir, is not the bot dir itself and is not under
/// `memory-snapshots/`. Non-file tools stay bare. `None` when a tool is not
/// a clean tool ([`crate::memory::trust::clean_tool`]) or a needed path
/// cannot be written safely as a rule: the run is then not pinned.
pub fn scoped_file_tools(
    tools: &[String],
    bot_dir: &Path,
    memory_dir: &Path,
    run_dir: &Path,
    cwd: Option<&Path>,
) -> Option<Vec<String>> {
    use crate::memory::trust::{clean_tool, CleanTool};
    let mut out: Vec<String> = Vec::new();
    let mut push = |rule: String| {
        if !out.contains(&rule) {
            out.push(rule);
        }
    };
    for tool in tools {
        match clean_tool(tool)? {
            CleanTool::ReadFile => push(format!("Read({})", rule_path(bot_dir)?)),
            CleanTool::WriteFile => {
                push(format!("Edit({})", rule_path(memory_dir)?));
                push(format!("Edit({})", rule_path(run_dir)?));
                if let Some(cwd) = cwd {
                    let own = cwd.starts_with(bot_dir)
                        && cwd != bot_dir
                        && !cwd.starts_with(bot_dir.join("memory-snapshots"));
                    if own {
                        push(format!("Edit({})", rule_path(cwd)?));
                    }
                }
            }
            CleanTool::Other => push(tool.trim().to_string()),
        }
    }
    Some(out)
}

/// Layout 2 (spec §5.1): the memory block travels by file (Claude) or stdin
/// (Codex), never in the arguments. Plain jobs and layout 1 bots
/// use [`build_invocation`].
pub fn build_invocation_layout2(input: Layout2Input<'_>) -> Invocation {
    let Layout2Input {
        job,
        task,
        bot,
        memory_dir,
        context_file,
        context_text,
        pin_settings,
        claude_block_via_file,
        ask_hook,
    } = input;
    let ask = ask_hook.filter(|_| job.ask_first);
    let spec = effective_runtime(job, Some(bot));
    let bot_model = same_runtime(&effective_runtime_for_bot(bot), &spec)
        .then_some(bot.default_model.as_ref())
        .flatten();
    let model = job.model.as_ref().or(bot_model);
    let tools = layout2_tools(job, bot);
    let ignored_tools = is_codex(&spec) && tools.is_some();
    let mut secret_keys: Vec<String> = Vec::new();
    for key in job.secret_keys.iter().chain(&bot.default_secret_keys) {
        if !secret_keys.contains(key) {
            secret_keys.push(key.clone());
        }
    }
    let memory_dir_arg = memory_dir.to_string_lossy().into_owned();
    let mut args: Vec<String> = Vec::new();
    #[cfg(feature = "codex")]
    if spec.kind == RuntimeKind::Codex {
        args.extend(["exec".into(), "--skip-git-repo-check".into()]);
        if let Some(model) = model {
            args.extend(["-m".into(), model.clone()]);
        }
        let read_only = ignored_tools && !job.dangerously_skip_permissions;
        codex_runtime_args(&mut args, &spec);
        if job.dangerously_skip_permissions {
            args.push("--dangerously-bypass-approvals-and-sandbox".into());
        } else if read_only {
            args.extend(["-s".into(), "read-only".into()]);
        } else {
            args.extend(["-s".into(), "workspace-write".into()]);
        }
        args.extend(["--add-dir".into(), memory_dir_arg]);
        // No prompt argument: `codex exec` reads the prompt from stdin.
        let stdin = compose_prompt(bot, Some(context_text), &task);
        return Invocation {
            program: spec.kind.binary(),
            runtime: spec.kind,
            model: model.cloned(),
            spec,
            ignored_tools,
            args,
            secret_keys,
            cwd: job.cwd.clone(),
            stdin: Some(stdin),
            memory_read_only: read_only,
            pinned_settings: false,
            ask_first: false,
        };
    }
    let mut agent_bot = bot.clone();
    if !same_runtime(&effective_runtime_for_bot(bot), &spec) {
        agent_bot.default_model = None;
    }
    args.extend([
        "--agents".into(),
        agents_json(&agent_bot).to_string(),
        "--agent".into(),
        bot.slug.clone(),
        "--add-dir".into(),
        memory_dir_arg,
    ]);
    if claude_block_via_file {
        args.extend([
            "--append-system-prompt-file".into(),
            context_file.to_string_lossy().into_owned(),
        ]);
    } else {
        args.extend(["--append-system-prompt".into(), context_text.to_string()]);
    }
    // The scoped rules decide the pin: a path that cannot be written as a
    // rule leaves the run unpinned (and so not `clean`).
    // Full access is never pinned: it runs a shell, so it is never `clean`.
    let scoped = match (
        pin_settings && ask.is_none(),
        tools,
        memory_dir.parent(),
        context_file.parent(),
    ) {
        (true, Some(tools), Some(bot_dir), Some(run_dir)) => scoped_file_tools(
            tools,
            bot_dir,
            memory_dir,
            run_dir,
            job.cwd.as_deref().map(Path::new),
        ),
        _ => None,
    };
    let pinned = scoped.is_some() && !job.dangerously_skip_permissions;
    if pinned {
        args.extend([
            "--strict-mcp-config".into(),
            "--setting-sources".into(),
            String::new(),
        ]);
    }
    if let Some(model) = model {
        args.extend(["--model".into(), model.clone()]);
    }
    if let Some(hook) = ask {
        args.extend(ask_first_args(
            &hook.runner_path,
            hook.timeout_s,
            hook.sandbox.as_ref().filter(|_| job.boxed),
        ));
    } else {
        match (&scoped, tools) {
            (Some(rules), _) if pinned => {
                args.extend(["--allowed-tools".into(), rules.join(",")]);
            }
            (_, Some(tools)) => args.extend(["--allowed-tools".into(), tools.join(",")]),
            _ => {}
        }
        if job.dangerously_skip_permissions {
            args.push("--dangerously-skip-permissions".into());
        }
    }
    add_local_settings_env(&mut args, &spec, model.map(String::as_str));
    args.extend(["-p".into(), task]);
    Invocation {
        program: "claude",
        runtime: spec.kind,
        model: model.cloned(),
        spec,
        ignored_tools,
        args,
        secret_keys,
        cwd: job.cwd.clone(),
        stdin: None,
        memory_read_only: false,
        pinned_settings: pinned,
        ask_first: ask.is_some(),
    }
}

/// What an upkeep invocation is for (plan Tasks 19 and 21).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpkeepKind {
    Sleep,
    FixPass,
    TestAnswer,
    Judge,
    Draft,
    PrimingProbe,
}

impl UpkeepKind {
    /// May the run write files in its work folder?
    pub fn writes(self) -> bool {
        matches!(self, Self::Sleep | Self::FixPass | Self::Draft)
    }

    /// The file tools of this kind (none for the judge).
    pub fn tools(self) -> &'static [&'static str] {
        match self {
            Self::Sleep | Self::FixPass | Self::Draft => &["Read", "Edit", "Write", "Glob", "Grep"],
            Self::TestAnswer | Self::PrimingProbe => &["Read", "Glob", "Grep"],
            Self::Judge => &[],
        }
    }
}

/// [`build_upkeep_invocation_with`]'s input. The two switches mirror the
/// layout 2 settings `memory.claude_pin_settings` and
/// `memory.claude_block_via`.
pub struct UpkeepInput<'a> {
    pub bot: &'a Kronbot,
    pub kind: UpkeepKind,
    /// The run's working folder. For the read-only kinds a fresh, empty
    /// per-call folder, so no instruction or config file in memory is ever
    /// loaded as the CLI's project config.
    pub cwd: &'a Path,
    /// The only folder the run may read (and, for the writing kinds, write).
    /// The writing kinds pass their scratch folder as both `cwd` and
    /// `read_dir`; a `read_dir` other than `cwd` is named in the prompt.
    pub read_dir: &'a Path,
    pub prompt: String,
    pub model: Option<&'a str>,
    /// Claude: add `--strict-mcp-config --setting-sources ""`.
    pub pin_settings: bool,
    /// A memory block for the answering runs: the file it was written to
    /// and its text. Claude reads it by file (`block_via_file`) or as an
    /// argument; Codex gets it on stdin before the prompt.
    pub context: Option<(&'a Path, &'a str)>,
    pub block_via_file: bool,
}

/// An upkeep run (sleep, fix pass, test answer, judge, draft, priming
/// probe): never skip-permissions, no secrets, no `--agents`, no extra
/// directory, cwd = `workdir`. ([`build_upkeep_invocation_with`] can split
/// the cwd from the folder it reads: then every runtime gets its path in
/// the prompt.) Claude gets path-scoped file tools for `workdir` only. With
/// pinning on (the default). A local bot also gets the Ollama env block in
/// `--settings`.
pub fn build_upkeep_invocation(
    bot: &Kronbot,
    kind: UpkeepKind,
    workdir: &Path,
    prompt: &str,
    model: Option<&str>,
) -> Invocation {
    build_upkeep_invocation_with(UpkeepInput {
        bot,
        kind,
        cwd: workdir,
        read_dir: workdir,
        prompt: prompt.to_string(),
        model,
        pin_settings: true,
        context: None,
        block_via_file: true,
    })
}

/// [`build_upkeep_invocation`] with the settings switches and an optional
/// memory block.
pub fn build_upkeep_invocation_with(input: UpkeepInput<'_>) -> Invocation {
    let UpkeepInput {
        bot,
        kind,
        cwd: workdir,
        read_dir,
        prompt,
        model,
        pin_settings,
        context,
        block_via_file,
    } = input;
    let spec = effective_runtime_for_bot(bot);
    let runtime = spec.kind;
    let mut args: Vec<String> = Vec::new();
    let cwd = Some(workdir.to_string_lossy().into_owned());
    let prompt = if read_dir == workdir {
        prompt
    } else {
        format!(
            "{prompt}\nYour memory folder (read only): {}\n",
            read_dir.display()
        )
    };
    #[cfg(feature = "codex")]
    if runtime == RuntimeKind::Codex {
        let full = match context {
            Some((_, text)) => format!("{text}\n\n---\n\n{prompt}"),
            None => prompt,
        };
        args.extend(["exec".into(), "--skip-git-repo-check".into()]);
        if let Some(model) = model {
            args.extend(["-m".into(), model.to_string()]);
        }
        codex_runtime_args(&mut args, &spec);
        let sandbox = if kind.writes() {
            "workspace-write"
        } else {
            "read-only"
        };
        args.extend(["-s".into(), sandbox.into()]);
        return Invocation {
            program: runtime.binary(),
            runtime,
            spec,
            model: model.map(str::to_owned),
            ignored_tools: false,
            args,
            secret_keys: Vec::new(),
            cwd,
            stdin: Some(full),
            memory_read_only: !kind.writes(),
            pinned_settings: false,
            ask_first: false,
        };
    }
    // Claude: the file tools as rules scoped to `workdir` (read rules for
    // every kind with tools, edit rules only for the writing kinds).
    let tools: Vec<String> = kind.tools().iter().map(|t| t.to_string()).collect();
    let scoped = if tools.is_empty() {
        Some(Vec::new())
    } else {
        scoped_file_tools(&tools, read_dir, read_dir, read_dir, None)
    };
    if pin_settings {
        args.extend([
            "--strict-mcp-config".into(),
            "--setting-sources".into(),
            String::new(),
        ]);
    }
    if let Some((file, text)) = context {
        if block_via_file {
            args.extend([
                "--append-system-prompt-file".into(),
                file.to_string_lossy().into_owned(),
            ]);
        } else {
            args.extend(["--append-system-prompt".into(), text.to_string()]);
        }
    }
    // A workdir that cannot be written as a rule gets no file tools at all:
    // never the bare, unscoped names.
    let rules = scoped.unwrap_or_default();
    args.extend(["--allowed-tools".into(), rules.join(",")]);
    if let Some(model) = model {
        args.extend(["--model".into(), model.to_string()]);
    }
    add_local_settings_env(&mut args, &spec, model);
    args.extend(["-p".into(), prompt]);
    Invocation {
        program: "claude",
        runtime,
        spec,
        model: model.map(str::to_owned),
        ignored_tools: false,
        args,
        secret_keys: Vec::new(),
        cwd,
        stdin: None,
        memory_read_only: !kind.writes(),
        pinned_settings: pin_settings,
        ask_first: false,
    }
}

/// A Kronbot's own runtime: its `default_runtime`, else Claude Code on the
/// subscription. Upkeep runs use it; a job's model inherits the bot's
/// `default_model` only when [`same_runtime`] holds against it.
fn effective_runtime_for_bot(bot: &Kronbot) -> RuntimeSpec {
    bot.default_runtime
        .clone()
        .unwrap_or_else(RuntimeSpec::claude)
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
    fn answer_call_runs_in_its_own_folder_and_reads_memory_by_path() {
        let mem = Path::new("/data/kronbots/b/memory");
        let cwd = Path::new("/data/kronbots/b/upkeep/x");
        fn input<'a>(b: &'a Kronbot, cwd: &'a Path, mem: &'a Path) -> UpkeepInput<'a> {
            UpkeepInput {
                bot: b,
                kind: UpkeepKind::TestAnswer,
                cwd,
                read_dir: mem,
                prompt: "q".into(),
                model: None,
                pin_settings: true,
                context: None,
                block_via_file: true,
            }
        }
        let line = "Your memory folder (read only): /data/kronbots/b/memory";
        let b = bot();
        let claude = build_upkeep_invocation_with(input(&b, cwd, mem));
        assert_eq!(claude.cwd.as_deref(), Some("/data/kronbots/b/upkeep/x"));
        assert!(claude
            .args
            .contains(&"Read(//data/kronbots/b/memory/**)".to_string()));
        assert!(claude.args.last().unwrap().contains(line));
        #[cfg(feature = "codex")]
        {
            let mut b = b;
            b.default_runtime = Some(runtime(RuntimeKind::Codex));
            let codex = build_upkeep_invocation_with(input(&b, cwd, mem));
            assert_eq!(codex.cwd.as_deref(), Some("/data/kronbots/b/upkeep/x"));
            assert!(codex.args.windows(2).any(|w| w == ["-s", "read-only"]));
            assert!(codex.stdin.as_deref().unwrap().contains(line));
        }
    }

    #[test]
    fn upkeep_invocation_is_scoped_and_never_skips_permissions() {
        let b = bot();
        let work = Path::new("/data/kronbots/b/consolidations/c/work");
        let i = build_upkeep_invocation(&b, UpkeepKind::Sleep, work, "do it", Some("night"));
        assert_eq!(i.program, "claude");
        assert_eq!(
            i.args,
            [
                "--strict-mcp-config",
                "--setting-sources",
                "",
                "--allowed-tools",
                "Read(//data/kronbots/b/consolidations/c/work/**),Edit(//data/kronbots/b/consolidations/c/work/**)",
                "--model",
                "night",
                "-p",
                "do it"
            ]
        );
        assert!(i.secret_keys.is_empty());
        assert_eq!(i.cwd.as_deref(), Some(work.to_str().unwrap()));
        let answer = build_upkeep_invocation(&b, UpkeepKind::TestAnswer, work, "q", None);
        let tools = answer
            .args
            .iter()
            .position(|a| a == "--allowed-tools")
            .unwrap();
        assert_eq!(
            answer.args[tools + 1],
            "Read(//data/kronbots/b/consolidations/c/work/**)"
        );
        let judge = build_upkeep_invocation(&b, UpkeepKind::Judge, work, "q", None);
        let tools = judge
            .args
            .iter()
            .position(|a| a == "--allowed-tools")
            .unwrap();
        assert_eq!(judge.args[tools + 1], "");
        for i in [&i, &answer, &judge] {
            assert!(!i
                .args
                .iter()
                .any(|a| a.contains("skip-permissions") || a == "--agents" || a == "--add-dir"));
        }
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
    #[cfg(feature = "codex")]
    use crate::runtime::LocalProvider;
    use crate::runtime::RuntimeKind;
    #[cfg(feature = "codex")]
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
    #[cfg(feature = "codex")]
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
    #[cfg(feature = "codex")]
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
    #[cfg(feature = "codex")]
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
    #[cfg(feature = "codex")]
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
    #[cfg(feature = "codex")]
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
    #[cfg(feature = "codex")]
    #[test]
    fn bot_model_not_leaked_across_runtimes() {
        let mut b = bot();
        b.default_model = Some("opus".into());
        let i = build_invocation(
            &runtime_job(RuntimeKind::Codex),
            "task".into(),
            Some(&b),
            None,
        );
        assert!(!i.args.iter().any(|a| a == "opus" || a == "-m"));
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
        j.runtime = Some(runtime(RuntimeKind::Retired(
            crate::runtime::RetiredRuntime::Gemini,
        )));
        assert_eq!(
            effective_runtime(&j, Some(&b)).kind,
            RuntimeKind::Retired(crate::runtime::RetiredRuntime::Gemini)
        );
        j.runtime = Some(runtime(RuntimeKind::Claude));
        assert_eq!(effective_runtime(&j, Some(&b)).kind, RuntimeKind::Claude);
    }
    #[cfg(feature = "codex")]
    #[test]
    fn ignored_tools_flag_set_for_codex() {
        let mut j = runtime_job(RuntimeKind::Codex);
        j.allowed_tools = Some(vec!["Read".into(), "Bash".into()]);
        assert!(build_invocation(&j, "".into(), None, None).ignored_tools);
        j.allowed_tools = None;
        assert!(!build_invocation(&j, "".into(), None, None).ignored_tools);
        assert!(build_invocation(&j, "".into(), Some(&bot()), None).ignored_tools);
        assert!(!build_invocation(&job(), "".into(), None, None).ignored_tools);
    }
    #[cfg(feature = "codex")]
    #[test]
    fn prompt_starting_with_dash_stays_a_prompt() {
        let i = build_invocation(
            &runtime_job(RuntimeKind::Codex),
            "- item one".into(),
            None,
            None,
        );
        assert_eq!(&i.args[i.args.len() - 2..], ["--", "- item one"]);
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
        for kind in [RuntimeKind::Claude, RuntimeKind::Codex] {
            let i = build_invocation(
                &runtime_job(kind),
                "task".into(),
                Some(&b),
                Some(Path::new("/memory")),
            );
            assert!(!i.args.iter().any(|a| a.contains("/memory")));
        }
    }

    #[cfg(feature = "codex")]
    #[test]
    fn tool_allowlist_on_other_runtime_fails_closed_to_read_only() {
        let mut j = runtime_job(RuntimeKind::Codex);
        j.allowed_tools = Some(vec!["Read".into()]);
        j.dangerously_skip_permissions = false;
        let a = build_invocation(&j, "t".into(), None, None).args;
        assert!(a.windows(2).any(|w| w == ["-s", "read-only"]), "{a:?}");
        assert!(!a.iter().any(|x| x == "workspace-write"));
        // Explicit skip-permissions still wins.
        j.dangerously_skip_permissions = true;
        let a = build_invocation(&j, "t".into(), None, None).args;
        assert!(a
            .iter()
            .any(|x| x == "--dangerously-bypass-approvals-and-sandbox"));
    }

    // ---- Layout 2 (Task 11) ----
    const BOT_DIR: &str = "/data/kronbots/b";
    const MEM: &str = "/data/kronbots/b/memory";
    const CTX: &str = "/data/kronbots/b/run/r1/context.md";

    fn l2_job() -> Job {
        let mut j = job();
        j.allowed_tools = Some(vec!["Read".into(), "Edit".into(), "TodoWrite".into()]);
        j.dangerously_skip_permissions = false;
        j.cwd = Some(format!("{BOT_DIR}/work"));
        j
    }

    fn l2<'a>(j: &'a Job, b: &'a Kronbot, text: &'a str, pin: bool, file: bool) -> Invocation {
        build_invocation_layout2(Layout2Input {
            job: j,
            task: "Do the round".into(),
            bot: b,
            memory_dir: Path::new(MEM),
            context_file: Path::new(CTX),
            context_text: text,
            pin_settings: pin,
            claude_block_via_file: file,
            ask_hook: None,
        })
    }

    #[test]
    fn layout2_claude_args_golden() {
        let b = bot();
        let j = l2_job();
        let agents = super::super::agent::agents_json(&b).to_string();
        let pinned = l2(&j, &b, "MEMORY BLOCK", true, true);
        assert_eq!(
            pinned.args,
            vec![
                "--agents".to_string(),
                agents.clone(),
                "--agent".into(),
                "writer".into(),
                "--add-dir".into(),
                MEM.into(),
                "--append-system-prompt-file".into(),
                CTX.into(),
                "--strict-mcp-config".into(),
                "--setting-sources".into(),
                "".into(),
                "--model".into(),
                "sonnet".into(),
                "--allowed-tools".into(),
                "Read(//data/kronbots/b/**),Edit(//data/kronbots/b/memory/**),Edit(//data/kronbots/b/run/r1/**),Edit(//data/kronbots/b/work/**),TodoWrite".into(),
                "-p".into(),
                "Do the round".into(),
            ]
        );
        assert!(pinned.pinned_settings);
        assert_eq!(pinned.stdin, None);
        assert!(!pinned.memory_read_only);
        let unpinned = l2(&j, &b, "MEMORY BLOCK", false, true);
        assert_eq!(
            unpinned.args,
            vec![
                "--agents".to_string(),
                agents,
                "--agent".into(),
                "writer".into(),
                "--add-dir".into(),
                MEM.into(),
                "--append-system-prompt-file".into(),
                CTX.into(),
                "--model".into(),
                "sonnet".into(),
                "--allowed-tools".into(),
                "Read,Edit,TodoWrite".into(),
                "-p".into(),
                "Do the round".into(),
            ]
        );
        assert!(!unpinned.pinned_settings);
        assert_eq!(unpinned.secret_keys, ["A", "B", "C"]);
    }

    #[test]
    fn layout2_claude_arg_fallback() {
        let b = bot();
        let j = l2_job();
        let i = l2(&j, &b, "MEMORY BLOCK", false, false);
        assert!(i
            .args
            .windows(2)
            .any(|w| w == ["--append-system-prompt", "MEMORY BLOCK"]));
        assert!(!i.args.iter().any(|a| a == "--append-system-prompt-file"));
        let file = l2(&j, &b, "MEMORY BLOCK", false, true);
        let pos = |args: &[String], flag: &str| args.iter().position(|a| a == flag).unwrap();
        assert_eq!(
            pos(&i.args, "--append-system-prompt"),
            pos(&file.args, "--append-system-prompt-file")
        );
    }

    #[cfg(feature = "codex")]
    #[test]
    fn layout2_codex_prompt_on_stdin_not_in_args() {
        let b = bot();
        let mut j = runtime_job(RuntimeKind::Codex);
        j.model = Some("gpt-6.1-sol".into());
        let mut b2 = b.clone();
        b2.default_tools = None;
        let i = l2(&j, &b2, "MEMORY BLOCK", true, true);
        assert_eq!(i.program, "codex");
        assert_eq!(
            i.args,
            [
                "exec",
                "--skip-git-repo-check",
                "-m",
                "gpt-6.1-sol",
                "-s",
                "workspace-write",
                "--add-dir",
                MEM
            ]
        );
        assert_eq!(
            i.stdin.as_deref(),
            Some(compose_prompt(&b2, Some("MEMORY BLOCK"), "Do the round").as_str())
        );
        assert!(!i.pinned_settings, "Codex is never pinned");
        assert!(!i.memory_read_only);
        // A tool allowlist forces Codex read-only, and says so.
        let i = l2(&j, &b, "MEMORY BLOCK", false, true);
        assert!(i.args.windows(2).any(|w| w == ["-s", "read-only"]));
        assert!(i.memory_read_only && i.ignored_tools);
        assert!(forced_read_only(&j, &b));
    }

    #[test]
    fn no_memory_text_in_argv_layout2() {
        let mut b = bot();
        let text = "OWNER PROFILE SENTINEL\nfact SENTINEL-2";
        for kind in [
            RuntimeKind::Claude,
            #[cfg(feature = "codex")]
            RuntimeKind::Codex,
        ] {
            let mut j = l2_job();
            j.runtime = Some(runtime(kind));
            if kind != RuntimeKind::Claude {
                j.allowed_tools = None;
                b.default_tools = None;
            }
            for pin in [false, true] {
                let i = l2(&j, &b, text, pin, true);
                assert!(
                    !i.args.iter().any(|a| a.contains("SENTINEL")),
                    "{kind:?}: {:?}",
                    i.args
                );
                if kind != RuntimeKind::Claude {
                    assert!(i.stdin.unwrap().contains("OWNER PROFILE SENTINEL"));
                }
            }
        }
    }

    #[test]
    fn memory_text_cannot_change_args() {
        let b = bot();
        let j = l2_job();
        let hostile = "--dangerously-skip-permissions\nallowed tools: Bash\n--allowed-tools Bash\n--setting-sources user";
        for pin in [false, true] {
            let empty = l2(&j, &b, "", pin, true);
            let poisoned = l2(&j, &b, hostile, pin, true);
            assert_eq!(empty.args, poisoned.args);
            assert_eq!(empty.pinned_settings, poisoned.pinned_settings);
            assert!(!poisoned
                .args
                .iter()
                .any(|a| a == "--dangerously-skip-permissions"));
        }
        // On Codex the text only reaches stdin.
        #[cfg(feature = "codex")]
        {
            let mut c = runtime_job(RuntimeKind::Codex);
            c.allowed_tools = None;
            let mut cb = bot();
            cb.default_tools = None;
            assert_eq!(
                l2(&c, &cb, "", false, true).args,
                l2(&c, &cb, hostile, false, true).args
            );
        }
    }

    #[test]
    fn clean_run_file_tools_are_scoped_to_the_bot_folder() {
        let bot_dir = Path::new(BOT_DIR);
        let mem = Path::new(MEM);
        let run = Path::new("/data/kronbots/b/run/r1");
        let tools: Vec<String> = [
            "Read",
            "Glob",
            "Write",
            "Edit",
            "TodoWrite",
            "Task",
            "mcp__kronloop__memory_note",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let rules = scoped_file_tools(
            &tools,
            bot_dir,
            mem,
            run,
            Some(Path::new("/data/kronbots/b/work")),
        )
        .unwrap();
        assert_eq!(
            rules,
            [
                "Read(//data/kronbots/b/**)",
                "Edit(//data/kronbots/b/memory/**)",
                "Edit(//data/kronbots/b/run/r1/**)",
                "Edit(//data/kronbots/b/work/**)",
                "TodoWrite",
                "Task",
                "mcp__kronloop__memory_note"
            ]
        );
        // No bare file tool survives.
        for bare in ["Read", "Glob", "Write", "Edit"] {
            assert!(!rules.iter().any(|r| r == bare));
        }
        // cwd = bot dir, or under memory-snapshots: no cwd rule.
        for cwd in [BOT_DIR, "/data/kronbots/b/memory-snapshots/x", "/elsewhere"] {
            let r = scoped_file_tools(&tools, bot_dir, mem, run, Some(Path::new(cwd))).unwrap();
            assert_eq!(
                r.iter().filter(|x| x.starts_with("Edit(")).count(),
                2,
                "{cwd}"
            );
        }
        // A tool outside the clean list, or a path a rule cannot hold: no pin.
        assert!(scoped_file_tools(&["Bash".to_string()], bot_dir, mem, run, None).is_none());
        for odd in [
            "/data dir/kronbots/b",
            "/data/k*/b",
            "/data/a,b",
            "/data/(x)",
            "relative/b",
            "/data/../b",
        ] {
            let d = Path::new(odd);
            assert!(
                scoped_file_tools(&tools, d, &d.join("memory"), &d.join("run/r1"), None).is_none(),
                "{odd}"
            );
        }
        // Dutch diacritics are plain letters.
        let d = Path::new("/home/jaçe/kronbots/b");
        assert!(scoped_file_tools(&tools, d, &d.join("memory"), &d.join("run/r1"), None).is_some());
        // A path that cannot be a rule leaves the run unpinned with today's list.
        let mut j = l2_job();
        j.cwd = Some("/data dir/kronbots/b/work".into());
        let i = build_invocation_layout2(Layout2Input {
            job: &j,
            task: "t".into(),
            bot: &bot(),
            memory_dir: Path::new("/data dir/kronbots/b/memory"),
            context_file: Path::new("/data dir/kronbots/b/run/r1/context.md"),
            context_text: "",
            pin_settings: true,
            claude_block_via_file: true,
            ask_hook: None,
        });
        assert!(!i.pinned_settings);
        assert!(!i.args.iter().any(|a| a == "--strict-mcp-config"));
        assert!(i
            .args
            .windows(2)
            .any(|w| w == ["--allowed-tools", "Read,Edit,TodoWrite"]));
    }

    fn hook() -> AskHook {
        AskHook {
            runner_path: PathBuf::from("/opt/my apps/kronloop-run"),
            timeout_s: 15 * 60 + 120,
            sandbox: None,
        }
    }

    fn assert_ask_first_args(args: &[String]) {
        assert!(args
            .windows(2)
            .any(|w| w == ["--permission-mode", "bypassPermissions"]));
        let at = args
            .iter()
            .position(|a| a == "--settings")
            .expect("--settings");
        let settings: serde_json::Value = serde_json::from_str(&args[at + 1]).unwrap();
        assert_eq!(settings["disableAllHooks"], false);
        assert!(args.windows(2).any(|w| w == ["--setting-sources", "user"]));
        assert_eq!(args.iter().filter(|a| *a == "--setting-sources").count(), 1);
        let hook = &settings["hooks"]["PreToolUse"][0];
        assert_eq!(hook["matcher"], "*");
        assert_eq!(hook["hooks"][0]["type"], "command");
        assert_eq!(
            hook["hooks"][0]["command"],
            "'/opt/my apps/kronloop-run' --ask-first"
        );
        assert_eq!(hook["hooks"][0]["timeout"], 15 * 60 + 120);
        assert!(!args.iter().any(|a| a == "--allowed-tools"));
        assert!(!args.iter().any(|a| a == "--dangerously-skip-permissions"));
        assert!(!args.iter().any(|a| a == "--strict-mcp-config"));
    }

    #[test]
    fn ask_first_job_gets_bypass_and_hook_settings() {
        let mut j = job();
        j.ask_first = true;
        j.dangerously_skip_permissions = false;
        // Plain job.
        let i = build_invocation_with_hook(&j, "task".into(), None, None, Some(&hook()));
        assert!(i.ask_first);
        assert_ask_first_args(&i.args);
        assert_eq!(&i.args[..2], ["-p", "task"]);
        // Layout 1 Kronbot.
        let b = bot();
        let i = build_invocation_with_hook(
            &j,
            "task".into(),
            Some(&b),
            Some(Path::new("/memory")),
            Some(&hook()),
        );
        assert!(i.ask_first);
        assert_ask_first_args(&i.args);
        assert_eq!(&i.args[i.args.len() - 2..], ["-p", "task"]);
        // Layout 2, even when the run would qualify for the pin.
        let mut lj = l2_job();
        lj.ask_first = true;
        let lb = bot();
        let h = hook();
        let i = build_invocation_layout2(Layout2Input {
            job: &lj,
            task: "Do the round".into(),
            bot: &lb,
            memory_dir: Path::new(MEM),
            context_file: Path::new(CTX),
            context_text: "block",
            pin_settings: true,
            claude_block_via_file: true,
            ask_hook: Some(&h),
        });
        assert!(i.ask_first);
        assert!(!i.pinned_settings, "full access is never pinned");
        assert_ask_first_args(&i.args);
        assert_eq!(&i.args[i.args.len() - 2..], ["-p", "Do the round"]);
        // A runner path with a quote stays one shell word.
        let args = ask_first_args(Path::new("/x/it's/kronloop-run"), 60, None);
        let settings: serde_json::Value = serde_json::from_str(&args[5]).unwrap();
        assert_eq!(
            settings["hooks"]["PreToolUse"][0]["hooks"][0]["command"],
            "'/x/it'\\''s/kronloop-run' --ask-first"
        );
    }

    #[test]
    fn ask_first_needs_the_flag_the_hook_and_claude() {
        // No flag: the hook changes nothing.
        let j = job();
        assert_eq!(
            build_invocation_with_hook(&j, "t".into(), None, None, Some(&hook())),
            build_invocation(&j, "t".into(), None, None)
        );
        // The flag without a hook: today's arguments, never full access.
        let mut j = job();
        j.ask_first = true;
        let i = build_invocation(&j, "t".into(), None, None);
        assert!(!i.ask_first);
        assert!(!i.args.iter().any(|a| a == "bypassPermissions"));
        // Another runtime never gets the Claude hook.
        #[cfg(feature = "codex")]
        {
            let mut j = runtime_job(RuntimeKind::Codex);
            j.ask_first = true;
            let i = build_invocation_with_hook(&j, "t".into(), None, None, Some(&hook()));
            assert!(!i.ask_first);
            assert!(!i.args.iter().any(|a| a == "--settings"));
        }
    }

    fn boxed_hook() -> (AskHook, serde_json::Value) {
        use crate::ask::boxing::{box_config, sandbox_settings};
        let cfg = box_config(
            Path::new("/home/o"),
            Path::new("/home/o/.local/share/kronloop"),
            Path::new("/home/o/.local/share/kronloop/kronbots/b"),
            Path::new("/home/o/work"),
            &[PathBuf::from("/home/o/site")],
            &[PathBuf::from("/tmp")],
        );
        let sandbox = sandbox_settings(&cfg);
        let mut h = hook();
        h.sandbox = Some(sandbox.clone());
        (h, sandbox)
    }

    fn settings_of(args: &[String]) -> serde_json::Value {
        let at = args.iter().position(|a| a == "--settings").unwrap();
        serde_json::from_str(&args[at + 1]).unwrap()
    }

    #[test]
    fn boxed_job_args_have_sandbox_block() {
        let (h, sandbox) = boxed_hook();
        let mut j = job();
        j.ask_first = true;
        j.boxed = true;
        j.dangerously_skip_permissions = false;
        let i = build_invocation_with_hook(&j, "task".into(), None, None, Some(&h));
        assert_ask_first_args(&i.args);
        let settings = settings_of(&i.args);
        assert_eq!(settings["sandbox"], sandbox);
        assert_eq!(settings["sandbox"]["enabled"], true);
        assert_eq!(settings["sandbox"]["failIfUnavailable"], true);
        // Resolved as the box resolves it (on macOS `/home` is
        // `/System/Volumes/Data/home`).
        let work = crate::ask::boxing::real(Path::new("/home/o/work"));
        assert_eq!(
            settings["sandbox"]["filesystem"]["allowWrite"][0],
            work.to_str().unwrap()
        );
        // Layout 2 too.
        let mut lj = l2_job();
        lj.ask_first = true;
        lj.boxed = true;
        let i = build_invocation_layout2(Layout2Input {
            job: &lj,
            task: "Do the round".into(),
            bot: &bot(),
            memory_dir: Path::new(MEM),
            context_file: Path::new(CTX),
            context_text: "block",
            pin_settings: true,
            claude_block_via_file: true,
            ask_hook: Some(&h),
        });
        assert_ask_first_args(&i.args);
        assert_eq!(settings_of(&i.args)["sandbox"], sandbox);
        // A hook with a box on an unboxed job: no box.
        j.boxed = false;
        let i = build_invocation_with_hook(&j, "task".into(), None, None, Some(&h));
        assert!(settings_of(&i.args).get("sandbox").is_none());
    }

    #[test]
    fn unboxed_ask_first_args_unchanged() {
        let args = ask_first_args(Path::new("/x/kronloop-run"), 60, None);
        let old = serde_json::json!({
            "disableAllHooks": false,
            "hooks": {
                "PreToolUse": [{
                    "matcher": "*",
                    "hooks": [{
                        "type": "command",
                        "command": "'/x/kronloop-run' --ask-first",
                        "timeout": 60,
                    }],
                }],
            },
        });
        assert_eq!(
            args,
            vec![
                "--permission-mode".to_string(),
                "bypassPermissions".into(),
                "--setting-sources".into(),
                "user".into(),
                "--settings".into(),
                old.to_string(),
            ]
        );
        assert!(!args[5].contains("sandbox"));
        // An unboxed ask-first job with the runner's plain hook: no box.
        let mut j = job();
        j.ask_first = true;
        j.dangerously_skip_permissions = false;
        let i = build_invocation_with_hook(&j, "task".into(), None, None, Some(&hook()));
        assert!(settings_of(&i.args).get("sandbox").is_none());
    }

    #[test]
    fn maintenance_invocations_never_get_the_hook() {
        let b = bot();
        let work = Path::new("/data/kronbots/b/upkeep/x");
        for kind in [
            UpkeepKind::Sleep,
            UpkeepKind::FixPass,
            UpkeepKind::TestAnswer,
            UpkeepKind::Judge,
            UpkeepKind::Draft,
            UpkeepKind::PrimingProbe,
        ] {
            let i = build_upkeep_invocation(&b, kind, work, "do it", None);
            assert!(!i.ask_first);
            assert!(!i.args.iter().any(|a| a == "bypassPermissions"
                || a == "--settings"
                || a == "--permission-mode"
                || a == "--dangerously-skip-permissions"));
        }
    }

    // ---- Claude Code on Ollama (local runs) ----

    fn settings_count(args: &[String]) -> usize {
        args.iter().filter(|a| *a == "--settings").count()
    }

    fn local_job(model: &str) -> Job {
        let mut j = job();
        j.runtime = Some(RuntimeSpec::ollama());
        j.model = Some(model.into());
        j
    }

    fn local_bot(model: &str) -> Kronbot {
        let mut b = bot();
        b.default_runtime = Some(RuntimeSpec::ollama());
        b.default_model = Some(model.into());
        b
    }

    #[test]
    fn merge_settings_env_adds_or_merges_one_settings() {
        let env = crate::ollama::settings_env("m");
        let mut args = vec!["-p".to_string(), "--settings".into(), "--model".into()];
        merge_settings_env(&mut args, env.clone());
        assert_eq!(settings_count(&args), 2, "the prompt word stays a prompt");
        assert_eq!(args[3], "--settings");
        assert_eq!(
            settings_of(&args[3..])["env"],
            serde_json::Value::Object(env.clone())
        );
        let mut args = vec![
            "--settings".to_string(),
            r#"{"hooks":{},"env":{"KEEP":"1","ANTHROPIC_BASE_URL":"https://x"}}"#.into(),
        ];
        merge_settings_env(&mut args, env.clone());
        assert_eq!(settings_count(&args), 1);
        let settings = settings_of(&args);
        assert_eq!(settings["hooks"], serde_json::json!({}));
        assert_eq!(settings["env"]["KEEP"], "1");
        assert_eq!(
            settings["env"]["ANTHROPIC_BASE_URL"],
            crate::ollama::OLLAMA_BASE_URL
        );
    }

    #[test]
    fn local_job_has_settings_env() {
        let j = local_job("qwen3:4b");
        for i in [
            build_invocation(&j, "task".into(), None, None),
            build_invocation(&j, "task".into(), Some(&bot()), Some(Path::new("/memory"))),
        ] {
            assert_eq!(i.program, "claude");
            assert_eq!(i.spec, RuntimeSpec::ollama());
            assert_eq!(i.model.as_deref(), Some("qwen3:4b"));
            assert!(i.args.windows(2).any(|w| w == ["--model", "qwen3:4b"]));
            assert_eq!(settings_count(&i.args), 1, "{:?}", i.args);
            assert_eq!(
                settings_of(&i.args)["env"],
                serde_json::Value::Object(crate::ollama::settings_env("qwen3:4b"))
            );
        }
        // The bot's prompt stays last.
        let i = build_invocation(&j, "task".into(), Some(&bot()), None);
        assert_eq!(&i.args[i.args.len() - 2..], ["-p", "task"]);
    }

    #[test]
    fn local_ask_first_merges_into_one_settings() {
        let (h, sandbox) = boxed_hook();
        let mut j = local_job("qwen3:4b");
        j.dangerously_skip_permissions = false;
        j.ask_first = true;
        j.boxed = true;
        let i = build_invocation_with_hook(&j, "t".into(), Some(&bot()), None, Some(&h));
        assert!(i.ask_first);
        assert_eq!(settings_count(&i.args), 1, "{:?}", i.args);
        let settings = settings_of(&i.args);
        assert_eq!(settings["disableAllHooks"], false);
        assert!(settings["hooks"]["PreToolUse"].is_array());
        assert_eq!(settings["sandbox"], sandbox);
        assert_eq!(
            settings["env"],
            serde_json::Value::Object(crate::ollama::settings_env("qwen3:4b"))
        );
        // Layout 2 too.
        let mut j2 = l2_job();
        j2.runtime = Some(RuntimeSpec::ollama());
        j2.model = Some("qwen3:4b".into());
        j2.ask_first = true;
        j2.boxed = true;
        let b = bot();
        let i = build_invocation_layout2(Layout2Input {
            job: &j2,
            task: "Do the round".into(),
            bot: &b,
            memory_dir: Path::new(MEM),
            context_file: Path::new(CTX),
            context_text: "",
            pin_settings: true,
            claude_block_via_file: true,
            ask_hook: Some(&h),
        });
        assert_eq!(settings_count(&i.args), 1, "{:?}", i.args);
        let settings = settings_of(&i.args);
        assert!(settings["hooks"].is_object() && settings["sandbox"].is_object());
        assert_eq!(settings["env"]["CLAUDE_CODE_SUBAGENT_MODEL"], "qwen3:4b");
    }

    #[test]
    fn local_layout2_and_upkeep_have_settings_env() {
        let b = local_bot("qwen3:4b");
        let mut j = l2_job();
        j.runtime = None;
        j.model = None;
        let expected = serde_json::Value::Object(crate::ollama::settings_env("qwen3:4b"));
        let i = l2(&j, &b, "MEMORY BLOCK", true, true);
        assert!(i.pinned_settings);
        assert!(i
            .args
            .windows(3)
            .any(|w| w[0] == "--setting-sources" && w[1].is_empty()));
        assert!(i.args.windows(2).any(|w| w == ["--model", "qwen3:4b"]));
        assert_eq!(settings_count(&i.args), 1);
        assert_eq!(settings_of(&i.args)["env"], expected);
        assert_eq!(&i.args[i.args.len() - 2..], ["-p", "Do the round"]);
        let work = Path::new("/data/kronbots/b/consolidations/c/work");
        let u = build_upkeep_invocation(&b, UpkeepKind::Sleep, work, "do it", Some("qwen3:4b"));
        assert_eq!(u.spec, RuntimeSpec::ollama());
        assert_eq!(u.model.as_deref(), Some("qwen3:4b"));
        assert_eq!(
            &u.args[..3],
            ["--strict-mcp-config", "--setting-sources", ""]
        );
        assert_eq!(settings_count(&u.args), 1);
        assert_eq!(settings_of(&u.args)["env"], expected);
        assert_eq!(&u.args[u.args.len() - 2..], ["-p", "do it"]);
    }

    #[test]
    fn subscription_args_unchanged() {
        // The goldens above hold the exact args; here: a subscription run
        // carries its spec and model and never gets a settings env.
        let i = build_invocation(&job(), "t".into(), Some(&bot()), None);
        assert_eq!(i.spec, RuntimeSpec::claude());
        assert_eq!(i.model.as_deref(), Some("sonnet"));
        assert_eq!(settings_count(&i.args), 0);
        let u = build_upkeep_invocation(&bot(), UpkeepKind::Sleep, Path::new("/w"), "x", None);
        assert_eq!(u.spec, RuntimeSpec::claude());
        assert_eq!(u.model, None);
        assert_eq!(settings_count(&u.args), 0);
        let l = l2(&l2_job(), &bot(), "", true, true);
        assert_eq!(settings_count(&l.args), 0);
    }

    #[test]
    fn claude_job_under_local_bot_is_subscription() {
        let b = local_bot("qwen3:4b");
        let mut j = job();
        j.model = None;
        j.runtime = Some(RuntimeSpec::claude());
        let i = build_invocation(&j, "t".into(), Some(&b), None);
        assert_eq!(i.spec, RuntimeSpec::claude());
        assert_eq!(i.model, None);
        assert_eq!(settings_count(&i.args), 0, "{:?}", i.args);
        assert!(
            !i.args.iter().any(|a| a.contains("qwen3:4b")),
            "{:?}",
            i.args
        );
        // Null: same as the Kronbot, so local with the bot's model.
        j.runtime = None;
        let i = build_invocation(&j, "t".into(), Some(&b), None);
        assert_eq!(i.spec, RuntimeSpec::ollama());
        assert!(i.args.windows(2).any(|w| w == ["--model", "qwen3:4b"]));
        assert_eq!(settings_count(&i.args), 1);
    }

    #[test]
    fn bot_model_not_used_across_local_and_subscription() {
        // Subscription bot, local job without a model: no "opus" on Ollama.
        let mut b = bot();
        b.default_model = Some("opus".into());
        let mut j = job();
        j.model = None;
        j.runtime = Some(RuntimeSpec::ollama());
        let i = build_invocation(&j, "t".into(), Some(&b), None);
        assert_eq!(i.model, None);
        assert!(!i.args.iter().any(|a| a.contains("opus")), "{:?}", i.args);
        let mut l = l2_job();
        l.model = None;
        l.runtime = Some(RuntimeSpec::ollama());
        let i = l2(&l, &b, "", false, true);
        assert_eq!(i.model, None);
        assert!(!i.args.iter().any(|a| a.contains("opus")), "{:?}", i.args);
        // Local bot, subscription job: the Ollama model stays off the CLI.
        let b = local_bot("qwen3:4b");
        l.runtime = Some(RuntimeSpec::claude());
        let i = l2(&l, &b, "", false, true);
        assert_eq!(i.model, None);
        assert!(
            !i.args.iter().any(|a| a.contains("qwen3:4b")),
            "{:?}",
            i.args
        );
    }

    #[cfg(not(feature = "codex"))]
    #[test]
    fn unsupported_specs_build_claude_shape_without_the_feature() {
        for kind in [
            RuntimeKind::Codex,
            RuntimeKind::Retired(crate::runtime::RetiredRuntime::Gemini),
        ] {
            let i = build_invocation(&runtime_job(kind), "t".into(), None, None);
            assert_eq!(i.program, "claude");
            assert_eq!(i.runtime, kind);
            assert_eq!(i.spec.kind, kind);
            assert!(crate::runtime::runtime_support(&i.spec).is_err());
            assert!(!i.ignored_tools);
        }
    }
}
