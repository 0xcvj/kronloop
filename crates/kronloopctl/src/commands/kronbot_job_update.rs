// Kronbot-aware update adapter; the existing job command stays lane-owned.
use crate::cli::JobUpdate;
use crate::commands::resolve::job_by_ident;
use crate::exit::UsageError;
use crate::runtime::Runtime;
use kronloop_core::audit::job_events;
use kronloop_core::job::JobPatch;
use std::collections::BTreeSet;

pub async fn run(rt: &Runtime, args: JobUpdate, json: bool) -> anyhow::Result<()> {
    crate::memory_ops::refuse_here("changing a job")?;
    let j = job_by_ident(&rt.repo, &args.ident).await?;
    let mut changed: BTreeSet<&'static str> = BTreeSet::new();
    let mut patch = JobPatch::default();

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

    if let Some(slug) = &args.kronbot {
        patch.kronbot_id = Some(if slug == "none" {
            None
        } else {
            Some(rt.repo.get_kronbot(slug).await?.id)
        });
        changed.insert("kronbot_id");
    }
    super::job_update::apply_env_access(
        args.env_mode.as_deref(),
        args.memory_access.as_deref(),
        &mut patch,
        &mut changed,
    );
    super::job_update::apply_permissions(
        args.permissions.as_deref(),
        args.ask_first.as_deref(),
        &j,
        &mut patch,
        &mut changed,
    );
    super::job_update::apply_folders(args.folders, &mut patch, &mut changed);
    super::job_update::apply_secrets(args.secrets.as_deref(), &mut patch, &mut changed)?;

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
