# Kronbot memory — handoff after M1

Written 2026-11-20 at the end of the M1 build session. Updated 2026-11-22 after the first M2 task.

## Rules that hold in every session (read first)

- **Never push, never merge to `main`** without Jace's go. All of this is local.
- **Never run `pnpm tauri dev` against real data.** The only way to look at the app is `~/.cache/kronbot-preview/run-preview.sh` (its own data and config dirs), and only Jace or the coordinator starts it. Never start it without Jace's OK.
- **Never touch `~/.local/share/kronloop/`** and never run a real scheduler install (`systemctl --user`, `crontab`) from tests or agents.
- **Never `git stash`.** Commit to the lane branch instead.
- **No model call in any test.** The one real-CLI check is Jace's.
- **Who does what:** the main session (Fable) plans, briefs, reviews and merges locally. Code is written by `opus-implementer` agents at medium effort, one fresh agent per task, in a lane worktree. The agent stops and asks instead of deviating.
- Plain jobs and layout 1 bots are frozen: `plain_job_args_unchanged_golden`, `kronbot_inherits_model_and_tools_job_wins`, `memory_contract_exact_text` stay green with assertions untouched.

## Where things stand

- **Branch:** local `feat/kronbot-memory` in `~/dev/relay-kronbot`. M1 ended at `64c8afc`.
- **M0:** done last session. **M1:** every task (6–16) is built, reviewed and merged, plus the Task 11 fixture prep, the keyring block and the gate's read-path test.
- **M2:** Task 17 is implemented locally. Next are Tasks 18–20.
- **Gate commands, run on the tip with everything merged (2026-11-20):** `cargo fmt --check` clean · `cargo clippy --workspace --all-targets --offline -- -D warnings` clean · `./scripts/check-no-unknown-context.sh` OK · `cargo test --workspace --offline` 596 passed, 0 failed · `pnpm typecheck` clean · `pnpm test -- --run` 87 passed in 22 files · the three golden tests pass by name.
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
- **Flaky under load:** `bot_lock_tests::manual_writer_waits_then_runs`, `bot_lock_tests::escaped_stdout_holder_does_not_hang_runner` and `concurrent_second_run_exits_5` (M0 runner tests with 3-second waits) fail when two workspace suites run at once and pass alone.
- **Timestamps on revisions, notes and run rows use the real clock**, whatever `now` a caller passes. Task 17 added the debug-only `KRONLOOP_FAKE_NOW_MS` hook for sleep claims and reservations. The Task 21 and Task 24 tests need it in the rest of the runner path.

## Known confusions (what misled me or an agent this session, and the truth)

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
- **Preview port 1420 was already occupied on 2026-11-22.** The existing Vite server was serving the same checkout. The successful launch used the preview environment with `tauri dev --no-watch --config '{"build":{"beforeDevCommand":null}}'`.

## How the lanes were run (so the next session does it the same way)

- **Worktrees:** `~/dev/relay-km-a`, `-b`, `-c` are three build slots with warm `target/` dirs (12–18 GB each). `-c` has a real `node_modules` (`pnpm install --frozen-lockfile`; never a symlink). Per task: `git checkout -b km/t<N> feat/kronbot-memory` in a free slot. Sidecar binaries are already in each slot's `src-tauri/binaries/`.
- **Brief:** self-contained; names the worktree and branch, the plan task (authoritative), the spec sections, the merged code to read, the decisions already made, the files the agent may touch, the checks, a time box, and the report format. It overrides the plan's "do not commit" rule: agents commit early on the lane branch.
- **In every brief:** `export PATH="$HOME/.cargo/bin:$PATH"`; run cargo and pnpm **in the foreground only**; the three flaky tests above.
- **Stall pattern:** sending a message to a running agent moves its current command to the background, and the agent may then wait for a notice that never comes. On any "waiting on its own background work" notification, check the worktree (`git log`, `ps` for cargo); if nothing is running, tell the agent to rerun in the foreground.
- **An interrupt on the owner's side stops running agents and they cannot be resumed.** Commit their uncommitted work as a WIP commit on the lane branch and start a fresh agent from it.
- **Review:** read the diff, rerun the checks myself (under five minutes), send fixes back to the same agent, then `git merge --no-ff` into `feat/kronbot-memory` from `~/dev/relay-kronbot`. When two lanes both add `pub mod` lines to `memory/mod.rs`, merge the integration branch into the lane first, resolve there, rerun the checks, then merge.
- **The automated security review** runs on each agent commit and reports back to the coordinator. Most findings were real; route them to the owning agent with a test for each. On heuristics (the shape rules) stop after the rounds that fail closed, and put the rest on the unsure list.
- **Leftover branches:** `km/t6` … `km/t16`, `km/t11-fixtures`, `km/dbus-block`, `km/m1-gate-c4`, `km/a-core`, `km/b-runner`, `km/c-surfaces` are all merged and can be deleted. The three slot worktrees currently sit on `km/m1-gate-c4`, `km/t11`, `km/t16`.

## Where M2 picks up

Plan: `docs/superpowers/plans/2026-11-19-kronbot-memory-m0-m2.md`, "Phase M2: Sleep and the memory test" (Tasks 17–24). Spec: `docs/superpowers/specs/2026-11-19-kronbot-memory-design.md`, §7 in full, §7.6–§7.8 for guards and bounds.

| Wave | Tasks |
|---|---|
| 2.1 | T17 — complete: migration 0012, the claim, the budget, due logic, notifier |
| 2.2 | T18 ∥ T19 ∥ T20 — sleep part A, sleep parts B and C, the memory test |
| 2.3 | T21 — runner modes: consolidate, due-check, schedules |
| 2.4 | T22 ∥ T24 — CLI and Tauri commands; six-month simulations |
| 2.5 | T23 — Sleep and Test parts in the UI → M2 gate → stop and evaluate |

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
