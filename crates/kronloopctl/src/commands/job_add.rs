use crate::cli::JobAdd;
use crate::runtime::{Runtime, SchedulerInstaller};
use kronloop_core::audit::job_events;
use kronloop_core::job::NewJob;
use kronloop_core::job_install::{create_job_with_schedule, set_run_once_hook};
use std::io::Read;

pub async fn run(rt: &Runtime, args: JobAdd, json: bool) -> anyhow::Result<()> {
    crate::memory_ops::refuse_here("adding a job")?;
    let runtime = super::kronbot_settings::runtime_patch(&args.runtime, None)?;
    let ask_first = args.ask_first.as_deref().map(|v| v == "on");
    if ask_first == Some(true) {
        // The runtime is set after the job is saved (below), so check the
        // pair first: a refused job must not be created at all.
        let kind = match &runtime {
            Some(Some(spec)) => spec.kind,
            _ => kronloop_core::runtime::RuntimeKind::Claude,
        };
        kronloop_core::schema::check_ask_first(true, false, kind)?;
    }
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
        dangerously_skip_permissions: false,
        post_run_hook: None,
        secret_keys: vec![],
        kronbot_id: None,
        runtime: None,
        ask_first,
        boxed: None,
        box_folders: None,
    };

    let installer = SchedulerInstaller(rt.scheduler.as_ref());
    let mut job =
        create_job_with_schedule(&rt.repo, &rt.dirs, new, &installer, &rt.runner_path).await?;

    if let Some(runtime) = runtime {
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
