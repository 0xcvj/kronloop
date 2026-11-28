# Kronbot "Boxed" Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** New Kronbot jobs on Linux and macOS run Claude Code inside its own sandbox ("Boxed, ask first"): shell commands write only in the job's folders, never-readable paths are hidden, and leaving the box or writing outside the folders becomes an ask card.

**Architecture:** Core gets a pure box layer (`kronloop-core::ask::boxing`): the never-readable list, a `BoxConfig` builder, and `check_box(call, cfg)` for file tools and sandbox escapes. Jobs get `boxed` + `box_folders` (migration 0016). The runner adds a `sandbox` block to the ask-first `--settings` JSON, probes the sandbox before a boxed run and fails closed, and the hook runs `check_box` before the ask-first matcher. CLI, Tauri and the editor expose one "Permissions" choice with four values plus a folders list.

**Tech Stack:** Rust (sqlx/SQLite, tokio, clap), Tauri 2, React + TanStack Query + vitest.

**Spec:** `docs/superpowers/specs/2026-11-28-kronbot-boxed-design.md` (approved 2026-11-28; step 0 results in §8). Builds on the ask-first spec and plan of the same night (merged locally).

## Global Constraints

- Session rules of `docs/superpowers/KM-HANDOFF.md` ("Rules that hold in every session") hold: quick tests by filter; no `cargo test --workspace`; **no model call in any test**; never `~/.local/share/kronloop/`; no real scheduler; never `git stash`; device time via `memory/localtime.rs`. Commit locally only; never push.
- Goldens untouched and green: `plain_job_args_unchanged_golden`, `kronbot_inherits_model_and_tools_job_wins`, `memory_contract_exact_text`. Existing jobs keep `boxed = 0` and run exactly as today.
- Settings JSON (exact keys, verified on Claude Code 2.1.332): `sandbox.enabled = true`, `sandbox.failIfUnavailable = true`, `sandbox.autoAllowBashIfSandboxed = true`, `sandbox.allowUnsandboxedCommands = true`, `sandbox.filesystem.allowWrite = [...]`, `sandbox.filesystem.denyRead = [...]`; no `sandbox.network` key.
- Write roots of a boxed run: the job's working folder, the bot's folder `kronbots/<id>/` (writes under `memory-snapshots/` excluded), the job's `box_folders`, and the temp folders `/tmp` and `$TMPDIR` (Claude's sandbox allows those anyway).
- Never-readable list (`NEVER_READABLE`, home-relative unless absolute): Kronloop's data folder **except** the bot's own `kronbots/<id>/`; `~/.claude`; `~/.ssh`; `~/.gnupg`; `~/.aws`; `~/.config/gh`; `~/.netrc`; `~/.docker/config.json`; `~/.kube`; `~/.local/share/keyrings`; `~/.mozilla`; `~/.config/google-chrome`; `~/.config/chromium`; `~/Library/Application Support/Google/Chrome`; `~/Library/Application Support/Firefox`; `~/Library/Keychains`; `~/.config/kronloop`.
- Rule keys added: `outside_folders` (label "Write outside its folders", why "writes outside its folders"), `outside_box` (label "Run outside its box", why "runs a command outside its box"). They are not in `ask_rules` and can't be switched off; they apply whenever the job is boxed.
- Exact texts: off-limits read refusal "Refused: that file is off limits to bots." · Windows "On Windows, bots aren't boxed. Set up WSL to box them." (save refused with "Boxed needs Linux or macOS.") · box unavailable (run log and health) "Box unavailable: <reason>. Add bubblewrap's AppArmor profile (code.claude.com/docs/en/sandboxing) or install bubblewrap." (Linux) / "Box unavailable: sandbox-exec not found." (macOS).
- A boxed run whose sandbox probe fails never starts the CLI: run row with disposition `probe_failed`, `disposition_detail = "box_unavailable: <reason>"`.
- Permissions values (CLI/API): `boxed` (ask_first=1, boxed=1), `full` (ask_first=1, boxed=0), `tools` (both 0, skip off), `skip` (`dangerously_skip_permissions`). Default for a new Kronbot job on Claude: `boxed` on Linux/macOS, `full` on Windows.
- Copy rule: never "secure", "protected", "sandbox" in UI text about this feature except the fix hint above that names Claude's docs; the UI word is "box".

## Review Focus

1. **Path tricks on file tools**: `../`, symlinks out of the work folder, relative paths, `~` → resolved before checking; a symlink inside the work folder pointing to `~/.ssh` is off limits. Tests in Task 2.
2. **Sandbox missing at run time** (bwrap removed, AppArmor userns restriction on) → run never starts unboxed. Tests in Task 3 (`boxed_run_refused_when_probe_fails`).
3. **Escape plus a risky command** (`dangerouslyDisableSandbox` on `git push`) → one card, rule `outside_box`, summary shows the command. Test in Task 3.
4. **Folders list edge cases**: a folder that is `~`, `/`, the data folder, inside `~/.ssh`, missing, or relative → refused at save with a clear field error. Tests in Task 1.
5. **Bot's own memory snapshots** written through a file tool → `outside_folders` ask (snapshots are Kronloop's). Test in Task 2.

---

## Waves

| Wave | Tasks | Lanes |
|---|---|---|
| 1 | Task 1 (data + workflow), Task 2 (box logic, pure) | `km-a`, `km-c` |
| 2 | Task 3 (runner + hook + health), Task 4 (CLI + Tauri), Task 5 (screens) | `km-a`, `km-b`, `km-d` |

---

### Task 1: Job fields, migration 0016, validation; Windows out of the release workflow

**Files:** Create `crates/kronloop-core/migrations/0016_boxed.sql`; modify `crates/kronloop-core/src/job.rs`, `crates/kronloop-core/src/db.rs` (job insert/update/select), `crates/kronloop-core/src/schema.rs`, every `Job {`/`NewJob {` literal (mechanical), `.github/workflows/release.yml`; tests in `db.rs`/`schema.rs` and `crates/kronloop-core/tests/migration_0016.rs`.

**Interfaces — Produces:** `Job.boxed: bool`, `Job.box_folders: Vec<String>`; `NewJob.boxed: Option<bool>`, `NewJob.box_folders: Option<Vec<String>>`; `JobPatch` same two; `pub fn check_box_folders(folders: &[String], data_dir: &Path, home: &Path) -> CoreResult<()>` in `schema.rs`.

- [ ] **Step 1: Failing tests:** `migration_0016_adds_boxed_columns` (`schema_version` "16"; existing rows `boxed = 0`, `box_folders = '[]'`); `new_kronbot_job_defaults_to_boxed` (Linux/macOS, Claude → boxed and ask_first true; `#[cfg(not(windows))]`); `plain_job_defaults_to_not_boxed`; `boxed_requires_ask_first` (boxed true + ask_first false → field error on `boxed`); `boxed_on_codex_refused` (same message family as ask-first: "Boxed needs Claude Code."); `box_folders_rejects` table: `""`, `"rel/dir"`, `"/"`, home itself, the data folder, a path inside the data folder, `~/.ssh/x`, a missing folder → each a Validation error on `box_folders`; an existing absolute folder passes; `box_folders_round_trip`. Update the six `schema_version` asserts from "15" to "16" (lib.rs, db.rs, migration_0010..0014 tests that run all migrations).
- [ ] **Step 2:** run by filter → FAIL.
- [ ] **Step 3: Implement.** Migration: `ALTER TABLE jobs ADD COLUMN boxed INTEGER NOT NULL DEFAULT 0`, `ALTER TABLE jobs ADD COLUMN box_folders TEXT NOT NULL DEFAULT '[]'` (JSON array), `schema_version` 16. Default rule in `create_job` next to the ask-first default: `boxed = Some(..)` else (kronbot + Claude + `!cfg!(windows)` + ask_first resolved true). Validation in create and update on merged values. Windows: `boxed` true refused with "Boxed needs Linux or macOS." `check_box_folders` canonicalizes existing folders before comparing. **Release workflow:** remove the `windows-latest` / `x86_64-pc-windows-msvc` matrix entry and the "Import Windows signing certificate" step; keep a one-line comment "Windows returns with the Windows build (Boxed spec §7)."
- [ ] **Step 4:** rerun → PASS; goldens; `cargo test -p kronloop-core --offline --lib job`; migration tests; fmt; clippy `-D warnings`.
- [ ] **Step 5: Commit** `feat(kronbot): boxed job fields, migration 0016, folder validation; release without Windows`.

### Task 2: The box logic (pure)

**Files:** Create `crates/kronloop-core/src/ask/boxing.rs`; modify `crates/kronloop-core/src/ask/mod.rs` (`pub mod boxing;`), `crates/kronloop-core/src/ask/matcher.rs` (two `RuleKey` variants: `OutsideFolders`, `OutsideBox`, with `as_str`/`parse`/`label`/`why` per Global Constraints; they never come from `ask_rules`).

**Interfaces — Produces:**
- `pub const NEVER_READABLE: &[&str]` (Global Constraints list; `~/` prefix = home).
- `pub struct BoxConfig { pub write_roots: Vec<PathBuf>, pub deny_read: Vec<PathBuf>, pub read_exceptions: Vec<PathBuf> }` — `read_exceptions` holds the bot's own folder inside the data folder.
- `pub fn box_config(home: &Path, data_dir: &Path, bot_dir: &Path, cwd: &Path, folders: &[PathBuf], tmp: &[PathBuf]) -> BoxConfig`.
- `pub fn sandbox_settings(cfg: &BoxConfig) -> serde_json::Value` — the `sandbox` object of Global Constraints (`allowWrite` = write_roots minus tmp; `denyRead` = deny_read; read exceptions via `filesystem.allowRead`).
- `pub enum BoxVerdict { Inside, AskOutsideFolders { path: String }, AskOutsideBox { command: String }, OffLimits { path: String } }`.
- `pub fn check_box(call: &ToolCall, cfg: &BoxConfig) -> BoxVerdict` — Bash with `tool_input.dangerouslyDisableSandbox == true` → `AskOutsideBox`; Write/Edit/MultiEdit/NotebookEdit outside write roots (or under `<bot_dir>/memory-snapshots/`) → `AskOutsideFolders`; any tool whose path (`file_path`, `notebook_path`, `path`, Glob/Grep `path`, defaulting to cwd) falls in `deny_read` and not in `read_exceptions` → `OffLimits` (reads and writes alike); else `Inside`. Paths: `~` expanded, relative joined to `call.cwd`, `..` resolved lexically, then `canonicalize` on the path or its nearest existing ancestor (symlinks followed).

- [ ] **Step 1: Failing tests:** `write_inside_work_folder_is_inside`; `write_outside_asks` (`~/notes.md`); `write_to_extra_folder_is_inside`; `write_to_tmp_is_inside`; `write_into_memory_snapshots_asks`; `relative_dotdot_escape_asks` (`../../x`); `symlink_out_of_work_folder_is_resolved` (temp dir with a symlink to an outside dir → asks; to a deny dir → OffLimits); `read_ssh_is_off_limits`; `read_kronloop_db_is_off_limits`; `read_own_bot_folder_is_allowed`; `read_other_bot_folder_is_off_limits`; `grep_without_path_uses_cwd`; `bash_escape_asks_with_command`; `bash_without_escape_is_inside` (shell is the sandbox's job); `sandbox_settings_shape` (exact JSON keys and values); `rule_keys_round_trip_and_labels`.
- [ ] **Step 2:** `cargo test -p kronloop-core --offline --lib ask::` → FAIL.
- [ ] **Step 3: Implement** (temp dirs in tests via `tempfile`; no real home paths touched — pass `home` explicitly).
- [ ] **Step 4:** rerun → PASS; fmt; clippy.
- [ ] **Step 5: Commit** `feat(kronbot): box config, never-readable list and file-tool checks`.

### Task 3: Runner — sandbox block, probe, hook order, health

**Files:** modify `crates/kronloop-core/src/kronbot/invocation.rs` (`ask_first_args` gains `sandbox: Option<&serde_json::Value>`; callers pass the job's box when `boxed`), `crates/kronloop-run/src/ask_hook.rs`, `crates/kronloop-run/src/main.rs` (probe before spawn), `crates/kronloop-core/src/health.rs`; create `crates/kronloop-run/src/box_probe.rs`; tests in `crates/kronloop-run/tests/ask_first.rs` (new cases) and unit tests.

**Interfaces — Consumes:** Task 1 fields, Task 2 `box_config`, `sandbox_settings`, `check_box`, `BoxVerdict`, `RuleKey::{OutsideFolders, OutsideBox}`. **Produces:** `pub fn probe() -> Result<(), String>` in `box_probe.rs` (Linux: run `bwrap --ro-bind / / --dev /dev --proc /proc --unshare-user --unshare-net true` with a 5 s cap; macOS: `/usr/bin/sandbox-exec` exists; others: Err); debug-only override `KRONLOOP_BOX_PROBE=ok|fail:<reason>` for tests.

- [ ] **Step 1: Failing tests:** `boxed_job_args_have_sandbox_block` (unit, invocation: settings JSON contains the exact `sandbox` object, `failIfUnavailable: true`); `unboxed_ask_first_args_unchanged` (no `sandbox` key); `boxed_run_refused_when_probe_fails` (`KRONLOOP_BOX_PROBE=fail:x` → fake claude never started, run row `probe_failed` with detail `box_unavailable: x`, log has the exact text); `hook_off_limits_read_denied` (no row; reason text exact; log line); `hook_outside_folders_asks` (row with rule `outside_folders`, summary = path); `hook_escape_asks_before_matcher` (`dangerouslyDisableSandbox` + `git push` → one row, rule `outside_box`); `hook_box_checks_skip_unboxed_jobs` (an unboxed ask-first job writing outside → no box ask); `health_errors_when_box_unavailable` (boxed job exists + probe fail → Error segment with the exact text).
- [ ] **Step 2:** run (`--test ask_first`, unit filters) → FAIL.
- [ ] **Step 3: Implement.** Hook order for boxed jobs: `check_box` first (`OffLimits` → deny at once; `AskOutside*` → normal ask flow with that rule key, notifications included), then the ask-first matcher for `Inside`. The hook builds the `BoxConfig` from the run's job (`Dirs`, bot dir, cwd, `box_folders`, `/tmp` + `$TMPDIR`). Preallow works for box asks the same way (input hash).
- [ ] **Step 4:** rerun → PASS; `--test integration` once alone; `--test memory_layout2`; `--test sleep`; goldens; fmt; clippy.
- [ ] **Step 5: Commit** `feat(kronbot): boxed runs — sandbox settings, probe fails closed, hook checks the box`.

### Task 4: CLI and Tauri

**Files:** `crates/kronloopctl/src/cli.rs`, `commands/job_add.rs`, `commands/job_update.rs`, `commands/kronbot_job_update.rs`, `commands/job_list.rs`/`job_get` JSON; `src-tauri/src/commands/jobs.rs` (passes the fields; no new command needed); tests `crates/kronloopctl/tests/boxed_cli.rs`.

**Interfaces — Produces:** `job add/update --permissions boxed|full|tools|skip` and `--folders <abs>[,<abs>]` (`--folders none` clears); `--ask-first on|off` stays as an alias (`on` = `full` unless already boxed). JSON output carries `boxed`, `box_folders`.
- [ ] **Step 1: Failing tests:** `permissions_boxed_sets_both_flags`, `permissions_full_clears_boxed`, `permissions_tools_and_skip`, `folders_validation_message_reaches_cli` (relative path → exit 2 with the field error), `folders_none_clears`, `job_list_json_has_boxed`.
- [ ] **Steps 2–5** as usual; commit `feat(kronbot): --permissions and --folders on jobs`.

### Task 5: Screens

**Files:** `src/types/relay.ts` (`Job.boxed`, `Job.box_folders`), `src/routes/Editor.tsx` (+ test), `src/lib/ask.ts` (labels for the two new keys), `src/components/AskCard.tsx` (Folder line: path or "outside its box"), `src/components/AskFirstSettings.tsx` (two always-on rows "while a job is boxed"), `src/components/StatusBar.tsx` only if the health text needs no change (it comes from health).

- [ ] **Step 1: Failing tests:** Editor: Permissions shows four options with "Boxed, ask first" first and default for a new Kronbot job; "Folders it may change" list appears only for Boxed, add (absolute path input) and remove, saving sends `boxed: true, box_folders: [...]`; on Windows (mock platform) Boxed is disabled with the exact B3 text; AskCard renders `outside_folders` and `outside_box` with their labels; AskFirstSettings shows the two box rows without switches.
- [ ] **Steps 2–5** as usual (`pnpm exec vitest run <names>`, then whole `pnpm test -- --run`, `pnpm typecheck`); commit `feat(kronbot): Boxed in the editor, folders list, box cards and settings rows`.

---

## After the last merge (coordinator)

Rerun every named test group, goldens, fmt, clippy, typecheck, vitest; update `KM-HANDOFF.md` top section and memory; local commits only. Jace's preview hand check adds: a boxed job that tries `touch ~/outside.txt` (refused by the box), asks to leave the box (card), and reads `~/.ssh/known_hosts` (refused).
