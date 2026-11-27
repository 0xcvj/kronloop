//! Audit rows for owner changes to a Kronbot, written the same way from the
//! desktop app (`UiEdit`) and from kronloopctl (`Cli { agent }`).
//! Rows name the changed fields only: never memory text, instructions or
//! secret values.
use crate::audit::event::{AuditContext, AuditEvent};
use crate::audit::sink::AuditSink;
use crate::kronbot::Kronbot;

pub fn emit_kronbot_create(sink: &dyn AuditSink, bot: &Kronbot, ctx: &AuditContext) {
    emit(
        sink,
        "kronbot_create",
        &bot.id,
        ctx,
        serde_json::json!({ "name": bot.name, "slug": bot.slug }),
    );
}

/// One row naming the settings that changed; nothing when none did.
pub fn emit_kronbot_update(
    sink: &dyn AuditSink,
    before: &Kronbot,
    after: &Kronbot,
    ctx: &AuditContext,
) {
    emit_kronbot_fields(sink, &after.id, &changed_fields(before, after), ctx);
}

/// One `kronbot_update` row naming `fields`; nothing when the list is empty.
/// For settings kept outside [`Kronbot`] (`memory_trust_policy`), merged with
/// [`changed_fields`] by the caller so one change gives one row.
pub fn emit_kronbot_fields(
    sink: &dyn AuditSink,
    bot_id: &str,
    fields: &[&'static str],
    ctx: &AuditContext,
) {
    if fields.is_empty() {
        return;
    }
    emit(
        sink,
        "kronbot_update",
        bot_id,
        ctx,
        serde_json::json!({ "fields": fields }),
    );
}

pub fn emit_kronbot_delete(sink: &dyn AuditSink, bot: &Kronbot, ctx: &AuditContext) {
    emit(
        sink,
        "kronbot_delete",
        &bot.id,
        ctx,
        serde_json::json!({ "name": bot.name, "slug": bot.slug }),
    );
}

/// The owner replaced MEMORY.md (layout 1); `revision_id` is the manual revision.
pub fn emit_kronbot_memory_set(
    sink: &dyn AuditSink,
    bot_id: &str,
    revision_id: &str,
    ctx: &AuditContext,
) {
    emit(
        sink,
        "kronbot_memory_set",
        bot_id,
        ctx,
        serde_json::json!({ "revision_id": revision_id }),
    );
}

/// The owner restored MEMORY.md (layout 1) to `target_revision_id`.
pub fn emit_kronbot_memory_revert(
    sink: &dyn AuditSink,
    bot_id: &str,
    revision_id: &str,
    target_revision_id: &str,
    ctx: &AuditContext,
) {
    emit(
        sink,
        "kronbot_memory_revert",
        bot_id,
        ctx,
        serde_json::json!({ "revision_id": revision_id, "target_revision_id": target_revision_id }),
    );
}

/// Names of the owner settings that differ (bookkeeping columns left out).
pub fn changed_fields(before: &Kronbot, after: &Kronbot) -> Vec<&'static str> {
    let mut fields = Vec::new();
    let mut check = |name: &'static str, differs: bool| {
        if differs {
            fields.push(name);
        }
    };
    check("name", before.name != after.name);
    check("role", before.role != after.role);
    check("instructions", before.instructions != after.instructions);
    check("working_style", before.working_style != after.working_style);
    check("avatar_color", before.avatar_color != after.avatar_color);
    check(
        "default_runtime",
        before.default_runtime != after.default_runtime,
    );
    check("default_model", before.default_model != after.default_model);
    check("default_tools", before.default_tools != after.default_tools);
    check(
        "default_secret_keys",
        before.default_secret_keys != after.default_secret_keys,
    );
    check("default_cwd", before.default_cwd != after.default_cwd);
    check(
        "memory_enabled",
        before.memory_enabled != after.memory_enabled,
    );
    check(
        "memory_char_limit",
        before.memory_char_limit != after.memory_char_limit,
    );
    fields
}

/// Build the event, add the cli_agent when there is one, record it. A sink
/// failure is logged and never fails the change itself.
fn emit(
    sink: &dyn AuditSink,
    action: &str,
    bot_id: &str,
    ctx: &AuditContext,
    extra: serde_json::Value,
) {
    let mut detail = serde_json::json!({ "kronbot_id": bot_id, "extra": extra });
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
        tracing::warn!(error = %e, "kronbot audit emit failed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::InMemoryAuditSink;

    fn bot() -> Kronbot {
        Kronbot {
            id: "b1".into(),
            name: "Writer".into(),
            slug: "writer".into(),
            role: "r".into(),
            instructions: "i".into(),
            working_style: "w".into(),
            avatar_color: "#000000".into(),
            default_runtime: None,
            default_model: None,
            default_tools: None,
            default_secret_keys: vec![],
            default_cwd: None,
            memory_enabled: true,
            memory_char_limit: 4000,
            memory_layout: 1,
            quarantined_at: None,
            quarantine_reason: None,
            identity_hash: None,
            deleted_at: None,
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn kronbot_update_names_fields_never_values() {
        let sink = InMemoryAuditSink::new();
        let before = bot();
        let mut after = bot();
        after.default_secret_keys = vec!["SECRET_TOKEN".into()];
        after.default_model = Some("haiku".into());
        after.updated_at = 5;
        let ctx = AuditContext::Cli { agent: "a".into() };
        emit_kronbot_update(&sink, &before, &before, &ctx);
        assert!(sink.events().is_empty(), "no row when nothing changed");
        emit_kronbot_update(&sink, &before, &after, &ctx);
        let events = sink.events();
        assert_eq!(events.len(), 1);
        let detail = events[0].detail.clone().unwrap();
        assert_eq!(events[0].action, "kronbot_update");
        assert_eq!(detail["kronbot_id"], "b1");
        assert_eq!(detail["cli_agent"], "a");
        assert_eq!(
            detail["extra"]["fields"],
            serde_json::json!(["default_model", "default_secret_keys"])
        );
        assert!(!detail.to_string().contains("SECRET_TOKEN"));
    }

    #[test]
    fn desktop_rows_use_ui_edit_context() {
        let sink = InMemoryAuditSink::new();
        let ctx = AuditContext::UiEdit {
            session_id: uuid::Uuid::new_v4(),
        };
        emit_kronbot_create(&sink, &bot(), &ctx);
        emit_kronbot_delete(&sink, &bot(), &ctx);
        emit_kronbot_memory_set(&sink, "b1", "r1", &ctx);
        emit_kronbot_memory_revert(&sink, "b1", "r2", "r1", &ctx);
        let events = sink.events();
        let actions: Vec<&str> = events.iter().map(|e| e.action.as_str()).collect();
        assert_eq!(
            actions,
            [
                "kronbot_create",
                "kronbot_delete",
                "kronbot_memory_set",
                "kronbot_memory_revert"
            ]
        );
        for e in &events {
            assert_eq!(e.context.kind_str(), "ui_edit");
            let detail = e.detail.clone().unwrap();
            assert_eq!(detail["kronbot_id"], "b1");
            assert!(detail.get("cli_agent").is_none());
        }
    }
}
