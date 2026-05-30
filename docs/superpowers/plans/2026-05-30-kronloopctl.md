# Kronloopctl Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ship `kronloopctl`, a Rust CLI binary that does CRUD over the same Kronloop job store the Tauri GUI uses, so AI agents and headless scripts can schedule jobs without the GUI. Includes one-shot job support and AuditContext::Cli.

**Architecture:** New crate `crates/kronloopctl` in the existing workspace. Binary depends on `relay-core` and `relay-scheduler`. Opens the same SQLite DB and writes the same systemd unit dir as the GUI. Adds a `run_once` column with auto-disable post-run-hook, and a new `AuditContext::Cli { agent }` audit variant. Includes a small bug-fix lift: `create_job_with_schedule` helper rolls back the DB row if scheduler install fails (currently the GUI leaves a stranded row).

**Tech Stack:** Rust 1.85, sqlx 0.8 (sqlite, runtime-tokio), clap 4 (derive), tokio (multi-thread), anyhow, chrono, uuid, tracing-subscriber. Tests use `MockCommandRunner` from `relay-scheduler` + tempdir.

**Spec:** `docs/superpowers/specs/2026-05-30-kronloopctl-design.md`

---

## Sequencing notes

Tasks 1–4 are foundation (schema, types, audit, shared helper) — must be done in order.
Tasks 5–6 set up the CLI scaffold.
Tasks 7–13 add one subcommand each — can be parallelized after Task 6 since they touch different files.
Tasks 14–16 are integration tests + UI sweep + the actual schedule of today's posts.

Subagent-driven execution is recommended; Tasks 7–13 can dispatch in parallel.

---

## Task 1: Migration + Job/NewJob struct fields for `run_once`

**Files:**
- Create: `crates/relay-core/migrations/0007_run_once.sql`
- Modify: `crates/relay-core/src/job.rs`
- Modify: `crates/relay-core/src/db.rs` (create_job INSERT + Job SELECT columns)
- Test: `crates/relay-core/tests/run_once.rs` (new file)

- [ ] **Step 1.1: Write the failing test**

Create `crates/relay-core/tests/run_once.rs`:

```rust
use relay_core::db::Repo;
use relay_core::job::NewJob;
use relay_core::paths::Dirs;
use std::path::PathBuf;
use tempfile::tempdir;

#[tokio::test]
async fn run_once_field_round_trips() {
    let td = tempdir().unwrap();
    let dirs = Dirs {
        data: td.path().to_path_buf(),
        prompts: td.path().join("prompts"),
        logs: td.path().join("logs"),
        runs: td.path().join("runs"),
        backups: td.path().join("backups"),
    };
    dirs.ensure().unwrap();
    let repo = Repo::open_file(&dirs.db_path()).await.unwrap();
    repo.migrate().await.unwrap();

    let new = NewJob {
        name: "one-shot".into(),
        cron: "20 16 30 5 *".into(),
        prompt_body: "echo hi".into(),
        enabled: true,
        run_once: true,
        model: None, cwd: None, allowed_tools: None, mcp: None, env: None,
        timeout_sec: None, dangerously_skip_permissions: false,
        post_run_hook: None, secret_keys: vec![],
    };
    let job = repo.create_job(&dirs, new).await.unwrap();
    assert!(job.run_once, "run_once should round-trip true");

    let fetched = repo.get_job(&job.id).await.unwrap();
    assert!(fetched.run_once);
}
```

- [ ] **Step 1.2: Run test to verify it fails**

Run: `cd /home/jace/dev/relay && cargo test -p relay-core --test run_once`
Expected: FAIL — `run_once` field doesn't exist on `NewJob`/`Job`.

- [ ] **Step 1.3: Create the migration**

Write `crates/relay-core/migrations/0007_run_once.sql`:

```sql
ALTER TABLE jobs ADD COLUMN run_once INTEGER NOT NULL DEFAULT 0;

UPDATE settings SET value = '7' WHERE key = 'schema_version';
```

- [ ] **Step 1.4: Add `run_once` field to Job and NewJob**

In `crates/relay-core/src/job.rs`, add to `Job`:

```rust
    pub run_once: bool,
```

(place after `secret_keys` field, before `deleted_at`)

Add to `NewJob`:

```rust
    #[serde(default)]
    pub run_once: bool,
```

(place after `secret_keys` field)

Add to `JobPatch`:

```rust
    pub run_once: Option<bool>,
```

(place at the end of the struct)

- [ ] **Step 1.5: Update create_job INSERT to include run_once**

In `crates/relay-core/src/db.rs` `create_job`, update the INSERT statement column list and add the bind. The SQL becomes:

```rust
sqlx::query(
    "INSERT INTO jobs (id, name, cron, prompt_path, enabled, model, cwd, \
     allowed_tools, mcp, env, timeout_sec, dangerously_skip_permissions, \
     post_run_hook, secret_keys, run_once, created_at, updated_at) \
     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
)
.bind(&id)
.bind(&new.name)
.bind(&new.cron)
.bind(prompt_path.to_string_lossy().to_string())
.bind(new.enabled as i64)
.bind(new.model.as_deref())
.bind(new.cwd.as_deref())
.bind(new.allowed_tools.as_ref().map(|v| serde_json::to_string(v).unwrap()))
.bind(new.mcp.as_ref().map(|v| serde_json::to_string(v).unwrap()))
.bind(new.env.as_ref().map(|v| serde_json::to_string(v).unwrap()))
.bind(new.timeout_sec.unwrap_or(600))
.bind(new.dangerously_skip_permissions as i64)
.bind(new.post_run_hook.as_deref())
.bind(serde_json::to_string(&new.secret_keys).unwrap())
.bind(new.run_once as i64)
.bind(now)
.bind(now)
.execute(&mut *tx)
.await?;
```

- [ ] **Step 1.6: Update get_job SELECT to read run_once**

In `crates/relay-core/src/db.rs` `get_job`, change the SELECT to include `CAST(run_once AS BOOLEAN) AS run_once,`:

```rust
"SELECT id, name, cron, prompt_path, \
 CAST(enabled AS BOOLEAN) AS enabled, \
 model, cwd, allowed_tools, mcp, env, timeout_sec, \
 CAST(dangerously_skip_permissions AS BOOLEAN) AS dangerously_skip_permissions, \
 post_run_hook, secret_keys, \
 CAST(run_once AS BOOLEAN) AS run_once, \
 deleted_at, created_at, updated_at FROM jobs WHERE id = ?1",
```

Do the same in every other SELECT in `db.rs`. Grep for `secret_keys, deleted_at` to find them all.

- [ ] **Step 1.7: Update update_job patch handling**

In `db.rs` `update_job`, locate the dynamic UPDATE builder (search "patch.cron"). Add the `run_once` branch following the same pattern:

```rust
if let Some(v) = patch.run_once {
    sets.push("run_once = ?");
    bind_i64.push(v as i64);
}
```

(Match the existing `bind_*` accumulator pattern; if it uses positional `?N` style, follow that.)

- [ ] **Step 1.8: Run test to verify it passes**

Run: `cd /home/jace/dev/relay && cargo test -p relay-core --test run_once`
Expected: PASS.

Also run: `cargo test -p relay-core` (full crate suite) to make sure nothing else broke.
Expected: PASS.

- [ ] **Step 1.9: Commit**

```bash
cd /home/jace/dev/relay
git add crates/relay-core/migrations/0007_run_once.sql \
        crates/relay-core/src/job.rs \
        crates/relay-core/src/db.rs \
        crates/relay-core/tests/run_once.rs
git commit -m "feat(core): run_once column on jobs"
```

---

## Task 2: AuditContext::Cli variant

**Files:**
- Modify: `crates/relay-core/src/audit/event.rs`
- Modify: `scripts/check-no-unknown-context.sh` (only if it needs allowlist update — review the script first)
- Test: existing tests in `event.rs` get a new case

- [ ] **Step 2.1: Write the failing test**

Append to the `mod tests` block in `crates/relay-core/src/audit/event.rs`:

```rust
    #[test]
    fn cli_context_kind_str() {
        assert_eq!(
            AuditContext::Cli { agent: "claude-code".into() }.kind_str(),
            "cli"
        );
    }
```

- [ ] **Step 2.2: Run test to verify it fails**

Run: `cd /home/jace/dev/relay && cargo test -p relay-core audit::event::tests::cli_context_kind_str`
Expected: FAIL — variant doesn't exist.

- [ ] **Step 2.3: Add the variant**

In `crates/relay-core/src/audit/event.rs`, add to `AuditContext`:

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AuditContext {
    JobRun { job_id: String, run_id: String },
    UiReveal { session_id: Uuid },
    UiEdit { session_id: Uuid },
    Import { source: String },
    Cli { agent: String },
    Unknown,
}
```

Update `kind_str`:

```rust
impl AuditContext {
    pub fn kind_str(&self) -> &'static str {
        match self {
            AuditContext::JobRun { .. } => "job_run",
            AuditContext::UiReveal { .. } => "ui_reveal",
            AuditContext::UiEdit { .. } => "ui_edit",
            AuditContext::Import { .. } => "import",
            AuditContext::Cli { .. } => "cli",
            AuditContext::Unknown => "unknown",
        }
    }
}
```

- [ ] **Step 2.4: Run test to verify it passes**

Run: `cd /home/jace/dev/relay && cargo test -p relay-core audit::event`
Expected: PASS.

- [ ] **Step 2.5: Verify CI gate still passes**

Run: `cd /home/jace/dev/relay && ./scripts/check-no-unknown-context.sh`
Expected: `OK: no AuditContext::Unknown in production code.`

If the script greps for the literal `AuditContext::Cli` anywhere as a deny, update its allow list. Read the script first.

- [ ] **Step 2.6: Commit**

```bash
cd /home/jace/dev/relay
git add crates/relay-core/src/audit/event.rs
git commit -m "feat(audit): AuditContext::Cli variant"
```

---

## Task 3: Job-mutation audit emit helper

**Files:**
- Create: `crates/relay-core/src/audit/job_events.rs`
- Modify: `crates/relay-core/src/audit/mod.rs` (re-export)
- Test: `crates/relay-core/tests/job_events.rs` (new file)

The GUI doesn't currently emit audit events for job CRUD (only for secrets/allow-list). This helper module exposes free functions that the CLI and the GUI Tauri commands can both call to record `job_create / job_update / job_enable / job_disable / job_delete` events. The functions are small and side-effect-only.

- [ ] **Step 3.1: Write the failing test**

Create `crates/relay-core/tests/job_events.rs`:

```rust
use relay_core::audit::{AuditContext, AuditEvent, InMemoryAuditSink, AuditSink};
use relay_core::audit::job_events;
use std::sync::Arc;

#[test]
fn emit_job_create_records_event() {
    let sink: Arc<dyn AuditSink> = Arc::new(InMemoryAuditSink::new());
    let ctx = AuditContext::Cli { agent: "test".into() };
    job_events::emit_job_create(&*sink, "job-id-1", "post-1620", &ctx);
    let events = sink.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].action, "job_create");
    let detail = events[0].detail.as_ref().unwrap();
    assert_eq!(detail["extra"]["name"], "post-1620");
    assert_eq!(detail["cli_agent"], "test");
}
```

- [ ] **Step 3.2: Run test to verify it fails**

Run: `cd /home/jace/dev/relay && cargo test -p relay-core --test job_events`
Expected: FAIL — `job_events` module doesn't exist.

- [ ] **Step 3.3: Create the module**

Write `crates/relay-core/src/audit/job_events.rs`:

```rust
use crate::audit::event::{AuditContext, AuditEvent};
use crate::audit::sink::AuditSink;

pub fn emit_job_create(sink: &dyn AuditSink, job_id: &str, name: &str, ctx: &AuditContext) {
    emit(sink, "job_create", job_id, ctx, serde_json::json!({ "name": name }));
}

pub fn emit_job_update(sink: &dyn AuditSink, job_id: &str, changed_fields: &[&str], ctx: &AuditContext) {
    emit(sink, "job_update", job_id, ctx, serde_json::json!({ "fields": changed_fields }));
}

pub fn emit_job_enable(sink: &dyn AuditSink, job_id: &str, ctx: &AuditContext) {
    emit(sink, "job_enable", job_id, ctx, serde_json::Value::Null);
}

pub fn emit_job_disable(sink: &dyn AuditSink, job_id: &str, ctx: &AuditContext) {
    emit(sink, "job_disable", job_id, ctx, serde_json::Value::Null);
}

pub fn emit_job_delete(sink: &dyn AuditSink, job_id: &str, name: &str, ctx: &AuditContext) {
    emit(sink, "job_delete", job_id, ctx, serde_json::json!({ "name": name }));
}

fn emit(
    sink: &dyn AuditSink,
    action: &str,
    job_id: &str,
    ctx: &AuditContext,
    extra: serde_json::Value,
) {
    // Always include job_id + (for Cli contexts) the agent so the audit_log
    // detail column carries everything the UI needs to render the row.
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
```

- [ ] **Step 3.4: Re-export from audit/mod.rs**

In `crates/relay-core/src/audit/mod.rs` add:

```rust
pub mod job_events;
```

- [ ] **Step 3.5: Run test to verify it passes**

Run: `cd /home/jace/dev/relay && cargo test -p relay-core --test job_events`
Expected: PASS.

- [ ] **Step 3.6: Commit**

```bash
cd /home/jace/dev/relay
git add crates/relay-core/src/audit/job_events.rs \
        crates/relay-core/src/audit/mod.rs \
        crates/relay-core/tests/job_events.rs
git commit -m "feat(audit): job mutation event helpers"
```

---

## Task 4: `create_job_with_schedule` shared helper (bug-fix lift)

**Files:**
- Create: `crates/relay-core/src/job_install.rs`
- Modify: `crates/relay-core/src/lib.rs` (re-export)
- Modify: `src-tauri/src/commands/jobs.rs` (use the helper)
- Test: `crates/relay-core/tests/job_install.rs`

Current `commands/jobs.rs::create_job` calls `repo.create_job` then `scheduler.install`. If install fails, the DB row stays — stranded. The helper wraps both, rolls back on install failure, and is the function the CLI will call.

- [ ] **Step 4.1: Write the failing test**

Create `crates/relay-core/tests/job_install.rs`:

```rust
use relay_core::db::Repo;
use relay_core::job::NewJob;
use relay_core::job_install::create_job_with_schedule;
use relay_core::paths::Dirs;
use relay_scheduler::{CmdOutput, CommandRunner, SchedulerDriver};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tempfile::tempdir;

/// Always-failing driver; install() returns Err.
struct FailingDriver;
impl SchedulerDriver for FailingDriver {
    fn install(&self, _job: &relay_core::job::Job, _runner_path: &Path) -> anyhow::Result<()> {
        anyhow::bail!("simulated install failure")
    }
    fn uninstall(&self, _: &str) -> anyhow::Result<()> { Ok(()) }
    fn list(&self) -> anyhow::Result<Vec<relay_scheduler::InstalledEntry>> { Ok(vec![]) }
}

#[tokio::test]
async fn install_failure_rolls_back_db_row() {
    let td = tempdir().unwrap();
    let dirs = Dirs {
        data: td.path().to_path_buf(),
        prompts: td.path().join("prompts"),
        logs: td.path().join("logs"),
        runs: td.path().join("runs"),
        backups: td.path().join("backups"),
    };
    dirs.ensure().unwrap();
    let repo = Repo::open_file(&dirs.db_path()).await.unwrap();
    repo.migrate().await.unwrap();

    let new = NewJob {
        name: "rollback-test".into(),
        cron: "0 * * * *".into(),
        prompt_body: "hi".into(),
        enabled: true,
        run_once: false,
        model: None, cwd: None, allowed_tools: None, mcp: None, env: None,
        timeout_sec: None, dangerously_skip_permissions: false,
        post_run_hook: None, secret_keys: vec![],
    };

    let result = create_job_with_schedule(
        &repo,
        &dirs,
        new,
        &FailingDriver,
        Path::new("/nonexistent/kronloop-run"),
    ).await;

    assert!(result.is_err(), "expected install to fail");
    assert!(repo.get_job_by_name("rollback-test").await.unwrap().is_none(),
        "DB row must be rolled back when install fails");
}
```

- [ ] **Step 4.2: Run test to verify it fails**

Run: `cd /home/jace/dev/relay && cargo test -p relay-core --test job_install`
Expected: FAIL — `job_install` module / function doesn't exist.

- [ ] **Step 4.3: Create the helper module**

Write `crates/relay-core/src/job_install.rs`:

```rust
use crate::db::Repo;
use crate::errors::{CoreError, CoreResult};
use crate::job::{Job, JobPatch, NewJob};
use crate::paths::Dirs;
use relay_scheduler::SchedulerDriver;
use std::path::Path;

/// Auto-set post_run_hook to disable the job after first run when run_once is true.
/// The hook command is the absolute path to kronloopctl + `job disable <id>`.
/// We don't know the binary path here — caller supplies it via `kronloopctl_path`.
pub async fn create_job_with_schedule(
    repo: &Repo,
    dirs: &Dirs,
    mut new: NewJob,
    scheduler: &dyn SchedulerDriver,
    runner_path: &Path,
) -> CoreResult<Job> {
    // create the row
    let job = repo.create_job(dirs, new.clone()).await?;

    // if enabled, install systemd unit; on failure, roll back the DB row
    if job.enabled {
        if let Err(e) = scheduler.install(&job, runner_path) {
            // best-effort rollback: hard delete the job row + prompt file
            if let Err(rb) = repo.hard_delete_job(&job.id).await {
                tracing::warn!(error = %rb, job_id = %job.id, "rollback delete failed");
            }
            return Err(CoreError::Internal(format!("scheduler install failed: {e}")));
        }
    }

    Ok(job)
}

/// Write a small wrapper script at `<dirs.data>/hooks/disable-<job_id>.sh` and set
/// post_run_hook to its path. The wrapper invokes `kronloopctl job disable <id>`.
///
/// We need a wrapper because post_run_hook is a path to an executable (kronloop-run
/// calls it with positional args: job_name, rc, log_path, duration_sec) — not a
/// shell command line. The wrapper ignores those args and just calls disable.
///
/// Idempotent: overwrites the script if it already exists.
pub async fn set_run_once_hook(
    repo: &Repo,
    dirs: &Dirs,
    job_id: &str,
    kronloopctl_path: &Path,
) -> CoreResult<Job> {
    use std::os::unix::fs::PermissionsExt;
    let hooks_dir = dirs.data.join("hooks");
    std::fs::create_dir_all(&hooks_dir)?;
    let script_path = hooks_dir.join(format!("disable-{job_id}.sh"));
    // Pass --data-dir explicitly so the hook resolves the same DB regardless
    // of the env kronloop-run hands the script.
    let script = format!(
        "#!/usr/bin/env bash\nset -euo pipefail\n# auto-generated by kronloopctl for run_once job {job_id}\nexec {} --data-dir {} job disable {job_id}\n",
        kronloopctl_path.display(),
        dirs.data.display(),
    );
    std::fs::write(&script_path, script)?;
    let mut perm = std::fs::metadata(&script_path)?.permissions();
    perm.set_mode(0o755);
    std::fs::set_permissions(&script_path, perm)?;

    let patch = JobPatch {
        post_run_hook: Some(Some(script_path.to_string_lossy().into_owned())),
        ..Default::default()
    };
    repo.update_job(dirs, job_id, patch).await
}
```

- [ ] **Step 4.4: Add hard_delete_job to Repo**

In `crates/relay-core/src/db.rs`, add (next to `soft_delete_job`):

```rust
pub async fn hard_delete_job(&self, id: &str) -> CoreResult<()> {
    sqlx::query("DELETE FROM jobs WHERE id = ?1")
        .bind(id)
        .execute(&self.pool)
        .await?;
    Ok(())
}
```

- [ ] **Step 4.5: Add CoreError::Internal**

If `errors.rs` doesn't have `Internal(String)`, add it. Run `cargo build -p relay-core` after; the compiler tells you.

- [ ] **Step 4.6: Re-export from lib.rs**

In `crates/relay-core/src/lib.rs`, add:

```rust
pub mod job_install;
```

- [ ] **Step 4.7: Run test to verify it passes**

Run: `cd /home/jace/dev/relay && cargo test -p relay-core --test job_install`
Expected: PASS.

- [ ] **Step 4.8: Lift the GUI command to use the helper**

In `src-tauri/src/commands/jobs.rs::create_job`, replace:

```rust
#[tauri::command]
pub async fn create_job(state: tauri::State<'_, AppState>, new: NewJob) -> Result<Job, ApiError> {
    let job = state.repo.create_job(&state.dirs, new).await?;
    if job.enabled {
        state.scheduler.install(&job, &state.runner_path)
            .map_err(|e| ApiError::Internal { message: e.to_string() })?;
    }
    Ok(job)
}
```

with:

```rust
#[tauri::command]
pub async fn create_job(state: tauri::State<'_, AppState>, new: NewJob) -> Result<Job, ApiError> {
    let job = relay_core::job_install::create_job_with_schedule(
        &state.repo,
        &state.dirs,
        new,
        state.scheduler.as_ref(),
        &state.runner_path,
    ).await?;
    Ok(job)
}
```

- [ ] **Step 4.9: Run the full workspace check**

Run: `cd /home/jace/dev/relay && cargo check --all-targets`
Expected: clean.

- [ ] **Step 4.10: Commit**

```bash
cd /home/jace/dev/relay
git add crates/relay-core/src/job_install.rs \
        crates/relay-core/src/lib.rs \
        crates/relay-core/src/db.rs \
        crates/relay-core/src/errors.rs \
        crates/relay-core/tests/job_install.rs \
        src-tauri/src/commands/jobs.rs
git commit -m "feat(core): create_job_with_schedule helper (rolls back on install fail)"
```

---

## Task 5: kronloopctl crate scaffold

**Files:**
- Create: `crates/kronloopctl/Cargo.toml`
- Create: `crates/kronloopctl/src/main.rs`
- Create: `crates/kronloopctl/src/cli.rs`
- Modify: `Cargo.toml` (workspace members)

- [ ] **Step 5.1: Add to workspace members**

In `/home/jace/dev/relay/Cargo.toml`, edit `[workspace] members`:

```toml
members = [
    "src-tauri",
    "crates/relay-core",
    "crates/relay-scheduler",
    "crates/kronloop-run",
    "crates/kronloopctl",
]
```

- [ ] **Step 5.2: Create the crate manifest**

Write `crates/kronloopctl/Cargo.toml`:

```toml
[package]
name = "kronloopctl"
version.workspace = true
edition.workspace = true
rust-version.workspace = true
license.workspace = true
repository.workspace = true

[[bin]]
name = "kronloopctl"
path = "src/main.rs"

[dependencies]
relay-core = { path = "../relay-core" }
relay-scheduler = { path = "../relay-scheduler" }
clap = { version = "4", features = ["derive"] }
tokio = { workspace = true }
anyhow = { workspace = true }
serde_json = { workspace = true }
chrono = { workspace = true }
uuid = { workspace = true }
tracing = { workspace = true }
tracing-subscriber = { workspace = true }

[dev-dependencies]
tempfile = "3"
assert_cmd = "2"
predicates = "3"
```

- [ ] **Step 5.3: Create the CLI module skeleton**

Write `crates/kronloopctl/src/cli.rs`:

```rust
use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(name = "kronloopctl", about = "Kronloop CLI — manage scheduled jobs")]
pub struct Cli {
    /// Audit-log agent name (default: cli). Recorded in AuditContext::Cli.
    #[arg(long, global = true, default_value = "cli", env = "KRONLOOP_AGENT")]
    pub agent: String,

    /// Override the platform data dir. Defaults to the same dir Kronloop/Kronloop GUI uses.
    #[arg(long, global = true, env = "RELAY_DATA_DIR")]
    pub data_dir: Option<PathBuf>,

    /// Emit JSON instead of human-readable output where supported.
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: Cmd,
}

#[derive(Debug, Subcommand)]
pub enum Cmd {
    /// Job management.
    Job {
        #[command(subcommand)]
        action: JobCmd,
    },
}

#[derive(Debug, Subcommand)]
pub enum JobCmd {
    Add(JobAdd),
    List(JobList),
    Get(JobGet),
    Update(JobUpdate),
    Delete(JobDelete),
    Enable(JobToggle),
    Disable(JobToggle),
    RunNow(JobRunNow),
}

#[derive(Debug, clap::Args)]
pub struct JobAdd {
    #[arg(long)]
    pub name: String,
    #[arg(long)]
    pub cron: String,
    /// Path to the prompt body file. Use `-` for stdin.
    #[arg(long)]
    pub prompt_file: PathBuf,
    #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
    pub enabled: bool,
    /// Fire once and auto-disable. Sets post_run_hook to call `job disable`.
    #[arg(long)]
    pub once: bool,
    #[arg(long)]
    pub model: Option<String>,
    #[arg(long)]
    pub cwd: Option<PathBuf>,
    #[arg(long)]
    pub allowed_tool: Vec<String>,
    #[arg(long)]
    pub timeout_sec: Option<i64>,
}

#[derive(Debug, clap::Args)]
pub struct JobList {
    #[arg(long)]
    pub enabled_only: bool,
}

#[derive(Debug, clap::Args)]
pub struct JobGet {
    /// Job id or name.
    pub ident: String,
}

#[derive(Debug, clap::Args)]
pub struct JobUpdate {
    pub ident: String,
    #[arg(long)] pub name: Option<String>,
    #[arg(long)] pub cron: Option<String>,
    #[arg(long)] pub prompt_file: Option<PathBuf>,
    #[arg(long)] pub model: Option<String>,
    #[arg(long)] pub cwd: Option<PathBuf>,
    #[arg(long)] pub timeout_sec: Option<i64>,
}

#[derive(Debug, clap::Args)]
pub struct JobDelete {
    pub ident: String,
    #[arg(long, short)] pub yes: bool,
}

#[derive(Debug, clap::Args)]
pub struct JobToggle {
    pub ident: String,
}

#[derive(Debug, clap::Args)]
pub struct JobRunNow {
    pub ident: String,
}
```

- [ ] **Step 5.4: Create main.rs with bootstrap**

Write `crates/kronloopctl/src/main.rs`:

```rust
mod cli;
mod commands;
mod runtime;

use clap::Parser;
use cli::Cli;

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .compact()
        .init();

    let cli = Cli::parse();
    commands::dispatch(cli).await
}
```

- [ ] **Step 5.5: Create commands.rs stub and runtime.rs**

Write `crates/kronloopctl/src/commands.rs`:

```rust
use crate::cli::{Cli, Cmd, JobCmd};

pub async fn dispatch(cli: Cli) -> anyhow::Result<()> {
    match cli.command {
        Cmd::Job { action } => match action {
            JobCmd::Add(_)     => anyhow::bail!("not implemented yet"),
            JobCmd::List(_)    => anyhow::bail!("not implemented yet"),
            JobCmd::Get(_)     => anyhow::bail!("not implemented yet"),
            JobCmd::Update(_)  => anyhow::bail!("not implemented yet"),
            JobCmd::Delete(_)  => anyhow::bail!("not implemented yet"),
            JobCmd::Enable(_)  => anyhow::bail!("not implemented yet"),
            JobCmd::Disable(_) => anyhow::bail!("not implemented yet"),
            JobCmd::RunNow(_)  => anyhow::bail!("not implemented yet"),
        }
    }
}
```

Write `crates/kronloopctl/src/runtime.rs`:

```rust
use relay_core::audit::{AuditContext, AuditSink, SqliteAuditSink};
use relay_core::db::Repo;
use relay_core::paths::Dirs;
use relay_scheduler::SchedulerDriver;
use std::path::PathBuf;
use std::sync::Arc;

pub struct Runtime {
    pub repo: Repo,
    pub dirs: Dirs,
    pub scheduler: Box<dyn SchedulerDriver>,
    pub audit_sink: Arc<dyn AuditSink>,
    pub ctx: AuditContext,
    pub kronloopctl_path: PathBuf,
    pub runner_path: PathBuf,
}

impl Runtime {
    pub async fn bootstrap(data_dir_override: Option<PathBuf>, agent: String) -> anyhow::Result<Self> {
        let dirs = match data_dir_override {
            Some(d) => Dirs {
                data: d.clone(),
                prompts: d.join("prompts"),
                logs: d.join("logs"),
                runs: d.join("runs"),
                backups: d.join("backups"),
            },
            None => Dirs::resolve()?,
        };
        dirs.ensure()?;
        let repo = Repo::open_file(&dirs.db_path()).await?;
        repo.migrate().await?;
        let scheduler = relay_scheduler::default_driver()?;
        let audit_sink: Arc<dyn AuditSink> = Arc::new(SqliteAuditSink::new(repo.pool.clone()));
        let ctx = AuditContext::Cli { agent };
        let kronloopctl_path = std::env::current_exe()?;
        let runner_path = resolve_runner_path()?;
        Ok(Self { repo, dirs, scheduler, audit_sink, ctx, kronloopctl_path, runner_path })
    }
}

fn resolve_runner_path() -> anyhow::Result<PathBuf> {
    // Sibling to our binary first (production install).
    if let Ok(here) = std::env::current_exe() {
        if let Some(parent) = here.parent() {
            let candidate = parent.join("kronloop-run");
            if candidate.exists() {
                return Ok(candidate);
            }
        }
    }
    // Cargo workspace fallback.
    let workspace_target = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/debug/kronloop-run");
    if workspace_target.exists() {
        return Ok(workspace_target);
    }
    anyhow::bail!("cannot locate kronloop-run binary; install it next to kronloopctl or build the workspace")
}
```

- [ ] **Step 5.6: Build the crate**

Run: `cd /home/jace/dev/relay && cargo build -p kronloopctl`
Expected: build succeeds. Any unused warnings are OK.

- [ ] **Step 5.7: Commit**

```bash
cd /home/jace/dev/relay
git add Cargo.toml crates/kronloopctl
git commit -m "feat(kronloopctl): crate scaffold"
```

---

## Task 6: `job add` subcommand (the critical path for today's posts)

**Files:**
- Create: `crates/kronloopctl/src/commands/job_add.rs`
- Modify: `crates/kronloopctl/src/commands.rs` (split into module dir, wire dispatch)

- [ ] **Step 6.1: Restructure commands.rs into a directory**

```bash
cd /home/jace/dev/relay
mv crates/kronloopctl/src/commands.rs crates/kronloopctl/src/commands/mod.rs
```

(If the file move requires the `mod commands;` declaration in `main.rs` to change, Rust accepts both `commands.rs` and `commands/mod.rs` for the same `mod commands;` line — no change needed.)

- [ ] **Step 6.2: Write the integration test**

Create `crates/kronloopctl/tests/job_add.rs`:

```rust
use assert_cmd::Command;
use tempfile::tempdir;

#[test]
fn job_add_writes_row_and_prints_id() {
    let td = tempdir().unwrap();
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "test prompt body").unwrap();

    let assert = Command::cargo_bin("kronloopctl").unwrap()
        .args([
            "--data-dir", td.path().to_str().unwrap(),
            "--agent", "test-agent",
            "--json",
            "job", "add",
            "--name", "test-one",
            "--cron", "0 * * * *",
            "--prompt-file", prompt.to_str().unwrap(),
            "--enabled", "false",
        ])
        .assert()
        .success();

    let out = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
    assert_eq!(parsed["name"], "test-one");
    assert!(parsed["id"].as_str().is_some());
}
```

(Test uses `--enabled false` to avoid touching real systemd in CI.)

- [ ] **Step 6.3: Run test to verify it fails**

Run: `cd /home/jace/dev/relay && cargo test -p kronloopctl --test job_add`
Expected: FAIL — `not implemented yet`.

- [ ] **Step 6.4: Implement job_add**

Write `crates/kronloopctl/src/commands/job_add.rs`:

```rust
use crate::cli::JobAdd;
use crate::runtime::Runtime;
use relay_core::audit::job_events;
use relay_core::job::NewJob;
use relay_core::job_install::{create_job_with_schedule, set_run_once_hook};
use std::io::Read;

pub async fn run(rt: &Runtime, args: JobAdd, json: bool) -> anyhow::Result<()> {
    let prompt_body = read_prompt(&args.prompt_file)?;
    let new = NewJob {
        name: args.name.clone(),
        cron: args.cron.clone(),
        prompt_body,
        enabled: args.enabled,
        run_once: args.once,
        model: args.model,
        cwd: args.cwd.map(|p| p.to_string_lossy().into_owned()),
        allowed_tools: if args.allowed_tool.is_empty() { None } else { Some(args.allowed_tool) },
        mcp: None,
        env: None,
        timeout_sec: args.timeout_sec,
        dangerously_skip_permissions: false,
        post_run_hook: None,
        secret_keys: vec![],
    };

    let mut job = create_job_with_schedule(
        &rt.repo, &rt.dirs, new, rt.scheduler.as_ref(), &rt.runner_path,
    ).await?;

    if args.once {
        job = set_run_once_hook(&rt.repo, &rt.dirs, &job.id, &rt.kronloopctl_path).await?;
    }

    job_events::emit_job_create(&*rt.audit_sink, &job.id, &job.name, &rt.ctx);

    if json {
        let v = serde_json::json!({
            "id": job.id,
            "name": job.name,
            "cron": job.cron,
            "enabled": job.enabled,
            "run_once": job.run_once,
        });
        println!("{}", serde_json::to_string(&v)?);
    } else {
        println!("created job {} ({}) cron=\"{}\" enabled={} run_once={}",
            job.id, job.name, job.cron, job.enabled, job.run_once);
    }
    Ok(())
}

fn read_prompt(path: &std::path::Path) -> anyhow::Result<String> {
    if path.as_os_str() == "-" {
        let mut buf = String::new();
        std::io::stdin().read_to_string(&mut buf)?;
        Ok(buf)
    } else {
        Ok(std::fs::read_to_string(path)?)
    }
}
```

- [ ] **Step 6.5: Wire dispatch**

Replace `crates/kronloopctl/src/commands/mod.rs` with:

```rust
pub mod job_add;

use crate::cli::{Cli, Cmd, JobCmd};
use crate::runtime::Runtime;

pub async fn dispatch(cli: Cli) -> anyhow::Result<()> {
    let rt = Runtime::bootstrap(cli.data_dir, cli.agent).await?;
    match cli.command {
        Cmd::Job { action } => match action {
            JobCmd::Add(a)     => job_add::run(&rt, a, cli.json).await,
            JobCmd::List(_)    => anyhow::bail!("not implemented yet"),
            JobCmd::Get(_)     => anyhow::bail!("not implemented yet"),
            JobCmd::Update(_)  => anyhow::bail!("not implemented yet"),
            JobCmd::Delete(_)  => anyhow::bail!("not implemented yet"),
            JobCmd::Enable(_)  => anyhow::bail!("not implemented yet"),
            JobCmd::Disable(_) => anyhow::bail!("not implemented yet"),
            JobCmd::RunNow(_)  => anyhow::bail!("not implemented yet"),
        }
    }
}
```

- [ ] **Step 6.6: Run test to verify it passes**

Run: `cd /home/jace/dev/relay && cargo test -p kronloopctl --test job_add`
Expected: PASS.

- [ ] **Step 6.7: Commit**

```bash
cd /home/jace/dev/relay
git add crates/kronloopctl/src/commands \
        crates/kronloopctl/tests/job_add.rs
git commit -m "feat(kronloopctl): job add subcommand"
```

---

## Task 7: `job list` subcommand

**Files:**
- Create: `crates/kronloopctl/src/commands/job_list.rs`
- Modify: `crates/kronloopctl/src/commands/mod.rs` (wire dispatch)
- Test: `crates/kronloopctl/tests/job_list.rs`

- [ ] **Step 7.1: Test**

```rust
// crates/kronloopctl/tests/job_list.rs
use assert_cmd::Command;
use tempfile::tempdir;

#[test]
fn job_list_shows_created_jobs() {
    let td = tempdir().unwrap();
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "body").unwrap();

    Command::cargo_bin("kronloopctl").unwrap()
        .args(["--data-dir", td.path().to_str().unwrap(), "job", "add",
               "--name", "lj-1", "--cron", "0 * * * *",
               "--prompt-file", prompt.to_str().unwrap(), "--enabled", "false"])
        .assert().success();

    let out = Command::cargo_bin("kronloopctl").unwrap()
        .args(["--data-dir", td.path().to_str().unwrap(), "--json", "job", "list"])
        .assert().success();

    let stdout = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    let v: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let arr = v.as_array().unwrap();
    assert!(arr.iter().any(|j| j["name"] == "lj-1"));
}
```

- [ ] **Step 7.2: Run test, expect fail.** `cargo test -p kronloopctl --test job_list`

- [ ] **Step 7.3: Implement**

```rust
// crates/kronloopctl/src/commands/job_list.rs
use crate::cli::JobList;
use crate::runtime::Runtime;

pub async fn run(rt: &Runtime, args: JobList, json: bool) -> anyhow::Result<()> {
    let jobs = rt.repo.list_jobs(false).await?;
    let filtered: Vec<_> = if args.enabled_only {
        jobs.into_iter().filter(|j| j.enabled).collect()
    } else { jobs };

    if json {
        let v: Vec<_> = filtered.iter().map(|j| serde_json::json!({
            "id": j.id, "name": j.name, "cron": j.cron,
            "enabled": j.enabled, "run_once": j.run_once,
        })).collect();
        println!("{}", serde_json::to_string(&v)?);
    } else {
        for j in &filtered {
            println!("{:<36}  {:<20}  enabled={}  once={}  cron=\"{}\"",
                j.id, j.name, j.enabled, j.run_once, j.cron);
        }
    }
    Ok(())
}
```

Wire in `commands/mod.rs`:

```rust
pub mod job_list;
// ...
JobCmd::List(a) => job_list::run(&rt, a, cli.json).await,
```

- [ ] **Step 7.4: Run test, expect pass; commit.**

```bash
git add crates/kronloopctl/src/commands/job_list.rs \
        crates/kronloopctl/src/commands/mod.rs \
        crates/kronloopctl/tests/job_list.rs
git commit -m "feat(kronloopctl): job list subcommand"
```

---

## Task 8: `job get` subcommand

**Files:**
- Create: `crates/kronloopctl/src/commands/job_get.rs` + `resolve.rs`
- Test: `crates/kronloopctl/tests/job_get.rs`

A shared resolver looks up a job by id (UUID) or name. Used by every command that takes an `ident` argument.

- [ ] **Step 8.1: Create shared resolver**

`crates/kronloopctl/src/commands/resolve.rs`:

```rust
use relay_core::db::Repo;
use relay_core::job::Job;

pub async fn job_by_ident(repo: &Repo, ident: &str) -> anyhow::Result<Job> {
    // Try as UUID id first.
    if let Ok(j) = repo.get_job(ident).await {
        return Ok(j);
    }
    if let Some(j) = repo.get_job_by_name(ident).await? {
        return Ok(j);
    }
    anyhow::bail!("no job found with id or name `{ident}`")
}
```

- [ ] **Step 8.2: Test**

```rust
// crates/kronloopctl/tests/job_get.rs
use assert_cmd::Command;
use tempfile::tempdir;

#[test]
fn job_get_by_name() {
    let td = tempdir().unwrap();
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "body").unwrap();

    Command::cargo_bin("kronloopctl").unwrap()
        .args(["--data-dir", td.path().to_str().unwrap(), "job", "add",
               "--name", "g-1", "--cron", "0 * * * *",
               "--prompt-file", prompt.to_str().unwrap(), "--enabled", "false"])
        .assert().success();

    let out = Command::cargo_bin("kronloopctl").unwrap()
        .args(["--data-dir", td.path().to_str().unwrap(), "--json", "job", "get", "g-1"])
        .assert().success();
    let stdout = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    let v: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(v["name"], "g-1");
}
```

- [ ] **Step 8.3: Run test, expect fail; implement; expect pass.**

`crates/kronloopctl/src/commands/job_get.rs`:

```rust
use crate::cli::JobGet;
use crate::commands::resolve::job_by_ident;
use crate::runtime::Runtime;

pub async fn run(rt: &Runtime, args: JobGet, json: bool) -> anyhow::Result<()> {
    let j = job_by_ident(&rt.repo, &args.ident).await?;
    if json {
        println!("{}", serde_json::to_string(&j)?);
    } else {
        println!("id:       {}\nname:     {}\ncron:     {}\nenabled:  {}\nrun_once: {}",
            j.id, j.name, j.cron, j.enabled, j.run_once);
    }
    Ok(())
}
```

Wire in `commands/mod.rs`:

```rust
pub mod resolve;
pub mod job_get;
// ...
JobCmd::Get(a) => job_get::run(&rt, a, cli.json).await,
```

- [ ] **Step 8.4: Commit.**

```bash
git add crates/kronloopctl/src/commands/resolve.rs \
        crates/kronloopctl/src/commands/job_get.rs \
        crates/kronloopctl/src/commands/mod.rs \
        crates/kronloopctl/tests/job_get.rs
git commit -m "feat(kronloopctl): job get subcommand"
```

---

## Task 9: `job enable` / `job disable` subcommands

**Files:**
- Create: `crates/kronloopctl/src/commands/job_toggle.rs`
- Test: `crates/kronloopctl/tests/job_toggle.rs`

- [ ] **Step 9.1: Test**

```rust
// crates/kronloopctl/tests/job_toggle.rs
use assert_cmd::Command;
use tempfile::tempdir;

#[test]
fn disable_then_enable_updates_state() {
    let td = tempdir().unwrap();
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "body").unwrap();

    Command::cargo_bin("kronloopctl").unwrap()
        .args(["--data-dir", td.path().to_str().unwrap(), "job", "add",
               "--name", "tog", "--cron", "0 * * * *",
               "--prompt-file", prompt.to_str().unwrap(), "--enabled", "false"])
        .assert().success();

    // enable (no real systemd attempt in CI: we set up env so default_driver returns
    // a no-op? Simpler: test asserts the DB row flips even if scheduler.install errors,
    // by inspecting via `job get` after a `job disable`).

    Command::cargo_bin("kronloopctl").unwrap()
        .args(["--data-dir", td.path().to_str().unwrap(), "job", "disable", "tog"])
        .assert().success();

    let out = Command::cargo_bin("kronloopctl").unwrap()
        .args(["--data-dir", td.path().to_str().unwrap(), "--json", "job", "get", "tog"])
        .assert().success();
    let v: serde_json::Value =
        serde_json::from_str(&String::from_utf8(out.get_output().stdout.clone()).unwrap()).unwrap();
    assert_eq!(v["enabled"], false);
}
```

(We skip the actual enable test because it'd hit real systemd. The `disable` path proves the wiring.)

- [ ] **Step 9.2: Implement**

```rust
// crates/kronloopctl/src/commands/job_toggle.rs
use crate::cli::JobToggle;
use crate::commands::resolve::job_by_ident;
use crate::runtime::Runtime;
use relay_core::audit::job_events;
use relay_core::job::JobPatch;

pub async fn enable(rt: &Runtime, args: JobToggle) -> anyhow::Result<()> {
    let j = job_by_ident(&rt.repo, &args.ident).await?;
    if j.enabled {
        println!("job {} already enabled", j.id);
        return Ok(());
    }
    rt.scheduler.install(&j, &rt.runner_path)?;
    let updated = rt.repo.update_job(&rt.dirs, &j.id, JobPatch {
        enabled: Some(true), ..Default::default()
    }).await?;
    job_events::emit_job_enable(&*rt.audit_sink, &updated.id, &rt.ctx);
    println!("enabled {}", updated.id);
    Ok(())
}

pub async fn disable(rt: &Runtime, args: JobToggle) -> anyhow::Result<()> {
    let j = job_by_ident(&rt.repo, &args.ident).await?;
    // Best-effort uninstall: ignore errors so we can disable a job whose timer
    // is already gone (e.g. after a run_once fire).
    let _ = rt.scheduler.uninstall(&j.id);
    let updated = rt.repo.update_job(&rt.dirs, &j.id, JobPatch {
        enabled: Some(false), ..Default::default()
    }).await?;
    job_events::emit_job_disable(&*rt.audit_sink, &updated.id, &rt.ctx);
    println!("disabled {}", updated.id);
    Ok(())
}
```

Wire in `commands/mod.rs`:

```rust
pub mod job_toggle;
// ...
JobCmd::Enable(a)  => job_toggle::enable(&rt, a).await,
JobCmd::Disable(a) => job_toggle::disable(&rt, a).await,
```

- [ ] **Step 9.3: Run test, expect pass; commit.**

```bash
git add crates/kronloopctl/src/commands/job_toggle.rs \
        crates/kronloopctl/src/commands/mod.rs \
        crates/kronloopctl/tests/job_toggle.rs
git commit -m "feat(kronloopctl): job enable/disable subcommands"
```

---

## Task 10: `job delete` subcommand

**Files:**
- Create: `crates/kronloopctl/src/commands/job_delete.rs`
- Test: `crates/kronloopctl/tests/job_delete.rs`

- [ ] **Step 10.1: Test**

```rust
// crates/kronloopctl/tests/job_delete.rs
use assert_cmd::Command;
use tempfile::tempdir;

#[test]
fn delete_removes_from_list() {
    let td = tempdir().unwrap();
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "body").unwrap();

    Command::cargo_bin("kronloopctl").unwrap()
        .args(["--data-dir", td.path().to_str().unwrap(), "job", "add",
               "--name", "del-1", "--cron", "0 * * * *",
               "--prompt-file", prompt.to_str().unwrap(), "--enabled", "false"])
        .assert().success();

    Command::cargo_bin("kronloopctl").unwrap()
        .args(["--data-dir", td.path().to_str().unwrap(), "job", "delete", "del-1", "--yes"])
        .assert().success();

    let out = Command::cargo_bin("kronloopctl").unwrap()
        .args(["--data-dir", td.path().to_str().unwrap(), "--json", "job", "list"])
        .assert().success();
    let arr: serde_json::Value =
        serde_json::from_str(&String::from_utf8(out.get_output().stdout.clone()).unwrap()).unwrap();
    assert!(arr.as_array().unwrap().iter().all(|j| j["name"] != "del-1"));
}
```

- [ ] **Step 10.2: Implement**

```rust
// crates/kronloopctl/src/commands/job_delete.rs
use crate::cli::JobDelete;
use crate::commands::resolve::job_by_ident;
use crate::runtime::Runtime;
use relay_core::audit::job_events;

pub async fn run(rt: &Runtime, args: JobDelete) -> anyhow::Result<()> {
    if !args.yes {
        anyhow::bail!("refusing to delete without --yes");
    }
    let j = job_by_ident(&rt.repo, &args.ident).await?;
    let _ = rt.scheduler.uninstall(&j.id);
    rt.repo.soft_delete_job(&rt.dirs, &j.id).await?;
    job_events::emit_job_delete(&*rt.audit_sink, &j.id, &j.name, &rt.ctx);
    println!("deleted {}", j.id);
    Ok(())
}
```

Wire dispatch: `JobCmd::Delete(a) => job_delete::run(&rt, a).await,`

- [ ] **Step 10.3: Test passes; commit.**

```bash
git add crates/kronloopctl/src/commands/job_delete.rs \
        crates/kronloopctl/src/commands/mod.rs \
        crates/kronloopctl/tests/job_delete.rs
git commit -m "feat(kronloopctl): job delete subcommand"
```

---

## Task 11: `job update` subcommand

**Files:**
- Create: `crates/kronloopctl/src/commands/job_update.rs`
- Test: `crates/kronloopctl/tests/job_update.rs`

- [ ] **Step 11.1: Test**

```rust
// crates/kronloopctl/tests/job_update.rs
use assert_cmd::Command;
use tempfile::tempdir;

#[test]
fn update_changes_cron() {
    let td = tempdir().unwrap();
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "body").unwrap();

    Command::cargo_bin("kronloopctl").unwrap()
        .args(["--data-dir", td.path().to_str().unwrap(), "job", "add",
               "--name", "upd-1", "--cron", "0 * * * *",
               "--prompt-file", prompt.to_str().unwrap(), "--enabled", "false"])
        .assert().success();

    Command::cargo_bin("kronloopctl").unwrap()
        .args(["--data-dir", td.path().to_str().unwrap(), "job", "update", "upd-1",
               "--cron", "15 * * * *"])
        .assert().success();

    let out = Command::cargo_bin("kronloopctl").unwrap()
        .args(["--data-dir", td.path().to_str().unwrap(), "--json", "job", "get", "upd-1"])
        .assert().success();
    let v: serde_json::Value =
        serde_json::from_str(&String::from_utf8(out.get_output().stdout.clone()).unwrap()).unwrap();
    assert_eq!(v["cron"], "15 * * * *");
}
```

- [ ] **Step 11.2: Implement**

```rust
// crates/kronloopctl/src/commands/job_update.rs
use crate::cli::JobUpdate;
use crate::commands::resolve::job_by_ident;
use crate::runtime::Runtime;
use relay_core::audit::job_events;
use relay_core::job::JobPatch;
use std::collections::BTreeSet;

pub async fn run(rt: &Runtime, args: JobUpdate, json: bool) -> anyhow::Result<()> {
    let j = job_by_ident(&rt.repo, &args.ident).await?;
    let mut changed: BTreeSet<&'static str> = BTreeSet::new();
    let mut patch = JobPatch::default();

    if let Some(name) = args.name { patch.name = Some(name); changed.insert("name"); }
    if let Some(cron) = args.cron { patch.cron = Some(cron); changed.insert("cron"); }
    if let Some(file) = args.prompt_file {
        patch.prompt_body = Some(std::fs::read_to_string(&file)?);
        changed.insert("prompt_body");
    }
    if let Some(m) = args.model { patch.model = Some(Some(m)); changed.insert("model"); }
    if let Some(c) = args.cwd { patch.cwd = Some(Some(c.to_string_lossy().into_owned())); changed.insert("cwd"); }
    if let Some(t) = args.timeout_sec { patch.timeout_sec = Some(t); changed.insert("timeout_sec"); }

    if changed.is_empty() {
        anyhow::bail!("no fields to update");
    }

    let updated = rt.repo.update_job(&rt.dirs, &j.id, patch).await?;

    // If enabled, reinstall to pick up the new cron/prompt.
    if updated.enabled {
        let _ = rt.scheduler.uninstall(&updated.id);
        rt.scheduler.install(&updated, &rt.runner_path)?;
    }

    let fields: Vec<&str> = changed.iter().copied().collect();
    job_events::emit_job_update(&*rt.audit_sink, &updated.id, &fields, &rt.ctx);

    if json {
        println!("{}", serde_json::to_string(&updated)?);
    } else {
        println!("updated {} (fields: {})", updated.id, fields.join(","));
    }
    Ok(())
}
```

Wire dispatch.

- [ ] **Step 11.3: Test passes; commit.**

```bash
git add crates/kronloopctl/src/commands/job_update.rs \
        crates/kronloopctl/src/commands/mod.rs \
        crates/kronloopctl/tests/job_update.rs
git commit -m "feat(kronloopctl): job update subcommand"
```

---

## Task 12: `job run-now` subcommand

**Files:**
- Create: `crates/kronloopctl/src/commands/job_run_now.rs`
- No automated test (would shell out to real kronloop-run); manual verification only.

- [ ] **Step 12.1: Implement**

```rust
// crates/kronloopctl/src/commands/job_run_now.rs
use crate::cli::JobRunNow;
use crate::commands::resolve::job_by_ident;
use crate::runtime::Runtime;
use std::process::{Command, Stdio};

pub async fn run(rt: &Runtime, args: JobRunNow) -> anyhow::Result<()> {
    let j = job_by_ident(&rt.repo, &args.ident).await?;
    let status = Command::new(&rt.runner_path)
        .args(["--job-id", &j.id])
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()?;
    if !status.success() {
        anyhow::bail!("kronloop-run exited with {}", status);
    }
    Ok(())
}
```

Wire dispatch.

- [ ] **Step 12.2: Manual verify**

Run: `cd /home/jace/dev/relay && cargo build && ./target/debug/kronloopctl job add --name rn-1 --cron "0 0 1 1 *" --prompt-file <(echo "echo hi") --enabled false && ./target/debug/kronloopctl job run-now rn-1`

(Process substitution requires bash; otherwise write to a temp file.)

Expected: kronloop-run prints something. Exit 0.

- [ ] **Step 12.3: Commit.**

```bash
git add crates/kronloopctl/src/commands/job_run_now.rs \
        crates/kronloopctl/src/commands/mod.rs
git commit -m "feat(kronloopctl): job run-now subcommand"
```

---

## Task 13: Update AuditLog.tsx to render Cli context

**Files:**
- Modify: `src/routes/AuditLog.tsx`

- [ ] **Step 13.1: Find the context-rendering switch**

Grep for the existing context cases. Likely a switch on `event.context_kind` or similar.

```bash
cd /home/jace/dev/relay && grep -n "ui_reveal\|ui_edit\|job_run\|import" src/routes/AuditLog.tsx
```

- [ ] **Step 13.2: Add the `cli` case**

The agent name is stored in the audit row's `detail` JSON under the `cli_agent` key (the `emit` helper in Task 3 puts it there). Read the existing context-rendering switch first, then add a case matching the surrounding pattern. Conceptually:

```tsx
case "cli":
    return <span>cli (agent: {event.detail?.cli_agent ?? "unknown"})</span>;
```

(Use the same `span` / class / formatting as the other cases — match style, don't invent.)

- [ ] **Step 13.3: Commit.**

```bash
git add src/routes/AuditLog.tsx crates/relay-core/src/audit/sink.rs
git commit -m "feat(audit): render cli context in audit log UI"
```

(Skip if no React/sink change was needed.)

---

## Task 14: End-to-end smoke (full round-trip + audit)

**Files:**
- Create: `crates/kronloopctl/tests/e2e_round_trip.rs`

- [ ] **Step 14.1: Write the test**

```rust
// crates/kronloopctl/tests/e2e_round_trip.rs
use assert_cmd::Command;
use tempfile::tempdir;

#[test]
fn full_round_trip_audit_log_records_cli_context() {
    let td = tempdir().unwrap();
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "body").unwrap();
    let data = td.path().to_str().unwrap();

    let run = |args: &[&str]| {
        Command::cargo_bin("kronloopctl").unwrap()
            .args(["--data-dir", data, "--agent", "e2e-test"])
            .args(args)
            .assert().success()
    };

    run(&["job", "add", "--name", "e2e", "--cron", "0 * * * *",
          "--prompt-file", prompt.to_str().unwrap(), "--enabled", "false"]);
    run(&["job", "update", "e2e", "--cron", "30 * * * *"]);
    run(&["job", "disable", "e2e"]);
    run(&["job", "delete", "e2e", "--yes"]);

    // Inspect the audit log directly via sqlite (workspace has sqlx; use a quick rusqlite-ish read)
    let db_path = std::path::Path::new(data).join("relay.db");
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    let mut stmt = conn.prepare("SELECT action, context_kind FROM audit_log ORDER BY id").unwrap();
    let rows: Vec<(String, String)> = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
        .map(Result::unwrap).collect();

    let cli_actions: Vec<&str> = rows.iter().filter(|(_, k)| k == "cli").map(|(a, _)| a.as_str()).collect();
    assert!(cli_actions.contains(&"job_create"));
    assert!(cli_actions.contains(&"job_update"));
    assert!(cli_actions.contains(&"job_disable"));
    assert!(cli_actions.contains(&"job_delete"));
}
```

Add to dev-deps in `crates/kronloopctl/Cargo.toml`:

```toml
rusqlite = "0.31"
```

- [ ] **Step 14.2: Run; commit.**

```bash
cargo test -p kronloopctl --test e2e_round_trip
git add crates/kronloopctl/tests/e2e_round_trip.rs crates/kronloopctl/Cargo.toml
git commit -m "test(kronloopctl): e2e round-trip with audit context check"
```

---

## Task 15: Workspace-wide check

- [ ] **Step 15.1:** `cd /home/jace/dev/relay && cargo fmt --all`
- [ ] **Step 15.2:** `cargo clippy --all-targets -- -D warnings`
- [ ] **Step 15.3:** `cargo test --workspace`
- [ ] **Step 15.4:** `./scripts/check-no-unknown-context.sh`
- [ ] **Step 15.5:** Commit any fmt-only changes:

```bash
git add -A && git commit -m "style: cargo fmt --all" --allow-empty
```

(Skip the commit if the tree is clean.)

---

## Task 16: Use kronloopctl to schedule today's two posts

**Files:**
- Two prompt files, then two `kronloopctl job add` invocations.

The prompt body for each scheduled job is what `kronloop-run` feeds to `claude -p`. Since we want `claude` to invoke `~/Obsidian/obsidian-brain/.inbox/scripts/create-post.py "<body>"`, the prompt body just says exactly that. The job runs `claude` headlessly; `claude` reads the prompt, calls Bash, the script publishes.

- [ ] **Step 16.1: Build the release binary**

```bash
cd /home/jace/dev/relay && cargo build --release -p kronloopctl
```

- [ ] **Step 16.2: Write the prompt files**

```bash
mkdir -p /tmp/kronloop-today
cat > /tmp/kronloop-today/post-1620.md <<'EOF'
Run this command exactly, with no questions, no edits, no extra explanation, and confirm the URL printed by the script:

/home/jace/Obsidian/obsidian-brain/.inbox/scripts/create-post.py "Saturday devs: what's the smallest thing
you're shipping today? Drop it below."
EOF

cat > /tmp/kronloop-today/post-2101.md <<'EOF'
Run this command exactly, with no questions, no edits, no extra explanation, and confirm the URL printed by the script:

/home/jace/Obsidian/obsidian-brain/.inbox/scripts/create-post.py "My favorite hobby is acting like Claude
isn't doing 80% of the work."
EOF
```

- [ ] **Step 16.3: Schedule the 16:20 post**

```bash
/home/jace/dev/relay/target/release/kronloopctl job add \
    --once \
    --agent claude-code \
    --name "threads-1620-2026-05-30" \
    --cron "20 16 30 5 *" \
    --prompt-file /tmp/kronloop-today/post-1620.md \
    --allowed-tool "Bash"
```

Expected: prints `created job <uuid> (threads-1620-2026-05-30) cron="20 16 30 5 *" enabled=true run_once=true`.

- [ ] **Step 16.4: Verify it's installed**

```bash
systemctl --user list-timers | grep threads-1620
```

Expected: a line showing `relay-threads-1620-2026-05-30-<uuid>.timer` with next run at today 16:20.

- [ ] **Step 16.5: Schedule the 21:01 post**

```bash
/home/jace/dev/relay/target/release/kronloopctl job add \
    --once \
    --agent claude-code \
    --name "threads-2101-2026-05-30" \
    --cron "1 21 30 5 *" \
    --prompt-file /tmp/kronloop-today/post-2101.md \
    --allowed-tool "Bash"
```

- [ ] **Step 16.6: Verify both timers**

```bash
/home/jace/dev/relay/target/release/kronloopctl job list
systemctl --user list-timers | grep threads-
```

Both jobs listed; both timers scheduled for today.

- [ ] **Step 16.7: Confirm with the user**

Show the user the two timer rows + the two job IDs and wait for thumbs-up. **Do not commit** anything for this task — these are runtime artifacts.

---

## Self-review summary

- **Spec coverage:** CRUD (Tasks 6–12) ✓; one-shot (Task 1 + Task 6 hook wiring) ✓; AuditContext::Cli (Task 2) ✓; audit emit for every CLI write (Task 3 + each command) ✓; rollback bug-fix (Task 4) ✓; GUI render of cli context (Task 13) ✓; today's two posts scheduled (Task 16) ✓.
- **Placeholder scan:** no TBDs, all code shown.
- **Type consistency:** `Job.run_once: bool`, `NewJob.run_once: bool` with `#[serde(default)]`, `JobPatch.run_once: Option<bool>` used consistently across Tasks 1, 6, 11.
- **`InMemoryAuditSink::snapshot`** is referenced in Task 3.1. The test will fail loudly if that name differs from the real one — the engineer should grep `audit/sink.rs` and use the correct accessor. Worst case: replace `snapshot()` with whatever the test sink uses (e.g. `events()` or `into_inner()`).
- **`CoreError::Internal`** referenced in Task 4 — the test will surface it if missing; Step 4.5 calls it out.

---

## Execution recommendation

Tasks 1–5 are sequentially dependent (schema → types → audit → helper → scaffold). Tasks 6, 7, 8, 9, 10, 11, 12 can run in parallel after Task 6 lands (each touches a separate file in `crates/kronloopctl/src/commands/`, and a separate test file). Task 13 is independent. Task 14 needs everything. Task 15 is a final sweep. Task 16 is the runtime ship.

Time budget: ~5h to first fire (16:20). Realistic order:

1. Foundation (Tasks 1–4): ~75 min
2. Scaffold (Task 5): ~15 min
3. job add (Task 6): ~25 min — **this alone is enough to schedule today**
4. ship today's 16:20 post via Task 16.1–16.4 — risk-mitigation checkpoint
5. Tasks 7–14 in parallel waves: ~90 min
6. Sweep (Task 15) and 21:01 post (Task 16.5–16.7): ~30 min

Recommendation: after Task 6 + the 16:20 post is scheduled, the time pressure is over — the remaining work can land at a normal pace.
