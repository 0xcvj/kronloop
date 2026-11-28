# Kronbot chat (P3) — design

**Status:** DRAFT for Jace, 2026-11-27. Not approved for build. No code until Jace approves this spec and its plan.
**Asked for:** Jace, 2026-11-27: "Build it now" (P3 chat without waiting for the Threads check), with "I write a spec and plan first and bring them to you before any code".
**Builds on:** `2026-11-06-bots-design.md` §7b and §8 (the first chat design, written before layout 2 memory and before runtimes), `2026-11-07-kronbot-runtimes-design.md` (chat is built once on the runtime layer), `2026-11-19-kronbot-memory-design.md` (layout 2 memory, trust, bot lock, the `runs` origin columns).

---

## 0. Two things to settle first

1. **Telegram first, or in-app first?** The tasks + Telegram spec (`2026-11-17-kronbot-tasks-telegram-design.md`, a proposal) makes Telegram "the first connection for chatting", and the memory spec uses "Telegram is the first chat channel, desktop chat deferred" as its example decision. Jace's earlier decision (2026-11-06) was "chat: yes, in-app only". This spec builds **in-app chat**, as asked on 2026-11-27, and keeps the conversation and turn services transport-free, so the Telegram gateway can call the same core later. **Jace: confirm that in-app comes first.**
2. **The North Star check** (vault `8 - North Star/NORTH STAR.md`): chat moves none of the three metrics for Jace directly. It's a product feature for Kronloop users and a differentiator against Hermes (bots-design §1, "Positioning"). Revenue per person goes up only if Kronloop is sold. Jace's own words (2026-11-07): "Kronbots aren't incomplete without it, but it's a good set-apart feature." Flagged as the vault rules ask; Jace chose to build it.

---

## 1. What chat is

You open a Kronbot in the app and talk to it about its work, with the same identity and memory its scheduled jobs use. Example: the Threads Writer bot: "why did last night's post fail?", "tone the Friday post down". It is not a general chatbot (bots-design anti-goal: "Kronloop starts to feel like Hermes").

**Goals**
- Chat with any Kronbot on any of its runtimes: Claude Code, Codex CLI, Gemini CLI.
- Replies stream. Conversations persist and survive an app restart.
- Every turn is a `runs` row (`trigger = 'chat'`), so History, tokens, the audit log and the status bar count chat like any run. No hidden quota use.
- Memory works as in a run: the turn loads the bot's memory and may change it; every change is a revision with diff and revert (Jace, 2026-11-06: free edits with diff and one-click revert).
- Every control works end to end: UI → backend → effect → confirmation, plus a failure path (Jace's rule, memory spec C85).

**Not in this design:** Telegram or any gateway (core stays transport-free for it); files, images or voice in chat; group chats; bot-to-bot chat; a chat that edits job schedules or prompts by itself (it proposes, you apply); a "chat with all bots" view; mobile.

---

## 2. How a turn runs

**One process per turn**, no long-lived process (bots-design §7b, kept). Each runtime keeps the conversation in its own session store; Kronloop stores the session id.

| | Claude Code | Codex CLI | Gemini CLI |
|---|---|---|---|
| First turn | `claude -p --session-id <uuid> --output-format stream-json --include-partial-messages …` | `codex exec --json …`, session id read from the first event | `gemini --output-format stream-json …` |
| Next turns | `--resume <id>` | `codex exec resume <id> --json …` | `--resume <id>` |
| Verified? | Flags in `--help`; **not tested with a model** | **Not verified**, lane checks `--help` | **Not verified**, lane checks `--help`; if Gemini has no resume, Kronloop replays a short transcript (last 10 messages, ≤ 4,000 characters) in the prompt and says so in the chat header |

Each runtime gets a small adapter in core: build the arguments, parse its event stream into Kronloop's own events (`delta`, `tool_use`, `tool_result`, `done { tokens, session_id }`, `error`). The UI only sees Kronloop events.

**The turn as a run.** Before the model starts: a `chat_turns` row and a `runs` row with `trigger = 'chat'`, `chat_turn_id` set, `job_id` NULL (allowed by the `runs` CHECK in migration 0010). The memory block, identity, owner profile, secrets and tools come from the same builder a layout 2 job uses (`build_invocation_layout2`), with a chat addendum (≈ 80 tokens):

> You're chatting with your owner in Kronloop. You own these jobs: <name · schedule in device time · last status>. Run logs are at <logs dir>. Don't change job prompts or schedules yourself; describe the change and the owner applies it.

**Working folder:** the bot's `default_cwd` if set, else the bot's own folder (the same rule decides `clean` or `exposed`, memory spec §12.1).

**Bot lock and sleep.** A chat turn is a writing layout 2 run: it takes the bot lock. If a job of that bot is running, the turn waits up to 60 seconds with "Waiting for <job> to finish", then fails with "<bot> is busy with <job>. Try again when it's done." (no queue). A sleep defers behind a chat turn as it does behind a run (C14). A scheduled job that starts during a turn waits, then defers as today (`deferred_bot_busy`).

**Trust.** The owner's typed message is the owner's words, but the reply and any memory change are the bot's: revisions from a chat turn have author `bot`, source `chat`, and the turn's trust label from the same rules as a run (`clean` / `exposed` / `external` if web tools were used). Facts the owner states in chat do not get owner rank automatically; the owner can use the existing Owner page or "Trust" on a revision for that. *[Claude's call: one trust path, no chat back door to owner rank.]*

**Permissions** (changed 2026-11-28 by the ask-first design, `2026-11-27-kronbot-ask-first-design.md` §9). Chat turns run with "Full access, ask first": Claude Code with `--permission-mode bypassPermissions`, `--setting-sources user` and Kronloop's `PreToolUse` hook. A matching action shows the ask card in the conversation and the turn waits until the owner answers (capped by the hook's own limit; the hook fails closed). Never `--dangerously-skip-permissions` in chat. The earlier "Run again with <tool> allowed" button is removed. Gemini and Codex are being removed from Kronloop (ask-first A8, A10), so the runtime columns above shrink to Claude Code (and Claude Code on a local Ollama model).

**Stop.** Kills the process group (same stop code as the runner, M0 Task 3). The turn is saved as `stopped by you`; memory changes made before the stop go through the normal commit with author `bot` (as an orphaned write would); the session stays resumable.

**App closed mid-turn.** The turn is a child of the app. On quit: stop as above, saved as `stopped: app closed`. On the next start, any turn still `running` with no live process is closed as `interrupted`. *[Claude's call: running turns through the scheduler so they survive the app adds a lot for little; open question 3.]*

**Usage.** Each turn records duration and tokens on its run row. Chat turns are owner actions: they do not count against the sleep's upkeep budget (4 per 24 h), and the sleep's day digest counts them (already in part A).

**Device time.** Every time shown in chat (message times, "today", "yesterday") uses the device's local zone through `localtime.rs`. Stored times stay epoch ms.

---

## 3. Data (migration 0013)

```sql
CREATE TABLE chats (
  id            TEXT PRIMARY KEY,
  kronbot_id    TEXT NOT NULL REFERENCES kronbots(id) ON DELETE CASCADE,
  runtime       TEXT NOT NULL,          -- the runtime the session belongs to
  session_id    TEXT,                   -- the runtime's session id; NULL until the first turn reports it
  title         TEXT NOT NULL,          -- first 60 characters of the first message; editable
  archived_at   INTEGER,
  created_at    INTEGER NOT NULL,
  updated_at    INTEGER NOT NULL
);
CREATE INDEX idx_chats_bot ON chats(kronbot_id, archived_at, updated_at DESC);

CREATE TABLE chat_turns (
  id            TEXT PRIMARY KEY,       -- = runs.chat_turn_id
  chat_id       TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
  user_text     TEXT NOT NULL,
  reply_text    TEXT NOT NULL DEFAULT '',
  events        TEXT NOT NULL DEFAULT '[]',   -- compact tool calls for the collapsible view
  state         TEXT NOT NULL CHECK (state IN ('running','done','failed','stopped','interrupted')),
  error         TEXT,
  allowed_extra TEXT,                   -- tools widened for this turn only
  created_at    INTEGER NOT NULL,
  finished_at   INTEGER
);
CREATE INDEX idx_chat_turns_chat ON chat_turns(chat_id, created_at);
```

If the bot's runtime changes, the old chats stay readable but are closed for new turns ("This chat used <runtime>. Start a new chat."), because sessions do not move between runtimes.

Deleting a chat deletes its turns and their text. The `runs` rows stay (usage history), with `chat_turn_id` pointing at nothing; the memory revisions stay. *[Claude's call: usage and memory history are not erased by deleting a conversation.]*

---

## 4. Surfaces (end to end)

| Action | UI | Tauri | CLI | Effect | Failure path |
|---|---|---|---|---|---|
| New chat | "New chat" | `chat_create` | `kronloopctl chat new --bot B` | `chats` row | Layout 1 bot or no runtime ready → reason |
| Send | Composer, Enter | `chat_send` (+ events `chat://<turn>`) | `kronloopctl chat send --chat C "text"` (streams to stdout) | Turn + run row, reply, revisions | Bot busy; runtime missing or signed out; tool needs approval; runtime error text |
| Stop | Stop button while running | `chat_stop` | Ctrl-C on `chat send` | Process group stopped, turn `stopped` | Already finished → "nothing to stop" |
| Run again with tool | Button on a permission error | `chat_retry_with_tool` | `chat send --allow <tool>` | New turn, that tool for that turn | Runtime cannot widen → reason |
| Rename | Title edit | `chat_rename` | `chat rename` | Title | Empty or over 80 characters |
| Archive / restore | Menu | `chat_archive` | `chat archive` | `archived_at` | — |
| Delete | Menu, with confirm | `chat_delete` | `chat delete --yes` | Rows gone, runs kept | Turn running → refused |
| List / show | Left column, thread | `chat_list`, `chat_get` | `chat list --bot B`, `chat show C` | — | Unknown id |
| Memory changed | Chip on the reply | (existing revision commands) | `memory history` | Opens the diff with Revert | — |

**UI** (Kronloop palette and components; motion through the GSAP helpers; nothing moves under reduced motion):
- A **Chat** tab on the Kronbot page, first tab for layout 2 bots: conversation list on the left, thread on the right.
- Streaming reply; tool calls collapsed into one line each ("Read projects/move.md").
- Under each reply: time (device time), duration, tokens, and a "Memory changed" chip when the turn made revisions.
- The header names the runtime and account ("Runs on your Claude subscription", or Codex/Gemini).
- A "waiting for <job>" line while the lock wait runs; then the failure line with a "Try again" button.
- Inside a run (`in_run()`), every chat write command is refused, like the memory writes.

---

## 5. Tests (quick only: no model, fake CLIs, about 2 s each)

Fake `claude`, `codex` and `gemini` scripts on `PATH` print recorded event streams (fixtures for each format, including a tool call, a permission error, a usage-limit error and a crash halfway). Named tests (the plan lists them per task):
- Each adapter: arguments for the first and the next turn; events parsed into Kronloop events; session id captured; a malformed line is skipped and logged, not fatal.
- A turn: run row with `trigger = 'chat'` and `chat_turn_id`; tokens and duration stored; memory edit → revision with source `chat`, author `bot`, the turn's trust label; the frozen goldens unchanged.
- Lock: a running job → wait, then "busy"; a sleep due during a turn defers.
- Stop: the process group is gone, the turn is `stopped`, the session resumes.
- Restart: a `running` turn with no process becomes `interrupted` at start.
- Permission error → retry with the tool: only that turn has the extra tool.
- Every row of §4: one success test and one failure test, in core, CLI, Tauri and UI (vitest pairs `<action>_calls_ipc_and_shows_backend_state` / `<action>_failure_shows_reason_and_restores`).

**Jace's checks by hand (preview data only):** one real chat on Claude (a model call, so only Jace), then Codex and Gemini if signed in; stop a turn; close the app mid-turn and reopen.

---

## 6. Phasing (about 3 sessions)

1. **C1 Core + CLI on Claude:** migration 0013, the turn service, Claude adapter, lock, stop, restart clean-up, `kronloopctl chat`. Gate: the CLI chats end to end against the fake CLI.
2. **C2 Codex and Gemini adapters:** verify their `--help` first; the transcript fallback for Gemini if needed.
3. **C3 Desktop:** Tauri commands and events, the Chat tab, every button end to end.

Then stop and evaluate with Jace before anything else (Telegram, files in chat).

---

## 7. Open questions for Jace

1. In-app chat first, Telegram later: confirm (§0.1).
2. **Lock wait in chat:** 60 seconds, then "busy" (no queue). OK, or should the message queue and send when the job ends?
3. **App closed mid-turn:** the turn stops. OK, or should turns run through the scheduler and finish without the app (more work)?
4. **Facts you state in chat:** bot rank like any run, and you raise them to owner rank by hand. OK?
5. **Delete:** conversation text goes, usage rows and memory revisions stay. OK?

## 8. Calls made in this draft (Claude's)

One process per turn; Kronloop event model over three adapters; chat turns take the bot lock like a writing run; no owner rank from chat; chats bound to one runtime; runs and revisions survive chat deletion; chat does not count against the upkeep budget; Gemini transcript fallback only if `--resume` is missing.
