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
