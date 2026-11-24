# Kronbot memory — handoff after M1 and M2 wave 2.2

Written 2026-11-20 at the end of the M1 build session. Updated 2026-11-22 after the first M2 task. Updated 2026-11-24 after M2 wave 2.2 (Tasks 18–20 merged); the session stopped there on Jace's instruction.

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
- **M2:** Tasks 17–20 are built, reviewed and merged (waves 2.1 and 2.2). Tip `7d9f338` plus this handoff commit. Next is Task 21 (wave 2.3). Nothing calls the new code yet: no runner mode, no CLI command and no UI part uses it before Tasks 21–23.
- **Gate commands, rerun by the coordinator on `7d9f338` with Tasks 17–20 merged (2026-11-24, no lane running at the same time):** `cargo fmt --all -- --check` clean · `cargo clippy --workspace --all-targets --offline -- -D warnings` clean · `./scripts/check-no-unknown-context.sh` OK · `cargo test --workspace --offline --no-fail-fast` 710 passed, 0 failed · `pnpm typecheck` clean · `pnpm test -- --run` 87 passed in 22 files · the three golden tests pass by name.
- **Not verified by anyone:** the app has not been built or opened on the M2 code; no sleep, test or snapshot has run outside unit tests; no agent CLI has been called by any of it; nothing was tried on macOS or Windows. Which of the six M1 hand checks below Jace did on 2026-11-22 is not recorded; the real-CLI check is open.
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

### Added 2026-11-24: security review findings on the lane commits (all fixed, each with a test)

| Where | Finding | Fix |
|---|---|---|
| Task 20 `questions.rs`, `layer1.rs`, `import.rs` | A file in the bot-writable memory folder was read a second time by plain path (symlink followed, size cap skipped) | One no-follow, size-capped read (`read_nofollow_capped`); the imported question file is capped at 256 KB (`094bc33`) |
| Task 19 `checks.rs` | A new decision with `supersedes` retired an owner decision without the owner check | `f0add63` |
| Task 19 `checks.rs` | An owner fact line moved to another file was not compared there | `f0add63` |
| Task 19 `checks.rs` | One owner note unlocked every owner line of a file | `f0add63` |
| Task 19 `checks.rs` | An owner-rank candidate could target any owner fact and skip the check | `8b0079e` |
| Task 18 `restore.rs` (found in review, not by the tool) | The snapshot clean-up compared absolute paths: after moving the data folder it would have deleted every nightly snapshot | Compared by folder name (`aec0b05`) |

Not checked: whether an owner-rank fact line can exist without an id. The owner-line check goes by id, so such a line would not be covered.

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
- **Stall pattern:** sending a message to a running agent moves its current command to the background, and the agent may then wait for a notice that never comes. On any "waiting on its own background work" notification, check the worktree (`git log`, `ps` for cargo); if nothing is running, tell the agent to rerun in the foreground.
- **An interrupt on the owner's side stops running agents and they cannot be resumed.** Commit their uncommitted work as a WIP commit on the lane branch and start a fresh agent from it.
- **Review:** read the diff, rerun the checks myself (under five minutes), send fixes back to the same agent, then `git merge --no-ff` into `feat/kronbot-memory` from `~/dev/relay-kronbot`. When two lanes both add `pub mod` lines to `memory/mod.rs`, merge the integration branch into the lane first, resolve there, rerun the checks, then merge.
- **The automated security review** runs on each agent commit and reports back to the coordinator. Most findings were real; route them to the owning agent with a test for each. On heuristics (the shape rules) stop after the rounds that fail closed, and put the rest on the unsure list.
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
| 2.3 | **T21 — next:** runner modes: consolidate, due-check, schedules |
| 2.4 | T22 ∥ T24 — CLI and Tauri commands; six-month simulations |
| 2.5 | T23 — Sleep and Test parts in the UI → M2 gate → stop and evaluate |

### Where the next session starts: Task 21 (added 2026-11-24)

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
