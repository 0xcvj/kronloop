# Kronbot runtimes: provider layer (design)

**Status:** Approved direction (Jace, 2026-11-07). Plan: `docs/superpowers/plans/2026-11-07-kronbot-runtimes.md`. Not built.
**Owner:** Jace · **Author:** Claude. Anything marked *[Claude's call]* is a default Jace hasn't confirmed.

## 1. Intent

Kronloop runs every job and Kronbot through Claude Code today. Jace wants a **broad user base**, and today anyone without a Claude subscription can't use Kronloop at all. This design adds a **provider layer**: a job or Kronbot can run on a different **runtime**.

**Order (Jace, 2026-11-07):**
1. The provider layer for scheduled jobs and Kronbots (this design).
2. Chat (P3), built once on this layer so it works with every runtime from day one.
3. As before, a Threads interest check comes before chat.

## 2. Decisions (Jace, 2026-11-07)

| # | Question | Answer |
|---|---|---|
| 1 | How to support non-Claude providers | **Agent CLIs only.** Kronloop orchestrates existing agent tools; it never runs its own agent loop or calls model APIs directly. |
| 2 | Runtimes in v1 | **Claude Code, Codex CLI, Gemini CLI.** |
| 3 | Chat | Out of this design; it comes next, on top of this layer. |

**What this covers through those three CLIs:**
- **Claude Code:** Claude subscription or API key (as today).
- **Codex CLI:**
  - ChatGPT subscription (`codex login`) or `OPENAI_API_KEY`;
  - **local models** via `--oss --local-provider ollama|lmstudio`;
  - **other providers** (OpenRouter, any OpenAI-compatible endpoint) via a Codex `--profile` the user defines in `~/.codex/config.toml`.
- **Gemini CLI:** Google login or `GEMINI_API_KEY`.

**Positioning shifts** from "runs on your Claude subscription" to **"runs on the AI subscriptions and tools you already have."** That's still distinct from Hermes Agent, which has its own agent loop and API-key billing.

## 3. Goals / non-goals / anti-goals

**Goals**
- A job or Kronbot can pick a runtime: Claude Code (default), Codex or Gemini.
- Codex jobs can run a local model (Ollama, LM Studio) or a named Codex profile.
- Kronbot identity and memory work on every runtime. Memory still gets snapshots, revisions, revert and history.
- The status bar shows, for each runtime in use: installed, and signed in where that can be checked.
- CLI parity: `kronloopctl` sets runtimes on jobs and Kronbots.

**Non-goals**
- Chat (next design).
- A built-in agent loop or direct model-API calls.
- Managing logins: Kronloop never runs `codex login`, `gemini` auth or `claude login` for the user; it only detects state.
- Editing `~/.codex/config.toml` (profiles are the user's).
- Token/usage parsing per runtime (`runs.tokens_*` stays as it is).

**Anti-goals**
- **Changing existing jobs.** Any job or Kronbot without a runtime set must build byte-identical Claude args to v0.6.x (golden test).
- **A runtime that hangs forever waiting for approval in headless mode.** Every runtime gets explicit non-interactive permission flags.
- **A job that silently runs with broader permissions than the user chose.** A Claude tool allowlist on Codex/Gemini therefore fails closed to read-only (security review, 2026-11-07); skip-permissions remains the explicit way to grant full access.
- **Model or profile strings starting with `-`**, which would be read as CLI flags. Prompts can legitimately start with `-` (a markdown list), so they're passed in a form the CLI can't mistake for a flag (§5.3).

## 4. Constraints from the current code (`feat/kronbot` @ 9a0e827)

- **Args:** `kronloop_core::kronbot::invocation::build_claude_args(job, prompt, kronbot, memory_dir) -> Invocation { args, secret_keys, cwd }`. The runner hardcodes the `claude` binary (`which_claude`, exit 127).
- **Schema:** at version 8. Next migration is **0009**.
- **Data:** `Job` and `Kronbot` are sqlx `FromRow` structs. Adding a field means updating struct literals across crates (lanes may do that).
- **Health:** `kronloop_core::health` already probes Claude (binary, auth, `--agents` support).
- **Packaging:** sidecars `kronloop-run` and `kronloopctl` are staged by `scripts/stage-sidecar.mjs`.

## 5. Design

### 5.1 Data

```rust
pub enum RuntimeKind { Claude, Codex, Gemini }            // serde lowercase
pub enum LocalProvider { Ollama, Lmstudio }               // serde lowercase
pub struct RuntimeSpec {
    pub kind: RuntimeKind,
    pub codex_profile: Option<String>,                    // Codex only
    pub local_provider: Option<LocalProvider>,            // Codex only: adds --oss --local-provider
}
```

Migration `0009_runtimes.sql`:
- `jobs.runtime TEXT` (JSON, NULL = Claude);
- `kronbots.default_runtime TEXT` (JSON, NULL = Claude);
- schema → 9.

**Validation:**
- `codex_profile` and `local_provider` are only allowed when `kind = codex`.
- `codex_profile` matches `^[A-Za-z0-9_-]{1,64}$`.
- `model` (existing field) must not start with `-` and must not contain whitespace. This applies to all runtimes.

### 5.2 Inheritance *[Claude's call]*
- **Effective runtime:** `job.runtime`, else the Kronbot's `default_runtime`, else Claude.
- **Model:** `job.model`, else the Kronbot's `default_model`, **but only when the effective runtime equals the bot's runtime**. A Claude model name must never be sent to Codex.
- **Secrets:** unchanged (union of the job's and the bot's). API keys such as `OPENAI_API_KEY` and `GEMINI_API_KEY` are just keyring secrets attached to the job or bot.

### 5.3 Command mapping

| | Claude Code | Codex | Gemini |
|---|---|---|---|
| Binary | `claude` | `codex` | `gemini` |
| Base | today's args (unchanged) | `exec --skip-git-repo-check` | (none) |
| Prompt | `-p <prompt>` | `--` then the prompt, last | one arg `--prompt=<prompt>`, last |
| Model | `--model m` | `-m m` | `-m m` |
| Normal permissions | `--allowed-tools` if set | `-s workspace-write` | `--approval-mode auto_edit` |
| Skip permissions | `--dangerously-skip-permissions` | `--dangerously-bypass-approvals-and-sandbox` | `--yolo` |
| Extra dir (memory) | `--add-dir d` | `--add-dir d` | `--include-directories d` |
| Kronbot identity | `--agents` + `--agent` (today) | prepended to the prompt (5.4) | prepended to the prompt (5.4) |
| Profile / local | n/a | `--profile p`; `--oss --local-provider x` | n/a |
| Allowed tools | `--allowed-tools` | can't be enforced → **runs read-only** (`-s read-only`) + one log line | can't be enforced → **runs read-only** (`--approval-mode plan`) + one log line |

### 5.4 Kronbot identity on Codex/Gemini *[Claude's call]*

These CLIs have no `--agents` flag, so the identity goes into the prompt, in this exact order:

```
# You are <name><, role if set>
<instructions>

## Working style            (only if set)
<working_style>

<memory contract, if memory is on>

---

# Task
<job prompt>
```

The memory contract text is unchanged from P2. The memory folder is added with the runtime's extra-dir flag. Snapshots, revisions, history and secret scanning run in the runner exactly as today, whatever the runtime.

### 5.5 Health (status bar) *[Claude's call]*
- **Claude:** always shown (as today).
- **Codex / Gemini:** shown only when at least one enabled job or live Kronbot uses them.
  - **Codex:** binary found, plus `codex login status` (exit 0 and output contains "Logged in"). For `--oss` jobs, add an Ollama check: `GET http://127.0.0.1:11434/api/version`, 2 s, Warn if unreachable.
  - **Gemini:** binary found; signed in is *unknown*, unless `GEMINI_API_KEY` is set or `~/.gemini/settings.json` has `security.auth.selectedType`. Unknown is shown as Ok with the detail "auth not checked".
- Each probe keeps the 3 s timeout.

### 5.6 Surfaces
- **Job Editor and Kronbot form:**
  - a "Runs on" select: Claude Code / Codex / Gemini;
  - for Codex, an optional Profile and a "Local model" select (None / Ollama / LM Studio);
  - the tools field is hidden unless the runtime is Claude;
  - the model placeholder shows that runtime's example.
- **Home and Kronbot cards:** a small runtime badge when the runtime isn't Claude.
- **RunDetail:** shows the runtime used.
- **CLI:** `--runtime claude|codex|gemini`, `--codex-profile <name|none>`, `--local-provider ollama|lmstudio|none` on `job add/update` and `kronbot create/update`. `none` clears.

## 6. North Star check
- **Revenue per person: up, potentially.** A much larger addressable user base: ChatGPT and Gemini users, plus local-only users.
- **Automation %: up, slightly.** Cheap or local models make more jobs worth automating.
- **Step-away hours: neutral.**
- **Tradeoff:** more surface to support, since three CLIs change their flags over time. It also competes for time with inkLedger 2.0, and the Codex budget is shared.

## 7. Left to the builder
- Component layout and styling, following the existing patterns.
- Exact wording of log lines not quoted here.
- Fixtures: reuse `tests/fixtures/fake-claude/fake-claude.sh` symlinked as `codex` and `gemini`.
