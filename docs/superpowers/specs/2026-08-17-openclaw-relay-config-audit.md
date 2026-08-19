# Kronloop: `openclaw` config sprawl + post-rename `Relay` cruft — audit & migration plan

**Date:** 2026-08-17
**Scope:** investigation & planning only. Nothing was modified. All DB reads were done read-only
(`file:...?mode=ro` + `uri=True`); no writes to `~/.config`, `~/.local/share`, `~/dev/relay`, or systemd.

---

## 0. Executive summary

Three separate problems are tangled together:

1. **A real correctness bug (independent of any rename):** every Kronloop keyring entry is stored
   under a key with a literal `export ` prefix (`export THREADS_ACCESS_TOKEN`), because the env-file
   importer splits `export KEY=VALUE` on `=` and keeps `export KEY` as the key. Jobs look secrets up
   by the clean name, so **100% of runtime secret lookups miss** and silently fall back to a frozen
   plaintext copy in `jobs.env`. Confirmed in `audit_log`: 142/142 and 91/91 clean-name `get` rows
   return `{"result":"not_found"}`.
2. **Config sprawl:** the live env file lives under `~/.config/openclaw/`, an unrelated older
   project's namespace, plus two dead near-duplicate copies elsewhere.
3. **Rename leftovers:** the Kronloop binary still *generates* `Relay`-branded systemd timer files,
   and several `relay`-named data dirs / stamp files are orphaned on disk.

**Correction to the working assumptions from the debugging session:** only **one** job is currently
enabled and installed (`threads-token-refresh`). `metrics-daily`, `comments-digest`, and
`threads-classify` are all `enabled=0` with **no installed systemd units**. The stale-token
exposure is therefore **latent, not currently firing** — but it will bite the moment any of those
jobs is re-enabled, because their `jobs.env` blobs still carry the dead 2026-07-05 token.

**Also confirmed safe:** `openclaw-gateway.service` (the real OpenClaw project) does **not** read
`~/.config/openclaw/env`, and neither does the installed `openclaw` npm package
(`grep -rl "config/openclaw/env"` over `.../node_modules/openclaw/dist/` → no hits). The
`~/.config/openclaw/` directory is a **pure Kronloop-era artifact** that merely inherited the name.
Migrating it will not break OpenClaw.

---

## 1. Inventory

### 1.A — Kronloop state misplaced under `openclaw` naming

| # | Path | What it is | Live readers/writers | Verdict |
|---|---|---|---|---|
| A1 | `~/.config/openclaw/env` | **The actual source of truth.** 6 vars, all `export KEY=VALUE` form: `GITHUB_TOKEN`, `GITHUB_USERNAME`, `THREADS_ACCESS_TOKEN`, `THREADS_USER_ID`, `NTFY_TOPIC`, `BRAIN_TZ`. mtime 2026-08-17 (fresh). mode 0600. | **W+R:** `refresh-threads-token.py:43`. **R:** `~/.local/bin/notify-cron:14-15`. **R (default only):** `src/components/SecretsPanel.tsx:22`. | **MIGRATE** → `~/.config/kronloop/env` |
| A2 | `~/.config/openclaw/env.bak` | Backup written by the refresh script on each run. mtime 2026-08-03. mode 0600. | Written by `refresh-threads-token.py:127` (`ENV_FILE.with_suffix(suffix + ".bak")`). Never read by anything. | **MIGRATE** (follows A1 automatically; the derived-path logic keeps working) |
| A3 | `~/.config/openclaw/env.systemd` | Dead leftover. Same 6 keys, **without** the `export ` prefix. Header comment: "Sourced by cron wrappers — see CRON_SETUP.md". Frozen 2026-07-05 12:34. mode 0664 (**world-readable — contains a token**). | **None.** No `EnvironmentFile=` in any generated unit (see §3). Grep for `env.systemd` across `crates/`, `src-tauri/src/`, `src/` → 0 hits. The referenced cron wrappers are all commented `MIGRATED-TO-RELAY`. | **DEAD/DELETE** |
| A4 | `~/.config/openclaw/` (the directory) | Only holds A1–A3. | — | **DELETE once A1/A2 move** — but see §5 caveat re: `~/.openclaw/` (a *different*, live directory — do not confuse them) |
| A5 | Crontab lines 1–12 (all commented) | 12 `# MIGRATED-TO-RELAY` / `# LEGACY ... superseded by Relay` entries, each containing `. "$HOME/.config/openclaw/env"`. | Inert (comment-prefixed). No secret values inline. | **DEAD** — safe to strip, low priority. Keeping them as a paper trail is also defensible. |

### 1.B — Kronloop's own data dir: dead env file

| # | Path | Verdict |
|---|---|---|
| B1 | `~/.local/share/kronloop/kronloop.env` | Near-identical twin of A3 (same 6 keys, no `export ` prefix). Frozen 2026-07-05 12:55. mode 0600. Grep for `kronloop.env` / `relay.env` / `EnvironmentFile` across `crates/`, `src-tauri/src/`, `src/` → **0 hits**. Nothing reads it. **DEAD/DELETE.** |

### 1.C — Keyring entries (the `export ` prefix bug)

`known_secret_keys` table, read-only dump — **all 6 rows carry the prefix**:

```
(19, 'export GITHUB_TOKEN',         1783249047406)   # 2026-07-05T12:57:27
(20, 'export GITHUB_USERNAME',      1783249047452)
(21, 'export THREADS_ACCESS_TOKEN', 1783249047499)
(22, 'export THREADS_USER_ID',      1783249047528)
(23, 'export NTFY_TOPIC',           1783249047567)
(24, 'export BRAIN_TZ',             1783249047623)
```

Meanwhile every job's `jobs.secret_keys` allow-list holds the **clean** names
(`["GITHUB_TOKEN","THREADS_ACCESS_TOKEN",...]`). The mismatch is total.

`audit_log` proof (`action='get'`, grouped by `key_name`, `detail`):

```
clean names   → detail = {"result":"not_found"}
  NTFY_TOPIC           142x  last 2026-08-02T22:00:38
  GITHUB_USERNAME      142x  last 2026-08-02T22:00:38
  GITHUB_TOKEN         142x  last 2026-08-02T22:00:38
  BRAIN_TZ              91x  last 2026-08-02T11:15:38
  THREADS_USER_ID       91x  last 2026-08-02T11:15:38
  THREADS_ACCESS_TOKEN  91x  last 2026-08-02T11:15:38

export-prefixed names → detail = NULL (i.e. pre-detail-column GUI reveals, 2026-07-05 only)
  export THREADS_ACCESS_TOKEN 43x, export NTFY_TOPIC 41x, export THREADS_USER_ID 41x,
  export GITHUB_TOKEN 40x, export GITHUB_USERNAME 40x, export BRAIN_TZ 1x
```

Zero clean-name hits, ever. **All 6 entries need to be re-keyed (not just re-valued).**

> Note: `audit_log.success = 1` for the misses. `success` records "the keyring call completed",
> not "a value was found" — `Ok(None)` is still a success. The `detail` JSON is the only place
> the miss shows up. Anyone auditing this by `success` alone will draw the wrong conclusion.

**Verdict:** **MIGRATE (re-key)** all 6, and fix the root cause first — see §2.

### 1.D — `jobs.env` frozen plaintext snapshots (the silent-fallback shadow)

Read-only dump of `jobs` (29 rows). Jobs carrying an embedded plaintext env blob:

| Job | enabled | `secret_keys` | `jobs.env` keys |
|---|---|---|---|
| `metrics-daily` | **0** | 6 clean names | all 6 incl. `THREADS_ACCESS_TOKEN` |
| `comments-digest` | **0** | 6 clean names | all 6 incl. `THREADS_ACCESS_TOKEN` |
| `threads-classify` | **0** | 6 clean names | all 6 incl. `THREADS_ACCESS_TOKEN` |
| `brain-review-{weekly,monthly,quarterly}` | 0 | 3 | `GITHUB_TOKEN`, `GITHUB_USERNAME`, `NTFY_TOPIC` |
| `carousel-content`, `inbox-nightly`, `inbox-weekly` | 0 | 3 | same 3 |
| `weekly-os-{monday,friday}-reminder` | 0 | 3 | same 3 |
| `daily-threads`, `outreach-leads`, `weekly-seo`, all `threads-post-*`, `threads-token-refresh` | 0 (except token-refresh=1) | `[]` | none |

**Only `threads-token-refresh` is `enabled=1`.** Its `secret_keys` is `[]` and it has no `env` blob —
it reads/writes `~/.config/openclaw/env` directly via the script, which is why it is the one thing
that works. Next fire: **2026-09-01 10:40 CEST** (never yet run).

**Verdict:** **MIGRATE / scrub.** Once the keyring is re-keyed, the `jobs.env` copies of the 6 secret
names become redundant *and* actively dangerous (they shadow on miss). Strip those keys from the
`env` blob of the 11 affected rows, leaving only non-secret env if any. Do this via the GUI/`kronloopctl`,
not raw SQL, so it lands in `audit_log`.

### 1.E — `Relay`-branded leftovers **generated by the Kronloop binary** (source bugs)

| # | Source location | String emitted | Impact |
|---|---|---|---|
| E1 | `~/dev/relay/crates/kronloop-scheduler/src/systemd_driver.rs:465-467` | `# X-Relay-Id:` / `# X-Relay-Name:` / `# X-Relay-Cron:` headers in every generated `.timer` | **Functional, not cosmetic** — see E2 |
| E2 | `~/dev/relay/crates/kronloop-scheduler/src/systemd_driver.rs:193-197` | `list()` **parses** those same `# X-Relay-*` prefixes to recover job id/name/cron from disk | Writer and reader are a **coupled pair**. Renaming one without the other makes `list()` return nothing and `reconcile()` treat every unit as orphaned. |
| E3 | `~/dev/relay/crates/kronloop-scheduler/src/systemd_driver.rs:469` | `Description=Relay timer: {name}` | Cosmetic, user-visible in `systemctl --user list-timers` |
| E4 | `~/dev/relay/crates/kronloop-core/src/paths.rs:65` | `backup_path()` → `relay-{iso_stamp}.db` | New DB backups are still named `relay-*.db` |
| E5 | `~/dev/relay/crates/kronloop-scheduler/src/cron_driver.rs:38,41,100,106` | `# BEGIN relay: {uuid}` / `# END relay: {uuid}` crontab fence markers | Same coupled writer/reader hazard as E2. **Dormant on this machine** (SystemdDriver is active), but a live bug on any non-systemd Linux install. |
| E6 | `~/dev/relay/crates/kronloop-scheduler/src/launchd_driver.rs:21,62,125` | `app.relay.{uuid}.plist` label + `strip_prefix("app.relay.")` | macOS-only, dormant here. Same coupled pair. Renaming would orphan existing macOS installs. |
| E7 | `~/dev/relay/crates/kronloop-scheduler/src/task_scheduler_driver.rs:141` | comment referencing `\Relay\abc-123` task path | Check whether the actual task-path string is also `Relay`; the comment implies it is. Windows-only, dormant. |
| E8 | `~/dev/relay/crates/kronloop-core/src/lib.rs:27` | test fixture `~/.relay/prompts/x.md` | Cosmetic, test-only |
| E9 | `~/dev/relay/crates/kronloopctl/src/cli.rs:11` | help text "Defaults to the same dir Relay/Kronloop GUI uses" | Cosmetic, user-visible in `--help` |
| E10 | `~/dev/relay/src-tauri/src/lib.rs:13` | tracing filter default `"relay=info"` | **Likely a live bug** — the crates are named `kronloop_*`, so a `relay=info` directive matches no target and the default log level silently falls back. Worth verifying. |

**Frontend (React + Vite + Tauri, `~/dev/relay/src/`):**

| # | Location | String |
|---|---|---|
| E11 | `src/components/SecretsPanel.tsx:22` | hardcoded `useState("/home/jace/.config/openclaw/env")` — the import dialog default |
| E12 | `src/types/relay.ts` (filename) + importers `src/lib/ipc.ts:4`, `src/lib/queries.ts:3`, `src/routes/Editor.tsx:9` | module named `relay` |
| E13 | `src/components/Confetti.tsx:3` | `localStorage` key `"relay.firstSuccess"` |
| E14 | `src/routes/Editor.tsx:12` | `localStorage` key `"relay:draft:new"` |
| E15 | `src/routes/Settings.tsx:32` | user-visible: `"You can now uninstall Relay."` |
| E16 | `src/components/EmptyState.tsx:11` | user-visible: `"Relay fires your Claude Code prompts…"` |
| E17 | `src/routes/AuditLog.tsx:82` | user-visible: `"…Relay will log secret access here…"` |
| E18 | `src/routes/Editor.tsx:144` | user-visible: `"Relay has no TTY to respond to prompts…"` |

E13/E14 are persisted keys — renaming them resets the confetti flag and drops any in-progress
draft. Cheap, but note it. E15–E18 are the user-facing brand leak; fix these first, they're free.

`src-tauri/tauri.conf.json` is **already correct** (`productName: "Kronloop"`,
`identifier: "app.kronloop.desktop"`).

### 1.F — `Relay`-branded leftovers **on disk** (orphaned files)

| # | Path | Evidence it's dead | Verdict |
|---|---|---|---|
| F1 | `~/.local/share/relay/` (`relay.db` 86 KB + `backups/ logs/ prompts/ runs/`) | Data dir resolves via `ProjectDirs::from("app","Kronloop","Kronloop")` → `~/.local/share/kronloop` (`crates/kronloop-core/src/paths.rs:15-21`). Only override is `KRONLOOP_DATA_DIR`, which is set **nowhere** outside tests. Whole tree frozen 2026-05-30 15:44 = the rename commit. | **DEAD/DELETE** (archive `relay.db` first — it's the pre-rename job history) |
| F2 | `~/.local/share/app.relay.desktop/` (webview profile: `localstorage/`, `WebKitCache/`, `hsts-storage.sqlite`, empty 0-byte `relay.db`) | Tauri identifier is now `app.kronloop.desktop`, and `~/.local/share/app.kronloop.desktop/` exists and is live (mtime 2026-08-03). This tree frozen 2026-05-30. | **DEAD/DELETE** |
| F3 | `~/.local/share/systemd/timers/stamp-relay-*.timer` — 16 files, all 0 bytes, mtimes 2026-04-30 → 2026-05-30 | Pure `Persistent=true` bookkeeping stamps from the pre-rename unit names. No unit with those names exists any more. | **DEAD/DELETE** |
| F4 | `~/.local/share/systemd/timers/stamp-kronloop-*.timer` — 24 files, 0 bytes | Same purpose, current naming. **23 of 24 correspond to units that no longer exist** (only `threads-token-refresh` is installed). | **KEEP** the `threads-token-refresh` stamp (deleting it would re-arm the `Persistent=true` catch-up). The other 23 are dead but harmless; low-priority cleanup. |
| F5 | `~/.config/systemd/user/kronloop-threads-token-refresh-*.timer` | The **live** timer. Contains `# X-Relay-Id:`, `# X-Relay-Name:`, `# X-Relay-Cron:`, `Description=Relay timer: threads-token-refresh`. | **FIX AT SOURCE** (E1–E3), then let `reconcile` rewrite it. Do not hand-edit. |
| F6 | `~/.config/systemd/user/kronloop-threads-token-refresh-*.service` and `kronloop-failure@.service` | Both already say `Description=Kronloop job:` / `Kronloop failure recorder`. `ExecStart=/usr/bin/kronloop-run`. Correct. | **KEEP AS-IS** |
| F7 | `/usr/bin/kronloop`, `/usr/bin/kronloop-run` | Correctly named installed binaries. | **KEEP AS-IS** |
| F8 | `~/.config/systemd/user/openclaw-gateway.service` + `.service.bak` | **Not Kronloop.** Real OpenClaw gateway (node, port 18789). Does not touch `~/.config/openclaw/env`. | **KEEP AS-IS — out of scope** |
| F9 | `~/dev/relay/` (dev source path) | Deliberate, documented exception. | **KEEP AS-IS — do not rename** |
| F10 | `~/dev/relay/docs/**` — 19 markdown files with `Relay` references | Historical design docs / specs / plans. Renaming would falsify the record. | **KEEP AS-IS** (they're history). Exception: `docs/superpowers/specs/2026-04-26-cron-migration-runbook.md:68` and `2026-04-25-cron-migration-design.md:128` recommend `~/.config/relay/env.reference` — that recommendation is now superseded; add a one-line note rather than rewriting. |

---

## 2. Root cause of the `export ` prefix — exact source location

**`~/dev/relay/src-tauri/src/commands/secrets.rs`, `import_env_file`, lines 96–118:**

```rust
for line in contents.lines() {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') { continue; }
    let Some((k, v)) = trimmed.split_once('=') else { continue; };   // <-- line 101
    let key = k.trim();                                              // <-- line 104  BUG
    let value = v.trim().trim_matches(|c| c == '"' || c == '\'');
    if key.is_empty() { continue; }
    state.secrets.set_with_context(key, value, &ctx)?;               // <-- line 112
    state.repo.record_known_secret_name(key).await?;                 // <-- line 116
```

Given the input line `export THREADS_ACCESS_TOKEN=EAA…`:
- `split_once('=')` yields `k = "export THREADS_ACCESS_TOKEN"`.
- `k.trim()` strips **whitespace at the ends only** — it does not touch the interior `export ` word.
- So `set_with_context("export THREADS_ACCESS_TOKEN", …)` writes the keyring entry, and
  `record_known_secret_name` writes the same bad name to `known_secret_keys`.

**Both the keyring write path and the `known_secret_keys` write path are poisoned by this one line.**
The keyring read path (`inject_secrets`, `crates/kronloop-run/src/main.rs:416-438`) is *correct* —
it looks up exactly the name in `job.secret_keys`, which is clean. There is nothing to fix on the
read side; the write side created names the read side can never match.

**The test helper has the identical bug and no test covers it:**
`src-tauri/src/commands/secrets.rs:126-143`, `parse_env_lines`, line 134-135 — same
`split_once('=')` + `k.trim()`. Existing tests (`skips_blank_and_comment_lines`,
`strips_surrounding_quotes`, lines 145-164) only feed bare `KEY=VALUE`, so the bug was invisible.

**The fix** (in both the real path and the test helper): strip an optional leading `export`
token before trimming, e.g.

```rust
let key = k.trim();
let key = key.strip_prefix("export ").map(str::trim).unwrap_or(key);
```

…and add a regression test asserting `parse_env_lines("export FOO=bar")` yields `("FOO","bar")`.

**Secondary hardening — the silent fallback that hid this for six weeks:**
`~/dev/relay/crates/kronloop-run/src/main.rs:199-226`. `env` starts from `std::env::vars()`, then
`job.env` is layered on top (lines 200-204), then `inject_secrets` runs (line 225). Inside
`inject_secrets` (lines 426-431), the `Ok(None)` arm only emits `tracing::warn!` and **leaves the
stale `job.env` value in place**. A keyring miss is therefore indistinguishable from a hit at
runtime — the job gets the frozen 2026-07-05 token and succeeds-then-fails at the API layer.
Recommended: when a key is in `secret_keys` **and** already present in `env` from the `job.env`
blob **and** the keyring lookup misses, that should be a hard error (or at minimum `env.remove(key)`
so the failure is loud), not a warn.

---

## 3. Confirmed: nothing consumes the dead env files

Greps run over `~/dev/relay/crates/`, `~/dev/relay/src-tauri/src/`, `~/dev/relay/src/`:

| Pattern | Hits |
|---|---|
| `kronloop.env` | 0 |
| `relay.env` | 0 |
| `env.systemd` | 0 |
| `EnvironmentFile` | 0 |

And the generated service template uses only `Environment=` directives — confirmed against the live
unit on disk:

```ini
Environment=PATH=%h/.local/bin:%h/.cargo/bin:/usr/local/bin:/usr/bin:/snap/bin
Environment=HOME=%h
Environment=KRONLOOP_RUN_TRIGGER=scheduled
ExecStart=/usr/bin/kronloop-run threads-token-refresh
```

No `EnvironmentFile=` anywhere. The `EnvironmentFile=%h/.config/openclaw/env` line in
`docs/superpowers/specs/2026-05-02-bulk-migration-cheatsheet.md:196` is a **doc-only proposal that
was never implemented**. A3 and B1 are unambiguously dead.

---

## 4. Proposed target layout

Kronloop already owns `~/.local/share/kronloop/` for *machine-managed* state (db, logs, runs,
prompts, hooks, backups). The env file is *user-editable config*, so XDG-idiomatically it belongs
under `~/.config/`, not the data dir:

```
~/.config/kronloop/
    env            # single source of truth, mode 0600  (was ~/.config/openclaw/env)
    env.bak        # auto-written by refresh-threads-token.py, mode 0600

~/.local/share/kronloop/      # unchanged — machine-managed state only
    kronloop.db
    backups/  hooks/  logs/  prompts/  runs/
    (kronloop.env  -> DELETED)

~/.config/openclaw/           -> DELETED entirely
~/.local/share/relay/         -> DELETED (archive relay.db first)
~/.local/share/app.relay.desktop/ -> DELETED
```

**Why `~/.config/kronloop/env` and not `~/.local/share/kronloop/env`:** it is hand-edited by the
user and by the refresh script, it is the thing you'd back up and restore, and putting it in the
data dir would put a 0600 secret next to a directory the app freely rewrites. It also keeps the
existing data-dir layout (which is entirely app-managed) semantically clean.

**Keep the `export ` prefix inside the file.** `notify-cron` sources it with `.` (dot), so the
lines must remain shell-sourceable. Once the importer strips `export ` (§2), the file format and
the keyring key names are no longer coupled, which is the whole point.

**One trap to watch:** `refresh-threads-token.py:127` derives the backup path as
`ENV_FILE.with_suffix(ENV_FILE.suffix + ".bak")`. For a basename of `env` the suffix is `""`, so
this yields `env.bak` — correct. It stays correct for `~/.config/kronloop/env`. It would silently
**clobber the primary file** if the new basename ever contained a dot (e.g. `env.conf` →
`with_suffix(".conf.bak")` is fine, but `kronloop.env` → suffix `.env` → `kronloop.env.bak`, also
fine; the real hazard is a name like `env.1`). Keeping the basename `env` avoids the whole class.

---

## 5. Migration plan — ordered

Rationale for the order: fix correctness bugs in source **before** moving files, so that the move is
verified by a system that actually works; and re-key the keyring **before** stripping the `jobs.env`
fallbacks, so there's never a window with no working secret source.

### Phase 1 — Fix the real bugs in source (no file moves yet)

1. **Strip `export ` in the env-file importer.**
   `src-tauri/src/commands/secrets.rs:104` (real path) **and** `:134-135` (test helper).
   Add a regression test: `parse_env_lines("export FOO=bar")` → `[("FOO","bar")]`.
   This is the root cause — fixing only the 6 existing entries by hand would let the next import
   recreate the bug.
2. **Make a keyring miss loud instead of silent.**
   `crates/kronloop-run/src/main.rs:426-431` — on `Ok(None)` for a key that is in `secret_keys`,
   either fail the run or `env.remove(key_name)` so the stale `job.env` value cannot shadow.
   Add a test alongside `inject_secrets_skips_missing_keys_without_failing` (`:800`) covering the
   shadowing case specifically.
3. **Fix the tracing filter target.** `src-tauri/src/lib.rs:13` — `"relay=info"` matches no crate
   after the rename; should be `"kronloop=info"` (verify against the actual crate/span targets).
4. Build, run `cargo clippy --all-targets` (per the established project rule — bare clippy misses
   test-target lints), run the test suite.

### Phase 2 — Re-key the keyring (the `export ` purge)

5. **Re-key, do not re-value.** For each of the 6 entries, the old and new names are different
   keyring records — you must create the clean-named entry and delete the prefixed one:

   | delete | create |
   |---|---|
   | `export GITHUB_TOKEN` | `GITHUB_TOKEN` |
   | `export GITHUB_USERNAME` | `GITHUB_USERNAME` |
   | `export THREADS_ACCESS_TOKEN` | `THREADS_ACCESS_TOKEN` |
   | `export THREADS_USER_ID` | `THREADS_USER_ID` |
   | `export NTFY_TOPIC` | `NTFY_TOPIC` |
   | `export BRAIN_TZ` | `BRAIN_TZ` |

   **Easiest correct route:** re-run the Settings → import-env-file flow against the current
   `~/.config/openclaw/env` **using the Phase-1-fixed binary**. That writes all 6 clean names to
   both the keyring and `known_secret_keys` in one go, with proper `AuditContext::Import` rows.
   Then delete the 6 `export `-prefixed entries via the Settings UI (`delete_secret`, which also
   calls `forget_known_secret_name` — `src-tauri/src/commands/secrets.rs:57-73`), so both the
   keyring record and the `known_secret_keys` row go together.

   Do **not** hand-edit `known_secret_keys` in SQL: the table is only an index of what's in the
   keyring, and editing it directly desynchronises the two and bypasses `audit_log`.

6. **Verify.** Enable one low-stakes job with a non-empty `secret_keys`, run it once
   (`kronloopctl ... --once`), then confirm in `audit_log` that its `get` rows carry
   `detail = {"result":"found"}` (or whatever the hit value is) rather than `not_found`.
   **This is the gate** — do not proceed to step 7 until a clean-name lookup demonstrably hits.

### Phase 3 — Scrub the `jobs.env` shadow copies

7. With the keyring proven working, strip the 6 secret keys from the `env` blob of the 11 affected
   job rows (`metrics-daily`, `comments-digest`, `threads-classify`, the 3 `brain-review-*`,
   `carousel-content`, `inbox-nightly`, `inbox-weekly`, `weekly-os-monday-reminder`,
   `weekly-os-friday-reminder`). Use the GUI editor or `kronloopctl` so the change is audited.
   These blobs are the last plaintext copies of the dead 2026-07-05 token in the DB.

### Phase 4 — Move the env file out of `openclaw`

8. Copy (don't move yet) `~/.config/openclaw/env` → `~/.config/kronloop/env`, `chmod 600`.
9. Update the three readers/writers:
   - `~/Obsidian/obsidian-brain/.inbox/scripts/refresh-threads-token.py:43` — change the
     `OPENCLAW_ENV` default to `~/.config/kronloop/env`. Rename the env var to `KRONLOOP_ENV`
     (keep `OPENCLAW_ENV` as a deprecated fallback for one cycle if you want a soft landing).
     Also update the module docstring at `:2` and the comment at `:20`.
   - `~/.local/bin/notify-cron:14-15` — point the `NTFY_TOPIC` fallback source at the new path.
     *(This lives under `~/.local/bin`, a user-scope path — get an explicit green light before
     editing or deleting, per standing preference.)*
   - `~/dev/relay/src/components/SecretsPanel.tsx:22` — change the hardcoded default. Better:
     stop hardcoding `/home/jace/...` and derive from `$HOME` / a Tauri path API.
   - `~/Obsidian/obsidian-brain/.inbox/scripts/refresh-threads-token.cron-prompt.md` — check and
     update any path references in the prompt text.
10. Run `refresh-threads-token.py` once manually against the new path and confirm it writes
    `~/.config/kronloop/env` + `~/.config/kronloop/env.bak` and that `/me` verification passes.
    **Only then** delete `~/.config/openclaw/env` and `env.bak`.

### Phase 5 — Delete the dead env files

11. Delete `~/.config/openclaw/env.systemd` (A3) and `~/.local/share/kronloop/kronloop.env` (B1).
    Both contain a live-format token and A3 is **mode 0664 (world-readable)** — this is the one
    cleanup item with a standing security reason, not just tidiness.
12. Remove the now-empty `~/.config/openclaw/` directory.
    **Do not touch `~/.openclaw/`** — that's the live OpenClaw workspace (agents, sessions,
    `WEEKLY-OS.md`), a completely different directory that merely shares a name.

### Phase 6 — Fix the `Relay` string leak in unit generation

13. `crates/kronloop-scheduler/src/systemd_driver.rs` — rename `# X-Relay-*` → `# X-Kronloop-*`
    at **both** ends: the writer (`render_timer`, `:465-467`) and the parser (`list()`, `:193-197`).
    **They must change together.** For a clean transition, make `list()` accept either prefix for
    one release so pre-existing on-disk units stay discoverable, then drop the old form later.
    Update the stale comment at `:204` ("Files matching relay-*.timer…" — the glob is
    `kronloop-*.timer` now, per `:186`) and the tests at `:538-540`.
14. Same file, `:469` — `Description=Relay timer:` → `Description=Kronloop timer:`. Cosmetic.
15. `reconcile()` byte-compares rendered units against disk and rewrites on any difference, so the
    live `threads-token-refresh` timer will self-heal on the next reconcile. Expect **one** burst
    of `daemon-reload` + `enable --now` churn — that's normal and self-limiting.
16. `crates/kronloop-core/src/paths.rs:65` — backup filename `relay-{stamp}.db` →
    `kronloop-{stamp}.db`. Check `~/.local/share/kronloop/backups/` for existing `relay-*.db` files
    and decide whether to rename them or leave them as history.
17. `crates/kronloopctl/src/cli.rs:11` help text; `crates/kronloop-core/src/lib.rs:27` test fixture.
18. **Frontend user-visible strings** (free, do these early — they're the actual brand leak the user
    sees): `src/routes/Settings.tsx:32`, `src/components/EmptyState.tsx:11`,
    `src/routes/AuditLog.tsx:82`, `src/routes/Editor.tsx:144`.
19. **Frontend internal renames** (optional, cosmetic, mildly disruptive):
    `src/types/relay.ts` → `kronloop.ts` + its 3 importers; `localStorage` keys
    `relay.firstSuccess` (`Confetti.tsx:3`) and `relay:draft:new` (`Editor.tsx:12`) — renaming these
    resets the first-success flag and drops any saved draft.
20. **Dormant drivers — decide deliberately, don't bulk-rename.** `cron_driver.rs` (`# BEGIN relay:`
    fences), `launchd_driver.rs` (`app.relay.*` plist labels), `task_scheduler_driver.rs`
    (`\Relay\` task path). Each is a coupled writer/reader pair like E1/E2, and each is an
    **on-disk contract with already-installed units on other platforms**. Renaming without a
    dual-read compatibility window will orphan units on any machine that has them. None are active
    on this machine.

### Phase 7 — Purge the old `relay`-named data dirs

21. Archive `~/.local/share/relay/relay.db` somewhere retrievable (it's the pre-rename job history),
    then delete `~/.local/share/relay/` and `~/.local/share/app.relay.desktop/`.
22. Delete the 16 `~/.local/share/systemd/timers/stamp-relay-*.timer` files.
23. Optionally delete the 23 orphaned `stamp-kronloop-*.timer` files — but **keep**
    `stamp-kronloop-threads-token-refresh-019fc4ab-….timer`. Removing it would make systemd think
    the `Persistent=true` timer has never run and fire a catch-up immediately.
24. Optionally strip the 12 commented `MIGRATED-TO-RELAY` / `LEGACY` crontab lines.

---

## 6. Needs a live check — do NOT assume dead on static grep alone

I could not fully rule these out by grepping Rust + TSX. Each needs an actual runtime observation.

1. **The GUI's secret-import default path (`SecretsPanel.tsx:22`).** It's a `useState` initial value,
   so it's only a default — but I did not trace whether any other Tauri command, migration routine,
   or first-run path reads `~/.config/openclaw/env` without going through this component. Before
   deleting the directory, **launch the Kronloop GUI and click through Settings → Secrets → Import**
   with the old path already gone, and confirm it errors cleanly rather than crashing.

2. **The `openclaw` npm package.** My grep over `.../node_modules/openclaw/dist/` for
   `config/openclaw/env` found nothing, but `dist/` is bundled/minified and the path could be
   assembled at runtime (`join(homedir(), '.config', 'openclaw', 'env')`). Before deleting
   `~/.config/openclaw/`, **rename it aside for a few days** rather than removing it, and confirm
   `openclaw-gateway.service` stays healthy.

3. **`~/.local/bin/notify-cron`'s other callers.** It's referenced from 12 commented crontab lines
   (inert) — but I did not enumerate every caller across `~/Obsidian/obsidian-brain/.inbox/scripts/`
   and the Kronloop prompt files under `~/.local/share/kronloop/prompts/`. **Grep the prompts
   directory for `notify-cron`** before changing its env-source path; a job prompt that shells out
   to it would break silently.

4. **`stamp-kronloop-*.timer` semantics.** My claim that deleting a stamp re-arms a `Persistent=true`
   catch-up is how systemd is documented to behave, but I did not test it here. Verify on a throwaway
   timer before touching the `threads-token-refresh` stamp.

5. **`src-tauri/src/lib.rs:13` (`"relay=info"`).** I flagged this as a probable dead filter directive
   but did not confirm what span targets are actually emitted. **Run the app with `RUST_LOG` unset
   and check whether `info`-level logs appear.** If they do, the filter is fine and this is cosmetic.

6. **Whether anything writes to `~/.local/share/relay/`.** Directory mtimes are all 2026-05-30, which
   is strong evidence, but mtime doesn't catch a read-only opener. **Before deleting, run
   `fuser`/`lsof` against `~/.local/share/relay/relay.db`** with the GUI open, or simply move the
   tree aside for a week.

7. **`~/dev/relay/dist/` and `scripts/stage-sidecar.mjs`.** I did not inspect the built frontend
   bundle or the sidecar staging script for baked-in `relay`/`openclaw` paths. `stage-sidecar.mjs`
   in particular decides what binary name gets shipped — worth a read before the next release build.

---

## 7. Quick-reference: everything, classified

| Verdict | Items |
|---|---|
| **KEEP AS-IS** | `~/dev/relay` dev path (F9) · `openclaw-gateway.service` (F8) · `~/.openclaw/` workspace · `/usr/bin/kronloop{,-run}` (F7) · the two `.service` unit files (F6) · historical docs (F10) · `stamp-kronloop-threads-token-refresh-*.timer` |
| **DEAD/DELETE** | `~/.config/openclaw/env.systemd` (A3, **0664 + token**) · `~/.local/share/kronloop/kronloop.env` (B1) · `~/.local/share/relay/` (F1) · `~/.local/share/app.relay.desktop/` (F2) · 16× `stamp-relay-*.timer` (F3) · 23× orphan `stamp-kronloop-*` (F4) · 12 commented crontab lines (A5) |
| **MIGRATE** | `~/.config/openclaw/env` → `~/.config/kronloop/env` (A1) + `env.bak` (A2) · all 6 keyring entries re-keyed to drop `export ` (1.C) · `jobs.env` secret keys stripped from 11 rows (1.D) |
| **FIX AT SOURCE** | `secrets.rs:104,134` (`export ` bug) · `kronloop-run/main.rs:426-431` (silent shadow) · `systemd_driver.rs:193-197,465-467,469` (X-Relay, coupled pair) · `paths.rs:65` (`relay-*.db`) · `lib.rs:13` (`relay=info`) · `SecretsPanel.tsx:22` (hardcoded path) · 4 user-visible frontend strings · dormant `cron_/launchd_/task_scheduler_` drivers (deliberate decision required) |

---

## 8. Addendum (2026-08-19) — a fourth copy, found live in production

This audit's inventory (§1) covered every file, keyring entry, and DB row — but missed a **fourth**
copy of the secrets, discovered only because Phase 1's fix (§2) made the other three behave
correctly enough to expose it: `~/.bashrc` hardcoded `GITHUB_TOKEN`, `GITHUB_USERNAME`,
`THREADS_ACCESS_TOKEN`, and `THREADS_USER_ID` directly, **before** the `case $- in *i*) ;; *)
return;; esac` non-interactive guard — so it ran unconditionally for every shell, including
non-interactive ones.

**Why this mattered more than A3/B1/1.C combined:** Claude Code's Bash tool spawns a shell that
sources the user's profile on each invocation. A scheduled job's `claude -p` process, when its
Bash tool ran `python3 fetch-metrics.py`, got a **fresh** subshell that sourced `.bashrc` — which
unconditionally re-injected this frozen token, overwriting whatever `kronloop-run` had correctly
(or incorrectly) set in the process env. No refresh of `~/.config/openclaw/env` could ever reach
the actual API call, because `.bashrc` clobbered it after the fact, every single run. This is
almost certainly the true root cause of the multi-week Threads outages logged in
`project_relay_systemd_driver` / `ACTIONS_LOG` back in June–July, not just the July 5 keyring bug —
though that's inferred, not directly proven for the older incidents.

**Fix applied directly** (not source-controlled — plain dotfile, no git repo tracks it):
`~/.bashrc`'s four hardcoded `export`s replaced with a conditional `source ~/.config/openclaw/env`
(wrapped in `set -a` / `set +a`), so it can never drift independently of the real file again. TODO:
update this path when Phase 4 (§5) moves the env file to `~/.config/kronloop/env`.

**Verification method — three tiers, because the first two were misleading:**
1. `bash -c 'source ~/.bashrc; …'` in a fresh subshell → correct token. ✅ but not a real test of
   the failure path.
2. Manually re-running `kronloop-run --job-id …` from *this* long-running interactive session →
   **still failed**, still used the old hardcoded token. Red herring: this session's own Bash tool
   calls inherit a process environment established before the `.bashrc` edit and don't re-source it
   per call — testing this way just proves the interactive session is stale, not that the fix is
   wrong.
3. `systemd-run --user --pty --wait --collect /usr/bin/kronloop-run --job-id …` — a transient unit
   under systemd `--user`, genuinely fresh process tree, matching exactly how real scheduled jobs
   fire. **Clean success** — snapshot, leaderboard, phase-status, and greatest-hits all regenerated
   with live data, no errors. This is the test that actually validates the fix; the other two don't.

**A second, smaller gap found via this testing, not yet fixed:** Phase 1's `inject_secrets` change
(`kronloop-run/src/main.rs`, `main` branch commit `7dfa83e`) only clears a stale `env` value on
`Ok(None)` (clean keyring miss). On `Err(e)` — e.g. the keyring backend itself fails, such as no
DBus session available — the stale `job.env` value is **still left in place**, reproducing the
original shadowing bug for that one failure mode. Confirmed via `env -i … kronloop-run --job-id …`
(strips `DBUS_SESSION_BUS_ADDRESS`, forcing a real `Err` from the keyring backend): the run used the
frozen 2026-07-05 token from `jobs.env`, not a cleared value. Doesn't affect real systemd-launched
jobs today (they have a working DBus session, so this hits the `Ok(None)` path, which is fixed) —
but worth closing as part of Phase 2/3 for robustness: `env.remove(key_name)` should probably fire
in both the `Ok(None)` and `Err(e)` arms of `inject_secrets`.

## Related

- `project_kronloop_openclaw_config_migration.md` (Claude memory) — progress tracker, kept in sync
  with this addendum
