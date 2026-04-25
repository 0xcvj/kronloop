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
