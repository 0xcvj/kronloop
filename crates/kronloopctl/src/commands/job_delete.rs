use crate::cli::JobDelete;
use crate::commands::resolve::job_by_ident;
use crate::exit::UsageError;
use crate::runtime::Runtime;
use kronloop_core::audit::job_events;

pub async fn run(rt: &Runtime, args: JobDelete, json: bool) -> anyhow::Result<()> {
    if !args.yes {
        return Err(anyhow::Error::new(UsageError::new(
            "refusing to delete without --yes",
        )));
    }
    crate::memory_ops::refuse_here("deleting a job")?;
    let j = job_by_ident(&rt.repo, &args.ident).await?;
    let _ = rt.scheduler.uninstall(&j.id);
    rt.repo.soft_delete_job(&rt.dirs, &j.id).await?;
    job_events::emit_job_delete(&*rt.audit_sink, &j.id, &j.name, &rt.ctx);
    if json {
        println!(
            "{}",
            serde_json::json!({ "id": j.id, "name": j.name, "deleted": true })
        );
    } else {
        println!("deleted {}", j.id);
    }
    Ok(())
}
