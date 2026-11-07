use crate::cli::JobUpdate;
use crate::commands::resolve::job_by_ident;
use crate::exit::UsageError;
use crate::runtime::Runtime;
use kronloop_core::audit::job_events;
use kronloop_core::job::JobPatch;
use std::collections::BTreeSet;

pub async fn run(rt: &Runtime, args: JobUpdate, json: bool) -> anyhow::Result<()> {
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
    if let Some(runtime) = super::kronbot_settings::runtime_patch(
        &args.runtime,
        j.runtime.as_ref().or(inherited_runtime),
    )? {
        // NULL inherits a bot's runtime. Keep an explicit Claude choice when needed.
        patch.runtime = Some(
            if runtime.is_none()
                && inherited_runtime
                    .is_some_and(|s| s.kind != kronloop_core::runtime::RuntimeKind::Claude)
            {
                Some(kronloop_core::runtime::RuntimeSpec {
                    kind: kronloop_core::runtime::RuntimeKind::Claude,
                    codex_profile: None,
                    local_provider: None,
                })
            } else {
                runtime
            },
        );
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

    if changed.is_empty() {
        return Err(anyhow::Error::new(UsageError::new("no fields to update")));
    }

    let updated = rt.repo.update_job(&rt.dirs, &j.id, patch).await?;

    // If enabled, reinstall to pick up the new cron/prompt.
    if updated.enabled {
        let _ = rt.scheduler.uninstall(&updated.id);
        rt.scheduler.install(&updated, &rt.runner_path)?;
    }

    let fields: Vec<&str> = changed.iter().copied().collect();
    job_events::emit_job_update(&*rt.audit_sink, &updated.id, &fields, &rt.ctx);

    if json {
        println!("{}", serde_json::to_string(&updated)?);
    } else {
        println!("updated {} (fields: {})", updated.id, fields.join(","));
    }
    Ok(())
}
