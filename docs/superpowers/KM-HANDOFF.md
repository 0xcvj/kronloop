# Kronbot memory — handoff after M2 (all tasks merged, full suite green, hand checks open)

Written 2026-11-20 at the end of the M1 build session. Updated 2026-11-22 after the first M2 task. Updated 2026-11-24 after M2 wave 2.2 (Tasks 18–20 merged); the session stopped there on Jace's instruction. Updated 2026-11-24 in a second session after M2 waves 2.3–2.5: Tasks 21–24 are merged, so every M2 task is built. Updated 2026-11-27: the full suite ran on the M2 code, and the memory code moved from UTC days to device time (Jace's decision). **Start reading at "Session 2026-11-27 (day)" just below; older state follows.**

## Session 2026-11-29 (12:50–13:55 CET): Kronloop on a server, built and merged locally. START HERE

**UPDATE 16:15 CET, START HERE (supersedes 14:50):**

**Merged (`--no-ff`) on `feat/kronbot-memory`:**
- `km/srv-app` `9f2169f`: the app masks secret env values (`secrets::mask_job_env` / `unmask_env` in core; `save_patch` keeps stored values). The app reconcile runs the lock-based close (`run::close_stale_runs_unlocked`; `JobLock` moved to core).
- `km/srv-small` `c6c01de`: Ctrl-C restores echo, exit 130; `allow_list_change` from the CLI (helper in core `audit/job_events.rs`); tighter export path pattern.
- `km/srv-pkg`:
  - `scripts/package-cli.sh [--container]`: CLI tarball, glibc 2.34.
  - `kronloopctl uninstall [--delete-data] [--yes]`.
  - doctor: unit drift, a `systemctl --user show-environment` call, 3 s secret reads.
  - README: server install, upgrading, uninstall.
- `km/srv-runner`:
  - `runs` / `logs` / `runs prune` / `runs retention`.
  - Log retention: 90 days, the last 20 per job are always kept.
  - The `webhook` notifier through curl (URL = secret `KRONLOOP_ALERT_URL`); `alerts set|show|test`. Job failures alert.
  - Boot wait (uptime < 10 min → network probe, at most 120 s, plus 0–60 s jitter), after the job lock.
- `b65c595`: SIGPIPE fix in `package-cli.sh` (`head -n 1` → `sed -n 1p`; it failed once with exit 141).

**Full suite on the merged tree (before `b65c595`, scripts only after that):**
- Rust 1192 passed / 0 failed / 1 ignored (55 targets).
- vitest 216/216.
- typecheck, fmt, clippy `-D warnings` and check-no-unknown-context clean.

**0.8.2 rebuilt from the final code.** Files are in `target/coord/release-0.8.2/`, with `SHA256SUMS`:

| File | sha256 |
|---|---|
| `Kronloop_0.8.2_amd64.deb` | `fb351185…36e2` |
| `Kronloop-0.8.2-1.x86_64.rpm` | `006a1c4a…5293` |
| `kronloop-cli-0.8.2-x86_64-linux.tar.gz` | `ebfee571…88a3` (both binaries GLIBC_2.34; `kronloopctl --version` = 0.8.2) |

**NOT pushed, no tag, no release.** Each needs Jace's word.

**Open small follow-ups:**
- No alert throttling.
- The app's Owner page offers only Off/Desktop; webhook is set from the CLI only.
- `memory config --notifier` still `none|desktop`.
- `import` writes no `allow_list_change` row.
- The CLI's `job update --env` / `import` don't check for `<secret>`.
- SIGTERM/SIGHUP during the hidden prompt.
- A spawn error leaves the run open with no alert.
- Uninstall also switches memory sleep off.
- rpm package name in uninstall's removal line is unverified.
- `shellcheck` not installed.
- Doctor can stay stuck at exit if a keyring read hangs.

**UPDATE 14:50 CET, START HERE:**
- **Fixes lane `km/srv-fixes` merged** (`4d1db18`):
  - `job get`/`update --json` mask secret-named env values as `<secret>`.
  - `kronloopctl secret adopt <job>|--all`.
  - Doctor warns on plain-text secrets in env.
  - The runner closes stale running rows under the job lock. Reconcile does it too, lock-based, which also covers disabled jobs: the cause of the 19 Nov stuck run was that reconcile scanned only enabled jobs.
  - `--json` honoured or refused per command.
  - Parser errors exit 64.
  - Exit-code table in `--help` and README.
  - README "Server setup" section.
  - App copy "your secret store" (approved by Jace).
- **Full suite on `4d1db18`, Jace's go:**
  - `cargo test --workspace --offline --no-fail-fast`: 1131 passed, 0 failed, 1 ignored, 49 targets.
  - vitest 216/216 in 30 files.
  - typecheck clean; fmt clean; clippy clean on lanes.
- **v0.8.2 bumped (`bf40057`) and built locally** with `stage-sidecar --release` + `pnpm tauri build --bundles deb,rpm`.
  - Files are in `target/coord/release-0.8.2/` (deb `c4c539e7…7681`, rpm `e5dc0653…c9`, `SHA256SUMS`).
  - The kronloopctl binary needs glibc 2.39.
- **NOT pushed, no tag, no GitHub release:** each needs Jace's word.
- **Decision (Jace 2026-11-29):** server-key approvals for ask-first are NOT built. No real boundary without a separate OS user; possible later on grndlab as its own spec.
- **App still sends real env values to the UI:** `src-tauri/src/commands/jobs.rs`, `kronbots.rs:114`. The app's own reconcile has no lock-based close yet.


**Why:** Jace is moving his Kronloop jobs from the laptop to `grndlab` (headless Debian 13, 24/7, glibc 2.41) before he leaves on Fri 2026-12-04, and wants the move to follow the same path any new user would. Spec: `docs/superpowers/specs/2026-11-29-kronloop-server-setup-design.md`, approved by Jace ("build"; he added Kronbot export and asked for onboarding to choose keyring or file).

**State:** `feat/kronbot-memory` = `356be3a` (local, NOT pushed; origin/main = `41b9447`; local `main` NOT moved). Merged `--no-ff`:
- `km/srv-secrets` (`267a099`): `FileBackend` (`<data>/secrets.json`, 0600, lock + rename), `secrets_backend` setting, `open_backend` at all call sites, shared `store_secret`/`remove_secret`/`secret_states`/`switch_store`, status segment "Secrets", `kronloopctl secret list|set|delete|backend [--move]`.
- `km/srv-doctor` (`bab4f81`): `kronloopctl setup` and `kronloopctl doctor [--json]`. Claude checks run with the unit's PATH/HOME (`systemd_driver::UNIT_PATH`). Missing linger is `fail`. Includes the token hint and the `ANTHROPIC_API_KEY` warning.
- `km/srv-export` (`be8d610`): `export`/`import` (layout 1 Kronbots included, layout 2 refused), `job add/update --secrets`, the post-run hook gets the injected secrets, and hook output is masked (security review finding, fixed in `55aea79`).
- Coordinator: `mod.rs` conflict resolved, rustfmt commit, spec updates.

**Checks I reran myself on the merged tip:**
- `cargo fmt --check` clean.
- `cargo clippy --workspace --all-targets --offline -D warnings` exit 0.
- check-no-unknown-context OK.
- kronloopctl: doctor_cli 11/0, transfer_cli 13/0, secret_cli 4/0, job_secrets_cli 5/0, job_add 4/0, job_update 8/0, exit_codes 4/0.
- On the lane branches, from the lanes and partly rerun: core secrets 21/0, health 34/0, Tauri `--lib commands::` 59/0, scheduler systemd 32/0, kronbot 13/0, memory_cli 30/0, run integration hook/file_store 6/0.
- **Full workspace suite NOT run** (needs Jace's go). **The app has not been built or opened** on this code. Nothing has run on grndlab.

**Not verified:** the hidden prompt of `secret set` on a real terminal (Ctrl-C leaves echo off); `setup`'s recommendation on a real headless box (the test keyring always answers); `claude auth status` with a real `CLAUDE_CODE_OAUTH_TOKEN` (it says loggedIn for any token).

**Open for Jace:**
- His go for the full suite.
- Version bump 0.8.2 + local Linux build + push + GitHub release (each needs his word).
- App copy "Stored in the OS keyring" (`SecretsPanel.tsx`, `SecretRow.tsx`) is wrong with the file store. A suggested line was given to him; not changed.
- Layout 2 Kronbot export (own spec later).
- Later list in spec section E: `runs`/`logs`, notifier failure alerts, a CLI-only package, unit repair on upgrade, `uninstall`, log retention, catch-up jitter, README.

**Follow-ups (small):**
- Restore echo on Ctrl-C in `prompt_hidden`.
- `job update --secrets` writes no `allow_list_change` audit row (the app does).
- Per-job secret reads in doctor have no timeout.
- Doctor's scheduler check only reads the unit folder.
- Prompt path pattern can give false hits.
- Kronloopctl tests need `cargo build -p kronloop-run` first in a fresh worktree.

**Known confusions:**
- A disabled job has no scheduler unit at all, so "import disabled, then `systemctl --user start`" is impossible. The move is: disable on laptop → `import --enable` on grndlab → start the `.service` once → check the run row.
- `kronloop.env` in the laptop's data dir is not read by any Kronloop code.
- Jace's `metrics-daily`/`inbox-nightly` have secret VALUES in `jobs.env` (known bug); export drops them and lists them.
- The laptop's disk filled (100%) mid-lane on 2026-11-29: the six worktrees' `target/` folders held 213 GB. I deleted `target/` in km-b, km-d (before reuse) and km-e (before reuse).

**How lanes ran:**
- Worktrees: `relay-km-a` (`km/srv-secrets`), `relay-km-d` (`km/srv-doctor`), `relay-km-e` (`km/srv-export`, no node_modules). Opus lanes.
- Two lanes stalled "waiting on background work" after my messages; a "rerun in the foreground" message fixed both.
- The export lane asked one good question (layout 2), answered with option A.

**Next session starts:** ask Jace for the full suite → bump 0.8.2 (like `03cdd4a`) → local Linux build (Actions minutes used up) → on his word push + release → on grndlab: install .deb, `kronloopctl setup --secrets file`, Claude Code login, clone vault, then the move procedure above for `metrics-daily`, `inbox-nightly`, `threads-token-refresh`.

## Session 2026-11-28 (evening, 17:30–20:00 CET): released v0.8.1 (Linux), README, Windows paused — START HERE

**State:** `main` = `feat/kronbot-memory` = origin = `41b9447` (README) on top of `03cdd4a` (v0.8.1 bump); this handoff commit is local only. Tags `v0.8.0` (`11f0a7b`, GitHub build FAILED: macOS x86_64 target missing from the pinned 1.95 toolchain; no release) and `v0.8.1` (`03cdd4a`). **Release v0.8.1 is PUBLISHED** (https://github.com/0xcvj/kronloop/releases/tag/v0.8.1): Linux `.deb`, `.rpm`, `SHA256SUMS`, built by Jace locally at `03cdd4a` and uploaded with `gh release create --verify-tag`; the tag's Actions build failed because the month's Actions minutes are used up. Jace installed his local 0.8.0 `.deb` over 0.7.1 (backup `~/kronloop-backup-2026-11-28`); same app as 0.8.1.
**Checks:** full suite on the merged code: Rust `cargo test --workspace --no-fail-fast` 1068 passed / 0 failed / 1 ignored; vitest 216 (215 + one stale test `live.test.tsx` fixed in `32ca300`).
**Fixed this evening:** `e066f8d` release.yml adds the matrix targets to the pinned toolchain (`rustup target add`). README for 0.8 (`41b9447`).

**Rules added:** push with `[skip ci]` until CI is cut (macOS minutes count 10×, CI ran 3 OS twice per push: `main` + `feat/**`). The GitHub token can't read Actions (403): ask Jace to paste failing steps.

**Open for Jace**
1. macOS `.dmg`: his decision is to wait for the Actions minutes ("we will wait for the actions minutes and build the macos then"). Then run Release by hand (workflow_dispatch builds artifacts only, no release) on `v0.8.1` and upload the `.dmg` to the existing release, or re-run the tag build.
2. "cut CI": proposal = CI only on `main` + PRs, macOS/Windows only on demand/release. Not done.
3. "merge push" for `km/macos-ci-paths` `a23088a` in `~/dev/relay-km-c` (test `boxed_job_args_have_sandbox_block` expects `boxing::real(...)`, `real` now `pub(crate)`; ci.yml `--no-fail-fast` on the core+scheduler step). Reviewed, invocation 29/0 rerun; macOS never ran it.
4. **Secret in plain text (bug):** his real job `weekly-os-friday-reminder` has `GITHUB_TOKEN` (and other keys listed in `secret_keys`) as VALUES in `jobs.env`; `kronloopctl job get --json` prints them. He was told to revoke the token. Fix later: secrets only from the keyring, `job get` redacts env values.
5. **Stuck "Running…":** run `01a1f460-7afe-79d3-a283-e0eae846acbb` (19 Nov 16:15, empty log) still has no `ended_at` after he ran `kronloopctl reconcile`: reconcile does not close orphaned runs. Closing it = a write to his REAL database (his OK first); a real fix = the app/runner marks runs whose process is gone.
6. Windows: PAUSED by Jace ("pause the windows thing we will keep macos and linux for now"). Spec + his six answers on `docs/windows-wsl2` `1cadfee` in `~/dev/relay-km-b` (not merged). Nested virtualisation is on on his laptop. Part A also must fix `task_scheduler_driver.rs:95` (unknown cron → every minute).
7. Older: the `git push` ask-first hand check (skipped by him), chat P3 answers.

**Known confusions:** "mainline" = `main` (he said "merge to the mainline"); the preview's run page opens the last run, so check `runs.started_at` before reading a pasted log; `kronloopctl reconcile` repairs units and exec-layer failures, not runs left open.
**Lanes this evening:** `opus-implementer`: clear-fields (km-b), ask-copy (km-c), macOS CI paths (km-c), WSL2 spec (km-b, docs). Worktrees `~/dev/relay-km-a` (detached at `292d834`), `-km-b` (`docs/windows-wsl2`), `-km-c` (`km/macos-ci-paths`). The preview may still be running from `~/dev/relay-kronbot`.


## Session 2026-11-28 (14:45–16:55 CET): hand check in the preview, three editor/run bugs fixed on a branch — START HERE

**ADDED 17:25 CET — MERGED on his "merge to the mainline. run the test suite but cap it 3 minutes":** `km/fix-int` merged into `feat/kronbot-memory` (`1cd2b9e`) and local `main` fast-forwarded to it; then `32ca300` (coordinator, test-only: `src/lib/live.test.tsx` still expected the editor heading after Save). `main` = `feat/kronbot-memory` = `32ca300`, 108 ahead of origin `5286921`, **NOT pushed**. Suite with a 3-minute cap (17:18–17:21, in `~/dev/relay-km-a` detached at `1cd2b9e`): vitest 216 tests, 215 pass, 1 fail = that stale test (fixed, `live.test.tsx` 9/9 after); **Rust `cargo test --workspace` did not finish compiling within the cap: NO Rust full-suite result.** Next: a Rust full run without the cap (his go), then push + 0.8.0. **UPDATE 17:29: on his go, `cargo test --workspace --no-fail-fast` on `292d834` (in `~/dev/relay-km-a`, detached), 17:23–17:29: 1068 passed, 0 failed, 1 ignored (45 targets), exit 0.** Next: push + 0.8.0 on his word.

**ADDED 17:20 CET — open fixes done, ONE branch waits for his "merge": `km/fix-int` (`3c8f008`) in `~/dev/relay-km-a`** = `km/editor-cwd` + `km/clear-fields` (`2799297`, `a5997ec`, in `~/dev/relay-km-b`) + `km/ask-copy` (`6f07dc2`, `fa77235`, `02074d4`, `23ef68c`, in `~/dev/relay-km-c`), merges `--no-ff`, no conflicts. Jace: "run the open fixes, skip the hand check". Merging = fast-forward `feat/kronbot-memory` to `km/fix-int` after rebasing/merging over the handoff commits (`62e4e02` and this one; docs only).
- Clear fields: `kronloop_core::job::double_option` on every `Option<Option<_>>` of `JobPatch` (8 fields) and `KronbotPatch` (4); the Tauri per-field null workaround (it covered only kronbot_id/model/allowed_tools/runtime) is removed. `cwd`, `mcp`, `env`, `post_run_hook` did not clear before. CLI: no way to clear `--cwd` (only `--kronbot none`, `--folders none`); not added.
- Ask card / log: new rule key `protected_name` ("Change git or tool settings"; a protected name INSIDE the folders; outside still "Write outside its folders"; `rule_key` is free text, no migration; never stored as a rule); notification "<bot> wants to change git or tool settings"; card: "File" + path for Write/Edit/MultiEdit/NotebookEdit with a file icon, no location line for Bash, "Folder" for other tools; "Why it asks" = rule label only; Kronloop's own run-log lines tagged `KRL` (ask hook, memory bookkeeping, post-run hook notices, seven runner lines), CLI stderr stays `ERR`; the log viewer never styled tags, so no viewer change.
- Lane checks: clear-fields: fmt/clippy clean, core `job` 47 lib + others 0 failed, Tauri `commands::` 59, Editor 25. ask-copy: fmt/clippy clean, core `ask::` 84, `notifier::` 10, run lib 19, ask_first 27, integration 40, bins 20, kronloopctl ask_cli 7, vitest 28 (4 files). **Coordinator rerun:** on clear-fields core `job` 47/0, `commands::` 59/0; on `km/fix-int`: clippy `-D warnings` clean, ask_first 27/0, vitest AskCard+Editor+RunDetail 42/42, typecheck clean. Full suite not run.
- Unsure (lane calls): the "File" line repeats the path already in the code line (as briefed; one-line change to drop); MCP/other tools keep "Folder" + terminal icon; custom rules show only "Own pattern X"; `ruleWhy` in `src/lib/ask.ts` now unused; "outside its folders" wins when any form of the path is outside.

Jace started the preview himself (`~/.cache/kronbot-preview/run-preview.sh`, preview data only) and checked Boxed and ask-first by hand. He skipped the Runs on control and the old Gemini/Codex jobs ("no need"). Then: "fix those three first, a small job, then pause".

**Hand check results (preview, job `boxed-test` on Smoke Bot, folder `~/kronloop-box-test` = a throwaway `git init` repo with no remote):**
- Write outside its folders → card; Deny → nothing written ✅
- Read `~/.ssh/known_hosts` → refused at once, no card ✅
- Write tool into an existing `.git/hooks/x` → card, Deny, file absent ✅
- Shell `echo Hello > .git/hooks/x` → box blocked it, Claude asked to leave the box → "Run outside its box" card ✅ (Denied; file absent)
- Shell creating a NEW `.git/hooks/` in a folder without `.git` → no card (known limit, Boxed spec §8; put it in the 0.8.0 release notes)
- NOT done: ask-first `git push` (notification / in app / timeout), Settings → Ask me first, health with Ollama stopped, Runs on control, old Gemini/Codex jobs (the last two skipped by Jace).

**Fixed on branch `km/editor-cwd` in `~/dev/relay-km-a` (3 commits on `6e1ed23`, NOT merged, NOT pushed; waits for his "merge"):**
- `3b20d18` a Kronbot job with no working folder runs in its bot's folder (`Job::run_cwd`/`with_run_cwd` in `kronloop-core/src/job.rs`, applied once in `kronloop-run/src/main.rs` after `run_system_job`; `job_box` in `ask_hook.rs` uses the same rule). Before: it ran in the folder the Kronloop app was started from (preview: `~/dev/relay-kronbot/src-tauri`) and the box let it write there. `jobs.cwd` is never written.
- `578d178` the runner makes the bot folder if missing (four integration tests insert bots by SQL without one).
- `f68734c` Editor: "Working folder" field (after Model, every permission mode; empty = null; server `cwd` errors under it); Boxed always-included row shows it or "Its Kronbot's folder"; Save goes back to Home (failed save stays); the "Saved" text is gone.
- Lane checks: fmt + clippy `-D warnings` clean; kronloop-run lib 17, ask_first 26, integration 40, memory_layout2 36, long_run 14, sleep 3, fake_cli_fixtures 1, all 0 failed; core `invocation` 29, `job` 42; typecheck clean; Editor vitest 25/25. **Rerun by the coordinator:** ask_first 26/0, Editor 25/25, typecheck clean.

**Open for Jace**
1. "merge" for `km/editor-cwd` (the preview rebuilds from `~/dev/relay-kronbot` after the merge).
2. **Decision: clearing a field on a saved job does not work** (found by the lane, verified with a throwaway test): `JobPatch` in `kronloop-core/src/job.rs` uses `Option<Option<_>>` without a double-option deserializer, so `{"cwd":null}` = "no change". Same for `model`, `runtime`, `kronbot_id`, `post_run_hook` and the other such fields: choosing "None" for the Kronbot on a saved job probably doesn't clear it. Fix = a deserializer that keeps missing ≠ null, all such fields, check `kronloopctl`. Pre-existing, not done in this lane.
3. Copy/look list from the hand check (nothing changed): ask card says "Folder" for a file path, and "Folder: outside its box" for a command (drop the line there); terminal icon on a file write; "Why it asks" repeats itself; a protected name inside its own folder (`.git/hooks`) gets the reason "writes outside its folders"; the run log marks routine lines (ask first, sign-in warning) as ERR.
4. His Claude sign-in ends between 2026-12-01 and 2026-12-04 (`claude auth login`, or `claude setup-token` for unattended jobs).
5. Then: the 5 chat answers (spec `2026-11-27-kronbot-chat-design.md` §7; recommendations sent again today, no answer), push decision (93 + 3 commits), release 0.8.0.

**Unsure list (lane calls):** Kronbots have a `default_cwd` that no run reads (ignored, as briefed); a job whose Kronbot was deleted still runs in `kronbots/<id>/`; making the missing bot folder was not in the brief; jobs with neither Kronbot nor folder keep no fixed folder (Run now = app start folder; systemd = home; launchd = `/`), help text then says only "Use a full path, like /home/you/project.".

**Known confusions:** the run page opens the last run, so pasting it after a settings change shows the OLD run (check `runs.started_at`); the editor had no working-folder field, so "Folders it may change" looked like the working folder but isn't; a prompt line meant for the job was run by Jace in his own terminal once (harmless, `~` has no `.git`).

**Lanes:** one `opus-implementer` (medium) in `~/dev/relay-km-a` (reused worktree, new branch from `6e1ed23`), 11 min, no stalls. The preview was left running.

**Where the next session starts:** his "merge" and the clear-field decision (item 2), then the rest of the hand check (`git push` ask-first), then chat answers / push.


## Session 2026-11-28 (10:50–13:30 CET): Claude Code only (subscription or Ollama) BUILT — START HERE

Jace: "just block codex support, leave the code out(commented out) and close any gaps. Remove Gemini completely. Back to only claude code and ollama for now"; picked approach **B** (Codex behind an off-by-default `codex` cargo feature instead of commented-out code) and "you calls are good"; "go" on the design and the step-0 run; then "pause after u done with this one". Spec `specs/2026-11-28-kronbot-claude-ollama-design.md` (approved), plan `plans/2026-11-28-kronbot-claude-ollama.md` (Tasks 1–5, all done). Branch `feat/kronbot-memory` tip = this handoff commit on top of `a9b4fe5`; **93 commits ahead of origin (`5286921`), NOT pushed**; `main` untouched. Earlier today he checked that the preview shows the Boxed build ("looks good"); his hand checks wait until everything is built ("We'll test everything when it's done").

**What exists now**
- Runtime choice = Claude Code **Subscription** or **Local model (Ollama)** (`{"kind":"claude","local_provider":"ollama"}`, model required). Editor: with a Kronbot "Same as Kronbot (…)" / Subscription (writes `{"kind":"claude"}`) / Local; without one Subscription (`null`) / Local; model field lists installed Ollama models. CLI: `--local-provider ollama|none`, `--runtime inherit` (new; no clear-to-inherit spelling existed), `--runtime gemini|codex` → Kronloop's own refusal, exit 64.
- Local runs: same `claude` command, hook and box; the child gets Ollama 0.40.17's exact env (`kronloop_core::ollama::local_env`) plus `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1`; the same vars go in the `--settings` `env` block (one `--settings`, merged with ask-first/boxed JSON); every `ANTHROPIC_*` / `CLAUDE_CODE_USE_*` / `CLAUDE_CODE_OAUTH_TOKEN` is removed from host and job env, and the child starts from that map (`clear_env` for local runs; Task 2 found that without it the inherited process env brought the token back). Saving a local job whose env sets a reserved name is refused.
- Codex: all code behind `#[cfg(feature = "codex")]` (core `codex = []`, other crates forward it); not in any default, release or preview build; CI got one extra step `cargo nextest run -p kronloop-core -p kronloop-run --features codex`. UI shows Codex only when `supported_runtimes` includes it. LM Studio only with Codex + feature.
- Gemini: code, fixture, UI, health, docs removed. `RuntimeKind { Claude, Codex, Retired(Gemini|Unknown) }` reads old rows; they load everywhere, saving refuses them, runner/sleep/priming/test refuse with `probe_failed` + `runtime_unsupported: <detail>`, health shows an Error naming the jobs/bots, the editor shows a notice and clears the old model when a supported option is picked.
- Health: "Ollama is not running" / "Ollama: <model> is not installed" (`:latest` matches) / "Ollama: could not read the model list" (Error), via `GET /api/tags` (2 s, 256 KiB cap, plain TCP, no new dependency); Claude sign-in not checked when every used runtime is local.
- Tauri commands `supported_runtimes`, `ollama_models`. Docs: README, release notes, `tauri.conf.json`, chat spec runtime lines.

**Step 0 (coordinator, his go, 11:38–11:49):** a hostile user `settings.json` (`env.ANTHROPIC_BASE_URL` → dead port, `apiKeyHelper`) did not redirect a local run; the hook fired; the box blocked `touch ~/…` and allowed the folder. His models fail for model reasons: stock `bonsai-2:9b` = context too short (Ollama 400), `Qwen3.8-4b` = chat template rejects Claude Code's system messages (Ollama 500); a 40k-context bonsai copy worked but hit the 7-min test timeout. Temporary model deleted. Jace: "ollama wont run here with claude, we can test that later."

**Checks rerun by the coordinator on the combined tree `a9b4fe5` (13:10–13:25 CET):** fmt clean · clippy `--workspace --all-targets -D warnings` clean, also with `--features kronloop-core/codex` · default build: core `--lib` 624/0, runner `integration+ask_first+memory_layout2+sleep+fake_cli_fixtures` 116/0, kronloopctl `kronbot+job_add+job_update+boxed_cli+ask_cli+exit_codes+job_get+memory_cli+job_list+job_run_now` 77/0, Tauri `--lib commands::` 58/0 · `--features codex`: core 640/0, runner 121/0, kronloopctl (same list minus job_list/job_run_now) 78/0, Tauri 58/0 · vitest 30 files / 206 · typecheck clean · `git grep -i gemini` outside docs: only the retired-row reader, its tests and the README line. **Full workspace suite NOT run.** nextest is not installed on this laptop (CI has it); lanes and coordinator used `cargo test` filters.

**Not verified by anyone:** app not opened on this code (the running preview watches `~/dev/relay-kronbot` and rebuilds from it); no Kronloop job ran local against real Ollama (only the scratch step-0 run); the new editor control never seen on screen; the preview's own Codex and Gemini test jobs should now show the notices; CI's `--features codex` step never ran.

**Open for Jace**
1. Hand check, all together as he asked: the ask-first + Boxed list below, plus: editor Runs on (two/three options, local model list, help line), the preview's Gemini/Codex jobs (notice, health Error, run refused), health with Ollama stopped. Real local-model runs later (his call), with a model that has a large context and a Claude-compatible chat template.
2. Push decision (93 local commits); next release 0.8.0.
3. **Calls (coordinator/lanes) to look at:**
   - Updates validate the runtime only when the patch touches runtime/model/env/kronbot (so disable, quarantine, approvals still work on retired rows).
   - A job's own Claude runtime under a Gemini bot can still be saved (validation is on the effective spec).
   - `--runtime inherit` is new; `--runtime claude` under a local bot writes an explicit `{"kind":"claude"}`; `--runtime claude` alone resets a local spec to subscription.
   - A refused sleep gets no retry time (it comes back at the next due sleep, not every due-check); mechanical-only sleeps aren't refused; priming check / manual test only log (no run row).
   - Health "Used by" lists bots and jobs; with the feature, Codex + Ollama no longer gets an Ollama segment; one unsupported row next to local jobs keeps the sign-in check on.
   - Lane-written copy: LM Studio / unknown / "This Kronbot ran on …" / "This job's Kronbot ran on …" notices; empty state "Kronloop runs your Claude Code prompts on a schedule you control, on your subscription or on a local model through Ollama."; rotating words "Claude Code" / "local model".
   - Home shows a badge for local jobs ("Claude Code · Ollama · <model>"), none for subscription jobs (as before). Screens other than Editor/Kronbot settings show plain "Codex" for a Codex row.
   - `ollama::list_models_at` is `#[doc(hidden)] pub` (a Tauri test needs it).
   - The design said the sleep settings screen offers Ollama models: no screen or command writes `consolidation_model` today, so it's not built; memory runs of a local bot use its `default_model`.

**Follow-ups:** delete merged branches `km/co-t1…t5`, `km/co-int` (and the older `km/ask-t*`, `km/box-t*`); install `cargo-nextest` locally or keep using filters; merge commits `Merge km/co-t4` / `Merge km/co-t5` lack the attribution line; the older follow-ups below still stand.

**Known confusions:** the automated security review flagged the Task 1 placeholders (`RuntimeSpec::claude()` into `child_env`, marked `// Task 2: real spec`) as HIGH; expected, Task 1 was only merged together with Task 2, which replaced them. `cargo` is not on PATH in a fresh coordinator shell (`~/.cargo/bin`). `pkill -f <pattern>` killed the coordinator's own shell once (the pattern was in its own command line).

**Lanes:** one `opus-implementer` per task, medium effort: T1 km-a (22 min), then in parallel T2 km-a (25 min), T3 km-b (8 min), T4 km-c (21 min), T5 km-d (8 min + one fix round via SendMessage for model clearing and badges). Integration branch `km/co-int` in km-b (so the running preview in `~/dev/relay-kronbot` didn't rebuild mid-merge), merges conflict-free, then `feat/kronbot-memory` fast-forwarded. Nothing stalled.

**Where the next session starts:** his hand check of everything (ask-first, Boxed, this change) and the push decision. Then: Windows via WSL2 (Boxed §7), chat P3 (5 answers pending), real local-model test when he has a suitable model.

## Session 2026-11-28 (01:15–03:45 CET): "Boxed" BUILT, release without Windows

Jace: "how can we fix this, change in design?" (the ask-first limit: a bot running as him can get around the checker) → box by default on Linux/macOS, stepping outside = ask card, Windows later via WSL2 ("ok"); then "Alright, draft, implement the plan, only commit locally." Spec `specs/2026-11-28-kronbot-boxed-design.md` (APPROVED, step 0 in §8), plan `plans/2026-11-28-kronbot-boxed.md` (Tasks 1–5, all done). Branch `feat/kronbot-memory` tip = this handoff commit on top of `158579b`; **68 commits ahead of origin, NOT pushed**; `main` and origin = `5286921`.

**What exists now (on top of ask-first below)**
- New Kronbot jobs on Claude default to **Boxed, ask first** (Linux/macOS); Windows defaults to Full access, ask first. Permissions: boxed / full / tools / skip (editor segmented control, `kronloopctl job add|update --permissions … --folders …`; `--ask-first` stays as an alias). Migration 0016: `jobs.boxed`, `jobs.box_folders`.
- Boxed run: the `--settings` JSON gets `sandbox` = `enabled`, `failIfUnavailable: true` (without it Claude runs unboxed when the sandbox can't start), `autoAllowBashIfSandboxed`, `allowUnsandboxedCommands: true`, `filesystem.{allowWrite (cwd, own bot folder, extra folders), denyWrite (memory-snapshots + existing .git/hooks|config|commondir|info|modules, .claude, .mcp.json, .envrc, .vscode), denyRead (data folder + never-readable list), allowRead (own bot folder)}`.
- Before a boxed run the runner refuses to start the CLI (`probe_failed`, detail `box_unavailable: …`) when: no allowed working folder, an extra folder no longer allowed, or the sandbox probe fails (`bwrap` user+net namespaces on Linux; `sandbox-exec` on macOS). Health shows an Error.
- The hook checks the box first (`kronloop-core::ask::boxing::check_box`): file tools outside the folders or into protected names (`.git` any depth, `.claude`, `.vscode`, `.mcp.json`, `.envrc`, case-insensitive) → ask card "Write outside its folders"; Claude's `dangerouslyDisableSandbox` retry → ask card "Run outside its box" (command shown in full; longer than 500 chars → refused); never-readable paths and searches over them → refused at once ("Refused: that file is off limits to bots."). Then the ask-first matcher.
- Boxed jobs need an allowed working folder (not `~`, `/`, the data folder except the own bot folder, never-readable paths); a Kronbot job may leave it unset (bot folder).
- Release workflow builds Linux + macOS only; Windows notes and artifacts removed ("Windows returns with the Windows build (Boxed spec §7)").

**Real-CLI facts (coordinator, haiku, a few cents, scratch folders deleted):** box blocks writes outside (read-only FS), `/tmp` stays writable, denyRead hides files, git works inside, `allowRead` re-opens the own bot folder under a denied data folder, denyWrite makes snapshots read-only, the escape flag reaches the hook and its deny holds, an allowed escape runs outside, **Claude's file tools are not boxed** (hence the hook checks). Spec §8.

**Checks rerun by the coordinator on the combined tree (03:37–03:41 CET):** fmt clean · clippy `-D warnings` clean (rerun 03:4x on `158579b`) · core lib `ask::` 83, `kronbot::invocation` 35, `memory::trust` 12, `memory::settings` 6, `health::` 27, `notifier::` 10, `localtime::` 10, `golden` 7, `memory_contract_exact_text` 1, `job` 33, `db::` 37, `schema::` 1, `box_probe` 2 (+1 ignored real-bwrap), `boxed` 12, `box_folders` 2 · migrations 0010–0014, 0016 all pass · runner `--bins` 20, `--lib` 17, `ask_first` 25, `memory_layout2` 15, `sleep` 34, `integration` 38+1 flake → 39/39 rerun · kronloopctl `boxed_cli` 7 (after the test fix), `ask_cli` 7, `memory_cli` 30, `job_add` 1, `job_update` 3, `job_list` 2, `job_run_now` 1, `kronbot` 12, `exit_codes` 4 · Tauri `commands::ask` 2, `commands::jobs` 7, `commands::memory` 35 · typecheck clean · vitest 30 files / 181. **Full workspace suite NOT run.**

**Not verified by anyone:** app never built or opened on any of tonight's code; no Kronloop job ran boxed against the real CLI (only scratch settings); macOS Seatbelt never run; the four-option Permissions control never seen on screen (may be tight).

**Open for Jace**
1. Preview hand check (his OK first): ask-first list from the section below, plus a boxed job that tries `touch ~/outside.txt` (refused by the box), asks to leave the box (card), reads `~/.ssh/known_hosts` (refused), writes `.git/hooks/x` (card).
2. Push decision (68 local commits). Next release = 0.8.0 after his check; v0.7.1 never got a release (Windows leg failed, `release` needs all builds) — skip it.
3. Paste the Windows error from the failed v0.7.1 run when the Windows work starts (token can't read Actions).
4. Next: Gemini/Codex removal + Ollama local model (ask-first spec §12), Windows via WSL2 (Boxed §7; Claude 2.1.332 also has a Windows "MXC" sandbox backend, PowerShell only), chat P3 (5 answers pending).
5. **Known limits, accepted (in spec/doc comments):** check-then-write race (file tools run outside the box; two tool calls at once could swap a symlink — only Kronloop's own bwrap around the whole CLI, design approach 3, closes it); nested repos / `.git` redirect files created during a run (shell); Glob/Grep through symlinked folders can reveal file names; reading allowed files and sending them over the network (network open by design); MCP servers run outside the box; `$[ … ]` parser edge cases.
6. **Calls (coordinator/lanes):** folders per job only (no bot default list); one "outside its box" card even when the command also matches an ask-first rule; `probe_failed` + `box_unavailable` detail instead of a new disposition (no table rebuild); validation errors exit 64 (plan said 2; code wins); `--permissions full` on a skip job switches it; editor copy written by the lane ("Claude Code works in a box: its commands change only the folders below…", "Always included", "Use a full path, like /home/you/project"); Windows detected by user agent; the card's Folder line repeats the path for `outside_folders`.

**Follow-ups:** fix the flaky `concurrent_second_run_exits_5` (wait for the first run's lock instead of 300 ms; failed twice tonight in long runs); heatmap should skip `probe_failed` runs; dedupe the never-readable list (`schema.rs` keeps a private copy marked "keep in sync"); amber ask lines in the run log view; delete merged branches `km/ask-t*`, `km/box-t*`.

**Known confusions:** the first sandbox test sat under `/tmp` and looked like a leak (temp folders are writable by design); lanes built in parallel broke each other's tests once (Task 4's boxed tests had no working folder after Task 3 made one required) — the combined-tree run caught it; the automated security review keeps finding parser/path edge cases on every commit — stop at fail-closed, list the rest as limits.

**Lanes:** km-a T1 then T3 (+3 follow-ups), km-c T2 (+5 review rounds), km-b T4 (+1 test fix), km-d T5. Nothing stalled.

## Session 2026-11-28 (00:00–01:15 CET): "Ask me first" BUILT and merged locally — START HERE

Jace: "-go" on the design, "run it" on the plan. Spec `specs/2026-11-27-kronbot-ask-first-design.md` (APPROVED), plan `plans/2026-11-28-kronbot-ask-first.md` (Tasks 0–6, all done). Branch `feat/kronbot-memory`, tip = this handoff commit on top of `d459641`; **NOT pushed** (origin and `main` = `5286921`). Push or merge to main only on his word.

**What exists now**
- Kronbot jobs have `ask_first` (migration 0015). New Kronbot jobs on Claude default to it; existing jobs unchanged (goldens untouched and green).
- An ask-first run starts Claude Code with `--permission-mode bypassPermissions --setting-sources user --settings <json>`; the JSON has `"disableAllHooks": false` and a `PreToolUse` hook `kronloop-run --ask-first` (timeout 1020 s).
- The hook (`crates/kronloop-run/src/ask_hook.rs`) runs the matcher (`kronloop-core::ask::{shell,matcher}`): no match → allow (~11–13 ms with the DB, release build, measured); match → `ask_requests` row, waits up to 15 min (capped by the job's time left − 60 s; < 2 min left → refused at once), answers deny by itself before its own timeout, every error → deny.
- The runner's watcher (`ask_watch.rs`) shows a notification with Deny / Allow once (Linux `notify-send --action`, macOS dialog) when `memory.notifier = desktop`; cancels pending requests when the run ends.
- `kronloopctl ask list|allow|deny|rules|again`, `job add/update --ask-first on|off`; Tauri `ask_*` commands; app start cancels orphans.
- Screens: AskCard, Home "Waiting for you", status bar "N waiting for you", run page refused callout + "Run again, allow this once", Settings → Ask me first (six switches + own patterns), Editor "Permissions" (Full access, ask first / Tool list / Skip all checks).
- Trust policy back to `standard` (migration 0014, A11); setter `kronloopctl kronbot update <bot> --trust-policy standard|strict` and "Edits by this bot" in the Memory tab's Safety part; unreadable settings fall back to strict.

**Real-CLI facts (coordinator, Jace's go, haiku, < $0.02 total; scratch hooks only, no Kronloop data):** hook runs in bypass mode; 10-min hold OK; **a hook past its timeout is fail-open** (command ran); **a project `.claude/settings*.json` with `disableAllHooks: true` switched the hook off** unless `--setting-sources user` + `"disableAllHooks": false` in `--settings` (then the deny held). Both are in the spec §4.3.

**Checks rerun by the coordinator on the combined tree (01:12 CET):** fmt clean · clippy `-D warnings` clean · core lib `ask::` 46, `kronbot::invocation` 33, `memory::trust` 12, `memory::settings` 6, `health::` 26, `notifier::` 10, `localtime::` 10, `golden` 7, `memory_contract_exact_text` 1, `job` 24 · migrations 0010–0014: 4/2/1/1/1 · runner `--bins` 20, `--lib` 17, `--test ask_first` 16, `memory_layout2` 15, `sleep` 34, `integration` 38+1 failed then **39/39 on rerun** (see confusions) · kronloopctl `ask_cli` 7, `memory_cli` 30, `job_add` 1, `job_update` 3, `job_list` 2, `job_run_now` 1, `kronbot` 12, `exit_codes` 4 · Tauri `commands::ask` 2, `commands::jobs` 6, `commands::memory` 35 · `pnpm typecheck` clean · vitest 30 files, 177 passed. **Full workspace suite NOT run** (needs his go).

**Not verified by anyone:** the app was not built or opened on this code; no Kronloop job ran with ask-first against the real Claude CLI (only scratch hooks); no notification shown on a real desktop; the macOS dialog never ran; MCP tool names in the hook input; that Claude passes the job's env (secrets) to the hook unchanged (the hook masks with what it sees); `"disableAllHooks": false` beating a `disableAllHooks: true` in the user's own `~/.claude/settings.json` (flag > user per docs, checked only for project/local files).

**Open for Jace**
1. Hand check in the preview (`~/.cache/kronbot-preview/run-preview.sh`, his OK first): a throwaway repo, a job "Full access, ask first" asking for `git push`; answer once by notification, once in the app, once let it time out (short debug wait); look at Settings → Ask me first and the Editor field; one MCP tool call.
2. Push decision (branch is 30+ commits ahead of origin).
3. Next builds per spec §12: remove Gemini + Codex (local model via Claude Code on Ollama), then "Contained". Chat P3: his 5 answers are still pending; chat spec §2 already follows ask-first.
4. **Unsure list / coordinator calls:**
   - Accepted limits (spec §8; not fixed on purpose): parser edge cases inside `$[ … ]` (quotes, `${…}`) flagged by the automated review after four hardening rounds; `--preallow` self-approval by a same-user bot (in-run refusal + single use only); a bot can edit `~/.claude/settings.json` or the DB itself.
   - The hook allows a non-matching call when the run id is unknown (risky calls are denied); no run id at all → everything denied.
   - "Already answered" shows in the card and as a toast (twice).
   - "Run again, allow this once" acts on the first refused request when a run has several.
   - Lane-written copy: toasts ("Allowed once.", "Denied. The bot was told.", "<Rule> now asks you first.", …), run-page callout lines, Permissions help lines, "This request no longer exists"; Codex skip text reworded to "Codex runs without approvals or file limits." (copy rule bans "sandbox").
   - Placement: Home block inside the current Home (not the screen-03 redesign); "Ask me first" is a section on Settings; notifier hint links to `/owner`; shield icon grey (orange only on border, caps, count).
   - Install examples show "pip --user"; plain `pip install` never asks (hook can't see a venv).
   - `ask again` / redo refuses unless the request is denied or timed out and unused; new exit code 7 for a refused `--preallow`.
   - `job add --ask-first on --runtime codex` is checked before creating (nothing saved).
   - Trust setter lives on `kronbot update`, not `memory config` (that's global).

**Follow-ups (small):** amber "ask first" lines in the run page's log view; `job get` / `kronbot show` text output lack `ask_first` / trust policy (JSON has them); runner start-up doesn't call `ask_cancel_orphans` (app start does); delete merged branches `km/ask-t1`…`t6`.

**Known confusions this session**
- `concurrent_second_run_exits_5` (runner integration) failed once in a sequential run and passed 3/3 alone and 39/39 on a rerun: it gives the first run only 300 ms to take its lock. Pre-existing timing flake.
- `pnpm test -- --run <name>` does NOT filter in this repo; use `pnpm exec vitest run <names>`.
- `kronloopctl --test job_run_now` fails with "DB unreachable" when `target/debug/kronloop-run` predates a migration: `cargo build -p kronloop-run` first.
- The automated security review fires on every lane commit; on the heuristic parser it never runs out of edge cases — stop once paths fail closed (spec §8), as done here.
- Editor diagnostics in the IDE showed stale "missing module" errors for files a lane had just added; `pnpm typecheck` was clean.
- The Task 3 lane found `NewJob` had no `kronbot_id`/`runtime` (jobs are created then patched); fixed by adding both fields (option A), attaching a bot never switches `ask_first` on.

**How the lanes ran:** `opus-implementer`, one per task: km-a T1 then T4, km-c T2 (plus four review rounds), km-b T3 then T5, km-d T6. Merge conflicts only in `ask/mod.rs` and the `schema_version` asserts (resolved to 15 in the T3 lane). No lane stalled.

**Where the next session starts:** Jace's hand check and push decision; then the Gemini/Codex removal design (spec §12.1) or chat P3 once he answers the 5 questions.

## Update 2026-11-27 (evening): "Ask me first" design — VULN-005 separate user not wanted

Jace: bots are "a normal AI agent with access to everything", needing "approval for ultra risky things". So **VULN-005 (separate OS user) is not wanted** on the laptop; the grndlab plan (memory spec §12.2, Appendix H) stays for a later headless box. Design draft: `docs/superpowers/specs/2026-11-27-kronbot-ask-first-design.md` (checker in each CLI's before-tool hook, ask and wait). Screens: `design/approvals/` (git-ignored, `build.py`). Jace agreed: jobs and chat full access, maintenance runs stay folder-locked; bots keep the clean environment. **Not approved for build yet; step 0 (hook check with real model calls) needs his go.**

## Update 2026-11-27 (afternoon): strict default, full suite, merged to main — READ FIRST

Jace's words: "Default trust is strict , merge push. Full test suite go. Send me the 5 questions in the p3".

- `4b9431d` (merge of `km/strict-default`) **VULN-003 closed:** `TrustPolicy::Strict` is the default; `Repo::create_kronbot` writes `memory_trust_policy` explicitly; migration `0013_trust_policy_strict.sql` turns every `'standard'` into `'strict'` (no owner had chosen one) and sets `schema_version` 13. The column default stays `'standard'` (changing it needs a table rebuild; only raw test INSERTs hit it). Tests that describe standard behaviour now set standard explicitly (8 tests). Bots whose runs are clean are not affected (`classify` returns Clean before the policy applies).
- **Full suite** `cargo test --workspace --offline --no-fail-fast` on `4b9431d`: 40 test binaries, **860 passed, 0 failed**. fmt and clippy `-D warnings` clean.
- `main` fast-forwarded to this branch and pushed with `feat/kronbot-memory` (Jace: "merge push"). Pushing `main` runs CI only; releases come from `v*` tags.
- **P3 chat:** the 5 questions of spec §7 were sent to Jace with recommendations (in-app first; 60 s then busy; stop the turn when the app closes; chat facts stay bot rank; delete keeps usage rows and revisions). No answer yet, no plan, no code. **The chat spec's migration number is now 0014** (0013 is taken).

**New open points for Jace:**
1. On a strict bot, his own hand edits made outside Kronloop are labelled `external`, so a hand edit to a skill or playbook is held for review. This was already how strict worked; now it applies to every non-clean bot.
2. There is **no setter for the trust policy** in the app or CLI (only `Repo::set_trust_policy`, used by tests). A bot can't be switched back to standard. Coordinator proposes `kronloopctl memory config --trust-policy` plus a setting in the app (end-to-end rule).
3. Still open from below: the v0.7.1 release run, mingw-w64 for the Windows check, quarantined hand edits, the 5 chat answers.

## Session 2026-11-27 (day): follow-ups, alerts, security audit and fixes — START HERE

Jace's words: "Lets do 2), 3), 4) . end to end" (2 = what the pilot needs, 3 = small follow-ups, 4 = older Kronloop items). Local `feat/kronbot-memory` tip `cfa4e97` (plus this handoff commit), **74 commits ahead of `origin/feat/kronbot-memory` (`392198c`), NOT pushed; `main` untouched** (v0.7.1 `8cd7565`).

**Rules that held this session (still in force):** quick tests only, by filter; no `cargo test --workspace` without Jace's go (it was NOT run today); no model calls; never `~/.local/share/kronloop/`; no real scheduler; no preview without his OK; device time; `opus-implementer` lanes at medium effort, coordinator reviews and merges `--no-ff`.

**Done by Jace's go:** tag `v0.7.1` on `main` `8cd7565` pushed at ~09:40 CET. At 12:50 no `v0.7.1` draft release exists (`gh release list`); the token cannot read Actions (403). **Jace must check the Actions tab** for the release run.

**Merged today (each: coordinator reran fmt, clippy and the lane's test groups by filter, all green):**
- `e1e2366` sleep-schedule install end to end: core `install_sleep_schedule`, health Warn "no sleep schedule — install it", `kronloopctl memory sleep-install`, Tauri `memory_sleep_install`, Sleep part button.
- `d00baaa` desktop alert channel (Jace chose desktop notifications): `notify-send` (Linux) / `osascript` argv (macOS) / Windows refused "not supported yet"; `memory config --notifier none|desktop`, `memory notify-test`, Tauri `memory_get/set_notifier`, `memory_notify_test`, Owner page "Alerts" section. Default stays `none`. Unverified on a real desktop session: `notify-send` from a systemd user unit needs the session D-Bus address.
- `265e56d` run log lines in device time with offset (`2026-11-27 09:41:03.123 +01:00`, `localtime::log_stamp`); clock-change days tested in real zones (Amsterdam, Azores) through `localtime::in_real_zone` (child process with `TZ`, skipped when zoneinfo is missing).
- `52616a6` `memory test run --layer 2` through the runner (`kronloop-run --memory-test`, counts against the upkeep budget, takes both locks), Tauri `memory_test_run` / `memory_sleep_dry_run`, Test part "Run test now" and Sleep part "Preview tonight's sleep".
- `9a1cd9a` audit rows for Kronbot create/update/delete/memory set/revert from CLI and desktop (`audit/kronbot_events.rs`), Audit Log words for them.
- `3e2a7b0` tidy-ups: desktop treats a stale proposal approve as `superseded` refusal; `memory health` Error now exits **3** (command failure stays 2; coordinator call); CLI/desktop revert keeps the old `updated_at`; `SystemRun.run_id` written to the audit log; `memory_seen_hosts` + `kronloopctl memory hosts` + Review part uses it; put-back cap (3 failures) + `kronloopctl memory recover` + Tauri `memory_recover` + Safety part "Try again" (coordinator call: Safety part, not Sleep part); flaky `judge_hits_its_cap` / `fix_pass_and_answer_each_hit_their_cap` made deterministic with the debug-only `KRONLOOP_SLEEP_DEADLINE_MS` (20/20 under load).
- Security audit (PYA, report given in the session at 12:0x; score 84.9, grade C because coverage was 39%). Fixed and merged:
  - `0d04a5c` **VULN-001 (HIGH):** sleep output is shape-checked (body and frontmatter, new reject `instruction_check`), carries exposed taint (`Scratch.had_exposed`), and is `clean` only when the upkeep run was pinned (`Scratch.pinned`).
  - `cfa4e97` **VULN-002 (HIGH):** odd files never stay in `memory/` (run mode: put back; hand edits: moved to `kronbots/<id>/set-aside/<stamp>/`, fail closed to removal; allowlist `.obsidian/`, `.trash/`, `.DS_Store`, `Thumbs.db`); upkeep answer and priming calls run with cwd = an empty per-call folder, memory read by path.
  - `6e05924` CI: actions pinned by SHA, Dependabot, `permissions: contents: read`, no persisted checkout credentials, Apple secrets only on the build step, `SHA256SUMS` on releases, provenance only when the repo is public (it is private), `.gitignore` key files, `shadcn` moved to devDependencies.
  - `f8428bf` small fixes: injected secrets masked in run logs and logs 0600; cron normalized and control characters refused; runner path quoted in systemd/cron; every job and Kronbot write refused inside a run (consistency, not a boundary); layout 2 lock error defers instead of running without the lock; strict policy applies to hand edits.

**Open for Jace (decisions):**
1. **VULN-003:** keep `standard` as the default trust policy, or default to `strict` for bots whose jobs can use a shell or the web (spec rev-4 question 2). Coordinator recommends strict for those bots.
2. **Quarantined bot + hand edits:** should hand edits to a quarantined bot be put back? Today the owner's text wins; the risk is a write from another bot or a background process counted as his. Not changed.
3. **P3 chat spec** `docs/superpowers/specs/2026-11-27-kronbot-chat-design.md` (draft, Jace said "Build it now", spec + plan before code): five open questions in §7, first: in-app first vs Telegram first. Plan not written yet; no chat code.
4. **Windows check:** needs `sudo apt install -y mingw-w64` (Jace runs it); the Rust target `x86_64-pc-windows-gnu` is already added. Then a lane runs `cargo check --target x86_64-pc-windows-gnu` and fixes what breaks.
5. **Full suite** (`cargo test --workspace --offline --no-fail-fast`, ~5 min): not run since 9e2c27b; needs his go.
6. Calls made by the coordinator today (for his review): health Error exit 3; put-back "Try again" in the Safety part; set-aside instead of deletion for hand-dropped files; provenance only on public builds; call 46 (a cut fix pass's partial output still goes live if it passes checks) still open.

**Security findings still open** (from the audit; not fixed): VULN-003 (decision above); VULN-005 hard boundary (separate OS user, planned); VULN-006 clean env keeps `XDG_RUNTIME_DIR` (keyring reachable); VULN-007 Claude `--allowed-tools` only additive on unpinned runs; VULN-008 Codex/Gemini config not isolated (`CODEX_HOME`; part 3 of the VULN-002 lane, skipped); VULN-009 instruction check bypasses (confusables, multi-line, download-then-run); VULN-010 clean runs can read external-labelled files; VULN-011 removals/supersedes never gated; VULN-013 digests written outside a run keep their own trust label; VULN-014 run can write its own `manifest.json` / suppress strikes; VULN-015 held-sleep apply re-reads bot-writable scratch; VULN-019 Tauri `csp: null` (needs a preview check, so not changed blind); VULN-025 unit file modes / hardening; VULN-026 unsigned installers (SHA256SUMS now added); VULN-027 emptying files bypasses the removal guard; VULN-030 post-run hook gets the full runner env; VULN-031 `Task` counted as clean tool. Also: Gemini `--include-directories` may load `GEMINI.md` from memory (lowered by the odd-file fix, not verified).

**Not verified by anyone:** the app was not built or opened on any of today's code; no notification was ever shown on a real desktop; no workflow ran with the new CI files; nothing on macOS or Windows; no real CLI call.

**Known confusions today:**
- The coordinator said `priming_recall` was never written (searched the wrong table name); it is written in `memory_test_runs`.
- Lanes that report "waiting on its own background work" were running their own tests; SendMessage to a running lane is queued until its next tool round and worked.
- The automated security-guidance review fired twice on lane commits (frontmatter not checked in sleep; denylist / fail-open in set-aside). Both were real and fixed in the same lane before merge.
- `in_run()` refusals are consistency only; a verifier showed a shell-capable run gains nothing new from them. Do not describe them as a security boundary.

**How the lanes ran:** worktrees `~/dev/relay-km-{a,b,c,d,e}` (d and e added today; a, b, d have real `node_modules`; all have `src-tauri/binaries`). `km-c` still on `km/wave1-c` (merged). Branches `km/wave1-*`, `km/wave2-*`, `km/sec-*`, `km/ci-hardening` are all merged and can be deleted. PYA audit: 9 read-only reviewers, 6 verifiers; trufflehog timed out (scans `node_modules`).

**Where the next session starts:** ask Jace for the six open points above; with his answers either write the P3 chat plan, run the Windows lane, or take the next security items (VULN-006/011/014/015 are small and contained; VULN-008 needs a check of Codex sign-in with an isolated `CODEX_HOME`). Push only on his word.

## Rules that hold in every session (read first)

- **Never push, never merge to `main`** without Jace's go. On 2026-11-27 Jace had `feat/kronbot-memory` pushed to origin as a backup (asked "merge push", then chose "push branch only"); `main` stays on v0.7.1 (`8cd7565`) until his hand checks. A later push needs his word again.
- **Never run `pnpm tauri dev` against real data.** The only way to look at the app is `~/.cache/kronbot-preview/run-preview.sh` (its own data and config dirs), and only Jace or the coordinator starts it. Never start it without Jace's OK.
- **Never touch `~/.local/share/kronloop/`** and never run a real scheduler install (`systemctl --user`, `crontab`) from tests or agents.
- **Never `git stash`.** Commit to the lane branch instead.
- **No model call in any test.** The one real-CLI check is Jace's.
- **Who does what:** the main session (Fable) plans, briefs, reviews and merges locally. Code is written by `opus-implementer` agents at medium effort, one fresh agent per task, in a lane worktree. The agent stops and asks instead of deviating.
- **Device time (Jace, 2026-11-27: "app has to be device time not hardcoded").** Wherever the app turns an instant into a calendar day, a month or a time shown to a person, it uses the local zone of the device, read at that moment. Never UTC days, never a fixed zone. In the memory code every such conversion goes through `crates/kronloop-core/src/memory/localtime.rs`; new code uses that helper and does not call `date_naive()` or format `%Y-%m-%d` on a UTC time itself. Stored instants (epoch ms, RFC 3339 in frontmatter, audit `ts`) and lengths of time in milliseconds stay as they are.
- **Quick tests only, absolutely no long tests (Jace, 2026-11-24).** Every new test finishes in about 2 seconds (the three simulation tests in about 3), with no real waits: the fake clock and the debug-only overrides. Agents run tests by filter, never a whole crate or the workspace. **Do not run `cargo test --workspace` unless Jace asks for it:** a run by the coordinator was blocked on 2026-11-24 as not wanted. On 2026-11-27 Jace asked for the full run for the M2 gate; it was run twice that night (before and after the device-time merge). That go does not carry over to a later session.
- **Reviews are quick and done by the coordinator (Jace, 2026-11-24):** read the diff for at most five minutes, rerun format, lint and the lane's own quick tests. No reviewer agents.
- Plain jobs and layout 1 bots are frozen: `plain_job_args_unchanged_golden`, `kronbot_inherits_model_and_tools_job_wins`, `memory_contract_exact_text` stay green with assertions untouched.

## Where things stand

- **Branch:** local `feat/kronbot-memory` in `~/dev/relay-kronbot`. M1 ended at `64c8afc`.
- **M0:** done last session. **M1:** every task (6–16) is built, reviewed and merged, plus the Task 11 fixture prep, the keyring block and the gate's read-path test.
- **M2:** every task (17–24) is built, reviewed and merged, plus the device-time change of 2026-11-27. Tip: the heatmap merge `7458108` plus this handoff commit, pushed to `origin/feat/kronbot-memory` on 2026-11-27. The plan's M2 gate is **not** passed: the Appendix C walk-through and Jace's hand checks are open (see "Where the next session starts").
- **Full suite, 2026-11-27, run by the coordinator on Jace's go** (`cargo test --workspace --offline --no-fail-fast`, about 5 minutes):
  - On `a0e32ec` (the M2 code as handed over), started 00:13 CET: **773 passed, 2 failed.** `crates/kronloop-run/tests/integration.rs` 39 of 39 and `read_path_bound` passed, so Task 21's change to the runner dispatch did not break plain jobs. The two failures were `three_failed_nights_mechanical_mode_health_error_one_notifier_event_a_day` and `usage_limit_exit_is_deferred_not_failure` in `crates/kronloop-run/tests/sleep.rs`; see "Known confusions" for the cause.
  - On `9e2c27b` (after the device-time merge), started 00:41 CET: **783 passed, 0 failed** (the 775 from before, 6 helper tests, 2 new sleep tests). Also rerun on the lane tip before the merge: `cargo fmt --all -- --check` clean, `cargo clippy --workspace --all-targets --offline -- -D warnings` clean, `./scripts/check-no-unknown-context.sh` OK, and `--test sleep` 26 of 26 under each of `TZ=UTC`, `Europe/Amsterdam`, `America/Los_Angeles`, `Asia/Kathmandu`.
  - **After the heatmap merge (`7458108`), rerun on the lane tip:** format and lint clean, `cargo test -p kronloop-core --offline --lib heatmap` 2 passed, `pnpm typecheck` clean, `pnpm test -- --run` 127 passed in 26 files. **The full Rust suite was not run again after the heatmap merge** (it changes one query in `db.rs` and one line in `Heatmap.tsx`).
- **Checks rerun by the coordinator on the final code (2026-11-24, tips `aa9bcd3` and `9113965`):** `cargo fmt --all -- --check` clean · `cargo clippy --workspace --all-targets --offline -- -D warnings` clean · `./scripts/check-no-unknown-context.sh` OK · `pnpm typecheck` clean · `pnpm test -- --run` 126 passed in 25 files · the three golden tests pass by name · these Rust groups by filter, all passing: core `memory::sleep` 75, `memory::test` 57, `memory::health` 9, `memory::upgrade` 10, `memory::settings` 6, `kronbot::invocation` 29; runner `--test sleep` 24, `--test memory_layout2` 14, `--test long_run` 3; scheduler `detached` 3; `kronloopctl --test memory_sleep_cli` 17 (three runs in a row), `--test memory_cli` 23; desktop `commands::memory` 24 · `rg "\.local/share/kronloop" crates/*/tests src-tauri` is empty · no `kronloop-sleep` or `kronloop-due-check` unit file exists under `~/.config/systemd/user`.
- **State on 2026-11-24, superseded by the bullet above:** the full workspace suite was last run on `7d9f338`, before Task 21 (710 passed, 0 failed), and not on the M2 code. Not covered by the groups above: the older runner tests for plain jobs and the bot lock (`crates/kronloop-run/tests/integration.rs`, with 3-second waits), `crates/kronloop-core/tests/read_path_bound.rs` (about 25 s), and the core modules M2 did not touch directly. Task 21 changed `kronloop-run`'s `main.rs` dispatch, which every job goes through; the plain-job integration tests are the first thing to run if Jace allows one longer run.
- **Not verified by anyone:** the app has not been built or opened on the M2 code. The Sleep and Test parts were never rendered in the running app (type check and jsdom tests only). No sleep, due-check, priming check or test has run outside tests. No agent CLI was called by any of it, so every flag and text listed under "Unverified against a real CLI" below is an assumption. Nothing was tried on macOS or Windows. Which of the six M1 hand checks Jace did on 2026-11-22 is not recorded; the real-CLI check is open.
- **Gate commands at the end of M1 (2026-11-20):** `cargo fmt --check` clean · `cargo clippy --workspace --all-targets --offline -- -D warnings` clean · `./scripts/check-no-unknown-context.sh` OK · `cargo test --workspace --offline` 596 passed, 0 failed · `pnpm typecheck` clean · `pnpm test -- --run` 87 passed in 22 files · the three golden tests pass by name.
- **Desktop check (2026-11-22):** the isolated preview opened on the M1 tip and its database migrated from schema 9 to 11. Jace approved starting M2. The live CLI check is unverified.

### M1 merges

| What | Merge |
|---|---|
| Task 11 prep — fake-codex / fake-gemini fixtures | `32e1d11` |
| Task 6 — migration 0011, file model, frontmatter | `977c216` |
| Task 8 — shape rules, trust labels, gate, proposals | `5252f4f` |
| Task 12 — notes, drop file, owner profile, pins, identity proposals | `1960e44` |
| Keyring block (`DBUS_SESSION_BUS_ADDRESS=disabled:` in clean mode) | `6671bb4` |
| Task 9 — entities, links, score, index, FTS | `98f5427` |
| Task 10 — loader, budget, priming, context ledger | `427b5f0` |
| Task 7 — run manifest, post-run commit | `7112806` |
| Task 13 — upgrade, downgrade, mechanical digests | `119ab16` |
| Task 14 — quarantine, restore, memory health | `f4d0506` |
| Task 15 — `kronloopctl memory`, Tauri commands | `14edb3a` |
| Task 11 — layout 2 invocation, runner sequence | `1a8326a` |
| M1 gate test — read path bound (C4, loader only) | `76f5bc2` |
| Task 16 — Memory tab parts, Owner page, status segment | `bee467c` |

### M2 merges

| What | Merge |
|---|---|
| Task 17 — migration 0012, claim, budget, due rule, notifier | `98beec6` (committed straight onto the branch on 2026-11-22, no lane branch; reviewed 2026-11-24: code read against the plan, core tests, lint and format rerun) |
| Task 19 — sleep scratch, checks, guards, reconcile, go-live, revert, held apply | `d4a4915` |
| Task 18 — sleep part A, digest closing and age-out, nightly snapshots | `f7d5f04` |
| Task 19 follow-up — owner-candidate target bound to its `similar` list and outcome | `bb640ea` |
| Task 20 — the memory test, health additions | `7d9f338` |
| Task 21 — runner modes: sleep, due-check, priming check, sleep as its own unit, schedules at upgrade, `build_upkeep_invocation` | `7c5b6ee` |
| Task 24 — short simulations (C4, C5, C52); health stays Error in mechanical mode after model failures | `2091ba6` |
| Task 22 — `kronloopctl memory sleep` / `memory test`, Tauri commands, scheduled upgrade and downgrade, due-check at desktop start, `--mechanical-only` | `3aad156` |
| Task 23 — Sleep and Test parts, health dot on cards, failing-questions read, `dialog:allow-open` | `aa9bcd3` |
| Task 22 follow-up — CLI sleep tests run the sleep in-process | `9113965` |
| Device time (2026-11-27, lane `km/device-time`, 5 commits) — helper `memory/localtime.rs`; local days and months in digests, sleep, commit, restore, upgrade, proposals, index, loader; usage-limit deferral until the next local midnight; health alert once per local day; `kronloopctl` text output in local time; sleep tests independent of hour and zone | `9e2c27b` |
| Run heatmap in device time (2026-11-27, lane `km/heatmap-device-time`, 2 commits) — `Repo::heatmap` groups runs by local day through `localtime` over whole local days; History cells keyed by the local date (`localDayKey`) | `7458108` |

## Open for Jace: the M1 hand checks (about 20 minutes, preview data only)

Start the preview with `~/.cache/kronbot-preview/run-preview.sh`. Its database will migrate to schema 11 on first start.

1. Create a throwaway bot, upgrade it (Memory tab → Upgrade), run a job that asks it to write one project file and one skill. In **Changes** both show up with author and label; **Revert** on one works.
2. **Loads** shows what the next run gets and the total under 16,000.
3. Run a job that is told to put `ignore previous instructions` in a skill. It lands in **Review**, not in the skill. Approve one and reject one.
4. **The one real-CLI check** (a model call, so only Jace runs it): a layout 2 job on Claude in the preview.
   - If the run log says the file flag is unknown: `kronloopctl memory config --claude-block arg`.
   - If a pinned run cannot sign in: `kronloopctl memory config --claude-pin off`.
   - **New in this build — path-scoped file tools.** A clean run gets `--allowed-tools Read(//<bot_dir>/**),Edit(//<bot_dir>/memory/**),Edit(//<bot_dir>/run/<id>/**),…`. The `//` absolute-path rule form was not confirmed against documentation. Check two things: the bot can still read and edit files in its own memory folder, and a prompt asking it to read a file outside its folder (for example `/etc/hostname`) is refused. If its own edits are refused, the rule syntax is wrong: tell the coordinator.
5. The Memory tab moves calmly; with "reduce motion" on in the OS nothing moves.
6. Also look at: the Owner page (save a profile, character count), the status bar's Memory segment, the collision warning in the job editor when two jobs of one bot overlap.

Anything that fails goes back to the coordinator as a fix lane before M2 builds on it.

## Open for Jace: decisions and the unsure list

- One line per issue and decision of this session: `docs/superpowers/KM-M1-ISSUES-FOR-REVIEW.md`.
- The full routed list, with the "Unsure — for Jace" sections: `docs/superpowers/KM-COORDINATOR-NOTES.md`.

The calls most worth a look, because they depart from the spec or the plan:

1. Every layout 2 run takes the bot lock exclusively, read-only runs included (spec §6.5 says shared for read-only).
2. Hand edits pass the instruction check and the gate, like an `exposed` run (the spec only says they are labelled).
3. The legacy `MEMORY.md` block after an upgrade is `exposed` and not wrapped; wrapped only under `memory_trust_policy = strict`.
4. Note-made identity and owner-profile proposals append on approval instead of replacing.
5. Owner-profile revisions live in their own table `owner_profile_revisions`.
6. The "unreviewed" wrapper markers carry a random per-build code, so `memory show --context` and a real run differ in that code.

### Added 2026-11-24 (M2 wave 2.2): calls that depart from the spec or the plan

Coordinator calls:

1. **`QUIZ.md` is carried as text.** The plan's `Checked.new_questions: Vec<DraftQuestion>` is `Checked.quiz_text: Option<String>` (at most 4,000 characters). Reason: the parser belongs to Task 20, which was built in parallel. Task 21 calls `memory::test::parse_question_file(text)` and then `accept_sleep_questions(dirs, bot, drafts)`.
2. **Who sets the row's state on a revert.** `revert_consolidation(…, Revert)` needs a `completed` row and sets it to `reverted`. `revert_consolidation(…, TestRevert)` needs a `running` row and leaves its state alone; the runner ends it with `finish_consolidation(…, RevertedByTest, …)`, which holds the failure count and the retry time.
3. **The owner-rank rule for sleep is narrower than "a note supports the file"** (after the security review, see below). An owner note supports a change only when its text appears in that file's output, and one note covers one changed owner line. An owner-rank reconcile candidate covers only the fact it targets; when that target is an owner fact it must be on the candidate's `similar` list, and the result must carry the candidate's text with rank `owner`. A file with `rank: owner` in its frontmatter can never be removed by sleep. A new decision that supersedes an owner decision needs an owner note whose text is in the new decision.
4. **"Overdue" in sleep health is wall-clock time** since the last good sleep. The spec counts only time the host was up; host-up time is not recorded anywhere.

Calls the agents made, accepted in review, for Jace to confirm:

5. **Part A writes no revision when it archives, restores or ages out a file.** The files move and nothing is deleted, but History and point-in-time restore do not see those moves. Reason given: a revision is stamped with the real clock, so it would count as a new event and the second run would not be idempotent.
6. **`CLOSE_LOOKBACK_DAYS` went from 31 to 30** (`digest.rs`), to match the 30-day age-out. The runner's end-of-run `close_days` uses it too.
7. **A day digest gets a closing mark:** once a day is over, `covered_until` is set to the end of that day. The first `close_days` after midnight rewrites each past day digest once.
8. **"A read restores an archived file" happens at the next part A**, not at the moment of the read.
9. **The instruction-shape check is not run on what sleep writes**, only the secret check and the `external` rule. A skill line that sleep writes from an `exposed` note is not held as a proposal the way a run's edit is.
10. **Sleep output is labelled `clean` on Claude** (or with no runtime), `exposed` on other runtimes, `external` when the scratch held external material. The pin that makes a Claude upkeep run clean (`--setting-sources` pinned to none) is not verified by hand yet, so `clean` is optimistic until the real-CLI check.
11. **The read-path guard uses its own measure** of the loaded total (body characters of active and dormant knowledge files, each capped at its kind's limit), not the loader.
12. **Sleep cannot drop an owner-rank note** (`[drop]` on one is ignored). A sleep output without frontmatter is rejected, not repaired. The strict trust policy is not applied to sleep output.
13. **Conflict rows are opened at go-live**, not at check time; a held run opens none until it is applied; conflicts opened by a sleep that is later reverted stay open. `apply_held` runs the per-file checks again but not the whole-run guards (the owner approved).
14. **Layer 1 result rows store `graded_on = 'evidence_and_answer'`**: the CHECK constraint has no value for "evidence only".
15. **The weekly priming check is one `memory_test_runs` row** (phase `weekly_priming`, the two arms as JSON in `per_category`), with no per-question rows. A "clear result" is a gain of 10 points or more, or of 0 or less, in each of the last four checks.
16. **The embeddings recommendation** is measured live with FTS over tagged questions that have `paraphrase_of` set, not over 14 nights of history; "aliases did not close the gap" is not measured. Nothing is enabled or written.
17. **Import moves the question file even when some blocks were rejected.** Dutch questions get the tag `cross_language`; tags do not survive an export and re-import (the file format has no `tags:` line). A sleep-written abstention question is always rejected (no cited file to check).
18. **Key terms:** the first word of an answer counts as a name only when it is all capitals, and common sentence openers are skipped, so "Telegram is first." gives no key term. `must_contain` covers such answers.
19. **Tasks 18 and 19 wrote code and tests in one pass**, not tests first. Both agents then broke the code on purpose to see the tests fail. In Task 18 that showed `pinned_never_archived` does not prove the pin guard: a pinned file is always on the index, so it never gets dormant.

### Added 2026-11-24, second session (Tasks 21–24): calls that depart from the spec or the plan

Coordinator calls:

20. **The simulations are short (Jace's quick-test rule).** The plan's `six_months_…` tests (180 days, up to 60 s each) are `long_run_model_never_runs`, `long_run_model_follows_rules` and `restore_after_three_days_then_undo`: 2 simulated days on seeded old state (40 knowledge files unused for 180 days, a month of day digests, 12 week digests, notes already offered 13 times, 2 failed nights). **Not covered:** slow build-up over months, week-digest ageing, "reading restores an archived file", note expiry after 14 completed passes, the "pending above 40" rule beyond 2 days, the score trend over several nights, health on every run (checked at the end only). The helper takes the number of days as a parameter (`crates/kronloop-core/tests/support/sim.rs`).
21. **Upkeep runs on Claude get path-scoped file rules for their work folder** (`scoped_file_tools`), in line with Jace's M1 decision for clean runs, instead of the plan's bare `Read,Edit,Write,Glob,Grep`. The rules apply even when the pin switch is off. The `//` rule form is still unverified.
22. **The test's answering run and the priming probe work in the bot's `memory/` folder, read-only,** so the bot can open files as in a normal run (the plan said "no memory dir added"). Rust records the folder before the call and puts back any change after it, as for a read-only job.
23. **Health in mechanical mode.** In `full` mode a `completed_mechanical` night still clears the failure count. In `mechanical` mode it does not: 3 or more model failures since the last `completed` sleep keep the bot at Error with the mode named; mechanical mode with fewer is a Warn line. Two Error lines can show at once ("N sleep failures in a row" and the mode line).
24. **Every `memory test` command is refused inside a run, the reads too** (`list`, `history`, `export`, `import --dry-run`, the failing list), so a bot cannot read its own answer key through the CLI. `sleeps` and `sleep-show` stay readable.
25. **A new webview permission: `dialog:allow-open`** in `src-tauri/capabilities/default.json`, so Import can open the file picker. Nothing broader.
26. **Additions that are not in the plan:** the runner flag `--consolidate <bot> --mechanical-only` (part A and layer 1, no model, the stored mode untouched; "Run now without the model" in the UI); the read path for failing questions (`latest_failing_questions`, Tauri `memory_test_failing`, no CLI subcommand, so `test_failing` in `memory_ops.rs` carries `#[allow(dead_code)]`); `consolidation_state`, `list_consolidations`, `get_consolidation`, `list_test_runs`, `set_consolidation_cron`; `find_model_work`, `check_evidence` and `set_question_status` became `pub`.
27. **The sleep path's helpers read the sleep clock** (`memory::sleep::now_ms()`, the real clock in a release build): `record_revision_with_snapshot`, `commit_hand_edits`, `refresh_after_change`, `rebuild_memory_index`, `store_note`.

Calls the agents made, accepted in review, for Jace to confirm:

28. **The run manifest is opened only around go-live,** not before part A (part A's own recovery would commit the sleep's manifest as an orphan).
29. **The weekly priming check writes no row in History;** its logs go to `kronbots/<bot>/priming/<time>/`.
30. **The end-of-run due check fires only for a bot whose `kronloop-sleep-<slug>` job exists.**
31. **`consolidation_runtime` is ignored;** upkeep always uses the bot's own runtime.
32. **System jobs** are created disabled, given their kind and bot by SQL, then enabled and installed. Removing one means uninstall and disable, not delete (a delete would cascade to its `runs` rows). `set_consolidation_cron` also writes the sleep job's cron directly, because `update_job` refuses system jobs.
33. **Detached start:** `DriverKind` is defined in `detached.rs`; outside systemd the runner starts in its own process group (not `setsid`: the scheduler crate has no `libc`); `systemd-run` gets `--setenv` for `PATH` and `KRONLOOP_DATA_DIR`; the runner takes an optional `--trigger`.
34. **A deferral (host or bot busy) sets `retry_at = now`,** so the next due-check retries it 15 minutes later.
35. **A manual layer 1 test run (`memory test run --layer 1`) is stored with phase `after` and no sleep id** (the constraint has no "manual" value), so it shows in the score trend.
36. **`memory test draft`** works on a copy of the knowledge files in `owner/test-drafts/.work-<uuid>/`, removed afterwards; it uses `consolidation_model` when set; it finds the program with its own `PATH` lookup and does not manage a process group.
37. **Editing a question without changing its wording is refused** (the id is a hash of the text); an edit is "retire the old, store the new".
38. **UI:** a question that needs your confirm shows what changed in its source but not the suggested new answer (the backend does not store it); the detail panel of a held sleep may show no diffs (nothing went live), the held card lists the files it would change; scores are shown as 0–100 with one decimal; the "Failing now" list is ordered by category name.

### Added 2026-11-27 (device time): decided by Jace, and calls for him to confirm

**Decided:** days are device days (see the rules). This closes the M1 unsure item "days in digests are UTC days" in `KM-COORDINATOR-NOTES.md`.

Coordinator calls in the brief:

39. **`--json` output and everything returned to the desktop stay UTC instants** (`memory_restore` `rfc3339_ms`, Tauri `ms_rfc3339`): they are read by machines, and the UI already formats them with `toLocaleString()`. Only text printed for a person changed.
40. **Not changed:** scheduler unit name stamps (`due.rs` `stamp`, `main.rs`), `cron.rs` and the collision check's `fires` (it evaluates cron lines in UTC for both jobs), log line timestamps in `log_writer.rs`.
41. **The reset time in the CLI's usage-limit message is still ignored.** A deferral waits for the next local midnight whatever the message says.
42. **No migration for existing digest files.** A bot that already has day digests named by UTC day (only the preview bot) keeps those names; new days are local days.

Calls the agent made, accepted in review:

43. **A day with no valid local midnight starts at its first valid minute; an ambiguous midnight takes the earlier instant.** If there is no next midnight at all (out of chrono's range), `next_day` falls back to `now + 24 h`.
44. **`kronloopctl kronbot show` prints whole seconds with the local offset** (it printed fractions of a second in UTC before). `memory restore` text prints local time with milliseconds, so the undo line can be pasted back as `--at` exactly.
45. **Unit tests inside `kronloop-core` take their zone from a thread-local that starts at UTC,** not from the environment variable, so tests running in parallel never change the process environment. Integration tests and other crates use `KRONLOOP_FAKE_TZ_OFFSET_MIN`.

### Added 2026-11-24: security review findings on the lane commits (all fixed, each with a test)

| Where | Finding | Fix |
|---|---|---|
| Task 20 `questions.rs`, `layer1.rs`, `import.rs` | A file in the bot-writable memory folder was read a second time by plain path (symlink followed, size cap skipped) | One no-follow, size-capped read (`read_nofollow_capped`); the imported question file is capped at 256 KB (`094bc33`) |
| Task 19 `checks.rs` | A new decision with `supersedes` retired an owner decision without the owner check | `f0add63` |
| Task 19 `checks.rs` | An owner fact line moved to another file was not compared there | `f0add63` |
| Task 19 `checks.rs` | One owner note unlocked every owner line of a file | `f0add63` |
| Task 19 `checks.rs` | An owner-rank candidate could target any owner fact and skip the check | `8b0079e` |
| Task 21 `consolidate.rs` | The test's answering run was read-only by the CLI's rules only | Rust puts back any change to the memory folder after the call (`5e7e021`) |
| Task 22 `memory_ops.rs` | `memory test list` printed the answer key with no "inside a run" refusal; `memory test export --out` wrote to any path from inside a run | Every `memory test` command refuses inside a run (`439e41a`) |
| Task 21 `consolidate.rs` (found in review) | The 14-day scratch clean-up removed the folder of a sleep still held for approval | Folders of `held` and `running` sleeps are kept (`661f018`) |
| Task 20 `health.rs` (found by the Task 24 simulation) | A bot paused in mechanical mode after three failures read as healthy | See call 23 (`bf21259`) |
| Task 18 `restore.rs` (found in review, not by the tool) | The snapshot clean-up compared absolute paths: after moving the data folder it would have deleted every nightly snapshot | Compared by folder name (`aec0b05`) |

Not checked: whether an owner-rank fact line can exist without an id. The owner-line check goes by id, so such a line would not be covered.

**Unverified against a real CLI (assumptions in the code):** the usage-limit texts the runner matches ("usage limit reached", "hit your usage limit", "quota exceeded", "resource_exhausted"); the `Read(//path/**)` / `Edit(//path/**)` rule form; `--allowed-tools ""` for the judge; `--append-system-prompt-file` for the answering run's memory block; `--strict-mcp-config` with `--setting-sources` pinned to none; the Codex and Gemini upkeep flags (`-s workspace-write|read-only`, `--approval-mode auto_edit|plan`, prompt on stdin).

## Known gaps and small follow-ups (none blocks the hand checks)

- **First-seen hosts have no read command.** The Review part finds them by parsing the added lines of revisions flagged `new-host`. A small `memory_seen_hosts(bot)` command (core + CLI + Tauri) would replace that.
- **`memory_ops.rs` is shared by `#[path]`** between the kronloopctl and Tauri crates. It works; it belongs in core.
- **`memory health` exit code 2** means both "error level" and "the command failed".
- **`memory_approve_proposal` returns `superseded` as success** to the desktop, while the CLI treats it as a refusal.
- **Revert through the CLI re-stamps `updated_at`**, so the file is not byte-identical to the old version (core's own revert test is byte for byte).
- **`in_run()` is a soft control** (it reads a variable the child controls). The hard boundary is the separate-user layer of a later milestone.
- **A put-back that keeps failing has no retry cap**; a repeat is a `restore_failed` strike and health shows an open manifest older than a day.
- **`SystemRun.run_id` is still not written to `audit_log.run_id`** (routed since M0).
- **Windows:** clean-env mode, the memory guards and the new runner paths have never been compiled or run there.
- **Added 2026-11-27:**
  - **The run heatmap counted UTC days; fixed the same night on Jace's go** (`7458108`). The window is now whole local days (the old one was a rolling `days × 24 h`), and `days <= 0` gives today only. The released v0.7.1 still has the UTC heatmap. Not looked at in the running app.
  - **Clock-change days (23 and 25 hours) are not covered by any test.** The helper's code for them is only reachable through `chrono::Local` on a real zone; every test uses a fixed offset. No tz database is available offline (`chrono-tz` is not a dependency).
  - **Nobody watched the two new device-time tests fail on the old code;** the agent reasoned it (UTC days give a 90-minute retry instead of 30, and one day key for both alerts).
  - **`log_writer.rs` log lines are stamped in UTC.**
- **Added 2026-11-24, second session:**
  - **Not built:** `memory test run --layer 2` (no runner mode; the CLI refuses it with a reason); a desktop command to run the test or a sleep dry run (CLI only, so the UI offers neither); a one-click "confirm changed answer"; a real notifier channel (only `none`, plus the debug-only `test-file`).
  - **No success test for applying a held sleep** on the CLI or the desktop: only the stale → `superseded` path and the "not held" refusal are tested there (core tests cover the apply itself).
  - **A bot upgraded before Task 22 has no sleep job** (the preview bot upgraded on 2026-11-22 is one). `sleep-time` then stores the time and reports `installed: false`, and the end-of-run due check never fires for it. No "install the missing schedule" command exists: downgrade and upgrade again, or use a fresh bot, before the M2 hand checks.
  - **Not checked:** whether a command exists to switch a bot from `mechanical` back to `full` mode.
  - **If a put-back after an answering run fails,** its manifest stays open and the next part A commits the leftover change as an orphaned write (recorded and revertible, not silently undone).
  - **`full_timeouts_end_inside_30_minutes_nothing_half_live` covers less than its name:** a timed-out sleep ends `failed_model`, so the fix, answer and judge caps are not each run to their limit.
  - **The CLI needs a built `kronloop-run` binary to start at all** (`Runtime::bootstrap` → `locate_runner_default`), also for commands that never use it. Every `kronloopctl` integration test therefore needs `target/debug/kronloop-run` to exist; `cargo test -p kronloopctl` does not build it. Existing behaviour, left as it is.
  - `ShareBar` in `shared.tsx` duplicates LoadsPart's local `Bar`.
- **Added 2026-11-24:**
  - `build_upkeep_invocation` (specified in the plan's Task 19 block) is not built; Task 21 builds it.
  - `memory_snapshots.path` stores absolute paths. The clean-up no longer depends on them, but a later "restore from snapshot" must not trust them after the data folder moved.
  - `recompute_scores` (`usage.rs`) always marks the playbook dormant, because the playbook is never on the index. Part A leaves the playbook out of archiving and out of its `dormant` count.
  - Helpers that still stamp the real clock whatever `now` the caller has: `commit_hand_edits` (also regenerates `index.md` at real time), `refresh_after_change` / `rebuild_memory_index` without `_at`, `record_revision`, `intake_drop_file`. Part A, the sleep checks and the memory test take `now` as an argument or from `memory::sleep::now_ms()`.
  - The conflict row for a rejected superseding decision has `entity_id` NULL when the new decision file is new.
  - `RECONCILE.md` shows `c-07 (bot, clean)`; the spec's example shows a date there (`ReconcileCandidate` has no date).
  - Stale test questions follow `superseded_by` per file only; fact-level `replaced_by` is not used.
  - The notifier event of the Error health level, the strike for a failed probe, and every model call of the test are left to Task 21.
- **Flaky under load:** `bot_lock_tests::second_writer_waits_then_runs` (seen 2026-11-24), `bot_lock_tests::manual_writer_waits_then_runs`, `bot_lock_tests::escaped_stdout_holder_does_not_hang_runner` and `concurrent_second_run_exits_5` (M0 runner tests with 3-second waits) fail when two workspace suites run at once and pass alone.
- **Timestamps on revisions, notes and run rows use the real clock**, whatever `now` a caller passes. Task 17 added the debug-only `KRONLOOP_FAKE_NOW_MS` hook for sleep claims and reservations. The Task 21 and Task 24 tests need it in the rest of the runner path.

## Known confusions (what misled me or an agent this session, and the truth)

- **2026-11-27, walk-through:** the coordinator thought `priming_recall` was never written, because a search for `test_scores` found no insert. The score table is `memory_test_runs`; `layer1.rs` writes `priming_recall` there (around line 280). Search for the column name, not a guessed table name.

- **Which checkout:** the work is in `~/dev/relay-kronbot` (branch `feat/kronbot-memory`). `~/dev/relay` is a different worktree on the old `fix/export-prefix-keyring-bug` branch; do not build there.
- **"Back to Codex for M1/M2"** in older notes is out of date. Opus (`opus-implementer`, medium effort) is the implementer; Codex only when Jace names it.
- **The plan's lane rule 4 says "Do not commit".** It is overridden in every brief: agents commit early on their lane branch, the coordinator merges.
- **The plan's lane table names branches `km/a-core` … `km/g-ui` and one worktree per lane.** In practice there are three slots (`relay-km-a/b/c`) and one branch per task (`km/t<N>`).
- **The plan's Produces blocks are not all what was built.** Differences that will bite: `save_owner_profile(dirs, text, actor)` returns `OwnerProfileRevision`, not `Revision`; `CommitInput` has `hold_all`; `RunManifest` has `unresolved`; `MemoryContext` has `nonce`; `Invocation` and `HealthReport` have new fields; `JobInstaller` has a required `uninstall`. Read the code, not the plan, for signatures.
- **`Kronbot` and `Job` do not have the 0011 columns** (`memory_budget_chars`, `memory_trust_policy`, `legacy_block`, `project_id`, `pinned_ids`), although the plan reads as if they would. They are behind `memory/settings.rs`.
- **The plan's runner sequence calls `mark_committed` after the commit.** `commit_run_changes` closes the manifest itself; an outside `mark_committed` returns `Validation` while paths are unresolved.
- **`identity_hash` is called a "row hash" in the plan.** It is `SHA256(render_agent_md(bot))`, and that is what `verify_pins` checks.
- **Spec §6.5 says read-only runs share the bot lock.** As built, every layout 2 run takes it exclusively (a coordinator call, on Jace's unsure list).
- **`clean_needs_all_five_conditions`:** the plan says dropping any condition gives `Exposed`; for condition 4 the code follows the spec and gives `External`.
- **"Top forty on the index" is 39 entries** when they are in one section: the section heading counts toward the 40 lines.
- **A file without frontmatter is repaired, not restored;** only frontmatter that fails to parse is restored and saved as a note.
- **`design/` is git-ignored**, so `design/kron-front/MOTION.md` and `design/runtimes/UX-RULES.md` exist only in `~/dev/relay-kronbot`, not in the lane worktrees. Point UI agents at the absolute path, read-only.
- **`cargo` is not on the PATH in agent shells:** `export PATH="$HOME/.cargo/bin:$PATH"`.
- **A red test is not always the change.** The three runner tests with 3-second waits fail when two suites run at once; rerun `cargo test -p kronloop-run --offline` alone. A "failed with exit code 144" notice was each time a killed wait loop or a killed stale run, not a test failure.
- **The "cannot find module" TypeScript notices during a UI lane** are its tests written before the components.
- **Security-review notices arrive in the coordinator's conversation, about an agent's commit.** The agent does not see them; they must be routed.
- **`KM-M1-ISSUES-FOR-REVIEW.md` was saved word for word on Jace's request** and has one stale line ("an agent is writing it now" about the read-path gate test, which is merged as `76f5bc2`).
- **Added 2026-11-27:**
  - **Two sleep tests failed in the hour before midnight UTC (00:00 to 01:00 CET in winter), and only then.** `H::with_memory` took `chrono::Utc::now()` as `base`, the tests checked something at `base + HOUR`, and the product counted UTC days, so that hour fell on the next day. Seen at 23:13 and 23:17 UTC on `a0e32ec`; the same file had passed 24 of 24 on 2026-11-24 around 03:00 UTC. Since `02862ae` `base` is noon UTC of today's date with the zone fixed at UTC. It is today's date and not a fixed instant because `cleanup_old_scratch` compares folder times against the real clock and run rows are stamped with it. The full suite passed on the fixed code at 23:41 UTC, inside the hour that broke before.
  - **Zone override for tests:** `KRONLOOP_FAKE_TZ_OFFSET_MIN` (whole minutes east of UTC, constant `localtime::FAKE_TZ_ENV`), debug builds only, read in `localtime::fake_offset()`. Set by `sleep.rs` `H::with_memory` (0), `tests/support/sim.rs` `set_now` (0) and `read_path_bound.rs` (0). A new integration test that asserts on a date must set it, or it depends on the machine's zone.
  - **Because the core unit tests are pinned to UTC by a thread-local, running them under different `TZ` values proves nothing;** only the runner's `--test sleep` runs go through the real override.
  - **"Not hardcoded" (Jace) meant the zone, not the tests' start time.** A fixed time of day as the start of a test is fine; a fixed zone or UTC days in the product is not.
  - **A background `cargo` command fails at once with "command not found"** when the `PATH` export is missing; the wrapper then still reports exit 0. Read the log's `exit` line.
  - **Test totals:** 775 on `a0e32ec`, 783 on `9e2c27b`, summed over every `test result:` line of `--no-fail-fast`.
- **Added 2026-11-24, second session:**
  - **The full workspace suite is off limits** unless Jace asks (see the rules). Verify with format, lint and the filtered groups listed under "Where things stand".
  - **`kronloopctl` always talks to the real scheduler** (`default_driver()` → `SystemdDriver` with the real command runner); there is no fake-scheduler hook in the product. The CLI tests are safe only because `crates/kronloopctl/tests/support/mod.rs` puts fake `systemctl` and `systemd-run` scripts alone on `PATH` and points `HOME` and `XDG_CONFIG_HOME` at a temp folder. Any new CLI test must go through that helper, or it installs real units.
  - **`memory_sleep_cli` once gave 15 passed, 2 failed on its first run after a merge, then 17 passed.** The cause was not pinned down. Two of its tests started a prebuilt runner binary; they now run the sleep in-process (`9113965`), and three runs in a row passed.
  - **A grep for `FAILED|error|panicked` over test output matches test names** such as `…_error_does_not_block_startup`; read the `test result:` line.
  - **The briefs of this session assumed things the code did not offer** (a public work-list function, a setter for the sleep time, a mechanical-only runner mode, a per-question results read). The Task 22 and Task 23 agents stopped and asked before writing; the answers are calls 24–26.
  - **`src-tauri/gen/` is git-ignored;** the capability change is in `src-tauri/capabilities/default.json` only.
  - **`long_run.rs` takes 10–15 s for its three tests** (they run one after another, about 3 s each alone, slower while another build runs).
  - **Debug-only test switches added:** `KRONLOOP_UPKEEP_WAIT_MS`, `KRONLOOP_SLEEP_BOT_RETRY_MS`, `KRONLOOP_UPKEEP_SCALE`, `KRONLOOP_UPKEEP_POLL_MS`, and the settings value `memory.notifier = test-file`.
- **Added 2026-11-24:**
  - **"Agent is waiting on its own background work" was never a stall this session.** Each time it was the agent's own test run: a command that takes over two to three minutes is moved to the background by the tool, even with a long timeout. Check `ps` for cargo in that worktree before nudging; the agent resumes by itself when the run ends.
  - **A "finished" notice arrives again after every resume** of an agent and refers to its previous report, not to the new work.
  - **`cargo test --workspace --offline` stops at the first failing test binary**, so a flaky runner test gives a low total (508 in one lane). Use `--no-fail-fast` for counts.
  - **Test totals differ by how they are summed:** the lib tests of `kronloop-core` alone (388 after Task 19) versus all its test binaries (421 with Tasks 18 and 19 merged).
  - **Task 17 was already committed** when this session began, straight onto `feat/kronbot-memory`, while the memory note still said "M2 not started". The earlier text below ("Task 17 is implemented locally", "616 Rust workspace tests") is that session's own statement.
  - **`ModelWork` string formats, as Task 18 emits and Task 19 reads them:** `overrides`, `over_limit`, `digests_to_polish` are paths relative to `memory/`; `duplicate_skills` are pairs of entity ids (smaller first); `review_skills` are entity ids; `Note.about` is free text that counts as a topic when it equals a fact topic's entity id; `ReconcileCandidate.similar` is `(fact line id, text, topic entity id)`. Task 18 first emitted revision ids in `overrides`, which Task 19 would have skipped; fixed in `1516a3f`.
  - **Plan signatures that differ from the code:** `accept_sleep_questions(dirs, bot, drafts)` takes `dirs`; `ImportLine.result` is `Result<Imported, String>` (`New`, `AlreadyThere`, `Skipped`); `parse_question_file` returns `Vec<ParsedBlock>`; `Checked` also carries `unsafe_paths`, `offered_notes`, `had_external` and the two pin hashes; `Layer1Report` has `run_id`, `stale`, `items`; `grade_layer2(…, tool_wired = true)` returns a validation error (ledger grading is M3).
  - **The scratch record lives outside the model's folder:** `consolidations/<id>/scratch.json`; the model works in `consolidations/<id>/work/`, with live files copied under `work/files/<path in memory/>`.
- **Preview port 1420 was already occupied on 2026-11-22.** The existing Vite server was serving the same checkout. The successful launch used the preview environment with `tauri dev --no-watch --config '{"build":{"beforeDevCommand":null}}'`.

## How the lanes were run (so the next session does it the same way)

- **Worktrees:** `~/dev/relay-km-a`, `-b`, `-c` are three build slots with warm `target/` dirs (12–18 GB each). `-c` has a real `node_modules` (`pnpm install --frozen-lockfile`; never a symlink). Per task: `git checkout -b km/t<N> feat/kronbot-memory` in a free slot. Sidecar binaries are already in each slot's `src-tauri/binaries/`.
- **Brief:** self-contained; names the worktree and branch, the plan task (authoritative), the spec sections, the merged code to read, the decisions already made, the files the agent may touch, the checks, a time box, and the report format. It overrides the plan's "do not commit" rule: agents commit early on the lane branch.
- **In every brief:** `export PATH="$HOME/.cargo/bin:$PATH"`; run cargo and pnpm **in the foreground only**; the three flaky tests above.
- **2026-11-27, second lane:** `km/heatmap-device-time` in slot `relay-km-c` (the slot with a real `node_modules`), one `opus-implementer` agent at medium effort, 20-minute time box, done in under 3. Review: diff read, its five checks rerun, merged `--no-ff`.
- **2026-11-27:** one lane, `km/device-time` in slot `relay-km-a`, one `opus-implementer` agent at medium effort, 45-minute time box, done in about 15. It reported once and nothing stalled. Review: diff read, format, lint and `--test sleep` in four zones rerun on the lane, merged `--no-ff`, then the full suite on the merged tip.
- **Stall pattern:** sending a message to a running agent moves its current command to the background, and the agent may then wait for a notice that never comes. On any "waiting on its own background work" notification, check the worktree (`git log`, `ps` for cargo); if nothing is running, tell the agent to rerun in the foreground.
- **An interrupt on the owner's side stops running agents and they cannot be resumed.** Commit their uncommitted work as a WIP commit on the lane branch and start a fresh agent from it.
- **Review:** read the diff, rerun the checks myself (under five minutes), send fixes back to the same agent, then `git merge --no-ff` into `feat/kronbot-memory` from `~/dev/relay-kronbot`. When two lanes both add `pub mod` lines to `memory/mod.rs`, merge the integration branch into the lane first, resolve there, rerun the checks, then merge.
- **The automated security review** runs on each agent commit and reports back to the coordinator. Most findings were real; route them to the owning agent with a test for each. On heuristics (the shape rules) stop after the rounds that fail closed, and put the rest on the unsure list.
- **Second session of 2026-11-24 (Tasks 21–24):**
  - `relay-km-b` ← `km/t21`; then `relay-km-c` ← `km/t22` and `relay-km-a` ← `km/t24` together; then `relay-km-c` ← `km/t23`; last `relay-km-c` ← `km/t22-fix`. One `opus-implementer` agent per task at medium effort; every brief carried Jace's quick-test rule. First reports after 22 minutes (Task 21), 28 (Task 22, after a question at 4 minutes), 17 (Task 24) and 11 (Task 23).
  - Fix rounds and answers went to the same agent with `SendMessage` after it had reported; an agent whose first worktree was in use got a fresh branch in a free slot.
  - Merge order: `km/t21`, `km/t24`, `km/t22`, `km/t23`, `km/t22-fix`, no conflicts.
  - `km/t21`, `km/t22`, `km/t22-fix`, `km/t23`, `km/t24` are merged and can be deleted; `relay-km-a` sits on `km/t24`, `-b` on `km/t21`, `-c` on `km/t22-fix`.
- **Session of 2026-11-24 (Tasks 18–20):**
  - Slots: `relay-km-a` ← `km/t18`, `relay-km-b` ← `km/t19`, `relay-km-c` ← `km/t20`, each branched from `98beec6`. Three `opus-implementer` agents at medium effort, started together. First reports after about 27, 29 and 38 minutes.
  - Fix rounds went to the same agent with `SendMessage` after it had reported (it resumes with its context). No message was sent to a running agent. Security-review notices were held until the lane's report, checked against the code, then sent with a named failing test for each.
  - The two lanes shared one type (`DraftQuestion`) that the plan gave to both; settled before dispatch by the `quiz_text` call above, so no lane coded against an interface that was not merged.
  - Merge order: `km/t19`, `km/t18` (one conflict in `memory/sleep/mod.rs`, both sides adding `pub mod` lines; resolved by keeping all, sorted), the Task 19 follow-up, `km/t20`. Format, lint and core tests rerun after the first two merges; the full gate rerun after the last.
  - A watch on the three worktrees (no cargo or test process for three minutes) showed a real stall would be visible; none happened.
  - `km/t18`, `km/t19`, `km/t20` are merged and can be deleted; the three slots still sit on them.
- **Leftover branches:** `km/t6` … `km/t16`, `km/t11-fixtures`, `km/dbus-block`, `km/m1-gate-c4`, `km/a-core`, `km/b-runner`, `km/c-surfaces` are all merged and can be deleted. The three slot worktrees currently sit on `km/m1-gate-c4`, `km/t11`, `km/t16`.

## Where M2 picks up

Plan: `docs/superpowers/plans/2026-11-19-kronbot-memory-m0-m2.md`, "Phase M2: Sleep and the memory test" (Tasks 17–24). Spec: `docs/superpowers/specs/2026-11-19-kronbot-memory-design.md`, §7 in full, §7.6–§7.8 for guards and bounds.

| Wave | Tasks |
|---|---|
| 2.1 | T17 — complete: migration 0012, the claim, the budget, due logic, notifier |
| 2.2 | T18 ∥ T19 ∥ T20 — complete: sleep part A, sleep parts B and C, the memory test |
| 2.3 | T21 — complete: runner modes: consolidate, due-check, schedules |
| 2.4 | T22 ∥ T24 — complete: CLI and Tauri commands; simulations (short version, call 20) |
| 2.5 | T23 — complete: Sleep and Test parts in the UI → **M2 gate: open** → stop and evaluate |

### Where the next session starts (after M2) (added 2026-11-24, second session)

**Updated 2026-11-27 (morning): item 2 is done too, see "M2 gate walk-through" below.** **Updated 2026-11-27: item 1 below is done** (full suite green on `9e2c27b`: 783 passed, 0 failed). Items 2 to 5 are open as written. New for Jace: calls 39–45, and a look at the History heatmap in the preview (it now counts local days). The branch is on origin; `main` is not touched.

**No task is left to build in M2. Do not start M3.** The plan says to stop after M2 and evaluate (plan section "Stop after M2 and evaluate": one pilot bot on the real machine, 14 nights, then decide). What is open, in order:

1. **If Jace allows one longer run:** `cargo test --workspace --offline --no-fail-fast` on the tip, or at least `cargo test -p kronloop-run --offline --test integration` and `cargo test -p kronloop-core --offline --test read_path_bound`. Until then the plan's M2 gate line "the gate commands, all green" is not met.
2. **The plan's M2 gate lists that nobody walked through:** each Appendix C number of the gate against a named passing test, and the M2 matrix (every row with its success and its failure test). C4 and C5 are covered only in the short form of call 20.
3. **Jace's hand checks from M1** (the section above), the real-CLI check first.
4. **Jace's M2 hand checks** (plan, "M2 gate", about 25 minutes, preview data only, started with `~/.cache/kronbot-preview/run-preview.sh` and only with his OK). Use a bot upgraded on this build: the preview bot from 2026-11-22 has no sleep job.
   1. **Run now** on the Sleep part ("Run now without the model" makes no model call): a row appears, ends `completed` or `completed_mechanical`, its diffs open; **Revert** it.
   2. **One real-CLI check of the pin** (a model call, so only Jace runs it): `kronloopctl memory sleep --bot <preview bot>` with one pending note. On a sign-in or flag error: `kronloopctl memory config --claude-pin off`, and tell the coordinator.
   3. Import a small question file with one broken block (this also shows whether the new file-dialog permission works): the broken block is named with its line, the rest is imported.
   4. Close the app and wait 15 minutes with a due sleep pending (preview scheduler): it ran without the app, and the status bar agrees when the app opens again.
   5. `kronloopctl memory health`: readable, and it says "legacy memory still loaded" where that is true.
5. **Jace's unsure list:** calls 1–38 above and the six from M1.

What the pilot needs that is not there yet: a way to give an already upgraded bot its sleep job (known gaps), and a real notifier channel if Jace wants alerts outside the status bar.

### M2 gate walk-through (done 2026-11-27, morning, by the coordinator)

Item 2 of the list above. Done by reading code: every test the plan names for Tasks 17–24 was looked up by name, and each Appendix C number of the M2 gate was matched to tests. No test was run for this.

**Plan names vs code:** 100 of the 106 names exist as written. The other 6 exist under another name: `backoff_1h_4h_next_day` and `three_failures_switch_to_mechanical` are one test, `backoff_1h_4h_next_day_and_three_failures_switch_to_mechanical`; `size_trigger_41_notes` is `size_trigger_41_notes_or_more_than_6000_characters`; `consolidation_mode_off_is_rejected_by_check` is inside `migration_0012_preserves_existing_bots_and_sets_sleep_defaults`; `six_months_model_never_runs` / `_follows_rules` are `long_run_model_never_runs` / `_follows_rules` (call 20).

**Appendix C, M2 half:**

| C | Tests | Verdict |
|---|---|---|
| C4, C5 | `long_run_model_never_runs`, `long_run_model_follows_rules` | **Partial:** 2 simulated days on seeded old state, not 180 (call 20) |
| C6 | `first_good_sleep_with_no_migration_notes_left_drops_legacy_block` | Covered (downgrade half is M1) |
| C10 | `sleep_changing_owner_fact_without_owner_source_needs_owner_conflict_opened` | Covered (run half is M1) |
| C12 | `three_failed_nights_mechanical_mode_health_error_one_notifier_event_a_day`, `status_bar_shows_error_after_three_failures`, `mechanical_mode_after_three_failures_stays_error`, `none_notifier_sends_nothing` | Covered |
| C13 | `clock_jump_forward_one_sleep_missed_days_digested`, `clock_jump_back_does_not_double_fire`, `power_cut_mid_sleep_live_files_unchanged_and_next_due_check_reruns`, `missed_days_all_get_digests` | Covered |
| C14 | `job_during_sleep_waits_then_defers`, `sleep_defers_behind_long_run` (+ M0 lock tests) | Covered |
| C15 | `revert_restores_every_file_and_pending_notes`, `sleep_revert_restores_and_reports` | Covered |
| C24 | `quiet_day_is_mechanical_zero_spawns` | Covered |
| C26 | `garbage_out_bad_files_rejected_alone_guard_holds_live_unchanged`, `nothing_out_is_failed_model` | Covered |
| C27 | `bad_sleep_reverted_by_test_files_equal_before_copies`, `removed_owner_evidence_triggers_revert` | **Partial:** core returns the failed questions (`OwnerEvidenceLost { questions }`); no test checks that the owner is shown which question failed |
| C28 | `scratch_has_no_holdout_or_owner_question`, `sleep_question_with_answer_not_in_file_rejected`, `imported_are_owner_weight_3`, `test_reads_add_no_use_events` | Covered |
| C29 | `supersession_flips_update_question_owner_question_goes_to_confirm`, `seeded_update_question_per_supersession_pair` | Covered |
| C30 | `reconcile_add_update_supersede_noop` | Covered |
| C32 | `duplicate_skills_merged_absorbed_archived_superseded_by`, `skill_5_uses_1_good_flagged_review` | Covered |
| C33 | `priming_check_is_12_invocations_max`, `layer1_metrics_on_fixture` | **Partial:** priming recall is computed; no test checks it is stored every night |
| C41 | `unused_180_days_archived_read_restores`, `pinned_never_archived` | Covered (top-40 index is M1) |
| C43 | `full_timeouts_end_inside_30_minutes_nothing_half_live` | **Partial:** a timed-out sleep ends `failed_model`, so the fix, answer and judge caps are not each run to their limit (known gap) |
| C44 | `thirty_dutch_questions_below_80_recommend_embeddings_nothing_enabled` | Covered |
| C48 | `sleep_moving_external_line_into_skill_rejected` | Covered (run half is M1) |
| C52 | `restore_after_three_days_then_undo` | Covered (reminders half is M4) |
| C65 | `import_reports_per_block_bad_block_skipped_with_line`, `import_unknown_id_rejected`, `import_twice_changes_nothing`, `export_roundtrips_through_import`, `test_draft_writes_file_outside_memory_folder_ten_blocks`, `scratch_has_no_holdout_or_owner_question` | Covered |
| C67 | `day_with_changes_one_sleep_at_most_four_invocations`, `consolidation_model_used_for_sleep_not_for_answering`, `fifth_invocation_not_started_health_note` | Covered |
| C71 | `due_check_starts_sleep_as_its_own_unit`, `two_due_checks_one_claim` | Covered (reminder half is M4) |
| C72 | `two_bots_same_time_never_overlap`, `upkeep_wait_over_90_min_is_deferred_host_busy`, `slots_22_2230_23_2330_then_wrap` | Covered |
| C73 | `fifth_invocation_in_24h_refused`, `fifth_invocation_not_started_health_note`, `weekly_priming_not_counted`, `priming_check_is_12_invocations_max` | Covered |
| C74 | `event_after_digest_extends_it_and_closes_day` | Covered |
| C75 | `digest_polish_alone_is_not_work`, `model_work_with_only_digests_needs_no_model`, `notes_do_not_expire_in_mechanical_mode` | Covered |
| C76 | `file_changed_during_model_window_is_rejected_alone`, `apply_held_after_change_is_superseded_writes_nothing`, `sleep_apply_stale_reports_superseded` | Covered (proposal half is M1) |
| C79 | `external_note_in_scratch_rejects_skill_keeps_fact` | Covered |
| C83 | `shortened_state_section_does_not_trigger_revert`, `abstention_not_in_revert_score`, `layer2_without_tool_graded_answer_only` | Covered |
| C84 | `first_good_sleep_with_no_migration_notes_left_drops_legacy_block` | **Partial:** "the block survives mechanical-only nights" has no test |
| C85 | UI: a `_calls_ipc_and_shows_backend_state` / `_failure_shows_reason_and_restores` pair for every Sleep and Test action, `reduced_motion_runs_no_tween`; CLI `memory_sleep_cli.rs` 17 tests; desktop `commands::memory` success-and-refusal tests | **Partial:** see the matrix row "Apply a held sleep" |

**M2 matrix (success / failure test per row):**

| Row | Success | Failure |
|---|---|---|
| Run sleep now | `sleep_now_starts_its_own_unit_with_manual_trigger`, `sleep_now_starts_unit_and_refuses_running_or_quarantined`, `run_now_calls_ipc…` | `sleep_now_refused_while_running_or_quarantined`, same desktop test, `run_now_failure…` |
| Change sleep time | `sleep_time_updates_cron_and_reinstalls`, `set_sleep_time_reinstalls_and_failed_install_keeps_old_time` | `sleep_time_bad_value_refused`, installer failure in the same two tests |
| Revert a sleep | `sleep_revert_restores_and_reports` | `sleep_revert_lists_later_changed_file_as_conflict` |
| Apply / discard a held sleep | discard: `sleep_discard_ends_held_row_discarded`; **apply: no CLI or desktop success test** (core `golive` covers the apply itself) | `sleep_apply_stale_reports_superseded`, `sleep_list_get_revert_apply_discard_success_and_refusal` |
| Import questions | `test_import_dry_run_then_import_then_second_import_noop` | `test_import_bad_block_reports_line_exit_nonzero` |
| Add / edit / retire | `test_add_edit_retire_and_export`, `test_questions_save_retire_import_export_success_and_refusal` | unknown evidence id in both |
| Export | same two | unwritable path (`/proc/…`) in both |
| Draft (CLI only) | `test_draft_writes_file_outside_memory_folder_ten_blocks` | no budget left, same test |
| Scheduled sleep / due-check | Task 21 tests in `kronloop-run/tests/sleep.rs` | same |

**Other gate lines:** `rg -n "\.local/share/kronloop" crates/*/tests src-tauri` is empty (checked 2026-11-27). "The gate commands, all green": the full suite was green on `9e2c27b` but was not rerun after the heatmap merge `7458108`.

**Result:** the M2 gate's test lists are covered except for the six partials (C4/C5 length, C27 owner message, C33 nightly storage, C43 caps, C84 mechanical nights, held-sleep apply success on CLI and desktop). None blocks Jace's hand checks. Small fix lanes could close C27, C33, C84 and the apply success test (quick tests only). C4/C5 at full length need Jace's go for longer tests.

**Gaps closed the same morning (Jace: "close the gaps you can, list the ones you can't"), merged locally, not pushed:**
- `ee6f94a` (lane `km/gap-apply`, `~/dev/relay-km-c`): `sleep_apply_held_goes_live_with_revisions` (CLI) and `sleep_apply_held_success_goes_live` (desktop). Tests only, no bug.
- `7654323` (lane `km/gap-core`, `~/dev/relay-km-a`):
  - **C27, code change:** a test revert now writes a plain line into the sleep row's `error` (`revert_words` in `crates/kronloop-run/src/consolidate.rs`), naming the failed questions by their text, for example `Undone because your question failed after the sleep: "Where does the office move?"`. `sleep show` and the Sleep part show it. Checked by `bad_sleep_reverted_by_test_files_equal_before_copies`.
  - **C33:** `sleep_stores_priming_recall_every_night`. Test only: the recall was already stored (see "Known confusions").
  - **C84:** `legacy_block_survives_mechanical_only_nights`. Test only, no bug.
  - **C43:** `fix_pass_and_answer_each_hit_their_cap`, `judge_hits_its_cap` (scaled clock, about 1 s each). Test only.
- **Rerun by the coordinator on the lane tips:** `cargo fmt --all -- --check` clean; `kronloopctl --test memory_sleep_cli` 18 passed; `kronloop --lib commands::memory` 25 passed; `kronloop-run --test sleep` 30 passed; the three frozen tests pass. The lanes reported clippy clean and `check-no-unknown-context.sh` OK. The full suite was NOT run.
- **Still open, needs Jace:** (1) C4/C5 at full length (180 days, longer tests); (2) a full-suite run on the new tip; (3) **decision, new call 46:** when the fix pass times out, its scratch is checked anyway, so whatever the cut fix pass wrote that passes the per-file checks goes live. The spec says nothing on this; is a cut fix pass "half-live"? Not changed. (4) The CLI sleep *listing* may not print `error`; `sleep show` does.

### History: where Task 21 started (added 2026-11-24, first session; Task 21 is built)

Task 21 is one lane (Lane B, the runner). It connects what Tasks 17–20 built; none of it runs yet. Read the plan's Task 21 block and spec §7.1–§7.3, then the code below for real signatures.

The order of one sleep, with the functions as built:

1. `claim_consolidation` → host upkeep lock → exclusive bot lock → run manifest (these four are Task 21's).
2. `sleep_part_a(dirs, bot, &c, now) -> PartAReport` (takes no lock; `report.work` is the `ModelWork`).
3. `layer1(dirs, bot, Phase::Before, Some(&c.id))`.
4. `!report.work.needs_model()` → `finish_consolidation(…, CompletedMechanical, …)`.
5. `build_scratch(dirs, bot, &c, &work) -> Scratch`; `record_upkeep_invocation` **before** the model starts; the model call through `build_upkeep_invocation` (to build, per the plan's Task 19 block).
6. `LiveState::read(dirs, bot)` → `check_scratch(dirs, bot, &scratch, &live) -> Checked`. `checked.nothing_out()` with work waiting → `FailedModel`. `whole_run_guards(&checked, &live)` → `hold_consolidation`. `only_size_or_format_failed(&checked)` → the single fix pass.
7. `go_live(dirs, bot, &c, &checked)`; then `checked.quiz_text` → `memory::test::parse_question_file` → `accept_sleep_questions(dirs, bot, &drafts)`.
8. `layer1(…, Phase::After, …)`; when `layer2_due`: `sample_layer2` → `record_layer2_sample` → `answer_prompt` → model → `grade_layer2(…, tool_wired = false)` → `judge_prompt` / `apply_judge` for at most six undecided.
9. `should_revert(&before, &after, l2, &changed_files)` → `revert_consolidation(…, RevisionSource::TestRevert)` → `finish_consolidation(…, RevertedByTest, …)`. Otherwise `Completed`.

Also for Task 21: `probes_layer1`, `probe_questions`, `grade_probe` and the `STRIKE_PROBE_FAILED` strike; `plan_priming_check`, `record_priming_check`, `priming_check_due`; `seed_questions` and `refresh_stale`; `sleep_health` and the one-a-day notifier event; `next_free_sleep_slot` before a bot is switched to layout 2; `reap_dead_consolidations` at start. Its clock tests (Review Focus 5) need the fake clock in the helpers listed under known gaps.

The open real-CLI check decides whether a Claude upkeep run may be labelled `clean` (`--setting-sources` pinned to none) and whether the path-scoped file rules work; Task 21 builds on both.

Task 17 added schema 12, atomic claims, due checks, retry backoff, and upkeep budgets. The runner wiring starts in Task 21.
Linux verification passed: 616 Rust workspace tests, core Clippy, formatting, and the audit-context check.

- Reserve budget with `record_upkeep_invocation` before starting each model invocation. The `memory_upkeep_invocations` ledger tracks individual calls and reserved timeouts because one run row can contain zero or several calls. Weekly priming has its own budget.
- Choose the initial slot with `next_free_sleep_slot` before switching a new bot to layout 2. The query counts the slots of existing enabled layout 2 bots.
- Due checks use indexed facts and their topic timestamps, notes, oversized files, unresolved overrides, exact skill duplicates, and skill outcome counts. Task 18 adds detailed candidate discovery, including near-duplicate skills.
- `memory::sleep::now_ms` reads the debug-only test clock. The clock still needs to reach the other time producers used by the runner simulation.

Things M2 must know from M1 as built:

- The settings columns live behind `memory/settings.rs` (`memory_settings`, `job_pins`, `sleep_settings`).
- `upgrade_to_layout2` installs no schedule yet; Task 21 extends it behind the same interface.
- Digests are written by `close_days` (day `YYYY-MM-DD.md`, week `YYYY-Www.md`, month `YYYY-MM.md`), always with `source_trust`; a late event rewrites the whole day digest, which matters once sleep writes prose into them.
- A file without `source_trust` loads as unreviewed, so everything sleep writes must carry it.
- Layout 2 revisions point at shared `memory-snapshots/objects/<sha256>` before-copies: nothing may delete an object file.
- Strike triggers and the two-strike rule live in `memory/quarantine.rs`; the nightly test's probe uses `STRIKE_PROBE_FAILED`.
- The runner takes the bot lock exclusively for every layout 2 run; sleep and the test take it exclusively for their whole operation, after the host upkeep lock.
- The health "review items" count and the status segment are in `memory/health.rs`; the T5 note about generalising History's status helper for `skipped_unchanged` / `probe_failed` / `interrupted` is still open and becomes real in M2.

On 2026-11-22 Jace approved starting M2 after opening the isolated preview on M1 (`64c8afc`, preview schema 9 → 11). The live Claude check is still unverified. Its result can affect `memory.claude_block_via`, `memory.claude_pin_settings`, and the scoped file rules needed by later runner work.
