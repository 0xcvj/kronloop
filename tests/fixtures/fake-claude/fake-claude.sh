#!/usr/bin/env bash
# A configurable stand-in for `claude -p` used by kronloop-run integration tests.
#
# Env vars:
#   FAKE_CLAUDE_ARGV_SINK: path receiving NUL-separated argv
#   FAKE_CLAUDE_STDOUT: string printed to stdout
#   FAKE_CLAUDE_STDERR: string printed to stderr
#   FAKE_CLAUDE_SLEEP:  seconds to sleep before exiting (default 0)
#   FAKE_CLAUDE_EXIT:   exit code (default 0)
set -eu
if [[ -n "${FAKE_CLAUDE_ARGV_SINK:-}" ]]; then
  printf '%s\0' "$@" > "$FAKE_CLAUDE_ARGV_SINK"
fi
if [[ -n "${FAKE_CLAUDE_STDOUT:-}" ]]; then printf '%s\n' "$FAKE_CLAUDE_STDOUT"; fi
if [[ -n "${FAKE_CLAUDE_STDERR:-}" ]]; then printf '%s\n' "$FAKE_CLAUDE_STDERR" 1>&2; fi
if [[ -n "${FAKE_CLAUDE_WRITE_FILE:-}" ]]; then
  printf '%s' "${FAKE_CLAUDE_WRITE_CONTENT:-}" > "$FAKE_CLAUDE_WRITE_FILE"
fi
sleep "${FAKE_CLAUDE_SLEEP:-0}"
exit "${FAKE_CLAUDE_EXIT:-0}"
