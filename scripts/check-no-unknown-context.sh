#!/usr/bin/env bash
set -euo pipefail

# Fail the build if AuditContext::Unknown appears in non-test, non-declaration
# Rust source. The Unknown variant exists only for default-method shims in
# secrets.rs and the type declaration in audit/event.rs.

exec python3 - <<'PY'
import sys
import os
from pathlib import Path

WHITELISTED_FILES = {
    'crates/kronloop-core/src/secrets.rs',
    'crates/kronloop-core/src/audit/event.rs',
}

violations = []

for rs_file in Path('.').rglob('*.rs'):
    rel = str(rs_file).lstrip('./')
    # Skip target dir, hidden dirs, vendored deps
    parts = rs_file.parts
    if any(p == 'target' or p.startswith('.') for p in parts):
        continue
    # Skip dedicated test files / dirs
    if 'tests' in parts:
        continue
    if rs_file.name.endswith('_test.rs') or rs_file.name == 'tests.rs':
        continue
    if rel in WHITELISTED_FILES:
        continue

    try:
        with open(rs_file, 'r', encoding='utf-8') as f:
            source = f.read()
    except (OSError, UnicodeDecodeError):
        continue

    # Walk line by line tracking brace depth and test-scope membership.
    # When we see #[cfg(test)] / #[test] / #[tokio::test], we mark "the NEXT
    # depth-1-going-up transition enters test scope" by recording the current
    # depth + 1 as the test_entry_depth. When brace_depth falls below
    # test_entry_depth, we leave the test scope.
    brace_depth = 0
    test_entry_depth = None  # None = not in / not awaiting test scope
    pending_test_attr = False

    for lineno, raw_line in enumerate(source.splitlines(), start=1):
        line = raw_line
        # Strip line comments to avoid false matches inside comments.
        # (Crude: strip everything after //. Multiline /* */ comments are rare
        # around test attributes; not handled here.)
        code = line.split('//', 1)[0]

        # Detect test attribute on this line.
        if ('#[cfg(test)]' in code
            or '#[test]' in code
            or '#[tokio::test' in code):
            pending_test_attr = True

        # Count braces in this line.
        open_count = code.count('{')
        close_count = code.count('}')

        # If we have a pending attr and we see a '{' on this line, the test
        # scope opens at the depth-after-this-open.
        if pending_test_attr and open_count > 0 and test_entry_depth is None:
            test_entry_depth = brace_depth + 1
            pending_test_attr = False

        brace_depth += open_count - close_count

        # Clear pending attr if we hit non-attribute lines without an opener
        # (e.g. there's a stray attribute somewhere weird). Use a relaxed
        # heuristic: clear if the line isn't an attribute, an opening brace,
        # or whitespace/comment.
        if pending_test_attr and code.strip() and not code.strip().startswith('#'):
            # Allow `mod tests {` on its own line — it opens above. Otherwise
            # the attr is dangling and we clear it next iteration.
            pass

        # Are we currently inside a test scope?
        in_test_scope = test_entry_depth is not None and brace_depth >= test_entry_depth

        # Exit test scope when depth drops below entry depth.
        if test_entry_depth is not None and brace_depth < test_entry_depth:
            test_entry_depth = None
            pending_test_attr = False

        # Check the line for the forbidden token (in code, not comments).
        if 'AuditContext::Unknown' in code and not in_test_scope:
            violations.append(f"{rs_file}:{lineno}: {raw_line.strip()}")

if violations:
    print("FAIL: AuditContext::Unknown found in production code:", file=sys.stderr)
    for v in violations:
        print(f"  {v}", file=sys.stderr)
    print("", file=sys.stderr)
    print("Construct a specific AuditContext variant at the call site.", file=sys.stderr)
    sys.exit(1)

print("OK: no AuditContext::Unknown in production code.")
PY
