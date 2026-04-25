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

**Notion-using jobs (1, 2, 3, 4):** these prompts write to Notion via filesystem-resident helper scripts whose auth source is not in this env file. If a Run-now succeeds (rc=0, ntfy ping arrives) but the expected Notion page or database row never appears, the helper's auth path needs investigating — not the env list here.

---

## Job 1: daily-threads
- **name**: `daily-threads`
- **cron**: `47 9 * * *`
- **prompt body source**: `~/.claude/cron/prompts/daily-threads.md`
- **env**: `NTFY_TOPIC`
- **Note**: the prompt only drafts to Notion; it does not call the Threads API directly, so `THREADS_*` are unnecessary here. (`create-post.py` would need them, but this prompt does not invoke it.)
- **cwd**: leave blank
- **Notes**: prompt only drafts Threads posts to Notion (Notion API helpers); it does not call the Threads Graph API, so the `THREADS_*` tokens are not needed here.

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
- **Notes**: this is the pilot. Migrate first, validate, then continue. The underlying script `.inbox/scripts/fetch-metrics.py` reads `GITHUB_TOKEN` for the GitHub commits API and `THREADS_ACCESS_TOKEN` + `THREADS_USER_ID` for the Threads insights API.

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
- **env**: `NTFY_TOPIC`, `GITHUB_TOKEN`, `GITHUB_USERNAME`
- **cwd**: leave blank
- **Notes**: weekly review opens a GitHub issue via `gh issue create` when any North Star metric drifts off-track, so the `gh` CLI needs `GITHUB_TOKEN`. Monthly and quarterly reviews do not have this drift step.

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
