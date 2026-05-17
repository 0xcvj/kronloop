use crate::audit::event::{AuditError, AuditEvent, AuditResult};
use std::sync::Mutex;

pub trait AuditSink: Send + Sync {
    fn record(&self, event: AuditEvent) -> AuditResult<()>;
}

#[derive(Debug, Default)]
pub struct InMemoryAuditSink {
    inner: Mutex<Vec<AuditEvent>>,
}

impl InMemoryAuditSink {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn events(&self) -> Vec<AuditEvent> {
        self.inner.lock().unwrap().clone()
    }
}

impl AuditSink for InMemoryAuditSink {
    fn record(&self, event: AuditEvent) -> AuditResult<()> {
        self.inner
            .lock()
            .map_err(|e| AuditError::Sink(e.to_string()))?
            .push(event);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::event::AuditContext;

    fn sample_event() -> AuditEvent {
        AuditEvent {
            ts: chrono::Utc::now(),
            action: "get".into(),
            key_name: Some("FOO".into()),
            principal: "local".into(),
            context: AuditContext::Unknown,
            detail: None,
            success: true,
            error: None,
        }
    }

    #[test]
    fn in_memory_sink_records_events() {
        let sink = InMemoryAuditSink::new();
        sink.record(sample_event()).unwrap();
        sink.record(sample_event()).unwrap();
        assert_eq!(sink.events().len(), 2);
    }
}
