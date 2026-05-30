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

- [Claude Code](https://docs.claude.com/en/docs/claude-code) installed and authenticated, with an active Claude subscription.

Kronloop drives `claude -p` directly today. Other agent CLIs (Codex, Gemini, your own scripts) are not invoked by Kronloop itself, but they can still benefit from the same scheduler and secrets vault: a Claude job whose prompt asks Claude to run, say, `codex …` or a Python script will inherit every secret you've ticked in the job's allow-list. The agent-agnostic env injection is how Kronloop stays useful even for tools it doesn't natively speak.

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
3. Spawns `claude -p` with your saved prompt, logs the output, and records the run.

The app itself is an editor and observer — **scheduled runs fire even if the app is closed, crashed, or uninstalled** until you explicitly remove the job.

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
