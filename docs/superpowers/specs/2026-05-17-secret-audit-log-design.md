---
title: Relay secret-access audit log
date: 2026-05-17
status: ready
---

# Relay secret-access audit log

## Problem

The OS-keyring secrets feature shipped in v0.3.0 (`2026-05-02-keyring-secrets-design.md`) closed the "plaintext keys on disk" threat but left a follow-up question explicit in its non-goals: *who or what touched which key, and when?* Today a user has no way to answer "did anything read `THREADS_ACCESS_TOKEN` while I was away," "which job pulled `GITHUB_TOKEN` last," or "did I accidentally add `STRIPE_SECRET` to a job's allow-list yesterday."

As Relay moves toward a public open-source release, that visibility is also a trust dividend. Prospective users hand the app real API keys; an in-app audit log lets them verify that Relay only reads secrets when they expect it to, not opportunistically in the background.

## Goal

Append-only, in-app log of every secret-access event — read, write, delete, and allow-list change — with enough context to attribute each event to the job/run or UI action that caused it. Visible to the user as a Settings page so the feature is discoverable, not just present.

## Non-goals

- **Tamper-evidence (hash-chained rows).** Defer; comes up if/when an external audit requirement appears.
- **Export to JSONL / SIEM.** Defer; once the schema is stable, exporters are mechanical.
- **Retention / rotation policy.** v1 keeps everything; revisit if volume becomes a problem (unlikely on a desktop app).
- **Inline expansion** on Secrets-panel rows or History-page runs. Standalone Settings page only for v1.
- **Backfill** from the existing `runs` table. Past runs don't have per-key fetch records; backfilling would be lossy and misleading.
- **OS-level audit.** Malware running as the same user can read the keyring directly via `secret-tool`/libsecret, bypassing Relay entirely. That's a `auditd`-class problem, out of scope.

## Audience

Solo-dev users today; future team / multi-user later. Schema is designed so the multi-user migration is additive (add session/user tables, write into existing `principal` column) rather than a schema break.

## Threat model

Audit logging *adds* visibility; it does not change the existing secrets threat model. It defends against:

- **Silent misuse.** Malware running as the user can still read the keyring, but the audit log records that fetch — making the misuse non-silent.
- **Configuration drift.** "Did `GITHUB_TOKEN` get attached to a job I didn't intend?" becomes answerable.
- **Contributor regressions in OSS.** New code paths that bypass the decorator are caught by a CI check (see *AuditContext::Unknown* below).

It does **not** defend against:

- A compromised Relay binary itself — same caveat as the original keyring design.
- Direct keyring reads from outside Relay. Out of scope.

## Architecture

```
relay-run / Tauri commands
        │
        ▼
   AuditingBackend<B>      ← decorator; only chokepoint into secrets
     ├── inner: B          ← prod = KeyringBackend; tests = InMemoryBackend
     └── sink: Arc<dyn AuditSink>
                │
                ▼
        SqliteAuditSink    ← writes one row to audit_log
                │
                ▼
        relay.db / audit_log table
```

`SecretBackend` gains three context-aware methods. The existing methods stay as default-method shims that pass `AuditContext::Unknown`, so the change is source-compatible during migration:

```rust
pub trait SecretBackend: Send + Sync {
    fn set_with_context(&self, name: &str, value: &str, ctx: &AuditContext) -> SecretResult<()>;
    fn get_with_context(&self, name: &str, ctx: &AuditContext) -> SecretResult<Option<String>>;
    fn delete_with_context(&self, name: &str, ctx: &AuditContext) -> SecretResult<()>;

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

`AuditContext` enum:

```rust
pub enum AuditContext {
    JobRun  { job_id: String, run_id: String },
    UiReveal { session_id: Uuid },
    UiEdit   { session_id: Uuid },
    Import   { source: String },
    Unknown,
}
```

`AuditSink` trait (so tests can swap an `InMemoryAuditSink`):

```rust
pub trait AuditSink: Send + Sync {
    fn record(&self, event: AuditEvent) -> Result<(), AuditError>;
}
```

`AppState` gains:
- `secrets: Arc<AuditingBackend<KeyringBackend>>` (replaces the existing `Arc<dyn SecretBackend>`).
- `audit_sink: Arc<dyn AuditSink>` (exposed for the allow-list-change call site, which is not a backend op).
- `session_id: Uuid` (minted once per process at `AppState::new()`).

## Data model

New migration `crates/relay-core/migrations/0006_audit_log.sql`:

```sql
CREATE TABLE audit_log (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    ts              INTEGER NOT NULL,           -- Unix epoch milliseconds (matches existing schema)
    action          TEXT    NOT NULL,           -- 'get' | 'set' | 'delete' | 'allow_list_change'
    key_name        TEXT,                       -- nullable: allow_list_change has no single key
    principal       TEXT    NOT NULL DEFAULT 'local',
    context_kind    TEXT    NOT NULL,           -- 'job_run' | 'ui_reveal' | 'ui_edit' | 'import' | 'unknown'
    job_id          TEXT,                       -- nullable; set when context_kind='job_run'
    run_id          TEXT,                       -- nullable; set when context_kind='job_run'
    detail          TEXT,                       -- nullable JSON
    success         INTEGER NOT NULL,           -- 0 / 1
    error           TEXT                        -- nullable error message on failure
);

CREATE INDEX idx_audit_log_ts        ON audit_log(ts DESC);
CREATE INDEX idx_audit_log_key_name  ON audit_log(key_name);
CREATE INDEX idx_audit_log_job_run   ON audit_log(job_id, run_id);

UPDATE settings SET value = '6' WHERE key = 'schema_version';
```

Design notes:

- **No value column, ever.** A future contributor cannot accidentally insert a secret value because the schema has nowhere to put one.
- **`principal` defaulted to `'local'`.** Every row today is `local`; the column exists so the multi-user migration is additive.
- **`context_kind` is text**, not an FK. Self-contained rows survive deletions in `jobs` / `runs`.
- **Failures are first-class.** `success=0` rows with `error` populated are the most interesting entries when something is wrong.
- **Append-only by convention.** Not enforced by triggers; we wrote off tamper-evidence.
- **`set` create vs. update** is distinguished by checking `known_secret_keys` (the existing table that mirrors keyring entry names) for the name *before* the write. Cheap single-row lookup; no extra keyring round-trip.

`detail` payloads, by `action`:

| action | `detail` JSON |
|---|---|
| `get` (key found) | `null` |
| `get` (NoEntry) | `{"result": "not_found"}` |
| `set` (first) | `{"variant": "create"}` |
| `set` (overwrite) | `{"variant": "update"}` |
| `delete` | `null` |
| `import` | `{"source": "env_file:<path>", "imported_at": "<ts>"}` shared across the batch |
| `allow_list_change` | `{"job_id": "...", "old": [...], "new": [...]}` |

## Call sites and context flow

| Call site | File | Context constructed | Notes |
|---|---|---|---|
| Job injection | `crates/relay-run/src/main.rs::inject_secrets` | `JobRun { job_id, run_id }` | Signature gains `ctx: &AuditContext`; loop uses `get_with_context` |
| Reveal toggle | `src-tauri/src/commands/secrets.rs::get_secret` | `UiReveal { session_id }` | Pulled from `AppState` |
| Set / delete | `src-tauri/src/commands/secrets.rs::{set_secret, delete_secret}` | `UiEdit { session_id }` | One row per call |
| Env-file import | `src-tauri/src/commands/secrets.rs::import_env_file` | `Import { source: "env_file:<path>" }` | One row per imported key; all share `detail.source` |
| Allow-list change | Tauri command persisting a job's `secret_keys` | `UiEdit { session_id }` | **Emitted directly to `audit_sink`**, not via backend; no-op if old == new |

### Session ID

`Uuid::new_v4()` on `AppState::new()`. Lifetime = process. No persistence across restarts. When multi-user support lands later, `session_id` is replaced by an auth-session reference from a sessions table; the column's name is forward-looking.

### `AuditContext::Unknown` is a smell

The default-method shims that keep current `get()`/`set()`/`delete()` call sites compiling pass `&AuditContext::Unknown`. Any production code path constructing `Unknown` is a missed plumbing job. Defenses:

- **CI script** `scripts/check-no-unknown-context.sh` greps non-test Rust for `AuditContext::Unknown` and fails the build if it finds any. Cheap.
- **Long term**, once every call site is migrated, drop the default-method shims and delete the `Unknown` variant. Tracked as a follow-up post-v1.

## UI — Settings → Audit Log page

Route: `/settings/audit-log`, linked from the Settings sidebar alongside the existing Secrets entry.

Layout:

- **Top bar** — filter chips for `action` (get / set / delete / allow_list_change) and `context_kind` (job_run / ui_reveal / ui_edit / import), plus a `key_name` search input and a date-range selector (last 24h / 7d / 30d / all).
- **Body** — reverse-chronological virtualized list. Row: `ts` (relative + absolute on hover), action badge, `key_name` (or "—" for allow-list changes), context summary (e.g., `job: metrics-daily · run: a3f2…`), success/fail indicator. Click a row to expand `detail` JSON.
- **Empty state** — "No audit events yet. Relay will log secret access here as it happens."

Backend command: `list_audit_events(filter: AuditFilter, limit: u32, before_id: Option<i64>) -> Vec<AuditEventRow>`. Cursor-based pagination by `id` (monotonic) — avoids `OFFSET` cost. All filter combinations route through the same command.

Live updates: backend emits a `tauri::Event` `"audit_event_appended"` after each successful insert; the React page invalidates its TanStack Query cache via the existing `useRunEventsInvalidation`-style pattern. No polling.

## Error handling

**Audit writes never block secret operations.** The decorator runs the backend op first, captures the result, then attempts the audit insert:

```rust
fn get_with_context(&self, name: &str, ctx: &AuditContext) -> SecretResult<Option<String>> {
    let result = self.inner.get(name);
    let event = AuditEvent::from_get(name, ctx, &result);
    if let Err(e) = self.sink.record(event) {
        tracing::warn!(error = %e, "audit log write failed");
    }
    result
}
```

Rationale:

- The user's primary expectation is that secrets work. A full disk or locked DB must not break job execution.
- Backend errors are themselves audit events — `inner.get()` returning `Err` still produces a row with `success=0, error=<msg>`.
- Missing audit rows are visible as gaps in the `id` sequence — anomalous but not catastrophic.

No batching for v1. Secret access is low-volume; one event, one insert.

## Testing

| Layer | Test | What it proves |
|---|---|---|
| `AuditingBackend` unit | `get_with_context` records one row to `InMemoryAuditSink` with correct fields | Decorator emits on every op |
| `AuditingBackend` unit | Sink failure does not propagate to caller | Audit failures don't break secrets |
| `AuditingBackend` unit | Backend error → audit row with `success=0, error=…` | Failures captured, not swallowed |
| `inject_secrets` integration | Run with 3 allow-listed keys → 3 audit rows with matching `(job_id, run_id)` | Context plumbing end-to-end |
| Tauri command test | `get_secret` produces a `UiReveal` row with the current `session_id` | UI path correctly identified |
| Allow-list change | `save_job` with changed `secret_keys` writes one `allow_list_change` row with old/new in `detail` | Non-backend path emits to sink directly |
| Allow-list change | `save_job` with unchanged `secret_keys` writes zero rows | No-op edits don't spam the log |
| CI script | `check-no-unknown-context.sh` fails when non-test code uses `AuditContext::Unknown` | Plumbing regressions caught at PR time |

Schema test: `0006_audit_log.sql` runs cleanly against an empty DB and against current-state (post-`0005_secrets`).

### Manual smoke (post-merge)

Mirrors the v0.3.0 smoke checklist:

1. Create a secret in Settings → one `set` row with `UiEdit` context.
2. Click reveal → one `get` row with `UiReveal` context.
3. Run a job that uses 2 keys → two `get` rows with matching `JobRun` context, same `run_id`.
4. Toggle a key off in a job's allow-list, save → one `allow_list_change` row with the diff in `detail`.
5. Stop Relay, manually delete a keyring entry via `secret-tool`, run the job → one `get` row with `success=0, error=<NoEntry-ish>`.

## Open / follow-up items

- Drop the default-method shims and `AuditContext::Unknown` variant once all call sites are migrated.
- Inline audit expansions on Secrets-panel rows and History-page runs (reuse `list_audit_events` with filters).
- Optional `relay audit export` CLI once a real external consumer asks for it.
- Reassess retention if volume becomes a problem (it won't for a single-user desktop app at expected access frequencies).
