use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum AuditError {
    #[error("sink error: {0}")]
    Sink(String),
}

pub type AuditResult<T> = Result<T, AuditError>;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AuditContext {
    JobRun {
        job_id: String,
        run_id: String,
    },
    SystemRun {
        run_id: String,
        kronbot_id: Option<String>,
        trigger: String,
    },
    UiReveal {
        session_id: Uuid,
    },
    UiEdit {
        session_id: Uuid,
    },
    Import {
        source: String,
    },
    Cli {
        agent: String,
    },
    Approval,
    Template,
    Unknown,
}

impl AuditContext {
    pub fn kind_str(&self) -> &'static str {
        match self {
            AuditContext::JobRun { .. } => "job_run",
            AuditContext::SystemRun { .. } => "system_run",
            AuditContext::UiReveal { .. } => "ui_reveal",
            AuditContext::UiEdit { .. } => "ui_edit",
            AuditContext::Import { .. } => "import",
            AuditContext::Cli { .. } => "cli",
            AuditContext::Approval => "approval",
            AuditContext::Template => "template",
            AuditContext::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone)]
pub struct AuditEvent {
    pub ts: chrono::DateTime<chrono::Utc>,
    pub action: String,
    pub key_name: Option<String>,
    pub principal: String,
    pub context: AuditContext,
    pub detail: Option<serde_json::Value>,
    pub success: bool,
    pub error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_run_context_serialises() {
        for bot in [serde_json::json!("bot"), serde_json::Value::Null] {
            let value = serde_json::json!({"kind": "system_run", "run_id": "run",
                "kronbot_id": bot, "trigger": "consolidation"});
            let context: AuditContext = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(context.kind_str(), "system_run");
            assert_eq!(serde_json::to_value(context).unwrap(), value);
        }
    }

    #[test]
    fn context_kind_str_matches_schema_text() {
        assert_eq!(AuditContext::Unknown.kind_str(), "unknown");
        let s = Uuid::new_v4();
        assert_eq!(
            AuditContext::UiReveal { session_id: s }.kind_str(),
            "ui_reveal"
        );
        assert_eq!(AuditContext::UiEdit { session_id: s }.kind_str(), "ui_edit");
        assert_eq!(
            AuditContext::JobRun {
                job_id: "j".into(),
                run_id: "r".into()
            }
            .kind_str(),
            "job_run"
        );
        assert_eq!(
            AuditContext::Import { source: "x".into() }.kind_str(),
            "import"
        );
    }

    #[test]
    fn cli_context_kind_str() {
        assert_eq!(
            AuditContext::Cli {
                agent: "claude-code".into()
            }
            .kind_str(),
            "cli"
        );
    }
}
