---
title: Bulk cron-to-Kronloop migration cheat-sheet (v0.2-aware)
date: 2026-05-02
status: ready
supersedes: portions of 2026-04-26-cron-migration-runbook.md and 2026-04-26-cron-migration-data-sheet.md
---

# Bulk migration cheat-sheet (post-v0.2.0)

The original runbook + data sheet predate the SystemdDriver. They tell you to
verify a `# BEGIN relay:` block in `crontab -l`. **That's wrong now** — the
SystemdDriver writes `~/.config/systemd/user/relay-<slug>-<id>.{service,timer}`
and never touches crontab.

This file is the v0.2-aware companion: per-job paste-ready prompt bodies,
updated verification checklist, and a recommended migration order.

## Pre-flight (do once)

```bash
# Rollback target
crontab -l > "/home/jace/Obsidian/obsidian-brain/9 - Operations/crontab.pre-relay-migration.bak.txt"

# Confirm Kronloop version + reconcile is live
relay --version  # should print 0.2.0 once .deb is rebuilt from current main
```

Open Kronloop → Settings → confirm Claude binary detected at `/home/jace/.local/bin/claude`.

## Common values for every job

- **dangerously_skip_permissions**: ON
- **post_run_hook**: `/home/jace/.local/bin/notify-cron`
- **enabled**: ON
- **timeout_sec**: leave default (600)
- **env**: at minimum `NTFY_TOPIC=jace-cron-40a5ff9b2368d372` (copy other vars from `~/.config/openclaw/env` per job)

## Per-job procedure (replaces runbook §Phase 1 step 6 onward)

1. Kronloop → New Job. Fill name + cron + env from the job's section below. Paste the prompt body verbatim.
2. Save.
3. **Verify install** (replaces the old crontab grep):
   ```bash
   systemctl --user list-timers | grep <name>
   ls ~/.config/systemd/user/ | grep <name>
   ```
   Expect one `.timer` + one `.service` file, and a row in `list-timers` with the next-fire time matching the cron.
4. Click **Run now** in Kronloop.
5. Verify: phone ntfy `OK <name> / rc=0 / ✅`, Kronloop UI shows the run with rc=0, log content looks correct.
6. Comment out the legacy line for this job in `crontab -e`.
7. Wait for next scheduled fire to validate the timer end-to-end (or fast-forward by editing cron to ~2 min ahead, save, then restore).
8. Move to next job.

## Recommended order

Group A first (low blast radius, easy to validate):
1. **inbox-nightly** — runs daily, easy to fast-validate via Run-now
2. **weekly-os-monday-reminder** — pure reminder, no side effects
3. **weekly-os-friday-reminder** — same

Group B (validate Notion-touching jobs are still working post-migration):

4. **daily-threads** — Notion + drafts; check that a Notion page actually appears
5. **carousel-content** — Notion + drafts
6. **outreach-leads** — Notion + drafts
7. **weekly-seo** — Notion + drafts

Group C (lower frequency, harder to validate live):

8. **inbox-weekly**
9. **brain-review-weekly**
10. **brain-review-monthly**
11. **brain-review-quarterly**

Tip: don't migrate all of Group B in one session — Notion auth path failures look identical to Kronloop regressions. Migrate one, wait for the next real fire, confirm Notion side-effect, then move on.

---

## Job paste-ready bodies

Each section below is exactly what to type/paste in Kronloop's New Job form.

### Job 1 — `inbox-nightly`
- **cron**: `0 22 * * *`
- **env**: `NTFY_TOPIC`
- **prompt**:

```
[EXECUTE NOW] Run `.inbox/scripts/process-inbox.sh` from the Obsidian vault root `/home/jace/Obsidian/obsidian-brain`. This is the nightly second-brain sweep so the inbox does not grow unbounded. Ensure cron-safe execution and append output to `.inbox/scripts/cron.log` if needed. Then reply with a short success/failure summary.
```

### Job 2 — `weekly-os-monday-reminder`
- **cron**: `0 9 * * 1`
- **env**: `NTFY_TOPIC`
- **prompt**:

```
Reminder: it's Monday, time for your Weekly OS direction check-in with Marley. Open /home/jace/.openclaw/workspace/WEEKLY-OS.md, paste the Monday Check-In template, and set this week's focus for inkLedger before content or random side quests steal your brain.
```

### Job 3 — `weekly-os-friday-reminder`
- **cron**: `0 16 * * 5`
- **env**: `NTFY_TOPIC`
- **prompt**:

```
Reminder: it's Friday, time for your Weekly OS review with Marley. Open /home/jace/.openclaw/workspace/WEEKLY-OS.md, paste the Friday Review template, score the week honestly, and decide next week's focus based on what actually happened.
```

### Job 4 — `daily-threads`
- **cron**: `15 11 * * *` *(bumped from `47 9 * * *` on 2026-05-02 so it reads the leaderboard `metrics-daily` refreshes at 11:00)*
- **env**: `NTFY_TOPIC` (note: prompt drafts to Notion; does not call Threads API directly)
- **prompt body source**: `~/.claude/cron/prompts/daily-threads.md` — too long to inline here (15 KB). Paste from a text editor (`xdg-open <path>` then Ctrl+A, Ctrl+C).

### Job 5 — `carousel-content`
- **cron**: `13 10 * * 2,5`
- **env**: `NTFY_TOPIC`
- **prompt body source**: `~/.claude/cron/prompts/carousel-content.md` (8.6 KB) — `xclip -sel c < <path>`

### Job 6 — `outreach-leads`
- **cron**: `13 10 * * 1,3,4`
- **env**: `NTFY_TOPIC`
- **prompt body source**: `~/.claude/cron/prompts/outreach-leads.md` (5.7 KB) — `xclip -sel c < <path>`

### Job 7 — `weekly-seo`
- **cron**: `22 12 * * 0`
- **env**: `NTFY_TOPIC`
- **prompt body source**: `~/.claude/cron/prompts/weekly-seo.md` (4.6 KB) — `xclip -sel c < <path>`

### Job 8 — `inbox-weekly`
- **cron**: `0 9 * * 0`
- **env**: `NTFY_TOPIC`
- **prompt**:

```
[EXECUTE NOW] Run `.inbox/scripts/process-inbox.sh` from the Obsidian vault root `/home/jace/Obsidian/obsidian-brain`. This is the weekly second-brain pass for METRICS_LOG row generation and action-log updates. Ensure cron-safe execution and append output to `.inbox/scripts/cron.log` if needed. Then reply with a short success/failure summary.
```

### Job 9 — `brain-review-weekly`
- **cron**: `5 10 * * 1`
- **env**: `NTFY_TOPIC`, `GITHUB_TOKEN`, `GITHUB_USERNAME`
- **prompt**:

```
[EXECUTE NOW] Run the review workflow at `/home/jace/Obsidian/obsidian-brain/9 - Operations/workflows/review.md` with mode=weekly. Vault root: `/home/jace/Obsidian/obsidian-brain`. Window: last 7 days. Includes North Star drift check (open GitHub issue if any metric is off-track) and identity-shift scan (append flag to REFLECTIONS_LOG.md if any signal phrase is found in the last 7 days). Output: `8 - North Star/reviews/weekly/YYYY-MM-DD.md`. Commit when done. Reply with a short success/failure summary including the output path and any side effects (GH issue URL, REFLECTIONS_LOG flag).
```

### Job 10 — `brain-review-monthly`
- **cron**: `20 10 1 * *`
- **env**: `NTFY_TOPIC`
- **prompt**:

```
[EXECUTE NOW] Run the review workflow at `/home/jace/Obsidian/obsidian-brain/9 - Operations/workflows/review.md` with mode=monthly. Vault root: `/home/jace/Obsidian/obsidian-brain`. Window: last 30 days. Includes "Trend vs prior month" section if a prior monthly review exists. Output: `8 - North Star/reviews/monthly/YYYY-MM-DD.md`. Commit when done. Reply with a short success/failure summary including the output path.
```

### Job 11 — `brain-review-quarterly`
- **cron**: `35 10 1 1,4,7,10 *`
- **env**: `NTFY_TOPIC`
- **prompt**:

```
[EXECUTE NOW] Run the review workflow at `/home/jace/Obsidian/obsidian-brain/9 - Operations/workflows/review.md` with mode=quarterly. Vault root: `/home/jace/Obsidian/obsidian-brain`. Window: last 90 days. Includes "Target re-evaluation" section that suggests (never edits) whether 90-day or 12-month targets in NORTH STAR.md look stale. Output: `8 - North Star/reviews/quarterly/YYYY-MM-DD.md`. Commit when done. Reply with a short success/failure summary including the output path.
```

---

## Threads leaderboard automation — RESOLVED 2026-05-02

`fetch-metrics.py` now invokes `fetch-post-insights.py` as its final step
(see `refresh_threads_leaderboard()` near the bottom of the script). The
`metrics-daily` Kronloop job at 11:00 produces both the snapshot and a fresh
`THREADS-LEADERBOARD.md`; `daily-threads` was bumped to 11:15 so its
STEP 0 read picks up the fresh data. No separate scheduler needed.

The three options below are kept for context.

### Option A — Kronloop job (consistent with the other 12)
- **cron**: `30 9 * * *` (15 min before daily-threads)
- **env**: `NTFY_TOPIC`, `THREADS_ACCESS_TOKEN`, `THREADS_USER_ID`
- **prompt**:
  ```
  [EXECUTE NOW] Run `python3 /home/jace/Obsidian/obsidian-brain/.inbox/scripts/fetch-post-insights.py` and reply with one line: "wrote THREADS-LEADERBOARD.md" or the error.
  ```
- **Tradeoff**: spins up Claude (~5–10 s + tokens) to wrap a 2-second python call. Wasteful but keeps everything inside Kronloop.

### Option B — Standalone systemd timer (cleanest, no Claude tax) ★ recommended fallback
- Plain user systemd timer firing the python directly. Zero Claude overhead.
- Files (drop in `~/.config/systemd/user/`):
  ```ini
  # threads-leaderboard.service
  [Unit]
  Description=Refresh Threads leaderboard
  [Service]
  Type=oneshot
  EnvironmentFile=%h/.config/openclaw/env
  ExecStart=/usr/bin/python3 %h/Obsidian/obsidian-brain/.inbox/scripts/fetch-post-insights.py
  ```
  ```ini
  # threads-leaderboard.timer
  [Unit]
  Description=Run threads-leaderboard daily at 09:30
  [Timer]
  OnCalendar=*-*-* 09:30:00
  Persistent=true
  Unit=threads-leaderboard.service
  [Install]
  WantedBy=timers.target
  ```
- Then: `systemctl --user enable --now threads-leaderboard.timer`
- **Tradeoff**: ops surface split (some jobs in Kronloop, this one not). But it's the right primitive for a 2-second python script.

### Option C — Inline into daily-threads ★ recommended primary
- Add a new STEP -1 to `~/.claude/cron/prompts/daily-threads.md`:
  ```
  STEP -1 — REFRESH LEADERBOARD
  Before STEP 0, run: python3 /home/jace/Obsidian/obsidian-brain/.inbox/scripts/fetch-post-insights.py
  This regenerates THREADS-LEADERBOARD.md so STEP 0's read is fresh.
  ```
- **Tradeoff**: couples the two concerns — if the python step fails, the post pipeline halts. But: Claude already has shell access in this job, the leaderboard's only real consumer is daily-threads, and it adds zero infrastructure.

**My pick: C primary, B as fallback if you ever run the leaderboard for a non-Threads-pipeline reason.** A is the worst of both worlds.
