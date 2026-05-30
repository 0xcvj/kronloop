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
