use crate::cli::JobToggle;
use crate::commands::resolve::job_by_ident;
use crate::runtime::Runtime;
use kronloop_core::audit::job_events;
use kronloop_core::job::JobPatch;

pub async fn enable(rt: &Runtime, args: JobToggle) -> anyhow::Result<()> {
    let j = job_by_ident(&rt.repo, &args.ident).await?;
    crate::memory_ops::refuse_bot_job_here(
        j.kronbot_id.as_deref(),
        None,
        "changing a Kronbot's job",
    )?;
    if j.enabled {
        job_events::emit_job_enable(&*rt.audit_sink, &j.id, &rt.ctx);
        println!("job {} already enabled", j.id);
        return Ok(());
    }
    rt.scheduler.install(&j, &rt.runner_path)?;
    let updated = rt
        .repo
        .update_job(
            &rt.dirs,
            &j.id,
            JobPatch {
                enabled: Some(true),
                ..Default::default()
            },
        )
        .await?;
    job_events::emit_job_enable(&*rt.audit_sink, &updated.id, &rt.ctx);
    println!("enabled {}", updated.id);
    Ok(())
}

pub async fn disable(rt: &Runtime, args: JobToggle) -> anyhow::Result<()> {
    let j = job_by_ident(&rt.repo, &args.ident).await?;
    crate::memory_ops::refuse_bot_job_here(
        j.kronbot_id.as_deref(),
        None,
        "changing a Kronbot's job",
    )?;
    // Best-effort uninstall: ignore errors so we can disable a job whose timer
    // was already removed (e.g. after a run_once fire).
    let _ = rt.scheduler.uninstall(&j.id);
    let updated = rt
        .repo
        .update_job(
            &rt.dirs,
            &j.id,
            JobPatch {
                enabled: Some(false),
                ..Default::default()
            },
        )
        .await?;
    job_events::emit_job_disable(&*rt.audit_sink, &updated.id, &rt.ctx);
    println!("disabled {}", updated.id);
    Ok(())
}
