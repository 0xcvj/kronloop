#!/usr/bin/env bash
# A configurable stand-in for `codex exec` used by kronloop-run integration tests.
# Same env contract as fake-claude.sh, with the FAKE_CODEX_ prefix.
#
# Env vars:
#   FAKE_CODEX_ARGV_SINK: path receiving NUL-separated argv
#   FAKE_CODEX_ENV_SINK:  path receiving the child's full environment
#   FAKE_CODEX_STDOUT: string printed to stdout
#   FAKE_CODEX_STDERR: string printed to stderr
#   FAKE_CODEX_SLEEP:  seconds to sleep before exiting (default 0)
#   FAKE_CODEX_SPAWN_GRANDCHILD: sink appended to every 0.2 s
#   FAKE_CODEX_STDIN_SINK: path receiving everything read on stdin (empty file
#                       when stdin is a terminal; reading is capped at 10 s)
#   FAKE_CODEX_BACKGROUND_PID/SINK: background writer with redirected pipes
#   FAKE_CODEX_ESCAPED_PID: setsid child retaining stdout/stderr
#   FAKE_CODEX_WRITE_FILE/CONTENT: write CONTENT (default empty) to FILE
#   FAKE_CODEX_SCRIPT: shell script sourced in a subshell of the fixture
#                       (same cwd and env); a non-zero status fails the fixture
#   FAKE_CODEX_EXIT:   exit code (default 0)
set -eu
if [[ -n "${FAKE_CODEX_ARGV_SINK:-}" ]]; then
  printf '%s\0' "$@" > "$FAKE_CODEX_ARGV_SINK"
fi
if [[ -n "${FAKE_CODEX_ENV_SINK:-}" ]]; then
  env > "$FAKE_CODEX_ENV_SINK"
fi
if [[ -n "${FAKE_CODEX_STDOUT:-}" ]]; then printf '%s\n' "$FAKE_CODEX_STDOUT"; fi
if [[ -n "${FAKE_CODEX_STDERR:-}" ]]; then printf '%s\n' "$FAKE_CODEX_STDERR" 1>&2; fi
if [[ -n "${FAKE_CODEX_WRITE_FILE:-}" ]]; then
  printf '%s' "${FAKE_CODEX_WRITE_CONTENT:-}" > "$FAKE_CODEX_WRITE_FILE"
fi
if [[ -n "${FAKE_CODEX_SPAWN_GRANDCHILD:-}" ]]; then
  bash -c 'while true; do printf "tick\n" >> "$FAKE_CODEX_SPAWN_GRANDCHILD"; sleep 0.2; done' &
fi
if [[ -n "${FAKE_CODEX_STDIN_SINK:-}" ]]; then
  if [[ -t 0 ]]; then
    : > "$FAKE_CODEX_STDIN_SINK"
  else
    # Bounded so an open-but-idle stdin cannot hang the fixture; cat writes
    # as it reads, so everything received before the bound is kept.
    timeout 10 cat > "$FAKE_CODEX_STDIN_SINK" || true
  fi
fi
if [[ -n "${FAKE_CODEX_SCRIPT:-}" ]]; then
  ( . "$FAKE_CODEX_SCRIPT" )
fi
if [[ -n "${FAKE_CODEX_BACKGROUND_PID:-}" ]]; then
  bash -c 'printf "%s\n" "$$" > "$FAKE_CODEX_BACKGROUND_PID"; while true; do printf "tick\n" >> "$FAKE_CODEX_BACKGROUND_SINK"; sleep 0.2; done' >/dev/null 2>&1 &
fi
if [[ -n "${FAKE_CODEX_ESCAPED_PID:-}" ]]; then
  setsid bash -c 'printf "%s\n" "$$" > "$FAKE_CODEX_ESCAPED_PID"; sleep 60' &
fi
sleep "${FAKE_CODEX_SLEEP:-0}"
exit "${FAKE_CODEX_EXIT:-0}"
