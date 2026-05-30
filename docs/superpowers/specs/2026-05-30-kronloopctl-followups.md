# Kronloopctl follow-ups (post-v0.5.0)

Surfaced by the final code review on 2026-05-30 after the kronloopctl CLI shipped. None block today's two scheduled Threads posts; ordered roughly by user impact.

## Important (do before tagging v0.5.0)

1. **Exit code differentiation.** Plan said: exit 2 for runtime errors, exit 64 for usage/validation. Implementation uses `anyhow::Result<()>` end-to-end → every error exits 1. Match on error kind in `main` and call `process::exit`.
2. **Shell-quote `dirs.data` in `set_run_once_hook`.** Wrapper script breaks if the data dir contains a space. Use `shlex::try_quote` or wrap in `"..."`. (`crates/relay-core/src/job_install.rs:60-66`.)
3. **`get_job` by ID should filter soft-deleted rows.** `crates/relay-core/src/db.rs::get_job` lacks `AND deleted_at IS NULL`. `resolve::job_by_ident` can revive deleted jobs by UUID. One-line fix + a regression test.
4. **`job run-now` should emit an audit event.** Every other write path audits. Add `emit_job_run_manual` to `relay-core::audit::job_events` and call it from `commands/job_run_now.rs`.
5. **`job enable` skips audit when job is already enabled.** Either still emit (recommended — symmetric with `disable`) or document the asymmetry.

## Minor (v0.5.1 polish)

6. **Two `resolve_runner_path` impls diverge silently.** `crates/kronloopctl/src/runtime.rs` and `src-tauri/src/state.rs`. Extract to shared helper.
7. **`AuditEventRow.tsx` parses `detail` JSON inline.** Fragile coupling. Consider adding a `cli_agent` column on `audit_log` or extracting in the Tauri query layer.
8. **No `tests/job_add_once.rs` integration test.** Add one that verifies `--once` writes `<data>/hooks/disable-<id>.sh`.
9. **No `enable` integration test.** Only `disable` is covered in `tests/job_toggle.rs`. Add an enable-from-disabled test.
10. **README has no CLI section.** Spec §Rollout step 4 was deferred — write a brief subcommand reference.

## Out of scope (separate projects)

- Full Relay → Kronloop rename (internal crates were `relay-core`, `relay-scheduler`, `relay-run`; renamed to `kronloop-*` along with the GitHub repo and brand assets in the same v0.5.0 PR) — see `project_kronloop_rename` memory
- Live GUI refresh on CLI writes (currently the GUI requires a manual reload to see new CLI-created jobs)
- Remote / networked CLI (today's CLI is local-only)

## What shipped

Commit range `e3d0f7e..30f6dd9` (15 commits):
- New crate `crates/kronloopctl` with binary `kronloopctl`
- 8 subcommands: `job add / list / get / update / delete / enable / disable / run-now`
- `--once` flag + new `run_once` column (migration 0007) + auto-generated wrapper script for self-disable
- `AuditContext::Cli { agent }` variant + audit emit helpers `job_create / job_update / job_enable / job_disable / job_delete` with `cli_agent` merged into detail JSON
- React `AuditEventRow.tsx` renders the new context
- Bug-fix lift: `create_job_with_schedule` helper in relay-core rolls back the DB row if scheduler install fails
- 78 workspace tests passing
- Two real one-shot jobs scheduled for 2026-05-30 16:20 and 21:01 CEST using the CLI

## Verdict at time of merge

"Ship with follow-ups." — final code review subagent
