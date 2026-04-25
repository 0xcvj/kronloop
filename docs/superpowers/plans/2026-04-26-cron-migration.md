# Cron-to-Relay migration & post-run hook — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add an optional `post_run_hook` field to Relay's `Job` so `relay-run` calls a user-supplied binary with `<name> <rc> <log> <duration_sec>` after every run, then deliver the migration data sheet and pilot runbook for moving the user's 12 hand-rolled cron jobs into Relay.

**Architecture:** New nullable `post_run_hook TEXT` column on `jobs` (SQLite migration 0003). `Job`/`NewJob`/`JobPatch` get the field and serde flows it through Tauri commands automatically. `relay-run` gains a `hook` module that, when the field is `Some`, spawns the binary post-run with a 30s wall-clock timeout and appends its output to the run log — but never alters `runs.exit_code`. Frontend Editor form gains a single optional text input under the existing skip-permissions switch. Migration is performed manually by the user through the GUI using the data sheet doc.

**Tech Stack:** Rust + sqlx (relay-core), Tokio (relay-run), React + TanStack Query (frontend), Tauri 2.x.

**Spec:** `docs/superpowers/specs/2026-04-25-cron-migration-design.md`

---

## File Structure

**Created:**
- `crates/relay-core/migrations/0003_post_run_hook.sql` — schema migration adding the column
- `crates/relay-run/src/hook.rs` — new module: `pub async fn run(path, name, rc, log_path, duration_sec, log_writer)`. Owns hook spawning, timeout, and log-write logic.
- `tests/fixtures/fake-hook/fake-hook.sh` — shell fixture used by relay-run tests; echoes argv to stdout, optionally sleeps / exits non-zero based on env vars.
- `docs/superpowers/specs/2026-04-26-cron-migration-data-sheet.md` — per-job migration data (12 jobs × name/cron/env/cwd/prompt-source/hook).
- `docs/superpowers/specs/2026-04-26-cron-migration-runbook.md` — pilot + bulk migration runbook with rollback steps.

**Modified:**
- `crates/relay-core/src/job.rs` — add `post_run_hook: Option<String>` to `Job`, `NewJob`, `JobPatch`.
- `crates/relay-core/src/db.rs` — extend `create_job` INSERT, all `SELECT` projections, and `update_job` UPDATE/merge to include the new field.
- `crates/relay-core/src/lib.rs` — add round-trip test (and update `repo_opens_and_migrates_in_memory` schema_version assertion to `"3"`).
- `crates/relay-run/src/main.rs` — add `mod hook;` and call `hook::run(...)` after `repo.finish_run` if `job.post_run_hook` is `Some`.
- `crates/relay-run/Cargo.toml` — no changes expected (Tokio + relay-core already present).
- `src/types/relay.ts` — add `post_run_hook` to `Job`, `NewJob`, `JobPatch` interfaces.
- `src/routes/Editor.tsx` — add `post_run_hook` to `defaultForm`, hydrate on edit, send on save, render the input.
- `tests/fixtures/fake-claude/` — unchanged; we add a sibling `fake-hook/` directory.

---

## Task 1: SQL migration adds `post_run_hook` column

**Files:**
- Create: `crates/relay-core/migrations/0003_post_run_hook.sql`

- [ ] **Step 1: Create the migration file**

```sql
-- crates/relay-core/migrations/0003_post_run_hook.sql
ALTER TABLE jobs ADD COLUMN post_run_hook TEXT;
UPDATE settings SET value = '3' WHERE key = 'schema_version';
```

- [ ] **Step 2: Verify the migration file is detected by sqlx**

Run: `cd ~/dev/relay && cargo build -p relay-core`
Expected: clean build. sqlx's `migrate!("./migrations")` macro is `include_dir`-based; new files are picked up automatically.

- [ ] **Step 3: Commit**

```bash
cd ~/dev/relay
git add crates/relay-core/migrations/0003_post_run_hook.sql
git commit -m "feat(relay-core): add post_run_hook column migration (0003)"
```

---

## Task 2: Add `post_run_hook` field to Job model

**Files:**
- Modify: `crates/relay-core/src/job.rs`

- [ ] **Step 1: Add the field to all three structs**

Open `crates/relay-core/src/job.rs` and add `post_run_hook: Option<String>` to:
1. `Job` (after `dangerously_skip_permissions`, before `deleted_at`)
2. `NewJob` (after `dangerously_skip_permissions`, last field)
3. `JobPatch` (after `dangerously_skip_permissions`, last field)

For `Job`, the field needs to round-trip via sqlx — `Option<String>` already satisfies `sqlx::Decode` for SQLite TEXT.

For `JobPatch`, use `pub post_run_hook: Option<Option<String>>` to preserve the patch semantic where `None` = "don't change", `Some(None)` = "clear", `Some(Some(s))` = "set" — matching how `model`, `cwd`, etc. are typed in the same struct.

- [ ] **Step 2: Build to verify**

Run: `cd ~/dev/relay && cargo build -p relay-core`
Expected: clean build (db.rs will fail to compile in Task 3 — that's expected; for now we just want this struct edit to be syntactically correct).

If db.rs already errors here, that's OK — we wire it up next.

- [ ] **Step 3: Commit**

```bash
git add crates/relay-core/src/job.rs
git commit -m "feat(relay-core): add post_run_hook field to Job/NewJob/JobPatch"
```

---

## Task 3: Wire `post_run_hook` through the Repo SQL

**Files:**
- Modify: `crates/relay-core/src/db.rs`

- [ ] **Step 1: Update `create_job` to insert `post_run_hook`**

Change the INSERT statement and bind list to include the new column. Replace the existing INSERT block:

```rust
sqlx::query(
    "INSERT INTO jobs (id, name, cron, prompt_path, enabled, model, cwd, \
     allowed_tools, mcp, env, timeout_sec, dangerously_skip_permissions, \
     post_run_hook, created_at, updated_at) \
     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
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
.bind(now)
.bind(now)
.execute(&mut *tx)
.await?;
```

- [ ] **Step 2: Update all three SELECT projections to read `post_run_hook`**

There are four SELECT statements that pull from `jobs`: `get_job`, `get_job_by_name`, and two branches of `list_jobs`. In each, add `post_run_hook` to the column list **between `dangerously_skip_permissions` and `deleted_at`** so the order matches the `Job` struct field order.

For `get_job`:
```rust
let row: Option<Job> = sqlx::query_as::<_, Job>(
    "SELECT id, name, cron, prompt_path, \
     CAST(enabled AS BOOLEAN) AS enabled, \
     model, cwd, allowed_tools, mcp, env, timeout_sec, \
     CAST(dangerously_skip_permissions AS BOOLEAN) AS dangerously_skip_permissions, \
     post_run_hook, \
     deleted_at, created_at, updated_at FROM jobs WHERE id = ?1",
)
```

Apply the same insertion (`post_run_hook,`) to `get_job_by_name`, and to **both** branches of the `if include_deleted` in `list_jobs`.

- [ ] **Step 3: Update `update_job` to merge and persist `post_run_hook`**

Inside `update_job`, after the existing `let dangerously_skip_permissions = …;` line, add:

```rust
let post_run_hook = patch
    .post_run_hook
    .unwrap_or(current.post_run_hook.clone());
```

(`patch.post_run_hook` is `Option<Option<String>>`; `unwrap_or` falls back to current when the patch field is `None`.)

Then update the UPDATE statement and bind list:

```rust
sqlx::query(
    "UPDATE jobs SET name=?1, cron=?2, enabled=?3, model=?4, cwd=?5, \
     allowed_tools=?6, mcp=?7, env=?8, timeout_sec=?9, \
     dangerously_skip_permissions=?10, post_run_hook=?11, \
     updated_at=?12 WHERE id=?13",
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
.bind(now)
.bind(id)
.execute(&mut *tx)
.await?;
```

- [ ] **Step 4: Build to verify**

Run: `cd ~/dev/relay && cargo build -p relay-core`
Expected: clean build, no warnings about unused fields.

- [ ] **Step 5: Commit**

```bash
git add crates/relay-core/src/db.rs
git commit -m "feat(relay-core): persist post_run_hook in create/get/list/update"
```

---

## Task 4: Update existing migration test + add round-trip test

**Files:**
- Modify: `crates/relay-core/src/lib.rs`

- [ ] **Step 1: Bump the schema_version assertion**

Find this test in `crates/relay-core/src/lib.rs`:

```rust
#[tokio::test]
async fn repo_opens_and_migrates_in_memory() {
    let repo = db::Repo::open_in_memory().await.unwrap();
    let v = repo.settings_get("schema_version").await.unwrap();
    assert_eq!(v.as_deref(), Some("2"));
}
```

Change `"2"` to `"3"`.

- [ ] **Step 2: Run the test to confirm migration runs cleanly**

Run: `cd ~/dev/relay && cargo test -p relay-core repo_opens_and_migrates_in_memory`
Expected: PASS.

- [ ] **Step 3: Add a round-trip test for `post_run_hook`**

Append to the same `mod tests {}` block in `crates/relay-core/src/lib.rs`, after `repo_dangerously_skip_permissions_roundtrip`:

```rust
#[tokio::test]
async fn repo_post_run_hook_roundtrip() {
    let repo = db::Repo::open_in_memory().await.unwrap();
    let tmp = tempfile::tempdir().unwrap();
    std::env::set_var("RELAY_DATA_DIR", tmp.path());
    let dirs = paths::Dirs::resolve().unwrap();
    dirs.ensure().unwrap();

    // Create with a hook.
    let j = repo
        .create_job(
            &dirs,
            job::NewJob {
                name: "with-hook".into(),
                cron: "0 0 * * *".into(),
                prompt_body: "x".into(),
                enabled: true,
                model: None,
                cwd: None,
                allowed_tools: None,
                mcp: None,
                env: None,
                timeout_sec: None,
                dangerously_skip_permissions: false,
                post_run_hook: Some("/usr/local/bin/notify".into()),
            },
        )
        .await
        .unwrap();
    assert_eq!(j.post_run_hook.as_deref(), Some("/usr/local/bin/notify"));

    let fetched = repo.get_job(&j.id).await.unwrap();
    assert_eq!(fetched.post_run_hook.as_deref(), Some("/usr/local/bin/notify"));

    // Patch to clear.
    let cleared = repo
        .update_job(
            &dirs,
            &j.id,
            job::JobPatch {
                post_run_hook: Some(None),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(cleared.post_run_hook, None);

    // Patch to set a different value.
    let reset = repo
        .update_job(
            &dirs,
            &j.id,
            job::JobPatch {
                post_run_hook: Some(Some("/opt/hook".into())),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(reset.post_run_hook.as_deref(), Some("/opt/hook"));

    // Omitting the field on patch preserves the prior value.
    let preserved = repo
        .update_job(
            &dirs,
            &j.id,
            job::JobPatch {
                name: Some("renamed-with-hook".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(preserved.post_run_hook.as_deref(), Some("/opt/hook"));

    std::env::remove_var("RELAY_DATA_DIR");
}
```

You will also need to add `post_run_hook: None,` to every other `NewJob { ... }` literal in the same file (search for `NewJob {`). The compiler will tell you exactly which ones if you forget.

- [ ] **Step 4: Run all relay-core tests**

Run: `cd ~/dev/relay && cargo test -p relay-core`
Expected: all green, including the new `repo_post_run_hook_roundtrip`.

- [ ] **Step 5: Commit**

```bash
git add crates/relay-core/src/lib.rs
git commit -m "test(relay-core): post_run_hook round-trip + schema_version bump"
```

---

## Task 5: Add `fake-hook` test fixture

**Files:**
- Create: `tests/fixtures/fake-hook/fake-hook.sh`

- [ ] **Step 1: Write the fixture script**

```bash
#!/usr/bin/env bash
# Stand-in for a post-run hook used by relay-run integration tests.
#
# Args (positional):
#   $1 = job name
#   $2 = exit code of the claude run
#   $3 = path to the run log file
#   $4 = duration in seconds
#
# Env vars (control behavior):
#   FAKE_HOOK_SLEEP:  seconds to sleep before exiting (default 0)
#   FAKE_HOOK_EXIT:   exit code (default 0)
#   FAKE_HOOK_SINK:   path to a file where argv + selected env are appended
set -eu
if [[ -n "${FAKE_HOOK_SINK:-}" ]]; then
  {
    printf 'name=%s\n' "$1"
    printf 'rc=%s\n' "$2"
    printf 'log=%s\n' "$3"
    printf 'duration=%s\n' "$4"
    printf 'NTFY_TOPIC=%s\n' "${NTFY_TOPIC:-<unset>}"
  } >> "$FAKE_HOOK_SINK"
fi
sleep "${FAKE_HOOK_SLEEP:-0}"
exit "${FAKE_HOOK_EXIT:-0}"
```

- [ ] **Step 2: Make it executable**

Run: `chmod +x ~/dev/relay/tests/fixtures/fake-hook/fake-hook.sh`

- [ ] **Step 3: Commit**

```bash
git add tests/fixtures/fake-hook/fake-hook.sh
git commit -m "test(fixtures): add fake-hook for post-run hook tests"
```

---

## Task 6: Implement the `hook` module in relay-run

**Files:**
- Create: `crates/relay-run/src/hook.rs`

- [ ] **Step 1: Write the hook module**

```rust
// crates/relay-run/src/hook.rs
//
// Best-effort post-run hook invocation. Hook problems must NEVER mutate
// runs.exit_code — that field is owned exclusively by the claude process.

use crate::log_writer::{Stream, TimestampingWriter};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

const HOOK_TIMEOUT: Duration = Duration::from_secs(30);
const HOOK_KILL_GRACE: Duration = Duration::from_secs(10);

/// Run the post-run hook. Errors are logged into the run log and swallowed.
pub async fn run(
    hook: &Path,
    job_name: &str,
    rc: i32,
    log_path: &Path,
    duration_sec: u64,
) {
    if !hook.exists() {
        append(log_path, &format!("hook not found: {}\n", hook.display())).await;
        return;
    }

    let mut cmd = Command::new(hook);
    cmd.arg(job_name)
        .arg(rc.to_string())
        .arg(log_path)
        .arg(duration_sec.to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            append(log_path, &format!("hook spawn failed: {e}\n")).await;
            return;
        }
    };

    let stdout = child.stdout.take().expect("piped");
    let stderr = child.stderr.take().expect("piped");
    let mut out_reader = BufReader::new(stdout).lines();
    let mut err_reader = BufReader::new(stderr).lines();

    let writer_path = PathBuf::from(log_path);
    let stream_task = tokio::spawn(async move {
        let mut writer = match TimestampingWriter::open(&writer_path).await {
            Ok(w) => w,
            Err(_) => return,
        };
        loop {
            tokio::select! {
                line = out_reader.next_line() => match line {
                    Ok(Some(mut l)) => { l.push('\n'); let _ = writer.write_line(l.as_bytes(), Stream::Stdout).await; }
                    _ => break,
                },
                line = err_reader.next_line() => match line {
                    Ok(Some(mut l)) => { l.push('\n'); let _ = writer.write_line(l.as_bytes(), Stream::Stderr).await; }
                    _ => break,
                },
            }
        }
        // Drain any remaining lines after one stream closes.
        while let Ok(Some(mut l)) = out_reader.next_line().await {
            l.push('\n');
            let _ = writer.write_line(l.as_bytes(), Stream::Stdout).await;
        }
        while let Ok(Some(mut l)) = err_reader.next_line().await {
            l.push('\n');
            let _ = writer.write_line(l.as_bytes(), Stream::Stderr).await;
        }
    });

    let wait_result = tokio::time::timeout(HOOK_TIMEOUT, child.wait()).await;
    let _ = stream_task.await;

    match wait_result {
        Ok(Ok(status)) => {
            let code = status.code().unwrap_or(-1);
            if code != 0 {
                append(log_path, &format!("hook exited rc={code}\n")).await;
            }
        }
        Ok(Err(e)) => {
            append(log_path, &format!("hook wait error: {e}\n")).await;
        }
        Err(_) => {
            crate::timeout::terminate_then_kill(&mut child, HOOK_KILL_GRACE).await;
            append(log_path, "hook timed out\n").await;
        }
    }
}

async fn append(log_path: &Path, msg: &str) {
    if let Ok(mut writer) = TimestampingWriter::open(log_path).await {
        let _ = writer.write_line(msg.as_bytes(), Stream::Stderr).await;
    }
}
```

- [ ] **Step 2: Build to verify**

Run: `cd ~/dev/relay && cargo build -p relay-run`
Expected: build fails with "module `hook` is not declared in `main.rs`" — that's expected; we wire it up in Task 7.

If you see other errors (missing imports, etc.), fix the module before moving on.

- [ ] **Step 3: Commit**

```bash
git add crates/relay-run/src/hook.rs
git commit -m "feat(relay-run): hook module with timeout + best-effort spawn"
```

---

## Task 7: Wire `hook::run` into `relay-run/src/main.rs`

**Files:**
- Modify: `crates/relay-run/src/main.rs`

- [ ] **Step 1: Declare the module**

At the top of `crates/relay-run/src/main.rs`, in the existing module declaration block:

```rust
mod hook;
mod lock;
mod log_writer;
mod spawn;
mod timeout;
```

(Insert `mod hook;` alphabetically before `mod lock;`.)

- [ ] **Step 2: Call `hook::run` after `repo.finish_run`**

In the `async fn run(job_name: &str)` function, locate the existing `repo.finish_run(...)` call near the end. Immediately after it (before `Ok(outcome.exit_code)`), add:

```rust
    if let Some(hook_path) = job.post_run_hook.as_deref() {
        let duration_sec = (outcome.duration_ms / 1000).max(0) as u64;
        hook::run(
            std::path::Path::new(hook_path),
            &job.name,
            outcome.exit_code,
            &log_path,
            duration_sec,
        )
        .await;
    }
```

- [ ] **Step 3: Build to verify**

Run: `cd ~/dev/relay && cargo build -p relay-run`
Expected: clean build.

- [ ] **Step 4: Run existing relay-run unit tests**

Run: `cd ~/dev/relay && cargo test -p relay-run --lib`
Expected: existing `spawn_tests`, `timeout_tests`, `tests` modules all pass.

- [ ] **Step 5: Commit**

```bash
git add crates/relay-run/src/main.rs
git commit -m "feat(relay-run): invoke post_run_hook after finish_run"
```

---

## Task 8: Integration test — hook fires with correct argv and env

**Files:**
- Modify: `crates/relay-run/tests/integration.rs`

- [ ] **Step 1: Add a fixture helper for fake-hook**

After the existing `fixture_fake_claude_dir()` helper, add:

```rust
fn fixture_fake_hook_path() -> std::path::PathBuf {
    let mut p = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.pop();
    p.pop();
    p.push("tests");
    p.push("fixtures");
    p.push("fake-hook");
    p.push("fake-hook.sh");
    p
}
```

- [ ] **Step 2: Extend the `bootstrap` helper to accept `post_run_hook` and per-job env**

Change `bootstrap` to take two additional parameters: `post_run_hook: Option<&str>` and `env_json: Option<&str>`. Its body should bind both into the existing `INSERT INTO jobs(...)` statement. Update the callers in existing tests to pass `None, None` for these new args (the compiler will list them).

The new INSERT becomes:

```rust
conn.execute(
    "INSERT INTO jobs(id,name,cron,prompt_path,enabled,timeout_sec,env,post_run_hook,created_at,updated_at) \
     VALUES(?1,?2,?3,?4,1,?5,?6,?7,?8,?8)",
    rusqlite::params![
        format!("{name}-id"),
        name,
        cron,
        dir.join(format!("prompts/{name}-id.md"))
            .to_string_lossy()
            .to_string(),
        timeout,
        env_json,
        post_run_hook,
        now,
    ],
)
.unwrap();
```

Note: the `_sqlx_migrations` checksum block still only seeds version 1 — sqlx will run migrations 2 and 3 itself when the binary opens the DB, adding `dangerously_skip_permissions` and `post_run_hook` to the row created above. (Both columns default to NULL/0, which is fine.)

- [ ] **Step 3: Add the integration test**

Append at the bottom of `crates/relay-run/tests/integration.rs`:

```rust
#[test]
fn post_run_hook_fires_with_correct_argv_and_inherits_env() {
    let tmp = tempfile::tempdir().unwrap();
    let sink = tmp.path().join("hook-sink.txt");
    let hook = fixture_fake_hook_path();

    let env_json = serde_json::json!({
        "NTFY_TOPIC": "test-topic-abc",
        "FAKE_HOOK_SINK": sink.to_string_lossy(),
    })
    .to_string();

    bootstrap(
        tmp.path(),
        "hooked",
        "* * * * *",
        "noop",
        60,
        Some(hook.to_string_lossy().as_ref()),
        Some(&env_json),
    );

    let out = Command::new(bin())
        .env("RELAY_DATA_DIR", tmp.path())
        .env("PATH", fixture_fake_claude_dir())
        .env("FAKE_CLAUDE_EXIT", "0")
        .arg("hooked")
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&out.stderr));

    let body = std::fs::read_to_string(&sink).expect("hook sink not written");
    assert!(body.contains("name=hooked"), "argv name: {body}");
    assert!(body.contains("rc=0"), "argv rc: {body}");
    assert!(body.contains("NTFY_TOPIC=test-topic-abc"), "env inherit: {body}");
}
```

(Call `bootstrap` directly with the new 7-arg signature defined in Step 2.)

- [ ] **Step 4: Add a "hook missing does not fail run" test**

```rust
#[test]
fn post_run_hook_missing_binary_does_not_fail_run() {
    let tmp = tempfile::tempdir().unwrap();
    bootstrap(
        tmp.path(),
        "missing-hook",
        "* * * * *",
        "noop",
        60,
        Some("/nonexistent/path/to/hook"),
        None,
    );

    let out = Command::new(bin())
        .env("RELAY_DATA_DIR", tmp.path())
        .env("PATH", fixture_fake_claude_dir())
        .env("FAKE_CLAUDE_EXIT", "0")
        .arg("missing-hook")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
}
```

- [ ] **Step 5: Add a "hook timeout does not fail run" test**

```rust
#[test]
fn post_run_hook_timeout_does_not_fail_run() {
    let tmp = tempfile::tempdir().unwrap();
    let hook = fixture_fake_hook_path();
    let env_json = serde_json::json!({ "FAKE_HOOK_SLEEP": "60" }).to_string();
    bootstrap(
        tmp.path(),
        "slow-hook",
        "* * * * *",
        "noop",
        60,
        Some(hook.to_string_lossy().as_ref()),
        Some(&env_json),
    );

    let out = Command::new(bin())
        .env("RELAY_DATA_DIR", tmp.path())
        .env("PATH", fixture_fake_claude_dir())
        .env("FAKE_CLAUDE_EXIT", "0")
        .arg("slow-hook")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
}
```

Note: this test takes ~30s real-time because the hook timeout is 30s. Acceptable for a CI test; if you want faster feedback, add a `#[ignore]` tag and run it manually with `cargo test -p relay-run -- --ignored`.

- [ ] **Step 6: Add `serde_json` to relay-run dev-dependencies**

Edit `crates/relay-run/Cargo.toml`, under `[dev-dependencies]`:

```toml
serde_json = { workspace = true }
```

- [ ] **Step 7: Run the integration tests**

Run: `cd ~/dev/relay && cargo test -p relay-run --test integration`
Expected: all tests pass. The slow-hook test will take ~30s; everything else is fast.

- [ ] **Step 8: Commit**

```bash
git add crates/relay-run/tests/integration.rs crates/relay-run/Cargo.toml
git commit -m "test(relay-run): post_run_hook argv, env inherit, missing, timeout"
```

---

## Task 9: Frontend type definitions

**Files:**
- Modify: `src/types/relay.ts`

- [ ] **Step 1: Add `post_run_hook` to all three interfaces**

In `Job`, after `dangerously_skip_permissions`:

```ts
post_run_hook: string | null;
```

In `NewJob`, after `dangerously_skip_permissions` (last field before the closing brace):

```ts
post_run_hook: string | null;
```

In `JobPatch`, after `dangerously_skip_permissions?`:

```ts
post_run_hook?: string | null;
```

- [ ] **Step 2: Typecheck**

Run: `cd ~/dev/relay && pnpm typecheck`
Expected: should fail with errors in `Editor.tsx` (missing field in `defaultForm`). That's expected — Task 10 fixes it.

- [ ] **Step 3: Commit**

```bash
git add src/types/relay.ts
git commit -m "feat(types): add post_run_hook to Job/NewJob/JobPatch"
```

---

## Task 10: Frontend Editor form input

**Files:**
- Modify: `src/routes/Editor.tsx`

- [ ] **Step 1: Add to `defaultForm`**

Find `defaultForm` in `src/routes/Editor.tsx`. After `dangerously_skip_permissions: false,`, add:

```ts
post_run_hook: null,
```

- [ ] **Step 2: Hydrate on edit**

In the `useEffect` that calls `setForm({...})` from `job`, after `dangerously_skip_permissions: job.dangerously_skip_permissions,`, add:

```ts
post_run_hook: job.post_run_hook,
```

- [ ] **Step 3: Send on save**

In `onSave`, in the `update.mutateAsync({...})` patch object, after `dangerously_skip_permissions: form.dangerously_skip_permissions,`, add:

```ts
post_run_hook: form.post_run_hook,
```

- [ ] **Step 4: Render the input field**

After the existing skip-permissions switch block (the `<div className="flex items-start gap-3">` containing the `Switch`), insert:

```tsx
<div className="space-y-2">
  <Label>Post-run hook (optional)</Label>
  <Input
    placeholder="/home/jace/.local/bin/notify-cron"
    value={form.post_run_hook ?? ""}
    onChange={e =>
      setForm({
        ...form,
        post_run_hook: e.target.value.trim() === "" ? null : e.target.value,
      })
    }
  />
  <p className="text-xs text-muted-foreground max-w-md">
    Path to a binary called after each run with{" "}
    <span className="font-mono">name rc log_path duration_sec</span>. Inherits
    the job's env (e.g. <span className="font-mono">NTFY_TOPIC</span>). Failures
    don't affect the run's exit code.
  </p>
</div>
```

- [ ] **Step 5: Typecheck and lint**

Run: `cd ~/dev/relay && pnpm typecheck`
Expected: clean.

Run: `cd ~/dev/relay && pnpm test --run`
Expected: clean (no test changes, just confirming nothing broke).

- [ ] **Step 6: Visual smoke test**

Run: `cd ~/dev/relay && pnpm tauri dev`

Open the app → New Job. Confirm:
- "Post-run hook (optional)" field appears below the skip-permissions toggle
- Typing a path and saving persists it (open the saved job and confirm the field is populated)
- Clearing the field and saving reverts it to `null`

Close the dev server when done.

- [ ] **Step 7: Commit**

```bash
git add src/routes/Editor.tsx
git commit -m "feat(ui): post-run hook input on Editor"
```

---

## Task 11: Migration data sheet

**Files:**
- Create: `docs/superpowers/specs/2026-04-26-cron-migration-data-sheet.md`

- [ ] **Step 1: Capture the current crontab and prompt files**

Run these to gather source data:

```bash
crontab -l > /tmp/relay-migration-crontab.txt
ls ~/.claude/cron/prompts/
```

For each of the 12 jobs the user already has documented (see `~/Obsidian/obsidian-brain/9 - Operations/cron-jobs.md`), the job slug, schedule, and prompt path are known. The env vars are in `~/.config/openclaw/env`.

- [ ] **Step 2: Write the data sheet doc**

```markdown
---
title: Cron-to-Relay migration data sheet
date: 2026-04-26
status: ready
---

# Migration data sheet

For each of the 12 jobs, this is the literal input to type into Relay's New Job form.

## Common values (apply to all 12)

- **dangerously_skip_permissions**: ON
- **post_run_hook**: `/home/jace/.local/bin/notify-cron`
- **enabled**: ON
- **timeout_sec**: leave default (600) unless noted

## Common env vars

Copy these from `~/.config/openclaw/env` into the env editor for each job that
needs them. Per the design, **every job** should at minimum include
`NTFY_TOPIC`. Jobs that hit GitHub need the GitHub pair; jobs that hit
Threads need the Threads pair.

| Var | Value source |
|---|---|
| `NTFY_TOPIC` | `jace-cron-40a5ff9b2368d372` (all jobs) |
| `GITHUB_TOKEN` | from `~/.config/openclaw/env` |
| `GITHUB_USERNAME` | from `~/.config/openclaw/env` |
| `THREADS_ACCESS_TOKEN` | from `~/.config/openclaw/env` |
| `THREADS_USER_ID` | from `~/.config/openclaw/env` |

---

## Job 1: daily-threads
- **name**: `daily-threads`
- **cron**: `47 9 * * *`
- **prompt body source**: `~/.claude/cron/prompts/daily-threads.md`
- **env**: `NTFY_TOPIC`, `THREADS_ACCESS_TOKEN`, `THREADS_USER_ID`
- **cwd**: leave blank

## Job 2: carousel-content
- **name**: `carousel-content`
- **cron**: `13 10 * * 2,5`
- **prompt body source**: `~/.claude/cron/prompts/carousel-content.md`
- **env**: `NTFY_TOPIC`
- **cwd**: leave blank

## Job 3: weekly-seo
- **name**: `weekly-seo`
- **cron**: `22 12 * * 0`
- **prompt body source**: `~/.claude/cron/prompts/weekly-seo.md`
- **env**: `NTFY_TOPIC`
- **cwd**: leave blank

## Job 4: outreach-leads
- **name**: `outreach-leads`
- **cron**: `13 10 * * 1,3,4`
- **prompt body source**: `~/.claude/cron/prompts/outreach-leads.md`
- **env**: `NTFY_TOPIC`
- **cwd**: leave blank

## Job 5: weekly-os-monday-reminder
- **name**: `weekly-os-monday-reminder`
- **cron**: `0 9 * * 1`
- **prompt body source**: `~/.claude/cron/prompts/weekly-os-monday-reminder.md`
- **env**: `NTFY_TOPIC`
- **cwd**: leave blank

## Job 6: weekly-os-friday-reminder
- **name**: `weekly-os-friday-reminder`
- **cron**: `0 16 * * 5`
- **prompt body source**: `~/.claude/cron/prompts/weekly-os-friday-reminder.md`
- **env**: `NTFY_TOPIC`
- **cwd**: leave blank

## Job 7: metrics-daily (PILOT)
- **name**: `metrics-daily`
- **cron**: `0 11 * * *`
- **prompt body source**: `~/.claude/cron/prompts/metrics-daily.md`
- **env**: `NTFY_TOPIC`, `GITHUB_TOKEN`, `GITHUB_USERNAME`, `THREADS_ACCESS_TOKEN`, `THREADS_USER_ID`
- **cwd**: leave blank
- **Notes**: this is the pilot. Migrate first, validate, then continue.

## Job 8: inbox-weekly
- **name**: `inbox-weekly`
- **cron**: `0 9 * * 0`
- **prompt body source**: `~/.claude/cron/prompts/inbox-weekly.md`
- **env**: `NTFY_TOPIC`
- **cwd**: leave blank

## Job 9: inbox-nightly
- **name**: `inbox-nightly`
- **cron**: `0 22 * * *`
- **prompt body source**: `~/.claude/cron/prompts/inbox-nightly.md`
- **env**: `NTFY_TOPIC`
- **cwd**: leave blank

## Job 10: brain-review-weekly
- **name**: `brain-review-weekly`
- **cron**: `5 10 * * 1`
- **prompt body source**: `~/.claude/cron/prompts/brain-review-weekly.md`
- **env**: `NTFY_TOPIC`
- **cwd**: leave blank

## Job 11: brain-review-monthly
- **name**: `brain-review-monthly`
- **cron**: `20 10 1 * *`
- **prompt body source**: `~/.claude/cron/prompts/brain-review-monthly.md`
- **env**: `NTFY_TOPIC`
- **cwd**: leave blank

## Job 12: brain-review-quarterly
- **name**: `brain-review-quarterly`
- **cron**: `35 10 1 1,4,7,10 *`
- **prompt body source**: `~/.claude/cron/prompts/brain-review-quarterly.md`
- **env**: `NTFY_TOPIC`
- **cwd**: leave blank

---

## Per-job procedure (each of the 12)

1. Open Relay → New Job.
2. Fill **name**, **cron**, **post_run_hook**, **dangerously_skip_permissions**, **env** from the section above.
3. Paste the prompt body verbatim from `cat <prompt body source>`.
4. Save. Confirm the new `# BEGIN relay: <uuid>` block appears in `crontab -l`.
5. Comment out the legacy line for this job in `crontab -e` (prefix with `# `).
6. Click **Run now** in Relay.
7. Verify: phone ntfy ping (`OK <name> / rc=0 / ✅`), Relay UI shows the run with rc=0, log content looks correct.
8. Move to the next job. If verification fails, **stop** and debug before continuing.
```

- [ ] **Step 3: Cross-reference each job's env requirements**

Open each prompt file and skim — if it mentions GitHub, ensure GITHUB_* are listed. If Threads, THREADS_*. Update the per-job env list if you find a mismatch.

- [ ] **Step 4: Commit**

```bash
git add docs/superpowers/specs/2026-04-26-cron-migration-data-sheet.md
git commit -m "docs(spec): cron migration data sheet for 12 jobs"
```

---

## Task 12: Pilot + bulk migration runbook

**Files:**
- Create: `docs/superpowers/specs/2026-04-26-cron-migration-runbook.md`

- [ ] **Step 1: Write the runbook**

```markdown
---
title: Cron-to-Relay migration runbook
date: 2026-04-26
status: ready
---

# Runbook: cron → Relay migration

Pre-flight, pilot, bulk, cleanup, rollback. Execute manually after the
post_run_hook implementation lands in Relay.

## Pre-flight (do this once, before anything else)

1. **Capture rollback target:**
   ```bash
   crontab -l > "/home/jace/Obsidian/obsidian-brain/9 - Operations/crontab.pre-relay-migration.bak.txt"
   ```
2. **Verify Relay is up to date:** `cd ~/dev/relay && git log -1 --oneline` — should
   include the `feat(ui): post-run hook input on Editor` commit (Task 10).
3. **Verify ntfy is alive:**
   ```bash
   . ~/.config/openclaw/env && ~/.local/bin/notify-cron preflight 0 /dev/null 0
   ```
   Phone should ping `OK preflight`.
4. **Verify the binary path Relay points to:** in Relay → Settings, confirm the
   detected `claude` binary is `/home/jace/.local/bin/claude`.

## Phase 1 — pilot: `metrics-daily`

1. Open Relay → New Job.
2. Fill values from the data sheet's Job 7 (`metrics-daily`). Remember:
   - post_run_hook: `/home/jace/.local/bin/notify-cron`
   - dangerously_skip_permissions: ON
   - env: NTFY_TOPIC + GITHUB_* + THREADS_*
3. Save. Confirm `crontab -l | grep -A1 'BEGIN relay' | grep metrics-daily` shows the new block.
4. **Comment out the legacy line** in `crontab -e`:
   ```
   # 0 11 * * * /usr/bin/env -i ... metrics-daily ...
   ```
5. Click **Run now** in Relay.
6. Verify:
   - **Phone:** ntfy ping `OK metrics-daily / rc=0 / ✅`
   - **Relay UI:** new run row, exit_code=0, sane duration, log appears with claude output
   - **Crontab:** legacy line is commented, new `# BEGIN relay:` block intact
7. Wait for next 11:00 fire. Verify scheduled trigger works (second ntfy ping).

If anything fails, see **Rollback** below.

## Phase 2 — bulk migration (11 remaining)

For each job in the data sheet (excluding metrics-daily): repeat steps 1–6 of
Phase 1 with that job's values. **One job at a time.** Verify each before
proceeding to the next.

Pacing suggestion: do 2–3 per session over a few days, picking jobs whose
schedule fires soon enough to validate live (not just Run-now).

## Phase 3 — cleanup (after all 12 migrated and stable for ≥1 week)

1. **Verify all 12 ran on schedule:** `tail -n 20 ~/.claude/cron/logs/*.log` (legacy logs) and Relay UI history.
2. **Delete commented legacy lines** from `crontab -e`.
3. **Update vault docs:**
   - `~/Obsidian/obsidian-brain/9 - Operations/cron-jobs.md`: mark legacy paths as historical, document Relay as new source of truth.
4. **Update auto-memory:**
   - `~/.claude/projects/-home-jace-Obsidian/memory/project_cron_jobs.md`:
     replace the wrapper-pattern section with a Relay reference; keep the
     12-job table for reference. Update the `MEMORY.md` pointer.
5. **Optional:** rename `~/.config/openclaw/env` → `~/.config/relay/env.reference`
   (keep as offline backup of token values).
6. **Leave `~/.local/bin/notify-cron` in place** — it's the live hook target.

## Rollback

**Pilot fails (Phase 1):**
1. In Relay: open the metrics-daily job → toggle **Disabled** → Save (this calls `uninstall_job`, removing the `# BEGIN relay:` block).
2. In `crontab -e`: uncomment the legacy `0 11 * * * ...` line.
3. Verify: `crontab -l | grep metrics-daily` shows only the legacy line.

**Mid-bulk regret (Phase 2):**
- Same pattern, per-job. The legacy crontab is intact (commented), and `notify-cron` is unchanged. Restore by uncommenting the relevant legacy lines in `crontab -e` and disabling/deleting the corresponding Relay jobs.

**Catastrophic — full restore:**
```bash
crontab "/home/jace/Obsidian/obsidian-brain/9 - Operations/crontab.pre-relay-migration.bak.txt"
```
This wipes all Relay-managed blocks and restores the pre-migration state. Then in Relay: delete the migrated jobs.
```

- [ ] **Step 2: Commit**

```bash
git add docs/superpowers/specs/2026-04-26-cron-migration-runbook.md
git commit -m "docs(spec): cron migration pilot + bulk runbook"
```

---

## Task 13: End-to-end sanity check

**Files:** none (verification only)

- [ ] **Step 1: Full workspace test**

Run: `cd ~/dev/relay && cargo test --workspace`
Expected: all green.

- [ ] **Step 2: Frontend test + typecheck**

Run: `cd ~/dev/relay && pnpm typecheck && pnpm test --run`
Expected: clean.

- [ ] **Step 3: Manual end-to-end with real Relay UI**

1. `cd ~/dev/relay && pnpm tauri dev`
2. Create a throwaway test job:
   - name: `hook-smoketest`
   - cron: `* * * * *` (every minute)
   - prompt: `echo done`
   - post_run_hook: `/home/jace/.local/bin/notify-cron`
   - env: `NTFY_TOPIC=jace-cron-40a5ff9b2368d372`
3. Click **Run now**.
4. Verify:
   - phone gets `OK hook-smoketest`
   - Relay UI run row exists with exit_code=0
   - run log contains the claude output (or `done`-equivalent)
5. Delete the smoke-test job.
6. Stop the dev server.

- [ ] **Step 4: No commit needed**

This task is verification only.

---

## Self-Review Checklist (after writing the plan)

Performed by the plan author before handoff:

- [x] **Spec coverage:**
  - Architecture (post_run_hook field) → Tasks 1, 2, 3 (DB), Task 6 (relay-run module), Task 7 (wiring)
  - Components table → Tasks 1–10
  - Data flow → Task 6 implements the spawn; Task 7 calls it; Task 8 verifies argv + env inheritance
  - Error handling → Task 6 implements all four cases; Task 8 covers missing + timeout (rc-preserved)
  - Testing section → Tasks 4 (round-trip), 8 (integration: argv, env, missing, timeout)
  - Migration UX → Tasks 11 (data sheet) + 12 (runbook)
  - Subagent decomposition → A=Tasks 1–4, B=Tasks 5–8, C=Tasks 9–10, D=Task 11, E=Task 12. A blocks B and C. B/C/D/E parallelizable after A.
  - Path & env migration → Task 12 runbook covers cleanup of `~/.config/openclaw/env`, `~/.claude/cron/`, vault docs, memory.

- [x] **Placeholder scan:** No TBD/TODO. All test code is fully written. All commands have expected output.

- [x] **Type consistency:**
  - `post_run_hook: Option<String>` on `Job` and `NewJob` (consistent)
  - `post_run_hook: Option<Option<String>>` on `JobPatch` (matches `model`, `cwd` patch semantics in same file)
  - TypeScript `string | null` in interfaces; serde + tauri serialize `None` ↔ `null` (consistent with existing fields)
  - Hook arg shape: `<name> <rc> <log_path> <duration_sec>` — same in spec, hook module (Task 6), main wiring (Task 7), test fixture (Task 5), integration test (Task 8). `notify-cron` script already accepts this shape.

---

## Subagent decomposition summary

| Bundle | Tasks | Depends on |
|---|---|---|
| **A** — relay-core schema & model | 1, 2, 3, 4 | (none) |
| **B** — relay-run hook impl & tests | 5, 6, 7, 8 | A |
| **C** — frontend types & form | 9, 10 | A |
| **D** — migration data sheet | 11 | (independent) |
| **E** — runbook | 12 | (independent) |
| **F** — final e2e | 13 | A, B, C |

D and E can run from session start. A is the critical path. After A merges, B and C can run in parallel. F is the final gate.
