# Kronbot "Ask me first" Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Kronbot jobs can run Claude Code with full access, while a Kronloop checker in Claude's `PreToolUse` hook holds "ask first" actions until the owner allows or denies them (app card, CLI, or a desktop notification with buttons).

**Architecture:** A pure Rust matcher (`kronloop-core::ask::matcher`) decides whether a tool call matches an enabled rule. A small store (`ask_rules`, `ask_requests`, migration 0015) records each ask with a compare-and-swap decision. `kronloop-run --ask-first` is the hook Claude calls; it allows at once or writes a pending request and waits. The runner process (which keeps the real desktop environment) watches its own run's pending requests and shows the notification with buttons. The desktop app and `kronloopctl ask` read and decide the same rows.

**Tech Stack:** Rust (sqlx/SQLite, tokio, clap), Tauri 2, React + TanStack Query + vitest.

**Spec:** `docs/superpowers/specs/2026-11-27-kronbot-ask-first-design.md` (approved by Jace 2026-11-28, "go"). Screens: `design/approvals/png/` (git-ignored; `design/approvals/build.py`).

## Global Constraints

- Session rules in `docs/superpowers/KM-HANDOFF.md` "Rules that hold in every session" apply to every task: quick tests only, by filter; no `cargo test --workspace`; **no model call in any test**; never touch `~/.local/share/kronloop/`; no real scheduler install; never `git stash`; device time through `crates/kronloop-core/src/memory/localtime.rs`.
- Golden tests stay green with assertions untouched: `plain_job_args_unchanged_golden`, `kronbot_inherits_model_and_tools_job_wins`, `memory_contract_exact_text`. Existing jobs keep `ask_first = false` and run exactly as today.
- Claude Code only. A job with `ask_first = true` on another runtime is refused at save: "Full access, ask first needs Claude Code." (Gemini and Codex removal is a separate change.)
- Maintenance runs (sleep, memory test, priming check) never get the hook or full access.
- Rule keys (stored strings, shared by every task): `delete_folders`, `push_git`, `send_messages`, `spend_money`, `run_as_admin`, `install_software`, `custom:<id>`.
- Rule labels and "why" words (shown on cards and in logs): Delete folders / "deletes a folder"; Push to git / "pushes to a remote"; Send messages or mail / "sends a message"; Spend money / "spends money"; Run as admin / "runs as admin"; Install or remove software / "installs or removes software"; own pattern `<p>` / "matches your rule".
- Wait: jobs `min(15 min, job time left − 60 s)`; under 2 minutes left → refused at once. Chat (later): until answered, capped by the hook limit below.
- **Fail closed.** Claude ignores a hook that runs past its `timeout` (Task 0 confirms what the tool does then). The hook therefore always answers by itself `HOOK_MARGIN = 30 s` before its own `timeout`, and the runner sets the hook `timeout` to `wait + 120 s`. Any error in the hook (no run id, database error, bad JSON) answers deny.
- Refusal reasons given to the bot (exact text): "Refused by your owner." · "Refused: no answer within <N> minutes." · "Refused: the job has too little time left to ask." · "Refused: Kronloop could not check this action."
- Copy rule: the app never says "secure", "protected" or "sandbox" about this feature. UI rules: `design/runtimes/UX-RULES.md` (orange `#EF7C39` only on the waiting card and its count; selected = ink; one primary button).
- Every control works end to end: UI → backend → effect → confirmation + failure path.

## Review Focus

1. **Hook outlives Claude's timeout** → must never let the tool run. Test in Task 4 (`hook_answers_deny_before_its_own_timeout`) and the real check in Task 0.
2. **Shell forms people actually type**: `rm -Rf`, `rm -fr`, `rm --recursive`, `cd x && rm -rf y`, `git -C repo push`, `sudo -E apt install`, `bash -c 'git push'`, `"quoted path"` → all ask. Tests in Task 2.
3. **Two answers at once** (notification button and app click within a second) → the first wins, the second sees "already answered", the tool runs or not exactly once. Test in Task 3 (`second_decision_is_already_decided`) and Task 4 (`notification_after_app_decision_changes_nothing`).
4. **Run dies while a card is up** (Stop, crash, timeout) → the request becomes `cancelled`, the card and status segment go away. Tests in Task 4 (`runner_cancels_pending_on_exit`) and Task 5 (`app_start_cancels_orphans`).
5. **Job close to its timeout** → deadline capped; under 2 minutes refused at once with the exact reason. Test in Task 4 (`deadline_capped_by_job_time_left`, `too_little_time_refuses_at_once`).

---

## Waves

| Wave | Tasks | Lanes |
|---|---|---|
| 0 | Task 0 (coordinator, real CLI, Jace's go given 2026-11-28) | — |
| 1 | Task 1, Task 2, Task 3 (independent) | `km-a`, `km-b`, `km-c` |
| 2 | Task 4, Task 5, Task 6 (all use Task 2 + 3 interfaces; Task 6 mocks Task 5's commands) | `km-a`, `km-b`, `km-c` |

---

### Task 0: Hook limits on the real CLI (coordinator)

**Files:** results go into spec §4.3 "Step 0 result".

- [ ] **Step 1:** With the scratch hook from 2026-11-28 (`HOOK_WAIT=600`, `timeout: 900`): a hold of 10 minutes is waited out and the deny obeyed.
- [ ] **Step 2:** `HOOK_WAIT=120`, `timeout: 60`: record what Claude does when the hook outlives its timeout (tool runs, or is refused). If it runs, the fail-closed margin in Global Constraints is mandatory (it is written as mandatory either way).
- [ ] **Step 3:** One MCP call (any harmless server already configured, or skip with a note): record the `tool_name` form in the hook input.
- [ ] **Step 4:** Write the three results into the spec and commit `docs(kronbot): ask-first step 0 limits`.

---

### Task 1: Trust policy back to standard, with a setter

**Files:**
- Create: `crates/kronloop-core/migrations/0014_trust_policy_standard.sql`
- Modify: `crates/kronloop-core/src/kronbot/repo.rs` (`create_kronbot` writes Standard), `crates/kronloop-core/src/memory/trust.rs` (doc comment at :34), `crates/kronloopctl/src/cli.rs` (`KronbotSettings`), `crates/kronloopctl/src/commands/kronbot_update.rs`, `src-tauri/src/commands/memory.rs`, `src/components/memory/SafetyPart.tsx`
- Test: the tests changed by `3e08826`/`74e6323` that assert the strict default; `crates/kronloopctl/tests/memory_cli.rs`; `src/components/memory/SafetyPart.test.tsx`

**Interfaces:**
- Consumes: `Repo::set_trust_policy(&self, bot_id: &str, policy: TrustPolicy) -> CoreResult<()>` (exists, `memory/settings.rs:110`); `memory_ops::refuse_in_run`.
- Produces: CLI flag `kronbot update <bot> --trust-policy standard|strict`; Tauri `memory_set_trust_policy(bot_id: String, policy: String) -> Res<Value>`; the bot's policy is already part of the memory settings read the Memory tab uses (add it there if missing, as `trust_policy: "standard" | "strict"`).

- [ ] **Step 1: Failing tests.** `new_bot_gets_standard_policy` (create a bot, read its policy → `Standard`); `migration_0014_turns_strict_back_to_standard` (insert a bot with `'strict'` before 0014, migrate, read `'standard'`; `schema_version` = `14`); CLI `kronbot_update_trust_policy_strict_round_trips` and `kronbot_update_trust_policy_refused_in_run` (with `KRONLOOP_RUN_ID` set → exit non-zero, policy unchanged); vitest `SafetyPart shows the trust setting and saves strict`.
- [ ] **Step 2:** Run them by filter; expect FAIL.
- [ ] **Step 3: Implement.** Migration: `UPDATE kronbots SET memory_trust_policy = 'standard' WHERE memory_trust_policy = 'strict';` and `schema_version` 14 (no owner could set strict: there was no setter). `create_kronbot` writes `Standard`. Flip the default-asserting tests from 4b9431d to standard; leave tests that set a policy explicitly alone. CLI flag `--trust-policy` with `value_parser = ["standard","strict"]`, refuses in a run, writes an audit row the way other Kronbot updates do (`audit/kronbot_events.rs`), naming field `memory_trust_policy`. Tauri command validates the value with `TrustPolicy::parse`. Safety part: a two-option segmented control "Edits by this bot" — Standard ("Skill and playbook edits go live; held when the instruction check fires or the run read web content") / Strict ("Skill, playbook and instruction edits wait for your review") — saving calls the command, then `invalidateAfter(qc, "memory-changed")`, with a toast on success and the error text on failure.
- [ ] **Step 4:** Rerun the tests by filter, plus `cargo test -p kronloop-core --offline --lib memory::trust`, `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --offline -- -D warnings`, `pnpm typecheck`; expect PASS/clean.
- [ ] **Step 5: Commit** `feat(kronbot): trust policy back to standard, setter in CLI and app`.

---

### Task 2: The rule matcher (pure, no database)

**Files:**
- Create: `crates/kronloop-core/src/ask/mod.rs`, `crates/kronloop-core/src/ask/shell.rs`, `crates/kronloop-core/src/ask/matcher.rs`
- Modify: `crates/kronloop-core/src/lib.rs` (`pub mod ask;`)
- Test: unit tests in both files

**Interfaces:**
- Produces:
  - `pub enum RuleKey { DeleteFolders, PushGit, SendMessages, SpendMoney, RunAsAdmin, InstallSoftware, Custom(String) }` with `as_str(&self) -> String` (the stored keys in Global Constraints), `parse(&str) -> Option<RuleKey>`, `label(&self) -> &str`, `why(&self) -> &str`.
  - `pub struct Rule { pub key: RuleKey, pub enabled: bool, pub pattern: Option<String> }`
  - `pub struct ToolCall { pub tool: String, pub input: serde_json::Value, pub cwd: Option<PathBuf> }` and `ToolCall::from_hook_json(&serde_json::Value) -> Option<ToolCall>` (Claude hook input: `tool_name`, `tool_input`, `cwd`).
  - `pub struct Match { pub rule: RuleKey, pub summary: String }` — `summary` is the command (Bash), the file path (file tools) or the tool name plus its first string argument (MCP), at most 500 chars.
  - `pub fn check(call: &ToolCall, rules: &[Rule]) -> Option<Match>` — first enabled rule that matches, in the order of the key list.
  - `pub fn input_hash(call: &ToolCall) -> String` — hex SHA-256 of `tool` + `\n` + canonical JSON of `tool_input` with runs of whitespace inside string values collapsed to one space.
  - `shell::simple_commands(cmd: &str) -> Vec<Vec<String>>` — words of each simple command.

- [ ] **Step 1: Failing tests (table-driven, one row per line).**
  - `delete_folders_matches`: `rm -rf x`, `rm -Rf x`, `rm -fr x`, `rm --recursive x`, `rm -r "my folder"`, `cd a && rm -rf b`, `rmdir x`, `find . -name '*.tmp' -delete`, `find . -exec rm {} \;`, `git clean -fdx`, `sudo rm -rf /tmp/x` (key order puts `DeleteFolders` before `RunAsAdmin`), `bash -c 'rm -rf x'`, `nohup rm -r x &`, `env A=1 rm -r x`, `xargs rm -r`.
  - `delete_folders_passes`: `rm file.txt`, `rm -f a b`, `ls -r`, `echo rm -rf x`, `git rm -r --cached x` *(a `git` subcommand, not `rm`)*.
  - `push_git_matches`: `git push`, `git push --force origin main`, `git -C repo push`, `git -c x=y push`, `git push --delete origin b`, `gh repo delete x`, `gh release create v1`. Passes: `git pull`, `git status`, `echo git push`.
  - `send_messages_matches`: Bash `mail -s x a@b`, `sendmail a@b`, `mutt a@b`; MCP `mcp__gmail__send_email`, `mcp__slack__post_message`, `mcp__telegram__reply`, `mcp__x__create_message`. Passes: `mcp__gmail__search_threads`.
  - `spend_money_matches`: `mcp__stripe__create_charge`, `mcp__stripe__refund`, `mcp__stripe__create_payment_link`, `mcp__mollie__create_payment`. Passes: `mcp__plugin_revenuecat_RevenueCat__create-product`, `mcp__stripe__list_customers`. Rule: the MCP server part of the name contains `stripe`, `revenuecat`, `paypal` or `mollie`, **and** the tool part contains `charge`, `refund`, `pay`, `purchase` or `invoice`.
  - `run_as_admin_matches`: `sudo ls`, `sudo -E apt install x`, `su -c x`, `doas x`, `pkexec x`; file tools `Write`/`Edit` with `file_path` under `/etc/`, `/usr/`, `/boot/`, `/var/lib/`.
  - `install_software_matches`: `apt install x`, `apt-get remove x`, `dpkg -i x.deb`, `snap install x`, `flatpak install x`, `brew install x`, `brew upgrade`, `npm i -g x`, `npm install --global x`, `pnpm add -g x`, `yarn global add x`, `pip install --user x`, `cargo install x`. Passes: `npm install`, `pnpm add x`, `apt list`, and `pip install x` without `--user` (the hook cannot see whether a virtual env is active; documented pass, spec §4.2 narrowed accordingly).
  - `custom_pattern_matches`: pattern `terraform apply` matches `terraform apply -auto-approve`, `cd x && terraform apply`; does not match `terraform plan`.
  - `disabled_rule_does_not_match`; `first_matching_rule_wins_in_key_order`.
  - `known_passes_are_documented`: `python -c "import shutil; shutil.rmtree('x')"`, `sh ./cleanup.sh`, `$CMD`, `eval "$X"` → `None` (asserted, with a comment pointing at spec §8).
  - `input_hash_ignores_whitespace_runs` (`git  push` and `git push` equal) and `input_hash_differs_by_tool`.
- [ ] **Step 2:** `cargo test -p kronloop-core --offline --lib ask::` → FAIL.
- [ ] **Step 3: Implement.** `shell.rs`: a small tokenizer for single quotes, double quotes, backslash escapes; separators `;` `&&` `||` `|` `&` newline; `$(…)` and backticks are read as their own simple commands; a simple command whose first word is `bash`/`sh`/`zsh` with `-c '<literal>'` is replaced by the commands of the literal (one level); leading `VAR=value` words and the prefixes `env`, `nice`, `nohup`, `time`, `command`, `xargs`, `sudo`* are skipped for matching the **next** word (*`sudo`/`doas` still trigger `RunAsAdmin` on their own). Git global options before the subcommand (`-C <dir>`, `-c <k=v>`, `--git-dir=…`, `--work-tree=…`, `--no-pager`) are skipped. No crate dependency beyond what `kronloop-core` has (add `sha2` only if not present; check `Cargo.toml`).
- [ ] **Step 4:** Rerun → PASS; fmt and clippy clean.
- [ ] **Step 5: Commit** `feat(kronbot): ask-first rule matcher`.

---

### Task 3: The ask store, migration 0015 and the job field

**Files:**
- Create: `crates/kronloop-core/migrations/0015_ask_first.sql`, `crates/kronloop-core/src/ask/store.rs`
- Modify: `crates/kronloop-core/src/job.rs` (`Job`, `NewJob`, the update struct), the job insert/update/select code in `crates/kronloop-core/src/db.rs`, `crates/kronloop-core/src/ask/mod.rs` (add `pub mod store;` — Task 2 creates `mod.rs`; if Task 3 merges first it creates `mod.rs` with only `pub mod store;` and Task 2's merge adds its lines)
- Test: unit tests in `store.rs`; job tests in `db.rs`/`job.rs`

**Interfaces:**
- Produces (all on `Repo`, all `CoreResult`):
  - `ask_rules_list() -> Vec<StoredRule>`; `ask_rule_set_enabled(key: &str, enabled: bool)`; `ask_rule_add_pattern(pattern: &str) -> StoredRule` (key `custom:<uuid>`; refuses empty or > 200 chars or control characters); `ask_rule_remove(key: &str)` (custom only; built-in keys refused).
  - `StoredRule { key: String, enabled: bool, pattern: Option<String> }` and `fn to_rules(&[StoredRule]) -> Vec<ask::matcher::Rule>` lives in Task 2's module once both are merged; until then Task 3 exposes strings only.
  - `ask_create(new: &NewAsk) -> AskRequest` where `NewAsk { run_id, kronbot_id: Option<String>, chat_turn_id: Option<String>, tool, input, input_hash, rule_key, cwd: Option<String>, deadline_at: Option<i64> }`.
  - `ask_decide(id: &str, decision: AskDecision, by: &str) -> DecideOutcome` where `AskDecision { Allowed, Denied, TimedOut, Cancelled }` and `DecideOutcome { Decided(AskRequest), AlreadyDecided(AskRequest), NotFound }` — one `UPDATE … WHERE id = ? AND state = 'pending'`.
  - `ask_get(id) -> Option<AskRequest>`; `ask_list_pending() -> Vec<AskRequest>` (newest first); `ask_list_for_run(run_id) -> Vec<AskRequest>`; `ask_cancel_pending_for_run(run_id, by: &str) -> u64`; `ask_cancel_orphans() -> u64` (pending rows whose run's status is not `running`).
  - `take_preallowed(run_id: &str, input_hash: &str) -> bool` — `UPDATE runs SET preallowed_ask_id = NULL WHERE id = ? AND preallowed_ask_id IN (SELECT id FROM ask_requests WHERE input_hash = ?)`; true when one row changed.
  - `AskRequest` = the row (spec §5) as a `serde::Serialize` struct, times as epoch ms.
  - `Job.ask_first: bool`; `NewJob.ask_first: Option<bool>`; the update struct's `ask_first: Option<bool>`.
- [ ] **Step 1: Failing tests.** `migration_0015_seeds_six_enabled_rules`; `second_decision_is_already_decided`; `decide_unknown_id_is_not_found`; `cancel_pending_for_run_leaves_decided_rows`; `cancel_orphans_only_touches_runs_not_running`; `take_preallowed_is_single_use` (second call false); `custom_pattern_validation` (empty, 201 chars, `\n` refused); `builtin_rule_cannot_be_removed`; `new_kronbot_job_defaults_to_ask_first` (Claude runtime, `ask_first: None` → true); `plain_job_defaults_to_no_ask_first`; `ask_first_with_skip_permissions_is_refused`; `ask_first_on_codex_is_refused` (message exactly "Full access, ask first needs Claude Code.").
- [ ] **Step 2:** Run by filter (`cargo test -p kronloop-core --offline --lib ask::store` and the job test names) → FAIL.
- [ ] **Step 3: Implement.** Migration `0015_ask_first.sql`: the two tables of spec §5 exactly; `INSERT` the six built-in rules enabled; `ALTER TABLE jobs ADD COLUMN ask_first INTEGER NOT NULL DEFAULT 0`; `ALTER TABLE runs ADD COLUMN preallowed_ask_id TEXT`; `schema_version` 15. Every decision also emits an audit event `ask.decided` with request id, rule key, run id, decision and `by` (add an emitter next to `audit/kronbot_events.rs`).
- [ ] **Step 4:** Rerun → PASS; the three golden tests by name → PASS; fmt, clippy clean.
- [ ] **Step 5: Commit** `feat(kronbot): ask-first store, migration 0015, job field`.

---

### Task 4: The runner — Claude arguments, the hook mode, notifications

**Files:**
- Create: `crates/kronloop-run/src/ask_hook.rs`, `crates/kronloop-run/src/ask_watch.rs`, `crates/kronloop-run/tests/ask_first.rs`
- Modify: `crates/kronloop-run/src/main.rs` (`parse_cli`: `[flag] if flag == "--ask-first"` → `Mode::AskFirst`; job mode accepts `--preallow <ask_id>`), `crates/kronloop-core/src/kronbot/invocation.rs` (`build_invocation`, `build_invocation_layout2`), `crates/kronloop-core/src/memory/notifier.rs` (ask notification command)
- Test: `crates/kronloop-run/tests/ask_first.rs` (uses `tests/fixtures/fake-claude/fake-claude.sh` with `FAKE_CLAUDE_SCRIPT` to call the hook command from `--settings`), unit tests in `invocation.rs` and `notifier.rs`

**Interfaces:**
- Consumes: Task 2 `check`, `ToolCall::from_hook_json`, `input_hash`, `RuleKey::why`; Task 3 store functions and `Job.ask_first`.
- Produces:
  - `pub fn ask_first_args(runner_path: &Path, hook_timeout_s: u64) -> Vec<String>` in `invocation.rs` → `["--permission-mode", "bypassPermissions", "--settings", <json>]`, json = `{"hooks":{"PreToolUse":[{"matcher":"*","hooks":[{"type":"command","command":"<shell-quoted runner path> --ask-first","timeout":<hook_timeout_s>}]}]}}`. Used instead of `--allowed-tools` / skip flags when `job.ask_first`; never for maintenance invocations.
  - `pub fn ask_command(os: &str, title: &str, body: &str, give_up_s: u64) -> CoreResult<(&'static str, Vec<String>)>` in `notifier.rs`: Linux `notify-send --app-name=Kronloop --wait --action=deny=Deny --action=allow=Allow\ once --expire-time=<give_up_s*1000> <title> <body>` (stdout `deny`/`allow`, empty = dismissed); macOS `osascript -e 'display dialog <body> with title <title> buttons {"Deny","Allow once"} default button "Deny" giving up after <give_up_s>'` (stdout `button returned:Allow once`); Windows → `Err` "not supported yet".
  - Hook stdout for deny (exact): `{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"<reason>"}}`; allow = exit 0, no output.
- [ ] **Step 1: Failing tests.**
  - `invocation`: `ask_first_job_gets_bypass_and_hook_settings` (args contain `bypassPermissions`, `--settings`, the hook command with the quoted runner path, `timeout` = 15·60 + 120; no `--allowed-tools`, no `--dangerously-skip-permissions`); `maintenance_invocations_never_get_the_hook`; goldens untouched.
  - `ask_first.rs` (all with a temp data dir, fake clock where times matter, no sleeps over 2 s):
    - `no_match_allows_silently` (hook exits 0, no stdout, no row).
    - `match_creates_pending_and_waits_then_allow` (decide `Allowed` from the test after 200 ms → exit 0, no stdout).
    - `deny_prints_reason` (decide `Denied` → exact JSON with "Refused by your owner.").
    - `deadline_capped_by_job_time_left` (job `timeout_sec` 600 started 300 s ago → `deadline_at` = start + 540 s).
    - `too_little_time_refuses_at_once` (90 s left → deny JSON with "Refused: the job has too little time left to ask.", row `timed_out`).
    - `timeout_refuses_with_minutes` (with `KRONLOOP_FAKE_NOW_MS` past the deadline → "Refused: no answer within 15 minutes.", row `timed_out`, by `timeout`).
    - `hook_answers_deny_before_its_own_timeout` (debug override `KRONLOOP_ASK_HOOK_TIMEOUT_S=3` → answers deny within 3 s − margin scaled; the margin is `min(30 s, timeout/4)` so the test can be short).
    - `missing_run_id_denies` and `bad_json_denies` ("Refused: Kronloop could not check this action.").
    - `preallowed_allows_once` (run with `--preallow <id>`; first identical call allowed, row `allowed` by `preallowed`; second identical call asks).
    - `runner_cancels_pending_on_exit` (child exits while a request is pending → row `cancelled`, by `run_ended`).
    - `notification_after_app_decision_changes_nothing` (decide in the store, then feed the watcher a fake notifier that prints `allow` for a request already `Denied` → still `Denied`).
    - `watcher_notifies_once_per_request` (fake notifier binary via `DesktopNotifier::with_path` pattern counts calls).
  - `notifier`: `ask_command_linux_has_two_actions`, `ask_command_macos_uses_dialog_buttons`, `ask_command_windows_refused`.
- [ ] **Step 2:** `cargo test -p kronloop-run --offline --test ask_first` and the unit filters → FAIL.
- [ ] **Step 3: Implement.**
  - `ask_hook.rs` (`Mode::AskFirst`): read stdin (cap 1 MiB), env `KRONLOOP_RUN_ID` / `KRONLOOP_DATA_DIR`; open the repo; preallowed check; rules → `check`; no match → exit 0. Match → mask injected secrets in `summary` (the run's secret values, as the log writer does), `ask_create`, append the run log line `<log_stamp>  ask first: <summary>  (rule: <label>)`, poll `ask_get` every 500 ms until decided or `min(deadline, hook deadline − margin)`; then print the answer. Any error → deny with the "could not check" reason. The hook never sends notifications (the clean environment has no session bus).
  - `ask_watch.rs`: a task started by the runner beside the child for `ask_first` jobs; every 1 s lists pending requests of its run; for each new one runs `ask_command` with the runner's own environment (it has the desktop session), maps `allow`/`deny` to `ask_decide(…, "notification")`; when the request is decided elsewhere, kills that notifier child (Linux: closes via the id from `notify-send -p` is **not** required; killing the process is enough for v1). When the notifier setting is `none`, no notification.
  - Runner exit path: `ask_cancel_pending_for_run(run_id, "run_ended")` after the child ends, whatever the outcome; log line per cancelled request.
  - Untested CLI version: `pub const ASK_FIRST_CHECKED_CLAUDE: &[&str] = &["2.1.332"]` in `kronloop-core::ask`; health adds a Warn segment "Claude Code <v> not checked with Ask me first" when an `ask_first` job exists and the installed version is not in the list (test `health_warns_on_unchecked_claude_version`). It warns only; runs go on.
  - `main.rs`: hook timeout constant `ASK_JOB_WAIT_S = 900`, hook `timeout` = `ASK_JOB_WAIT_S + 120`; debug-only `KRONLOOP_ASK_HOOK_TIMEOUT_S`.
- [ ] **Step 4:** Rerun → PASS; `--test integration` and `--test memory_layout2` by filter for plain jobs → PASS; goldens; fmt, clippy.
- [ ] **Step 5: Commit** `feat(kronbot): ask-first hook mode, Claude args, notifications with buttons`.

---

### Task 5: `kronloopctl ask` and the Tauri commands

**Files:**
- Create: `crates/kronloopctl/src/commands/ask.rs`, `crates/kronloopctl/tests/ask_cli.rs`, `src-tauri/src/commands/ask.rs`
- Modify: `crates/kronloopctl/src/cli.rs`, `crates/kronloopctl/src/commands/mod.rs`, `crates/kronloopctl/src/commands/job_add.rs` and `job_update.rs` (`--ask-first on|off`), `src-tauri/src/commands/mod.rs`, `src-tauri/src/lib.rs` (register; app start calls `ask_cancel_orphans`), `src-tauri/src/commands/jobs.rs` (job DTO carries `ask_first`)
- Test: `crates/kronloopctl/tests/ask_cli.rs` (through `tests/support/mod.rs`), unit tests in `src-tauri/src/commands/ask.rs`

**Interfaces:**
- Consumes: Task 3 store.
- Produces:
  - CLI: `kronloopctl ask list [--json]`, `ask allow <id>`, `ask deny <id>`, `ask rules [--enable <key>] [--disable <key>] [--add-pattern <text>] [--remove <key>] [--json]`, `ask again <id>` (starts the request's job now with `--preallow <id>`). `allow`, `deny`, `again` and rule changes refuse inside a run. Text output in device time. Exit codes as the rest of the CLI (`exit.rs`); "already answered" exits 0 with that text.
  - Tauri (names fixed; Task 6 mocks them): `ask_list_pending() -> Vec<AskRequest>`, `ask_list_for_run(run_id) -> Vec<AskRequest>`, `ask_decide(id, decision: "allow"|"deny") -> { outcome: "decided"|"already_decided"|"not_found", request }`, `ask_rules_list() -> Vec<StoredRule>`, `ask_rule_set_enabled(key, enabled)`, `ask_rule_add_pattern(pattern) -> StoredRule`, `ask_rule_remove(key)`, `ask_run_again(id) -> { run_started: bool }`.
- [ ] **Step 1: Failing tests.** CLI: `ask_list_shows_pending_in_device_time`, `ask_allow_then_deny_says_already_answered`, `ask_allow_refused_in_run`, `ask_rules_add_and_remove_pattern`, `ask_rules_cannot_remove_builtin`, `job_add_ask_first_on_codex_refused`, `ask_again_starts_job_with_preallow` (fake scheduler on PATH, asserts the argv). Tauri: `app_start_cancels_orphans`, `ask_decide_maps_outcomes`.
- [ ] **Step 2:** Run by filter → FAIL.
- [ ] **Step 3: Implement** on the Task 3 store; `ask again` uses the existing run-now path with the extra `--preallow <id>` argument and only for `timed_out` or `denied` requests.
- [ ] **Step 4:** Rerun → PASS; fmt, clippy.
- [ ] **Step 5: Commit** `feat(kronbot): kronloopctl ask and desktop ask commands`.

---

### Task 6: Desktop screens

**Files:**
- Create: `src/components/AskCard.tsx`, `src/components/AskCard.test.tsx`, `src/components/AskFirstSettings.tsx`, `src/components/AskFirstSettings.test.tsx`
- Modify: `src/lib/queries.ts` (hooks), `src/lib/invalidate.ts` (`"ask-changed"`), `src/types/relay.ts` (`AskRequest`, `StoredRule`, `Job.ask_first`), `src/routes/Home.tsx`, `src/components/StatusBar.tsx`, `src/routes/RunDetail.tsx`, `src/routes/Settings.tsx`, `src/routes/Editor.tsx`
- Test: `Home.test.tsx`, `StatusBar.test.tsx`, `Editor.test.tsx`, new tests above, a `RunDetail` test file if none exists

**Interfaces:**
- Consumes: Task 5's Tauri command names and shapes (mock them in tests until Task 5 merges).
- Produces: `useAskPending()` (`refetchInterval: 2000`, because requests are written by another process), `useAskForRun(runId)`, `useAskDecide()`, `useAskRules()` and its mutations, `useAskRunAgain()`.
- [ ] **Step 1: Failing tests.**
  - `AskCard`: renders bot, command (mono), "Why it asks <why> · rule: <label>", folder, footer text with the deadline in device time for jobs ("If you don't answer by 22:29 (15 min), it's refused and the job goes on without it."); "Allow once" calls `ask_decide(id,"allow")`; on `already_decided` shows "Already answered" and disappears after refetch; on error shows the error text and keeps the buttons.
  - `Home`: "Waiting for you" block with count only when pending > 0.
  - `StatusBar`: amber segment "1 waiting for you" / "2 waiting for you"; click navigates to Home; absent at 0.
  - `RunDetail`: with a `timed_out` request → status "Finished, 1 action refused", amber callout with the exact command and rule, buttons "Run again, allow this once" (calls `ask_run_again`) and "Dismiss" (hides the callout for this view only).
  - `AskFirstSettings`: six switches with labels and examples from screen 05; toggling calls `ask_rule_set_enabled`; add pattern; remove own pattern; built-in rules have no remove button; "How long a bot waits": "In chat — until you answer" (shown as "comes with chat"), "Jobs and night runs — 15 min, then refused".
  - `Editor`: field "Permissions" with "Full access, ask first" / "Tool list" / "Skip all checks"; new Kronbot job defaults to the first; tools field only visible for "Tool list"; with notifier `none` and ask-first chosen, the hint "You won't be told when a job asks — turn on desktop alerts" with a link to Owner → Alerts; non-Claude runtime disables "Full access, ask first" with "Needs Claude Code".
- [ ] **Step 2:** `pnpm test -- --run AskCard AskFirstSettings Home StatusBar RunDetail Editor` → FAIL.
- [ ] **Step 3: Implement** to screens 01, 03, 04, 05 (`design/approvals/png/`); orange only on the waiting card border, its "WAITING FOR YOU" caps and the count dot; buttons via the existing button components. Every mutation: `invalidateAfter(qc, "ask-changed")`, toast on success, error text on failure.
- [ ] **Step 4:** Rerun → PASS; `pnpm typecheck` clean; whole vitest run (`pnpm test -- --run`, quick) → PASS.
- [ ] **Step 5: Commit** `feat(kronbot): ask-first cards, Home block, status segment, run page, settings, editor field`.

---

## After the last merge (coordinator)

- Rerun by filter: every test named in this plan, the three goldens, fmt, clippy, typecheck, vitest.
- Update `KM-HANDOFF.md` (top section) and the spec's status line; Jace's hand check in the preview (`~/.cache/kronbot-preview/run-preview.sh`, his OK first): a job with "Full access, ask first" asking for `git push` on a throwaway repo, answered once by the notification and once in the app, and once left to time out with a short debug wait.
- Not in this plan: the chat card (built with P3 on Task 3's store), Gemini/Codex removal and the Ollama local model (separate change), "Contained".
