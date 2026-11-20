use crate::cli::JobDelete;
use crate::commands::resolve::job_by_ident;
use crate::exit::UsageError;
use crate::runtime::Runtime;
use kronloop_core::audit::job_events;

pub async fn run(rt: &Runtime, args: JobDelete) -> anyhow::Result<()> {
    if !args.yes {
        return Err(anyhow::Error::new(UsageError::new(
            "refusing to delete without --yes",
        )));
    }
    let j = job_by_ident(&rt.repo, &args.ident).await?;
    crate::memory_ops::refuse_bot_job_here(
        j.kronbot_id.as_deref(),
        None,
        "deleting a Kronbot's job",
    )?;
    let _ = rt.scheduler.uninstall(&j.id);
    rt.repo.soft_delete_job(&rt.dirs, &j.id).await?;
    job_events::emit_job_delete(&*rt.audit_sink, &j.id, &j.name, &rt.ctx);
    println!("deleted {}", j.id);
    Ok(())
}
