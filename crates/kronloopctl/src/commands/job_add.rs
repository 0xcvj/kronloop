use crate::cli::JobAdd;
use crate::runtime::{Runtime, SchedulerInstaller};
use kronloop_core::audit::job_events;
use kronloop_core::job::NewJob;
use kronloop_core::job_install::{create_job_with_schedule, set_run_once_hook};
use std::io::Read;

pub async fn run(rt: &Runtime, args: JobAdd, json: bool) -> anyhow::Result<()> {
    crate::memory_ops::refuse_here("adding a job")?;
    // A new job has no Kronbot, so `null` is the subscription.
    let runtime = super::kronbot_settings::runtime_patch(&args.runtime, None)?
        .and_then(|choice| choice.for_job(None));
    // The runtime is saved after the job (below): check a local model now so a
    // refused job is not created at all.
    if let Some(spec) = &runtime {
        kronloop_core::runtime::validate_local_model(spec, args.model.as_deref())?;
    }
    let permissions = super::job_update::Permissions::from_flags(
        args.permissions.as_deref(),
        args.ask_first.as_deref(),
        false,
    );
    if let Some(p) = permissions {
        // The runtime is set after the job is saved (below), so check the
        // choice first: a refused job must not be created at all.
        let kind = runtime
            .as_ref()
            .map_or(kronloop_core::runtime::RuntimeKind::Claude, |spec| {
                spec.kind
            });
        kronloop_core::schema::check_boxed(p.boxed, p.ask_first, kind)?;
        kronloop_core::schema::check_ask_first(p.ask_first, p.dangerously_skip_permissions, kind)?;
    }
    let secret_keys = super::job_update::secrets_list(args.secrets.as_deref())?.unwrap_or_default();
    let prompt_body = read_prompt(&args.prompt_file)?;
    let new = NewJob {
        env_mode: None,
        name: args.name.clone(),
        cron: args.cron.clone(),
        prompt_body,
        enabled: args.enabled,
        run_once: args.once,
        model: args.model,
        cwd: args.cwd.map(|p| p.to_string_lossy().into_owned()),
        allowed_tools: if args.allowed_tool.is_empty() {
            None
        } else {
            Some(args.allowed_tool)
        },
        mcp: None,
        env: None,
        timeout_sec: args.timeout_sec,
        dangerously_skip_permissions: permissions.is_some_and(|p| p.dangerously_skip_permissions),
        post_run_hook: None,
        secret_keys,
        kronbot_id: None,
        runtime: None,
        ask_first: permissions.map(|p| p.ask_first),
        boxed: permissions.map(|p| p.boxed),
        box_folders: super::job_update::folders_list(args.folders),
    };

    let installer = SchedulerInstaller(rt.scheduler.as_ref());
    let mut job =
        create_job_with_schedule(&rt.repo, &rt.dirs, new, &installer, &rt.runner_path).await?;

    if let Some(runtime) = runtime.map(Some) {
        job = rt
            .repo
            .update_job(
                &rt.dirs,
                &job.id,
                kronloop_core::job::JobPatch {
                    runtime: Some(runtime),
                    ..Default::default()
                },
            )
            .await?;
    }

    if args.once {
        job = set_run_once_hook(&rt.repo, &rt.dirs, &job.id, &rt.kronloopctl_path).await?;
    }

    super::memory_common::warn_collisions(rt, &job.id).await;

    job_events::emit_job_create(&*rt.audit_sink, &job.id, &job.name, &rt.ctx);
    job_events::emit_allow_list_change_if_changed(
        &*rt.audit_sink,
        &job.id,
        &[],
        &job.secret_keys,
        &rt.ctx,
    );

    if json {
        let v = serde_json::json!({
            "id": job.id,
            "name": job.name,
            "cron": job.cron,
            "enabled": job.enabled,
            "run_once": job.run_once,
        });
        println!("{}", serde_json::to_string(&v)?);
    } else {
        println!(
            "created job {} ({}) cron=\"{}\" enabled={} run_once={}",
            job.id, job.name, job.cron, job.enabled, job.run_once,
        );
    }
    Ok(())
}

fn read_prompt(path: &std::path::Path) -> anyhow::Result<String> {
    if path.as_os_str() == "-" {
        let mut buf = String::new();
        std::io::stdin().read_to_string(&mut buf)?;
        Ok(buf)
    } else {
        Ok(std::fs::read_to_string(path)?)
    }
}
