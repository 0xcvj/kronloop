use crate::cli::JobToggle;
use crate::commands::resolve::job_by_ident;
use crate::runtime::Runtime;
use kronloop_core::audit::job_events;
use kronloop_core::job::JobPatch;

pub async fn enable(rt: &Runtime, args: JobToggle, json: bool) -> anyhow::Result<()> {
    crate::memory_ops::refuse_here("changing a job")?;
    let j = job_by_ident(&rt.repo, &args.ident).await?;
    if j.enabled {
        job_events::emit_job_enable(&*rt.audit_sink, &j.id, &rt.ctx);
        print_toggle(json, &j.id, &j.name, true, false, || {
            format!("job {} already enabled", j.id)
        });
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
    print_toggle(json, &updated.id, &updated.name, true, true, || {
        format!("enabled {}", updated.id)
    });
    Ok(())
}

pub async fn disable(rt: &Runtime, args: JobToggle, json: bool) -> anyhow::Result<()> {
    crate::memory_ops::refuse_here("changing a job")?;
    let j = job_by_ident(&rt.repo, &args.ident).await?;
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
    print_toggle(json, &updated.id, &updated.name, false, j.enabled, || {
        format!("disabled {}", updated.id)
    });
    Ok(())
}

/// `{"id", "name", "enabled", "changed"}` with `--json`, else the text line.
fn print_toggle(
    json: bool,
    id: &str,
    name: &str,
    enabled: bool,
    changed: bool,
    text: impl FnOnce() -> String,
) {
    if json {
        println!(
            "{}",
            serde_json::json!({ "id": id, "name": name, "enabled": enabled, "changed": changed })
        );
    } else {
        println!("{}", text());
    }
}
