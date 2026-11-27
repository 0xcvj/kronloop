# Kronbot "Ask me first" — design

**Status:** APPROVED by Jace 2026-11-28 ("go"). Plan: [`../plans/2026-11-28-kronbot-ask-first.md`](../plans/2026-11-28-kronbot-ask-first.md), waiting for his review.
**Asked for:** Jace, 2026-11-27, after the PYA audit's VULN-005 ("separate OS user"): "I'm not asking to restrict the bots. It should be a normal AI agent with access to everything. It just needs approval for ultra risky things." He picked the approach "checker in the hook, ask and wait" and approved the screens in `design/approvals/` (git-ignored; `build.py` rebuilds them).
**Replaces:** the separate-OS-user plan as the answer to VULN-005 on the laptop. VULN-005 is marked "not wanted" for now; the grndlab plan (memory spec §12.2, Appendix H) stays as written for a later headless box.
**Changes:** chat spec `2026-11-27-kronbot-chat-design.md` §2 "Permissions" (see §9).

---

## 1. Intent

A Kronbot works like your own Claude Code: your files, your shell, your tools, no tool list to maintain. It stops only before a short list of "ultra risky" actions and waits for your OK. In chat you answer a card in the conversation. For jobs and night runs you get a notification and a card on Home; no answer in time means the action is refused and the run goes on without it.

**Goals**
- Full access by default for jobs and chat of a Kronbot. Kronloop offers **Claude Code** on your own subscription, or Claude Code on a **local model** through Ollama (A10). Gemini and Codex support are removed (A8, A10), so there is one CLI and one hook.
- One rule list ("Ask me first"), one checker, the same card everywhere.
- Every ask, answer and time-out is recorded (run log, audit log, History).
- Every control works end to end: UI → backend → effect → confirmation, plus a failure path (Jace's rule).

**Non-goals**
- A wall. This is not a sandbox and not a security boundary (§8).
- Approvals for Kronloop's own maintenance runs (sleep, memory test, priming check). They stay locked to the bot's folder with a clean tool list and never ask.
- Telegram buttons (later, through the Telegram spec's channel). Per-bot rule lists. "Always allow".

**Anti-goals** (failure even if it works)
- The bot asks so often that you stop reading the card. The list is short on purpose; everything not on it runs silently.
- An action runs without a decision because something crashed or timed out. Every failure path ends in "refused".
- The app calls it a security feature.

---

## 2. Decisions so far

| # | Decision | Who |
|---|---|---|
| A1 | Approach: a Kronloop checker in each CLI's own before-tool hook; ask and wait | Jace |
| A2 | Jobs and chat get full access. Maintenance runs (sleep, test, priming) stay folder-locked and clean | Jace ("1. ok agree") |
| A3 | Bots keep their own environment (`clean`): no keyring, no SSH agent, no host secrets. What a bot needs (for example a GitHub token to push) is given on purpose as a Kronloop job secret | Jace ("maybe it should still get its own environment"), Claude's recommendation |
| A4 | Starting rule list = the six on screen 05; each can be switched off | Claude's call (Jace gave no list yet) |
| A5 | Allow once only; no "always allow" | Claude's call |
| A6 | Wait: in chat until you answer; jobs 15 minutes, then refused | Claude's call |
| A8 | **Gemini support is removed from Kronloop**: it is only usable with an API key, which does not fit "runs on your own subscription". Removal is its own change (§12) | Jace, 2026-11-27 |
| A9 | A "Contained" permission choice built on the CLIs' own sandboxes comes **after** this design, as its own small design (§12) | Jace ("the middle ground is fine") |
| A7 | A timed-out action is redone by "Run again, allow this once" (a new run with that one action pre-allowed), never executed by Kronloop on its own | Claude's call |
| A10 | **Codex support is removed too.** Kronloop offers Claude Code (your subscription) or a local model. The local model runs through Claude Code pointed at Ollama (Ollama 0.40 has `ollama launch claude --model <model>`), so local runs use the same hook. Removal is its own change (§12) | Jace, 2026-11-28 ("we offer either claude or local llm"); the Ollama route is Claude's proposal |
| A11 | **Trust policy back to `standard`:** bots edit their own skills and playbook freely; edits are still held when the instruction check fires or the run read external material (web). `strict` stays available per bot through the new setter | Jace, 2026-11-28 ("standard for bots editing their own skills") |
| A12 | **Real buttons on the notification** (Deny / Allow once) | Jace, 2026-11-28 ("real buttons") |
| A13 | A job or bot set to Gemini or Codex stops running; health says the runtime is no longer supported; nothing is switched silently | Claude's proposal, not contradicted |

---

## 3. Approaches considered

1. **Checker in the hook, ask and wait (chosen).** Each CLI calls a Kronloop command before every tool use. Feels like Claude Code with you nearby; one rule list, one CLI. Cost: a waiting run holds its bot lock and its job's clock.
2. **Refuse and propose, never wait.** Risky actions are refused at once; the bot leaves a proposal. Simpler and fits night runs, but the bot stops mid-task. Kept as the time-out path of 1.
3. **Claude's built-in `auto` permission mode.** Claude's own classifier decides. Claude only, and the line is Claude's, not yours. Rejected.
4. **Nod's model** (the agent loop owns every tool, so a server can stop any call; approvals are typed rows with single use, first answer wins, `uncertain` after a crash). Kronloop does not run its own agent loop, so the dispatch part does not fit. The approval record does, and is copied in §5.

---

## 4. How it works

### 4.1 The flow

1. The runner starts the CLI with full access **and** Kronloop's hook (§4.3).
2. Before each tool use the CLI runs the hook: `kronloop-run --ask-first` (a mode of the existing runner binary, so no new sidecar). It reads the tool name and input as JSON on stdin, and finds its run through `KRONLOOP_RUN_ID` and `KRONLOOP_DATA_DIR`, which the clean environment already passes to the CLI and the CLI passes on to its hook. A hook started without a run id answers "deny" (fail closed).
3. The checker matches the call against the enabled rules (§4.2).
   - **No match:** answer "allow" at once. Nothing is stored or shown. Target: under 50 ms, so a run with hundreds of tool calls doesn't slow down.
   - **Match:** write an `ask_requests` row (state `pending`), write the run log line, send the notification (jobs), and wait.
4. The owner answers in the app (card in chat, Home card, run page) or with `kronloopctl ask allow|deny <id>`.
5. The hook sees the row change, prints the CLI's "allow" or "deny" answer and exits. On deny it gives the CLI a reason the bot can read: "Refused by your owner." / "Refused: no answer within 15 minutes."
6. The CLI runs or skips the tool and carries on.

### 4.2 Rules

Built-in rules, each with an on/off switch in Settings → "Ask me first" (screen 05). Matching is plain Rust on the tool name and input; no model call.

| Rule | Matches (shell commands are split on `;` `&&` `\|\|` `\|` and newlines; `bash -c '<literal>'` and `sh -c` are read inside; `env`, `nice`, `nohup`, `time`, `command`, `xargs` prefixes are skipped) |
|---|---|
| Delete folders | `rm` with `-r`/`-R`/`--recursive`; `rmdir`; `find … -delete`; `find … -exec rm`; `git clean` with `-d` or `-x` |
| Push to git | `git push` (any form, including `--delete`, `--force`); `gh repo delete`; `gh release create` |
| Send messages or mail | `mail`, `sendmail`, `mutt`; MCP tools whose name holds `send`, `post`, `reply`, `publish` or `create_message` (for example a Gmail, Slack or Telegram server) |
| Spend money | MCP tools of known payment servers (Stripe, RevenueCat write calls) with `create`, `charge`, `refund`, `pay`, `purchase` in the name |
| Run as admin | `sudo`, `su`, `doas`, `pkexec`; writing a file under `/etc`, `/usr`, `/boot`, `/var/lib` with a file tool |
| Install or remove software | `apt`/`apt-get`/`dpkg`/`snap`/`flatpak`/`brew` install, remove or upgrade; `npm`/`pnpm`/`yarn` with `-g`/`--global`; `pip install --user`; `cargo install` (plain `pip install` passes: the hook cannot see a virtual env) |

Plus **your own patterns** (Settings, a short list): a command prefix such as `terraform apply` or `kubectl delete`. Matching is on the command's leading words after the prefixes above are skipped. *[Claude's call: small and useful; full regex is not needed.]*

Rules live in the database (`ask_rules`), global for all bots. Defaults are written by the migration with every built-in rule on.

### 4.3 How the runner starts Claude Code

| | |
|---|---|
| Full access | `--permission-mode bypassPermissions` |
| Hook | `--settings <json>` with a `PreToolUse` hook, matcher `*`, command `kronloop-run --ask-first …`, `timeout` set above the wait limit |
| Local model | The same command with `ANTHROPIC_BASE_URL` (and the auth variable Ollama expects) pointing at the local Ollama, and `--model <local model>`; these go on the clean allowlist for that run only. **Unverified:** a run with Ollama serving a model (Ollama was not running on 2026-11-28); tool use quality of small local models |

**Step 0 result (2026-11-28 00:00 CET, Claude Code 2.1.332, model haiku, cost $0.003):** run with `-p --permission-mode bypassPermissions --setting-sources "" --settings <hook json> --output-format json`.
- The hook ran before **both** Bash calls in bypass mode, and `--settings` applied with user settings switched off.
- The hook received JSON on stdin with `session_id`, `transcript_path`, `cwd`, `prompt_id`, the event, tool name and input.
- Exit 0 with no output = allowed: `touch allowed.txt` ran.
- The second call was held **2 minutes** (23:58:10 → 00:00:10) with `timeout: 300`; the CLI waited without error.
- The answer `{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"…"}}` was obeyed: `DENYME.txt` was not created, and the bot quoted the reason back.
- **Task 0, 2026-11-28 00:10–00:20 CET (haiku, $0.005 for both):**
  - A hold of **10 minutes** with `timeout: 900` was waited out; the deny was obeyed (00:10:07 → 00:20:07).
  - **A hook that runs past its `timeout` is FAIL-OPEN:** with `timeout: 60` and a hook holding 120 s, Claude gave up on the hook after 60 s and **ran the command** (`DENYME.txt` was created). Hence the plan's rule: the hook answers deny by itself before its own timeout, and every hook error answers deny.
  - **A bot-writable project file can switch the hook off (checked 2026-11-28 ~01:20 CET):** with `.claude/settings.json` + `settings.local.json` holding `"disableAllHooks": true` in the cwd and our hook only in `--settings`, the hook did not run and the command ran. With `--setting-sources user` and `"disableAllHooks": false` inside the `--settings` JSON, the hook ran and its deny was obeyed. Ask-first runs therefore always use both (Task 4).
  - MCP tool names in the hook input: not tried (no MCP server under `--setting-sources ""`); the matcher `*` is documented to cover them; checked in Jace's hand check.
- Side effect to handle: the CLI writes its session file under `~/.claude/projects/`, as every run does today.

If a future CLI version stops honouring the hook, full access is refused for that version (§8), never run without the checker. *[Claude's call.]*

### 4.4 Where the setting lives

A new job field **Permissions** with three choices (job editor; Kronbot default on the bot):

| Choice | What runs |
|---|---|
| **Full access, ask first** | §4.3 |
| Tool list | Today's behaviour (`allowed_tools`, pinning and path-scoped file tools for clean runs) |
| Skip all checks | Today's `dangerously_skip_permissions` |

- **New Kronbot jobs and every chat:** "Full access, ask first". No separate default on the bot for v1 *[changed while planning: YAGNI]*.
- **Existing jobs:** unchanged. Plain jobs and layout 1 bots are frozen; the golden tests (`plain_job_args_unchanged_golden`, `kronbot_inherits_model_and_tools_job_wins`, `memory_contract_exact_text`) stay green untouched. The owner switches a job by hand.
- **Maintenance runs** (sleep, memory test, priming check) ignore this setting: always clean tool list, pinned, no hook.

### 4.5 Waiting, locks and time

- **Chat:** waits until you answer, Stop, or the app closes (then the turn ends as the chat spec says and the request becomes `cancelled`).
- **Jobs:** 15 minutes, **capped to the job's own time left minus one minute**, so the runner's timeout never kills a run that is waiting on you. The card shows the real deadline in device time. A job with under 2 minutes left refuses at once with "no time left to ask". *[Claude's call.]*
- The run keeps its bot lock while it waits (other runs of that bot defer as today: `deferred_bot_busy`).
- One request at a time per run: the CLI is blocked on it anyway.

### 4.6 "Run again, allow this once"

On a `timed_out` or `denied` request the run page offers this button. It starts the same job now with `runs.preallowed_ask_id` set. In that run the checker allows, once, the first call whose **normalised** tool + input equals the stored one; any later match asks as usual. If the bot never makes that exact call, nothing is allowed. *[Claude's call: the action only ever runs inside a bot run.]*

---

## 5. The record (from Nod's approval model)

Migration **0015** (0014 is reserved for chat; whichever is built first takes 0014 and the other renumbers).

```sql
CREATE TABLE ask_rules (
  key          TEXT PRIMARY KEY,     -- 'delete_folders', … or 'custom:<id>'
  enabled      INTEGER NOT NULL DEFAULT 1,
  pattern      TEXT,                 -- custom rules only: the command prefix
  created_at   INTEGER NOT NULL,
  updated_at   INTEGER NOT NULL
);

CREATE TABLE ask_requests (
  id           TEXT PRIMARY KEY,
  run_id       TEXT NOT NULL REFERENCES runs(id),
  kronbot_id   TEXT,
  chat_turn_id TEXT,
  runtime      TEXT NOT NULL,
  tool         TEXT NOT NULL,        -- 'Bash', 'mcp__gmail__send', 'apply_patch', …
  input        TEXT NOT NULL,        -- what is shown on the card, secrets masked
  input_hash   TEXT NOT NULL,        -- normalised tool + input, for §4.6
  rule_key     TEXT NOT NULL,
  cwd          TEXT,
  state        TEXT NOT NULL CHECK (state IN ('pending','allowed','denied','timed_out','cancelled')),
  created_at   INTEGER NOT NULL,
  deadline_at  INTEGER,              -- NULL in chat
  decided_at   INTEGER,
  decided_by   TEXT                  -- 'app', 'cli', 'timeout', 'stop', 'preallowed'
);
CREATE INDEX idx_ask_pending ON ask_requests(state, created_at);
```

- **Single use, first answer wins:** a decision is `UPDATE … SET state = ? WHERE id = ? AND state = 'pending'`; zero rows changed = "already answered" shown to whoever came second.
- **Crash:** the tool has not run while a request is pending, so there is no "uncertain" state (unlike Nod, where the server executes). At runner start-up and app start-up, any `pending` row whose run is no longer alive becomes `cancelled`.
- **Secrets on the card:** the job's injected secrets are masked in `input` the same way run logs mask them (merged `f8428bf`).
- **Audit:** every decision writes an audit row (who, what, which rule, which run).

---

## 6. Surfaces (screens 01–05)

| Where | What |
|---|---|
| Chat | The card in the conversation (01); after a decision it shrinks to a line that stays (02); the composer is paused while a card waits |
| Home | "Waiting for you" block with the same card (03) |
| Status bar | Segment "N waiting for you" (amber), click opens Home |
| Run page | Status "Finished, N actions refused", amber log lines, "Run again, allow this once" and "Dismiss" (04) |
| Settings → Ask me first | Built-in rules with switches, own patterns, the wait times (05) |
| Notification | Jobs only. Title "<bot> wants to <rule verb>", body the command and the deadline, **buttons Deny and Allow once** (A12). Sent by the **runner** (not the hook): the hook runs inside the clean environment, which has no desktop session bus, while the runner keeps the real environment. The runner watches its own run's pending requests, so it works when the app is closed. *[Changed while planning, 2026-11-28.]* **Linux:** `notify-send --action=deny=Deny --action=allow=Allow\ once` (libnotify 0.8.3 on Jace's laptop; the chosen action is printed on stdout); the hook writes the decision through the same compare-and-swap; clicking the body opens Home; a decision made elsewhere closes it. **macOS:** banner notifications from `osascript` cannot carry buttons, so the hook shows a small dialog with the two buttons and a give-up time (`display dialog … buttons {"Deny","Allow once"} giving up after <seconds>`) *[Claude's call; a signed helper with real notification actions is the later upgrade]*. **Windows:** not supported (as the notifier today). If the notifier is `none`, asks still show in the app and the status bar, and the job editor says "You won't be told when a job asks — turn on desktop alerts" |
| CLI | `kronloopctl ask list`, `ask allow <id>`, `ask deny <id>`, `ask rules [--enable/--disable <key>] [--add-pattern <p>] [--remove <key>]`. Text output in device time |

UI rules as in `design/runtimes/UX-RULES.md`: orange only on the card (the one place to act), selected = ink, one primary button.

---

## 7. Memory and trust

A full-access run uses a shell, so it is never `clean`. Under `strict` its skill, playbook and instruction edits would all wait in Review. Jace chose **`standard`** (A11): knowledge, skill and playbook edits go live with revision and revert; they are held only when the instruction check fires; an `external` run (one that was served web or outside material) is still held for skills and instructions. This reverses the strict default merged on 2026-11-27 (`4b9431d`, migration 0013):
- new bots get `standard`;
- a migration puts back `standard` on bots that 0013 turned to `strict` (none had been chosen by the owner);
- the setter (`kronloopctl memory config --trust-policy`, plus a setting on the bot's Memory tab) lets the owner put one bot on `strict`.

---

## 8. Honest limits

- **Not a wall.** The checker sees the command text, not its intent. A bot that writes a script and runs it, uses `python -c`, or builds a command from variables can get past a rule. It catches mistakes and obvious hijacking (a poisoned note saying "push this").
- **Same user.** The bot runs as you. It could, if it tried, change the database row itself or run `kronloopctl ask allow`. `kronloopctl ask allow/deny` refuses inside a run (consistency, like today's in-run refusals), but that is not a boundary. A real wall needs the separate user of the grndlab plan.
- **The CLI's own hook is trusted.** If a CLI version drops or changes its hook, the checker silently stops working. Defence: the runner checks the CLI version against the versions step 0 passed on and the health bar warns on an untested version; each runtime's health check runs a no-model hook self-test where the CLI allows one. *[Claude's call; exact self-test depends on step 0.]*
- The app must say "Ask me first" and "approval", never "secure", "protected" or "sandbox".

---

## 9. Change to the chat spec

`2026-11-27-kronbot-chat-design.md` §2 "Permissions" becomes: chat turns run with "Full access, ask first"; a matching action shows the card in the conversation and the turn waits; "Run again with <tool> allowed" is removed. Never `--dangerously-skip-permissions` in chat stays. Applied when this design is approved.

---

## 10. Build order

0. **Step 0, hook check (needs Jace's go: a few real model calls).** Done for Claude Code on 2026-11-28 (§4.3). Left: a wait over 5 minutes, the largest `timeout`, MCP tool input, and one local-model run through Ollama. Does the before-tool hook run with full access, can it wait 2 minutes, is its deny obeyed, what JSON goes in and out. Results written into §4.3. A runtime that fails is not offered full access.
1. Trust policy back to `standard` plus the setter (CLI + app) (§7).
2. Core: migration, rules, matcher (table-driven tests per rule, including the escape cases in §8 written down as known passes), `ask_requests` service with compare-and-swap decisions and clean-up.
3. Runner: `--ask-first` hook mode; per-runtime arguments for "Full access, ask first"; the deadline cap; `preallowed_ask_id`; notification; log lines.
4. Desktop + CLI: Home block, status segment, run page, Settings page, job editor Permissions field, `kronloopctl ask`.
5. Chat card: built with chat (P3), on the same service.

Tests follow the session rules: quick, by filter, no model call (the hook is tested by feeding it JSON on stdin; a fake Claude fixture calls it like the real CLI).

---

## 11. Left to the builder

Exact JSON per CLI (from step 0); normalisation for `input_hash`; how far the shell splitter goes (heredocs, subshells: best effort, documented); poll interval of the waiting hook (≤ 1 s, or SQLite update hook); wording of refusal messages to the bot; where in the Settings sidebar the page sits.

---

## 12. Next, after this design

1. **Remove Gemini and Codex support** (A8, A10, A13). One change: runtime choice, invocation, health segments, editor, CLI flags, `fake-codex` / `fake-gemini` fixtures, docs, the chat spec's runtime columns. Codex's local-model path (`--oss`, Ollama, LM Studio) is replaced by Claude Code on Ollama (A10).
2. **"Contained"** (A9): a fourth Permissions choice that switches on Claude Code's own sandbox (`bwrap` on Linux, Seatbelt on macOS; shell commands only, file tools stay under permission rules). Claude's request to retry a command outside the sandbox goes through the ask-first checker. Starts with a check on Jace's laptop that `bwrap` works under Pop!_OS's AppArmor rules. Linux and macOS only.
