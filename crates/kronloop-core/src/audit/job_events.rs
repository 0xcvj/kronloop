use crate::audit::event::{AuditContext, AuditEvent};
use crate::audit::sink::AuditSink;

pub fn emit_job_create(sink: &dyn AuditSink, job_id: &str, name: &str, ctx: &AuditContext) {
    emit(
        sink,
        "job_create",
        job_id,
        ctx,
        serde_json::json!({ "name": name }),
    );
}

pub fn emit_job_update(
    sink: &dyn AuditSink,
    job_id: &str,
    changed_fields: &[&str],
    ctx: &AuditContext,
) {
    emit(
        sink,
        "job_update",
        job_id,
        ctx,
        serde_json::json!({ "fields": changed_fields }),
    );
}

pub fn emit_job_enable(sink: &dyn AuditSink, job_id: &str, ctx: &AuditContext) {
    emit(sink, "job_enable", job_id, ctx, serde_json::Value::Null);
}

pub fn emit_job_disable(sink: &dyn AuditSink, job_id: &str, ctx: &AuditContext) {
    emit(sink, "job_disable", job_id, ctx, serde_json::Value::Null);
}

pub fn emit_job_delete(sink: &dyn AuditSink, job_id: &str, name: &str, ctx: &AuditContext) {
    emit(
        sink,
        "job_delete",
        job_id,
        ctx,
        serde_json::json!({ "name": name }),
    );
}

pub fn emit_job_run_manual(sink: &dyn AuditSink, job_id: &str, name: &str, ctx: &AuditContext) {
    emit(
        sink,
        "job_run_manual",
        job_id,
        ctx,
        serde_json::json!({ "name": name }),
    );
}

/// A reconcile pass found this job's scheduler unit drifted (stale runner
/// path, missing file, …) and rewrote it.
pub fn emit_job_reconcile_repair(
    sink: &dyn AuditSink,
    job_id: &str,
    name: &str,
    ctx: &AuditContext,
) {
    emit(
        sink,
        "job_reconcile_repair",
        job_id,
        ctx,
        serde_json::json!({ "name": name }),
    );
}

/// A reconcile pass found the job's unit in a failed state with no run row
/// covering it and synthesized a failed run (exec-layer failure backfill).
pub fn emit_run_backfill_exec_failure(
    sink: &dyn AuditSink,
    job_id: &str,
    run_id: &str,
    exit_code: i32,
    ctx: &AuditContext,
) {
    emit(
        sink,
        "run_backfill_exec_failure",
        job_id,
        ctx,
        serde_json::json!({ "run_id": run_id, "exit_code": exit_code }),
    );
}

/// A reconcile pass found this run still open (`ended_at IS NULL`) while its
/// scheduler unit was no longer active, and closed it as interrupted: the
/// runner was killed before recording completion (e.g. machine suspended or
/// rebooted mid-run).
pub fn emit_run_reap_interrupted(
    sink: &dyn AuditSink,
    job_id: &str,
    run_id: &str,
    unit: &str,
    ctx: &AuditContext,
) {
    emit(
        sink,
        "run_reap_interrupted",
        job_id,
        ctx,
        serde_json::json!({ "run_id": run_id, "unit": unit }),
    );
}

/// A job's secret list (`secret_keys`) changed: one `allow_list_change` row
/// with the old and new names, never values. Nothing when they are equal.
/// Written the same way from the desktop app (`UiEdit`) and from kronloopctl
/// (`Cli { agent }`, which adds `cli_agent` to the detail).
pub fn emit_allow_list_change_if_changed(
    sink: &dyn AuditSink,
    job_id: &str,
    old: &[String],
    new: &[String],
    ctx: &AuditContext,
) {
    if old == new {
        return;
    }
    let mut detail = serde_json::json!({
        "job_id": job_id,
        "old": old,
        "new": new,
    });
    if let AuditContext::Cli { agent } = ctx {
        detail["cli_agent"] = serde_json::Value::String(agent.clone());
    }
    let event = AuditEvent {
        ts: chrono::Utc::now(),
        action: "allow_list_change".into(),
        key_name: None,
        principal: "local".into(),
        context: ctx.clone(),
        detail: Some(detail),
        success: true,
        error: None,
    };
    if let Err(e) = sink.record(event) {
        tracing::warn!(error = %e, "allow_list_change audit emit failed");
    }
}

/// Build the `AuditEvent`, layer the cli_agent (when applicable), record it.
/// Logs at warn level if the sink fails — never panics or propagates.
fn emit(
    sink: &dyn AuditSink,
    action: &str,
    job_id: &str,
    ctx: &AuditContext,
    extra: serde_json::Value,
) {
    let mut detail = serde_json::json!({ "job_id": job_id, "extra": extra });
    if let AuditContext::Cli { agent } = ctx {
        detail["cli_agent"] = serde_json::Value::String(agent.clone());
    }
    let event = AuditEvent {
        ts: chrono::Utc::now(),
        action: action.into(),
        key_name: None,
        principal: "local".into(),
        context: ctx.clone(),
        detail: Some(detail),
        success: true,
        error: None,
    };
    if let Err(e) = sink.record(event) {
        tracing::warn!(error = %e, "job audit emit failed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::InMemoryAuditSink;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn allow_list_change_from_the_cli_names_the_agent() {
        let sink = InMemoryAuditSink::new();
        let ctx = AuditContext::Cli {
            agent: "claude-code".into(),
        };
        emit_allow_list_change_if_changed(
            &sink,
            "job-1",
            &names(&["A"]),
            &names(&["A", "B"]),
            &ctx,
        );
        let events = sink.events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].action, "allow_list_change");
        assert!(
            matches!(&events[0].context, AuditContext::Cli { agent } if agent == "claude-code")
        );
        assert!(events[0].key_name.is_none());
        let detail = events[0].detail.as_ref().unwrap();
        assert_eq!(detail["job_id"], "job-1");
        assert_eq!(detail["old"], serde_json::json!(["A"]));
        assert_eq!(detail["new"], serde_json::json!(["A", "B"]));
        assert_eq!(detail["cli_agent"], "claude-code");
    }

    #[test]
    fn allow_list_change_from_the_app_has_no_agent() {
        let sink = InMemoryAuditSink::new();
        let ctx = AuditContext::UiEdit {
            session_id: uuid::Uuid::new_v4(),
        };
        emit_allow_list_change_if_changed(&sink, "job-1", &[], &names(&["A"]), &ctx);
        let events = sink.events();
        assert_eq!(events.len(), 1);
        let detail = events[0].detail.as_ref().unwrap();
        assert_eq!(
            detail,
            &serde_json::json!({ "job_id": "job-1", "old": [], "new": ["A"] })
        );
    }

    #[test]
    fn allow_list_change_writes_nothing_when_unchanged() {
        let sink = InMemoryAuditSink::new();
        emit_allow_list_change_if_changed(
            &sink,
            "job-1",
            &names(&["A"]),
            &names(&["A"]),
            &AuditContext::Cli { agent: "x".into() },
        );
        assert!(sink.events().is_empty());
    }
}
