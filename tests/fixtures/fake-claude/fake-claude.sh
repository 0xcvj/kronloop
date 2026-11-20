#!/usr/bin/env bash
# A configurable stand-in for `claude -p` used by kronloop-run integration tests.
#
# Env vars:
#   FAKE_CLAUDE_ARGV_SINK: path receiving NUL-separated argv
#   FAKE_CLAUDE_ENV_SINK:  path receiving the child's full environment
#   FAKE_CLAUDE_STDOUT: string printed to stdout
#   FAKE_CLAUDE_STDERR: string printed to stderr
#   FAKE_CLAUDE_SLEEP:  seconds to sleep before exiting (default 0)
#   FAKE_CLAUDE_SPAWN_GRANDCHILD: sink appended to every 0.2 s
#   FAKE_CLAUDE_STDIN_SINK: receive inherited stdin
#   FAKE_CLAUDE_BACKGROUND_PID/SINK: background writer with redirected pipes
#   FAKE_CLAUDE_ESCAPED_PID: setsid child retaining stdout/stderr
#   FAKE_CLAUDE_WRITE_FILE/CONTENT: write CONTENT (default empty) to FILE
#   FAKE_CLAUDE_SCRIPT: shell script sourced in a subshell of the fixture
#                       (same cwd and env); a non-zero status fails the fixture
#   FAKE_CLAUDE_EXIT:   exit code (default 0)
set -eu
if [[ -n "${FAKE_CLAUDE_ARGV_SINK:-}" ]]; then
  printf '%s\0' "$@" > "$FAKE_CLAUDE_ARGV_SINK"
fi
if [[ -n "${FAKE_CLAUDE_ENV_SINK:-}" ]]; then
  env > "$FAKE_CLAUDE_ENV_SINK"
fi
if [[ -n "${FAKE_CLAUDE_STDOUT:-}" ]]; then printf '%s\n' "$FAKE_CLAUDE_STDOUT"; fi
if [[ -n "${FAKE_CLAUDE_STDERR:-}" ]]; then printf '%s\n' "$FAKE_CLAUDE_STDERR" 1>&2; fi
if [[ -n "${FAKE_CLAUDE_WRITE_FILE:-}" ]]; then
  printf '%s' "${FAKE_CLAUDE_WRITE_CONTENT:-}" > "$FAKE_CLAUDE_WRITE_FILE"
fi
if [[ -n "${FAKE_CLAUDE_SPAWN_GRANDCHILD:-}" ]]; then
  bash -c 'while true; do printf "tick\n" >> "$FAKE_CLAUDE_SPAWN_GRANDCHILD"; sleep 0.2; done' &
fi
if [[ -n "${FAKE_CLAUDE_STDIN_SINK:-}" ]]; then
  cat > "$FAKE_CLAUDE_STDIN_SINK"
fi
if [[ -n "${FAKE_CLAUDE_SCRIPT:-}" ]]; then
  ( . "$FAKE_CLAUDE_SCRIPT" )
fi
if [[ -n "${FAKE_CLAUDE_BACKGROUND_PID:-}" ]]; then
  bash -c 'printf "%s\n" "$$" > "$FAKE_CLAUDE_BACKGROUND_PID"; while true; do printf "tick\n" >> "$FAKE_CLAUDE_BACKGROUND_SINK"; sleep 0.2; done' >/dev/null 2>&1 &
fi
if [[ -n "${FAKE_CLAUDE_ESCAPED_PID:-}" ]]; then
  setsid bash -c 'printf "%s\n" "$$" > "$FAKE_CLAUDE_ESCAPED_PID"; sleep 60' &
fi
sleep "${FAKE_CLAUDE_SLEEP:-0}"
exit "${FAKE_CLAUDE_EXIT:-0}"
