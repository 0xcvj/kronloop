use crate::audit::event::{AuditContext, AuditEvent};
use crate::audit::sink::AuditSink;
use crate::secrets::{SecretBackend, SecretResult};
use std::sync::Arc;

pub struct AuditingBackend<B: SecretBackend> {
    inner: B,
    sink: Arc<dyn AuditSink>,
    known_names_lookup: Box<dyn Fn(&str) -> bool + Send + Sync>,
}

impl<B: SecretBackend> AuditingBackend<B> {
    pub fn new(
        inner: B,
        sink: Arc<dyn AuditSink>,
        known_names_lookup: Box<dyn Fn(&str) -> bool + Send + Sync>,
    ) -> Self {
        Self {
            inner,
            sink,
            known_names_lookup,
        }
    }

    fn emit(&self, mut event: AuditEvent) {
        // A CLI write names its `--agent`, as the job and Kronbot rows do.
        if let AuditContext::Cli { agent } = &event.context {
            let detail = event.detail.get_or_insert_with(|| serde_json::json!({}));
            if let Some(map) = detail.as_object_mut() {
                map.insert("cli_agent".into(), serde_json::Value::String(agent.clone()));
            }
        }
        if let Err(e) = self.sink.record(event) {
            tracing::warn!(error = %e, "audit log write failed");
        }
    }

    fn now() -> chrono::DateTime<chrono::Utc> {
        chrono::Utc::now()
    }
}

impl<B: SecretBackend> SecretBackend for AuditingBackend<B> {
    fn set_with_context(&self, name: &str, value: &str, ctx: &AuditContext) -> SecretResult<()> {
        let variant = if (self.known_names_lookup)(name) {
            "update"
        } else {
            "create"
        };
        let result = self.inner.set_with_context(name, value, ctx);
        let (success, error) = match &result {
            Ok(()) => (true, None),
            Err(e) => (false, Some(e.to_string())),
        };
        self.emit(AuditEvent {
            ts: Self::now(),
            action: "set".into(),
            key_name: Some(name.into()),
            principal: "local".into(),
            context: ctx.clone(),
            detail: Some(serde_json::json!({ "variant": variant })),
            success,
            error,
        });
        result
    }

    fn get_with_context(&self, name: &str, ctx: &AuditContext) -> SecretResult<Option<String>> {
        let result = self.inner.get_with_context(name, ctx);
        let (success, error, detail) = match &result {
            Ok(None) => (
                true,
                None,
                Some(serde_json::json!({ "result": "not_found" })),
            ),
            Ok(Some(_)) => (true, None, None),
            Err(e) => (false, Some(e.to_string()), None),
        };
        self.emit(AuditEvent {
            ts: Self::now(),
            action: "get".into(),
            key_name: Some(name.into()),
            principal: "local".into(),
            context: ctx.clone(),
            detail,
            success,
            error,
        });
        result
    }

    fn delete_with_context(&self, name: &str, ctx: &AuditContext) -> SecretResult<()> {
        let result = self.inner.delete_with_context(name, ctx);
        let (success, error) = match &result {
            Ok(()) => (true, None),
            Err(e) => (false, Some(e.to_string())),
        };
        self.emit(AuditEvent {
            ts: Self::now(),
            action: "delete".into(),
            key_name: Some(name.into()),
            principal: "local".into(),
            context: ctx.clone(),
            detail: None,
            success,
            error,
        });
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::sink::InMemoryAuditSink;
    use crate::secrets::{InMemoryBackend, SecretError};

    fn known_always_false() -> Box<dyn Fn(&str) -> bool + Send + Sync> {
        Box::new(|_| false)
    }

    fn known_set(known: Vec<&'static str>) -> Box<dyn Fn(&str) -> bool + Send + Sync> {
        Box::new(move |name| known.contains(&name))
    }

    #[test]
    fn get_emits_one_row_per_call() {
        let sink = Arc::new(InMemoryAuditSink::new());
        let backend =
            AuditingBackend::new(InMemoryBackend::new(), sink.clone(), known_always_false());
        backend
            .set_with_context("FOO", "v", &AuditContext::Unknown)
            .unwrap();
        let _ = backend
            .get_with_context("FOO", &AuditContext::Unknown)
            .unwrap();
        let events = sink.events();
        assert_eq!(events.len(), 2);
        assert_eq!(events[1].action, "get");
        assert_eq!(events[1].key_name.as_deref(), Some("FOO"));
        assert!(events[1].success);
    }

    #[test]
    fn get_missing_records_not_found_detail() {
        let sink = Arc::new(InMemoryAuditSink::new());
        let backend =
            AuditingBackend::new(InMemoryBackend::new(), sink.clone(), known_always_false());
        let _ = backend
            .get_with_context("MISSING", &AuditContext::Unknown)
            .unwrap();
        let events = sink.events();
        assert_eq!(events.len(), 1);
        assert!(events[0].success);
        assert_eq!(
            events[0].detail,
            Some(serde_json::json!({ "result": "not_found" }))
        );
    }

    #[test]
    fn set_create_vs_update_recorded_via_lookup() {
        let sink = Arc::new(InMemoryAuditSink::new());
        let backend = AuditingBackend::new(
            InMemoryBackend::new(),
            sink.clone(),
            known_set(vec!["EXISTS"]),
        );
        backend
            .set_with_context("NEW", "v", &AuditContext::Unknown)
            .unwrap();
        backend
            .set_with_context("EXISTS", "v", &AuditContext::Unknown)
            .unwrap();
        let events = sink.events();
        assert_eq!(
            events[0].detail,
            Some(serde_json::json!({ "variant": "create" }))
        );
        assert_eq!(
            events[1].detail,
            Some(serde_json::json!({ "variant": "update" }))
        );
    }

    #[test]
    fn backend_error_emits_failure_row_and_does_not_swallow() {
        struct Broken;
        impl SecretBackend for Broken {
            fn set_with_context(&self, _: &str, _: &str, _: &AuditContext) -> SecretResult<()> {
                Err(SecretError::Backend("boom".into()))
            }
            fn get_with_context(&self, _: &str, _: &AuditContext) -> SecretResult<Option<String>> {
                Err(SecretError::Backend("boom".into()))
            }
            fn delete_with_context(&self, _: &str, _: &AuditContext) -> SecretResult<()> {
                Err(SecretError::Backend("boom".into()))
            }
        }

        let sink = Arc::new(InMemoryAuditSink::new());
        let backend = AuditingBackend::new(Broken, sink.clone(), known_always_false());
        let result = backend.get_with_context("X", &AuditContext::Unknown);
        assert!(result.is_err());
        let events = sink.events();
        assert_eq!(events.len(), 1);
        assert!(!events[0].success);
        assert!(events[0].error.as_deref().unwrap().contains("boom"));
    }

    #[test]
    fn sink_failure_does_not_propagate() {
        struct FailingSink;
        impl AuditSink for FailingSink {
            fn record(&self, _: AuditEvent) -> crate::audit::event::AuditResult<()> {
                Err(crate::audit::event::AuditError::Sink("nope".into()))
            }
        }
        let backend = AuditingBackend::new(
            InMemoryBackend::new(),
            Arc::new(FailingSink),
            known_always_false(),
        );
        // Should succeed because sink failure is logged not propagated.
        backend
            .set_with_context("K", "v", &AuditContext::Unknown)
            .unwrap();
        assert_eq!(
            backend
                .get_with_context("K", &AuditContext::Unknown)
                .unwrap()
                .as_deref(),
            Some("v")
        );
    }
}
