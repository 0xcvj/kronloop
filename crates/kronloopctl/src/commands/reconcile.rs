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

    // Reap orphaned "running" runs: an open run row (`ended_at IS NULL`) whose
    // unit is in a settled state means kronloop-run was killed before writing
    // its completion (machine suspended/rebooted mid-run, common with
    // Persistent=true catch-up fires). Close it as interrupted so History
    // stops showing the job as running forever. Runs whose unit is still
    // active — or whose job is unknown — are left untouched.
    let inactive: Vec<(String, String)> = report
        .inactive_units
        .iter()
        .map(|u| {
            (
                u.job_uuid.clone(),
                format!(
                    "run interrupted: unit {} is {} but this run never recorded \
                     completion (runner likely killed by suspend/shutdown mid-run); \
                     closed by `kronloopctl reconcile`.",
                    u.unit, u.active_state
                ),
            )
        })
        .collect();
    let mut interrupted: Vec<serde_json::Value> = Vec::new();
    match rt.repo.reap_interrupted_runs(&inactive).await {
        Ok(closed) => {
            for run in &closed {
                let Some(job_id) = run.job_id.as_deref() else {
                    continue;
                };
                let observed = report.inactive_units.iter().find(|u| u.job_uuid == job_id);
                let unit = observed.map(|u| u.unit.as_str()).unwrap_or("?");
                job_events::emit_run_reap_interrupted(
                    &*rt.audit_sink,
                    job_id,
                    &run.id,
                    unit,
                    &rt.ctx,
                );
                interrupted.push(serde_json::json!({
                    "job": observed.map(|u| u.name.as_str()).unwrap_or("?"),
                    "run_id": run.id,
                    "unit": unit,
                }));
            }
        }
        Err(e) => {
            tracing::warn!(error = %e, "interrupted-run reap failed");
        }
    }

    // Open run rows the unit scan can't see (a disabled job has no unit; a
    // manual run never had one): close them when the job lock is free, which
    // proves no runner of that job is live. A held lock leaves the row alone.
    match lock_free_stale_runs(rt).await {
        Ok(closed) => {
            for (job_id, run_id) in closed {
                job_events::emit_run_reap_interrupted(
                    &*rt.audit_sink,
                    &job_id,
                    &run_id,
                    "none (job lock was free)",
                    &rt.ctx,
                );
                let name = jobs
                    .iter()
                    .find(|j| j.id == job_id)
                    .map(|j| j.name.as_str())
                    .unwrap_or("?");
                interrupted.push(serde_json::json!({
                    "job": name,
                    "run_id": run_id,
                    "unit": serde_json::Value::Null,
                }));
            }
        }
        Err(e) => {
            tracing::warn!(error = %e, "closing stale run rows failed");
        }
    }

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "repaired": report.repaired,
                "backfilled_runs": backfilled,
                "interrupted_runs": interrupted,
                "untranslatable": report.untranslatable,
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
    for i in &interrupted {
        println!(
            "closed interrupted run {} for {} ({})",
            i["run_id"].as_str().unwrap_or("?"),
            i["job"].as_str().unwrap_or("?"),
            if i["unit"].is_null() {
                "no runner holds the job lock"
            } else {
                "unit no longer active"
            },
        );
    }
    for u in &report.untranslatable {
        eprintln!(
            "warning: {} ({}) is enabled but NOT scheduled — {}; fix the cron \
             expression or the job will never fire",
            u.name, u.job_uuid, u.message
        );
    }
    for e in &report.errors {
        eprintln!("warning: {} ({}): {}", e.name, e.job_uuid, e.message);
    }
    Ok(())
}

/// `(job_id, run_id)` of every open plain run row closed because its job's
/// lock could be taken without waiting. The lock is held only while closing.
async fn lock_free_stale_runs(rt: &Runtime) -> anyhow::Result<Vec<(String, String)>> {
    let mut job_ids: Vec<String> = Vec::new();
    for run in rt.repo.list_open_runs().await? {
        if let Some(id) = run.job_id {
            if !job_ids.contains(&id) {
                job_ids.push(id);
            }
        }
    }
    let reason = format!(
        "{}; closed by `kronloopctl reconcile` (no runner held the job lock).",
        kronloop_core::run::STALE_RUN_REASON
    );
    let mut closed = Vec::new();
    for job_id in job_ids {
        let lock = match kronloop_run::lock::JobLock::try_acquire(&rt.dirs.lock_path(&job_id)) {
            Ok(Some(lock)) => lock,
            // Held: a runner may be live. Or the lock can't be opened: unsure.
            Ok(None) => continue,
            Err(e) => {
                tracing::warn!(job = %job_id, error = %e, "job lock check failed");
                continue;
            }
        };
        let runs = rt.repo.close_stale_job_runs(&job_id, &reason).await;
        drop(lock);
        for run in runs? {
            closed.push((job_id.clone(), run.id));
        }
    }
    Ok(closed)
}
