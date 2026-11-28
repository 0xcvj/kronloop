# Claude Code only (subscription or Ollama) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Release builds run jobs and Kronbots only on Claude Code (subscription) or Claude Code on a local Ollama model; Codex stays in the tree behind an off-by-default `codex` cargo feature; Gemini is removed; old Codex/Gemini/LM Studio rows load and refuse to run, saying why.

**Architecture:** The runtime type in `kronloop-core` learns a local Claude spec and a "retired" kind; a new `ollama` module owns the Ollama env list, the reserved variable names and the model list call. The env builder and the three invocation builders take the whole spec, so every run path (jobs, layout 2, sleep/priming/test) gets the same env and `--settings` env block. Runner, health, CLI, Tauri and the editor read the same support check.

**Tech Stack:** Rust (workspace: `kronloop-core`, `kronloop-run`, `kronloopctl`, `kronloop-scheduler`, `src-tauri`), sqlx/SQLite, tokio, Tauri 2, React + TypeScript, vitest.

**Spec:** `docs/superpowers/specs/2026-11-28-kronbot-claude-ollama-design.md` (read it whole; §4.2 and §4.9 hold the exact env rules).

## Global Constraints

- Work only on lane branches from `feat/kronbot-memory`; commit locally; never push, never touch `main`.
- Never run plain `pnpm tauri dev`, the installed app, `systemctl --user` on real units, or the real `~/.local/share/kronloop` data. No real `claude` or `ollama` calls in tests (fakes only).
- Quick tests only: run the test groups named in your task by filter, plus `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`. No full `cargo test --workspace` (needs Jace's go).
- With `--features codex` the kept Codex code must still compile and its tests pass: every Rust task also runs its filters once with `--features codex`.
- `OLLAMA_BASE_URL = "http://127.0.0.1:11434"` (fixed; no other host).
- Local env (spec §4.2, copied from Ollama 0.40.17), `<m>` = effective model: `ANTHROPIC_BASE_URL=http://127.0.0.1:11434`, `ANTHROPIC_AUTH_TOKEN=ollama`, `ANTHROPIC_API_KEY=` (empty), `ANTHROPIC_DEFAULT_OPUS_MODEL=<m>`, `ANTHROPIC_DEFAULT_SONNET_MODEL=<m>`, `ANTHROPIC_DEFAULT_HAIKU_MODEL=<m>`, `CLAUDE_CODE_SUBAGENT_MODEL=<m>`, `CLAUDE_CODE_ATTRIBUTION_HEADER=0`, `CLAUDE_CODE_AUTO_MODE_SERVER=0`, `CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY=1`, `CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST=1`, `CLAUDE_CODE_TOTAL_TOKENS_REMINDER=off`, empty `CLAUDE_CODE_USE_ANTHROPIC_AWS`, `CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD`, `CLAUDE_CODE_USE_BEDROCK`, `CLAUDE_CODE_USE_FOUNDRY`, `CLAUDE_CODE_USE_GATEWAY`, `CLAUDE_CODE_USE_MANTLE`, `CLAUDE_CODE_USE_VERTEX`, plus Kronloop's `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1`.
- A subscription run's args and env stay byte-identical to today (goldens in `crates/kronloop-core/tests/golden*` untouched and green).
- Exact user-facing lines: "Gemini is no longer supported" · "Codex is not available in this build" · "LM Studio is not supported; use ollama" · "This runtime is not supported" · health hint "Open the job and choose Claude Code." · "Ollama is not running" / hint "Start Ollama (`ollama serve`)" · "Ollama: <model> is not installed" / hint "`ollama pull <model>`" · "A local model needs a model name" · editor help "Uses a model on this computer through Ollama. Small models often fail at agent work; pick one with tool use." · editor notice "This job ran on Gemini, which Kronloop no longer supports. Choose Claude Code to run it again." (Codex: "This job ran on Codex, which this build of Kronloop doesn't include. Choose Claude Code to run it again.").
- UI copy never uses the word "sandbox" (existing copy rule).
- Validation errors keep exit code 64 in `kronloopctl`.

## Review Focus

1. A Kronbot row whose `default_runtime` is `{"kind":"gemini"}` with a job that inherits it (`runtime` null): job list, `kronbot show` and the editor load; the run is refused with `runtime_unsupported: gemini`. → Task 1 (load), Task 2 (refuse).
2. Inherited env mode on a host with `ANTHROPIC_BASE_URL=https://api.anthropic.com`, `ANTHROPIC_MODEL=opus`, `CLAUDE_CODE_OAUTH_TOKEN=x`, `CLAUDE_CODE_USE_BEDROCK=1`: a local run's child env has the Ollama URL, no token, no `ANTHROPIC_MODEL`, Bedrock empty. → Task 1.
3. A local job row (saved before this change) whose `env` sets `ANTHROPIC_BASE_URL`: saving it again is refused (`field: "env"`), and if it runs anyway the child still gets the Ollama URL. → Task 1.
4. A job under a local Kronbot with `runtime = {"kind":"claude"}` runs on the subscription (no Ollama env, no bot model); with `runtime = null` it runs local with the bot's model. → Task 2.
5. Ollama answers `/api/tags` with a malformed or 1 MB body: health shows an Error "Ollama: could not read the model list" and the model list command returns an error, no panic, no hang past the 2 s timeout. → Task 1 (`list_models`), Task 3 (segment).

---

### Task 1: Core: runtime support, `ollama` module, env builder, save validation, `codex` feature

**Files:**
- Modify: `crates/kronloop-core/Cargo.toml`, `crates/kronloop-run/Cargo.toml`, `crates/kronloopctl/Cargo.toml`, `src-tauri/Cargo.toml` (feature `codex`)
- Modify: `crates/kronloop-core/src/runtime.rs`
- Create: `crates/kronloop-core/src/ollama.rs` (+ `pub mod ollama;` in `lib.rs`)
- Modify: `crates/kronloop-core/src/env_mode.rs`
- Modify: `crates/kronloop-core/src/db.rs` (job create/update validation, `job_runtime_kind`), `crates/kronloop-core/src/kronbot/repo.rs` (bot validation)
- Modify: every caller of `child_env` (`crates/kronloop-run/src/main.rs:543`, `crates/kronloop-run/src/consolidate.rs:243`, any other the compiler finds) to the new signature, passing `&RuntimeSpec::claude()` and `None` for now where Task 2 supplies the real values; mark each with `// Task 2: real spec`.
- Modify: `.github/workflows/ci.yml` (one step after "Test (run — Linux only)": `cargo nextest run -p kronloop-core -p kronloop-run --features codex`, Linux only)
- Delete: `tests/fixtures/fake-gemini/`
- Test: unit tests in the same files

**Interfaces:**
- Produces (in `kronloop_core::runtime`):
  - `pub enum RuntimeKind { Claude, Codex, Retired(RetiredRuntime) }` (`Copy`, `PartialEq`, `Eq`, `Debug`), manual `Serialize`/`Deserialize` as lowercase strings: `"claude"`, `"codex"`, `"gemini"` ↔ `Retired(Gemini)`, any other string ↔ `Retired(Unknown)` (serialises back as `"unknown"`). `Codex` exists in every build so old rows parse.
  - `pub enum RetiredRuntime { Gemini, Unknown }` (`Copy`, `PartialEq`, `Eq`, `Debug`).
  - `LocalProvider { Ollama, Lmstudio }` unchanged in shape (`Lmstudio` must still parse).
  - `impl RuntimeSpec { pub fn claude() -> Self; pub fn ollama() -> Self; pub fn is_local(&self) -> bool }` (`is_local` = kind `Claude` and `local_provider == Some(Ollama)`).
  - `pub struct Unsupported { pub detail: &'static str, pub message: &'static str }` with `detail` ∈ `"gemini" | "codex" | "lmstudio" | "unknown"` and `message` the exact line from Global Constraints.
  - `pub fn runtime_support(spec: &RuntimeSpec) -> Result<(), Unsupported>`: `Retired(Gemini)` → gemini; `Retired(Unknown)` → unknown; `Codex` without `cfg(feature = "codex")` → codex; `Lmstudio` without the feature, or on a non-Codex kind → lmstudio.
  - `pub fn same_runtime(a: &RuntimeSpec, b: &RuntimeSpec) -> bool` (kind and `local_provider` equal).
  - `pub fn supported_runtimes() -> &'static [&'static str]` → `["claude"]`, or `["claude", "codex"]` with the feature.
  - `validate_runtime(spec)` now: `runtime_support` error → `CoreError::Validation { field: "runtime", message }`; `codex_profile` only on Codex; `local_provider: Ollama` allowed on Claude (and Codex with the feature).
  - `pub fn validate_local_model(spec: &RuntimeSpec, model: Option<&str>) -> CoreResult<()>`: local spec and `model` empty/None → `Validation { field: "model", message: "A local model needs a model name" }`.
- Produces (in `kronloop_core::ollama`):
  - `pub const OLLAMA_BASE_URL: &str = "http://127.0.0.1:11434";`
  - `pub fn local_env(model: &str) -> Vec<(&'static str, String)>`: exactly the Global Constraints list, in that order (comment: copied from Ollama 0.40.17 `ollama launch claude`, 2026-11-28).
  - `pub fn is_reserved_for_local(name: &str) -> bool`: true for every `local_env` name, every `ANTHROPIC_*`, every `CLAUDE_CODE_USE_*`, and `CLAUDE_CODE_OAUTH_TOKEN`. False for `CLAUDE_CONFIG_DIR`.
  - `pub fn settings_env(model: &str) -> serde_json::Map<String, serde_json::Value>`: `local_env` as a JSON object (for `--settings`).
  - `pub enum OllamaError { NotRunning, BadResponse(String) }` and `pub async fn list_models(timeout: std::time::Duration) -> Result<Vec<String>, OllamaError>`: `GET /api/tags` over a plain `tokio::net::TcpStream` HTTP/1.0 request like `health.rs::probe_ollama` (no new HTTP dependency), body read capped at 256 KiB, parse `{"models":[{"name":…}]}`, sorted names. Connection refused/timeout → `NotRunning`; non-200, over cap, or bad JSON → `BadResponse`. Host/port overridable only in tests (`pub(crate)` helper taking an address).
- Produces (in `kronloop_core::env_mode`):
  - `pub fn child_env(mode: EnvMode, host: &BTreeMap<String,String>, spec: &RuntimeSpec, model: Option<&str>, job_env: Option<&BTreeMap<String,String>>) -> BTreeMap<String,String>`.
  - Subscription spec: today's behaviour exactly (Claude sign-in vars in clean mode). Codex sign-in vars only with the feature. Gemini gone.
  - Local spec (`spec.is_local()`): inherit mode copies host minus `is_reserved_for_local` names; clean mode keeps the allowlist + `CLAUDE_CONFIG_DIR` (not `ANTHROPIC_API_KEY`, not `CLAUDE_CODE_OAUTH_TOKEN`); then `job_env` minus reserved names; then `local_env(model)` last. `model` None on a local spec → treat as `""` (save validation prevents it).
- Produces (validation on save, `db.rs` create/update job and `repo.rs` create/update bot):
  - Effective spec of a job via `effective_runtime_of`; `validate_runtime` on the job's own spec and the bot's default spec.
  - Job: local effective spec needs `job.model`, or the bot's `default_model` when `same_runtime(bot spec, job spec)` → else `validate_local_model` error.
  - Bot: local `default_runtime` needs `default_model`.
  - Job with a local effective spec and an `env` key where `is_reserved_for_local` → `Validation { field: "env", message: "<KEY> is set by Kronloop for local models" }`.
  - `job_runtime_kind` callers (ask-first/boxed "Claude only" checks at `db.rs:137,144`) keep treating local Claude as Claude.

- [ ] **Step 1: Write failing tests** (in `runtime.rs`, `ollama.rs`, `env_mode.rs`, `db.rs`, `repo.rs` test modules):
  - `retired_kinds_parse_and_roundtrip`: `{"kind":"gemini"}` → `Retired(Gemini)`, serialises back to `"gemini"`; `{"kind":"foo"}` → `Retired(Unknown)`; `{"kind":"codex","local_provider":"lmstudio"}` parses.
  - `support_check`: gemini → `detail == "gemini"`, message "Gemini is no longer supported"; `#[cfg(not(feature="codex"))]` codex → "Codex is not available in this build"; claude+lmstudio → "LM Studio is not supported; use ollama"; `RuntimeSpec::ollama()` and `RuntimeSpec::claude()` → Ok.
  - `local_needs_model`: `validate_local_model(&RuntimeSpec::ollama(), None)` and `Some("")` → field `model`; `Some("qwen3:4b")` → Ok.
  - `local_env_exact`: `local_env("m")` equals the Global Constraints list (names, values, order).
  - `reserved_names`: true for `ANTHROPIC_MODEL`, `ANTHROPIC_CUSTOM_HEADERS`, `CLAUDE_CODE_USE_BEDROCK`, `CLAUDE_CODE_OAUTH_TOKEN`, `CLAUDE_CODE_SUBAGENT_MODEL`; false for `CLAUDE_CONFIG_DIR`, `HOME`.
  - `list_models_*` against a local `TcpListener` test server: good body → sorted names; refused port → `NotRunning`; `HTTP/1.0 500` → `BadResponse`; `{"models":` truncated → `BadResponse`; 1 MiB body → `BadResponse` within the timeout (Review Focus 5).
  - `local_env_inherit_strips_anthropic` (Review Focus 2): host has `ANTHROPIC_BASE_URL=https://api.anthropic.com`, `ANTHROPIC_MODEL=opus`, `CLAUDE_CODE_OAUTH_TOKEN=x`, `CLAUDE_CODE_USE_BEDROCK=1`, `CLAUDE_CONFIG_DIR=/c`, `HOME=/h` → out has `ANTHROPIC_BASE_URL=http://127.0.0.1:11434`, no `ANTHROPIC_MODEL`, no `CLAUDE_CODE_OAUTH_TOKEN`, `CLAUDE_CODE_USE_BEDROCK=""`, `CLAUDE_CONFIG_DIR=/c`, `HOME=/h`.
  - `local_env_clean_keeps_config_dir_only`: same host, clean mode → `CLAUDE_CONFIG_DIR` kept, no `ANTHROPIC_API_KEY` value other than `""`, no OAuth token, `DBUS_SESSION_BUS_ADDRESS=disabled:`.
  - `local_env_job_env_cannot_override` (Review Focus 3, runtime half): job env `ANTHROPIC_BASE_URL=http://evil`, `FOO=1` → out URL is Ollama's, `FOO=1`.
  - `subscription_env_unchanged`: today's `child_env` tests pass with `&RuntimeSpec::claude()`.
  - `db.rs`: `save_local_job_without_model_refused`, `save_local_job_with_bot_model_ok` (bot local + `default_model`), `save_job_bot_claude_model_not_used_for_local` (bot subscription with `default_model="sonnet"`, job local, no model → refused), `save_local_job_reserved_env_refused` (field `env`), `save_gemini_job_refused` (field `runtime`, "Gemini is no longer supported"), `list_jobs_with_retired_rows_loads` (raw SQL insert of a job with `{"kind":"gemini"}` and a bot with `default_runtime` `{"kind":"gemini"}` + an inheriting job; `list_jobs` and `get_kronbot` succeed — Review Focus 1, load half).
  - `repo.rs`: `local_bot_needs_default_model`.
- [ ] **Step 2: Run them, expect failures:** `cargo nextest run -p kronloop-core -E 'test(/runtime::|ollama::|env_mode::|local|retired|gemini/)'` → FAIL (missing items).
- [ ] **Step 3: Implement** the Interfaces above. Remove Gemini code from `runtime.rs`, `env_mode.rs`, `db.rs`/`repo.rs` tests (rewrite the Gemini-based validation tests as retired-row tests). Put Codex-only code (Codex sign-in vars, `codex_profile` acceptance, Lmstudio acceptance) behind `#[cfg(feature = "codex")]`; tests that need Codex as supported get `#[cfg(feature = "codex")]`. Add `codex = []` to core and `codex = ["kronloop-core/codex"]` to the other crates; no crate lists it in `default`. Adjust `child_env` callers as listed under Files.
- [ ] **Step 4: Run checks:** the Step 2 filter → PASS; same with `--features codex` → PASS; `cargo nextest run -p kronloop-core -E 'test(golden)'` → PASS; `cargo build -p kronloop-run -p kronloopctl` OK; fmt + clippy clean (also `cargo clippy --workspace --all-targets --features codex -- -D warnings`).
- [ ] **Step 5: Commit:** `git commit -m "feat(kronbot): runtime support check, ollama env, codex feature, gemini removed (core)"`

### Task 2: Invocation, runner and memory runs

**Files:**
- Modify: `crates/kronloop-core/src/kronbot/invocation.rs` (all three builders, `effective_runtime_for_bot`, tests)
- Modify: `crates/kronloop-run/src/main.rs` (refusal + real spec into `child_env`), `crates/kronloop-run/src/consolidate.rs`, `crates/kronloopctl/src/commands/memory_test.rs` (refusal + env for upkeep runs; find any other `build_upkeep_invocation*` caller)
- Modify: `crates/kronloop-core/src/memory/trust.rs`, `crates/kronloop-core/src/memory/sleep/checks.rs`, `crates/kronloop-core/src/schema.rs`, `crates/kronloop-core/src/ask/store.rs` (match arms for `Retired`)
- Modify: `crates/kronloop-run/tests/fake_cli_fixtures.rs`, `integration.rs`, `memory_layout2.rs` (Gemini tests removed; Codex tests `#[cfg(feature = "codex")]`)
- Test: `invocation.rs` tests, `crates/kronloop-run/tests/integration.rs`, `crates/kronloop-run/tests/sleep.rs`

**Interfaces:**
- Consumes: Task 1's `RuntimeSpec::{claude, ollama, is_local}`, `same_runtime`, `runtime_support`, `Unsupported`, `ollama::settings_env`, new `child_env`.
- Produces:
  - `Invocation` gains `pub spec: RuntimeSpec` (effective) and `pub model: Option<String>` (effective model passed to the CLI). `runtime: RuntimeKind` stays (= `spec.kind`).
  - Model inheritance in all three builders uses `same_runtime(bot spec, effective spec)` instead of comparing kinds (also for the `--agents` default-model strip).
  - `pub fn merge_settings_env(args: &mut Vec<String>, env: serde_json::Map<String, serde_json::Value>)` in `invocation.rs`: if `args` holds `--settings <json>`, add/overwrite its `"env"` object keys; otherwise append `--settings` with `{"env": …}`. Exactly one `--settings` afterwards.
  - Every builder, for a local spec: Claude args as for subscription (same `--model <m>`), then `merge_settings_env(&mut args, ollama::settings_env(m))`. Subscription: no change.
  - Codex branches (`exec`, `--oss`, `--profile`, `-s`, `--add-dir`, stdin prompt, read-only fallback) behind `#[cfg(feature = "codex")]`; Gemini branches deleted. Without the feature a `Codex`/`Retired` spec builds the Claude-shaped invocation but is never started (the runner refuses first).
  - Runner (`main.rs`), before the boxed check: `if let Err(u) = runtime_support(&invocation.spec)` → `record_deferred_run(..., Disposition::ProbeFailed, &format!("runtime_unsupported: {}", u.detail))`, log line `u.message`, return `Ok(0)`; same shape as the `box_probe` refusal at `main.rs:423`. Upkeep runs (consolidate, due/priming, `memory test`) do the same check on their invocation and refuse the same way (CLI: print `u.message`, exit 64).
  - All `child_env` calls pass `&invocation.spec, invocation.model.as_deref()`.
  - Upkeep model for a local bot: `consolidation_model` if set, else `default_model` (no writer for `consolidation_model` exists today, so no new validation).
  - `memory/trust.rs`, `sleep/checks.rs`: `Codex` and `Retired(_)` are never clean (as Codex/Gemini today); local Claude counts as Claude.

- [ ] **Step 1: Write failing tests:**
  - `invocation.rs`: `local_job_has_settings_env` (job `RuntimeSpec::ollama()`, model `qwen3:4b` → args contain `--model qwen3:4b` and one `--settings` whose `env` equals `settings_env("qwen3:4b")`); `local_ask_first_merges_into_one_settings` (ask-first + boxed local job → one `--settings`, it has `hooks`, `sandbox`, `disableAllHooks:false` and `env`); `local_layout2_and_upkeep_have_settings_env` (layout 2 run and `UpkeepKind::Sleep` for a local bot → `env` present, `--setting-sources ""` unchanged when pinned); `subscription_args_unchanged` (existing goldens); `claude_job_under_local_bot_is_subscription` (Review Focus 4: bot local + `default_model="qwen3:4b"`, job runtime `{"kind":"claude"}` → no `--settings` env, no `--model qwen3:4b`; job runtime null → local, `--model qwen3:4b`); `bot_model_not_used_across_local_and_subscription`.
  - `crates/kronloop-run/tests/integration.rs`: `gemini_job_refused_runtime_unsupported` (Review Focus 1, refuse half: row `{"kind":"gemini"}` → run row disposition `probe_failed`, detail `runtime_unsupported: gemini`, log line "Gemini is no longer supported", fake claude never started); `inherited_gemini_bot_job_refused`; `#[cfg(not(feature="codex"))] codex_job_refused`; `local_job_child_env` (fake claude prints env → contains `ANTHROPIC_BASE_URL=http://127.0.0.1:11434` and `CLAUDE_CODE_SUBAGENT_MODEL=qwen3:4b`, lacks host `CLAUDE_CODE_OAUTH_TOKEN`); `local_job_reserved_env_still_overridden` (Review Focus 3, runner half: row inserted by SQL with job env `ANTHROPIC_BASE_URL=http://evil` → child sees Ollama's URL).
  - `crates/kronloop-run/tests/sleep.rs`: `local_bot_sleep_env` (sleep run for a local bot → fake CLI sees the Ollama env and `--model` = bot model); `gemini_bot_sleep_refused`.
- [ ] **Step 2: Run, expect failures:** `cargo nextest run -p kronloop-core -E 'test(/invocation::/)'` and `cargo nextest run -p kronloop-run --test integration --test sleep -E 'test(/local|gemini|codex_job|unsupported/)'` → FAIL. (Build `cargo build -p kronloop-run` first, see handoff confusions.)
- [ ] **Step 3: Implement** the Interfaces. Remove the `// Task 2: real spec` markers from Task 1.
- [ ] **Step 4: Run checks:** both Step 2 filters → PASS; `-p kronloop-run --test ask_first --test memory_layout2 --test integration` → PASS (the known flake `concurrent_second_run_exits_5` may need one rerun alone); `-p kronloopctl --test memory_cli` → PASS; golden filter → PASS; the same filters with `--features codex` → PASS; fmt + clippy both ways.
- [ ] **Step 5: Commit:** `git commit -m "feat(kronbot): local runs get ollama env everywhere, unsupported runtimes refused"`

### Task 3: Health

**Files:**
- Modify: `crates/kronloop-core/src/health.rs` (inputs, probes, segments, tests)
- Modify: `src-tauri/src/commands/system.rs` or wherever `health_check` builds the report (only if field names change)

**Interfaces:**
- Consumes: Task 1's `runtime_support`, `RuntimeSpec::is_local`, `ollama::{list_models, OllamaError}`.
- Produces:
  - Inputs: `gemini_path`, `gemini_auth` removed; `codex_path`, `codex_auth` and the Codex probe/segments behind `#[cfg(feature = "codex")]`; `ollama_up: ProbeResult<bool>` replaced by `ollama_models: Option<Result<Vec<String>, OllamaError>>` (None when no used spec is local; probed with `list_models(Duration::from_secs(2))`); `used_local_models: Vec<String>` (effective models of local jobs and bots, deduped); `unsupported: Vec<(Unsupported, Vec<String>)>` (each detail with the job/bot names using it).
  - Segments (`RuntimeHealth.kind` stays a string for the UI; local segments use kind `"claude"`):
    - Not running → Error "Ollama is not running", detail "Start Ollama (`ollama serve`)".
    - `BadResponse` → Error "Ollama: could not read the model list", detail = the error text.
    - A used model missing → Error "Ollama: <model> is not installed", detail "`ollama pull <model>`" (one segment per missing model). Match on exact name, and on `<model>:latest` when the used name has no tag.
    - All present → Ok "Ollama".
    - Each unsupported entry → Error with `message` as label, detail "Used by <names>. Open the job and choose Claude Code."
  - Claude segment: when every used spec is local, only `claude` found/not found is checked (Ok "Claude Code"), not sign-in.

- [ ] **Step 1: Write failing tests** in `health.rs`: `ollama_not_running_is_error`, `ollama_bad_list_is_error` (Review Focus 5), `ollama_missing_model_is_error_with_pull_hint`, `ollama_latest_tag_matches`, `ollama_all_present_ok`, `unsupported_runtime_segment_names_jobs` (gemini, two job names), `claude_signin_skipped_when_all_local`, `claude_signin_checked_when_any_subscription`, and that labels for Ollama segments contain "Ollama" (the editor's `ollamaDown` check matches on it).
- [ ] **Step 2: Run, expect failures:** `cargo nextest run -p kronloop-core -E 'test(/health::/)'` → FAIL.
- [ ] **Step 3: Implement** the Interfaces; delete Gemini health tests, gate Codex ones.
- [ ] **Step 4: Run checks:** `-E 'test(/health::/)'` → PASS, also with `--features codex`; `cargo nextest run -p kronloop --lib` filter `commands::` if `src-tauri` changed; fmt + clippy both ways.
- [ ] **Step 5: Commit:** `git commit -m "feat(kronbot): health checks ollama models and names unsupported runtimes"`

### Task 4: CLI, Tauri commands, docs

**Files:**
- Modify: `crates/kronloopctl/src/cli.rs:150-158`, `src/commands/job_add.rs`, `job_update.rs`, `kronbot_settings.rs`, `kronbot_update.rs`, the text output of `job get` and `kronbot show`
- Modify: `src-tauri/src/commands/kronbots.rs`, `src-tauri/src/commands/jobs.rs` (validation passes through Task 1; fix tests), Create: `src-tauri/src/commands/runtimes.rs` (+ register in `mod.rs` and the invoke handler)
- Modify: `README.md` (runtimes paragraph, CLI flags lines 31, 35, 106–111), `.github/workflows/release.yml:137,145`, `src-tauri/tauri.conf.json:32-33`, `docs/superpowers/specs/2026-11-27-kronbot-chat-design.md` (runtime columns/lines only)
- Test: `crates/kronloopctl/tests/kronbot.rs`, `job_update.rs`, `job_add.rs` (new cases), `src-tauri` command tests

**Interfaces:**
- Consumes: Task 1 (`validate_runtime`, `validate_local_model`, `supported_runtimes`, `ollama::list_models`).
- Produces:
  - CLI: `--runtime` value parser = `supported_runtimes()` plus `"gemini"`, so `--runtime gemini` gives "Gemini is no longer supported" and `--runtime codex` without the feature gives "Codex is not available in this build" (exit 64), not clap's generic error. `--local-provider ollama|none` works with Claude (`ollama` → `RuntimeSpec::ollama()`, `none` → explicit `RuntimeSpec::claude()`); `lmstudio` → "LM Studio is not supported; use ollama" (accepted only with the feature on a Codex runtime). `--codex-profile` exists only with the feature. Existing clear-to-inherit behaviour keeps its current spelling (check `job_update.rs:160-170`; do not add a new flag if one exists, otherwise add `--runtime inherit` → `null`).
  - Text output: "Claude Code (subscription)" or "Claude Code · Ollama · <model>"; retired rows show the `Unsupported.message`.
  - Tauri: `#[tauri::command] async fn supported_runtimes() -> Vec<String>` and `#[tauri::command] async fn ollama_models() -> Result<Vec<String>, String>` (`list_models(2 s)`; `NotRunning` → `"Ollama is not running"`).
  - Docs say: Claude Code on your subscription, or a local model through Ollama; example `kronloopctl job update inbox --local-provider ollama --model qwen3:4b`. Old specs/plans untouched.

- [ ] **Step 1: Write failing tests:** `kronloopctl` `job_add_runtime_gemini_refused` (stderr has "Gemini is no longer supported", exit 64), `#[cfg(not(feature="codex"))] job_add_runtime_codex_refused`, `job_update_local_provider_ollama_needs_model` (stderr "A local model needs a model name", exit 64), `job_update_local_provider_ollama_with_model` (JSON runtime `{"kind":"claude","local_provider":"ollama"}`), `job_update_local_provider_none_is_explicit_claude`, `job_update_lmstudio_refused`, `kronbot_update_local_needs_default_model`, `job_get_text_shows_ollama_model`; Tauri `ollama_models_not_running` (fake address via the Task 1 test helper), `supported_runtimes_default_build` (`["claude"]`). All CLI tests through `crates/kronloopctl/tests/support/mod.rs` (fake `systemctl`).
- [ ] **Step 2: Run, expect failures:** `cargo build -p kronloop-run && cargo nextest run -p kronloopctl -E 'test(/gemini|codex_refused|local_provider|lmstudio|local_needs|ollama/)'` → FAIL.
- [ ] **Step 3: Implement** the Interfaces and the doc edits.
- [ ] **Step 4: Run checks:** Step 2 filter → PASS; `-p kronloopctl --test kronbot --test job_add --test job_update --test boxed_cli --test ask_cli --test exit_codes` → PASS; Tauri `commands::` filter → PASS; same with `--features codex`; fmt + clippy both ways; `git grep -i gemini -- ':!docs/superpowers' ':!*.lock'` lists only the retired-row reader and its tests.
- [ ] **Step 5: Commit:** `git commit -m "feat(kronbot): CLI and app commands for claude + ollama only; docs"`

### Task 5: Editor, Kronbot settings, notices (UI)

**Files:**
- Modify: `src/components/RuntimeFields.tsx`, `src/components/RuntimeFields.test.tsx`
- Modify: `src/routes/Editor.tsx` (lines ~223–265), `src/routes/Editor.test.tsx`, `src/routes/Kronbots.tsx:101`, `src/components/EmptyState.tsx` (+ test), `src/components/StatusBar.test.tsx`
- Modify: `src/types/relay.ts` (`RuntimeSpec.kind`: `"claude" | "codex" | "gemini" | "unknown"`; `local_provider?: "ollama" | "lmstudio" | null`; `RuntimeHealth.kind` same union), the ipc module for `supportedRuntimes()` and `ollamaModels()`

**Interfaces:**
- Consumes: Task 4's Tauri commands `supported_runtimes` → `string[]`, `ollama_models` → `string[]` (error string "Ollama is not running").
- Produces:
  - `RuntimeFields` props add `inherited?: RuntimeSpec | null` (the bot's runtime, when a bot is attached) and `ollamaModels?: string[]`, `supported?: string[]`.
  - "Runs on": with a bot attached, three options "Same as Kronbot (<runtimeDescription(bot)>)" (value `null`) / "Subscription" (`{kind:"claude"}`) / "Local model (Ollama)" (`{kind:"claude", local_provider:"ollama"}`); without a bot, two options (Subscription = `null`). Codex option and its profile/LM Studio fields render only when `supported` includes `"codex"` (keep that code; delete all Gemini code).
  - Local selected: Model field required (save button disabled with the field marked when empty), `<datalist>` of `ollamaModels`, typed entry allowed; help line exactly "Uses a model on this computer through Ollama. Small models often fail at agent work; pick one with tool use."; placeholder from the first installed model, else "qwen3:4b".
  - Subscription help line stays "Uses your Claude Code login on this computer."
  - `runtimeLabel` / `runtimeDescription`: "Claude Code", "Claude Code · Ollama · <model>" when a model is given; `"gemini"` → "Gemini (no longer supported)", `"codex"` without support → "Codex (not in this build)".
  - Unsupported job or bot (kind `gemini`/`unknown`, or `codex` not in `supported`): notice above "Runs on" with the exact Global Constraints line; control shows no option selected; Save disabled until one is chosen.
  - Editor skip/tools help texts: Gemini branches deleted; Codex branches only when supported; the Codex/Gemini read-only callout only for supported Codex.
  - Kronbot settings (`Kronbots.tsx`) use the same control (two options, no "Same as").
  - `ollamaDown` keeps working (segment label contains "Ollama").

- [ ] **Step 1: Write failing tests** (`RuntimeFields.test.tsx`, `Editor.test.tsx`): `two options without a bot`, `three options with a bot, Same as shows bot label`, `Subscription under a bot writes {kind:"claude"}` (Review Focus 4, UI half), `local requires a model before save`, `local lists installed models`, `gemini job shows notice and no selection`, `codex hidden when not supported`, `codex shown when supported`, `no Gemini text anywhere` (render all states, assert no "Gemini" except the notice/label for a retired row).
- [ ] **Step 2: Run, expect failures:** `pnpm exec vitest run src/components/RuntimeFields.test.tsx src/routes/Editor.test.tsx` → FAIL.
- [ ] **Step 3: Implement** the Interfaces; keep the 2.0 look the existing components use (Segmented control, muted help line, amber note pattern).
- [ ] **Step 4: Run checks:** `pnpm exec vitest run` (all, ~181 tests) → PASS; `pnpm typecheck` clean.
- [ ] **Step 5: Commit:** `git commit -m "feat(kronbot): editor offers subscription or local model, notices for retired runtimes"`

## Order

Task 1 first (all others consume it). Then Tasks 2, 3, 4, 5 in parallel lanes from the Task 1 merge. Merge order 2 → 3 → 4 → 5; after all merges the coordinator reruns every Step 4 filter on the combined tree, both with and without `--features codex`.
