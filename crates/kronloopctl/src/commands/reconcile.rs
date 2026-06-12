use crate::runtime::Runtime;
use kronloop_core::audit::job_events;

/// `kronloopctl reconcile` — self-heal drifted scheduler units and surface
/// exec-layer failures (e.g. `203/EXEC` after a binary rename) as failed runs.
///
/// Note on runner paths: units are re-rendered against the runner resolved by
/// *this* process (sibling `kronloop-run`, then the cargo target fallback).
/// Run the installed `kronloopctl` — not a dev-target build — when repairing a
/// production install, so `ExecStart=` points at `/usr/bin/kronloop-run`.
pub async fn run(rt: &Runtime, json: bool) -> anyhow::Result<()> {
    let jobs = rt.repo.list_jobs(false).await?;
    let report = rt.scheduler.reconcile(&jobs, &rt.runner_path)?;

    for r in &report.repaired {
        job_events::emit_job_reconcile_repair(&*rt.audit_sink, &r.job_uuid, &r.name, &rt.ctx);
    }

    let mut backfilled: Vec<serde_json::Value> = Vec::new();
    for f in &report.failed_units {
        let reason = format!(
            "systemd reported failure for unit {}: Result={} ExecMainStatus={}. \
             No run row covered this invocation, so it was backfilled by \
             `kronloopctl reconcile` (runner likely failed before starting, \
             e.g. 203/EXEC).",
            f.unit, f.result, f.exit_code
        );
        match rt
            .repo
            .backfill_exec_failure_run(
                &rt.dirs,
                &f.job_uuid,
                f.exit_code,
                f.started_at_ms,
                f.exited_at_ms,
                &reason,
            )
            .await
        {
            Ok(Some(run)) => {
                job_events::emit_run_backfill_exec_failure(
                    &*rt.audit_sink,
                    &f.job_uuid,
                    &run.id,
                    f.exit_code,
                    &rt.ctx,
                );
                backfilled.push(serde_json::json!({
                    "job": f.name,
                    "run_id": run.id,
                    "exit_code": f.exit_code,
                }));
            }
            Ok(None) => {} // already covered by a real run row
            Err(e) => {
                tracing::warn!(job = %f.name, error = %e, "exec-failure backfill failed");
            }
        }
    }

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "repaired": report.repaired,
                "backfilled_runs": backfilled,
                "errors": report.errors,
            }))?
        );
        return Ok(());
    }

    if report.repaired.is_empty() {
        println!("all scheduler units up to date");
    } else {
        for r in &report.repaired {
            println!("repaired {} ({})", r.name, r.job_uuid);
        }
    }
    for b in &backfilled {
        println!(
            "backfilled failed run {} for {} (exit {})",
            b["run_id"].as_str().unwrap_or("?"),
            b["job"].as_str().unwrap_or("?"),
            b["exit_code"]
        );
    }
    for e in &report.errors {
        eprintln!("warning: {} ({}): {}", e.name, e.job_uuid, e.message);
    }
    Ok(())
}
