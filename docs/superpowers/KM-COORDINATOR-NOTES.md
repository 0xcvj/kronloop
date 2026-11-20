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
