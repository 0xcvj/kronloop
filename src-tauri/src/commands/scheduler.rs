use crate::commands::jobs::ApiError;
use crate::state::AppState;
use kronloop_scheduler::InstalledEntry;

#[tauri::command]
pub async fn install_job(state: tauri::State<'_, AppState>, id: String) -> Result<(), ApiError> {
    let job = state.repo.get_job(&id).await?;
    state
        .scheduler
        .install(&job, &state.runner_path)
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })
}
#[tauri::command]
pub async fn uninstall_job(state: tauri::State<'_, AppState>, id: String) -> Result<(), ApiError> {
    state
        .scheduler
        .uninstall(&id)
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })
}
#[tauri::command]
pub async fn list_installed(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<InstalledEntry>, ApiError> {
    state.scheduler.list().map_err(|e| ApiError::Internal {
        message: e.to_string(),
    })
}
#[tauri::command]
pub async fn repair_entries(state: tauri::State<'_, AppState>) -> Result<u64, ApiError> {
    reconcile_all(state.inner()).await
}

/// Drift-aware reconcile for every enabled job: re-render each scheduler unit
/// with the currently-resolved runner path and rewrite only those whose
/// on-disk content differs (covers both rows-without-units and the
/// renamed-runner-binary incident where stale `ExecStart=` lines failed every
/// fire with 203/EXEC). Also backfills failed run rows for exec-layer
/// failures the runner never recorded. Returns the number of repaired units.
/// Used by both the Settings → Repair button and the startup self-heal in `lib.rs`.
pub async fn reconcile_all(state: &AppState) -> Result<u64, ApiError> {
    let jobs = state.repo.list_jobs(false).await?;
    let report = state
        .scheduler
        .reconcile(&jobs, &state.runner_path)
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })?;

    let ctx = kronloop_core::audit::AuditContext::UiEdit {
        session_id: state.session_id,
    };
    for r in &report.repaired {
        kronloop_core::audit::job_events::emit_job_reconcile_repair(
            &*state.audit_sink,
            &r.job_uuid,
            &r.name,
            &ctx,
        );
    }
    for u in &report.untranslatable {
        tracing::warn!(
            job = %u.name,
            cron = %u.cron,
            "reconcile: job is enabled but NOT scheduled — {}; fix the cron expression or the job will never fire",
            u.message
        );
    }
    for e in &report.errors {
        tracing::warn!(job = %e.name, "reconcile: {}", e.message);
    }

    // Backfill is best-effort: a failed backfill must not fail the repair.
    for f in &report.failed_units {
        let reason = format!(
            "systemd reported failure for unit {}: Result={} ExecMainStatus={}. \
             No run row covered this invocation, so it was backfilled by the \
             GUI reconcile (runner likely failed before starting, e.g. 203/EXEC).",
            f.unit, f.result, f.exit_code
        );
        match state
            .repo
            .backfill_exec_failure_run(
                &state.dirs,
                &f.job_uuid,
                f.exit_code,
                f.started_at_ms,
                f.exited_at_ms,
                &reason,
            )
            .await
        {
            Ok(Some(run)) => {
                kronloop_core::audit::job_events::emit_run_backfill_exec_failure(
                    &*state.audit_sink,
                    &f.job_uuid,
                    &run.id,
                    f.exit_code,
                    &ctx,
                );
                tracing::info!(job = %f.name, run_id = %run.id, "backfilled exec-layer failure run");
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
    // active — or whose job is unknown — are left untouched. Best-effort,
    // like the backfill above.
    let inactive: Vec<(String, String)> = report
        .inactive_units
        .iter()
        .map(|u| {
            (
                u.job_uuid.clone(),
                format!(
                    "run interrupted: unit {} is {} but this run never recorded \
                     completion (runner likely killed by suspend/shutdown mid-run); \
                     closed by the GUI reconcile.",
                    u.unit, u.active_state
                ),
            )
        })
        .collect();
    match state.repo.reap_interrupted_runs(&inactive).await {
        Ok(closed) => {
            for run in &closed {
                let Some(job_id) = run.job_id.as_deref() else {
                    continue;
                };
                let unit = report
                    .inactive_units
                    .iter()
                    .find(|u| u.job_uuid == job_id)
                    .map(|u| u.unit.as_str())
                    .unwrap_or("?");
                kronloop_core::audit::job_events::emit_run_reap_interrupted(
                    &*state.audit_sink,
                    job_id,
                    &run.id,
                    unit,
                    &ctx,
                );
                tracing::info!(job_id = %job_id, run_id = %run.id, unit, "closed interrupted run (unit no longer active)");
            }
        }
        Err(e) => {
            tracing::warn!(error = %e, "interrupted-run reap failed");
        }
    }

    Ok(report.repaired.len() as u64)
}
