<p align="center">
  <img src="src-tauri/icons/icon.png" alt="Relay" width="160" />
</p>

<h1 align="center">Relay</h1>

<p align="center">
  Schedule Claude Code runs from a beautiful desktop app.<br />
  Cross-platform: Linux, macOS, Windows.
</p>

<p align="center">
  <video src="https://github.com/user-attachments/assets/9c93f0c1-3c47-4dc8-aa3c-8b22ec6fc035" controls muted playsinline width="720"></video>
</p>

## Install (v0.1 — unsigned)

Download the latest release from [GitHub Releases](https://github.com/0xcvj/relay/releases).

- **macOS (.dmg)** — open, drag Relay.app to Applications. First launch: right-click the icon → Open → Open.
- **Windows (.msi)** — double-click to install. First launch: SmartScreen may appear → More info → Run anyway.
- **Linux (.AppImage)** — `chmod +x Relay-*.AppImage && ./Relay-*.AppImage`.
- **Linux (.deb)** — `sudo apt install ./Relay_*.deb` (auto-resolves deps; the `./` prefix is required).

Signed, auto-updating builds ship in v0.2 — see [docs/v0.2-auto-update.md](docs/v0.2-auto-update.md) for the plan.

## Prerequisites

- [Claude Code](https://docs.claude.com/en/docs/claude-code) installed and authenticated.
- An active Claude subscription.

Relay does not ship or replicate Claude Code; it schedules runs of your local `claude -p` on your terms.

## How it works

Relay writes one entry in your native OS scheduler (`cron`, `launchd`, or Task Scheduler) per enabled job. Each entry calls a small helper binary (`relay-run`) that spawns `claude -p` with your saved prompt, logs the output, and records the run. The app itself is an editor and observer — **scheduled runs fire even if the app is closed, crashed, or uninstalled** until you explicitly remove the job.

## Development

```bash
git clone https://github.com/0xcvj/relay
cd relay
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
