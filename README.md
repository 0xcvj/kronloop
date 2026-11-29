<p align="center">
  <img src="src-tauri/icons/icon.png" alt="Kronloop" width="160" />
</p>

<h1 align="center">Kronloop</h1>

<p align="center">
  A desktop app for scheduling Claude Code runs.<br />
  Linux and macOS. Windows is coming back through WSL2.
</p>

<p align="center">
  <video src="https://github.com/user-attachments/assets/9c93f0c1-3c47-4dc8-aa3c-8b22ec6fc035" controls muted playsinline width="720"></video>
</p>

Write a prompt, set a schedule, walk away. Kronloop runs Claude Code at the time you picked, on your subscription or on a local model through Ollama, captures the output, and keeps your API keys in the OS keyring. Kronbots are named workers with their own instructions and memory, and by default they work inside a box and ask you before anything risky.

## Install (v0.8 — unsigned)

Download the latest release from [GitHub Releases](https://github.com/0xcvj/kronloop/releases).

- **Linux (.deb)** — `sudo apt install ./Kronloop_*_amd64.deb` (Debian, Ubuntu, Pop!_OS; the `./` prefix is required).
- **Linux (.rpm)** — `sudo dnf install ./Kronloop-*.x86_64.rpm` (Fedora).
- **Linux server (no desktop)** — the CLI-only tarball, see [Server install](#server-install-no-desktop).
- **macOS (.dmg)** — the 0.8 build follows soon. Open the `.dmg`, drag Kronloop.app to Applications. First launch: right-click the icon → Open → Open.
- **Windows** — not in 0.8. It comes back with WSL2 support.

Check a download with `sha256sum -c SHA256SUMS --ignore-missing` in the download folder.

Updating from an older version: Kronloop updates its database on first start. Back up `~/.local/share/kronloop` first if you want a way back.

### Server install (no desktop)

For a headless Linux server: `kronloopctl` and `kronloop-run` only, without the app's webkit and GTK libraries. The tarball is built on Debian 12 (glibc 2.36), so it runs on Debian 12 and newer. Install it as the user who runs the jobs, not root:

```
tar -xzf kronloop-cli-<version>-x86_64-linux.tar.gz
cd kronloop-cli-<version>-x86_64-linux
./install.sh                          # into ~/.local/bin, or: sudo ./install.sh --prefix /usr/local
kronloopctl setup                     # choose where secrets are kept, then run doctor
sudo loginctl enable-linger $USER     # jobs keep running while you are logged out
```

`install.sh` copies the two files side by side (kronloopctl uses the `kronloop-run` next to it) and runs nothing else. Then follow [Server setup](#server-setup). To build the tarball yourself: `scripts/package-cli.sh --container` (needs Docker; glibc 2.36) or `scripts/package-cli.sh` (this machine's glibc); the tarball and `SHA256SUMS` land in `target/dist/`.

### Upgrading

Install the new version the way you installed the old one: `sudo apt install ./Kronloop_<version>_amd64.deb` (or `apt upgrade`), or the new tarball's `./install.sh` with the same `--prefix`. Then run `kronloopctl doctor`: when a job's scheduler unit was written by the older version, it says so, and `kronloopctl reconcile` rewrites it.

### Uninstall

```
kronloopctl uninstall                  # stop and remove every Kronloop timer and service; the data folder stays
kronloopctl uninstall --delete-data    # also delete the data folder (type `delete` to confirm)
kronloopctl uninstall --yes [--delete-data]   # the same without a terminal
```

Enabled jobs are switched off in the database (with their settings and history), so a reinstall starts with nothing scheduled: `kronloopctl job enable <NAME>` turns a job back on. `uninstall` ends with the line that removes the program: `sudo apt remove kronloop` for the .deb, or deleting `kronloopctl` and `kronloop-run` for the tarball. Secrets in the system keyring are not deleted: remove them first with `kronloopctl secret delete <NAME>`. With the secrets file, they go with the data folder.

## Prerequisites

- Install Claude Code and sign in to your subscription. For a local model, also install [Ollama](https://ollama.com) and pull the model.

## Runtimes

Jobs and Kronbots run on Claude Code: on your subscription (the default), or on a local model through Ollama. Choose “Runs on” in the job editor or the Kronbot’s Advanced settings. A local model needs a model name, and Kronloop starts the same `claude` command with Ollama’s settings (`http://127.0.0.1:11434`), so instructions, memory and permissions work the same way. Small models often fail at agent work; pick one with tool use. A job inherits its Kronbot’s runtime; model defaults apply only when the runtime and the local provider match. Jobs saved on Gemini or Codex still load, but they don’t run until you choose Claude Code.

## Boxed, and ask me first

Every job has a **Permissions** setting:

| Setting | What the job may do |
|---|---|
| **Boxed, ask first** (default for new Kronbot jobs) | Claude Code works inside its own sandbox (`bwrap` on Linux, Seatbelt on macOS) and can change only the job's working folder and the folders you add. Writing outside them, changing git or tool settings (`.git`, `.claude`, `.vscode`, …) or running a command outside the box shows a card where you allow once or deny. |
| **Full access, ask first** | No box, but actions that match a rule (delete folders, push to git, your own patterns) wait for your answer. |
| **Tool list** | Only the tools you list. |
| **Skip all checks** | Everything, no questions. |

Some files are always refused, with no card: your SSH keys, cloud credentials, Kronloop's own data. Questions show on the Home screen and, if you turn on desktop alerts (Owner → Alerts), as notifications. A question nobody answers is refused after a while, and the job goes on without it.

A job's **Working folder** is where Claude starts. A Kronbot job without one works in its bot's own folder.

**Limits:** the box is not a guarantee. The network stays open, MCP servers run outside the box, and a shell command can create a new `.git` folder inside the job's own folder without asking (existing ones are protected). The macOS sandbox has not been tested on a real Mac yet.

## Secrets in your OS keyring

API keys and tokens live in your OS keyring (Secret Service on Linux, Keychain on macOS) instead of a plaintext env file:

- **Settings → Secrets** — add, reveal (10s timeout), edit, delete, or bulk-import from a `KEY=VALUE` env file.
- **Per-job allow-list** — tick exactly which secrets each job receives in the Editor. Selected secrets are injected as environment variables on the spawned process.
- **Agent-agnostic** — the env-var injection works for any downstream tool the agent invokes. Useful for `GITHUB_TOKEN`, `OPENAI_API_KEY`, webhook URLs, anything you'd otherwise put in a dotfile.

Your old `~/.config/openclaw/env` is left untouched; migration is opt-in via the Settings UI.

## How it works

Kronloop writes one entry in your native OS scheduler (`systemd --user` or `cron` on Linux, `launchd` on macOS) per enabled job. Each entry calls a small helper binary (`kronloop-run`) that:

1. Loads the job from SQLite.
2. Pulls the allow-listed secrets from the OS keyring and merges them into the process env.
3. Starts Claude Code with your saved prompt (inside the box when the job is Boxed), logs the output, and records the run.

The same jobs can be managed without the GUI via the [`kronloopctl` CLI](#cli--kronloopctl).

The app itself is an editor and observer — **scheduled runs fire even if the app is closed, crashed, or uninstalled** until you explicitly remove the job.

## CLI — `kronloopctl`

Everything the GUI does to a job, you can do headlessly with `kronloopctl`. It talks to the **same SQLite database and OS scheduler the app uses**, so a job created from the terminal shows up in the GUI and fires on schedule without the app ever being opened. Every mutation is recorded in the audit log under the CLI context (`AuditContext::Cli`), tagged with `--agent` (default `cli`) so automated callers are distinguishable from GUI edits.

This makes Kronloop scriptable: another agent, a Makefile, or a one-off shell command can create, inspect, and tear down scheduled runs.

Since v0.6.1 it ships in the app package next to the runner (`/usr/bin/kronloopctl` on Linux), so installing Kronloop puts it on your PATH. It must sit beside `kronloop-run`, because it uses that runner when it installs scheduler units. To build it from source:

```bash
cargo build --release -p kronloopctl
# binary at target/release/kronloopctl; put it in the same dir as kronloop-run
```

### Commands

```
kronloopctl job list      [--enabled-only] [--json]
kronloopctl job get       <id|name> [--json]
kronloopctl job add       --name <NAME> --cron <CRON> --prompt-file <PATH|->
                          [--enabled true|false] [--once] [--model <MODEL>]
                          [--cwd <DIR>] [--allowed-tool <TOOL>]... [--timeout-sec <N>]
                          [--secrets <NAME,NAME>]
kronloopctl job update    <id|name> [--name] [--cron] [--prompt-file] [--model] [--cwd] [--timeout-sec]
                          [--secrets <NAME,NAME|none>]
kronloopctl job enable    <id|name>
kronloopctl job disable   <id|name>
kronloopctl job run-now   <id|name>
kronloopctl job delete    <id|name> [-y|--yes]
kronloopctl job update    <id|name> --kronbot <slug|none>    # assign a job to a Kronbot, or clear it
kronloopctl job update    <id|name> --permissions boxed|full|tools|skip [--folders <DIR,DIR|none>]

kronloopctl kronbot list
kronloopctl kronbot show    <slug|id>
kronloopctl kronbot create  --name <NAME> [--role <ROLE>] [--instructions-file <PATH|->]
                            [--model <MODEL>] [--working-style-file <PATH|->]
                            [--tools <A,B>] [--secrets <NAME,NAME>] [--cwd <DIR>]
                            [--memory on|off] [--memory-limit <N>]
kronloopctl kronbot update  <slug> [--name] [--role] [--instructions-file] [--working-style-file]
                            [--model <M|none>] [--tools <A,B|none>] [--secrets <A,B|none>]
                            [--cwd <DIR|none>] [--memory on|off] [--memory-limit <N>]
kronloopctl kronbot delete  <slug>
kronloopctl kronbot memory  <slug>                       # print MEMORY.md
kronloopctl kronbot memory  <slug> --revisions           # list memory revisions, newest first
kronloopctl kronbot memory  <slug> --revert <REV_ID>     # restore MEMORY.md to before that revision
kronloopctl kronbot memory  <slug> --set-file <PATH|->   # replace MEMORY.md (manual revision)
kronloopctl kronbot memory  <slug> --history             # print HISTORY.md (one line per run)

kronloopctl ask list                                     # questions waiting for an answer
kronloopctl ask allow <id> | deny <id>                   # answer one
kronloopctl ask again <id>                               # run a refused action's job again, allowing that action once
kronloopctl ask rules                                    # list or change the ask-first rules

kronloopctl reconcile                                    # repair scheduler entries and close runs the runner never recorded
```

Runtime flags on `job add`, `job update`, `kronbot create` and `kronbot update`:

- `--runtime claude|inherit` — `claude` runs Claude Code on your subscription (written out on a job only when its Kronbot runs something else); `inherit` clears a job’s own choice so it runs like its Kronbot.
- `--local-provider ollama|none` — `ollama` runs Claude Code on a local model (`--model` names it, or the Kronbot’s default model); `none` picks the subscription explicitly.

For example: `kronloopctl job update inbox --local-provider ollama --model qwen3:4b`.

Global flags (any subcommand):

- `--agent <NAME>` — name recorded in the audit log for this action (env `KRONLOOP_AGENT`, default `cli`).
- `--data-dir <DIR>` — point at a non-default data dir (env `KRONLOOP_DATA_DIR`); defaults to the same dir the GUI uses.
- `--json` — machine-readable output, for piping into `jq` or another tool.

Notes:

- `--prompt-file` reads the prompt body from a file, or from stdin when set to `-`.
- `--allowed-tool` is repeatable — pass it once per tool you want the agent to have (e.g. `--allowed-tool Bash --allowed-tool Read`).
- `--once` fires the job a single time, then auto-disables it via a generated post-run hook — ideal for a scheduled one-shot like a dated reminder or a timed social post.

### Runs, logs and alerts

```
kronloopctl runs [--job <NAME>] [--limit <N>] [--json]   # newest first: id, job, trigger, start, duration, exit, status
kronloopctl logs <RUN_ID> | --job <NAME> [--tail <N>]    # print a run's log (secrets already masked); no follow mode
kronloopctl runs prune [--dry-run]                       # delete run logs past the retention now
kronloopctl runs retention [DAYS]                        # show or set the retention (0 = keep every log)
kronloopctl alerts set webhook|desktop|none              # where failure alerts go
kronloopctl alerts show                                  # the channel in use (never the URL)
kronloopctl alerts test                                  # send one test alert
```

- **Log retention.** Run logs older than `runs.log_retention_days` (default 90; 0 = forever) are deleted at the end of each run of the same job, and by `runs prune`. The newest 20 runs of each job always keep their log. Only log files go: the runs stay in `runs` and History, and `logs` says `log removed (older than N days)`.
- **Failure alerts.** A run that fails sends one alert: a non-zero exit, a timeout, a run deferred because the secret store is locked, or a run refused (box can't start, runtime not supported). A run that succeeds never alerts. The text is `Kronloop on <host>: <job> failed (<reason>, exit N). Log: kronloopctl logs <run-id>`.
- **Webhook.** `webhook` POSTs that text as plain text, so it works with [ntfy](https://ntfy.sh) and most chat webhooks: `echo https://ntfy.sh/<your-topic> | kronloopctl alerts set webhook` (or type it at the hidden prompt). The URL is kept as the secret `KRONLOOP_ALERT_URL` in the secret store, never in settings, and is never printed. Sending needs `curl` (`sudo apt install curl` on a minimal Debian). A failed POST (10 s limit) is written to the run log and never fails the run. Sleep-health alerts of Kronbots go to the same channel.
- **After a reboot**, a timer that missed runs fires them all at once, often before the network is up. When the machine has been up for less than 10 minutes (Linux), the runner first waits up to 120 s for the network, then a random 0–60 s, and writes both to the run log. Normal runs don't wait.
- `kronloopctl doctor` shows the retention and the alert channel; it warns when alerts are off and no enabled job has a post-run hook.

### Example — schedule a one-time run

```bash
# prompt body
cat > /tmp/job.md <<'EOF'
Run this command exactly and confirm the URL it prints:
/path/to/script.sh
EOF

# fire once at 11:00 on June 8, with the Bash tool available
kronloopctl job add \
  --name "one-shot-2026-06-08" \
  --cron "0 11 8 6 *" \
  --prompt-file /tmp/job.md \
  --allowed-tool Bash \
  --once

kronloopctl job get one-shot-2026-06-08 --json | jq .enabled   # false after it has fired
```

### Example — a Kronbot that owns a job

```bash
cat > /tmp/writer.md <<'EOF'
You write short Threads posts about building tools. Plain words, no hype.
EOF

kronloopctl kronbot create --name "Threads Writer" --role "Drafts daily posts" \
  --instructions-file /tmp/writer.md --model sonnet --tools Read,Write
kronloopctl job update daily-threads --kronbot threads-writer   # job now runs as the bot, with its memory
kronloopctl job run-now daily-threads
kronloopctl kronbot memory threads-writer --revisions           # see what it learned
```

Kronbot notes:

- In `update`, only the flags you pass change; `none` clears a model, tool list, secret list or cwd.
- `--secrets` takes keyring secret **names**, never values. A bot's secrets are added to each of its jobs' own secrets.
- Job settings win over the bot's defaults (model, tools); `--cwd` on a bot is for chats, jobs keep their own cwd.
- Kronbot create/update/delete and memory edits are not yet written to the audit log (scheduled runs that change memory are).

### Server setup

Kronloop runs on a headless Linux server too (no desktop, nobody logged in). On the server:

```
kronloopctl setup                          # choose where secrets are kept, then run doctor
kronloopctl setup --secrets file --yes     # the same without a terminal
kronloopctl doctor [--json]                # check Claude Code, the scheduler, linger, secrets and every enabled job
kronloopctl secret list                    # secret names and whether each is set (never values)
kronloopctl secret set <NAME> < value.txt  # value from stdin, or a hidden prompt on a terminal
kronloopctl secret delete <NAME> --yes
kronloopctl secret backend [keyring|file] [--move] [--yes]   # show or switch the store
kronloopctl secret adopt <job>|--all [--yes]   # move secret values out of a job's environment into the store
kronloopctl export -o jobs.json [--job <NAME>]... [--enabled-only]
kronloopctl import jobs.json [--dry-run] [--enable]
```

The secrets file (`secrets.json` in the data folder, mode 0600) is for servers where no keyring is unlocked. `export` never writes secret values: set them again on the new machine with `secret set`.

Moving jobs to another machine, so they never run on both at once:

1. On the old machine: `kronloopctl export -o jobs.json`, then `kronloopctl job disable <job>` for each job.
2. On the new machine: `kronloopctl import jobs.json --enable`, set the secrets it lists, run `kronloopctl doctor`.
3. Start each job once: `systemctl --user start kronloop-<job-name-slug>-<job-id>.service` (see `systemctl --user list-timers 'kronloop-*'`).
4. Check the run: `systemctl --user status` on that service, and the run in the app's History or its log in the data folder's `logs/`.

Exit codes (also in `kronloopctl --help`):

| Code | Meaning |
|------|---------|
| 0 | success |
| 1 | `doctor`/`setup`: a check failed; `import`: something was skipped; `export`: something was left out; `memory health`: a bot at level Warn |
| 2 | runtime error (database, file, scheduler, job not found, `job run-now` when the runner fails) |
| 3 | `memory health`: a bot at level Error |
| 64 | usage error: an unknown flag or missing argument, a bad value, a missing `--yes`, a change refused inside a run, `--json` on a command without JSON output |

The runner (`kronloop-run`) exits 5 when a run of the same job is still going.

> **Secrets:** `job add` and `job update` take `--secrets NAME,NAME` (names only, `none` clears the list); the job gets those secrets from the store as environment variables. Set the values with `kronloopctl secret set NAME`, or tick them in the GUI Editor.

## Development

```bash
git clone https://github.com/0xcvj/kronloop
cd kronloop
pnpm install
pnpm tauri dev
```

Run tests:
```bash
cargo test --workspace
pnpm typecheck && pnpm test --run
pnpm e2e
```

## License

MIT.
