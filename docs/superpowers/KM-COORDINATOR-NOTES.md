# Kronbot Memory M0–M2 — coordinator routed items

Items surfaced by Fable-high verification that are deferred to a later task (not bugs in the owning task). Clear each when its target task lands.

## For Task 5 (M0 surfaces, Lane C+G)
- [ ] **TS `over_budget` → `over_limit` rename.** Task 2 renamed the serialized `Revision` field to `over_limit`. Update the frontend reads so the "over budget" badge keeps working end-to-end: `src/components/MemoryDiff.tsx:13`, `src/routes/RunDetail.tsx:43`, `src/routes/KronbotDetail.tsx:108`, and the `Revision` type in `src/lib/ipc.ts`. (Found in T2 verification.)
- [ ] **Deferred rows in History UI.** `src/routes/History.tsx` currently shows `exit_code === null` as "running"; a deferred run (ended_at set, exit_code NULL) must show a neutral "Deferred: …" badge, never "running"/"failed", no duration. `heatmap` (`db.rs` ~627-640) must not count a deferred row as a normal run. (Found in T1 verification; T5 owns this UI.)

## For Task 12 (M1, Lane D — owner/pins/identity)
- [ ] **Reconcile the `identity_hash` definition.** T2 stores `identity_hash = SHA256(render_agent_md(bot))` and refreshes it on ANY update once pinned (`repo.rs:172-175`). Plan line 668 calls it a "row hash" for `identity_row_tampered`. Task 12 must either (a) recompute the SAME basis (`render_agent_md`) when checking tamper, or (b) change T2's basis to the identity fields only (name/role/instructions/working_style) and refresh only on identity change. Pick one and make the stored value and the check agree. C51 also needs the agent.md on-disk pin (possibly a second hash).

## For Task 11 / audit (M1)
- [ ] **`SystemRun.run_id` not written to `audit_log.run_id`** (`audit/sink.rs:52`, untouched by T2). Wire it when system-run audit events are emitted.

## Accepted (plan-literal, no action unless a C-test fails)
- Secret rule: keyword match is substring (`sha` matches "share"); exemption is whole-token only, so `run_id=<uuid>` as one token is still flagged. Matches the plan's literal wording; revisit only if a C22 test fails.
- Historical runs' `kronbot_id` backfilled from the job's current bot (T1); spec silent.
- Revert of a non-MEMORY.md file errors if its parent dir is gone (layout 2 only) — revisit in Task 7.

## T3 residual nits (accepted; address only if they surface)
- [ ] Plain-job output drain now ends at child-exit + 1s cap (not pipe-EOF/timeout) even for plain jobs (`kronloop-run/src/spawn.rs:95,153`); a plain job that leaves a background process holding stdout drops late output instead of logging to EOF. Edge case; gate on `manage_process_group` if it ever matters.
- [ ] A leftover process group whose leader already died is NOT recovered (`timeout.rs:229-230`) — fail-safe (never signals a reused pgid) but can leave an orphan grandchild. Deliberate trade-off.
- [ ] Drain-timeout is silent (`spawn.rs:153`) — add a one-line log when post-exit output is cut.
- [ ] Stale run id in the deferred detail within a ~11s window after a SIGKILLed predecessor (`lock.rs:91`) — cosmetic.
- [ ] macOS/Windows process paths compile-checked only (not run here); `group_alive` returns false if native inspection fails, so a TERM-ignoring group may skip SIGKILL on non-Linux. Revisit if targeting mac/Windows runners.

## For Jace / spec (decide before any Windows runner)
- [ ] **Clean-env mode breaks on Windows.** Spec Appendix H.3 "Passed" is unix-only (`PATH` not `Path`; no `SystemRoot`/`USERPROFILE`/`APPDATA`/`TEMP`/`PATHEXT`). New jobs default to clean, so a new job's CLI on Windows would start with an almost-empty env. Kron targets Linux (grndlab) so this is not a current blocker. Decision needed: add a Windows row to H.3, or gate clean mode to unix (clean==inherit on Windows). (T4 verification.)

## For Task 5 (add to the surfaces work)
- [ ] **`KRONLOOP_DATA_DIR` is stripped in clean mode** (per H.3). An in-run `kronloopctl` call (e.g. the identity-refusal path, or anything under the preview's non-default data dir) would hit the DEFAULT data dir. When wiring in-run surfaces, either pass the data dir through the job env or add it to the clean allowlist for in-run tooling. (T4 verification.)

## T4 residual nits (accepted; address if they surface)
- [ ] Secrets deferral happens AFTER the bot lock is taken (`kronloop-run/src/main.rs:172-250` then ~268-295), so a run can wait the full lock timeout then defer for locked secrets. Bot lock is released by RAII on the early return. Consider checking secrets before taking the bot lock. (T4 verification.)
- [ ] The lock-probe reads each secret unaudited (`main.rs:714-716`) then the audited read injects again (`:385`) — two reads/key; a backend that locks between them lets the run proceed half-configured (narrow window, the case C58 guards). Consider a single read. (T4 verification.)
- [ ] Warnings collected before a deferral (e.g. "kronbot not found") are not written to the deferred run's log. (T4 verification.)
- [ ] Lowercase `http_proxy`/`https_proxy`/`no_proxy` dropped in clean mode (exact to H.3); some CLIs only honour lowercase. Revisit if a runtime needs them. (T4 verification.)

## SECURITY — for Jace's decision (clean-env keyring escape)
- [ ] **XDG_RUNTIME_DIR in the clean allowlist defeats the DBUS block.** Spec H.3 blocks `DBUS_SESSION_BUS_ADDRESS` ("a path to the keyring") but passes `XDG_RUNTIME_DIR`. D-Bus client libs fall back to `$XDG_RUNTIME_DIR/bus` when the address var is unset, so a compromised bot in clean mode can still reach the session bus / secret-service — the exact keyring access the spec tries to block. Flagged by automated security review on `crates/kronloop-core/src/env_mode.rs` (MEDIUM). **Recommended fix (defense-in-depth, honours the spec's intent):** in clean mode, after the allowlist, set `DBUS_SESSION_BUS_ADDRESS=disabled:` (dead fallback) — a 1-line change in env_mode/spawn, plus an H.3 spec note. Alternatives: drop XDG_RUNTIME_DIR, or point it at a private per-run tmpfs. Real socket isolation ultimately needs the separate-user/namespace work (D20/slice) already in the design. Does NOT block T5.

## T5 residual nits (accepted; address in the owning milestone)
- [ ] History/Home/Kronbots handle only `deferred_*` null-exit rows. The other null-exit dispositions (`skipped_unchanged`, `probe_failed`, `interrupted`) would render "exit null" once a later milestone writes them. Generalise the status helper when M1+ starts producing them. (T5 verification.)
- [ ] `withMotion` (`src/lib/motion.ts`) calls `mm.add` on the shared matchMedia with no removal, so contexts accumulate on repeated calls (plan's `void` signature). Negligible in M0 (only the Editor error line); revisit if motion is used on hot paths. (T5 verification.)
- [ ] `motion_reduced_sets_zero_duration` computes the expected value in the test itself, proving `withMotion` passes the right `reduced` flag but not that a production tween gets duration 0; the real line (`Editor.tsx:290`) is untested. (T5 verification.)
- [ ] `identity_update_refused_inside_run` asserts only `.failure()`, not `Validation{field:"identity"}` nor the exit code (not vacuous — row-unchanged + success-without-the-var are checked). Strengthen if revisited. (T5 verification.)
- [ ] `job get` prints `env_mode:`; the plan's T4 matrix uses the shorthand `env:`. Cosmetic label only. (T5 verification.)
- [ ] No Environment field on the NEW-job form (new jobs default to clean; Inherit choosable only after first save, because per-field optimistic save needs a job id). Confirm the UX is intended. (T5 verification.)
- [ ] `Trigger` TS union (`types/relay.ts`) widened but not cross-checked against the Rust `Trigger` enum. (T5 verification.)

## SECURITY — in-run restriction is a soft control (routed)
- [ ] **`env_mode::in_run()` reads `KRONLOOP_RUN_ID` from the child's env**, which the bot process controls, so the in-run identity-edit refusal (`kronloopctl/src/commands/kronbot_update.rs`) can be bypassed by a bot that unsets the var or writes the DB directly. Flagged by automated security review (MEDIUM, "bypassable security control"). This is the SOFT first layer; the HARD boundary is already in the memory design's security model — the bot runs as a separate unprivileged user with a read-only DB handle / capability, per-unit nftables rules (D20, the two-user + slice design). Implement that hard boundary in the security/infra milestone; until then in_run() is defence-in-depth only, not a trust boundary.
- [ ] **Near-term hardening (M1):** extend the in-run refusal beyond identity to also refuse changing a bot's **secret keys, tools, runtime and cwd** from inside a run (a bot granting itself a tool / changing its runtime mid-run is privilege escalation). Cheap to add alongside the existing in_run() check.

---

# M1 (session 2026-11-20, Opus lanes on medium, Fable coordinates)

## Merged so far
- Task 11 prep (fixtures) `32e1d11` · Task 6 `977c216` · Task 8 `5252f4f`.
- Repo fix `cb88508`: T5's commit `df3f894` had tracked a `node_modules` symlink pointing at itself (the cause of last session's node_modules loop). Untracked; `.gitignore` now ignores the symlink form too.

## For Task 7 (post-run commit)
- [ ] **Kronloop-owned frontmatter fields are never taken from a run's edit.** `author`, `rank`, `source_trust`, `suspect`, `sources`, `override`, `conflict`, `superseded_by`, `recorded_at`, `updated_at` and `pinned` (owner only) are put back / set by the commit. Task 9's index reads them from frontmatter, so without this a bot can write `rank: owner` or `pinned: true` into its own file. Test: `bot_cannot_raise_own_rank_trust_or_pin`. (Security review of T9.)
- [ ] `importance: high` — bot may set it on at most 5 files (spec §4.3); enforce in the commit.
- [ ] Increment `memory_check_stats.hits` where hits are recorded on revisions (T8 only increments `cleared_harmless`).
- [ ] Proposal payload for `LargeRemoval` / `RunOverLimits` / `HeldEdit` is T8's `FilePayload { files: [{ path, after | null }] }` with a `base_hashes` entry per file; a section hold sends the full file text.

## For Task 11 (runner)
- [ ] When filling `RunCapabilities`, an empty allowlist must be `None` (T8's `qualifies_for_pin` treats `Some([])` as "enforced, nothing risky").
- [ ] `clean` tool list is fixed in `trust.rs` (`Read, Write, Edit, MultiEdit, Glob, Grep, LS, NotebookRead, NotebookEdit, TodoWrite, Task`, plus `mcp__kronloop__*`). Check that list against what the pinned Claude run really gets.
- [ ] `verify_pins` (T12): `identity_row_tampered` → refuse the run with one log line.

## For Task 15 (surfaces)
- [ ] `approve_proposal` uses `try_acquire` on the bot lock and errors at once when a run holds it; the plan's `write_command_waits_for_bot_lock` expects a wait. Decide at the surface: a short bounded wait in the CLI, or change the test to "refuses with the reason while a run holds the lock".
- [ ] In-run refusal: extend from identity to secret keys, tools, runtime and cwd (M0 security item, routed to M1).

## Unsure — for Jace
- [ ] **A `clean` run's file tools can be given an absolute path outside the bot folder.** Spec §12.1 states this as an honest limit (the wall is the separate user + unit sandbox). Option: pass path-scoped rules (`Read(<bot_dir>/**)` …) when the runner pins a clean run. Not built.
- [ ] `clean_needs_all_five_conditions`: the plan says dropping any condition gives `Exposed`; for condition 4 (the memory tool served vault / shared / handoff material) T8 follows the spec and returns `External`.
- [ ] Shape-rule false positives accepted for now: `git@github.com:…` reports `git` as a first-seen host; `… | grep python` fires `pipe-shell`; bare-host detection uses a TLD list. Emoji + variation selector (⚠️) firing `hidden` is being fixed in the T12 lane.
- [ ] Owner profile: a hand-made `owner/profile.md` that was never saved through `memory owner edit` is moved to `profile.unapproved.md` by the pin check and not loaded.
- [ ] Still open from M0: clean-env `DBUS_SESSION_BUS_ADDRESS=disabled:` (recommended, 1 line).

## Decisions by Jace, 2026-11-20
- [x] **Keyring block: yes.** Clean mode sets `DBUS_SESSION_BUS_ADDRESS=disabled:`. Dispatched as its own small lane (`km/dbus-block`).
- [ ] **Path-scoped file tools for clean runs: yes, in Task 11.** When the runner pins a clean Claude run, the file tools on the allowlist are passed as rules scoped to the bot's own folder (`Read(<bot_dir>/**)`, `Edit(<bot_dir>/**)` …) so an absolute path outside it is refused by the CLI. Task 11 must check the exact permission-rule syntax for absolute paths against the Claude Code docs / `claude --help` (no model call), keep `trust.rs`'s clean check in step with the rules it emits, and add it to Jace's one real-CLI check in the M1 gate.

## More merged
- Task 12 `1960e44` (notes, drop file, owner profile, pins, identity proposals).

## Unsure — for Jace (added after Task 12)
- [ ] **Owner profile revisions live in their own table** (`owner_profile_revisions`, added to 0011), not in `kronbot_memory_revisions` as spec Appendix B implies: that table needs a bot id and the profile is shared. `save_owner_profile` returns `OwnerProfileRevision` and takes an `actor`.
- [ ] **Note-made identity / owner-profile proposals append** to the existing text on approval (a note is ≤ 500 chars; replacing would wipe the identity or profile). Over 1,500 for the profile → approval refused, proposal stays open. `replace` mode exists for surfaces that send a full edited text.
- [ ] An identity proposal can only propose `instructions` (not name, role or working style).
- [ ] `verify_pins` returns an internal error if a stored owner-profile pin has no matching revision; Task 11 must log that and let the run continue as `exposed`, not block every run.

## For Task 11 (added)
- [ ] `verify_pins` errors other than `identity_row_tampered` never block a run (bookkeeping rule).
- [ ] `intake_drop_file` renames the drop file to `notes.taken.md`; the rules text names `run/<id>/notes.md` as the notes file.

## More merged (2026-11-20)
- Keyring block `6671bb4` · Task 9 `98f5427` · Task 10 `427b5f0` · Task 7 (see log). Integration branch: 506 Rust tests, 0 failing, clippy clean.

## For Task 11 (runner) — added after Tasks 7 and 10
- [ ] `commit_run_changes` closes the manifest itself. `mark_committed` from outside returns `Validation` while the manifest lists unresolved paths: log it and carry on.
- [ ] `build_context` has no run id, so its rules text names the notes file with a literal `<run id>`: set `ctx.rules = memory_rules(memory_dir, real notes file)` before `render()`.
- [ ] `CommitReport.strike` values: `restore_failed`, `secret_and_first_seen_host`, `instruction_hits` (constants in `commit.rs`). The commit raises `SecretSuspect(path)` only; the runner emits the audit event with line numbers.
- [ ] `MemoryContext.nonce`: the unreviewed wrapper markers carry a per-build 8-hex code. `memory show --context` and a real run print the same text except for that code.
- [ ] Settings live behind `Repo::memory_settings / job_pins` (`memory/settings.rs`); `Kronbot` and `Job` structs do not carry the 0011 columns.
- [ ] Digest file names the loader accepts: `digests/day/YYYY-MM-DD.md`, `digests/week/YYYY-Www.md` (ISO week). A digest without `source_trust` is loaded as unreviewed.

## For Task 14 (quarantine / restore)
- [ ] A repeat `restore_failed` strike is the owner-visible escalation for a manifest stuck open on an unresolved path (it also blocks `commit_hand_edits`, which refuses while a manifest is open). Health should show an open manifest older than a day.
- [ ] Layout 2 revisions point at shared `objects/<sha>` before-copies: revert / restore / any pruning must never delete an object file.

## For Task 15 (surfaces) — added
- [ ] Owner edits go through the commit with author/rank/trust `owner` (open a manifest, write, commit), so they get a before-copy object.

## Unsure — for Jace (added after Tasks 7 and 10)
- [ ] **Hand edits pass the instruction check and the gate** (as an `exposed` run). A skill or playbook edited by hand with an instruction-shaped line is held as a proposal; editing an owner-ranked entry by hand is flagged `override`. The spec only says a hand edit is labelled.
- [ ] **Legacy block after an upgrade is `exposed`, not wrapped**; under `memory_trust_policy = strict` it is wrapped as unreviewed. The automated review wanted it always wrapped.
- [ ] **A file without `source_trust` loads as unreviewed** (fail closed).
- [ ] A `.md` with no frontmatter is repaired (gets a block, body kept) instead of restored; only unparsable frontmatter is restored + saved as a note.
- [ ] Per-file limits count the body only, not the frontmatter.
- [ ] `supersedes` is honoured only decision → decision; each counts toward the removal limit.
- [ ] A retry of an unresolved put-back is recorded as `orphaned` even when the run did not crash. No retry cap yet (review item, routed to Task 14's strike handling).
- [ ] Flaky under load: `bot_lock_tests::{manual_writer_waits_then_runs, escaped_stdout_holder_does_not_hang_runner}` and `concurrent_second_run_exits_5` (M0 runner tests with 3 s waits) fail when two workspace suites run at once; pass alone (39/39).

## After Task 13 (merged)
- [ ] **Task 11:** a layout 2 bot must never go through the layout 1 memory paths (`Dirs::ensure_kronbot`, `snapshot`, `commit_memory_changes`): they recreate empty `MEMORY.md` / `HISTORY.md`. `close_days` takes no lock (the runner holds the bot lock), returns paths relative to `memory/`, refuses layout 1.
- [ ] **Task 15:** `memory revisions revert` must refuse a `migration` revision (the way back is `memory downgrade`); reverting it with the layout 1 revert would write a stray `MEMORY.md`.
- [ ] Unsure for Jace: days in digests are UTC days; `close_days` looks back 31 days only; a late event rewrites the whole day digest (matters once sleep writes prose, M2); migration notes are kind `fact`; downgrade records a second `migration` revision.

## M1 complete (2026-11-20)
- All of Tasks 6–16 merged; tip `bee467c` + the handoff commit. Gate commands green on the merged tip: 596 Rust tests, clippy clean, typecheck clean, vitest 87. Golden tests pass by name.
- Start the next session from `docs/superpowers/KM-HANDOFF.md`. One-line issue list: `docs/superpowers/KM-M1-ISSUES-FOR-REVIEW.md`.
- Open: Jace's hand checks in the preview (incl. the real-CLI check of the path-scoped tool rules). M2 not started.
- After Tasks 11, 15, 16: the runner takes the bot lock exclusively for every layout 2 run; notes are taken in after every layout 2 run; first-seen hosts have no read command (UI parses `new-host` revisions); `memory_ops.rs` is shared between kronloopctl and src-tauri via `#[path]`.
