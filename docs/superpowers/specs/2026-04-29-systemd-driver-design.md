# systemd Linux scheduler driver — design

**Date:** 2026-04-29
**Author:** Jace + Claude
**Status:** Approved (brainstorm); pending implementation plan
**Target milestone:** Relay v0.2

## Goal

Replace `CronDriver` with `SystemdDriver` on Linux so Relay schedules jobs via per-job `~/.config/systemd/user/relay-<name>.{service,timer}` units instead of user crontab entries.

## Motivation

Cron silently skips runs while the machine is off. systemd `.timer` units with `Persistent=true` fire exactly one catch-up run after boot, then resume normal cadence — which matches what a user expects ("the PC was off; now it's on; the job that should have run earlier today should run once") and never double-fires.

This is the entire reason for the swap. Modernization is a side benefit; correct catch-up semantics is the requirement.

## Non-goals

- **No in-app migration logic for legacy crontab entries.** Relay v0.2+ is the single source of truth for Relay-managed jobs: every job in the GUI maps 1:1 to a `relay-<slug>-<id>.{service,timer}` pair, and no code path writes to crontab. The pre-existing `# BEGIN RELAY` … `# END RELAY` block left over from v0.1.x's `CronDriver` is an inert artifact, not a competing scheduler — but it must be removed once before upgrading to v0.2 to avoid double-firing during the migration window. Because the only person currently running v0.1.x with that block is the maintainer, this is handled as a one-time developer-side `crontab -e` cleanup, not an in-app feature. End users who install v0.2 fresh have no legacy block and no migration step. If the v0.1.x install base ever grows beyond the maintainer, this non-goal flips to a goal and an in-app prompt (read crontab, detect the marker block, offer one-click removal) becomes required by the no-terminal-commands rule.
- **No frontend changes.** `Editor.tsx` continues to take a 5-field cron string and a post-run-hook string. No new fields, no new validation UI components beyond the existing save-error toast.
- **No schema change.** The `jobs.cron` column keeps cron syntax; translation to `OnCalendar` happens at unit-write time.
- **No linger handling.** Default systemd behavior (timers run while user has a session) is sufficient for the intended desktop use case. Catch-up-on-boot via `Persistent=true` covers "PC was off". A future "headless / always-on" deployment may need `loginctl enable-linger`, but per the project rule that Relay never asks users to run terminal commands, that future feature must ship as an in-app prompt, not a README line. Out of scope here.
- **macOS and Windows are unaffected.** `LaunchdDriver` and `TaskSchedulerDriver` are untouched.
- **`post_run_hook` is unchanged.** It is invoked by `relay-run` itself after `finish_run`, not by systemd. The systemd driver only schedules `relay-run`.

## Architecture

```
Editor.tsx ── save_job ──▶ relay-core (SQLite write) ──▶ SchedulerDriver::apply(&job)
                                                              │
                                                cfg(target_os = "linux")
                                                              ▼
                                                       SystemdDriver
                                                              │
                                ┌─────────────────────────────┼─────────────────────────────┐
                                ▼                             ▼                             ▼
                  cron_to_oncalendar(&str)       fs writes to ~/.config/systemd/user/   CommandRunner
                  (pure fn, table-tested)        relay-<slug>-<id>.{service,timer}           systemctl --user …
```

Per-OS driver dispatch in `crates/relay-scheduler/src/factory.rs`:

```rust
#[cfg(target_os = "linux")]
pub fn build_driver(runner: impl CommandRunner + 'static) -> Result<Box<dyn SchedulerDriver>> {
    Ok(Box::new(SystemdDriver::new(runner, default_unit_dir()?)))
}
```

`CronDriver` remains in the tree (it is referenced by tests and could be useful for a non-systemd Linux env later), but is no longer wired to the Linux factory branch. No runtime fallback, no env-var toggle — one path in production.

## Components

### `SystemdDriver`

Lives at `crates/relay-scheduler/src/systemd_driver.rs`. Implements `SchedulerDriver`. Holds:

- `runner: R: CommandRunner` — same trait used by `CronDriver`, for shelling `systemctl` in tests.
- `unit_dir: PathBuf` — defaults to `$XDG_CONFIG_HOME/systemd/user` (`~/.config/systemd/user`), overridable in tests.

### `cron_to_oncalendar`

Pure function in a sibling module (`schedule_translate.rs`). Takes a 5-field cron expression and returns a `Result<String, TranslateError>` containing a `OnCalendar=` value.

Translation rules (covering all 11 currently-active jobs):

| cron expression           | OnCalendar                  |
|---------------------------|-----------------------------|
| `M H * * *`               | `*-*-* HH:MM:00`            |
| `M H * * 1-5`             | `Mon..Fri *-*-* HH:MM:00`   |
| `M H * * 0`               | `Sun *-*-* HH:MM:00`        |
| `*/N * * * *`             | `*-*-* *:0/N:00`            |
| `M H D * *`               | `*-*-DD HH:MM:00`           |
| `M H * MO *`              | `*-MO-* HH:MM:00`           |

Unsupported features (named ranges like `JAN-MAR`, the `?` token, `L`/`W`/`#` extended cron) return `TranslateError::Unsupported(field, value)`. The error surfaces through the existing job-save error toast — the unit file is never written when translation fails.

### Unit file rendering

Two helpers, each returning a `String`:

- `render_service(job: &Job, exec_path: &Path) -> String`
- `render_timer(job: &Job, oncalendar: &str) -> String`

Templates:

`relay-<slug>-<id>.service`:
```ini
[Unit]
Description=Relay job: <name>
After=network-online.target

[Service]
Type=oneshot
Environment=RELAY_RUN_TRIGGER=scheduled
ExecStart=<absolute path to relay-run> <job.name>
PassEnvironment=PATH HOME ANTHROPIC_API_KEY NTFY_TOPIC NOTION_TOKEN
```

`relay-<slug>-<id>.timer`:
```ini
# X-Relay-Id: <id>
# X-Relay-Name: <name>
# X-Relay-Cron: <original cron expression>
[Unit]
Description=Relay timer: <name>

[Timer]
OnCalendar=<translated>
Persistent=true
AccuracySec=1min
Unit=relay-<slug>-<id>.service

[Install]
WantedBy=timers.target
```

Unit name format: `relay-<slug>-<id>` where `<slug>` is `job.name` lowercased, with any character outside `[a-z0-9-]` replaced by `-` and runs of `-` collapsed and trimmed. The `-<id>` suffix is always present (not just on collision) so a single job's unit name is stable regardless of what other jobs are named, and renames of one job never affect another.

`exec_path` resolution: at driver construction, locate `relay-run` once via `which::which("relay-run")` and cache. Falls back to `/usr/bin/relay-run` (the .deb install path) if `which` fails. Stored absolute so the unit file survives `$PATH` changes.

### Lifecycle operations

These map onto the existing `SchedulerDriver` trait (`install` / `uninstall` / `list`), so `relay-core` does not change. All file writes are atomic: write to `relay-<slug>-<id>.{service,timer}.tmp` then `rename`.

**`install(&job, runner_path)`**
1. `oncalendar = cron_to_oncalendar(&job.cron)?`
2. Render and atomically write both unit files to `unit_dir`.
3. `runner.run("systemctl", &["--user", "daemon-reload"], None)?`
4. `runner.run("systemctl", &["--user", "enable", "--now", &timer_unit_name], None)?`

**`uninstall(&job_uuid)`**
1. `runner.run("systemctl", &["--user", "disable", "--now", &timer_unit_name], None)` — log-but-ignore failure (the unit may already be absent).
2. Remove both unit files (`fs::remove_file`, ignore `NotFound`).
3. `runner.run("systemctl", &["--user", "daemon-reload"], None)?`

**`list() -> Vec<InstalledEntry>`**
1. Read `unit_dir` for files matching `relay-*.timer`.
2. For each, parse three Relay-managed comment lines out of the timer file: `# X-Relay-Id: <uuid>`, `# X-Relay-Name: <name>`, `# X-Relay-Cron: <expr>`. These are written by the rendering helper specifically so `list()` doesn't have to round-trip the OnCalendar translation. This mirrors how `CronDriver::list` keys off its `# Relay job:` marker comments.

`daemon-reload` is called after every mutation. It is cheap (~50ms) and matches the rewrite-and-reload posture of the existing cron driver. No batching.

## Data flow — adding a new job, end to end

1. User enters `metrics-daily`, `30 6 * * *`, hook `notify-on-fail`, hits Save in `Editor.tsx`.
2. Tauri command `save_job` writes the row to SQLite, gets `id = 7`.
3. `relay-core` invokes `driver.apply(&job)`.
4. `SystemdDriver::apply` translates `30 6 * * *` → `*-*-* 06:30:00`, writes `relay-metrics-daily-7.service` and `relay-metrics-daily-7.timer`, runs `daemon-reload` and `enable --now`.
5. systemd starts the timer. With `Persistent=true`, systemd consults the user-scope stamp file (`~/.local/share/systemd/timers/stamp-relay-metrics-daily-7.timer`) recording the last successful trigger; if at least one scheduled fire was missed since then, the timer fires once now (one catch-up, not one per missed slot), then resumes the normal cadence.
6. When the timer elapses, systemd starts `relay-metrics-daily-7.service`, which runs `relay-run --job 7`. `relay-run` records the run in SQLite and (on completion) invokes `post_run_hook` exactly as it does today under cron.

## Error handling

| Failure                                       | Behavior                                                                                       |
|-----------------------------------------------|------------------------------------------------------------------------------------------------|
| `cron_to_oncalendar` returns Unsupported      | Driver returns error before writing files. UI surfaces "schedule cannot be translated: <why>". |
| File write fails (perms / disk)               | Driver returns error. Any partially-written `.tmp` is removed in a `Drop` guard.               |
| `daemon-reload` fails                         | Driver returns error. Files remain on disk; user can inspect with `systemctl --user status`.   |
| `enable --now` fails after files written      | Driver returns error containing systemctl stderr. Files remain so the failure is debuggable.   |
| `disable --now` fails during `remove`         | Logged, not fatal. Files are still removed; user can `systemctl --user reset-failed` later.    |

The "leave files on disk if systemctl fails" choice is deliberate: silent rollback hides the cause. Surfacing the systemctl stderr in the GUI gives the user (or us) a copy-pasteable starting point.

## Testing strategy

`CommandRunner` already exists and is used by `CronDriver`. Reuse its mock to assert:

- `apply` writes the expected file content (golden file or string-equality test).
- `apply` calls `systemctl` with the exact argv expected.
- `remove` deletes both files and calls `disable --now` then `daemon-reload`.
- `list` parses a captured `systemctl list-timers --output=json` snapshot.

Pure functions get table tests:

- `cron_to_oncalendar` — table of (cron, expected OnCalendar) covering all 11 production schedules and the unsupported-feature error cases.
- `slug_for` — collisions, empty input, unicode, length cap.

No new integration tests against a real `systemctl`. The CommandRunner boundary is the test seam.

## Observability

- Run-level logs (stdout/stderr of `relay-run`) continue to live in SQLite via `relay-run` itself. Unchanged.
- systemd-level diagnostics ("did the timer fire?", "why did the service fail to start?") are available via `journalctl --user -u relay-<slug>-<id>` and `systemctl --user status relay-<slug>-<id>.timer`. These are power-user diagnostic commands, not setup commands — fine to mention in the README under a "troubleshooting" heading.
- `list_timers()` in the driver feeds the GUI a structured view so the user does not need to run `systemctl --user list-timers` themselves.

## Out of scope / future work

- Linger detection and in-app prompt (deferred; only relevant for headless deployments).
- Reconciliation pass on Relay startup that GCs orphan `relay-*` unit files in `unit_dir` not matched by any DB row. Useful for recovering from a crashed `apply`. Defer to v0.2.x.
- Replacing `CronDriver` from the tree entirely. Keep it for now — it documents the prior contract and may be useful as a fallback driver for a Linux environment without systemd (containers, WSL1) if such a use case appears.

## Acceptance criteria

- Saving a new job on Linux writes both unit files into `~/.config/systemd/user/`, runs `daemon-reload`, and enables the timer.
- `systemctl --user list-timers` shows `relay-<slug>-<id>.timer` with the correct `OnCalendar` and a `NEXT` time matching the schedule.
- Rebooting the machine while a daily job's scheduled time has passed causes the job to fire exactly once after the user logs back in (verified manually with a test job set to 5 minutes before reboot).
- Deleting a job from the GUI removes both unit files and the timer no longer appears in `list-timers`.
- All 11 active production schedules translate cleanly via `cron_to_oncalendar` (table test green).
- `cargo test -p relay-scheduler` passes with no real `systemctl` calls.
