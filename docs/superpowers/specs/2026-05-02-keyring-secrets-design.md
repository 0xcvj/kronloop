---
title: Kronloop secrets via OS keyring with per-job allow-list
date: 2026-05-02
status: ready
---

# Kronloop secrets via OS keyring

## Problem

Today, jobs that need API tokens (`metrics-daily` for GitHub + Threads,
`brain-review-weekly` for GitHub) rely on the underlying scripts sourcing
`~/.config/openclaw/env` directly. Kronloop's GUI exposes no way to manage
those secrets, and nothing prevents the env file from being readable by
any process running as the user, accidentally synced to a cloud folder,
or committed to git. As Kronloop moves toward a public release, "compromised
API keys via easy-to-read on-disk storage" is the threat we want closed.

## Goal

Single source of truth for API keys, managed inside Kronloop, never
plaintext on disk. Existing jobs continue to work after a one-time
import.

## Non-goals

- Headless / pre-login operation. Linux Secret Service requires an
  active DBus session, so a timer firing before first login will fetch
  no secrets. Documented and accepted; not engineered around.
- Cross-machine secret sync (e.g. iCloud Keychain) — out of scope; users
  re-enter on each machine.
- Per-key audit log (who/what read which key when).
- Multi-user / shared secret pools.

## Threat model

Defends against:

- **Plaintext disk reads.** `cat ~/.config/openclaw/env` returning real
  keys to any process running as the user (malicious dev tool, careless
  shell history, accidental `tee` to a logged file).
- **Accidental leakage.** Sync folder mistakes, `git add .` in the wrong
  directory, screen-shared editor windows.
- **Forgotten keys at rest after Kronloop uninstall.** Today the env file
  outlives any tooling. With keyring storage, uninstalling Kronloop leaves
  the keys in the OS keyring (separate decision: whether `Prepare for
  uninstall` should also clear keyring entries — see Open Questions).

Does NOT defend against:

- A process running as the same user reading `/proc/<pid>/environ` of an
  active job. Same-uid env exposure is acceptable for a desktop
  scheduler.
- Memory inspection by a root attacker. No zeroize, no hardware-backed
  storage.

## Design

### Storage backend

- Crate: [`keyring`](https://crates.io/crates/keyring) (cross-platform).
- Linux: Secret Service API (works for GNOME Keyring, KWallet, anything
  else implementing the spec).
- macOS: Keychain.
- Windows: Credential Manager.
- Each secret is one keyring entry, namespaced as
  `service="relay-secrets"`, `account="<KEY_NAME>"`. One-per-key (not a
  serialized blob) so individual keys can be updated, deleted, or
  re-read without rewriting unrelated values.

### Schema (migration `0005_secrets.sql`)

```sql
ALTER TABLE jobs ADD COLUMN secret_keys TEXT NOT NULL DEFAULT '[]';
-- secret_keys is a JSON array of key names this job is allowed to receive.

CREATE TABLE known_secret_keys (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL UNIQUE,
  created_at INTEGER NOT NULL
);
-- Source of truth for the Editor's checkbox list. The keyring itself
-- has no enumeration API on every platform, so we mirror the names
-- (NOT the values) here. Inserted with ON CONFLICT DO NOTHING whenever
-- the user adds a key in Settings or imports from env file.

UPDATE settings SET value = '5' WHERE key = 'schema_version';
```

### Settings page — Secrets section

Layout (under existing Claude binary / Scheduler / Uninstall sections):

```
Secrets
─────────────────────────────────────────
  GITHUB_TOKEN          ••••••••  [Reveal] [Edit] [Delete]
  GITHUB_USERNAME       ••••••••  [Reveal] [Edit] [Delete]
  NTFY_TOPIC            ••••••••  [Reveal] [Edit] [Delete]
  THREADS_ACCESS_TOKEN  ••••••••  [Reveal] [Edit] [Delete]
  THREADS_USER_ID       ••••••••  [Reveal] [Edit] [Delete]

  [+ Add secret]   [Import from env file]
```

Behaviors:

- **Reveal**: re-reads from keyring, displays plaintext for 10 s, then
  re-masks. Auto-mask on blur or page navigation.
- **Edit**: modal with current value pre-filled (read on open), updates
  keyring on save.
- **Delete**: confirmation modal, deletes from keyring + removes row
  from `known_secret_keys`. Warns if any job still has the name in its
  `secret_keys` array.
- **Add secret**: modal with two text inputs (name, value). On save:
  writes to keyring; inserts into `known_secret_keys`.
- **Import from env file**: opens a file picker (default
  `~/.config/openclaw/env`). Parses `KEY=VALUE` lines (skips comments
  and blanks). For each, writes to keyring + inserts into
  `known_secret_keys`. **Source file is left untouched** so the user
  can verify and delete manually. Idempotent — re-running overwrites
  existing entries with current file values.

### Editor — Secrets section per job

New section in `src/routes/Editor.tsx` after Post-run hook:

```
Secrets
─────────────────────────────────────────
  ☑ GITHUB_TOKEN
  ☑ GITHUB_USERNAME
  ☑ NTFY_TOPIC
  ☐ THREADS_ACCESS_TOKEN
  ☐ THREADS_USER_ID

Selected secrets are injected as environment variables when this job runs.
```

- One checkbox per row in `known_secret_keys`.
- Checked names persist in `Job.secret_keys`.
- Empty state (no known secrets yet): "No secrets configured. Add some
  in Settings to make them available here."

### Runtime injection

In `crates/kronloop-run/src/main.rs` (or `spawn.rs`):

```rust
let mut env: BTreeMap<String, String> = BTreeMap::new();
// ...existing env build...

// Fetch each requested secret from keyring; log per-key on failure but continue.
for key_name in &job.secret_keys {
    match keyring::Entry::new("relay-secrets", key_name).and_then(|e| e.get_password()) {
        Ok(value) => { env.insert(key_name.clone(), value); }
        Err(e) => {
            tracing::warn!("secret {key_name}: keyring fetch failed: {e:#}");
        }
    }
}
```

The post-run hook (`notify-cron`) is spawned by `kronloop-run` as a child
process and inherits this env automatically — no extra plumbing.

### Migration of existing setup

One-time, user-initiated:

1. Open Kronloop → Settings → Secrets → click **Import from env file**.
2. File picker defaults to `~/.config/openclaw/env`. Confirm.
3. Toast: "Imported N secrets from `<path>`."
4. Open each API-using job (`metrics-daily`, `brain-review-weekly`),
   tick the relevant checkboxes, save.
5. After verifying a successful run end-to-end, delete the source file
   manually and remove the `. "$HOME/.config/openclaw/env"` fallback
   from `~/.local/bin/notify-cron`.

No auto-deletion of the source file; no auto-toggling of checkboxes.
Both are explicit user actions.

## Failure modes

- **Keyring locked / unavailable** (e.g. timer fires before first login,
  no DBus session): per-key fetch returns Err, logged at WARN, **the
  job runs anyway** with whatever env it managed to assemble. The
  underlying API call inside the job will fail with its own clear error
  (e.g. "401 Unauthorized" from GitHub) and the existing ntfy failure
  ping carries that message.
- **Key referenced by job but not in keyring** (e.g. user deleted the
  secret but didn't untick the job): same path — logged WARN, run
  proceeds without it.
- **`known_secret_keys` and keyring drift** (someone deletes a keyring
  entry via `secret-tool` outside Kronloop): Settings shows the name with
  a "Missing in keyring" badge. Add or Delete restores consistency.
- **Schema migration fails** on existing v4 DB: Kronloop's migration runner
  applies migrations in a transaction; a failure leaves the DB at v4.
  User sees the error in app logs; secrets feature is unavailable until
  the migration is fixed and re-applied. No data loss.

## Out of scope

- Encrypted-file fallback (the option C from brainstorming). Reasoning:
  re-implements what the OS already provides; adds passphrase UX; new
  attack surface in Kronloop's own crypto code.
- Per-key TTL or rotation reminders.
- Hardware-backed keys (TPM, Secure Enclave) — `keyring` crate uses OS
  defaults; user can configure their OS keyring backend separately.
- Bulk export of secrets back to a file (would defeat the point).

## Open questions (defer to plan or implementation)

- Should `Prepare for uninstall` also clear keyring entries? Default
  guess: **no** — uninstalling Kronloop shouldn't lose the user's API
  keys; they may reinstall or use them elsewhere. Add a separate
  "Delete all Kronloop secrets from keyring" button in Settings if
  someone explicitly wants it.
- macOS / Windows packaging implications of the `keyring` crate (link
  flags, code signing entitlements). Probably free; verify during
  implementation.
- What's the right `service` string when multiple Kronloop versions or
  staging builds coexist on one machine (`relay-secrets` vs
  `relay-secrets-dev`)? For now: single string, treat staging as
  user's responsibility.
