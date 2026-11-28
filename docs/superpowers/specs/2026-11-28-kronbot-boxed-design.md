# Kronbot "Boxed" — design

**Status:** APPROVED by Jace 2026-11-28 ("Alright, draft, implement the plan, only commit locally"). Step 0 done (§8). Plan: `../plans/2026-11-28-kronbot-boxed.md`.
**Asked for:** Jace, 2026-11-28, on the ask-first handoff's "accepted on purpose" list (a bot runs as him, so it can get around the checker): "how can we fix this, change in design?" He agreed to: a box around the bot by default on Linux and macOS, stepping outside becomes an ask card, ask-first stays on top; Windows through WSL2 together with the Windows build ("ok").
**Builds on:** `2026-11-27-kronbot-ask-first-design.md` (built and merged locally 2026-11-28; this is its §12.2 "Contained", promoted to the default).

---

## 1. Intent

Ask-first catches risky commands, but a bot that runs as Jace with an unrestricted shell can still go around it: write a script, write the Kronloop database (approve itself), edit `~/.claude/settings.json` (switch the hook off), or touch files outside its work. The box closes those paths without a second OS user: the bot's shell commands run in Claude Code's own sandbox, file tools are held to the same folders by Kronloop's hook, and anything outside becomes a question to the owner.

**What the bot can do in the box:** read almost everything; write only in its folders; run any script there; reach the network. **What needs the owner:** writing outside its folders, running a command outside the box, plus every ask-first rule. **What it can never do from the box:** read or write Kronloop's database and other bots' folders, read credentials and keys, change Claude Code's settings.

**Goals**
- Boxed by default for new Kronbot jobs and chat on Linux and macOS.
- One hook, one card: "wants to work outside its folder" joins the ask-first rules.
- Fail closed: a boxed job never runs unboxed because the sandbox is missing.

**Non-goals**
- A network allowlist by default (bots do web work; a per-bot list is a later option, §8).
- Boxing MCP servers (they run outside the sandbox, §8).
- Windows now (§7).

**Anti-goals**
- Boxed bots fail at ordinary work (installing project packages, git in the work folder, temp files) so often that the owner switches the box off.
- The app calls the box a guarantee.

---

## 2. Decisions

| # | Decision | Who |
|---|---|---|
| B1 | Boxed is the default for new Kronbot jobs and chat on Linux and macOS; "Full access, ask first", "Tool list" and "Skip all checks" stay as choices | Jace ("ok") |
| B2 | Stepping outside (a command outside the box, a file write outside the folders) is an ask card, not a silent refusal | Jace ("ok") |
| B3 | Windows: WSL2 route designed with the Windows build; until then Boxed can't be chosen on Windows and the app says "On Windows, bots aren't boxed. Set up WSL to box them." | Jace ("ok") |
| B4 | Never-readable list (§4.3) is refused outright, no card | Claude's call: an ask for "read your SSH key" invites a click-through |
| B5 | Network open by default | Claude's call (B-non-goal); exfiltration stays a stated limit |
| B6 | Existing jobs unchanged; nothing shipped with ask-first yet, so only new jobs get Boxed | Claude's call |

---

## 3. Approaches considered

1. **Claude Code's own sandbox + Kronloop's hook for file tools (chosen).** `bwrap` on Linux (works on Jace's laptop: bubblewrap 0.11.0, user and network namespaces OK, Pop!_OS 24.04 without the AppArmor userns restriction), Seatbelt on macOS. No root, no second sign-in, one code path for both.
2. **Separate OS user.** A true wall; rejected on 2026-11-27 (access to everything, root setup, second sign-in). Stays the grndlab plan.
3. **Kronloop's own `bwrap` wrapper around the whole CLI.** Would box the CLI and its MCP servers too, but Claude needs its own config, sign-in and network inside, and Seatbelt on macOS is a different tool: two wrappers to own. Kept as a later option if 1 proves too leaky.

---

## 4. How it works

### 4.1 What the runner passes (Claude Code 2.1.332)

The ask-first arguments (`--permission-mode bypassPermissions --setting-sources user --settings <json>`) stay. The `--settings` JSON gains a `sandbox` block. Setting names were found in the 2.1.332 binary; their exact shape and behaviour are **verified in step 0 before anything is built**:

| Setting | Value | Why |
|---|---|---|
| `sandbox.enabled` | `true` | Shell commands run in the box |
| `sandbox.failIfUnavailable` | `true` | **Required:** by default Claude only warns and runs commands unboxed when the sandbox can't start |
| `sandbox.autoAllowBashIfSandboxed` | `true` | No prompt for boxed commands (the hook still checks them) |
| `sandbox.allowUnsandboxedCommands` | `true`, **but** the hook turns every `dangerouslyDisableSandbox: true` into an ask card "wants to run a command outside its box" | B2. If step 0 shows the hook does not see that flag, this becomes `false` (no way out) and B2 shrinks to file writes |
| `sandbox.filesystem.allowWrite` | the job's working folder, the bot's own folder (`kronbots/<id>/` minus `memory-snapshots/`), the folders the owner adds, the temp folder | §4.2 |
| `sandbox.filesystem.denyRead` | the never-readable list (§4.3) | B4 |
| `sandbox.network` | not set (open) | B5 |

### 4.2 Folders

- **Editor field "Folders it may change"** on the job (and a default list on the bot): the working folder is always in; the owner adds more. Paths are absolute, must exist, and may not be or contain the Kronloop data folder, `~/.claude`, `~` itself, or `/`.
- Everything else is read-only for the box.

### 4.3 Never readable from the box (and from file tools)

Kronloop's data folder except the bot's own `kronbots/<id>/` (so: the database, other bots, prompts, logs, backups); `~/.claude` except nothing (Claude itself reads its sign-in outside the box; the bot's commands don't need it); `~/.ssh`, `~/.gnupg`, `~/.aws`, `~/.config/gh`, `~/.netrc`, `~/.docker/config.json`, `~/.kube`, `~/.local/share/keyrings`, browser profiles (`~/.mozilla`, `~/.config/google-chrome`, `~/.config/chromium`, `~/Library/Application Support/Google/Chrome` and Firefox on macOS), `~/.config/kronloop` (if present). The list is a constant in core with a test; the owner cannot shrink it in v1.

### 4.4 The hook's new duties

The sandbox covers shell commands only; Read, Write, Edit, MultiEdit, NotebookEdit, Glob, Grep go through Claude's permission layer, which `bypassPermissions` opens. The ask-first hook therefore also checks, for boxed runs:
- **file writes** outside the write folders → ask card "wants to write outside its folders" (rule key `outside_folders`, on by default, cannot be switched off while Boxed);
- **file reads** inside the never-readable list → refused at once ("Refused: that file is off limits to bots.");
- **Bash with `dangerouslyDisableSandbox: true`** → ask card "wants to run a command outside its box" (rule key `outside_box`), with the command shown; "Allow once" lets that one command run unboxed;
- paths are resolved (`..`, symlinks via `canonicalize` where the file exists) before checking.

### 4.5 Fail closed

- The runner checks the box before starting a boxed run: on Linux the same `bwrap` probe Claude Code uses (user + network namespaces); on macOS `sandbox-exec` present. If it fails, the run does not start: disposition `probe_failed` with detail `box_unavailable: <reason>` (no new disposition, so no table rebuild), run log and health say why and how to fix ("Add bubblewrap's AppArmor profile, see code.claude.com/docs/en/sandboxing", the text Claude Code itself prints).
- Health shows "Box unavailable" (Error) when any boxed job exists and the probe fails.

---

## 5. Surfaces

- **Permissions** (job editor, chat setting): **Boxed, ask first** (default on Linux/macOS) · Full access, ask first · Tool list · Skip all checks. On Windows "Boxed, ask first" is disabled with the B3 text.
- **Folders it may change**: list with add/remove, under Permissions when Boxed.
- **Cards**: the two new kinds use the ask card as built; the "Folder" line shows the path it wants to write, or "outside its box".
- **Settings → Ask me first**: the two box rules shown as always on while a job is Boxed.
- **CLI**: `job add/update --permissions boxed|full|tools|skip`, `--folders <path>[,<path>]`; `kronloopctl ask` unchanged.

---

## 6. What this closes, and what it doesn't

| Way around ask-first (handoff 2026-11-28) | Boxed |
|---|---|
| Script that deletes or changes files outside the work | Closed: box is read-only outside the folders |
| Approving itself by writing the database or calling `kronloopctl ask allow` | Closed: the data folder is not readable or writable from the box |
| Switching the hook off through `~/.claude/settings.json` | Closed: `~/.claude` is outside the write folders and not readable |
| `--preallow` self-approval | Closed with the database |
| Parser edge cases in `$[ … ]` | Damage limited to the bot's folders |
| Reading allowed files and sending them out over the network | **Open** (B5); a per-bot allowlist is a later option |
| MCP servers (run outside the box, with the user's config) | **Open**; same as today |
| A sandbox escape bug in `bwrap` / Seatbelt / the kernel | **Open** |
| Windows | **Open** until §7 |

---

## 7. Windows (later, with the Windows build)

- **WSL2 route (chosen direction):** Kronloop on Windows runs the bot's Claude Code inside WSL2 through `wsl.exe`; the box is the Linux one. Needs WSL2 installed once and Claude signed in inside it; Windows files via `/mnt/c`.
- **To check then:** Claude Code 2.1.332 contains a Windows sandbox backend ("MXC") that, from its messages, runs PowerShell commands only; it may give a native option.
- Until then: B3 text, Boxed disabled.

---

## 8. Step 0 — DONE 2026-11-28 (coordinator, Claude Code 2.1.332, haiku, a few cents, scratch folders under `~/.cache`, deleted after)

Settings shape (from the 2.1.332 schema text): `sandbox.{enabled, failIfUnavailable, autoAllowBashIfSandboxed, allowUnsandboxedCommands, filesystem.{allowWrite, denyWrite, denyRead, allowRead}, network.{allowedDomains, …}}`. `allowWrite` is honoured only from user, managed or `--settings` sources (project files can't widen it). `allowUnsandboxedCommands` "has no effect on native Windows".

| Check | Result |
|---|---|
| `--setting-sources user` + `--settings` sandbox, bypass mode | box active |
| Write in the work folder / in an `allowWrite` folder | works |
| Write outside (under `~`) | "Read-only file system" |
| Write under `/tmp` | **works** (temp folders are writable by default; the first test sat in `/tmp` and looked like a leak) |
| `cat` of a `denyRead` file | "No such file or directory" (path masked) |
| `git init` + `git commit` in the work folder | works |
| Claude retries with `dangerouslyDisableSandbox: true` | the hook sees the flag in `tool_input`; its deny is obeyed (with `allowUnsandboxedCommands` true and false) |
| Hook allows that retry | the command runs **outside** the box (so "Allow once" works) |
| `denyRead` on the data folder + `allowRead` on `kronbots/<me>` + `denyWrite` on its `memory-snapshots` | own notes readable and writable; `kronloop.db` and the other bot's notes invisible; snapshots read-only (checked 2026-11-28 ~02:50 CET) |
| Write tool to a path outside the folders | **written** — file tools are not boxed; the hook must check them (§4.4) |

## 9. Build order (plan after approval and step 0)

1. Core: box config builder (folders, never-readable list, validation), new rule keys `outside_folders` / `outside_box`, matcher for file paths.
2. Runner: sandbox block in the settings JSON, the box probe (`probe_failed` + `box_unavailable` detail), health.
3. Job field: `permissions` (`boxed|full|tools|skip`) replacing the `ask_first` boolean in the UI and CLI (DB: `ask_first` stays, plus `boxed INTEGER` and `box_folders TEXT` JSON; migration 0016).
4. Desktop + CLI surfaces (§5).
5. Then the Gemini/Codex removal and the Ollama local model, as already planned.
