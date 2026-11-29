use crate::cli::JobUpdate;
use crate::commands::resolve::job_by_ident;
use crate::exit::UsageError;
use crate::runtime::Runtime;
use kronloop_core::audit::job_events;
use kronloop_core::job::{EnvMode, JobPatch, MemoryAccess};
use std::collections::BTreeSet;

/// Fold the shared `--env-mode` / `--memory-access` flags into a patch. Used by
/// both the plain and the Kronbot-aware update paths so they cannot drift. clap
/// has already restricted the values, so an unknown string is unreachable.
pub(crate) fn apply_env_access(
    env_mode: Option<&str>,
    memory_access: Option<&str>,
    patch: &mut JobPatch,
    changed: &mut BTreeSet<&'static str>,
) {
    if let Some(mode) = env_mode {
        patch.env_mode = Some(if mode == "clean" {
            EnvMode::Clean
        } else {
            EnvMode::Inherit
        });
        changed.insert("env_mode");
    }
    if let Some(access) = memory_access {
        patch.memory_access = Some(if access == "read" {
            MemoryAccess::Read
        } else {
            MemoryAccess::Write
        });
        changed.insert("memory_access");
    }
}

/// The owner's Permissions choice as the three job fields it sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Permissions {
    pub ask_first: bool,
    pub boxed: bool,
    pub dangerously_skip_permissions: bool,
}

impl Permissions {
    /// `boxed` | `full` | `tools` | `skip` (clap has restricted the value).
    fn parse(value: &str) -> Self {
        let (ask_first, boxed, skip) = match value {
            "boxed" => (true, true, false),
            "full" => (true, false, false),
            "skip" => (false, false, true),
            _ => (false, false, false),
        };
        Self {
            ask_first,
            boxed,
            dangerously_skip_permissions: skip,
        }
    }

    /// `--permissions`, or its alias `--ask-first on|off`: `on` = `full`
    /// unless the job is already boxed, `off` = `tools`.
    pub(crate) fn from_flags(
        permissions: Option<&str>,
        ask_first: Option<&str>,
        already_boxed: bool,
    ) -> Option<Self> {
        let value = match (permissions, ask_first) {
            (Some(p), _) => p,
            (None, Some("on")) if already_boxed => "boxed",
            (None, Some("on")) => "full",
            (None, Some(_)) => "tools",
            (None, None) => return None,
        };
        Some(Self::parse(value))
    }

    /// The owner-facing name, as in the editor.
    pub(crate) fn label(job: &kronloop_core::job::Job) -> &'static str {
        if job.dangerously_skip_permissions {
            "Skip all checks"
        } else if job.boxed {
            "Boxed, ask first"
        } else if job.ask_first {
            "Full access, ask first"
        } else {
            "Tool list"
        }
    }
}

/// Fold `--permissions` (or `--ask-first`) into a patch. The store refuses
/// a choice the job can't have, with the reason (e.g. Claude Code only).
pub(crate) fn apply_permissions(
    permissions: Option<&str>,
    ask_first: Option<&str>,
    current: &kronloop_core::job::Job,
    patch: &mut JobPatch,
    changed: &mut BTreeSet<&'static str>,
) {
    let Some(p) = Permissions::from_flags(permissions, ask_first, current.boxed) else {
        return;
    };
    patch.ask_first = Some(p.ask_first);
    patch.boxed = Some(p.boxed);
    patch.dangerously_skip_permissions = Some(p.dangerously_skip_permissions);
    changed.insert("ask_first");
    if p.boxed != current.boxed {
        changed.insert("boxed");
    }
    if p.dangerously_skip_permissions != current.dangerously_skip_permissions {
        changed.insert("dangerously_skip_permissions");
    }
}

/// `--folders a,b` as the list to store; `none` clears it.
pub(crate) fn folders_list(folders: Option<Vec<String>>) -> Option<Vec<String>> {
    folders.map(|list| {
        if list.len() == 1 && list[0] == "none" {
            Vec::new()
        } else {
            list
        }
    })
}

/// Fold `--folders` into a patch. The store checks every folder.
pub(crate) fn apply_folders(
    folders: Option<Vec<String>>,
    patch: &mut JobPatch,
    changed: &mut BTreeSet<&'static str>,
) {
    if let Some(list) = folders_list(folders) {
        patch.box_folders = Some(list);
        changed.insert("box_folders");
    }
}

/// `--secrets A,B` as the list to store; `none` clears it. Every name gets
/// the same check as a secret write (`secrets::validate_name`); repeats are
/// dropped, the order is kept.
pub(crate) fn secrets_list(secrets: Option<&str>) -> anyhow::Result<Option<Vec<String>>> {
    let Some(raw) = secrets else {
        return Ok(None);
    };
    if raw.trim() == "none" {
        return Ok(Some(Vec::new()));
    }
    let mut names: Vec<String> = Vec::new();
    for name in raw.split(',').map(str::trim) {
        kronloop_core::secrets::validate_name(name).map_err(|e| {
            anyhow::Error::new(UsageError::new(format!(
                "--secrets: every name must be non-empty ({e}); use `none` to clear the list"
            )))
        })?;
        if !names.iter().any(|n| n == name) {
            names.push(name.to_string());
        }
    }
    Ok(Some(names))
}

/// Fold `--secrets` into a patch.
pub(crate) fn apply_secrets(
    secrets: Option<&str>,
    patch: &mut JobPatch,
    changed: &mut BTreeSet<&'static str>,
) -> anyhow::Result<()> {
    if let Some(list) = secrets_list(secrets)? {
        patch.secret_keys = Some(list);
        changed.insert("secret_keys");
    }
    Ok(())
}

pub async fn run(rt: &Runtime, args: JobUpdate, json: bool) -> anyhow::Result<()> {
    crate::memory_ops::refuse_here("changing a job")?;
    let j = job_by_ident(&rt.repo, &args.ident).await?;
    let mut changed: BTreeSet<&'static str> = BTreeSet::new();
    let mut patch = JobPatch::default();

    let assigned_bot = match args.kronbot.as_deref() {
        Some("none") => None,
        Some(slug) => Some(rt.repo.get_kronbot(slug).await?),
        None => match j.kronbot_id.as_deref() {
            Some(id) => rt.repo.get_kronbot(id).await.ok(),
            None => None,
        },
    };
    let inherited_runtime = assigned_bot
        .as_ref()
        .and_then(|b| b.default_runtime.as_ref());
    if let Some(choice) = super::kronbot_settings::runtime_patch(
        &args.runtime,
        j.runtime.as_ref().or(inherited_runtime),
    )? {
        // NULL inherits a bot's runtime; the choice keeps an explicit
        // subscription when the bot runs something else.
        patch.runtime = Some(choice.for_job(inherited_runtime));
        changed.insert("runtime");
    }
    if args.kronbot.is_some() {
        patch.kronbot_id = Some(assigned_bot.map(|bot| bot.id));
        changed.insert("kronbot_id");
    }
    if let Some(name) = args.name {
        patch.name = Some(name);
        changed.insert("name");
    }
    if let Some(cron) = args.cron {
        patch.cron = Some(cron);
        changed.insert("cron");
    }
    if let Some(file) = args.prompt_file {
        patch.prompt_body = Some(std::fs::read_to_string(&file)?);
        changed.insert("prompt_body");
    }
    if let Some(m) = args.model {
        patch.model = Some(Some(m));
        changed.insert("model");
    }
    if let Some(c) = args.cwd {
        patch.cwd = Some(Some(c.to_string_lossy().into_owned()));
        changed.insert("cwd");
    }
    if let Some(t) = args.timeout_sec {
        patch.timeout_sec = Some(t);
        changed.insert("timeout_sec");
    }
    apply_env_access(
        args.env_mode.as_deref(),
        args.memory_access.as_deref(),
        &mut patch,
        &mut changed,
    );
    apply_permissions(
        args.permissions.as_deref(),
        args.ask_first.as_deref(),
        &j,
        &mut patch,
        &mut changed,
    );
    apply_folders(args.folders, &mut patch, &mut changed);
    apply_secrets(args.secrets.as_deref(), &mut patch, &mut changed)?;

    if changed.is_empty() {
        return Err(anyhow::Error::new(UsageError::new("no fields to update")));
    }

    let updated = rt.repo.update_job(&rt.dirs, &j.id, patch).await?;

    // If enabled, reinstall to pick up the new cron/prompt.
    if updated.enabled {
        let _ = rt.scheduler.uninstall(&updated.id);
        rt.scheduler.install(&updated, &rt.runner_path)?;
    }

    super::memory_common::warn_collisions(rt, &updated.id).await;

    let fields: Vec<&str> = changed.iter().copied().collect();
    job_events::emit_job_update(&*rt.audit_sink, &updated.id, &fields, &rt.ctx);
    job_events::emit_allow_list_change_if_changed(
        &*rt.audit_sink,
        &updated.id,
        &j.secret_keys,
        &updated.secret_keys,
        &rt.ctx,
    );

    if json {
        let shown = super::secret_env::for_output(rt, &updated).await?;
        println!("{}", serde_json::to_string(&shown)?);
    } else {
        println!("updated {} (fields: {})", updated.id, fields.join(","));
    }
    Ok(())
}
