# Keyring Secrets Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace plaintext `~/.config/openclaw/env` with OS-keyring-backed secret storage, exposed in Settings + per-job allow-list in the Editor, injected into the job process env at run time.

**Architecture:** A `SecretBackend` trait in `relay-core` abstracts over the OS keyring (real impl: `keyring` crate against the Secret Service / Keychain / Credential Manager) and an in-memory impl for tests. Schema migration 0005 adds `jobs.secret_keys` (JSON array of names this job receives) and a `known_secret_keys` table that mirrors keyring entry names so the UI can list them without enumerating the OS keyring (no enumeration API on every platform). At run time, `relay-run` reads `secret_keys` for the job, fetches each value from the backend, and injects them as env vars on the spawned `claude` process. The post-run hook (`notify-cron`) inherits the same env automatically.

**Tech Stack:** Rust + sqlx (relay-core), `keyring` crate (cross-platform), Tauri v2 commands, React + react-query + sonner (frontend).

**Spec:** `docs/superpowers/specs/2026-05-02-keyring-secrets-design.md`

---

## File Structure

**New files:**

| Path | Responsibility |
|---|---|
| `crates/relay-core/migrations/0005_secrets.sql` | Adds `jobs.secret_keys` column + `known_secret_keys` table; bumps schema_version to 5 |
| `crates/relay-core/src/secrets.rs` | `SecretBackend` trait + `InMemoryBackend` (test) + `KeyringBackend` (production); `SecretError` |
| `src-tauri/src/commands/secrets.rs` | Tauri commands: `list_secret_names`, `get_secret`, `set_secret`, `delete_secret`, `import_env_file` |
| `src/components/SecretsPanel.tsx` | Reusable list-with-reveal-edit-delete + add modal; rendered inside Settings |
| `src/components/SecretRow.tsx` | Single row of SecretsPanel — owns reveal timer state |

**Modified files:**

| Path | Why |
|---|---|
| `crates/relay-core/Cargo.toml` | Add `keyring = "3"` dependency |
| `crates/relay-core/src/lib.rs` | `pub mod secrets;` re-exports |
| `crates/relay-core/src/errors.rs` | Add `SecretBackend` variant if propagated through `CoreError` |
| `crates/relay-core/src/job.rs` | Add `pub secret_keys: Vec<String>` to `Job`, `NewJob`, `JobPatch` |
| `crates/relay-core/src/db.rs` | Update `create_job` / `update_job` / `get_job` / `get_job_by_name` / `list_jobs` to read/write `secret_keys`; add `known_secret_keys` CRUD: `list_known_secret_names`, `record_known_secret_name`, `forget_known_secret_name` |
| `crates/relay-run/src/main.rs` | After loading job, fetch `secret_keys` via a `KeyringBackend` and merge into env BTreeMap before spawning |
| `src-tauri/src/state.rs` | Add `pub secrets: std::sync::Arc<dyn SecretBackend>` to `AppState` |
| `src-tauri/src/commands/mod.rs` | `pub mod secrets;` |
| `src-tauri/src/lib.rs` | Register the 5 secret commands in `invoke_handler!` |
| `src/lib/ipc.ts` | Add `listSecretNames`, `getSecret`, `setSecret`, `deleteSecret`, `importEnvFile` |
| `src/lib/queries.ts` | `useSecretNames`, `useSetSecret`, etc. |
| `src/types/relay.ts` | Extend `Job`, `NewJob`, `JobPatch` with `secret_keys: string[]` |
| `src/routes/Settings.tsx` | Render `<SecretsPanel />` between Scheduler and Uninstall sections |
| `src/routes/Editor.tsx` | New "Secrets" section with one checkbox per known secret, persisted in `form.secret_keys` |

---

## Task 1: Add keyring dependency + SecretBackend trait + InMemoryBackend

**Files:**
- Modify: `crates/relay-core/Cargo.toml`
- Create: `crates/relay-core/src/secrets.rs`
- Modify: `crates/relay-core/src/lib.rs`

- [ ] **Step 1.1: Add the keyring dependency**

Edit `crates/relay-core/Cargo.toml` — add to `[dependencies]`:

```toml
keyring = "3"
```

- [ ] **Step 1.2: Create `secrets.rs` with the trait and InMemoryBackend**

Create `crates/relay-core/src/secrets.rs`:

```rust
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("backend error: {0}")]
    Backend(String),
    #[error("secret `{0}` not found")]
    NotFound(String),
}

pub type SecretResult<T> = Result<T, SecretError>;

/// Storage abstraction for API keys / tokens. The production impl talks to the
/// OS keyring; tests use `InMemoryBackend`.
pub trait SecretBackend: Send + Sync {
    /// Stores `value` under `name`. Overwrites any existing entry.
    fn set(&self, name: &str, value: &str) -> SecretResult<()>;
    /// Returns the value, or `None` if no entry exists.
    fn get(&self, name: &str) -> SecretResult<Option<String>>;
    /// Removes the entry. No-op if it didn't exist.
    fn delete(&self, name: &str) -> SecretResult<()>;
}

/// In-memory backend for tests. Thread-safe.
#[derive(Debug, Default)]
pub struct InMemoryBackend {
    inner: Mutex<HashMap<String, String>>,
}

impl InMemoryBackend {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretBackend for InMemoryBackend {
    fn set(&self, name: &str, value: &str) -> SecretResult<()> {
        self.inner
            .lock()
            .map_err(|e| SecretError::Backend(e.to_string()))?
            .insert(name.to_string(), value.to_string());
        Ok(())
    }

    fn get(&self, name: &str) -> SecretResult<Option<String>> {
        Ok(self
            .inner
            .lock()
            .map_err(|e| SecretError::Backend(e.to_string()))?
            .get(name)
            .cloned())
    }

    fn delete(&self, name: &str) -> SecretResult<()> {
        self.inner
            .lock()
            .map_err(|e| SecretError::Backend(e.to_string()))?
            .remove(name);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_memory_set_get_roundtrip() {
        let backend = InMemoryBackend::new();
        backend.set("KEY", "value").unwrap();
        assert_eq!(backend.get("KEY").unwrap().as_deref(), Some("value"));
    }

    #[test]
    fn in_memory_get_missing_returns_none() {
        let backend = InMemoryBackend::new();
        assert!(backend.get("MISSING").unwrap().is_none());
    }

    #[test]
    fn in_memory_set_overwrites() {
        let backend = InMemoryBackend::new();
        backend.set("KEY", "first").unwrap();
        backend.set("KEY", "second").unwrap();
        assert_eq!(backend.get("KEY").unwrap().as_deref(), Some("second"));
    }

    #[test]
    fn in_memory_delete_removes_entry() {
        let backend = InMemoryBackend::new();
        backend.set("KEY", "value").unwrap();
        backend.delete("KEY").unwrap();
        assert!(backend.get("KEY").unwrap().is_none());
    }

    #[test]
    fn in_memory_delete_missing_is_noop() {
        let backend = InMemoryBackend::new();
        backend.delete("NEVER").unwrap();
    }
}
```

- [ ] **Step 1.3: Wire the module into the crate root**

Edit `crates/relay-core/src/lib.rs` — add `pub mod secrets;` next to the other `pub mod` lines.

- [ ] **Step 1.4: Run the tests**

```bash
cd ~/dev/relay && source ~/.cargo/env && cargo test -p relay-core secrets:: --offline
```

Expected: 5 tests pass.

- [ ] **Step 1.5: Run clippy**

```bash
cd ~/dev/relay && source ~/.cargo/env && cargo clippy -p relay-core --offline -- -D warnings
```

Expected: clean.

- [ ] **Step 1.6: Commit**

```bash
cd ~/dev/relay && git add crates/relay-core/Cargo.toml crates/relay-core/Cargo.lock crates/relay-core/src/secrets.rs crates/relay-core/src/lib.rs Cargo.lock && git commit -m "feat(core): SecretBackend trait + InMemoryBackend

Adds the abstraction the Settings UI and relay-run will both call into.
Production impl (KeyringBackend) lands in the next task."
```

---

## Task 2: KeyringBackend (production impl)

**Files:**
- Modify: `crates/relay-core/src/secrets.rs`

- [ ] **Step 2.1: Add the KeyringBackend struct and impl**

Append to `crates/relay-core/src/secrets.rs` (above the `#[cfg(test)]` block):

```rust
/// Production backend backed by the OS keyring (Secret Service on Linux,
/// Keychain on macOS, Credential Manager on Windows) via the `keyring` crate.
#[derive(Debug, Clone)]
pub struct KeyringBackend {
    service: String,
}

impl KeyringBackend {
    /// Standard production constructor — service name is `"relay-secrets"`.
    pub fn new() -> Self {
        Self { service: "relay-secrets".to_string() }
    }

    /// For tests and staging builds that want a separate namespace.
    pub fn with_service(service: impl Into<String>) -> Self {
        Self { service: service.into() }
    }

    fn entry(&self, name: &str) -> SecretResult<keyring::Entry> {
        keyring::Entry::new(&self.service, name)
            .map_err(|e| SecretError::Backend(format!("entry({name}): {e}")))
    }
}

impl Default for KeyringBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl SecretBackend for KeyringBackend {
    fn set(&self, name: &str, value: &str) -> SecretResult<()> {
        self.entry(name)?
            .set_password(value)
            .map_err(|e| SecretError::Backend(format!("set({name}): {e}")))
    }

    fn get(&self, name: &str) -> SecretResult<Option<String>> {
        match self.entry(name)?.get_password() {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(SecretError::Backend(format!("get({name}): {e}"))),
        }
    }

    fn delete(&self, name: &str) -> SecretResult<()> {
        match self.entry(name)?.delete_credential() {
            Ok(()) => Ok(()),
            Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(SecretError::Backend(format!("delete({name}): {e}"))),
        }
    }
}
```

- [ ] **Step 2.2: Add a guarded round-trip test**

Append to the `#[cfg(test)]` module:

```rust
    /// Round-trip through the real OS keyring. Skipped in CI / when no keyring
    /// is available (e.g. headless container) — `set()` returns Backend(...) and
    /// the test reports skip rather than failing. Run locally with a desktop
    /// session to actually exercise the path.
    #[test]
    fn keyring_roundtrip_when_available() {
        let backend = KeyringBackend::with_service("relay-secrets-test");
        let key = format!("RELAY_TEST_{}", std::process::id());
        match backend.set(&key, "abc123") {
            Ok(()) => {
                let got = backend.get(&key).expect("get after set");
                assert_eq!(got.as_deref(), Some("abc123"));
                backend.delete(&key).expect("cleanup");
                assert!(backend.get(&key).expect("get after delete").is_none());
            }
            Err(SecretError::Backend(msg)) => {
                eprintln!("skipping keyring test (no backend available): {msg}");
            }
            Err(other) => panic!("unexpected error: {other:?}"),
        }
    }
```

- [ ] **Step 2.3: Run tests**

```bash
cd ~/dev/relay && source ~/.cargo/env && cargo test -p relay-core secrets:: --offline
```

Expected: 5 in-memory tests pass + keyring round-trip either passes (desktop) or prints "skipping keyring test".

- [ ] **Step 2.4: Run clippy**

```bash
cd ~/dev/relay && source ~/.cargo/env && cargo clippy -p relay-core --offline -- -D warnings
```

Expected: clean.

- [ ] **Step 2.5: Commit**

```bash
cd ~/dev/relay && git add crates/relay-core/src/secrets.rs && git commit -m "feat(core): KeyringBackend implementation

Wraps the keyring crate. NoEntry is mapped to Ok(None) for get and Ok(())
for delete so callers can rely on idempotent semantics."
```

---

## Task 3: Migration 0005 — secret_keys + known_secret_keys

**Files:**
- Create: `crates/relay-core/migrations/0005_secrets.sql`

- [ ] **Step 3.1: Write the migration**

Create `crates/relay-core/migrations/0005_secrets.sql`:

```sql
-- Per-job allow-list of secret names this job receives at run time.
-- JSON array of strings, e.g. '["GITHUB_TOKEN","NTFY_TOPIC"]'.
ALTER TABLE jobs ADD COLUMN secret_keys TEXT NOT NULL DEFAULT '[]';

-- Mirror of secret names that exist in the OS keyring. The keyring itself
-- has no portable enumeration API, so we keep the names (NOT the values)
-- here so the Editor can show a checkbox per known secret without ever
-- reading the keyring on render.
CREATE TABLE known_secret_keys (
  id          INTEGER PRIMARY KEY AUTOINCREMENT,
  name        TEXT NOT NULL UNIQUE,
  created_at  INTEGER NOT NULL
);

CREATE INDEX idx_known_secret_keys_name ON known_secret_keys(name);

UPDATE settings SET value = '5' WHERE key = 'schema_version';
```

- [ ] **Step 3.2: Verify migration runs in the in-memory DB test**

```bash
cd ~/dev/relay && source ~/.cargo/env && cargo test -p relay-core repo_opens_and_migrates_in_memory --offline
```

Expected: PASS.

- [ ] **Step 3.3: Verify it runs against your real DB (no data loss)**

```bash
cp ~/.local/share/relay/relay.db ~/.local/share/relay/relay.db.bak-pre-0005
python3 -c "import sqlite3; c=sqlite3.connect('/home/jace/.local/share/relay/relay.db'); print('schema_version=', c.execute(\"SELECT value FROM settings WHERE key='schema_version'\").fetchone()[0])"
```

Note the schema_version. After Task 8 (which builds and reinstalls the .deb), this should be `5`. Until then it stays at `4` because the live binary is still v0.2.0.

- [ ] **Step 3.4: Commit**

```bash
cd ~/dev/relay && git add crates/relay-core/migrations/0005_secrets.sql && git commit -m "feat(core): migration 0005 — jobs.secret_keys + known_secret_keys"
```

---

## Task 4: Job model — add secret_keys field

**Files:**
- Modify: `crates/relay-core/src/job.rs`

- [ ] **Step 4.1: Add field to Job**

Edit `crates/relay-core/src/job.rs`. After the `post_run_hook` line in the `Job` struct (line 21), insert:

```rust
    #[sqlx(json)]
    pub secret_keys: Vec<String>,
```

- [ ] **Step 4.2: Add field to NewJob**

After `post_run_hook` in `NewJob` (line 41), insert:

```rust
    #[serde(default)]
    pub secret_keys: Vec<String>,
```

- [ ] **Step 4.3: Add field to JobPatch**

After `post_run_hook` in `JobPatch` (line 57), insert:

```rust
    pub secret_keys: Option<Vec<String>>,
```

- [ ] **Step 4.4: Run check**

```bash
cd ~/dev/relay && source ~/.cargo/env && cargo check -p relay-core --offline
```

Expected: errors in `db.rs` referencing missing `secret_keys` in queries — that's Task 5. Don't fix here.

- [ ] **Step 4.5: Commit**

```bash
cd ~/dev/relay && git add crates/relay-core/src/job.rs && git commit -m "feat(core): add secret_keys field to Job, NewJob, JobPatch"
```

---

## Task 5: db.rs — wire secret_keys through job CRUD

**Files:**
- Modify: `crates/relay-core/src/db.rs`

- [ ] **Step 5.1: Update INSERT in `create_job`**

In `db.rs`, replace the INSERT statement (around lines 75–101) so the column list and values include `secret_keys`. The full updated query:

```rust
        sqlx::query(
            "INSERT INTO jobs (id, name, cron, prompt_path, enabled, model, cwd, \
             allowed_tools, mcp, env, timeout_sec, dangerously_skip_permissions, \
             post_run_hook, secret_keys, created_at, updated_at) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
        )
        .bind(&id)
        .bind(&new.name)
        .bind(&new.cron)
        .bind(prompt_path.to_string_lossy().to_string())
        .bind(new.enabled as i64)
        .bind(new.model.as_deref())
        .bind(new.cwd.as_deref())
        .bind(
            new.allowed_tools
                .as_ref()
                .map(|v| serde_json::to_string(v).unwrap()),
        )
        .bind(new.mcp.as_ref().map(|v| serde_json::to_string(v).unwrap()))
        .bind(new.env.as_ref().map(|v| serde_json::to_string(v).unwrap()))
        .bind(new.timeout_sec.unwrap_or(600))
        .bind(new.dangerously_skip_permissions as i64)
        .bind(new.post_run_hook.as_deref())
        .bind(serde_json::to_string(&new.secret_keys).unwrap())
        .bind(now)
        .bind(now)
        .execute(&mut *tx)
        .await?;
```

- [ ] **Step 5.2: Update SELECT lists in `get_job`, `get_job_by_name`, `list_jobs`**

For each of the four SELECT statements (one in `get_job`, one in `get_job_by_name`, two in `list_jobs`), insert `secret_keys` after `post_run_hook` in the column list. Example for `get_job`:

```rust
        let row: Option<Job> = sqlx::query_as::<_, Job>(
            "SELECT id, name, cron, prompt_path, \
             CAST(enabled AS BOOLEAN) AS enabled, \
             model, cwd, allowed_tools, mcp, env, timeout_sec, \
             CAST(dangerously_skip_permissions AS BOOLEAN) AS dangerously_skip_permissions, \
             post_run_hook, secret_keys, \
             deleted_at, created_at, updated_at FROM jobs WHERE id = ?1",
        )
```

Apply the same `post_run_hook, secret_keys, ` insertion in `get_job_by_name` and both branches of `list_jobs`.

- [ ] **Step 5.3: Update UPDATE in `update_job`**

In `update_job` (around lines 162–217), add the patch-merge line after `post_run_hook`:

```rust
        let secret_keys = patch.secret_keys.unwrap_or(current.secret_keys.clone());
```

Then update the UPDATE SQL and bindings:

```rust
        sqlx::query(
            "UPDATE jobs SET name=?1, cron=?2, enabled=?3, model=?4, cwd=?5, \
             allowed_tools=?6, mcp=?7, env=?8, timeout_sec=?9, \
             dangerously_skip_permissions=?10, post_run_hook=?11, \
             secret_keys=?12, updated_at=?13 WHERE id=?14",
        )
        .bind(&name)
        .bind(&cron)
        .bind(enabled as i64)
        .bind(model.as_deref())
        .bind(cwd.as_deref())
        .bind(
            allowed_tools
                .as_ref()
                .map(|v| serde_json::to_string(v).unwrap()),
        )
        .bind(mcp.as_ref().map(|v| serde_json::to_string(v).unwrap()))
        .bind(env.as_ref().map(|v| serde_json::to_string(v).unwrap()))
        .bind(timeout_sec)
        .bind(dangerously_skip_permissions as i64)
        .bind(post_run_hook.as_deref())
        .bind(serde_json::to_string(&secret_keys).unwrap())
        .bind(now)
        .bind(id)
        .execute(&mut *tx)
        .await?;
```

- [ ] **Step 5.4: Add a TDD test for the round-trip**

Append to the `#[cfg(test)]` module in `crates/relay-core/src/lib.rs` (or in `db.rs`'s test module if one exists — look for the existing `repo_opens_and_migrates_in_memory` test and add this nearby):

```rust
    #[tokio::test]
    async fn job_secret_keys_roundtrip() {
        let dirs = crate::paths::Dirs {
            data: tempfile::tempdir().unwrap().path().to_path_buf(),
            config: tempfile::tempdir().unwrap().path().to_path_buf(),
        };
        dirs.ensure().unwrap();
        let repo = crate::db::Repo::open_in_memory().await.unwrap();
        let new = crate::job::NewJob {
            name: "with-secrets".into(),
            cron: "0 9 * * *".into(),
            prompt_body: "do thing".into(),
            enabled: true,
            model: None, cwd: None,
            allowed_tools: None, mcp: None, env: None,
            timeout_sec: None,
            dangerously_skip_permissions: false,
            post_run_hook: None,
            secret_keys: vec!["GITHUB_TOKEN".into(), "NTFY_TOPIC".into()],
        };
        let job = repo.create_job(&dirs, new).await.unwrap();
        assert_eq!(job.secret_keys, vec!["GITHUB_TOKEN", "NTFY_TOPIC"]);

        let got = repo.get_job(&job.id).await.unwrap();
        assert_eq!(got.secret_keys, vec!["GITHUB_TOKEN", "NTFY_TOPIC"]);
    }
```

If `Dirs` shape differs from the example, mirror whatever the existing test uses for `dirs`.

- [ ] **Step 5.5: Run all relay-core tests**

```bash
cd ~/dev/relay && source ~/.cargo/env && cargo test -p relay-core --offline
```

Expected: all pre-existing tests + the new `job_secret_keys_roundtrip` pass.

- [ ] **Step 5.6: Commit**

```bash
cd ~/dev/relay && git add crates/relay-core/src/db.rs crates/relay-core/src/lib.rs && git commit -m "feat(core): persist secret_keys through job CRUD

Adds secret_keys to all SELECT column lists, INSERT in create_job, UPDATE
in update_job. Round-trip test verifies the JSON serialization survives a
write+read cycle."
```

---

## Task 6: db.rs — known_secret_keys CRUD

**Files:**
- Modify: `crates/relay-core/src/db.rs`

- [ ] **Step 6.1: Add the three repo methods**

In `crates/relay-core/src/db.rs`, after `settings_set` (around line 62), add:

```rust
    /// Returns all known secret names sorted ascending. Used by the Editor
    /// to render checkbox rows and by Settings to render the secrets list.
    pub async fn list_known_secret_names(&self) -> CoreResult<Vec<String>> {
        let rows: Vec<(String,)> =
            sqlx::query_as("SELECT name FROM known_secret_keys ORDER BY name ASC")
                .fetch_all(&self.pool)
                .await?;
        Ok(rows.into_iter().map(|(n,)| n).collect())
    }

    /// Inserts `name` if not already present. Idempotent — re-recording a
    /// known name is a no-op (used during env-file import).
    pub async fn record_known_secret_name(&self, name: &str) -> CoreResult<()> {
        let now = chrono::Utc::now().timestamp_millis();
        sqlx::query(
            "INSERT INTO known_secret_keys(name, created_at) VALUES(?1, ?2) \
             ON CONFLICT(name) DO NOTHING",
        )
        .bind(name)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Removes `name` from the catalogue. The actual keyring entry must be
    /// deleted by the caller via `SecretBackend::delete`.
    pub async fn forget_known_secret_name(&self, name: &str) -> CoreResult<()> {
        sqlx::query("DELETE FROM known_secret_keys WHERE name = ?1")
            .bind(name)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
```

- [ ] **Step 6.2: TDD test**

Append to the test module (same place as Task 5 test):

```rust
    #[tokio::test]
    async fn known_secret_names_crud() {
        let repo = crate::db::Repo::open_in_memory().await.unwrap();
        assert!(repo.list_known_secret_names().await.unwrap().is_empty());

        repo.record_known_secret_name("GITHUB_TOKEN").await.unwrap();
        repo.record_known_secret_name("NTFY_TOPIC").await.unwrap();
        repo.record_known_secret_name("GITHUB_TOKEN").await.unwrap(); // idempotent
        let listed = repo.list_known_secret_names().await.unwrap();
        assert_eq!(listed, vec!["GITHUB_TOKEN", "NTFY_TOPIC"]);

        repo.forget_known_secret_name("GITHUB_TOKEN").await.unwrap();
        assert_eq!(
            repo.list_known_secret_names().await.unwrap(),
            vec!["NTFY_TOPIC"]
        );

        // Forgetting a name that was never recorded is a no-op.
        repo.forget_known_secret_name("NEVER_EXISTED").await.unwrap();
    }
```

- [ ] **Step 6.3: Run tests**

```bash
cd ~/dev/relay && source ~/.cargo/env && cargo test -p relay-core --offline
```

Expected: PASS.

- [ ] **Step 6.4: Commit**

```bash
cd ~/dev/relay && git add crates/relay-core/src/db.rs crates/relay-core/src/lib.rs && git commit -m "feat(core): known_secret_keys CRUD on Repo

list / record / forget. record is idempotent via ON CONFLICT DO NOTHING.
forget is also idempotent (DELETE on a nonexistent row is a no-op)."
```

---

## Task 7: relay-run — fetch and inject secrets at run time

**Files:**
- Modify: `crates/relay-run/src/main.rs`

- [ ] **Step 7.1: Find the env-build site**

Open `crates/relay-run/src/main.rs`. Locate the block around line 159 where `env` is constructed:

```rust
    let mut env: BTreeMap<String, String> = std::env::vars().collect();
    if let Some(extra) = &job.env {
        for (k, v) in extra {
            env.insert(k.clone(), v.clone());
        }
    }
```

- [ ] **Step 7.2: Inject secrets after the existing env merge**

Immediately after the `if let Some(extra)` block, insert:

```rust
    // Inject allow-listed secrets from the OS keyring. Per-key fetch failures
    // log at WARN and do NOT fail the run — the underlying API call inside
    // the job will surface a clear error if a required token is missing.
    if !job.secret_keys.is_empty() {
        let backend = relay_core::secrets::KeyringBackend::new();
        for key_name in &job.secret_keys {
            match backend.get(key_name) {
                Ok(Some(value)) => {
                    env.insert(key_name.clone(), value);
                }
                Ok(None) => {
                    tracing::warn!(
                        "secret `{}`: not present in keyring; job will run without it",
                        key_name
                    );
                }
                Err(e) => {
                    tracing::warn!("secret `{}`: keyring fetch failed: {:#}", key_name, e);
                }
            }
        }
    }
```

- [ ] **Step 7.3: Add a unit test using InMemoryBackend**

The current code path constructs `KeyringBackend` directly, which makes unit testing the injection awkward. Refactor the injection block into a free function that takes a backend ref, then call it from `main`:

Add this helper somewhere in `main.rs` (above `main`):

```rust
fn inject_secrets(
    env: &mut BTreeMap<String, String>,
    secret_keys: &[String],
    backend: &dyn relay_core::secrets::SecretBackend,
) {
    for key_name in secret_keys {
        match backend.get(key_name) {
            Ok(Some(value)) => {
                env.insert(key_name.clone(), value);
            }
            Ok(None) => {
                tracing::warn!(
                    "secret `{}`: not present in keyring; job will run without it",
                    key_name
                );
            }
            Err(e) => {
                tracing::warn!("secret `{}`: keyring fetch failed: {:#}", key_name, e);
            }
        }
    }
}
```

Then replace the inline block in step 7.2 with:

```rust
    if !job.secret_keys.is_empty() {
        let backend = relay_core::secrets::KeyringBackend::new();
        inject_secrets(&mut env, &job.secret_keys, &backend);
    }
```

Add a test in the `#[cfg(test)] mod tests` block at the bottom of `main.rs`:

```rust
    #[test]
    fn inject_secrets_adds_present_keys() {
        let backend = relay_core::secrets::InMemoryBackend::new();
        backend.set("GITHUB_TOKEN", "ghp_xyz").unwrap();
        let mut env = std::collections::BTreeMap::new();
        inject_secrets(&mut env, &["GITHUB_TOKEN".into()], &backend);
        assert_eq!(env.get("GITHUB_TOKEN").map(String::as_str), Some("ghp_xyz"));
    }

    #[test]
    fn inject_secrets_skips_missing_keys_without_failing() {
        let backend = relay_core::secrets::InMemoryBackend::new();
        let mut env = std::collections::BTreeMap::new();
        inject_secrets(&mut env, &["GITHUB_TOKEN".into()], &backend);
        assert!(env.get("GITHUB_TOKEN").is_none());
    }
```

- [ ] **Step 7.4: Run tests**

```bash
cd ~/dev/relay && source ~/.cargo/env && cargo test -p relay-run --offline
```

Expected: existing tests + 2 new tests pass.

- [ ] **Step 7.5: Run clippy on the workspace**

```bash
cd ~/dev/relay && source ~/.cargo/env && cargo clippy --workspace --offline -- -D warnings
```

Expected: clean.

- [ ] **Step 7.6: Commit**

```bash
cd ~/dev/relay && git add crates/relay-run/src/main.rs && git commit -m "feat(relay-run): inject allow-listed secrets into job env

Pulls each key in job.secret_keys from the OS keyring and adds it to the
process env before spawning claude. Per-key failures log at WARN and the
run continues — the API call inside the job surfaces the clear error."
```

---

## Task 8: AppState — own a SecretBackend

**Files:**
- Modify: `src-tauri/src/state.rs`

- [ ] **Step 8.1: Add the field and initialize it**

Edit `src-tauri/src/state.rs`. Replace the `AppState` struct and `initialize` impl:

```rust
use relay_core::{db::Repo, paths::Dirs, secrets::{KeyringBackend, SecretBackend}};
use relay_scheduler::SchedulerDriver;
use std::path::PathBuf;
use std::sync::Arc;

pub struct AppState {
    pub repo: Repo,
    pub dirs: Dirs,
    pub scheduler: Box<dyn SchedulerDriver>,
    pub runner_path: PathBuf,
    pub secrets: Arc<dyn SecretBackend>,
}

impl AppState {
    pub async fn initialize() -> anyhow::Result<Self> {
        let dirs = Dirs::resolve()?;
        dirs.ensure()?;
        let repo = Repo::open_file(&dirs.db_path()).await?;
        let scheduler = relay_scheduler::default_driver()?;
        let runner_path = resolve_runner_path()?;
        let secrets: Arc<dyn SecretBackend> = Arc::new(KeyringBackend::new());
        Ok(Self {
            repo,
            dirs,
            scheduler,
            runner_path,
            secrets,
        })
    }
}
```

Keep the existing `resolve_runner_path` function and its tests untouched.

- [ ] **Step 8.2: Run check**

```bash
cd ~/dev/relay && source ~/.cargo/env && cargo check -p relay --offline
```

Expected: errors only in commands not yet using `secrets` — that's Task 9. Ignore for now.

- [ ] **Step 8.3: Commit**

```bash
cd ~/dev/relay && git add src-tauri/src/state.rs && git commit -m "feat(tauri): AppState owns an Arc<dyn SecretBackend>"
```

---

## Task 9: Tauri commands — secrets module

**Files:**
- Create: `src-tauri/src/commands/secrets.rs`
- Modify: `src-tauri/src/commands/mod.rs`
- Modify: `src-tauri/src/lib.rs`

- [ ] **Step 9.1: Create the secrets command module**

Create `src-tauri/src/commands/secrets.rs`:

```rust
use crate::commands::jobs::ApiError;
use crate::state::AppState;
use serde::Deserialize;

#[tauri::command]
pub async fn list_secret_names(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<String>, ApiError> {
    Ok(state.repo.list_known_secret_names().await?)
}

#[tauri::command]
pub async fn get_secret(
    state: tauri::State<'_, AppState>,
    name: String,
) -> Result<Option<String>, ApiError> {
    state
        .secrets
        .get(&name)
        .map_err(|e| ApiError::Internal { message: e.to_string() })
}

#[derive(Debug, Deserialize)]
pub struct SetSecretArgs {
    pub name: String,
    pub value: String,
}

#[tauri::command]
pub async fn set_secret(
    state: tauri::State<'_, AppState>,
    args: SetSecretArgs,
) -> Result<(), ApiError> {
    if args.name.trim().is_empty() {
        return Err(ApiError::Validation {
            field: "name".into(),
            message: "must not be empty".into(),
        });
    }
    state
        .secrets
        .set(&args.name, &args.value)
        .map_err(|e| ApiError::Internal { message: e.to_string() })?;
    state.repo.record_known_secret_name(&args.name).await?;
    Ok(())
}

#[tauri::command]
pub async fn delete_secret(
    state: tauri::State<'_, AppState>,
    name: String,
) -> Result<(), ApiError> {
    state
        .secrets
        .delete(&name)
        .map_err(|e| ApiError::Internal { message: e.to_string() })?;
    state.repo.forget_known_secret_name(&name).await?;
    Ok(())
}

#[derive(Debug, Deserialize)]
pub struct ImportEnvFileArgs {
    pub path: String,
}

/// Reads a KEY=VALUE env file (skipping blanks and `#`-prefixed comments)
/// and writes each entry to keyring + known_secret_keys. Source file is
/// left untouched. Returns the number of secrets imported.
#[tauri::command]
pub async fn import_env_file(
    state: tauri::State<'_, AppState>,
    args: ImportEnvFileArgs,
) -> Result<u32, ApiError> {
    let contents = std::fs::read_to_string(&args.path).map_err(|e| ApiError::Validation {
        field: "path".into(),
        message: format!("read failed: {e}"),
    })?;
    let mut count = 0u32;
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let key = k.trim();
        // Strip optional surrounding quotes from value.
        let value = v.trim().trim_matches(|c| c == '"' || c == '\'');
        if key.is_empty() {
            continue;
        }
        state
            .secrets
            .set(key, value)
            .map_err(|e| ApiError::Internal { message: e.to_string() })?;
        state.repo.record_known_secret_name(key).await?;
        count += 1;
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    // Pure parsing helper extracted so we can test without a Tauri State
    // and without touching the keyring.
    fn parse_env_lines(contents: &str) -> Vec<(String, String)> {
        contents
            .lines()
            .filter_map(|line| {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    return None;
                }
                let (k, v) = trimmed.split_once('=')?;
                let key = k.trim().to_string();
                let value = v
                    .trim()
                    .trim_matches(|c| c == '"' || c == '\'')
                    .to_string();
                if key.is_empty() {
                    return None;
                }
                Some((key, value))
            })
            .collect()
    }

    #[test]
    fn skips_blank_and_comment_lines() {
        let input = "# leading comment\n\nGITHUB_TOKEN=abc\n   # indented comment\nNTFY_TOPIC=xyz\n";
        let parsed = parse_env_lines(input);
        assert_eq!(
            parsed,
            vec![
                ("GITHUB_TOKEN".to_string(), "abc".to_string()),
                ("NTFY_TOPIC".to_string(), "xyz".to_string()),
            ]
        );
    }

    #[test]
    fn strips_surrounding_quotes() {
        let parsed = parse_env_lines("DOUBLE=\"hello\"\nSINGLE='world'\n");
        assert_eq!(parsed[0].1, "hello");
        assert_eq!(parsed[1].1, "world");
    }
}
```

- [ ] **Step 9.2: Register the module**

Edit `src-tauri/src/commands/mod.rs`. Add:

```rust
pub mod secrets;
```

- [ ] **Step 9.3: Register the commands in invoke_handler**

Edit `src-tauri/src/lib.rs`. Inside `tauri::generate_handler![ ... ]` (around line 37), append:

```rust
            commands::secrets::list_secret_names,
            commands::secrets::get_secret,
            commands::secrets::set_secret,
            commands::secrets::delete_secret,
            commands::secrets::import_env_file,
```

- [ ] **Step 9.4: Run tests + check**

```bash
cd ~/dev/relay && source ~/.cargo/env && cargo test -p relay --offline && cargo clippy --workspace --offline -- -D warnings
```

Expected: PASS + clippy clean.

- [ ] **Step 9.5: Commit**

```bash
cd ~/dev/relay && git add src-tauri/src/commands/mod.rs src-tauri/src/commands/secrets.rs src-tauri/src/lib.rs && git commit -m "feat(tauri): commands for secrets management

list/get/set/delete + import_env_file. Set and delete keep keyring and
known_secret_keys in sync. Import is line-based, tolerates quotes,
comments, and blanks."
```

---

## Task 10: Frontend types + IPC + queries

**Files:**
- Modify: `src/types/relay.ts`
- Modify: `src/lib/ipc.ts`
- Modify: `src/lib/queries.ts`

- [ ] **Step 10.1: Extend Job/NewJob/JobPatch types**

Edit `src/types/relay.ts`. Add `secret_keys: string[];` to the `Job` interface (after `post_run_hook: string | null;`). Same for `NewJob`. For `JobPatch`, add `secret_keys?: string[];` (optional).

- [ ] **Step 10.2: Add secret IPC functions**

Edit `src/lib/ipc.ts`. Inside the `ipc` object, append before the closing brace:

```ts
  listSecretNames: () => invoke<string[]>("list_secret_names"),
  getSecret: (name: string) => invoke<string | null>("get_secret", { name }),
  setSecret: (name: string, value: string) =>
    invoke<void>("set_secret", { args: { name, value } }),
  deleteSecret: (name: string) => invoke<void>("delete_secret", { name }),
  importEnvFile: (path: string) =>
    invoke<number>("import_env_file", { args: { path } }),
```

- [ ] **Step 10.3: Add react-query hooks**

Edit `src/lib/queries.ts`. Add (use existing useQuery / useMutation imports already present in the file — do not add duplicate imports):

```ts
export function useSecretNames() {
  return useQuery({
    queryKey: ["secret-names"],
    queryFn: () => ipc.listSecretNames(),
    staleTime: 30_000,
  });
}

export function useSetSecret() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ name, value }: { name: string; value: string }) =>
      ipc.setSecret(name, value),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["secret-names"] }),
  });
}

export function useDeleteSecret() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (name: string) => ipc.deleteSecret(name),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["secret-names"] }),
  });
}

export function useImportEnvFile() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (path: string) => ipc.importEnvFile(path),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["secret-names"] }),
  });
}
```

- [ ] **Step 10.4: Type-check**

```bash
cd ~/dev/relay && pnpm tsc --noEmit
```

Expected: clean.

- [ ] **Step 10.5: Commit**

```bash
cd ~/dev/relay && git add src/types/relay.ts src/lib/ipc.ts src/lib/queries.ts && git commit -m "feat(ui): types, IPC, and react-query hooks for secrets"
```

---

## Task 11: SecretsPanel component

**Files:**
- Create: `src/components/SecretsPanel.tsx`
- Create: `src/components/SecretRow.tsx`

- [ ] **Step 11.1: Create the row component**

Create `src/components/SecretRow.tsx`:

```tsx
import { useEffect, useState } from "react";
import { EyeIcon, EyeOffIcon, PencilIcon, TrashIcon } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { ipc } from "@/lib/ipc";
import { useDeleteSecret } from "@/lib/queries";

const REVEAL_MS = 10_000;

export function SecretRow({ name, onEdit }: { name: string; onEdit: (name: string) => void }) {
  const [revealed, setRevealed] = useState<string | null>(null);
  const del = useDeleteSecret();

  useEffect(() => {
    if (revealed === null) return;
    const t = setTimeout(() => setRevealed(null), REVEAL_MS);
    return () => clearTimeout(t);
  }, [revealed]);

  async function onReveal() {
    try {
      const v = await ipc.getSecret(name);
      setRevealed(v ?? "");
    } catch (e) {
      toast.error(`Reveal failed: ${e}`);
    }
  }

  async function onDelete() {
    if (!confirm(`Delete secret "${name}"? This removes it from the OS keyring.`)) return;
    try {
      await del.mutateAsync(name);
      toast.success(`Deleted ${name}`);
    } catch (e) {
      toast.error(`Delete failed: ${e}`);
    }
  }

  return (
    <div className="flex items-center gap-3 py-2 border-b last:border-b-0">
      <div className="flex-1 font-mono text-sm">{name}</div>
      <div className="font-mono text-xs text-muted-foreground min-w-[120px]">
        {revealed === null ? "••••••••" : revealed || <em>(empty)</em>}
      </div>
      <Button size="sm" variant="ghost" onClick={onReveal} title="Reveal for 10s">
        {revealed === null ? <EyeIcon className="size-4" /> : <EyeOffIcon className="size-4" />}
      </Button>
      <Button size="sm" variant="ghost" onClick={() => onEdit(name)} title="Edit">
        <PencilIcon className="size-4" />
      </Button>
      <Button size="sm" variant="ghost" onClick={onDelete} title="Delete">
        <TrashIcon className="size-4" />
      </Button>
    </div>
  );
}
```

- [ ] **Step 11.2: Create the panel**

Create `src/components/SecretsPanel.tsx`:

```tsx
import { useState } from "react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle,
} from "@/components/ui/dialog";
import { ipc } from "@/lib/ipc";
import { useSecretNames, useSetSecret, useImportEnvFile } from "@/lib/queries";
import { SecretRow } from "./SecretRow";

export function SecretsPanel() {
  const { data: names = [], isLoading } = useSecretNames();
  const setSecret = useSetSecret();
  const importEnv = useImportEnvFile();

  const [editing, setEditing] = useState<string | null>(null);
  const [nameInput, setNameInput] = useState("");
  const [valueInput, setValueInput] = useState("");
  const [importPath, setImportPath] = useState("/home/jace/.config/openclaw/env");
  const [showImport, setShowImport] = useState(false);

  function openAdd() {
    setEditing(null);
    setNameInput("");
    setValueInput("");
  }

  async function openEdit(name: string) {
    const current = await ipc.getSecret(name);
    setEditing(name);
    setNameInput(name);
    setValueInput(current ?? "");
  }

  async function onSave() {
    if (!nameInput.trim()) {
      toast.error("Name is required");
      return;
    }
    try {
      await setSecret.mutateAsync({ name: nameInput.trim(), value: valueInput });
      toast.success(editing ? `Updated ${editing}` : `Added ${nameInput.trim()}`);
      setEditing(null);
      setNameInput("");
      setValueInput("");
    } catch (e) {
      toast.error(`Save failed: ${e}`);
    }
  }

  async function onImport() {
    try {
      const n = await importEnv.mutateAsync(importPath);
      toast.success(`Imported ${n} ${n === 1 ? "secret" : "secrets"} from ${importPath}`);
      setShowImport(false);
    } catch (e) {
      toast.error(`Import failed: ${e}`);
    }
  }

  return (
    <section className="space-y-3">
      <div className="flex items-center justify-between">
        <h2 className="font-semibold">Secrets</h2>
        <div className="flex gap-2">
          <Button size="sm" variant="outline" onClick={() => setShowImport(true)}>
            Import from env file
          </Button>
          <Button size="sm" onClick={openAdd}>+ Add secret</Button>
        </div>
      </div>
      <p className="text-xs text-muted-foreground max-w-md">
        Stored in the OS keyring. Per-job opt-in via the Editor's Secrets section.
      </p>
      <div className="border rounded-md px-3">
        {isLoading ? (
          <p className="text-sm text-muted-foreground py-4">Loading…</p>
        ) : names.length === 0 ? (
          <p className="text-sm text-muted-foreground py-4">
            No secrets yet. Add one or import from an env file.
          </p>
        ) : (
          names.map((n) => <SecretRow key={n} name={n} onEdit={openEdit} />)
        )}
      </div>

      <Dialog
        open={editing !== null || (nameInput !== "" && editing === null)}
        onOpenChange={(open) => {
          if (!open) {
            setEditing(null);
            setNameInput("");
            setValueInput("");
          }
        }}
      >
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{editing ? `Edit ${editing}` : "Add secret"}</DialogTitle>
          </DialogHeader>
          <div className="space-y-3">
            <div className="space-y-1">
              <Label>Name</Label>
              <Input
                value={nameInput}
                disabled={editing !== null}
                onChange={(e) => setNameInput(e.target.value)}
                placeholder="GITHUB_TOKEN"
              />
            </div>
            <div className="space-y-1">
              <Label>Value</Label>
              <Input
                type="password"
                value={valueInput}
                onChange={(e) => setValueInput(e.target.value)}
              />
            </div>
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => { setEditing(null); setNameInput(""); setValueInput(""); }}>
              Cancel
            </Button>
            <Button onClick={onSave}>Save</Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <Dialog open={showImport} onOpenChange={setShowImport}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>Import from env file</DialogTitle>
          </DialogHeader>
          <p className="text-sm text-muted-foreground">
            Reads <span className="font-mono">KEY=VALUE</span> lines and writes
            each to the OS keyring. Source file is left untouched.
          </p>
          <div className="space-y-1">
            <Label>Path</Label>
            <Input value={importPath} onChange={(e) => setImportPath(e.target.value)} />
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => setShowImport(false)}>Cancel</Button>
            <Button onClick={onImport}>Import</Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </section>
  );
}
```

- [ ] **Step 11.3: Type-check**

```bash
cd ~/dev/relay && pnpm tsc --noEmit
```

Expected: clean.

- [ ] **Step 11.4: Commit**

```bash
cd ~/dev/relay && git add src/components/SecretRow.tsx src/components/SecretsPanel.tsx && git commit -m "feat(ui): SecretsPanel + SecretRow components

Reveal-then-mask (10s timer), edit modal pre-fills current value, delete
confirms before keyring removal, import-from-env-file modal defaults to
~/.config/openclaw/env."
```

---

## Task 12: Wire SecretsPanel into Settings

**Files:**
- Modify: `src/routes/Settings.tsx`

- [ ] **Step 12.1: Import and render the panel**

Edit `src/routes/Settings.tsx`. Add at the top:

```tsx
import { SecretsPanel } from "@/components/SecretsPanel";
```

Then between the Scheduler section and the Uninstall section, insert:

```tsx
      <SecretsPanel />
```

- [ ] **Step 12.2: Type-check**

```bash
cd ~/dev/relay && pnpm tsc --noEmit
```

Expected: clean.

- [ ] **Step 12.3: Commit**

```bash
cd ~/dev/relay && git add src/routes/Settings.tsx && git commit -m "feat(ui): render SecretsPanel in Settings"
```

---

## Task 13: Editor — per-job secret allow-list checkboxes

**Files:**
- Modify: `src/routes/Editor.tsx`

- [ ] **Step 13.1: Add secret_keys to defaultForm**

Edit `src/routes/Editor.tsx`. In `defaultForm` (around line 14), after `post_run_hook: null,`, add:

```tsx
  secret_keys: [],
```

- [ ] **Step 13.2: Pull secret_keys from the loaded job**

In the `useEffect` that copies `job` into form (around line 56), after `post_run_hook: job.post_run_hook,`, add:

```tsx
      secret_keys: job.secret_keys ?? [],
```

- [ ] **Step 13.3: Send secret_keys in onSave**

In `onSave` for the update branch (around line 87), after `post_run_hook: form.post_run_hook,`, add:

```tsx
        secret_keys: form.secret_keys,
```

(create_job already passes `form` whole-cloth, no edit needed for the create branch.)

- [ ] **Step 13.4: Add the Secrets section to the JSX**

Below the Post-run hook section in the returned JSX, add:

```tsx
      <SecretsSection
        selected={form.secret_keys}
        onChange={(secret_keys) => setForm({ ...form, secret_keys })}
      />
```

- [ ] **Step 13.5: Implement SecretsSection inline (or as new component)**

Create the `SecretsSection` function at the bottom of `Editor.tsx` (after the default export):

```tsx
function SecretsSection({
  selected,
  onChange,
}: {
  selected: string[];
  onChange: (next: string[]) => void;
}) {
  const { data: names = [], isLoading } = useSecretNames();

  function toggle(name: string) {
    if (selected.includes(name)) {
      onChange(selected.filter((n) => n !== name));
    } else {
      onChange([...selected, name]);
    }
  }

  return (
    <div className="space-y-2">
      <Label>Secrets</Label>
      <div className="border rounded-md px-3 py-2 space-y-1">
        {isLoading ? (
          <p className="text-sm text-muted-foreground">Loading…</p>
        ) : names.length === 0 ? (
          <p className="text-sm text-muted-foreground">
            No secrets configured. Add some in Settings to make them available here.
          </p>
        ) : (
          names.map((n) => (
            <label key={n} className="flex items-center gap-2 text-sm font-mono cursor-pointer">
              <input
                type="checkbox"
                checked={selected.includes(n)}
                onChange={() => toggle(n)}
              />
              {n}
            </label>
          ))
        )}
      </div>
      <p className="text-xs text-muted-foreground max-w-md">
        Selected secrets are injected as environment variables when this job runs.
      </p>
    </div>
  );
}
```

Add the missing import at the top of `Editor.tsx`:

```tsx
import { useSecretNames } from "@/lib/queries";
```

- [ ] **Step 13.6: Type-check**

```bash
cd ~/dev/relay && pnpm tsc --noEmit
```

Expected: clean.

- [ ] **Step 13.7: Final workspace check**

```bash
cd ~/dev/relay && source ~/.cargo/env && cargo test --workspace --offline && cargo clippy --workspace --offline -- -D warnings && pnpm tsc --noEmit
```

Expected: all green.

- [ ] **Step 13.8: Commit**

```bash
cd ~/dev/relay && git add src/routes/Editor.tsx && git commit -m "feat(ui): per-job secret allow-list checkboxes in Editor"
```

---

## Task 14: Build, install, smoke

**Files:** none (manual verification)

- [ ] **Step 14.1: Build the .deb**

```bash
cd ~/dev/relay && source ~/.cargo/env && pnpm tauri build 2>&1 | tail -10
```

Expected: `.deb` written to `target/release/bundle/deb/Relay_0.2.0_amd64.deb`.

- [ ] **Step 14.2: Install**

```bash
sudo dpkg -i ~/dev/relay/target/release/bundle/deb/Relay_0.2.0_amd64.deb
```

- [ ] **Step 14.3: Verify schema_version=5**

```bash
python3 -c "import sqlite3; c=sqlite3.connect('/home/jace/.local/share/relay/relay.db'); print(c.execute(\"SELECT value FROM settings WHERE key='schema_version'\").fetchone())"
```

Expected: `('5',)`.

- [ ] **Step 14.4: Open Relay → Settings → Secrets section visible**

Manual check. Click **Import from env file** → confirm path → see toast "Imported N secrets". Click **Reveal** on one row → value appears for ~10s → re-masks.

- [ ] **Step 14.5: Open metrics-daily in Editor → tick the relevant secrets → Save**

Tick `GITHUB_TOKEN`, `GITHUB_USERNAME`, `THREADS_ACCESS_TOKEN`, `THREADS_USER_ID`, `NTFY_TOPIC`. Save.

- [ ] **Step 14.6: Click Run now → confirm snapshot has real GitHub data**

```bash
ls -t ~/Obsidian/obsidian-brain/.inbox/metrics/ | head -2
cat ~/Obsidian/obsidian-brain/.inbox/metrics/$(ls -t ~/Obsidian/obsidian-brain/.inbox/metrics/ | head -1)
```

Expected: `github_commits` is a real number (not `error: GITHUB_TOKEN not set`).

- [ ] **Step 14.7: Trigger the systemd unit directly to confirm scheduled-fire path works too**

```bash
systemctl --user start relay-metrics-daily-019dd1f5-123c-7793-9d63-a7dd90871204.service
journalctl --user -u "relay-metrics-daily-*" --since "1 min ago" --no-pager | tail
ls -t ~/Obsidian/obsidian-brain/.inbox/metrics/ | head -1
```

Expected: a fresh snapshot with real data, proving env vars reach the process even when fired by systemd (no shell session inheritance involved).

- [ ] **Step 14.8: Mark Relay's migration complete; leave OpenClaw env alone**

After 14.6 + 14.7 both pass:

**DO NOT touch `~/.config/openclaw/env`.** That file is preserved for a
potential future Marley / OpenClaw revival — Relay no longer reads from
it, but other tools may.

Instead, drop a Relay-owned marker so future sessions can tell the
keyring migration has been completed without consulting memory:

```bash
mkdir -p ~/.config/relay
date -Iseconds > ~/.config/relay/migrated-to-keyring
```

The marker file's existence + timestamp is the signal. No code reads
it; it's purely operational documentation.

**Leave `~/.local/bin/notify-cron` unchanged.** Its fallback that
sources `~/.config/openclaw/env` is intentional now: when a Relay job
fires, `NTFY_TOPIC` is already in the env via keyring injection, so
the fallback never triggers; when invoked from any non-Relay context
(manual debugging, a future revived Marley cron line), the fallback
keeps it functional.

- [ ] **Step 14.9: Tag v0.3.0**

```bash
cd ~/dev/relay
sed -i 's/version = "0.2.0"/version = "0.3.0"/' Cargo.toml
sed -i 's/"version": "0.2.0"/"version": "0.3.0"/' src-tauri/tauri.conf.json
source ~/.cargo/env && cargo check --workspace --offline
git add Cargo.toml Cargo.lock src-tauri/tauri.conf.json
git commit -m "chore: bump to v0.3.0 (keyring secrets)"
git tag v0.3.0
# Stop and confirm with the user before pushing.
```

---

## Self-review

**Spec coverage:**
- Storage backend (keyring crate, Secret Service / Keychain / Credential Manager): Tasks 1–2 ✓
- Schema (jobs.secret_keys + known_secret_keys): Task 3 ✓
- Settings UI (list/reveal/edit/delete/add/import): Tasks 9–12 ✓
- Editor UI (per-job checkboxes): Task 13 ✓
- Runtime injection in relay-run: Task 7 ✓
- Failure modes (continue on per-key failure): Task 7 (warn + continue), Task 9 (set/delete keep keyring + DB in sync) ✓
- Migration of existing setup (manual import via Settings): Task 14.4 ✓
- notify-cron fallback removal: **deliberately skipped** — `~/.config/openclaw/env` is preserved for a potential Marley/OpenClaw revival, so notify-cron's fallback stays functional for non-Relay callers (Task 14.8 records the rationale)

**Open spec questions** (deferred per spec):
- Should "Prepare for uninstall" wipe keyring entries? Default no, no task added — matches spec recommendation.
- macOS / Windows packaging implications: out of scope for this implementation.

**Placeholder scan:** none.

**Type / signature consistency:**
- `SecretBackend::set/get/delete`: same signatures everywhere (Task 1, 2, 7, 8, 9). ✓
- `Job.secret_keys: Vec<String>` (Rust) ↔ `secret_keys: string[]` (TS): consistent (Tasks 4, 10). ✓
- `record_known_secret_name` / `forget_known_secret_name` / `list_known_secret_names`: used in Tasks 6, 9 with same signatures. ✓
- `SetSecretArgs` IPC payload shape `{ args: { name, value } }`: matches between Tauri command (Task 9) and TS IPC (Task 10). ✓
