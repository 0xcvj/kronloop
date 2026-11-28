<p align="center">
  <img src="src-tauri/icons/icon.png" alt="Kronloop" width="160" />
</p>

<h1 align="center">Kronloop</h1>

<p align="center">
  A beautiful desktop app for scheduling agentic CLI runs.<br />
  Cross-platform: Linux, macOS, Windows.
</p>

<p align="center">
  <video src="https://github.com/user-attachments/assets/9c93f0c1-3c47-4dc8-aa3c-8b22ec6fc035" controls muted playsinline width="720"></video>
</p>

Write a prompt, set a schedule, walk away. Kronloop fires it at the time you picked, captures the output, and keeps your API keys in the OS keyring so nothing sensitive ever lives in a plaintext env file.

## Install (v0.3 — unsigned)

Download the latest release from [GitHub Releases](https://github.com/0xcvj/kronloop/releases).

- **macOS (.dmg)** — open, drag Kronloop.app to Applications. First launch: right-click the icon → Open → Open.
- **Windows (.msi)** — double-click to install. First launch: SmartScreen may appear → More info → Run anyway.
- **Linux (.AppImage)** — `chmod +x Kronloop-*.AppImage && ./Kronloop-*.AppImage`.
- **Linux (.deb)** — `sudo apt install ./Kronloop_*.deb` (auto-resolves deps; the `./` prefix is required).

Signed, auto-updating builds ship in a future release — see [docs/v0.2-auto-update.md](docs/v0.2-auto-update.md) for the plan.

## Prerequisites

- Install Claude Code and sign in to your subscription. For a local model, also install [Ollama](https://ollama.com) and pull the model.

## Runtimes

Jobs and Kronbots run on Claude Code: on your subscription (the default), or on a local model through Ollama. Choose “Runs on” in the job editor or the Kronbot’s Advanced settings. A local model needs a model name, and Kronloop starts the same `claude` command with Ollama’s settings (`http://127.0.0.1:11434`), so instructions, memory and permissions work the same way. Small models often fail at agent work; pick one with tool use. A job inherits its Kronbot’s runtime; model defaults apply only when the runtime and the local provider match. Jobs saved on Gemini or Codex still load, but they don’t run until you choose Claude Code.

## What's new in v0.3 — keyring-backed secrets

API keys and tokens now live in your OS keyring (Secret Service on Linux, Keychain on macOS, Credential Manager on Windows) instead of a plaintext env file:

- **Settings → Secrets** — add, reveal (10s timeout), edit, delete, or bulk-import from a `KEY=VALUE` env file.
- **Per-job allow-list** — tick exactly which secrets each job receives in the Editor. Selected secrets are injected as environment variables on the spawned process.
- **Agent-agnostic** — the env-var injection works for any downstream tool the agent invokes. Useful for `GITHUB_TOKEN`, `OPENAI_API_KEY`, webhook URLs, anything you'd otherwise put in a dotfile.

Your old `~/.config/openclaw/env` is left untouched; migration is opt-in via the Settings UI.

## How it works

Kronloop writes one entry in your native OS scheduler (`cron`, `launchd`, `systemd --user`, or Task Scheduler) per enabled job. Each entry calls a small helper binary (`kronloop-run`) that:

1. Loads the job from SQLite.
2. Pulls the allow-listed secrets from the OS keyring and merges them into the process env.
3. Spawns the selected agent CLI with your saved prompt, logs the output, and records the run.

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
kronloopctl job update    <id|name> [--name] [--cron] [--prompt-file] [--model] [--cwd] [--timeout-sec]
kronloopctl job enable    <id|name>
kronloopctl job disable   <id|name>
kronloopctl job run-now   <id|name>
kronloopctl job delete    <id|name> [-y|--yes]
kronloopctl job update    <id|name> --kronbot <slug|none>    # assign a job to a Kronbot, or clear it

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

> **Secrets:** `job add` does not yet expose the per-job secret allow-list — a CLI-created job starts with no keyring secrets attached. To grant a job keyring-backed secrets, open it in the GUI Editor and tick them under the allow-list. (Secrets your prompt's downstream command reads from the ambient shell environment are unaffected.)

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
