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

use crate::audit::event::AuditContext;
use sqlx::SqlitePool;

pub struct SqliteAuditSink {
    pool: SqlitePool,
}

impl SqliteAuditSink {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }
}

impl AuditSink for SqliteAuditSink {
    fn record(&self, event: AuditEvent) -> AuditResult<()> {
        let pool = self.pool.clone();
        let detail_str = event.detail.as_ref().map(|v| v.to_string());
        let (job_id, run_id) = match &event.context {
            AuditContext::JobRun { job_id, run_id } => (Some(job_id.clone()), Some(run_id.clone())),
            AuditContext::SystemRun { run_id, .. } if !run_id.is_empty() => {
                (None, Some(run_id.clone()))
            }
            _ => (None, None),
        };
        let context_kind = event.context.kind_str().to_string();
        let ts = event.ts.timestamp_millis();
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                sqlx::query(
                    "INSERT INTO audit_log
                     (ts, action, key_name, principal, context_kind, job_id, run_id, detail, success, error)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                )
                .bind(ts)
                .bind(&event.action)
                .bind(&event.key_name)
                .bind(&event.principal)
                .bind(&context_kind)
                .bind(&job_id)
                .bind(&run_id)
                .bind(&detail_str)
                .bind(event.success as i32)
                .bind(&event.error)
                .execute(&pool)
                .await
                .map_err(|e| AuditError::Sink(e.to_string()))
            })
        })?;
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

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn sqlite_sink_persists_event() {
        let repo = crate::db::Repo::open_in_memory().await.unwrap();
        let sink = SqliteAuditSink::new(repo.pool.clone());
        sink.record(sample_event()).unwrap();
        let row: (String, String, i64) =
            sqlx::query_as("SELECT action, key_name, success FROM audit_log LIMIT 1")
                .fetch_one(&repo.pool)
                .await
                .unwrap();
        assert_eq!(row.0, "get");
        assert_eq!(row.1, "FOO");
        assert_eq!(row.2, 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn sqlite_sink_writes_system_run_id() {
        let repo = crate::db::Repo::open_in_memory().await.unwrap();
        let sink = SqliteAuditSink::new(repo.pool.clone());
        let mut event = sample_event();
        event.context = AuditContext::SystemRun {
            run_id: "sleep-run-1".into(),
            kronbot_id: Some("bot1".into()),
            trigger: "sleep".into(),
        };
        sink.record(event).unwrap();
        let row: (String, Option<String>, Option<String>) =
            sqlx::query_as("SELECT context_kind, job_id, run_id FROM audit_log LIMIT 1")
                .fetch_one(&repo.pool)
                .await
                .unwrap();
        assert_eq!(row.0, "system_run");
        assert_eq!(row.1, None);
        assert_eq!(row.2.as_deref(), Some("sleep-run-1"));
    }
}
