# Kronloop on a server: secrets file, `secret`, `setup`, `doctor`, `export` / `import`

Date: 2026-11-29 · Status: BUILT 2026-11-29 (merged locally, `be8d610`+). Decisions during the build: layout 2 Kronbots are refused at export (layout 1 moves fully); export exits 1 when anything is left out; a disabled import installs no unit. Approved by Jace 2026-11-29 ("build"), with two additions: Kronbot export, and onboarding chooses the secret store · Target: v0.8.2 (Linux built locally; Actions minutes are used up)

## Why

Jace is moving his scheduled jobs from his laptop to `grndlab`, a headless Debian 13 box that runs 24/7. He wants that move to be the same path any new user would follow, not a set of hand fixes. Trying it out showed four gaps:

1. **Secrets on a headless Linux box.** Secrets live in the OS keyring (`KeyringBackend`, service `relay-secrets`, keyring crate v3 `linux-native-sync-persistent`). On a box nobody logs into, Secret Service is locked after every reboot. Every job with `secret_keys` is then deferred (`run_locked_secret_detail` in `kronloop-run`). macOS (Keychain) and Windows (Credential Manager) are fine: their jobs run while the user is logged in. Only headless Linux needs another store.
2. **No way to manage secrets without the window.** `kronloopctl` has no secret commands. A server has no GUI.
3. **No setup check.** A new user has to know about Claude Code login, systemd linger, the keyring and missing paths before a job runs. `health.rs` already probes some of this for the status bar, but not from the terminal.
4. **No way to move jobs.** Jobs, their prompt files and their settings can't be carried to another machine.

## Out of scope

A first-run screen in the app (desktop onboarding is `kronloopctl setup` for now; a GUI screen needs designs first), Windows/WSL2 (paused), the GUI (no new screens; one status-bar label changes, see A4), syncing jobs between machines, rewriting paths on import, and fixing `job get` printing env values (known bug, separate).

## A. Secrets file backend

A1. **`FileBackend`** in `kronloop-core/src/secrets.rs`, implementing `SecretBackend`.
- One file: `<data dir>/secrets.json`, a JSON object `{ "NAME": "value" }`.
- Unix: the file is created with mode `0600` before any value is written (open with mode, not chmod after). Every write goes to a temp file in the same folder (also `0600`), then `rename`. If an existing file is readable by group or others, `get` and `set` refuse with `SecretError::Backend("secrets.json is readable by other users: run chmod 600 …")`.
- A missing file = no secrets (`get` returns `None`). Unreadable or broken JSON = `SecretError::Backend`, never `Unavailable`, so runs don't defer forever on a broken file.
- Concurrent writers (app, CLI and runner): take an exclusive lock on `secrets.json.lock` around read-modify-write (reuse `lock.rs` if it fits, otherwise `fs2`/`fd-lock`, whichever the workspace already has).
- Non-Unix: the backend compiles, but choosing it is refused (A2). No ACL work on Windows.

A2. **Choosing the store.** It's a setting, chosen during onboarding (`kronloopctl setup`, section C0) or later with `secret backend`, never an automatic switch. Automatic fallback was considered and rejected: a value written while the keyring was unlocked and read while it was locked would come from two stores, and secrets would seem to disappear.
- `settings` key `secrets_backend`: `keyring` (default when missing) or `file`.
- One function returns the store everything uses: `secrets::open_backend(repo: &Repo, dirs: &Dirs) -> CoreResult<Box<dyn SecretBackend>>` (or an enum, whichever fits the existing `AuditingBackend` wrapping). It replaces the direct `KeyringBackend::new()` calls in `kronloop-run/src/main.rs` (two places), `kronloop-core/src/health.rs` and `src-tauri/src/state.rs`. Tests keep `InMemoryBackend` / `with_service`.
- `file` on a non-Unix OS → error "the secrets file is only for Linux and macOS servers; use the system keyring".

A3. **Switching** (`kronloopctl secret backend file|keyring`, see B):
- It prints what will happen and needs `--yes` (or a y/N prompt on a TTY).
- `--move`: for every name in `known_secret_keys`, read it from the old store and write it to the new one. Names that can't be read are listed, and the switch still happens. Nothing is deleted from the old store; the command prints how to delete it there.
- It writes an audit row (CLI context) with the old and new store names, never values.

A4. **Health/status.** The keyring probe probes the store in use. With `file` it checks that the file is `0600` (or missing). The status-bar segment label becomes "Secrets" with the detail "system keyring" or "file (only you can read it)"; same levels as now. That label is the only UI change.

## B. `kronloopctl secret`

```
kronloopctl secret list [--json]            # names from known_secret_keys + "set" / "missing" / "store locked"; never values
kronloopctl secret set <NAME>               # value from stdin; on a TTY a hidden prompt; never from argv
kronloopctl secret delete <NAME> [-y]
kronloopctl secret backend [keyring|file] [--move] [--yes]   # no argument = print the store in use
```
- Use the same write path as the app's Settings → Secrets: the `AuditingBackend` (audit rows, CLI context, `--agent` tag) and `record_known_secret_name` / `forget_known_secret_name`. Read `src-tauri/src/commands/secrets.rs` first and reuse rather than copy; move shared code into core if needed.
- Name rules: same check as the app (read it there). An empty value is refused.
- Refuse inside a run, like other CLI writes (`env_mode::in_run()`).
- Exit codes follow `exit.rs` (usage error 2, etc.).

## C0. `kronloopctl setup` (onboarding)

This is the first command a new user runs, on a desktop or a server. It's interactive on a TTY. Without a TTY it needs flags (`--secrets keyring|file`, `--yes`).
1. It says what it will check.
2. **Secret store choice.** It explains the two stores in two lines each: the system keyring (desktop, unlocked when you log in) and the secrets file (servers nobody logs into; a `0600` file only your user can read, same protection as a Docker `.env`).
   - It recommends one: `file` when it finds no reachable or unlocked keyring on Linux, otherwise `keyring`.
   - It writes the choice through the same code as `secret backend` (A3).
   - If secrets already exist, it offers `--move`.
3. It runs `doctor` (C) and prints its result, then the next steps: `secret set` for missing names, and `import` if you're moving jobs.
4. Running it again is safe. It shows the current store and asks before changing it.

The file is owned by the user who runs the jobs, not by root. The jobs run as that user, so a root-only file would be unreadable to them.

## C. `kronloopctl doctor`

One command a new user runs after installing. It prints one line per check (`ok` / `warn` / `fail`), each warn/fail with the exact fix command, and exits 0 when there's no `fail` and 1 otherwise. `--json` gives the same data. Read-only: it never fixes anything.

Checks, reusing `health.rs` probes where they exist:
1. Claude Code found on the PATH the scheduler uses (the unit's `PATH=%h/.local/bin:%h/.cargo/bin:/usr/local/bin:/usr/bin:/snap/bin`, not only the shell's), with its version. Fix: the install command from the README.
2. Claude Code logged in (`claude auth status --json`, `loggedIn`). Fix: `claude` then log in.
3. Scheduler reachable (systemd user manager on Linux, launchd on macOS) through the same adapter `run_probes` gets.
4. **Linux only: linger.** `loginctl show-user "$USER" -p Linger` → `Linger=yes`. If not: `fail` (E3), "jobs stop when you log out", fix `sudo loginctl enable-linger $USER`. If `loginctl` is missing, skip with a note.
5. Secrets store reachable. With `keyring` on Linux and the store unavailable: `warn` with both fixes ("log in to a desktop session, or on a server: `kronloopctl secret backend file --move --yes`"). With `file`: the mode check from A1.
6. Data folder exists and is writable.
7. Per **enabled** job: the prompt file exists; `cwd` (if set) is a folder; `post_run_hook` (if set) exists and is executable; every `secret_keys` name is set in the store in use; a `kronbot_id` points to an existing Kronbot. One line per problem, naming the job.

## D. `kronloopctl export` / `import`

D0. **Kronbots travel with their jobs.** `export` also takes `--kronbot <SLUG>` (repeatable). Every Kronbot a job uses is added to the export on its own.
- A Kronbot entry holds its settings (every field `kronbot create`/`update` can set, by slug, never its id), its instructions and working style, and its current memory files.
- It leaves out revisions, snapshots, run history, quarantine and any held proposals. The import starts a fresh history with one manual revision ("imported from <source host> <date>").
- On import, the bot is created through the same code as `kronbot create`. Its memory is written through the manual-revision path (as `kronbot memory --set-file` does), so indexes and revisions stay consistent. A slug that already exists here is skipped and listed, and so are the jobs that need it.
- **Implementer:** read how layout 2 memory is stored (`kronloop-core/src/kronbot/`, `memory/`, migrations 0011–0012) before you start. If "its current memory files" is more than a set of text files plus DB rows that the existing create and set-file code already covers, stop and ask; don't invent a format.

D1. **Export**
```
kronloopctl export -o <FILE> [--job <NAME>]... [--enabled-only]
```
- No `--job` = all jobs that aren't deleted.
- The file is written `0600` and refuses to overwrite without `--force`.
- Format: JSON, `{"format": "kronloop-export", "version": 1, "kronloop": "<version>", "exported_at": <unix>, "source": {"os": ..., "home": "<$HOME>"}, "kronbots": [...], "jobs": [...]}`.
- Per job: every `Job` field except `id`, `prompt_path`, `created_at`, `updated_at`, `deleted_at`. Plus:
  - `prompt`: the prompt file's text inline. A missing prompt file fails the export for that job (listed) and the other jobs still export.
  - `kronbot`: the Kronbot's slug, or null (replaces `kronbot_id`); the Kronbot itself goes in the top-level `kronbots` list (D0).
  - `env`: only keys **not** in the job's `secret_keys` and not in `known_secret_keys`. Every dropped key is listed on stderr ("dropped 3 secret-named env values from metrics-daily; set them with `kronloopctl secret set`"). This also covers the known bug where secret values sit in `jobs.env`.
  - `references`: absolute paths the job needs (`cwd`, `post_run_hook`, `box_folders`, plus absolute or `~/` paths found in the prompt text by a simple pattern), so import can check them.
- Secret **values are never in the file.** A test asserts this.

D2. **Import**
```
kronloopctl import <FILE> [--dry-run] [--enable]
```
- It checks `format`/`version` and refuses anything unknown.
- Each job gets a new id, its prompt is written to a new prompt file, it's added through the same path `job add` uses (validation, audit row CLI context), and its scheduler unit is installed.
- **Jobs are imported disabled** unless `--enable`, so nothing runs on two machines at once. The summary says so and gives the enable command.
- A name that already exists (not deleted) → that job is skipped and listed; the rest import. No overwrite.
- Kronbots import first (D0). A job whose `kronbot` slug exists neither here nor in the file → that job is skipped and listed.
- After import it prints a checklist per job:
  - missing secrets (`kronloopctl secret set NAME`)
  - `references` that don't exist on this machine
  - a note when `source.home` differs from this `$HOME` (paths aren't rewritten)
- `--dry-run` prints the same checklist and changes nothing.
- Exit 0 when every job imported, 1 when any was skipped.

## E. Additions from the new-user research (2026-11-29)

A read-only research pass (Fable) found these. They're folded into the lanes below. Bigger items are listed under "Later".

E1. **`job add` / `job update --secrets <NAME,NAME|none>`** (lane X). Without it, a job created on a server can never receive a secret: `job_add.rs` sets `secret_keys: vec![]`, and there's no CLI flag. It uses the same validation as the app.

E2. **The post-run hook gets the job's secrets** (lane X). Today `kronloop-run/src/main.rs` (~line 804) gives the hook only `job.env`. Export (D1) removes secret-named env values, so a hook such as Jace's `notify-cron` (which reads `NTFY_TOPIC`) would lose them after a move. Change: the hook env = `job.env` plus the values injected for `secret_keys`. The hook is configured by the owner, so it's trusted like the job. Any test that asserts the hook env stays unchanged gets updated.

E3. **Doctor checks run with the scheduler's environment** (lane D).
- Checks 1 and 2 run `claude` with the unit's PATH and HOME only (plus the job's secrets for a per-job auth check when `CLAUDE_CODE_OAUTH_TOKEN` is among them), not with the shell's env. A token exported in `.bashrc` mustn't make doctor pass.
- Linger missing = `fail`, not `warn`.
- Boxed jobs: check that `bwrap` and `socat` are on the unit PATH; warn if not.

E4. **Claude login for unattended runs** (lane D, in `setup` and `doctor`). The stored login can end, and using Claude Code doesn't extend it. `setup` explains the option: run `claude setup-token`, then `kronloopctl secret set CLAUDE_CODE_OAUTH_TOKEN`, then add it to each job with `job update --secrets`.
- `doctor` lists the enabled jobs that don't have it as `info`, not as a failure.
- If `claude auth status --json` shows an expiry, doctor prints it.
- It warns when a job secret is named `ANTHROPIC_API_KEY`: that switches the run to API billing.

E5. **Timezone in the export** (lane X). `source.timezone` (IANA name when available, else the UTC offset). Import and doctor warn when it differs from this machine's zone (`OnCalendar=` follows the system zone).

E6. **Import checklist notes** (lane X). It says that `~/.claude` (settings, MCP servers, skills) and the user's own scripts aren't copied.

E7. **"Done means" uses a real unit start.** `job run-now` inherits the SSH shell's env, so the final check starts the job's systemd unit (`systemctl --user start <unit>`) and reads the run row.

**Later (not this round):** `kronloopctl runs` / `logs`; failure alerts through the notifier (today it's off by default, and plain job failures never notify); a CLI-only package without the webkit and GTK dependencies; a build on an older glibc (0.8.1 needs glibc 2.39, which Debian 13 has); unit repair on upgrade without opening the app; `kronloopctl uninstall`; run-log retention; `RandomizedDelaySec` for catch-up runs at boot; README "First run" and "Server" sections (systemd only, not cron).

## F. The "later" lists, built too (Jace 2026-11-29: "tackle that too")

Decisions are mine as coordinator, made so the lanes can run; Jace can change any of them.

**Small follow-ups (lane S, after lane A merges):**
- S1. `secret set`'s hidden prompt restores the terminal on Ctrl-C (and on any error).
- S2. `job update --secrets` writes the same `allow_list_change` audit row the app writes. The helper moves into core.
- S3. `doctor`'s per-job secret reads get the same 3 s limit as the store check.
- S4. `doctor`'s scheduler check proves the systemd user manager answers (`systemctl --user show-environment` or the existing driver call that talks to it), not only that the unit folder can be read.
- S5. Export's prompt path pattern drops URLs (`scheme://`), lone `/` words and regex-like `/x/` tokens, and keeps paths with at least two segments or a `~/` start.

**Runner lane (R): runs, logs, retention, alerts, boot catch-up.**
- R1. `kronloopctl runs [--job NAME] [--limit N] [--json]` (newest first: id, job, trigger, start, duration, exit, status) and `kronloopctl logs <RUN_ID> | --job NAME [--tail N]` (prints the run log; the log is already masked). There's no follow mode.
- R2. **Log retention.** Setting `runs.log_retention_days`, default `90`; `0` = keep forever. The last 20 runs of each job are always kept. Only log files are deleted; run rows stay with `log removed`. Pruning runs best effort at the end of every run (that job only) and in full with `kronloopctl runs prune [--dry-run]`. It's shown in `doctor` as `info` with the current setting.
- R3. **Failure alerts.** The notifier (`memory/notifier.rs`, channels `none`, `desktop`) gets a channel `webhook`. The URL is a secret named `KRONLOOP_ALERT_URL` in the store in use, never in settings, because an ntfy topic URL is a secret. A plain-text POST works with ntfy and most chat webhooks. Job failures alert through the notifier: non-zero exit, timeout, deferred for locked secrets, and refused. Success never alerts. Setting it: `kronloopctl alerts set webhook` (URL from stdin or a hidden prompt), `alerts set desktop|none`, `alerts test`. A failed alert POST is logged and never fails the run (10 s limit). `doctor` shows the channel and warns on `none` when no job has a post-run hook.
- R4. **Boot catch-up.** Persistent timers fire every missed job at once at boot, before the network is up (`network-online.target` does nothing in a user manager). `RandomizedDelaySec` isn't used, because it would also shift every normal run. Instead, when the machine has been up for less than 10 minutes (`/proc/uptime`; on macOS, skip), the runner waits up to 120 s for the network (a TCP connect to `api.anthropic.com:443`, no data sent). Then it adds a random 0–60 s delay, and logs both. Tests use a debug-only uptime override.

**Packaging and lifecycle lane (P).**
- P1. **CLI-only package for servers:** `scripts/package-cli.sh` builds `kronloopctl` + `kronloop-run` (release) into `kronloop-cli-<version>-x86_64-linux.tar.gz` with an `install.sh`. It installs to `~/.local/bin` by default or `--prefix /usr/local`, keeps both binaries side by side, and runs nothing else. No webkit or GTK. The README gets the server install line.
- P2. **Older glibc:** the script can build inside a `rust:<pinned toolchain>-bookworm` Docker container (glibc 2.36), with the flag `--container`. That applies to the CLI tarball only. The desktop .deb stays as it is (desktop distros are newer).
- P3. **Unit drift after upgrade:** `doctor` compares every enabled job's unit on disk with what the current version would render, and says `kronloopctl reconcile` when they differ. The README "Upgrading" note says: after `apt upgrade` or a new tarball, run `kronloopctl doctor`.
- P4. **`kronloopctl uninstall [--keep-data] [--yes]`** stops and removes every Kronloop unit and timer of this user (through the scheduler driver, never by deleting files by hand). With `--keep-data` it keeps the data folder (default: keep it as well, and print its path and the command to delete it). It never deletes data without `--delete-data` and a second confirmation. It prints the package removal line. Refused inside a run.

## Tests and checks

- Unit tests for `FileBackend`: roundtrip, missing file, `0600` on create, refusal on `0644`, broken JSON → `Backend`, a concurrent writers test.
- `open_backend` honours the setting; a non-Unix refusal test behind `cfg`.
- CLI tests in `crates/kronloopctl/tests/` (follow the existing style there, with an isolated `KRONLOOP_DATA_DIR`, the `file` backend for secret tests, and never the real keyring or the real data dir): `secret set/list/delete/backend --move`, `doctor` against a temp data dir (fake job with a missing cwd/hook/secret), `export` → `import` roundtrip into a second temp data dir (fields equal, prompt equal, disabled, secret values absent, name clash skipped, a Kronbot with memory comes across with one revision and its job points to it), `setup --secrets file --yes` without a TTY.
- Gate: `cargo test --workspace` (or the capped command in KM-HANDOFF), `cargo clippy --workspace -- -D warnings`, `cargo fmt --check`, `pnpm typecheck`, and `pnpm vitest run` if A4 touches UI code.
- **Never** run `pnpm tauri dev`, the real `kronloopctl`, or anything else against `~/.local/share/kronloop` (Jace's live data) or the real systemd user units. Tests use temp dirs and the fake scheduler the suite already has.

## Lanes

1. **Lane S (secrets): A + B.** It goes first, because C and D use `open_backend` and the secret list.
2. **Lane D (setup + doctor): C0 + C + E3 + E4,** after S is merged.
3. **Lane X (export/import incl. Kronbots): D0–D2 + E1 + E2 + E5 + E6,** after S is merged, alongside lane D.
4. **Release v0.8.2:** version bump like `03cdd4a`, Linux .deb/.rpm built locally, `SHA256SUMS`, GitHub release. Push and release need Jace's word.

## Done means

On grndlab, as a new user:
1. Install the 0.8.2 .deb.
2. `kronloopctl setup` picks the secrets file and runs `doctor`, which says what's missing.
3. `secret set` the secrets.
4. `kronloopctl import jobs.json` (exported on the laptop).
5. Disable the job on the laptop first, then `kronloopctl import jobs.json --enable` (a disabled job has no unit, so there is nothing to start without `--enable`), then `systemctl --user start <the job's .service>` runs the job, and its run row shows success (E7).

Jace then enables the jobs on grndlab and disables them on the laptop.
