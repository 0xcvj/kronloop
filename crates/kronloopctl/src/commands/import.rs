//! `kronloopctl import`: jobs and Kronbots from an `export` file.
//!
//! Kronbots first (through the `kronbot create` code, memory through the
//! manual-revision path), then jobs (through the `job add` path). Jobs
//! arrive disabled unless `--enable`. A clash is skipped, never overwritten;
//! paths are not rewritten. Exit 0 = everything imported, 1 = something
//! was skipped.
use super::transfer::{self, ExportFile, ExportJob, ExportKronbot};
use crate::cli::ImportArgs;
use crate::exit::UsageError;
use crate::runtime::{Runtime, SchedulerInstaller};
use kronloop_core::audit::{job_events, kronbot_events, AuditContext, AuditEvent};
use kronloop_core::job::{JobKind, JobPatch, MemoryAccess, NewJob};
use kronloop_core::job_install::{create_job_with_schedule, set_run_once_hook};
use kronloop_core::kronbot::NewKronbot;
use kronloop_core::secrets::{self, SecretState};
use std::collections::{BTreeMap, BTreeSet};

fn usage(message: String) -> anyhow::Error {
    anyhow::Error::new(UsageError::new(message))
}

/// Read and check the file: `format` and `version` first, then the rest.
fn read_file(path: &std::path::Path) -> anyhow::Result<ExportFile> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| anyhow::anyhow!("reading {}: {e}", path.display()))?;
    let value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| usage(format!("{} is not an export file: {e}", path.display())))?;
    let format = value.get("format").and_then(|v| v.as_str());
    if format != Some(transfer::FORMAT) {
        return Err(usage(format!(
            "{} is not a Kronloop export file (format {:?}, expected \"{}\")",
            path.display(),
            format.unwrap_or("missing"),
            transfer::FORMAT
        )));
    }
    let version = value.get("version").and_then(|v| v.as_u64());
    if version != Some(u64::from(transfer::VERSION)) {
        return Err(usage(format!(
            "{}: export version {} is not supported here (this Kronloop reads version {})",
            path.display(),
            version.map_or("missing".to_string(), |v| v.to_string()),
            transfer::VERSION
        )));
    }
    serde_json::from_value(value)
        .map_err(|e| usage(format!("{}: broken export file: {e}", path.display())))
}

/// Where a job's Kronbot comes from on this machine.
enum BotPlan {
    /// Created from the file (or, in a dry run, would be): its id here.
    FromFile(Option<String>),
    /// Already here and not in the file: its id.
    Here(String),
}

pub async fn run(rt: &Runtime, args: ImportArgs) -> anyhow::Result<()> {
    let file = read_file(&args.file)?;
    if !args.dry_run {
        crate::memory_ops::refuse_here("importing jobs")?;
    }
    let dry = args.dry_run;
    let mut skipped = 0usize;
    let mut out: Vec<String> = Vec::new();

    let exported_day = kronloop_core::memory::localtime::day_of(file.exported_at * 1000)
        .map_or_else(|| file.exported_at.to_string(), |d| d.to_string());
    let from = if file.source.host.is_empty() {
        "another machine".to_string()
    } else {
        file.source.host.clone()
    };
    if dry {
        out.push("dry run: nothing was changed".into());
    }
    out.push(format!(
        "importing from {from} ({}), exported {exported_day} by Kronloop {}",
        file.source.os, file.kronloop
    ));
    let here_tz = transfer::local_timezone();
    if !file.source.timezone.is_empty() && file.source.timezone != here_tz {
        out.push(format!(
            "warning: the jobs were exported in time zone {}; this machine uses {here_tz}. \
             Schedules follow this machine's zone, so jobs fire at {here_tz} times.",
            file.source.timezone
        ));
    }
    let here_home = transfer::home();
    let home_differs = !file.source.home.is_empty() && file.source.home != here_home;
    if home_differs {
        out.push(format!(
            "note: paths are not rewritten; the file came from home {}, this home is {here_home}",
            file.source.home
        ));
    }

    // Kronbots.
    out.push(String::new());
    out.push("Kronbots".into());
    if file.kronbots.is_empty() {
        out.push("  (none in the file)".into());
    }
    let mut from_file: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut unavailable: BTreeSet<String> = BTreeSet::new();
    for bot in &file.kronbots {
        if rt.repo.get_kronbot(&bot.slug).await.is_ok() {
            out.push(format!(
                "  skipped  {}: a Kronbot with this slug already exists here (not overwritten)",
                bot.slug
            ));
            unavailable.insert(bot.slug.clone());
            skipped += 1;
            continue;
        }
        if dry {
            out.push(format!("  would create {} ({})", bot.slug, bot.name));
            from_file.insert(bot.slug.clone(), None);
            continue;
        }
        match create_bot(rt, bot, &from, &exported_day).await {
            Ok((id, slug, revision)) => {
                let memory = match revision {
                    Some(r) => format!("; memory: one manual revision {r}"),
                    None => String::new(),
                };
                if slug == bot.slug {
                    out.push(format!("  created  {slug} ({}){memory}", bot.name));
                } else {
                    out.push(format!(
                        "  created  {slug} ({}){memory}; its slug was {} in the file, its jobs use {slug}",
                        bot.name, bot.slug
                    ));
                }
                from_file.insert(bot.slug.clone(), Some(id));
            }
            Err(e) => {
                out.push(format!("  skipped  {}: {e:#}", bot.slug));
                unavailable.insert(bot.slug.clone());
                skipped += 1;
            }
        }
    }

    // Jobs.
    let backend = secrets::open_backend(&rt.repo, &rt.dirs).await;
    let installer = SchedulerInstaller(rt.scheduler.as_ref());
    let mut imported: Vec<String> = Vec::new();
    out.push(String::new());
    out.push("Jobs".into());
    if file.jobs.is_empty() {
        out.push("  (none in the file)".into());
    }
    for job in &file.jobs {
        if job.kind != JobKind::User {
            out.push(format!(
                "  skipped  {}: a system job; these are not imported",
                job.name
            ));
            skipped += 1;
            continue;
        }
        if rt.repo.get_job_by_name(&job.name).await?.is_some() {
            out.push(format!(
                "  skipped  {}: a job with this name already exists here (not overwritten)",
                job.name
            ));
            skipped += 1;
            continue;
        }
        let plan = match job.kronbot.as_deref() {
            None => None,
            Some(slug) if unavailable.contains(slug) => {
                out.push(format!(
                    "  skipped  {}: its Kronbot {slug} was not imported",
                    job.name
                ));
                skipped += 1;
                continue;
            }
            Some(slug) => match from_file.get(slug) {
                Some(id) => Some(BotPlan::FromFile(id.clone())),
                None => match rt.repo.get_kronbot(slug).await {
                    Ok(b) => Some(BotPlan::Here(b.id)),
                    Err(_) => {
                        out.push(format!(
                            "  skipped  {}: its Kronbot {slug} is neither in the file nor on this machine",
                            job.name
                        ));
                        skipped += 1;
                        continue;
                    }
                },
            },
        };
        let bot_id = match &plan {
            Some(BotPlan::FromFile(id)) => id.clone(),
            Some(BotPlan::Here(id)) => Some(id.clone()),
            None => None,
        };
        if dry {
            out.push(format!(
                "  would import {} ({})",
                job.name,
                if args.enable { "enabled" } else { "disabled" }
            ));
        } else {
            match create_job(rt, &installer, job, bot_id, args.enable).await {
                Ok(()) => {
                    out.push(format!(
                        "  imported {} ({})",
                        job.name,
                        if args.enable { "enabled" } else { "disabled" }
                    ));
                    imported.push(job.name.clone());
                }
                Err(e) => {
                    out.push(format!("  skipped  {}: {e:#}", job.name));
                    skipped += 1;
                    continue;
                }
            }
        }
        // The checklist for this job.
        let mut names: Vec<String> = job.secret_keys.clone();
        if let Some(bot) = job
            .kronbot
            .as_deref()
            .and_then(|s| file.kronbots.iter().find(|b| b.slug == s))
        {
            for name in &bot.default_secret_keys {
                if !names.contains(name) {
                    names.push(name.clone());
                }
            }
        } else if let Some(BotPlan::Here(id)) = &plan {
            if let Ok(b) = rt.repo.get_kronbot(id).await {
                for name in b.default_secret_keys {
                    if !names.contains(&name) {
                        names.push(name);
                    }
                }
            }
        }
        match &backend {
            Ok(store) => {
                for (name, state) in secrets::secret_states(&**store, &names, &rt.ctx) {
                    match state {
                        SecretState::Set => {}
                        SecretState::Missing => out.push(format!(
                            "    - missing secret {name}: kronloopctl secret set {name}"
                        )),
                        other => out.push(format!(
                            "    - secret {name} can't be checked ({}): kronloopctl secret list",
                            other.text()
                        )),
                    }
                }
            }
            Err(e) if !names.is_empty() => out.push(format!(
                "    - secrets {} can't be checked: {e}",
                names.join(", ")
            )),
            Err(_) => {}
        }
        for reference in &job.references {
            if std::fs::symlink_metadata(transfer::expand(reference)).is_err() {
                out.push(format!("    - path not found here: {reference}"));
            }
        }
        if home_differs && !job.references.is_empty() {
            out.push(format!(
                "    - note: its paths are as they were under {}; they are not rewritten",
                file.source.home
            ));
        }
    }

    out.push(String::new());
    if !args.enable && (!imported.is_empty() || (dry && !file.jobs.is_empty())) {
        out.push(
            "Imported jobs are disabled, so nothing runs on two machines at once. \
             Enable each with `kronloopctl job enable <name>`."
                .into(),
        );
    }
    out.push(
        "Not copied: ~/.claude (Claude Code settings, MCP servers, skills) and your own \
         scripts. Copy them to this machine if the jobs need them."
            .into(),
    );
    if skipped > 0 {
        out.push(format!(
            "{skipped} item{} skipped; see above.",
            if skipped == 1 { "" } else { "s" }
        ));
    }
    for line in &out {
        println!("{line}");
    }
    if skipped > 0 {
        std::process::exit(1);
    }
    Ok(())
}

/// Create one Kronbot through the `kronbot create` code, and its memory
/// through the manual-revision path. Returns (id, slug here, revision id).
async fn create_bot(
    rt: &Runtime,
    bot: &ExportKronbot,
    from: &str,
    exported_day: &str,
) -> anyhow::Result<(String, String, Option<String>)> {
    let policy = kronloop_core::memory::trust::TrustPolicy::parse(&bot.trust_policy)
        .ok_or_else(|| usage(format!("unknown trust policy {:?}", bot.trust_policy)))?;
    for name in &bot.default_secret_keys {
        secrets::validate_name(name)?;
    }
    let b = rt
        .repo
        .create_kronbot(
            &rt.dirs,
            NewKronbot {
                name: bot.name.clone(),
                role: bot.role.clone(),
                instructions: bot.instructions.clone(),
                working_style: bot.working_style.clone(),
                default_runtime: bot.default_runtime.clone(),
                default_model: bot.default_model.clone(),
                default_tools: bot.default_tools.clone(),
                default_secret_keys: bot.default_secret_keys.clone(),
                default_cwd: bot.default_cwd.clone(),
                memory_enabled: Some(bot.memory_enabled),
                memory_char_limit: Some(bot.memory_char_limit),
            },
        )
        .await?;
    rt.repo.set_trust_policy(&b.id, policy).await?;
    kronbot_events::emit_kronbot_create(&*rt.audit_sink, &b, &rt.ctx);
    let mut revision = None;
    if !bot.memory.is_empty() {
        if let Some(r) = rt
            .repo
            .write_memory_manual(&rt.dirs, &b.id, &bot.memory)
            .await?
        {
            kronbot_events::emit_kronbot_memory_set(&*rt.audit_sink, &b.id, &r.id, &rt.ctx);
            revision = Some(r.id);
        }
    }
    emit_import_note(
        rt,
        &b.id,
        &bot.slug,
        revision.as_deref(),
        from,
        exported_day,
    );
    Ok((b.id, b.slug, revision))
}

/// The "imported from <host> <date>" note, next to the manual revision.
fn emit_import_note(
    rt: &Runtime,
    bot_id: &str,
    source_slug: &str,
    revision_id: Option<&str>,
    from: &str,
    exported_day: &str,
) {
    let mut detail = serde_json::json!({
        "kronbot_id": bot_id,
        "extra": {
            "note": format!("imported from {from} {exported_day}"),
            "source_slug": source_slug,
            "revision_id": revision_id,
        },
    });
    if let AuditContext::Cli { agent } = &rt.ctx {
        detail["cli_agent"] = serde_json::Value::String(agent.clone());
    }
    let event = AuditEvent {
        ts: chrono::Utc::now(),
        action: "kronbot_import".into(),
        key_name: None,
        principal: "local".into(),
        context: rt.ctx.clone(),
        detail: Some(detail),
        success: true,
        error: None,
    };
    if let Err(e) = rt.audit_sink.record(event) {
        tracing::warn!(error = %e, "kronbot_import audit emit failed");
    }
}

/// Create one job through the `job add` path: validation, a new prompt file,
/// the scheduler unit when enabled, the audit row.
async fn create_job(
    rt: &Runtime,
    installer: &SchedulerInstaller<'_>,
    job: &ExportJob,
    kronbot_id: Option<String>,
    enable: bool,
) -> anyhow::Result<()> {
    for name in &job.secret_keys {
        secrets::validate_name(name)?;
    }
    let new = NewJob {
        env_mode: Some(job.env_mode),
        name: job.name.clone(),
        cron: job.cron.clone(),
        prompt_body: job.prompt.clone(),
        enabled: enable,
        model: job.model.clone(),
        cwd: job.cwd.clone(),
        allowed_tools: job.allowed_tools.clone(),
        mcp: job.mcp.clone(),
        env: job.env.clone(),
        timeout_sec: Some(job.timeout_sec),
        dangerously_skip_permissions: job.dangerously_skip_permissions,
        post_run_hook: job.post_run_hook.clone(),
        secret_keys: job.secret_keys.clone(),
        run_once: job.run_once,
        kronbot_id,
        runtime: job.runtime.clone(),
        ask_first: Some(job.ask_first),
        boxed: Some(job.boxed),
        box_folders: Some(job.box_folders.clone()),
    };
    let mut created =
        create_job_with_schedule(&rt.repo, &rt.dirs, new, installer, &rt.runner_path).await?;
    if job.memory_access != MemoryAccess::Write {
        created = rt
            .repo
            .update_job(
                &rt.dirs,
                &created.id,
                JobPatch {
                    memory_access: Some(job.memory_access),
                    ..Default::default()
                },
            )
            .await?;
    }
    if job.run_once {
        // The old wrapper names the old machine's job; write this one's.
        created = set_run_once_hook(&rt.repo, &rt.dirs, &created.id, &rt.kronloopctl_path).await?;
    }
    job_events::emit_job_create(&*rt.audit_sink, &created.id, &created.name, &rt.ctx);
    Ok(())
}
