#!/usr/bin/env bash
# Stand-in for a post-run hook used by kronloop-run integration tests.
#
# Args (positional):
#   $1 = job name
#   $2 = exit code of the claude run
#   $3 = path to the run log file
#   $4 = duration in seconds
#
# Env vars (control behavior):
#   FAKE_HOOK_SLEEP:  seconds to sleep before exiting (default 0)
#   FAKE_HOOK_EXIT:   exit code (default 0)
#   FAKE_HOOK_SINK:   path to a file where argv + selected env are appended
set -eu
if [[ -n "${FAKE_HOOK_SINK:-}" ]]; then
  {
    printf 'name=%s\n' "$1"
    printf 'rc=%s\n' "$2"
    printf 'log=%s\n' "$3"
    printf 'duration=%s\n' "$4"
    printf 'NTFY_TOPIC=%s\n' "${NTFY_TOPIC:-<unset>}"
  } >> "$FAKE_HOOK_SINK"
fi
sleep "${FAKE_HOOK_SLEEP:-0}"
exit "${FAKE_HOOK_EXIT:-0}"
