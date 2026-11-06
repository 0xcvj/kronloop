# Kronloop Bots — design (idea stage)

**Status:** P0–P2 approved for planning (Jace, 2026-11-06); P3–P4 wait on Threads validation. Feature renamed **Kronbot** (Jace, 2026-11-06), so read "bot" as "Kronbot" throughout. Plan: `docs/superpowers/plans/2026-11-06-kronbot-p0-p2.md`. Originally: Idea. Not approved for build. Written 2026-11-06 at Jace's request ("just write it up, it's an idea still"). Revised the same day with Jace's answers to the four scope questions (§13).
**Owner:** Jace · **Author:** Claude (the Q&A was skipped at Jace's request; anything marked *[Claude's call]* is a default Jace hasn't confirmed)

---

## 1. Intent

Add a **Bots** section to Kronloop. A bot is a named, reusable Claude Code worker that you can also talk to. Each bot has:

1. **An identity:** name, initials avatar, role/description, instructions, and a working style.
2. **Long-term memory:** context, preferences, guidelines and a history that carry across scheduled runs *and* chats, so Jace never re-explains context.
3. **Chat:** open a bot and talk to it in the app, with the same identity and memory its scheduled jobs use.
4. **Templates, in-app only:** Kronloop ships with built-in starter bots every user can pick from, and a user can save any bot as a template in their own app. There are no export files, links or public sharing.

Jobs keep doing the scheduling. A bot is the **who**, its jobs are the **what and when**, and chat is **ask it directly**. Example: a "Threads Writer" bot owns `daily-threads` and `carousel-content`, remembers last week's posts, and Jace can open it and say "tone it down, less hype."

### Why (as understood)

- **Today every job is a stateless one-shot.** `kronloop-run` reads `prompt_path` and runs `claude -p <prompt>`. Nothing a run learns carries over, and the only way to steer a job is to edit its prompt file.
- **Prompt duplication.** Several jobs repeat the same persona and guideline preamble.
- **Product angle.** Built-in templates make a fresh install useful in one click ("Add the Weekly Review bot") instead of a blank job editor.

### Positioning (revised after Jace chose chat = yes)

Chat puts Kronloop's bots in the same space as Hermes Agent, which is free, MIT-licensed, has ~260k stars, and does local + GUI + chat + cron (see vault `5 - Projects/relay.md` → Defensibility). The differentiators have to be explicit and visible in the product:

- **Every bot is Claude Code on the user's existing subscription.** Chat turns and scheduled runs both call the `claude` CLI. There is no orchestrator model, no API key and no second bill. Hermes can't match this: its Anthropic OAuth path bills only Max extra-usage credits.
- **Chat lives inside Kronloop, attached to the bot's jobs.** You talk to the bot *about its work* ("why did last night's run fail?", "change the Friday post's tone"). It's not a general companion. There are no messaging gateways (Telegram etc.) in this design. *[Claude's call]*
- **Memory is visible and reversible.** Every memory change from a run or a chat is a diff you can revert. This is Defensibility edge 3 (trust/observability), which nobody has claimed yet.
- **One-screen simplicity.** A bot editor that fits on one screen, against Hermes's 40+ tools and settings maze.

---

## 2. Goals / non-goals / anti-goals

**Goals**
- A user can create a bot in under a minute: name, role, instructions. Initials and color are generated.
- A job can be assigned to a bot. It then inherits the bot's instructions, model, tools and secrets, plus its memory.
- A user can chat with a bot in the app. Replies stream, conversations persist, and they survive an app restart.
- The bot updates its own memory freely (Jace's answer). Every change shows up as a diff with one-click revert.
- Every user sees a gallery of built-in templates in the app and can create a bot from one in a click.
- A user can save any of their bots as a template in their own app, and reuse it later.
- Existing Claude Code agents (`~/.claude/agents/*.md`) can be turned into bots with zero edits. This is a local read, not sharing. *[Claude's call; drop it if unwanted]*

**Non-goals (this design)**
- Messaging gateways (Telegram, Discord), voice, and mobile.
- Bots running other providers (Codex/Gemini). That's the separate agent-runtime-selector item; bots must not block it.
- Template sharing between users of any kind: export files, links/URLs, a public index, a marketplace, accounts or paid packs. Templates exist only inside the app (Jace, 2026-11-06).
- Bot-to-bot handoffs or multi-step chains.
- Uploaded or AI-generated avatars. Initials only for now (Jace's answer).

**Anti-goals (a failure even if it technically works)**
- **Kronloop starts to feel like Hermes:** a settings maze, or a general chatbot detached from scheduled work.
- **Memory grows silently until runs get slow or expensive,** or a bot "remembers" something wrong and nobody can see or undo it.
- **A template carries a secret value, a token, or the bot's live memory.** A user template copies the bot's setup, not what it has learned.
- **Jobs that don't use bots change behavior.** Bots are fully opt-in, and today's jobs run byte-for-byte the same.
- **A chat turn spends quota without the user seeing it.** Every chat turn is logged like a run, with duration and tokens.

---

## 3. Constraints from the current code (verified 2026-11-06)

- **Schema:** `crates/kronloop-core/migrations/0001…0007`. The `jobs` table holds `prompt_path, model, cwd, allowed_tools, mcp, env, timeout_sec, dangerously_skip_permissions, post_run_hook, secret_keys, run_once`. The `runs` table holds `trigger IN ('scheduled','manual')` and `tokens_in/out`. Every migration bumps `settings.schema_version`, so the next one is **0008**.
- **Run path:** `crates/kronloop-run/src/main.rs:185-235` builds `args = ["-p", prompt, --model?, --allowed-tools?, --dangerously-skip-permissions?]`, merges `job.env`, injects keyring secrets for `job.secret_keys` with audit, then calls `spawn::spawn_and_stream` with `job.cwd`.
  - Note: the `jobs.mcp` column exists, but this path doesn't pass it as `--mcp-config`. Check this before relying on per-bot MCP.
- **Paths:** `crates/kronloop-core/src/paths.rs`. `Dirs` has `prompts/`, logs, locks and backups under the data dir (`~/.local/share/kronloop` on Linux).
- **UI:** React routes in `src/App.tsx`: `/`, `/editor/:id`, `/history`, `/runs/:id`, `/settings`, `/settings/audit-log`.
- **Claude Code CLI (2.1.318 installed)** supports:
  - for bots: `--agent <name>`, `--agents <json-or-file>`, `--append-system-prompt[-file]`, `--add-dir`, `--mcp-config`, `--settings`;
  - for chat: `--session-id <uuid>`, `--resume <id>`, `--fork-session`, `--output-format stream-json`, `--input-format stream-json`, `--include-partial-messages`.
- **CLI parity:** anything in the GUI should be scriptable through `kronloopctl`.

---

## 4. Concepts

| Concept | What it is |
|---|---|
| **Bot** | Identity + instructions + defaults + a memory folder. Stored in the DB, with files under `bots/<bot_id>/`. |
| **Bot job** | An ordinary job with `bot_id` set. The prompt file is the *task*; the bot supplies who does it and what it remembers. |
| **Chat** | A persistent conversation with one bot, backed by one Claude Code session id. |
| **Memory** | Small markdown files the bot reads at the start of every run or chat turn and may update. |
| **Template** | A bot blueprint inside the app: either **built-in** (shipped with Kronloop) or **user** (saved from one of your bots). It never holds secrets or live memory. |

---

## 5. Data model (proposed migration `0008_bots.sql`)

```sql
CREATE TABLE bots (
  id                  TEXT PRIMARY KEY,          -- uuid v7, like jobs
  name                TEXT NOT NULL,
  slug                TEXT NOT NULL,             -- kebab-case; the Claude Code agent name
  role                TEXT NOT NULL DEFAULT '',
  instructions        TEXT NOT NULL DEFAULT '',  -- markdown
  working_style       TEXT NOT NULL DEFAULT '',
  avatar_color        TEXT NOT NULL,             -- hex; picked from a fixed palette by hash(slug), user can re-roll
  default_model       TEXT,
  default_tools       TEXT,                      -- JSON array, same shape as jobs.allowed_tools
  default_secret_keys TEXT NOT NULL DEFAULT '[]',
  default_cwd         TEXT,                      -- working dir for chats (jobs keep their own cwd)
  memory_enabled      INTEGER NOT NULL DEFAULT 1,
  memory_char_limit   INTEGER NOT NULL DEFAULT 4000,
  template_id         TEXT,                      -- built-in key ('builtin:weekly-review') or bot_templates.id; NULL if made from scratch
  deleted_at          INTEGER,
  created_at          INTEGER NOT NULL,
  updated_at          INTEGER NOT NULL
);
CREATE UNIQUE INDEX idx_bots_slug_live ON bots(slug) WHERE deleted_at IS NULL;

ALTER TABLE jobs ADD COLUMN bot_id TEXT REFERENCES bots(id);  -- NULL = today's behavior

CREATE TABLE chats (
  id                TEXT PRIMARY KEY,
  bot_id            TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
  claude_session_id TEXT NOT NULL,     -- passed as --session-id on turn 1, --resume afterwards
  title             TEXT,              -- auto from first message, editable
  archived_at       INTEGER,
  created_at        INTEGER NOT NULL,
  updated_at        INTEGER NOT NULL
);
CREATE INDEX idx_chats_bot ON chats(bot_id, updated_at DESC);

CREATE TABLE chat_messages (
  id          TEXT PRIMARY KEY,
  chat_id     TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
  role        TEXT NOT NULL CHECK (role IN ('user','assistant','tool','error')),
  content     TEXT NOT NULL,           -- rendered text; tool calls as compact JSON
  run_id      TEXT REFERENCES runs(id),-- the turn's run row (see §7b)
  created_at  INTEGER NOT NULL
);
CREATE INDEX idx_chat_messages_chat ON chat_messages(chat_id, created_at);

CREATE TABLE bot_templates (            -- user-saved templates only; built-ins ship as app resources
  id             TEXT PRIMARY KEY,
  name           TEXT NOT NULL,
  role           TEXT NOT NULL DEFAULT '',
  instructions   TEXT NOT NULL DEFAULT '',
  working_style  TEXT NOT NULL DEFAULT '',
  defaults       TEXT NOT NULL DEFAULT '{}', -- JSON {model?, tools?, secret_key_names[]} (names only, never values)
  seed_memory    TEXT NOT NULL DEFAULT '',   -- optional starter guidelines typed by the user; never copied from live MEMORY.md
  job_blueprints TEXT NOT NULL DEFAULT '[]', -- JSON [{name, cron, prompt, timeout_sec}]
  created_from_bot_id TEXT REFERENCES bots(id) ON DELETE SET NULL,
  deleted_at     INTEGER,
  created_at     INTEGER NOT NULL,
  updated_at     INTEGER NOT NULL
);

CREATE TABLE bot_memory_revisions (
  id            TEXT PRIMARY KEY,
  bot_id        TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
  run_id        TEXT REFERENCES runs(id) ON DELETE SET NULL,   -- scheduled run or chat turn
  source        TEXT NOT NULL CHECK (source IN ('run','chat','manual','revert')),
  file          TEXT NOT NULL,
  before_hash   TEXT, after_hash TEXT,
  snapshot_path TEXT NOT NULL,
  created_at    INTEGER NOT NULL
);
CREATE INDEX idx_bot_mem_rev ON bot_memory_revisions(bot_id, created_at DESC);
```

- **`runs.trigger` needs a `'chat'` value.** SQLite can't alter a CHECK, so rebuild the table in the same migration (copy, drop, rename), then `UPDATE settings SET value = '8'`. Every chat turn becomes a `runs` row, so History, tokens, the audit log and the status bar count chat usage the same way as scheduled work. A chat turn has no `job_id`, so the rebuild also makes `runs.job_id` nullable and adds `runs.chat_id`. *[Claude's call: one usage ledger, not two.]*
- **Inheritance rule.** For each field, the job value overrides the bot value, which overrides the CLI default. Secrets are the **union** of the bot's and the job's. *[Claude's call]*
- **Initials avatar.** Use the first letters of up to two words of `name` on an `avatar_color` circle, rendered client-side. Nothing is stored except the color.

---

## 6. On disk

```
~/.local/share/kronloop/bots/<bot_id>/
  agent.md            # generated Claude Code agent file; regenerated on save
  memory/
    MEMORY.md         # durable notes, bot-writable
    HISTORY.md        # rolling digest of runs + chats, newest first, Kronloop-written
  memory-snapshots/   # pre-change copies referenced by bot_memory_revisions
```

`agent.md` uses Claude Code's agent format (frontmatter `name`, `description`, `model`, `tools`, then the instructions and working style as the body). The same file is the template body and the input to `claude --agent`.

---

## 7. Execution

### 7a. Scheduled bot jobs (`kronloop-run`)

When `job.bot_id` is NULL, nothing changes. When it's set:

1. **Resolve** the bot and apply inheritance.
2. **Snapshot** `memory/*.md`.
3. **Build args:**
   - `--agents <agent.md as JSON>` with `--agent <slug>`. Fallback: `--append-system-prompt-file`.
   - `--add-dir bots/<id>/memory`.
   - Append the **memory contract** (≈80 tokens, Kronloop-owned):
     > "Your memory lives in `<dir>`. Read MEMORY.md and HISTORY.md first. If you learn something durable (a preference, a fact, a guideline, a mistake to avoid), update MEMORY.md and keep it under N characters by merging or removing stale lines. Never store secrets. Don't edit HISTORY.md."
   - Then `-p <task prompt>`.
4. **After the run:**
   - Diff memory. If it changed, add a `bot_memory_revisions` row (`source='run'`) and an audit event `bot_memory_changed`.
   - If MEMORY.md is over the limit, flag the run with **"memory over budget"**; never truncate silently.
   - Prepend one line to HISTORY.md (keep the last 30).

### 7b. Chat turns (Tauri side; a new `kronloop-core::chat` module)

Each user message is **one `claude -p` process**, with no long-lived process. *[Claude's call: this survives app restarts and sleep, matches the existing spawn model, and Claude Code's own session store keeps the context.]*

- **Turn 1:** `claude -p <message> --session-id <chats.claude_session_id> --agents … --agent <slug> --add-dir <memory> --append-system-prompt <memory contract + chat addendum> --output-format stream-json --include-partial-messages`, running in `bot.default_cwd` with the bot's secrets injected (audited as `AuditContext::ChatTurn`).
- **Turn N:** the same, with `--resume <claude_session_id>` instead of `--session-id`.
- **Chat addendum** (≈60 tokens): "You're chatting with the user in Kronloop. You own these jobs: <name · cron · last status>. To inspect a run, read its log at <logs dir>. Don't edit job prompts or schedules yourself; propose the change and the user applies it."
  - This keeps scheduling user-controlled. A later version can add a "Apply" button on a proposed change. *[Claude's call]*
- **Streaming:** parse stream-json events and forward them to the UI over a Tauri event channel (`chat_delta`, `chat_tool_use`, `chat_done`, `chat_error`). On done, persist `chat_messages`, finish the `runs` row (duration, tokens, exit code), and diff memory (`source='chat'`) exactly as in 7a.
- **Stop button:** kill the process. The turn gets saved as `error: stopped by user`, and the session stays resumable.
- **Permissions:** chat turns never use `--dangerously-skip-permissions`. A tool needing approval fails that turn with a readable message and a "Run with these tools allowed" retry that adds `--allowed-tools` for that turn only. *[Claude's call: there's no interactive permission prompt in `-p` mode, so the user has to opt in explicitly.]*
- **Concurrency:** one active turn per chat. A scheduled run of the same bot can happen during a chat; memory writes are last-writer-wins, and both appear as revisions. *[Claude's call: acceptable for a single user; revisit if conflicts show up.]*

---

## 8. UI

**`/bots`:** a grid of bot cards (initials avatar, name, role, job count, last run status, "memory updated 2d ago") with **New bot** and **Import**.

**New/Edit bot:** one screen with name, role, instructions (markdown), working style, a re-roll button for the color, and an *Advanced* disclosure (model, tools, secrets, chat working directory, memory on/off and limit).

**`/bots/:id`** has four tabs:
- **Chat** (default tab):
  - a conversation list on the left and the message thread on the right, with streaming replies and collapsible tool calls;
  - a stop button;
  - each assistant message footer shows duration, tokens and a "memory changed" chip linking to the diff;
  - a header chip shows "Runs on your Claude subscription" (the differentiator, stated in the product).
- **Jobs:** this bot's jobs, plus "New job for this bot", which opens the existing Editor with `bot_id` prefilled.
- **Memory:** a rendered MEMORY.md with Edit, a revision list (source, run or chat link, time, +/- lines), a diff view with **Revert to before this**, and a read-only HISTORY.md.
- **Profile:** the editor.

**Existing screens:**
- **Job Editor:** a "Bot" dropdown, with inherited values shown as placeholders.
- **Home:** an initials avatar on rows owned by a bot.
- **History:** includes chat turns, filterable by trigger.
- **RunDetail:** a "Memory changes" section.

---

## 9. Templates (in-app only)

Templates exist only inside the Kronloop app. There's no export file, link, public index or sharing between users (Jace, 2026-11-06). There are two kinds:

**Built-in templates.** These ship with Kronloop as bundled resources, one folder per template under `src-tauri/resources/bot-templates/<key>/` (`agent.md`, optional `seed-memory.md`, optional `jobs.json`, and a `meta.json` with `{key, name, role, category, avatar_color, version}`). Every user sees them, and they update when Kronloop updates.
- **Starter set** *[Claude's call]*: based on Jace's real jobs, with the personal details removed. That means Daily Social Post Drafter, Weekly Review, Inbox Triage, Metrics Snapshot, Release Notes Writer and Dependency Watcher.
- **Writing rules:** each one must work on a fresh machine with no secrets, or list the secret *names* it needs.

**User templates.** On any bot, **"Save as template"** stores a row in `bot_templates`. It copies the setup:
- instructions and working style;
- default model and tools;
- secret *names*;
- the jobs as blueprints, with `cwd` and absolute paths stripped.

It does **not** copy live memory or secret values. A user can optionally type seed guidelines.

**Templates gallery** (the "New bot" screen):
- **Layout:** two sections, "Built-in" and "My templates", plus "Blank bot" and "From a Claude Code agent" (lists `~/.claude/agents/*.md` and project `.claude/agents/*.md`).
- **Preview:** picking a template shows the instructions, job blueprints and required secret names.
- **Create:**
  1. Map the required secrets to keyring entries (or skip).
  2. Job blueprints are created **disabled**, so nothing fires until the user enables it. *[Claude's call]*
  3. The new bot records `template_id`.
- **Updates:** if a built-in template's `version` goes up in a later Kronloop release, bots made from it show "template updated". Applying it changes instructions only and never touches memory or jobs.

**Guard against leaks:** saving a user template runs the token-shaped-string scan on instructions, seed text and blueprint prompts. It warns, and the user has to confirm before saving.

---

## 10. `kronloopctl`

```
kronloopctl bots list | show <slug> | create --name … --role … --instructions-file …
kronloopctl templates list                       # built-in + user
kronloopctl bots create --from-template <key|id> [--name …]
kronloopctl bots save-template <slug> [--name …]
kronloopctl bots memory <slug> [--revisions | --revert <rev_id>]
kronloopctl bots chat <slug> "<message>" [--chat <chat_id>|--new]   # one turn, streams to stdout
kronloopctl jobs set <job> --bot <slug|none>
```

---

## 11. Phasing

| Phase | Scope | Size (rough) |
|---|---|---|
| **P0** | Status bar (Next-session item 7) and consolidation of `resolve_runner_path`. A pre-flight check for `--agents`/`--resume` support. | 1 session |
| **P1: Identity** | `bots` + `jobs.bot_id`, initials avatar, `/bots` CRUD, agent.md generation, scheduled-run args, Editor dropdown, kronloopctl basics | 2 sessions |
| **P2: Memory** | memory dir + contract, revisions/snapshots, HISTORY, Memory tab with diff/revert, RunDetail section, audit event, over-budget badge | 2–3 sessions |
| **P3: Chat** | `runs` table rebuild (`trigger='chat'`, nullable `job_id`, `chat_id`), `chats`/`chat_messages`, the chat module with stream-json parsing, Chat tab, stop button, the per-turn tools retry, `kronloopctl bots chat` | 3–4 sessions |
| **P4: Templates** | bundled built-in templates (starter set of 6), `bot_templates` + "Save as template", gallery on New bot, Claude Code agent import, secret mapping, disabled blueprints, token scan, "template updated" check | 2 sessions |

That's about **10–12 sessions** in total, up from 6–8 because chat is now in scope. In-app-only templates keep P4 small.

---

## 12. North Star check

- **Step-away hours: up.** Bots that remember context mean less prompt upkeep. Chat lets Jace steer a job in one sentence instead of editing a prompt file.
- **Automation %: up.** Stateful jobs make more work worth automating.
- **Revenue per person: possibly up, indirectly.** Built-in templates make the first five minutes of Kronloop useful, which helps conversion if it's sold. Unproven.
- **Tradeoff:** 10–12 sessions on a product the 2026-08-03 review called a learning rep, competing with inkLedger 2.0 and a 4-day traineeship week. Chat also moves Kronloop into direct overlap with a free, much larger project (Hermes).
- **Recommendation:**
  1. Build P0–P2 for Jace's own jobs, since that's useful regardless.
  2. Then validate on Threads with screenshots of the bot grid and a memory diff, plus a mocked chat, before committing to P3–P4.
  3. If no one asks to try it, stop at P2.

---

## 13. Decisions (Jace, 2026-11-06)

| # | Question | Answer | Effect on this design |
|---|---|---|---|
| 1 | Chat with a bot? | **Yes** | In-app chat added (§7b, §8, P3). Gateways stay out of scope *[Claude's call]*. Positioning revised (§1). |
| 2 | Memory autonomy | **Yes**, read as "free edits with undo" (the question was either/or; Jace answered "yes") | Bots write memory directly, and every change is a revertible diff. **Confirmed by Jace 2026-11-06.** |
| 3 | Template audience | **Everyone, in-app only.** "The templates are just in app." | Built-in templates every user sees, plus user-saved templates in their own app. No files, URLs, public index or paid packs (§9). |
| 4 | Avatars | **Initials only for now** | No upload or generation. `avatar_color` only. |

## 14. Left to the builder

- Component structure and styling (follow the existing shadcn/Tailwind patterns), and the chat markdown renderer.
- The exact `--agents` JSON shape and stream-json event schema. Verify against `claude --help` and the docs at build time, and use the `--append-system-prompt-file` fallback if needed.
- How built-in templates are bundled (Tauri resources vs `include_str!`), as long as `kronloopctl` can read them too.
- Tests: follow the TDD pattern of earlier plans.
  - A golden test proves that a `bot_id = NULL` job builds identical args to today.
  - The `runs` table rebuild needs a migration test on a copy of a real v0.5.1 DB.
