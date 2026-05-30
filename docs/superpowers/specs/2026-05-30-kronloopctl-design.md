# Kronloopctl CLI — design

**Date:** 2026-05-30
**Status:** Draft, pending user review
**Author:** brainstorming session (Claude + jace)

## Problem

Today, Relay (renaming to **Kronloop** — see [Naming](#naming)) has no command-line interface for managing scheduled jobs. Every job has to be created, edited, enabled, and deleted through the Tauri GUI. That works for a human at a desk, but it shuts out:

1. **AI agents** (Claude Code, scripted assistants) that can't drive a GUI
2. **Headless workflows** (CI, server-side automation, remote sessions)
3. **Programmatic batch creation** (e.g. "schedule these 12 Threads posts for next week")

Concrete immediate need: schedule two Threads posts for today at 16:20 and 21:01 without manual GUI clicks.

## Goal

Ship `kronloopctl`, a CLI binary that exposes full CRUD over the same job store the GUI uses. AI agents and humans both call it. New jobs appear in the GUI's job list (after a refresh). Audit log records who did what.

## Non-goals

- Re-implementing the GUI's job-editing UX in the terminal (no TUI / interactive prompts; CLI is flag-driven for scriptability)
- Live UI refresh from CLI writes (v1: GUI re-fetches on navigation; IPC signaling is a v2 concern)
- Remote / networked CLI — local-only, same machine as the daemon
- Renaming all internal crates from `relay-*` to `kronloop-*` (that's the [rename project](#related-work), not this one)

## Naming

The app is being renamed from **Relay** to **Kronloop** (collision with another app called Relay). For this CLI:

- **Binary name:** `kronloopctl`
- **Crate path:** `crates/kronloopctl/`
- **Crate name in Cargo.toml:** `kronloopctl`
- **Internal crate deps:** still `relay-core`, `relay-scheduler` (renamed in the larger rename project)

## Architecture

```
┌────────────────────────────────────────────────────┐
│  kronloopctl  (new binary, new crate)              │
│  ┌──────────────────────────────────────────────┐  │
│  │  clap-based arg parser                       │  │
│  │  → builds NewJob / JobPatch / CLI command    │  │
│  │  → calls relay-core::db::Repository directly │  │
│  │  → calls relay-scheduler::Driver::install    │  │
│  │  → writes audit events via SqliteAuditSink   │  │
│  └──────────────────────────────────────────────┘  │
└────────────────────────────────────────────────────┘
            │ writes               │ writes
            ▼                      ▼
     ┌──────────────┐       ┌─────────────────┐
     │  relay.db    │       │  ~/.config/     │
     │  (SQLite)    │       │  systemd/user/  │
     └──────────────┘       └─────────────────┘
            ▲                      ▲
            │ reads                │ reloads
            ▼                      ▼
┌────────────────────────────────────────────────────┐
│  Tauri GUI (existing)  ─── reads same DB, same    │
│                            systemd unit dir       │
└────────────────────────────────────────────────────┘
```

**Key invariant:** kronloopctl and the GUI share the **same SQLite database** and the **same systemd unit directory**. Both go through `relay-core::db::Repository` for DB writes and `relay-scheduler::factory::scheduler()` for systemd install.

SQLite is opened in WAL mode (existing behavior), so concurrent reads + occasional concurrent writes from CLI + GUI are safe. `systemctl --user daemon-reload` is idempotent.

## Components

### 1. New crate `crates/kronloopctl`

```toml
[package]
name = "kronloopctl"
version.workspace = true
edition.workspace = true

[[bin]]
name = "kronloopctl"
path = "src/main.rs"

[dependencies]
relay-core = { path = "../relay-core" }
relay-scheduler = { path = "../relay-scheduler" }
clap = { version = "4", features = ["derive"] }
tokio.workspace = true
anyhow.workspace = true
serde_json.workspace = true
chrono.workspace = true
uuid.workspace = true
tracing-subscriber.workspace = true
```

### 2. Command surface

```
kronloopctl job add     --name X --cron "..." --prompt-file P [flags]
kronloopctl job list    [--enabled-only] [--json]
kronloopctl job get     <id|name> [--json]
kronloopctl job update  <id|name> [--name X] [--cron X] [--prompt-file P] ...
kronloopctl job delete  <id|name> [--yes]
kronloopctl job enable  <id|name>
kronloopctl job disable <id|name>
kronloopctl job run-now <id|name>     # invokes relay-run synchronously, streams logs
```

Global flags:
- `--agent <name>` — recorded in audit log (default: `cli`)
- `--data-dir <path>` — override platform data dir (matches `RELAY_DATA_DIR` env)
- `--json` — machine-readable output on commands that support it

### 3. One-shot job support

Adds a new column to the `jobs` table:

```sql
ALTER TABLE jobs ADD COLUMN run_once INTEGER NOT NULL DEFAULT 0;
```

Schema struct gets `pub run_once: bool` on `Job` and `NewJob`. CLI flag `--once` sets it.

**Behavior:** after `relay-run` finishes a job with `run_once = true`, it invokes the post-run hook `kronloopctl job disable <self>`. The job stays in the DB (audit trail) but the systemd timer is removed. User can re-enable manually if they want to fire it again.

**Why not just delete?** Audit-log-friendly: you can still see the job and its run history in the GUI after the fact.

### 4. AuditContext::Cli

Adds a new variant to `AuditContext` in `relay-core::audit::event`:

```rust
pub enum AuditContext {
    JobRun { job_id: String, run_id: String },
    UiReveal { session_id: Uuid },
    UiEdit { session_id: Uuid },
    Import { source: String },
    Cli { agent: String },         // NEW
    Unknown,
}
```

- `kind_str` returns `"cli"`
- CI gate that forbids `AuditContext::Unknown` in prod code is unchanged
- Every CLI write (create_job, update_job, delete_job, allow_list_change, enable/disable) uses `AuditContext::Cli { agent: <value of --agent or env or default "cli"> }`
- Audit Log Settings page (GUI) renders this as `cli (agent: claude-code)` — small React change to `AuditLog.tsx`'s context-renderer switch statement

### 5. Live UI refresh (v1 known limitation)

When kronloopctl writes a job, the open GUI does not auto-refresh. The user must navigate or hit refresh. The audit-log page does auto-refresh because it polls. Documented as a v1 limitation. A future enhancement could use `notify` to watch `relay.db` mtime or send a signal via a Unix socket.

## Data flow

### `kronloopctl job add --once --name "post-1620" --cron "20 16 30 5 *" --prompt-file p.md ...`

1. Parse args → build `NewJob { name, cron, prompt_body, run_once: true, ... }`
2. Resolve `data_dir` via same `Dirs::resolve()` the GUI uses → open `relay.db` via `sqlx`
3. Wrap `SqliteRepository` in `AuditingBackend` with `AuditContext::Cli { agent }`
4. `repo.create_job(&dirs, new)` → INSERT, returns `Job` with UUID
5. If `enabled`, build scheduler via `factory::scheduler(&dirs)` → `scheduler.install(&job, &runner_path)` writes `.service` + `.timer`, runs `daemon-reload` + `enable --now`
6. Audit sink records `job_create` event with detail `{ name, cron, run_once }`
7. CLI prints `{"id":"...","name":"post-1620","enabled":true}` (with `--json`) or human-readable summary
8. Exit 0

### `kronloopctl job run-now`

1. Resolve job by id or name
2. Spawn `relay-run --job-id <id>` as a subprocess
3. Stream its stdout/stderr to the CLI's stdout/stderr (no log file plumbing — `relay-run` already writes its own log)
4. Propagate exit code

### One-shot fire flow (no CLI involvement at fire time)

1. systemd timer fires at 16:20:00
2. `relay-run` executes the job
3. Job's `post_run_hook` (auto-set to `kronloopctl job disable <id>` when `run_once=true`) runs after success
4. `kronloopctl job disable` uninstalls the timer + sets `enabled=false` in DB
5. Audit log records `job_disable` with `AuditContext::Cli { agent: "post-run-hook" }`

## Error handling

- DB write errors → exit 2 with stderr message; if `--json`, print `{"error":"..."}` to stdout
- Validation errors (bad cron, missing fields) → exit 64 (sysexits.h `EX_USAGE`)
- Scheduler install failure → DB row is **rolled back** (we wrap create_job + install: if install fails, delete the row we just wrote, then propagate the error). NOTE: this is a deliberate improvement over the GUI's `commands/jobs.rs::create_job`, which currently leaves a stranded DB row when install fails. The plan should call out lifting this fix into a shared helper used by both call sites.
- Concurrent write conflict (rare) → retry once, then fail with clear message

## Testing

- **Unit tests** in `kronloopctl/src/`:
  - Argparse → NewJob mapping
  - `--once` sets `post_run_hook` correctly
  - `--agent` plumbs into AuditContext
- **Integration tests** in `kronloopctl/tests/`:
  - tempdir for `RELAY_DATA_DIR`
  - Use `MockCommandRunner` from `relay-scheduler` to avoid real systemd
  - End-to-end: `add → list → get → disable → enable → delete` round-trip
  - Audit events recorded with correct context
- **No real systemd in CI** — same pattern existing scheduler tests use
- TDD: write the test, run it red, implement until green, then refactor

## Migration

- Schema migration `<next-available-number>_add_run_once_to_jobs.sql` adds the column with default `0`. The plan will read the current migrations directory and pick the next number.
- Existing jobs unaffected (`run_once = false`)
- `AuditContext::Cli` is a new enum variant; sqlx JSON-encoded audit rows already store the enum tag, so no audit migration needed
- CI gate update: `Cli` is permitted in prod, `Unknown` still forbidden

## Rollout

1. Land schema + AuditContext::Cli + kronloopctl crate in a single PR
2. Ship as **v0.5.0-kronloop** tag (first tag under the new name)
3. Update `dist/` build to produce `kronloopctl` binary alongside the GUI
4. Document in `README.md` under "CLI" section (don't write a full setup guide — per the project rule, setup stays GUI-only)

## Out-of-scope decisions deferred

- Renaming internal crates (`relay-core` → `kronloop-core`, etc.)
- Repo rename on GitHub (`0xcvj/relay` → `0xcvj/kronloop`)
- Full brand/docs rename
- Remote CLI (network protocol)
- Interactive TUI mode

## Related work

- [[project_relay_audit_log]] — audit log infrastructure this CLI must respect
- [[project_relay_keyring_secrets]] — secret allow-list will be settable via `kronloopctl secret` in a v2
- [[project_relay_systemd_driver]] — scheduler this CLI calls
- [[project_kronloop_rename]] — the larger rename project this work happens under

## Today's immediate use (after CLI ships)

```bash
# Reach declarative one-liner
kronloopctl job add --once \
  --name "threads-1620-2026-05-30" \
  --cron "20 16 30 5 *" \
  --agent "claude-code" \
  --prompt-file - <<'EOF'
publish to threads using ~/Obsidian/obsidian-brain/.inbox/scripts/create-post.py with body:
Saturday devs: what's the smallest thing
you're shipping today? Drop it below.
EOF

kronloopctl job add --once \
  --name "threads-2101-2026-05-30" \
  --cron "1 21 30 5 *" \
  --agent "claude-code" \
  --prompt-file - <<'EOF'
publish to threads using ~/Obsidian/obsidian-brain/.inbox/scripts/create-post.py with body:
My favorite hobby is acting like Claude
isn't doing 80% of the work.
EOF
```
