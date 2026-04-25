---
title: Cron-to-Relay migration & post-run hook
date: 2026-04-25
status: approved
---

# Cron-to-Relay migration & post-run hook

## Context

Twelve scheduled `claude -p` jobs run today via system cron from a hand-rolled wrapper. Each cron line sources `~/.config/openclaw/env`, runs the claude binary against a per-slug prompt, appends START/END banners to a per-slug log, and tails with `notify-cron <slug> <rc> <log> <duration>` which pushes a success/failure ntfy.sh notification to the user's phone.

The user wants to migrate all 12 jobs to **Relay** (`~/dev/relay`), the desktop scheduler app they built. Relay is the future home for scheduled Claude jobs; the existing crontab is the legacy stable set.

## Goal

Migrate all 12 scheduled jobs from hand-managed crontab into Relay, without losing the ntfy.sh phone notifications and without a regression in run visibility (logs, exit codes, duration).

Migration is performed manually through the Relay GUI — the user wants to dogfood the app. Our job is to make Relay capable enough to host the workload, then provide a data sheet so the GUI clicks are mechanical.

## Non-goals

- Bulk auto-import (one-shot importer, TOML manifest) — explicitly rejected; manual GUI entry is desired.
- Notification channels other than ntfy.sh — out of scope. Hook is generic; user can swap channels later by editing `notify-cron`.
- Telegram/Discord/email — not happening.
- Retiring the `notify-cron` script — stays in place as the hook target.
- Migrating the OpenClaw daemon — already disabled.

## Design

### 1. Architecture

Single user-facing addition to Relay: an optional **`post_run_hook`** field on `Job`. After every run, `relay-run` invokes the hook with positional args `<job_name> <rc> <log_path> <duration_seconds>`. Hook output is appended to the run log. Hook failures never affect `runs.exit_code` — that field strictly reflects the claude process's rc.

For all 12 cron jobs we set `post_run_hook = /home/jace/.local/bin/notify-cron`. `notify-cron` already accepts that exact arg shape; zero changes to the hook script. `NTFY_TOPIC` is supplied via the per-job env map in `relay.db` and inherited by the hook spawn.

### 2. Components

| Layer | Change |
|---|---|
| `relay-core/schema` | New SQLite migration: add column `post_run_hook TEXT NULL` to `jobs` table |
| `relay-core/job.rs` | Add `post_run_hook: Option<String>` to `Job`, `NewJob`, `JobPatch` |
| `relay-run/src/hook.rs` (new) | Encapsulates hook spawn + 30s timeout + output capture into existing run log |
| `relay-run/src/main.rs` | After `spawn_and_stream`, if `job.post_run_hook` is `Some(path)`, call `hook::run(&path, &job.name, rc, &log_path, duration_sec)` |
| `src-tauri/commands/jobs.rs` | Verify field passes through `create_job` / `update_job` (likely zero work — serde-driven) |
| `src/` (frontend) | Add "Post-run hook" optional text input to the Job editor form, below the env editor |
| `tests/fixtures/fake-hook.sh` | Test fixture: echoes its 4 args, optionally exits non-zero or sleeps based on env |
| `docs/superpowers/specs/2026-04-25-cron-migration-data-sheet.md` | Migration data sheet — one section per job with name, cron, env, cwd, hook path, prompt body source path |
| `docs/superpowers/specs/2026-04-25-cron-migration-runbook.md` | Pilot + bulk migration runbook |

### 3. Data flow

```
cron tick → relay-run <name>
  → repo.get_job_by_name → start_run row
  → spawn_and_stream(claude -p "$(prompt)") → outcome{rc, duration_ms, log_path}
  → finish_run(rc, duration_ms)
  → if job.post_run_hook is Some(path):
       hook::run(path, name, rc, log_path, duration_sec)
         spawn(path, args=[name, rc, log_path, duration_sec],
               env=inherited (includes NTFY_TOPIC from job.env),
               timeout=30s)
         append hook stdout/stderr to log_path
  → notify-cron reads $NTFY_TOPIC from inherited env
  → POST https://ntfy.sh/$NTFY_TOPIC
  → user's phone pings
```

### 4. Error handling

| Condition | Behavior |
|---|---|
| `post_run_hook` is `None` | No-op; existing behavior unchanged |
| Hook binary not found | Append `hook not found: <path>` to run log; run rc unchanged |
| Hook exits non-zero | Append `hook exited rc=N` to run log; run rc unchanged |
| Hook hangs >30s | SIGTERM; SIGKILL after 10s grace; append `hook timed out` to run log; run rc unchanged |
| Hook spawn fails (permissions, etc.) | Append error to run log; run rc unchanged |

The non-negotiable invariant: **hook problems never make a successful job look failed**. A flaky ntfy.sh must not poison `runs.exit_code`.

### 5. Testing

Unit tests in `relay-run`:

- `hook_called_with_correct_argv` — fake-hook records argv to a sentinel file; assert `[name, "0", log_path, "12"]`
- `hook_absent_field_none_does_not_error` — `post_run_hook = None`; run completes; no hook artifact
- `hook_missing_binary_does_not_fail_run` — point hook at `/nonexistent`; run rc preserved; log contains `hook not found`
- `hook_timeout_does_not_fail_run` — fake-hook sleeps 60s; hook killed at 30s; run rc preserved; log contains `hook timed out`
- `hook_nonzero_exit_does_not_fail_run` — fake-hook exits 5; run rc still reflects claude's rc
- `hook_inherits_job_env` — fake-hook echoes `$NTFY_TOPIC`; assert sentinel file contains the value set in `job.env`

End-to-end:

- `fake-claude.sh` + `fake-hook.sh` in tmpdir; create job with both, trigger via `relay-run`, assert run row + log contents

### 6. Migration UX

**Phase 0 — build:** PR with the design above; merge; fresh `pnpm tauri dev` run includes the new field. No release artifact required for personal use.

**Phase 1 — pilot (`metrics-daily`, daily 11:00, lowest stakes):**

1. Open Relay → New Job
2. Fill from data sheet:
   - name: `metrics-daily`
   - cron: `0 11 * * *`
   - prompt: paste body from `~/.claude/cron/prompts/metrics-daily.md`
   - env: `NTFY_TOPIC=jace-cron-40a5ff9b2368d372`, `GITHUB_TOKEN=…`, `GITHUB_USERNAME=…`, `THREADS_ACCESS_TOKEN=…`, `THREADS_USER_ID=…`
   - cwd: vault root if needed
   - dangerously_skip_permissions: true
   - post_run_hook: `/home/jace/.local/bin/notify-cron`
3. Save → Install (writes the `# BEGIN relay: …` block to crontab)
4. Comment out the legacy `0 11 * * *` line in `crontab -e`
5. Click "Run now" in Relay → verify:
   - phone pings with `OK metrics-daily / rc=0 in Ns / ✅`
   - log appears in Relay UI with claude output
   - run row shows `rc=0`, sane `duration_ms`
6. Wait for next 11:00 fire → re-verify scheduled trigger works

If pilot succeeds, proceed to Phase 2. If it fails, debug; do not migrate further until green.

**Phase 2 — bulk migration (remaining 11):** at user's pace, GUI entry per job using the data sheet. After each: comment legacy line, click Run now, verify phone ping. No batching — one at a time.

**Phase 3 — cleanup:**

- After all 12 fire cleanly for ≥1 week: delete the commented legacy lines from crontab.
- Leave `~/.local/bin/notify-cron` in place — it's the active hook target.
- Update `~/Obsidian/obsidian-brain/9 - Operations/cron-jobs.md` and `project_cron_jobs.md` memory: mark legacy paths historical, document Relay as the new source of truth.
- Optional: rename `~/.config/openclaw/env` → `~/.config/relay/env.reference` (keep as backup of token values; nothing reads it once migration is complete).

### 7. Subagent decomposition

Implementation is split into chunks for subagent-driven execution.

```
A: relay-core schema + Job model field
   ↓
   ├─→ B: relay-run hook module + main.rs integration + tests
   ├─→ C: src-tauri command verification + frontend form input
D: migration data sheet (independent — extract from current state)
E: pilot runbook (independent — distillation of Phase 1 above)
```

A blocks B and C. D and E can run from session start. After A/B/C are in main, user executes the manual Phase 1/2/3 steps using D and E.

### 8. Path & env migration

| Thing | Current | After migration |
|---|---|---|
| Prompts | `~/.claude/cron/prompts/<slug>.md` | `~/.local/share/Relay/prompts/<job_id>.md` (Relay-managed; UI pastes from current files) |
| Per-run logs | `~/.claude/cron/logs/<slug>.log` (append, per slug) | `~/.local/share/Relay/logs/<run_id>.log` (per run) + Relay UI |
| Job env source | `. ~/.config/openclaw/env` sourced in cron wrapper | Per-job `env` map in `relay.db` (entered via UI) |
| Notify helper | `~/.local/bin/notify-cron` | **Unchanged** — invoked by Relay's `post_run_hook` |
| Crontab management | Hand-edited 12 lines | `# BEGIN relay: <uuid>` blocks managed by Relay |

**`~/.config/openclaw/env` fate:** kept during migration so the not-yet-migrated legacy lines keep working. After Phase 3 cleanup, recommendation is **keep** the file (renamed to `~/.config/relay/env.reference`) as a single offline backup of token values. Zero cost, useful if Relay's DB is rebuilt and tokens need re-entering.

## Open questions

None — all clarifying questions resolved during design.

## Rollback

If the migration goes sideways at any phase:

- Phase 1 pilot fails: re-enable the commented legacy line in `crontab -e`; uninstall the Relay job. State restored.
- Phase 2 partial: same — uncomment all legacy lines that have been commented; uninstall corresponding Relay jobs. The legacy `notify-cron` tail still works because the wrapper line is intact.
- Phase 3 cleanup regret: `notify-cron` is unchanged, env file is unchanged. Only the wrapper crontab lines were deleted. Restore from `crontab -l > /tmp/pre-migration.bak.txt` taken before Phase 1 (add this to the runbook as a prerequisite).

**Required prereq before Phase 1:** capture current crontab to a non-`/tmp` location:

```bash
crontab -l > "/home/jace/Obsidian/obsidian-brain/9 - Operations/crontab.pre-relay-migration.bak.txt"
```

Persists the rollback target across reboots (unlike `/tmp/crontab.bak.20260425-190457`).
