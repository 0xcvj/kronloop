# Secret-Access Audit Log Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Append-only audit log capturing every secret read/write/delete and per-job allow-list change, surfaced via a Settings → Audit Log page.

**Architecture:** Decorator-pattern `AuditingBackend<B>` wraps the existing `SecretBackend` trait so logging is enforced at the type level. Events land in a new `audit_log` table via a small `AuditSink` trait (`InMemoryAuditSink` for tests, `SqliteAuditSink` for prod). Allow-list edits emit directly to the sink because they aren't backend ops.

**Tech Stack:** Rust (`tokio`, `sqlx`, `tracing`, `uuid`, `keyring`), Tauri 2, React + TypeScript + TanStack Query, vitest for the frontend, `cargo test` for Rust.

**Spec:** `docs/superpowers/specs/2026-05-17-secret-audit-log-design.md`

---

## File Structure

**New files:**
- `crates/relay-core/migrations/0006_audit_log.sql` — schema migration
- `crates/relay-core/src/audit/mod.rs` — module entry
- `crates/relay-core/src/audit/event.rs` — `AuditContext` enum, `AuditEvent` struct, `AuditError`
- `crates/relay-core/src/audit/sink.rs` — `AuditSink` trait, `InMemoryAuditSink`, `SqliteAuditSink`
- `crates/relay-core/src/audit/decorator.rs` — `AuditingBackend<B>`
- `src-tauri/src/commands/audit.rs` — `list_audit_events` Tauri command
- `src/routes/AuditLog.tsx` — Settings page
- `src/components/AuditEventRow.tsx` — single-row component
- `scripts/check-no-unknown-context.sh` — CI smell check

**Modified files:**
- `crates/relay-core/src/lib.rs` — add `pub mod audit;`
- `crates/relay-core/src/secrets.rs` — `SecretBackend` gains `_with_context` methods + default shims
- `crates/kronloop-run/src/main.rs` — `inject_secrets` takes `AuditContext`
- `src-tauri/src/state.rs` — `AppState` gains `audit_sink`, `session_id`; `secrets` becomes `AuditingBackend`
- `src-tauri/src/commands/secrets.rs` — call sites construct context
- `src-tauri/src/commands/jobs.rs` — save_job emits `allow_list_change`
- `src-tauri/src/commands/mod.rs` — `pub mod audit;`
- `src-tauri/src/lib.rs` — register `list_audit_events` in `invoke_handler`
- `src/App.tsx` (or routing file) — add `/settings/audit-log` route + sidebar link
- `.github/workflows/ci.yml` — invoke the smell-check script

---

## Task 1: Schema migration

**Files:**
- Create: `crates/relay-core/migrations/0006_audit_log.sql`
- Test: `crates/relay-core/src/db.rs` (existing migration-test pattern)

- [ ] **Step 1: Write the failing test**

Add to `crates/relay-core/src/db.rs` in the `#[cfg(test)] mod tests` block:

```rust
#[tokio::test]
async fn audit_log_table_exists_after_migration() {
    let repo = Repo::open_memory().await.unwrap();
    let row: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM audit_log")
        .fetch_one(repo.pool())
        .await
        .expect("audit_log table should exist after migrations");
    assert_eq!(row.0, 0);
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p relay-core audit_log_table_exists_after_migration`
Expected: FAIL — `no such table: audit_log`.

- [ ] **Step 3: Create the migration**

`crates/relay-core/migrations/0006_audit_log.sql`:

```sql
CREATE TABLE audit_log (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    ts              INTEGER NOT NULL,
    action          TEXT    NOT NULL,
    key_name        TEXT,
    principal       TEXT    NOT NULL DEFAULT 'local',
    context_kind    TEXT    NOT NULL,
    job_id          TEXT,
    run_id          TEXT,
    detail          TEXT,
    success         INTEGER NOT NULL,
    error           TEXT
);

CREATE INDEX idx_audit_log_ts        ON audit_log(ts DESC);
CREATE INDEX idx_audit_log_key_name  ON audit_log(key_name);
CREATE INDEX idx_audit_log_job_run   ON audit_log(job_id, run_id);

UPDATE settings SET value = '6' WHERE key = 'schema_version';
```

`ts` is Unix epoch **milliseconds** stored as `INTEGER`, matching every existing timestamp column in this schema (`created_at`, `started_at`, etc.). The `UPDATE settings` line mirrors the pattern in every prior migration. Downstream tasks should:
- Construct `AuditEvent.ts` as `chrono::DateTime<chrono::Utc>` in Rust.
- Convert to `i64` milliseconds via `event.ts.timestamp_millis()` when writing in `SqliteAuditSink`.
- Return the raw `i64` from `list_audit_events` so the React side can format it with `new Date(ms)`.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test -p relay-core audit_log_table_exists_after_migration`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/relay-core/migrations/0006_audit_log.sql crates/relay-core/src/db.rs
git commit -m "feat(audit): 0006_audit_log migration"
```

---

## Task 2: AuditContext + AuditEvent types

**Files:**
- Create: `crates/relay-core/src/audit/mod.rs`
- Create: `crates/relay-core/src/audit/event.rs`
- Modify: `crates/relay-core/src/lib.rs`
- Test: inline in `event.rs`

- [ ] **Step 1: Wire the module**

Modify `crates/relay-core/src/lib.rs` — add:

```rust
pub mod audit;
```

Create `crates/relay-core/src/audit/mod.rs`:

```rust
pub mod event;

pub use event::{AuditContext, AuditEvent, AuditError, AuditResult};
```

- [ ] **Step 2: Write the failing test**

Create `crates/relay-core/src/audit/event.rs`:

```rust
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
    JobRun { job_id: String, run_id: String },
    UiReveal { session_id: Uuid },
    UiEdit { session_id: Uuid },
    Import { source: String },
    Unknown,
}

impl AuditContext {
    pub fn kind_str(&self) -> &'static str {
        match self {
            AuditContext::JobRun { .. } => "job_run",
            AuditContext::UiReveal { .. } => "ui_reveal",
            AuditContext::UiEdit { .. } => "ui_edit",
            AuditContext::Import { .. } => "import",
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
    fn context_kind_str_matches_schema_text() {
        assert_eq!(AuditContext::Unknown.kind_str(), "unknown");
        let s = Uuid::new_v4();
        assert_eq!(AuditContext::UiReveal { session_id: s }.kind_str(), "ui_reveal");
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
            AuditContext::Import {
                source: "x".into()
            }
            .kind_str(),
            "import"
        );
    }
}
```

- [ ] **Step 3: Add dependencies**

In `crates/relay-core/Cargo.toml`, confirm `chrono`, `uuid` (with `serde` feature), `serde`, `serde_json`, `thiserror` are present. If `uuid` lacks `serde`, add `features = ["v4", "serde"]`.

- [ ] **Step 4: Run test**

Run: `cargo test -p relay-core audit::event::tests`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/relay-core/src/lib.rs crates/relay-core/src/audit/mod.rs crates/relay-core/src/audit/event.rs crates/relay-core/Cargo.toml
git commit -m "feat(audit): AuditContext + AuditEvent types"
```

---

## Task 3: AuditSink trait + InMemoryAuditSink

**Files:**
- Create: `crates/relay-core/src/audit/sink.rs`
- Modify: `crates/relay-core/src/audit/mod.rs`

- [ ] **Step 1: Write the failing test**

Create `crates/relay-core/src/audit/sink.rs`:

```rust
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
```

`AuditEvent` needs `Clone`. It already derives `Clone` from Task 2.

- [ ] **Step 2: Re-export from mod.rs**

Update `crates/relay-core/src/audit/mod.rs`:

```rust
pub mod event;
pub mod sink;

pub use event::{AuditContext, AuditEvent, AuditError, AuditResult};
pub use sink::{AuditSink, InMemoryAuditSink};
```

- [ ] **Step 3: Run test**

Run: `cargo test -p relay-core audit::sink::tests`
Expected: PASS.

- [ ] **Step 4: Commit**

```bash
git add crates/relay-core/src/audit/sink.rs crates/relay-core/src/audit/mod.rs
git commit -m "feat(audit): AuditSink trait + InMemoryAuditSink"
```

---

## Task 4: SqliteAuditSink

**Files:**
- Modify: `crates/relay-core/src/audit/sink.rs`
- Modify: `crates/relay-core/src/audit/mod.rs`

- [ ] **Step 1: Write the failing test**

Append to `crates/relay-core/src/audit/sink.rs`:

```rust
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
        let detail_str = event
            .detail
            .as_ref()
            .map(|v| v.to_string());
        let (job_id, run_id) = match &event.context {
            AuditContext::JobRun { job_id, run_id } => {
                (Some(job_id.clone()), Some(run_id.clone()))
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
                .bind(&ts)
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
```

Update the `tests` module — append:

```rust
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn sqlite_sink_persists_event() {
        let repo = crate::db::Repo::open_memory().await.unwrap();
        let sink = SqliteAuditSink::new(repo.pool().clone());
        sink.record(sample_event()).unwrap();
        let row: (String, String, i64) = sqlx::query_as(
            "SELECT action, key_name, success FROM audit_log LIMIT 1",
        )
        // (ts is INTEGER ms; this row only checks action/key_name/success)
        .fetch_one(repo.pool())
        .await
        .unwrap();
        assert_eq!(row.0, "get");
        assert_eq!(row.1, "FOO");
        assert_eq!(row.2, 1);
    }
```

- [ ] **Step 2: Run test to verify it fails (then passes)**

Run: `cargo test -p relay-core audit::sink::tests::sqlite_sink_persists_event -- --nocapture`
Expected first run: FAIL with compile error if any path is off, then PASS once code is in.

- [ ] **Step 3: Export from mod.rs**

Update `crates/relay-core/src/audit/mod.rs`:

```rust
pub use sink::{AuditSink, InMemoryAuditSink, SqliteAuditSink};
```

- [ ] **Step 4: Commit**

```bash
git add crates/relay-core/src/audit/sink.rs crates/relay-core/src/audit/mod.rs
git commit -m "feat(audit): SqliteAuditSink"
```

---

## Task 5: Extend SecretBackend trait with `_with_context` methods

**Files:**
- Modify: `crates/relay-core/src/secrets.rs`

- [ ] **Step 1: Write the failing test**

Append to the `tests` module in `crates/relay-core/src/secrets.rs`:

```rust
#[test]
fn default_get_calls_get_with_context_unknown() {
    use crate::audit::AuditContext;

    struct Spy {
        inner: InMemoryBackend,
        ctx_seen: Mutex<Option<String>>,
    }

    impl SecretBackend for Spy {
        fn set_with_context(
            &self,
            name: &str,
            value: &str,
            _ctx: &AuditContext,
        ) -> SecretResult<()> {
            self.inner.set(name, value)
        }
        fn get_with_context(
            &self,
            name: &str,
            ctx: &AuditContext,
        ) -> SecretResult<Option<String>> {
            *self.ctx_seen.lock().unwrap() = Some(ctx.kind_str().to_string());
            self.inner.get(name)
        }
        fn delete_with_context(
            &self,
            name: &str,
            _ctx: &AuditContext,
        ) -> SecretResult<()> {
            self.inner.delete(name)
        }
    }

    let spy = Spy {
        inner: InMemoryBackend::new(),
        ctx_seen: Mutex::new(None),
    };
    spy.set("K", "v").unwrap();
    let _ = spy.get("K").unwrap();
    assert_eq!(spy.ctx_seen.lock().unwrap().as_deref(), Some("unknown"));
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p relay-core default_get_calls_get_with_context_unknown`
Expected: FAIL — methods `set_with_context` / `get_with_context` / `delete_with_context` not defined.

- [ ] **Step 3: Update the trait**

Replace the `SecretBackend` trait definition in `crates/relay-core/src/secrets.rs`:

```rust
use crate::audit::AuditContext;

pub trait SecretBackend: Send + Sync {
    fn set_with_context(
        &self,
        name: &str,
        value: &str,
        ctx: &AuditContext,
    ) -> SecretResult<()>;

    fn get_with_context(
        &self,
        name: &str,
        ctx: &AuditContext,
    ) -> SecretResult<Option<String>>;

    fn delete_with_context(
        &self,
        name: &str,
        ctx: &AuditContext,
    ) -> SecretResult<()>;

    fn set(&self, name: &str, value: &str) -> SecretResult<()> {
        self.set_with_context(name, value, &AuditContext::Unknown)
    }

    fn get(&self, name: &str) -> SecretResult<Option<String>> {
        self.get_with_context(name, &AuditContext::Unknown)
    }

    fn delete(&self, name: &str) -> SecretResult<()> {
        self.delete_with_context(name, &AuditContext::Unknown)
    }
}
```

Then update `InMemoryBackend` and `KeyringBackend` so their existing method bodies move under `*_with_context`:

```rust
impl SecretBackend for InMemoryBackend {
    fn set_with_context(
        &self,
        name: &str,
        value: &str,
        _ctx: &AuditContext,
    ) -> SecretResult<()> {
        self.inner
            .lock()
            .map_err(|e| SecretError::Backend(e.to_string()))?
            .insert(name.to_string(), value.to_string());
        Ok(())
    }

    fn get_with_context(
        &self,
        name: &str,
        _ctx: &AuditContext,
    ) -> SecretResult<Option<String>> {
        Ok(self
            .inner
            .lock()
            .map_err(|e| SecretError::Backend(e.to_string()))?
            .get(name)
            .cloned())
    }

    fn delete_with_context(
        &self,
        name: &str,
        _ctx: &AuditContext,
    ) -> SecretResult<()> {
        self.inner
            .lock()
            .map_err(|e| SecretError::Backend(e.to_string()))?
            .remove(name);
        Ok(())
    }
}

impl SecretBackend for KeyringBackend {
    fn set_with_context(
        &self,
        name: &str,
        value: &str,
        _ctx: &AuditContext,
    ) -> SecretResult<()> {
        self.entry(name)?
            .set_password(value)
            .map_err(|e| SecretError::Backend(format!("set({name}): {e}")))
    }

    fn get_with_context(
        &self,
        name: &str,
        _ctx: &AuditContext,
    ) -> SecretResult<Option<String>> {
        match self.entry(name)?.get_password() {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(SecretError::Backend(format!("get({name}): {e}"))),
        }
    }

    fn delete_with_context(
        &self,
        name: &str,
        _ctx: &AuditContext,
    ) -> SecretResult<()> {
        match self.entry(name)?.delete_credential() {
            Ok(()) => Ok(()),
            Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(SecretError::Backend(format!("delete({name}): {e}"))),
        }
    }
}
```

- [ ] **Step 4: Run test**

Run: `cargo test -p relay-core --lib secrets`
Expected: PASS — all existing secrets tests still pass plus the new default-shim test.

- [ ] **Step 5: Commit**

```bash
git add crates/relay-core/src/secrets.rs
git commit -m "feat(secrets): _with_context methods + default shims"
```

---

## Task 6: AuditingBackend<B> decorator

**Files:**
- Create: `crates/relay-core/src/audit/decorator.rs`
- Modify: `crates/relay-core/src/audit/mod.rs`

- [ ] **Step 1: Write the failing test**

Create `crates/relay-core/src/audit/decorator.rs`:

```rust
use crate::audit::event::{AuditContext, AuditEvent};
use crate::audit::sink::AuditSink;
use crate::secrets::{SecretBackend, SecretError, SecretResult};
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

    fn emit(&self, event: AuditEvent) {
        if let Err(e) = self.sink.record(event) {
            tracing::warn!(error = %e, "audit log write failed");
        }
    }

    fn now() -> chrono::DateTime<chrono::Utc> {
        chrono::Utc::now()
    }
}

impl<B: SecretBackend> SecretBackend for AuditingBackend<B> {
    fn set_with_context(
        &self,
        name: &str,
        value: &str,
        ctx: &AuditContext,
    ) -> SecretResult<()> {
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

    fn get_with_context(
        &self,
        name: &str,
        ctx: &AuditContext,
    ) -> SecretResult<Option<String>> {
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

    fn delete_with_context(
        &self,
        name: &str,
        ctx: &AuditContext,
    ) -> SecretResult<()> {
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
    use crate::secrets::InMemoryBackend;
    use std::sync::Mutex;

    fn known_always_false() -> Box<dyn Fn(&str) -> bool + Send + Sync> {
        Box::new(|_| false)
    }

    fn known_set(known: Vec<&'static str>) -> Box<dyn Fn(&str) -> bool + Send + Sync> {
        Box::new(move |name| known.iter().any(|k| *k == name))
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
        let backend =
            AuditingBackend::new(InMemoryBackend::new(), sink.clone(), known_set(vec!["EXISTS"]));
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
            fn set_with_context(
                &self,
                _: &str,
                _: &str,
                _: &AuditContext,
            ) -> SecretResult<()> {
                Err(SecretError::Backend("boom".into()))
            }
            fn get_with_context(
                &self,
                _: &str,
                _: &AuditContext,
            ) -> SecretResult<Option<String>> {
                Err(SecretError::Backend("boom".into()))
            }
            fn delete_with_context(
                &self,
                _: &str,
                _: &AuditContext,
            ) -> SecretResult<()> {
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

    // Mutex import is needed by other tests that may add stateful spies.
    #[allow(dead_code)]
    fn _force_mutex_import() -> Mutex<()> {
        Mutex::new(())
    }
}
```

- [ ] **Step 2: Export from mod.rs**

Update `crates/relay-core/src/audit/mod.rs`:

```rust
pub mod decorator;
pub mod event;
pub mod sink;

pub use decorator::AuditingBackend;
pub use event::{AuditContext, AuditEvent, AuditError, AuditResult};
pub use sink::{AuditSink, InMemoryAuditSink, SqliteAuditSink};
```

- [ ] **Step 3: Run tests**

Run: `cargo test -p relay-core audit::decorator::tests`
Expected: PASS — all five decorator tests green.

- [ ] **Step 4: Commit**

```bash
git add crates/relay-core/src/audit/decorator.rs crates/relay-core/src/audit/mod.rs
git commit -m "feat(audit): AuditingBackend decorator"
```

---

## Task 7: Wire AppState — session_id + audit_sink + AuditingBackend

**Files:**
- Modify: `src-tauri/src/state.rs`

- [ ] **Step 1: Update state.rs**

Replace the imports and struct in `src-tauri/src/state.rs`:

```rust
use relay_core::{
    audit::{AuditingBackend, AuditSink, SqliteAuditSink},
    db::Repo,
    paths::Dirs,
    secrets::{KeyringBackend, SecretBackend},
};
use relay_scheduler::SchedulerDriver;
use std::path::PathBuf;
use std::sync::Arc;
use uuid::Uuid;

pub struct AppState {
    pub repo: Repo,
    pub dirs: Dirs,
    pub scheduler: Box<dyn SchedulerDriver>,
    pub runner_path: PathBuf,
    pub secrets: Arc<AuditingBackend<KeyringBackend>>,
    pub audit_sink: Arc<dyn AuditSink>,
    pub session_id: Uuid,
}

impl AppState {
    pub async fn initialize() -> anyhow::Result<Self> {
        let dirs = Dirs::resolve()?;
        dirs.ensure()?;
        let repo = Repo::open_file(&dirs.db_path()).await?;
        let scheduler = relay_scheduler::default_driver()?;
        let runner_path = resolve_runner_path()?;

        let audit_sink: Arc<dyn AuditSink> =
            Arc::new(SqliteAuditSink::new(repo.pool().clone()));

        // known_names lookup queries `known_secret_keys` synchronously.
        let pool = repo.pool().clone();
        let known_lookup: Box<dyn Fn(&str) -> bool + Send + Sync> =
            Box::new(move |name: &str| {
                let pool = pool.clone();
                let name = name.to_string();
                tokio::task::block_in_place(|| {
                    tokio::runtime::Handle::current().block_on(async move {
                        sqlx::query_scalar::<_, i64>(
                            "SELECT COUNT(*) FROM known_secret_keys WHERE name = ?",
                        )
                        .bind(&name)
                        .fetch_one(&pool)
                        .await
                        .map(|c| c > 0)
                        .unwrap_or(false)
                    })
                })
            });

        let secrets = Arc::new(AuditingBackend::new(
            KeyringBackend::new(),
            audit_sink.clone(),
            known_lookup,
        ));

        Ok(Self {
            repo,
            dirs,
            scheduler,
            runner_path,
            secrets,
            audit_sink,
            session_id: Uuid::new_v4(),
        })
    }
}
```

If the existing `state.rs` has additional fields below `secrets`, preserve them. Show the resulting `AppState` struct above; insert the new fields adjacent.

- [ ] **Step 2: Confirm uuid is in src-tauri/Cargo.toml**

Run: `cargo tree -p relay-app -i uuid` (or whatever the Tauri crate is named — check `src-tauri/Cargo.toml`'s `name`). If missing, add `uuid = { version = "1", features = ["v4"] }` to `src-tauri/Cargo.toml` `[dependencies]`.

- [ ] **Step 3: Run check**

Run: `cargo check --workspace`
Expected: Clean compile.

Run: `cargo test -p relay-core`
Expected: All `relay-core` tests still green.

- [ ] **Step 4: Commit**

```bash
git add src-tauri/src/state.rs src-tauri/Cargo.toml
git commit -m "feat(audit): AppState wires AuditingBackend + audit_sink + session_id"
```

---

## Task 8: kronloop-run inject_secrets takes AuditContext

**Files:**
- Modify: `crates/kronloop-run/src/main.rs`

- [ ] **Step 1: Update the failing test**

Find the existing `inject_secrets` tests around `crates/kronloop-run/src/main.rs:337`. Replace with:

```rust
#[test]
fn inject_secrets_adds_present_keys() {
    use relay_core::audit::AuditContext;
    use relay_core::secrets::InMemoryBackend;

    let backend = InMemoryBackend::new();
    backend
        .set_with_context("GITHUB_TOKEN", "abc", &AuditContext::Unknown)
        .unwrap();
    let mut env = std::collections::HashMap::new();
    let ctx = AuditContext::JobRun {
        job_id: "j1".into(),
        run_id: "r1".into(),
    };
    super::inject_secrets(&mut env, &["GITHUB_TOKEN".into()], &backend, &ctx);
    assert_eq!(env.get("GITHUB_TOKEN").map(String::as_str), Some("abc"));
}

#[test]
fn inject_secrets_skips_missing_keys_without_failing() {
    use relay_core::audit::AuditContext;
    use relay_core::secrets::InMemoryBackend;

    let backend = InMemoryBackend::new();
    let mut env = std::collections::HashMap::new();
    let ctx = AuditContext::JobRun {
        job_id: "j1".into(),
        run_id: "r1".into(),
    };
    super::inject_secrets(&mut env, &["GITHUB_TOKEN".into()], &backend, &ctx);
    assert!(env.get("GITHUB_TOKEN").is_none());
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p kronloop-run inject_secrets`
Expected: FAIL — `inject_secrets` doesn't take 4 args yet.

- [ ] **Step 3: Update inject_secrets signature**

Modify `crates/kronloop-run/src/main.rs:216` — change the function signature and body:

```rust
fn inject_secrets(
    env: &mut std::collections::BTreeMap<String, String>,
    secret_keys: &[String],
    backend: &dyn relay_core::secrets::SecretBackend,
    ctx: &relay_core::audit::AuditContext,
) {
    for key in secret_keys {
        match backend.get_with_context(key, ctx) {
            Ok(Some(value)) => {
                env.insert(key.clone(), value);
            }
            Ok(None) => {
                tracing::warn!(key, "secret not found in backend; skipping");
            }
            Err(e) => {
                tracing::warn!(key, error = %e, "failed to read secret; skipping");
            }
        }
    }
}
```

Also update the call site around `crates/kronloop-run/src/main.rs:168`:

```rust
let backend = relay_core::secrets::KeyringBackend::new();
let ctx = relay_core::audit::AuditContext::JobRun {
    job_id: job.id.clone(),
    run_id: run.id.clone(),
};
inject_secrets(&mut env, &job.secret_keys, &backend, &ctx);
```

Note: `run.id` — verify the actual field name in the `run` struct around that line; some codebases use `run_id`. Adjust as needed.

- [ ] **Step 4: Run test**

Run: `cargo test -p kronloop-run inject_secrets`
Expected: PASS.

Run: `cargo check --workspace`
Expected: Clean.

- [ ] **Step 5: Commit**

```bash
git add crates/kronloop-run/src/main.rs
git commit -m "feat(audit): inject_secrets threads AuditContext::JobRun"
```

---

## Task 9: Tauri secret commands construct context

**Files:**
- Modify: `src-tauri/src/commands/secrets.rs`

- [ ] **Step 1: Identify call sites**

Read `src-tauri/src/commands/secrets.rs`. Find the `get_secret`, `set_secret`, `delete_secret` commands. Each currently calls `state.secrets.get(&name)` (etc.).

- [ ] **Step 2: Update each command**

For `get_secret`:

```rust
#[tauri::command]
pub async fn get_secret(
    state: tauri::State<'_, AppState>,
    name: String,
) -> Result<Option<String>, String> {
    let ctx = relay_core::audit::AuditContext::UiReveal {
        session_id: state.session_id,
    };
    state
        .secrets
        .get_with_context(&name, &ctx)
        .map_err(|e| e.to_string())
}
```

For `set_secret`:

```rust
#[tauri::command]
pub async fn set_secret(
    state: tauri::State<'_, AppState>,
    name: String,
    value: String,
) -> Result<(), String> {
    let ctx = relay_core::audit::AuditContext::UiEdit {
        session_id: state.session_id,
    };
    state
        .secrets
        .set_with_context(&name, &value, &ctx)
        .map_err(|e| e.to_string())?;
    // existing record_known_secret_name call stays
    Ok(())
}
```

For `delete_secret`:

```rust
#[tauri::command]
pub async fn delete_secret(
    state: tauri::State<'_, AppState>,
    name: String,
) -> Result<(), String> {
    let ctx = relay_core::audit::AuditContext::UiEdit {
        session_id: state.session_id,
    };
    state
        .secrets
        .delete_with_context(&name, &ctx)
        .map_err(|e| e.to_string())
}
```

Preserve any existing logic around `record_known_secret_name`, error mapping, and event emission.

- [ ] **Step 3: Test via inline assertion**

Add a `#[cfg(test)]` block to the same file:

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use relay_core::audit::{AuditContext, AuditSink, InMemoryAuditSink};
    use relay_core::audit::AuditingBackend;
    use relay_core::secrets::{InMemoryBackend, SecretBackend};
    use std::sync::Arc;
    use uuid::Uuid;

    #[test]
    fn reveal_get_produces_ui_reveal_row() {
        let sink = Arc::new(InMemoryAuditSink::new());
        let backend = AuditingBackend::new(
            InMemoryBackend::new(),
            sink.clone() as Arc<dyn AuditSink>,
            Box::new(|_| false),
        );
        backend
            .set_with_context("K", "v", &AuditContext::Unknown)
            .unwrap();
        let session_id = Uuid::new_v4();
        let ctx = AuditContext::UiReveal { session_id };
        let _ = backend.get_with_context("K", &ctx).unwrap();
        let events = sink.events();
        assert_eq!(events.last().unwrap().context.kind_str(), "ui_reveal");
    }
}
```

- [ ] **Step 4: Run tests**

Run: `cargo test -p relay-app reveal_get_produces_ui_reveal_row` (substitute the actual crate name from `src-tauri/Cargo.toml`).
Expected: PASS.

Run: `cargo check --workspace`
Expected: Clean.

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/commands/secrets.rs
git commit -m "feat(audit): Tauri secret commands construct UiReveal/UiEdit context"
```

---

## Task 10: import_env_file uses Import context

**Files:**
- Modify: `src-tauri/src/commands/secrets.rs`

- [ ] **Step 1: Locate import_env_file**

Read the `import_env_file` command. Find the loop that parses `KEY=VALUE` lines and calls `state.secrets.set(...)`.

- [ ] **Step 2: Update the loop**

Replace the per-line set call:

```rust
let ctx = relay_core::audit::AuditContext::Import {
    source: format!("env_file:{}", path.display()),
};
for (key, value) in entries {
    state
        .secrets
        .set_with_context(&key, &value, &ctx)
        .map_err(|e| e.to_string())?;
    // existing record_known_secret_name call stays
}
```

- [ ] **Step 3: Add a test**

Add inside the `tests` mod created in Task 9:

```rust
#[test]
fn import_context_emits_one_row_per_key_with_shared_source() {
    let sink = Arc::new(InMemoryAuditSink::new());
    let backend = AuditingBackend::new(
        InMemoryBackend::new(),
        sink.clone() as Arc<dyn AuditSink>,
        Box::new(|_| false),
    );
    let ctx = AuditContext::Import {
        source: "env_file:/tmp/.env".into(),
    };
    backend.set_with_context("K1", "v1", &ctx).unwrap();
    backend.set_with_context("K2", "v2", &ctx).unwrap();
    let events = sink.events();
    assert_eq!(events.len(), 2);
    for e in &events {
        assert_eq!(e.context.kind_str(), "import");
    }
}
```

- [ ] **Step 4: Run tests**

Run: `cargo test -p relay-app import_context_emits_one_row_per_key_with_shared_source`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/commands/secrets.rs
git commit -m "feat(audit): import_env_file uses AuditContext::Import"
```

---

## Task 11: Allow-list change emits directly to audit_sink

**Files:**
- Modify: `src-tauri/src/commands/jobs.rs`

- [ ] **Step 1: Find the save command**

Read `src-tauri/src/commands/jobs.rs`. Find the `save_job` (or `upsert_job` / `create_job` + `update_job`) command — whatever the existing path is for persisting a job's config including `secret_keys`.

- [ ] **Step 2: Emit on change**

Update the save command to load the previous job (if any), persist the new one, then emit an audit event when `secret_keys` changed. Insert after the persist call:

```rust
let old_keys = match state.repo.get_job_by_id(&job.id).await {
    Ok(Some(existing)) => existing.secret_keys,
    _ => Vec::new(),
};
let new_keys = job.secret_keys.clone();

// ... existing persist call here ...

if old_keys != new_keys {
    let event = relay_core::audit::AuditEvent {
        ts: chrono::Utc::now(),
        action: "allow_list_change".into(),
        key_name: None,
        principal: "local".into(),
        context: relay_core::audit::AuditContext::UiEdit {
            session_id: state.session_id,
        },
        detail: Some(serde_json::json!({
            "job_id": job.id,
            "old": old_keys,
            "new": new_keys,
        })),
        success: true,
        error: None,
    };
    if let Err(e) = state.audit_sink.record(event) {
        tracing::warn!(error = %e, "allow_list_change audit emit failed");
    }
}
```

Substitute the correct repo method name (e.g. `get_job(&id)`, `find_job`, etc.) by inspecting `relay_core::db::Repo`. The pattern is: load old, persist new, diff and emit.

- [ ] **Step 3: Test**

Append to (or create) `#[cfg(test)] mod tests` in `src-tauri/src/commands/jobs.rs`:

```rust
#[tokio::test]
async fn allow_list_change_emits_event_when_keys_differ() {
    // Use an in-memory repo + InMemoryAuditSink. The exact wiring depends on
    // how AppState exposes its dependencies in tests; copy the pattern from
    // any existing jobs test in this file. If none exists, exercise the
    // diff/emit logic via a small helper extracted from save_job.
    //
    // Assertions:
    //   sink.events().iter().any(|e| e.action == "allow_list_change")
    //   detail.old == ["A"], detail.new == ["A", "B"]
}

#[tokio::test]
async fn allow_list_change_emits_nothing_when_keys_unchanged() {
    // Same setup, but save_job called with identical secret_keys.
    // assert!(sink.events().is_empty());
}
```

If a test harness for jobs commands doesn't exist yet, extract a pure helper `fn emit_allow_list_change_if_changed(sink: &dyn AuditSink, session_id: Uuid, job_id: &str, old: &[String], new: &[String])` and test that directly. Wire `save_job` to call it.

- [ ] **Step 4: Run tests**

Run: `cargo test -p relay-app allow_list_change`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/commands/jobs.rs
git commit -m "feat(audit): allow_list_change emitted on secret_keys diff"
```

---

## Task 12: list_audit_events Tauri command

**Files:**
- Create: `src-tauri/src/commands/audit.rs`
- Modify: `src-tauri/src/commands/mod.rs`
- Modify: `src-tauri/src/lib.rs`

- [ ] **Step 1: Create the command**

Create `src-tauri/src/commands/audit.rs`:

```rust
use crate::state::AppState;
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Default)]
pub struct AuditFilter {
    pub action: Option<String>,
    pub context_kind: Option<String>,
    pub key_name: Option<String>,
    pub since_ts: Option<String>, // ISO-8601
}

#[derive(Debug, Serialize)]
pub struct AuditEventRow {
    pub id: i64,
    pub ts: i64,
    pub action: String,
    pub key_name: Option<String>,
    pub principal: String,
    pub context_kind: String,
    pub job_id: Option<String>,
    pub run_id: Option<String>,
    pub detail: Option<String>,
    pub success: bool,
    pub error: Option<String>,
}

#[tauri::command]
pub async fn list_audit_events(
    state: tauri::State<'_, AppState>,
    filter: Option<AuditFilter>,
    limit: Option<u32>,
    before_id: Option<i64>,
) -> Result<Vec<AuditEventRow>, String> {
    let filter = filter.unwrap_or_default();
    let limit = limit.unwrap_or(100).min(500) as i64;

    let mut sql = String::from(
        "SELECT id, ts, action, key_name, principal, context_kind, job_id, run_id, detail, success, error
         FROM audit_log WHERE 1=1",
    );
    let mut args: Vec<String> = Vec::new();

    if let Some(a) = &filter.action {
        sql.push_str(" AND action = ?");
        args.push(a.clone());
    }
    if let Some(c) = &filter.context_kind {
        sql.push_str(" AND context_kind = ?");
        args.push(c.clone());
    }
    if let Some(k) = &filter.key_name {
        sql.push_str(" AND key_name = ?");
        args.push(k.clone());
    }
    if let Some(s) = &filter.since_ts {
        sql.push_str(" AND ts >= ?");
        args.push(s.clone());
    }
    if let Some(b) = before_id {
        sql.push_str(" AND id < ?");
        args.push(b.to_string());
    }
    sql.push_str(" ORDER BY id DESC LIMIT ?");
    args.push(limit.to_string());

    let mut q = sqlx::query(&sql);
    for a in &args {
        q = q.bind(a);
    }
    let rows = q
        .fetch_all(state.repo.pool())
        .await
        .map_err(|e| e.to_string())?;

    use sqlx::Row;
    Ok(rows
        .into_iter()
        .map(|r| AuditEventRow {
            id: r.get::<i64, _>("id"),
            ts: r.get::<i64, _>("ts"),
            action: r.get::<String, _>("action"),
            key_name: r.get::<Option<String>, _>("key_name"),
            principal: r.get::<String, _>("principal"),
            context_kind: r.get::<String, _>("context_kind"),
            job_id: r.get::<Option<String>, _>("job_id"),
            run_id: r.get::<Option<String>, _>("run_id"),
            detail: r.get::<Option<String>, _>("detail"),
            success: r.get::<i64, _>("success") == 1,
            error: r.get::<Option<String>, _>("error"),
        })
        .collect())
}
```

- [ ] **Step 2: Register module**

Modify `src-tauri/src/commands/mod.rs`:

```rust
pub mod audit;
pub mod jobs;
pub mod runs;
pub mod scheduler;
pub mod secrets;
pub mod system;
```

Modify `src-tauri/src/lib.rs` — find the `tauri::generate_handler![...]` block around line 45 and append `commands::audit::list_audit_events,` to the list.

- [ ] **Step 3: Test**

Add a test in `src-tauri/src/commands/audit.rs` (or `tests/` directory if commands aren't testable in-place — check the existing pattern):

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use relay_core::audit::{AuditContext, AuditEvent, AuditSink, SqliteAuditSink};
    use relay_core::db::Repo;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn list_returns_rows_in_descending_id() {
        let repo = Repo::open_memory().await.unwrap();
        let sink = SqliteAuditSink::new(repo.pool().clone());
        for k in ["A", "B", "C"] {
            sink.record(AuditEvent {
                ts: chrono::Utc::now(),
                action: "get".into(),
                key_name: Some(k.into()),
                principal: "local".into(),
                context: AuditContext::Unknown,
                detail: None,
                success: true,
                error: None,
            })
            .unwrap();
        }
        // Build a thin slice that bypasses Tauri State — call the SQL path directly:
        let rows = sqlx::query_as::<_, (i64, String, Option<String>)>(
            "SELECT id, action, key_name FROM audit_log ORDER BY id DESC LIMIT 100",
        )
        .fetch_all(repo.pool())
        .await
        .unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].2.as_deref(), Some("C"));
        assert_eq!(rows[2].2.as_deref(), Some("A"));
    }
}
```

- [ ] **Step 4: Run tests**

Run: `cargo test -p relay-app list_returns_rows_in_descending_id`
Expected: PASS.

Run: `cargo check --workspace`
Expected: Clean.

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/commands/audit.rs src-tauri/src/commands/mod.rs src-tauri/src/lib.rs
git commit -m "feat(audit): list_audit_events Tauri command"
```

---

## Task 13: AuditLog React page

**Files:**
- Create: `src/routes/AuditLog.tsx`
- Create: `src/components/AuditEventRow.tsx`
- Modify: `src/App.tsx` (or wherever routes/sidebar are defined)

- [ ] **Step 1: Create the row component**

Create `src/components/AuditEventRow.tsx`:

```tsx
import { useState } from "react";

export type AuditEvent = {
  id: number;
  ts: number;
  action: string;
  key_name: string | null;
  principal: string;
  context_kind: string;
  job_id: string | null;
  run_id: string | null;
  detail: string | null;
  success: boolean;
  error: string | null;
};

export function AuditEventRow({ event }: { event: AuditEvent }) {
  const [expanded, setExpanded] = useState(false);
  const contextSummary =
    event.context_kind === "job_run"
      ? `job: ${event.job_id ?? "?"} · run: ${event.run_id?.slice(0, 6) ?? "?"}`
      : event.context_kind.replace("_", " ");
  return (
    <li
      className="border-b px-3 py-2 hover:bg-muted/40 cursor-pointer"
      onClick={() => setExpanded((v) => !v)}
    >
      <div className="flex items-baseline gap-3 text-sm">
        <span className="text-muted-foreground tabular-nums">
          {new Date(event.ts).toLocaleString()}
        </span>
        <span
          className={`inline-flex rounded px-1.5 py-0.5 text-xs font-medium ${
            event.action === "get"
              ? "bg-blue-100 text-blue-800"
              : event.action === "set"
              ? "bg-green-100 text-green-800"
              : event.action === "delete"
              ? "bg-red-100 text-red-800"
              : "bg-amber-100 text-amber-800"
          }`}
        >
          {event.action}
        </span>
        <span className="font-mono">{event.key_name ?? "—"}</span>
        <span className="text-muted-foreground">{contextSummary}</span>
        <span
          className={`ml-auto text-xs ${
            event.success ? "text-green-600" : "text-red-600"
          }`}
        >
          {event.success ? "OK" : "FAIL"}
        </span>
      </div>
      {expanded && (event.detail || event.error) && (
        <pre className="mt-2 rounded bg-muted/60 p-2 text-xs whitespace-pre-wrap">
          {event.error && <div className="text-red-700">error: {event.error}</div>}
          {event.detail}
        </pre>
      )}
    </li>
  );
}
```

- [ ] **Step 2: Create the page**

Create `src/routes/AuditLog.tsx`:

```tsx
import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { invoke } from "@tauri-apps/api/core";
import { AuditEventRow, type AuditEvent } from "@/components/AuditEventRow";

type Filter = {
  action?: string;
  context_kind?: string;
  key_name?: string;
  since_ts?: string;
};

export default function AuditLog() {
  const [filter, setFilter] = useState<Filter>({});
  const { data: events = [], isLoading } = useQuery({
    queryKey: ["audit-events", filter],
    queryFn: () =>
      invoke<AuditEvent[]>("list_audit_events", {
        filter,
        limit: 200,
        beforeId: null,
      }),
  });

  return (
    <div className="space-y-4 p-6">
      <header>
        <h1 className="text-2xl font-semibold">Audit Log</h1>
        <p className="text-sm text-muted-foreground">
          Every read, write, delete, and allow-list change. Append-only.
        </p>
      </header>

      <div className="flex flex-wrap gap-2 text-sm">
        {["get", "set", "delete", "allow_list_change"].map((a) => (
          <button
            key={a}
            className={`rounded border px-2 py-1 ${
              filter.action === a ? "bg-primary text-primary-foreground" : ""
            }`}
            onClick={() =>
              setFilter((f) => ({
                ...f,
                action: f.action === a ? undefined : a,
              }))
            }
          >
            {a}
          </button>
        ))}
        <input
          className="rounded border px-2 py-1"
          placeholder="filter by key name"
          value={filter.key_name ?? ""}
          onChange={(e) =>
            setFilter((f) => ({
              ...f,
              key_name: e.target.value || undefined,
            }))
          }
        />
      </div>

      {isLoading ? (
        <div className="text-sm text-muted-foreground">Loading…</div>
      ) : events.length === 0 ? (
        <div className="rounded border border-dashed p-8 text-center text-sm text-muted-foreground">
          No audit events yet. Kronloop will log secret access here as it happens.
        </div>
      ) : (
        <ul className="rounded border bg-card">
          {events.map((e) => (
            <AuditEventRow key={e.id} event={e} />
          ))}
        </ul>
      )}
    </div>
  );
}
```

- [ ] **Step 3: Wire route + sidebar link**

In the file that defines routes (likely `src/App.tsx` — verify by grep `Settings\|routes`), add an import and a route entry:

```tsx
import AuditLog from "@/routes/AuditLog";

// in the route definitions:
<Route path="/settings/audit-log" element={<AuditLog />} />
```

In the Settings sidebar component (likely inside `src/routes/Settings.tsx`), add a nav item:

```tsx
<Link to="/settings/audit-log">Audit Log</Link>
```

Match the existing pattern. Inspect `src/routes/Settings.tsx` first to see how other sub-pages are linked.

- [ ] **Step 4: Smoke test the page**

Run: `pnpm dev`
Open the app, navigate to Settings → Audit Log. Expected: page loads, empty state visible.

Trigger a secret read (open Secrets panel, click reveal on any key). Refresh the Audit Log page. Expected: one `get` row with `ui_reveal` context.

- [ ] **Step 5: Commit**

```bash
git add src/routes/AuditLog.tsx src/components/AuditEventRow.tsx src/App.tsx src/routes/Settings.tsx
git commit -m "feat(audit): Settings → Audit Log page"
```

---

## Task 14: Live update events

**Files:**
- Modify: `crates/relay-core/src/audit/sink.rs` (or wherever the Tauri AppHandle can reach)
- Modify: `src/routes/AuditLog.tsx`

The cleanest spot to emit is right after a successful insert in `SqliteAuditSink::record`. But the sink lives in `relay-core` which doesn't know about Tauri. Solution: wrap `SqliteAuditSink` in `src-tauri` with a thin `EmittingAuditSink` that delegates and then emits the event.

- [ ] **Step 1: Create the wrapping sink**

Create or append to `src-tauri/src/commands/audit.rs`:

```rust
use relay_core::audit::{AuditEvent, AuditError, AuditResult, AuditSink};
use std::sync::Arc;
use tauri::{AppHandle, Emitter};

pub struct EmittingAuditSink {
    inner: Arc<dyn AuditSink>,
    app: AppHandle,
}

impl EmittingAuditSink {
    pub fn new(inner: Arc<dyn AuditSink>, app: AppHandle) -> Self {
        Self { inner, app }
    }
}

impl AuditSink for EmittingAuditSink {
    fn record(&self, event: AuditEvent) -> AuditResult<()> {
        self.inner.record(event)?;
        let _ = self.app.emit("audit_event_appended", ());
        Ok(())
    }
}
```

- [ ] **Step 2: Use it in AppState wiring**

In `src-tauri/src/lib.rs`, find the setup block (the `tauri::Builder::default().setup(|app| { ... })` or equivalent that builds `AppState`). After `AppState::initialize().await?`, wrap the sink:

```rust
let app_handle = app.handle().clone();
let state = AppState::initialize().await?;
let wrapped_sink: Arc<dyn AuditSink> =
    Arc::new(commands::audit::EmittingAuditSink::new(
        state.audit_sink.clone(),
        app_handle,
    ));
// Replace state.audit_sink and the sink inside state.secrets:
let state = AppState {
    audit_sink: wrapped_sink.clone(),
    ..state
};
// Reconstruct AuditingBackend with the wrapped sink — read the original state.secrets's inner backend.
```

Simpler alternative: thread the `AppHandle` into `AppState::initialize` so wrapping happens there. Refactor `initialize` to take `AppHandle`:

```rust
impl AppState {
    pub async fn initialize(app: tauri::AppHandle) -> anyhow::Result<Self> {
        // ... as before, but:
        let raw_sink: Arc<dyn AuditSink> =
            Arc::new(SqliteAuditSink::new(repo.pool().clone()));
        let audit_sink: Arc<dyn AuditSink> =
            Arc::new(crate::commands::audit::EmittingAuditSink::new(
                raw_sink, app.clone(),
            ));
        // ... feed audit_sink.clone() into AuditingBackend::new(...) and store on AppState
    }
}
```

Then in `src-tauri/src/lib.rs`'s setup block, call `AppState::initialize(app.handle().clone()).await?`.

- [ ] **Step 3: Subscribe in React**

Modify `src/routes/AuditLog.tsx`:

```tsx
import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { useQueryClient } from "@tanstack/react-query";

// inside the component, after useQuery:
const queryClient = useQueryClient();
useEffect(() => {
  const unlisten = listen("audit_event_appended", () => {
    queryClient.invalidateQueries({ queryKey: ["audit-events"] });
  });
  return () => {
    unlisten.then((f) => f());
  };
}, [queryClient]);
```

- [ ] **Step 4: Smoke test**

Run: `pnpm dev`. Open the Audit Log page. In another window, click a reveal toggle on the Secrets panel. The Audit Log list should refresh within 1 second without a manual reload.

- [ ] **Step 5: Commit**

```bash
git add src-tauri/src/commands/audit.rs src-tauri/src/lib.rs src-tauri/src/state.rs src/routes/AuditLog.tsx
git commit -m "feat(audit): live audit_event_appended event + React invalidation"
```

---

## Task 15: CI smell check — no AuditContext::Unknown in non-test code

**Files:**
- Create: `scripts/check-no-unknown-context.sh`
- Modify: `.github/workflows/ci.yml`

- [ ] **Step 1: Write the script**

Create `scripts/check-no-unknown-context.sh`:

```bash
#!/usr/bin/env bash
set -euo pipefail

# Fail the build if AuditContext::Unknown appears in non-test Rust source.
# The Unknown variant exists only for default-method shims and tests.
#
# Allowed locations:
#   - secrets.rs (where the default-method shims are defined)
#   - audit/event.rs (where the variant is declared)
#   - any path under a tests/ directory
#   - any line in a #[cfg(test)] mod block (approximated by `mod tests` proximity)
#
# The simpler rule we enforce: grep for `AuditContext::Unknown` and only allow
# it in the two declared-allowed files.

ALLOW='(crates/relay-core/src/secrets\.rs|crates/relay-core/src/audit/event\.rs|.*/tests/.*|.*_test\.rs|.*tests\.rs)'

HITS=$(
  grep -rn --include='*.rs' 'AuditContext::Unknown' . \
    | grep -vE "$ALLOW" \
    || true
)

# Also exclude lines inside `mod tests` blocks within otherwise-flagged files.
# Cheap heuristic: drop hits whose file we already know contains a `#[cfg(test)]`
# block AND the hit line number is after the first `#[cfg(test)]` line. For v1,
# we keep the rule strict: production files should not contain Unknown at all.

if [ -n "$HITS" ]; then
  echo "FAIL: AuditContext::Unknown found in production code:" >&2
  echo "$HITS" >&2
  echo "" >&2
  echo "Construct a specific AuditContext variant at the call site." >&2
  exit 1
fi

echo "OK: no AuditContext::Unknown in production code."
```

Make it executable:

```bash
chmod +x scripts/check-no-unknown-context.sh
```

- [ ] **Step 2: Test the script locally**

Run: `./scripts/check-no-unknown-context.sh`
Expected: `OK: no AuditContext::Unknown in production code.`

Manually inject a bad line, re-run, confirm it fails. Remove the bad line.

- [ ] **Step 3: Wire into CI**

Modify `.github/workflows/ci.yml`. Add a step under the existing Rust-checks job (find the section that runs `cargo fmt --check` / `cargo clippy`):

```yaml
      - name: Check no AuditContext::Unknown in production code
        run: ./scripts/check-no-unknown-context.sh
```

- [ ] **Step 4: Commit**

```bash
git add scripts/check-no-unknown-context.sh .github/workflows/ci.yml
git commit -m "ci(audit): forbid AuditContext::Unknown in production code"
```

---

## Final verification

- [ ] **Run the full test suite**

Run: `cargo test --workspace`
Expected: All green.

Run: `cargo clippy --all-targets -- -D warnings`
Expected: Clean. (Per `feedback_relay_clippy_all_targets.md` — use `--all-targets`.)

Run: `cargo fmt --all -- --check`
Expected: Clean.

Run: `pnpm test`
Expected: Frontend tests green.

- [ ] **Manual smoke checklist** (from the spec)

1. Create a secret in Settings → one `set` row with `ui_edit` context.
2. Click reveal → one `get` row with `ui_reveal` context.
3. Run a job that uses 2 keys → two `get` rows with matching `job_run` context, same `run_id`.
4. Toggle a key off in a job's allow-list, save → one `allow_list_change` row with the diff in `detail`.
5. Stop Kronloop, manually delete a keyring entry via `secret-tool`, run the job → one `get` row with `success=false` and an error message.

- [ ] **Open follow-ups** (do not implement now; track in a future plan)

- Drop default-method shims + `AuditContext::Unknown` once every call site is migrated.
- Inline audit expansions on Secrets-panel rows and History runs (reuse `list_audit_events` with filters).
- `relay audit export` CLI once a real consumer asks.
