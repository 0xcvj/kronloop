# Kronbot Runtimes (Provider Layer) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Jobs and Kronbots can run on Claude Code (default), Codex CLI (incl. local models via `--oss` and providers via `--profile`) or Gemini CLI, with Kronbot identity and memory working on all three.

**Architecture:**
- **One `RuntimeSpec` value in `kronloop-core`.** It's stored as JSON on `jobs.runtime` and `kronbots.default_runtime`.
- **The arg builder becomes runtime-aware.** `build_claude_args` → `build_invocation`, which also returns the program to run. `kronloop-run` executes whatever program it gets; memory bookkeeping is unchanged.
- **Health and UI/CLI** expose the runtime.

Kronloop never calls model APIs itself.

**Tech Stack:** Rust (sqlx/SQLite, tokio, clap, Tauri 2), React + TypeScript, vitest. **No new dependencies.** The Ollama probe uses a raw `tokio::net::TcpStream` HTTP/1.0 GET, not an HTTP client crate.

**Spec:** `docs/superpowers/specs/2026-11-07-kronbot-runtimes-design.md` (read §3–§5 in full).

**Designs (approved by Jace 2026-11-07):** `/home/jace/dev/relay-kronbot/design/runtimes/`. This is git-ignored, so use the absolute path even from a worktree.
- `png/01…08 *.png`: the screens to match. Each has a `png/Label_*.png` explaining it.
- `build.py`: exact copy, labels and colours.
- `UX-RULES.md`: the UX rules; every UI change follows them.

The UI tasks implement these screens with the app's **existing** Tailwind/shadcn tokens: **no palette, font, radius or shadow changes**.

## Global Constraints

- **Agent CLIs only.** No model-API client code, no agent loop.
- **Existing behavior:** `jobs.runtime = NULL` and `kronbots.default_runtime = NULL` mean Claude. For those, args stay **byte-identical** to `feat/kronbot` @ 9a0e827. The existing `plain_job_args_unchanged_golden` test and all Kronbot-on-Claude tests must pass unmodified.
- **Migration:** `0009_runtimes.sql`, ending with `UPDATE settings SET value = '9' WHERE key = 'schema_version';`.
- **Command mapping is exactly spec §5.3. Prompt composition is exactly spec §5.4.**
- **Validation** (`CoreError::Validation { field, .. }`):
  - `codex_profile`/`local_provider` only with `kind = codex` (field `runtime`);
  - `codex_profile` matches `^[A-Za-z0-9_-]{1,64}$` (field `runtime`);
  - `model` must not start with `-` and must not contain whitespace (field `model` / `default_model`). Applies to jobs and Kronbots.
- **Model inheritance:** the bot's `default_model` applies only when the effective runtime kind equals the bot's runtime kind (spec §5.2).
- **Exact log lines:**
  - `runtime <kind>: allowed tools are ignored (Claude Code only)` (once per run, when tools are set and the runtime isn't Claude);
  - `` `<binary>` not found. PATH=<PATH> `` (exit 127, the same as today's Claude message, with the binary name substituted).
- **CLI:** `--runtime claude|codex|gemini`, `--codex-profile <NAME|none>`, `--local-provider ollama|lmstudio|none`. Every flag gets a help description, in the same style as the v0.6.1 help.
- **Git:** work in worktrees from `feat/kronbot`. Never push, never merge to `main`.

## Review Focus

1. **A job on Codex/Gemini whose binary is missing** must exit 127 with that binary's name in the log. It must not try `claude`. → Task 3 test `missing_codex_exits_127_with_name`.
2. **A Kronbot on Claude with `default_model = "opus"` owns a job set to Codex:** the job must not receive `-m opus`. → Task 2 test `bot_model_not_leaked_across_runtimes`.
3. **Headless permission flags.** A Gemini job without skip-permissions must carry `--approval-mode auto_edit`; a Codex one must carry `-s workspace-write`. Otherwise the run can sit waiting for approval until it times out. → Task 2 tests `codex_normal_permissions`, `gemini_normal_permissions`.
4. **Model `--dangerously-bypass-approvals-and-sandbox` entered as a model name** must be rejected at save time, on every surface (core validation; the UI and CLI inherit it). → Task 1 test `model_starting_with_dash_rejected`.
5. **Kronbot memory on a Codex run:** the bot writes MEMORY.md, and the run must still produce a revision and a HISTORY line. → Task 3 integration test `codex_kronbot_memory_revision_recorded` (the fake-codex fixture writes the file).

---

## File Structure

| File | Responsibility |
|---|---|
| `crates/kronloop-core/migrations/0009_runtimes.sql` (new) | runtime columns |
| `crates/kronloop-core/src/runtime.rs` (new) | `RuntimeKind`, `LocalProvider`, `RuntimeSpec`, validation, `binary()` |
| `crates/kronloop-core/src/kronbot/invocation.rs` | `build_invocation` (runtime-aware), prompt composition |
| `crates/kronloop-core/src/{job.rs,db.rs,kronbot/mod.rs,kronbot/repo.rs,schema.rs}` | fields + persistence + validation hooks |
| `crates/kronloop-run/src/main.rs` | resolve program per runtime, ignored-tools log line |
| `crates/kronloop-core/src/health.rs`, `src-tauri/src/commands/system.rs` | per-runtime segments |
| `src/routes/{Editor,Kronbots,KronbotDetail,Home,RunDetail}.tsx`, `src/components/RuntimeFields.tsx` (new) | UI |
| `crates/kronloopctl/src/{cli.rs,commands/*}` | flags |

---

### Task 1: Runtime model, migration, validation

**Files:**
- Create: `crates/kronloop-core/src/runtime.rs`, `crates/kronloop-core/migrations/0009_runtimes.sql`
- Modify: `crates/kronloop-core/src/lib.rs` (`pub mod runtime;`, schema test → `"9"`), `job.rs`, `db.rs`, `schema.rs`, `kronbot/mod.rs`, `kronbot/repo.rs`, and **every `Job {…}` / `NewKronbot {…}` / `Kronbot {…}` struct literal in the workspace**:
  - add `runtime: None` / `default_runtime: None`;
  - find the literals with `rg -n 'Job \{$|NewKronbot \{$|Kronbot \{$' crates src-tauri`.

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "lowercase")]
  pub enum RuntimeKind { Claude, Codex, Gemini }
  #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "lowercase")]
  pub enum LocalProvider { Ollama, Lmstudio }
  #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
  pub struct RuntimeSpec { pub kind: RuntimeKind,
      #[serde(default)] pub codex_profile: Option<String>,
      #[serde(default)] pub local_provider: Option<LocalProvider> }
  impl RuntimeKind { pub fn binary(self) -> &'static str }        // "claude" | "codex" | "gemini"
  pub fn validate_runtime(spec: &RuntimeSpec) -> CoreResult<()>;
  pub fn validate_model(field: &str, model: &str) -> CoreResult<()>;
  ```
- **`Job` and `Kronbot` fields:**
  - `Job`: `#[sqlx(json(nullable))] pub runtime: Option<RuntimeSpec>`; `JobPatch`: `pub runtime: Option<Option<RuntimeSpec>>`. `NewJob` is **unchanged**; callers create, then patch.
  - `Kronbot`: `#[sqlx(json(nullable))] pub default_runtime: Option<RuntimeSpec>`; also on `NewKronbot` (`Option<RuntimeSpec>`) and `KronbotPatch` (`Option<Option<RuntimeSpec>>`).
- **Where validation runs:**
  - `update_job`: `runtime` and `model`;
  - `create_job`: `model`;
  - `create_kronbot` / `update_kronbot`: `default_runtime` and `default_model`.

- [ ] **Step 1: Failing tests** in `runtime.rs` and the existing repo test modules:
  - `runtime_spec_json_roundtrip`: `{"kind":"codex","codex_profile":"qwen","local_provider":"ollama"}`.
  - `profile_only_with_codex`: Gemini + profile → Validation `runtime`.
  - `profile_charset`: `"a b"` and `"x;y"` rejected; `"open-router_1"` OK.
  - `model_starting_with_dash_rejected`: `--dangerously-bypass-approvals-and-sandbox` and `"gpt 5"` rejected for jobs and Kronbots.
  - `job_runtime_patch_roundtrip`: set → clear with `Some(None)` → preserve with `None`.
  - `kronbot_default_runtime_roundtrip`.
  - `migration_0009_columns_exist`, plus the schema version is `"9"`.
- [ ] **Step 2:** `cargo test -p kronloop-core --offline` → FAIL.
- [ ] **Step 3:** Implement. Update all struct literals.
- [ ] **Step 4:** `cargo test --workspace --offline` → PASS.
- [ ] **Step 5:** Leave uncommitted (the coordinator commits) with the message `feat(core): RuntimeSpec on jobs and Kronbots, migration 0009`.

### Task 2: Runtime-aware invocation

**Files:**
- Modify: `crates/kronloop-core/src/kronbot/invocation.rs` (rename `build_claude_args` → `build_invocation` and update every caller; no alias), `crates/kronloop-run/src/main.rs` (call site only; Task 3 does the program change)

**Interfaces:**
- Consumes: Task 1 `RuntimeSpec`, `RuntimeKind::binary`.
- Produces:
  ```rust
  pub struct Invocation { pub program: &'static str, pub args: Vec<String>, pub secret_keys: Vec<String>,
      pub cwd: Option<String>, pub ignored_tools: bool, pub runtime: RuntimeKind }
  pub fn effective_runtime(job: &Job, kronbot: Option<&Kronbot>) -> RuntimeSpec;
  pub fn build_invocation(job: &Job, prompt: String, kronbot: Option<&Kronbot>, memory_dir: Option<&Path>) -> Invocation;
  pub fn compose_prompt(bot: &Kronbot, contract: Option<&str>, task: &str) -> String;   // spec §5.4 exact layout
  ```
- **Claude branch:** byte-identical to today, with `program = "claude"`.
- **Codex/Gemini branches:**
  - Follow spec §5.3 in this flag order: base, model, profile/oss, permissions, extra dir, then the prompt last. Codex: `--`, then the prompt. Gemini: one arg `--prompt=<prompt>`. That way a prompt starting with `-` is never parsed as a flag.
  - For a Kronbot, the prompt is `compose_prompt(bot, contract_if_memory_on, prompt)`.
  - `ignored_tools = allowed_tools(effective).is_some() && kind != Claude`.

- [ ] **Step 1: Failing tests:**
  - **Unchanged:** keep `plain_job_args_unchanged_golden` and the existing Kronbot tests as they are, only renamed to call `build_invocation` and assert `program == "claude"`.
  - `codex_plain_golden`: model `gpt-6.1-sol` → `["exec","--skip-git-repo-check","-m","gpt-6.1-sol","-s","workspace-write","--","<prompt>"]`.
  - `codex_local_ollama_golden`: adds `"--oss","--local-provider","ollama"` after the model.
  - `codex_profile_golden`, `codex_skip_permissions_uses_bypass_flag`.
  - `gemini_plain_golden`: `["-m","gemini-2.5-pro","--approval-mode","auto_edit","--prompt=<prompt>"]`.
  - `gemini_skip_permissions_uses_yolo`, `codex_normal_permissions`, `gemini_normal_permissions`.
  - `codex_kronbot_composes_prompt_and_add_dir`: exact composed string for a fixture bot with role, working style and memory on.
  - `gemini_kronbot_uses_include_directories`.
  - `bot_model_not_leaked_across_runtimes`, `bot_runtime_inherited_job_runtime_wins`, `ignored_tools_flag_set_for_codex`.
  - `prompt_starting_with_dash_stays_a_prompt`: task `"- item one"` → Codex argv ends `["--","- item one"]`; Gemini argv ends `["--prompt=- item one"]`. Also verify for real, once, with `codex exec --help` / `gemini --help`, that `--` and `--prompt=` are accepted, and report it.
- [ ] **Step 2:** `cargo test -p kronloop-core invocation --offline` → FAIL.
- [ ] **Step 3:** Implement. Update the `kronloop-run` call site to `build_invocation(...)` (it still spawns `claude`; Task 3 switches it).
- [ ] **Step 4:** `cargo test --workspace --offline` → PASS.
- [ ] **Step 5:** Leave uncommitted with the message `feat(core): runtime-aware build_invocation for Claude, Codex, Gemini`.

### Task 3: Runner executes the runtime's program

**Files:**
- Modify: `crates/kronloop-run/src/main.rs` (replace `which_claude()` with `which_program(name: &str) -> Option<PathBuf>`; exit 127 message per Global Constraints; write the ignored-tools line), `crates/kronloop-run/tests/integration.rs`, `tests/fixtures/fake-claude/fake-claude.sh` (only if needed: it must work when invoked as `codex`/`gemini`; `FAKE_CLAUDE_WRITE_FILE` must already work)

**Interfaces:**
- Consumes: Task 2 `Invocation { program, ignored_tools, runtime }`.

- [ ] **Step 1: Failing integration tests** (the fixture symlinked as `codex` / `gemini` in a temp bin dir):
  - `codex_job_runs_codex_with_exec_args`: the argv sink starts with `exec --skip-git-repo-check`.
  - `gemini_job_runs_gemini`.
  - `missing_codex_exits_127_with_name`: the log contains `` `codex` not found ``.
  - `codex_job_with_tools_logs_ignored_line`.
  - `codex_kronbot_memory_revision_recorded`: the fixture writes MEMORY.md, then there's one `run` revision and a HISTORY line.
  - Claude integration tests unchanged.
- [ ] **Step 2:** `cargo test -p kronloop-run --offline` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `cargo test --workspace --offline` → PASS.
- [ ] **Step 5:** Leave uncommitted with the message `feat(run): spawn the job's runtime CLI`.

### Task 4: Per-runtime health

**Files:**
- Modify: `crates/kronloop-core/src/health.rs`, `src-tauri/src/commands/system.rs`, `src/types/relay.ts`, `src/components/StatusBar.tsx`, `src/components/StatusBar.test.tsx`

**Interfaces:**
- Produces:
  - `HealthReport` gains `pub runtimes: Vec<RuntimeHealth>`, where `RuntimeHealth { kind: RuntimeKind, segment: Segment }`. The existing `claude` field stays.
  - `ProbeInputs` gains `pub used_runtimes: Vec<RuntimeSpec>` (distinct, from enabled jobs + live Kronbots) and per-runtime `ProbeResult`s: `codex_auth: ProbeResult<bool>`, `ollama_up: ProbeResult<bool>`, `gemini_auth: ProbeResult<Option<bool>>` (`None` = unknown).
- **Rules:** exactly spec §5.5. Copy:
  - "Codex not found" (Error), "Codex: not signed in" (Warn);
  - "Ollama not running" (Warn, only when a used spec has `local_provider = ollama`);
  - "Gemini not found" (Error); "Gemini" with detail "auth not checked" (Ok) when unknown.
- **Ollama probe:** TCP connect to `127.0.0.1:11434`, send `GET /api/version HTTP/1.0\r\n\r\n`, OK when the response starts with `HTTP/1.` and contains ` 200 `. 2 s timeout.

- [ ] **Step 1: Failing tests:**
  - Unit: `codex_hidden_when_unused`, `codex_missing_is_error`, `codex_logged_out_is_warn`, `ollama_down_warns_only_for_ollama_jobs`, `gemini_unknown_auth_is_ok_with_detail`.
  - vitest: `shows runtime segments from report`.
- [ ] **Step 2:** FAIL.
- [ ] **Step 3:** Implement. LM Studio has no probe (spec doesn't require one).
- [ ] **Step 4:** `cargo test --workspace --offline && pnpm vitest run && pnpm tsc --noEmit` → PASS.
- [ ] **Step 5:** Leave uncommitted with the message `feat(health): status bar per runtime`.

### Task 5: UI and CLI

**Files:**
- Create: `src/components/RuntimeFields.tsx` (+ `RuntimeFields.test.tsx`)
- Modify:
  - frontend: `src/routes/Editor.tsx`, `src/routes/Kronbots.tsx` (form + badge), `src/routes/KronbotDetail.tsx`, `src/routes/Home.tsx` (badge), `src/routes/RunDetail.tsx` (runtime line), `src/types/relay.ts`;
  - Tauri: `src-tauri/src/commands/{jobs,kronbots}.rs` (runtime passes through patches; JSON `null` clears, like `kronbot_id`);
  - CLI: `crates/kronloopctl/src/cli.rs`, `commands/{job_add,job_update,kronbot_create,kronbot_update,kronbot_settings}.rs`, `crates/kronloopctl/tests/kronbot.rs`;
  - `README.md` (CLI section + one "Runtimes" paragraph).

**Interfaces:**
- **Match designs 01–07.** "Runs on" is a three-option segmented control: the selected option is ink with light text; accent is never used for selected. Other details:
  - On the Kronbot form, "Runs on" sits under the *Advanced* disclosure (design 06), with the neutral info callout.
  - Home rows and Kronbot cards show an outlined, uncoloured runtime badge (designs 04/05). Home shows it only when the runtime isn't Claude; Kronbot cards always show it.
  - RunDetail gets a "Runs on" key/value (design 07).
  - Status bar segments follow design 08: a worst-state icon, a dot + label per runtime, and the fix in muted text.
- **`RuntimeFields({value, onChange})`:**
  - a "Runs on" select (Claude Code / Codex / Gemini);
  - when Codex: "Profile (optional)" text plus a "Local model" select (None / Ollama / LM Studio).
  - It emits `RuntimeSpec | null`; Claude emits `null`, so storage stays NULL for Claude.
- **Editor:** hide the tools field unless the effective runtime is Claude. Model placeholder:
  - Claude `sonnet`, Codex `gpt-6.1-sol`, Codex + local `qwen3:4b`, Gemini `gemini-2.5-pro`.
- **CLI:** the flags from Global Constraints on `job add`, `job update`, `kronbot create`, `kronbot update`.
  - `--codex-profile` / `--local-provider` without `--runtime codex` (and without an existing Codex runtime on update) → a clap error with that message.
  - `job add` with a runtime = create, then patch.

- [ ] **Step 1: Failing tests:**
  - vitest: `RuntimeFields hides codex options for claude and gemini`, `Editor hides tools for codex`.
  - CLI: `job_add_with_codex_local`, `kronbot_update_runtime_none_clears`, `codex_profile_requires_codex_runtime`.
- [ ] **Step 2:** FAIL.
- [ ] **Step 3:** Implement. Every new flag has a help description.
- [ ] **Step 4:** `cargo test --workspace --offline && pnpm vitest run && pnpm tsc --noEmit && cargo clippy --workspace --offline --all-targets -- -D warnings` → PASS.
- [ ] **Step 5:** Leave uncommitted with the message `feat: runtime selection in UI and kronloopctl`.

### Task 6: Live UI: every button updates the screen in place

Jace (2026-11-07): "make sure the buttons animations are live instead of having to leave the screen and return." Today several views only catch up on a timer, or when you navigate away and back. Examples:
- `useRunNow` invalidates `jobs`/`job(id)`, but not `runs`, `heatmap` or `health`;
- the status bar refreshes every 60 s;
- RunDetail polls every 1 s.

**Files:**
- Modify: `src/lib/queries.ts`, `src/lib/useRunEvents.ts`, `src/lib/useJobsChanged.ts`, and the routes/components whose buttons trigger mutations: `Home.tsx`, `Editor.tsx`, `Kronbots.tsx`, `KronbotDetail.tsx`, `RunDetail.tsx`, `Settings.tsx`, `SecretsPanel.tsx`, `StatusBar.tsx`.
- Create: `src/lib/invalidate.ts`, `src/lib/live.test.tsx`.

**Interfaces:**
- **`invalidateAfter(qc, kind)`** in `invalidate.ts` is the single place that knows what each action changes. `kind` is one of `job-saved`, `job-toggled`, `job-deleted`, `run-started`, `run-finished`, `kronbot-saved`, `kronbot-deleted`, `memory-changed`, `secret-changed`.
  - **Every case invalidates `["health"]`**, so the status bar updates at once.
  - **Run cases** also invalidate `["runs"]` and `["heatmap"]`.
  - **Job and Kronbot cases** also invalidate `qk.jobs` (Kronbot keys are nested under it).
  - **Memory** invalidates `["jobs","memory",…]`, `["jobs","memory-revisions",…]` and `["jobs","run-memory",…]`.
- **Every mutation's `onSuccess` calls `invalidateAfter`.** No ad-hoc `invalidateQueries` remains in routes.
- **The existing Tauri events** (`useRunEventsInvalidation`, `useJobsChangedListener`) call `invalidateAfter("run-started" | "run-finished" | "job-saved")`, so a run started by the scheduler or the CLI also shows up live.

**Behaviour, which the UX rules require:**
- **Pressed buttons:** a pressed button shows its pending state immediately: disabled + a small spinner + a present-tense label ("Saving…", "Running…", "Deleting…"). It returns to normal on success or error, and an error shows a message that names the problem and the fix.
- **Run now:** the row shows "Running…" with an animated dot the moment it's clicked, and flips to the finished state when the run ends, without a page change.
- **Switches and toggles** (enable/disable, memory on/off) flip optimistically and roll back with an error toast on failure.
- **Motion:** 120–220 ms fades or 8–12 px slides (the existing `--duration-fast`/`--duration-base`). No bounce. Under `prefers-reduced-motion: reduce`, no animation, but the state still changes instantly.

- [ ] **Step 1: Failing vitest tests** in `live.test.tsx`, each rendering the real route with a mocked `ipc` inside **one** mounted tree (no remount, no navigation):
  - `run now shows running then finished in place`.
  - `saving a job refreshes the status bar without navigation`: `healthCheck` is called again after save.
  - `toggling a job flips immediately and rolls back on error`.
  - `creating a kronbot adds its card in place`.
  - `memory revert updates the memory tab in place`.
  - `buttons show pending label while mutation runs`.
  - `reduced motion disables animation classes`.
- [ ] **Step 2:** `pnpm vitest run src/lib/live.test.tsx` → FAIL.
- [ ] **Step 3:** Implement `invalidate.ts`, route every mutation through it, and add the pending/optimistic states.
- [ ] **Step 4:** `pnpm vitest run && pnpm tsc --noEmit` → PASS.
- [ ] **Step 5:** Leave uncommitted with the message `feat(ui): live updates after every action, pending states, reduced motion`.

---

## Execution: lanes

| Lane | Tasks | Starts after |
|---|---|---|
| **R1: core** | 1, 2 | base (`feat/kronbot` tip) |
| **R2: runner + health** | 3, 4 | R1 merged |
| **R3: surfaces** | 5, 6 | R1 merged (parallel with R2) |

### Rules every implementer follows

1. **Read before writing.** Read this plan's Global Constraints, Review Focus and your tasks, plus spec §3–§5. Open every file before changing it. If the code disagrees with the plan, follow the code and report the mismatch.
2. **Ownership.** A lane owns every file in its tasks' `Files:` blocks. **Registration exception:** you may add `mod`/`pub mod` lines, Tauri `generate_handler!` entries and clap variants anywhere. **Struct-literal exception:** when your task adds a field, you may update literals of that struct anywhere. Anything else: stop and report.
3. **TDD per task**, with the checks listed in each task.
4. **Do not commit, push or merge.** Leave changes uncommitted.
5. **Offline.** Run `export PATH="$HOME/.cargo/bin:$PATH"` and use `cargo --offline`. `node_modules`, `dist/` and both sidecars (`kronloop-run`, `kronloopctl`) are pre-staged. No new dependencies.
6. **Sandbox scheduler test.** The real-crontab integration test can fail inside a sandbox. Run the workspace check with a temporary `crontab` shim on `PATH` and a temp `KRONLOOP_DATA_DIR`, and say so in your report.
7. **Final report:**
   - tasks done, with the test names;
   - check commands and their pass/fail counts;
   - deviations and why;
   - anything left undone;
   - `git status --short`.

## Done when

- [ ] All checks pass (cargo, vitest, tsc, clippy `-D warnings`).
- [ ] Manual: click every button (Save, Run now, toggle, delete, revert, Create Kronbot); the screen updates without leaving it.
- [ ] Manual, in the isolated preview (`~/.cache/kronbot-preview/run-preview.sh`):
  1. A Codex job with `--local-provider ollama` and model `qwen3:4b` runs with Ollama running.
  2. A Gemini job runs.
  3. A Kronbot on Codex records a memory revision.
- [ ] The spec status line is updated to "built".
