# Kronloop runs on Claude Code only: subscription or local model (Ollama)

Status: DRAFT, 2026-11-28. Follows ask-first spec §12.1 (A8, A10, A13). Branch `feat/kronbot-memory`.

## 1. Intent

Kronloop runs your agents on **your own Claude Code**, either on your Claude subscription or on a local model served by Ollama. One CLI means one hook (ask-first) and one box (Boxed) for every run; Gemini and Codex each needed their own permission story and never got ask-first or the box. Gemini needs an API key, which doesn't fit "runs on your own subscription" (A8).

Jace, 2026-11-28: "just block codex support, leave the code out … and close any gaps. Remove Gemini completely. Back to only claude code and ollama for now." He chose approach B below and approved the calls in §5 ("B, you calls are good").

## 2. Goals, non-goals, anti-goals

Goals
- A job or Kronbot can run on **Claude Code (subscription)** or **Claude Code on a local model (Ollama)**, nothing else, in release builds.
- Codex can't be chosen, saved, or run anywhere in a release build: app, editor, CLI, Tauri commands, runner, memory runs (sleep, priming, tests), health. "Close any gaps" = every entry point refuses.
- Codex code stays in the tree, compiled only with a `codex` cargo feature (off by default), so it can come back.
- Gemini is gone: code, fixture, UI, CLI value, health, docs. The only Gemini-aware code left is the reader that recognises old stored rows (§4.5).
- Local runs go through the same ask-first hook, box, settings JSON and clean env as subscription runs.

Non-goals
- LM Studio (it only worked through Codex `--oss`; dropped, §5).
- Choosing an Ollama host other than `127.0.0.1:11434`.
- Pulling models, sizing advice, a model catalogue.
- Windows (still Full access only, per Boxed spec §7).
- Rewriting history docs (old specs/plans stay as they are).

Anti-goals (a failure even if it works)
- A Codex or Gemini job silently becomes a Claude job (A13). It must stop and say why.
- A local run reaches Anthropic: it must not use the subscription login or send traffic to Anthropic.
- Listing jobs or bots crashes because an old row says `codex` or `gemini`.
- The ask-first hook or the box being skipped for local runs.

## 3. Approaches (Jace picked B)

- **A. Comment the Codex code out.** Smallest diff; the code stops compiling and rots unseen. Bringing it back means un-commenting and repairing months of drift (box, hook, chat).
- **B. Codex behind a `codex` cargo feature, off by default (picked).** Release builds contain no Codex code path. One extra CI test run with the feature on keeps it compiling and its tests passing. Costs a feature flag threaded through the crates.
- (Dropped) Delete Codex entirely: contradicts "leave the code".

## 4. Design

### 4.1 Data shape (unchanged columns, no table rebuild)

`jobs.runtime` and `kronbots.default_runtime` keep their JSON `RuntimeSpec`:
- Subscription: `null` (default) or `{"kind":"claude"}`.
- Local: `{"kind":"claude","local_provider":"ollama"}`; the job's `model` (or the bot's `default_model`) names the Ollama model and is **required** for a local spec.
- `codex_profile` stays a Codex-only field (only valid with the feature).
- `LocalProvider` keeps `Ollama`; `Lmstudio` moves behind the `codex` feature (Codex-only). Without the feature, a stored `lmstudio` reads as unsupported (§4.5).
- Validation: `local_provider: ollama` is allowed on Claude; `codex_profile` only on Codex; a local spec without a model is a validation error (`field: "model"`).
- Model-default inheritance (README: "model defaults apply only when the runtime kinds match"): now match on kind **and** local provider, so a bot's Claude default model never lands on a local job and vice versa.

### 4.2 Local run = Claude Code with Ollama env

Kronloop does **not** call `ollama launch claude`; it starts the same `claude` command as a subscription run (same args, `--settings` JSON, hook, box) and adds env vars to the child:

The exact set `ollama launch claude --model <m>` (Ollama 0.40.17) gives Claude Code, captured 2026-11-28 with a fake `claude` on `PATH` and a scratch `HOME` (`<m>` = the job's model):

- `ANTHROPIC_BASE_URL=http://127.0.0.1:11434`
- `ANTHROPIC_AUTH_TOKEN=ollama`
- `ANTHROPIC_API_KEY=` (empty)
- `ANTHROPIC_DEFAULT_OPUS_MODEL=<m>`, `ANTHROPIC_DEFAULT_SONNET_MODEL=<m>`, `ANTHROPIC_DEFAULT_HAIKU_MODEL=<m>`, `CLAUDE_CODE_SUBAGENT_MODEL=<m>` (background and sub-agent calls don't ask Ollama for a Claude model name)
- `CLAUDE_CODE_ATTRIBUTION_HEADER=0`, `CLAUDE_CODE_AUTO_MODE_SERVER=0`, `CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY=1`, `CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST=1`, `CLAUDE_CODE_TOTAL_TOKENS_REMINDER=off`
- set to empty: `CLAUDE_CODE_USE_ANTHROPIC_AWS`, `CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD`, `CLAUDE_CODE_USE_BEDROCK`, `CLAUDE_CODE_USE_FOUNDRY`, `CLAUDE_CODE_USE_GATEWAY`, `CLAUDE_CODE_USE_MANTLE`, `CLAUDE_CODE_USE_VERTEX`
- args: only `--model <m>` (Kronloop's own args stay as for a subscription run).

Kronloop adds `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` (anti-goal: no traffic to Anthropic). Keep the list in one constant with a comment naming the Ollama version it was copied from.

`ollama launch` writes `~/.ollama/config.json` (`integrations.claude.models`), one more reason Kronloop sets the env itself.

**Step 0 real run (2026-11-28 11:38–11:49, Jace's go; scratch `CLAUDE_CONFIG_DIR`, scratch folder, Claude Code 2.1.332, Ollama 0.40.17):**
- A user `settings.json` with `env.ANTHROPIC_BASE_URL=http://127.0.0.1:9` and an `apiKeyHelper` did **not** redirect the run: requests reached Ollama, the helper was never called (with the Ollama vars in both the process env and `--settings` `env`, `--setting-sources user`).
- With a 40 960-token context copy of `bonsai-2:9b`: the PreToolUse hook fired with the Bash command, the box blocked `touch ~/…` (no file outside) and allowed `touch ./inside.txt`. The run then hit the 7-min test timeout (slow on this laptop).
- **Models fail for model reasons, not Kronloop's:** stock `bonsai-2:9b` → Ollama 400 "prompt is longer than the context length currently available"; `Qwen3.8-4b` (40k copy) → Ollama 500, its chat template rejects Claude Code's system messages. So health/editor can't promise a model works; a failed local run shows Ollama's error text in the run log (already the case). Jace, 2026-11-28: "ollama wont run here with claude, we can test that later" — no further local-model testing in this build.
- `--setting-sources ""` is not needed for local runs (apiKeyHelper can't redirect).

These vars are set in both env modes (inherited and clean). In clean mode they are the only Anthropic vars passed. In inherited mode they override any `ANTHROPIC_*` the user's environment has. A subscription run unsets nothing new (unchanged goldens).

Ask-first, Boxed and the memory runs (sleep, priming, `memory test`) all build their command through the same invocation code, so they get the same env; tests prove it for one job run, one sleep and one boxed run.

### 4.3 Codex behind the `codex` feature

- `kronloop-core` gets feature `codex`; `kronloop-run`, `kronloopctl`, `src-tauri` forward it (`codex = ["kronloop-core/codex"]`). Default features don't include it; `release.yml` and the preview never turn it on.
- Behind `#[cfg(feature = "codex")]`: the Codex invocation branches (`--oss`, `--profile`, read-only fallback), Codex health probe and segments, `codex_profile` handling in the CLI and Tauri commands, `LocalProvider::Lmstudio`, Codex-only tests and the `fake-codex` fixture's tests.
- `RuntimeKind::Codex` stays in the enum in all builds so old rows parse (§4.5); without the feature every entry point treats it as unsupported.
- CI (`ci.yml`): one extra step `cargo test --workspace --features codex` (or per crate, if the workspace form doesn't forward), so the kept code keeps compiling and passing.
- Frontend: no build flag. The backend reports the runtimes this build supports (part of the health or a small `runtimes_available` command); the UI shows Codex options only when the list has Codex. Release builds never do, so the editor shows only Claude Code.

### 4.4 Gemini removed

Delete: `RuntimeKind::Gemini` as a selectable kind, Gemini invocation (`--yolo` etc.), Gemini health probe and segments, `gemini_path`/`gemini_auth`, `tests/fixtures/fake-gemini/`, Gemini tests, UI labels and help lines (Editor skip text), CLI `--runtime gemini`, README/release notes/`tauri.conf.json` descriptions. Keep only the reader in §4.5.

### 4.5 Old rows (A13: stop and say why, never switch)

- Stored `kind` `gemini`, `codex` (without the feature), or `local_provider` `lmstudio` (without the feature) still load. Serde reads unknown or disabled kinds into an "unsupported" state (e.g. `RuntimeKind::Unsupported(String)` / a `#[serde(other)]` variant); `jobs list`, `kronbot show`, the app's job list and the editor must not crash.
- Runner: refuses to start the CLI. Disposition `probe_failed`, detail `runtime_unsupported: gemini` (same pattern as Boxed's `box_unavailable`; no new disposition, no table rebuild).
- Health: an Error segment per unsupported runtime, naming the jobs/bots: "Gemini is no longer supported" / "Codex is not available in this build". Hint: "Open the job and choose Claude Code."
- Editor: an unsupported job opens with a notice ("This job ran on Gemini, which Kronloop no longer supports. Choose Claude Code to run it again.") and the runtime control showing no selection; saving requires a choice. The notice says what happens, it doesn't pick for the user.
- CLI: `--runtime gemini` → error "Gemini is no longer supported"; `--runtime codex` without the feature → "Codex is not available in this build"; `--local-provider lmstudio` → "LM Studio is not supported; use ollama". Validation exit code as today (64).
- Kronbot default runtime unsupported → its jobs that inherit it are unsupported too (same refusal), and the bot's Advanced settings show the notice.
- No migration rewrites rows.

### 4.6 Health for local runs

When any job or bot uses a local spec: `GET http://127.0.0.1:11434/api/tags` (short timeout).
- Not reachable → Error "Ollama is not running", hint "Start Ollama (`ollama serve`)".
- Reachable, a used model missing → Error "Ollama: <model> is not installed", hint "`ollama pull <model>`".
- All present → Ok "Ollama".
The `claude` CLI segment stays (local runs need it too). The editor's existing `ollamaDown` warning keeps working off this segment.

### 4.7 Editor and CLI surfaces

- Editor "Runs on" → **Claude Code** with a two-way choice: **Subscription** (default) / **Local model (Ollama)**. With Local, the Model field becomes required and offers the installed Ollama models (from the same `/api/tags` call) with typed entry allowed. One help line under Local: "Uses a model on this computer through Ollama. Small models often fail at agent work; pick one with tool use." Same control in the Kronbot's Advanced settings.
- Permissions (Boxed / Full / Tools / Skip) apply unchanged to local runs. The Codex/Gemini read-only callout and the per-runtime skip/tool texts go away in release builds.
- CLI: `--runtime claude` only (plus `codex` with the feature); `--local-provider ollama|none` now works with Claude; `--codex-profile` exists only with the feature. Example in README: `kronloopctl job update inbox --local-provider ollama --model qwen3:4b`.
- `job get` / `kronbot show` text output show "Claude Code (subscription)" or "Claude Code · Ollama · <model>".

### 4.8 Docs

README (runtimes paragraph, CLI flags), `release.yml` notes, `tauri.conf.json` descriptions, and the chat spec's runtime columns (`specs/2026-11-27-kronbot-chat-design.md`) say: Claude Code on your subscription, or a local model through Ollama. Older specs and plans stay untouched (history).

### 4.9 Settled after the builder check (coordinator calls)

**Keeping a local run off Anthropic (both env modes).**
- The env builder takes the whole `RuntimeSpec` (+ model), not just a `RuntimeKind`.
- For a local spec it **removes** from the child env: `CLAUDE_CODE_OAUTH_TOKEN`, `ANTHROPIC_MODEL`, `ANTHROPIC_SMALL_FAST_MODEL`, `ANTHROPIC_CUSTOM_HEADERS`, every other `ANTHROPIC_*`, and every `CLAUDE_CODE_USE_*` not in the §4.2 list. Then it sets the §4.2 list.
- `CLAUDE_CONFIG_DIR` stays (clean mode keeps it as today), so Claude keeps its normal config folder; `ANTHROPIC_AUTH_TOKEN` + `ANTHROPIC_BASE_URL` take precedence over the stored login.
- §7's "exactly the env" means: the §4.2 vars have exactly those values, and none of the removed vars is present; other host vars in inherited mode pass as today.
- The job's own `env` can't override the reserved names: saving a local job whose env sets any §4.2 or removed name is a validation error (`field: "env"`), and the runner applies the reserved set after the job env as a second guard.
- User settings files: a local run always passes `--settings` with an `env` block holding the same §4.2 vars (flag settings beat `~/.claude/settings.json`), whether or not the run is ask-first, boxed or pinned. Pinning rules don't change. Step 0's real run also checks that an `env.ANTHROPIC_BASE_URL` and an `apiKeyHelper` in a scratch user settings file can't redirect a local run; if `apiKeyHelper` can, local runs pass `--setting-sources ""` (and refuse if that can't be combined with ask-first's need for user hooks — then bring it to Jace).

**Memory runs (sleep, priming, `memory test`)** keep using the bot's `default_runtime` (unchanged rule).
- A bot with a local default spec requires `default_model`.
- For such a bot, `consolidation_model` must be empty (then `default_model` is used) or an Ollama model name; the sleep settings UI offers the same Ollama model list.
- For a subscription bot it keeps today's rule. So a subscription bot whose jobs are local still does its memory runs on the subscription (expected; noted for Jace).
- `consolidation_runtime` is not used by any code today; leave it unused, but it must parse old values (`gemini`, `codex`) without failing (§4.5 reader).

**Null under a local bot.**
- `null` keeps meaning "same as the Kronbot".
- Picking **Subscription** in the editor writes `{"kind":"claude"}` explicitly; picking **Local** writes the local spec. With a bot attached, the control shows a third state "Same as Kronbot (<label>)", the existing "Use Kronbot runtime" button.
- CLI: `--local-provider none` = explicit subscription (`{"kind":"claude"}`); `--runtime inherit` (existing clear behaviour, keep its current spelling if one exists) = `null`.

**Step 0 values** are constants (captured; nothing model-dependent like context size), so a fixed table.

**Health for Ollama-only users.**
- When every used spec is local, the Claude segment checks only that the `claude` CLI is found (Ok "Claude Code"), not its sign-in.
- The Ollama segment moves off `RuntimeKind::Codex` to the local spec, becomes Error as in §4.6, and keeps "Ollama" in its label so the editor's `ollamaDown` check keeps working (or the check moves to a field; builder's choice, one place).

## 5. Calls made (approved by Jace 2026-11-28 unless marked)

1. Ollama is a choice inside Claude Code, not its own runtime kind (approved).
2. Kronloop sets the Ollama env itself instead of calling `ollama launch` (approved): same hook, box and settings path, and no Ollama config writes.
3. LM Studio dropped from the non-Codex build (approved).
4. Health checks Ollama is running and the model is installed (approved).
5. Coordinator calls (not yet seen by Jace): old rows refuse via `probe_failed` + `runtime_unsupported` detail; no migration; `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` on local runs; model required for local specs; inheritance matches kind + provider; fixed host `127.0.0.1:11434`; the editor help line text; everything in §4.9.

## 6. Left to the builder

Exact serde shape for unsupported kinds; how the feature flag is threaded per crate; whether the runtimes list rides on health or its own command; test layout; wording of CLI errors beyond the lines above.

## 7. Done means

- Default build: no code path can select, save or run Codex or Gemini (tests per entry point: CLI add/update, Tauri commands, runner, sleep/priming/test runs, editor).
- Old `gemini`, `codex`, `lmstudio` rows load, refuse to run with `runtime_unsupported`, show in health and the editor.
- A local job's child gets exactly the env in §4.2 in both env modes; a subscription job's args and env are unchanged (goldens green).
- Local runs keep the ask-first hook and the box (tests on the built settings JSON for a local boxed job).
- `cargo test --workspace` green with and without `--features codex`; clippy `-D warnings` both ways; typecheck; vitest.
- No `gemini` left in code outside the old-row reader and its tests (`git grep -i gemini`).
