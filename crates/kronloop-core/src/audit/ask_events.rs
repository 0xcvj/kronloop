//! Audit rows for "ask first" decisions: one `ask.decided` row per request
//! that leaves `pending`, written in the same transaction as the decision.
//! Rows name the request, rule, run, decision and who decided: never the
//! tool input itself.

/// Context kind for the person or part of Kronloop that decided.
fn context_kind(by: &str) -> &'static str {
    match by {
        "app" | "notification" => "ui_edit",
        "cli" => "cli",
        _ => "system_run",
    }
}

pub async fn record_ask_decided(
    conn: &mut sqlx::SqliteConnection,
    request_id: &str,
    rule_key: &str,
    run_id: &str,
    decision: &str,
    by: &str,
    ts: i64,
) -> Result<(), sqlx::Error> {
    let detail = serde_json::json!({
        "request_id": request_id,
        "rule_key": rule_key,
        "run_id": run_id,
        "decision": decision,
        "by": by,
    });
    sqlx::query(
        "INSERT INTO audit_log (ts, action, principal, context_kind, run_id, detail, success) \
         VALUES (?, 'ask.decided', 'local', ?, ?, ?, 1)",
    )
    .bind(ts)
    .bind(context_kind(by))
    .bind(run_id)
    .bind(detail.to_string())
    .execute(conn)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deciders_map_to_context_kinds() {
        assert_eq!(context_kind("app"), "ui_edit");
        assert_eq!(context_kind("notification"), "ui_edit");
        assert_eq!(context_kind("cli"), "cli");
        assert_eq!(context_kind("timeout"), "system_run");
        assert_eq!(context_kind("stop"), "system_run");
    }
}
