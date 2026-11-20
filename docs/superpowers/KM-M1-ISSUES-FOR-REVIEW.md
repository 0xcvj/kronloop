# Kronbot memory M1 — issues and decisions, for Jace's review

Saved 2026-11-20, as written in the session. One line each, grouped by where it came up. Everything is on the local `feat/kronbot-memory` branch; nothing is pushed.

**Process and tooling**
- `node_modules` loop from last session: Task 5 had committed a symlink pointing at itself → untracked it and fixed `.gitignore`.
- Task 9 agent stalled two hours waiting on a background test run → nudged it; all later briefs say "cargo in the foreground only".
- Messaging a running agent moves its command to the background and can stall it → I check the worktree on every "waiting" notice.
- Three M0 runner tests with 3-second waits fail when two test suites run at once → pass alone (39/39); noted as flaky under load.
- Your interrupt stopped Tasks 11 and 15 and they could not be resumed → saved the uncommitted work as a WIP commit and started fresh agents from it.
- The M1 gate names a read-path test no task creates → an agent is writing it now.

**Schema and plan gaps**
- Entity table lacked `source_trust`, `aliases`, `applies_to`, `created_at` → added to migration 0011.
- `Kronbot` and `Job` structs don't carry the new 0011 columns → read through small settings methods, structs left frozen.
- Owner profile can't have a row in the bots' revisions table → gave it its own `owner_profile_revisions` table.
- Core had no way to uninstall a scheduler unit, so `--stop-jobs` did nothing real → added a required `uninstall` to the installer interface.
- Tasks 13/14 and 11/15 are sequential in the plan → ran each pair in parallel, since their files don't overlap.

**Security (most from the automated review of each commit)**
- Shape rules bypassable with invisible characters, wrapped interpreters and URL tricks → widened in three rounds, then stopped; the gate is the real control.
- Widening made emoji like ⚠️ count as hidden text → exempted emoji variation selectors.
- Approving a proposal could write or delete through a swapped symlink → every parent folder is checked; nothing is written on a violation.
- Clean-run folder check failed open on unresolvable paths → fails closed; the run is `exposed`.
- A bot could write `rank: owner` or `pinned: true` in its own file → the commit puts Kronloop-owned fields back.
- Ids and titles reach `index.md` unchecked → strict id format; a title with an instruction hit is put back.
- A rename could dodge archiving and removal limits → treated as a change of the old file.
- A held rename could delete the file when names sorted a certain way → old path removed only if the rename went live.
- `supersedes` could retire any file → decision-to-decision only, and it counts as a removal.
- Hand edits skipped all checks → they pass the same gate as an `exposed` run.
- A failed put-back was only a warning → flagged, manifest stays open for retry, counts as a strike.
- Loaded content could forge the loader's wrapper markers → markers carry a random per-build code.
- A file with no trust label loaded as neutral → loads as unreviewed.
- Runner: pin-check error treated as a pass → that run's memory is read-only.
- Runner: read-only runs sharing the lock could undo each other's put-backs → all layout 2 runs take the lock exclusively in M1 (departs from spec §6.5).
- In-run guard missed job commands → a bot can't add or change Kronbot jobs from inside a run; plain jobs unchanged.

**Product calls I made (on your unsure list)**
- Approving a bot's identity or owner-profile note would replace the whole text → it appends; refused if the profile would pass 1,500.
- Owner profile was cut by its own heading → never cut, per spec.
- Legacy `MEMORY.md` after upgrade was wrapped as outside material → labelled `exposed`, wrapped only under `strict` policy (the review wanted always wrapped).
- First integrity strike only showed a warning → health goes to Error and that run's changes are held, per spec §12.6.
- Read-only runs dropped their notes → notes are always taken in, per spec.

**Your decisions**
- Keyring block in clean-env mode → yes, merged.
- Path-scoped file tools for clean runs → yes, built in Task 11; the rule syntax still needs your one real-CLI run.
- Stop at finished M1; remote session and Kronloop job not used.

**Still open**
- `in_run()` reads a variable the bot controls → known soft control; the hard boundary (separate user) is a later milestone.
- A clean run's file tools could reach outside the bot folder → closed by the scoped rules if the CLI enforces them as expected.
- `memory_ops.rs` is shared between the CLI and Tauri crates through `#[path]` → works, but belongs in core.
