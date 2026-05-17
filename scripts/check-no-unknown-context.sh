#!/usr/bin/env bash
set -euo pipefail

# Fail the build if AuditContext::Unknown appears in non-test, non-declaration
# Rust source. The Unknown variant exists only for default-method shims in
# secrets.rs and the type declaration in audit/event.rs.

# Use a Python helper to intelligently filter based on scope
python3 << 'PYTHON_EOF'
import re
import sys
from pathlib import Path

WHITELISTED_FILES = {
    'crates/relay-core/src/secrets.rs',
    'crates/relay-core/src/audit/event.rs',
}

def is_in_test_scope(filepath: str, line_num: int) -> bool:
    """Check if a line is within a test function/module."""
    try:
        with open(filepath) as f:
            lines = f.readlines()
    except:
        return False

    # Track scope depth and test context
    brace_depth = 0
    in_test_scope = False
    test_brace_depth = -1

    for i, line in enumerate(lines, 1):
        # Check for test markers
        if re.search(r'^\s*#\[(?:test|tokio::test|cfg\(test\))', line):
            in_test_scope = True
            test_brace_depth = brace_depth
        elif re.search(r'^\s*mod\s+tests\s*\{', line):
            in_test_scope = True
            test_brace_depth = brace_depth

        # Update brace depth
        brace_depth += line.count('{') - line.count('}')

        # Exit test scope when braces return to test entry level
        if in_test_scope and brace_depth <= test_brace_depth and test_brace_depth >= 0:
            if i > 1 and '}' in lines[i-1]:  # We just closed
                in_test_scope = False

        if i == line_num:
            return in_test_scope

    return False

def main():
    # Find all AuditContext::Unknown occurrences
    found_violations = []

    for rs_file in Path('.').rglob('*.rs'):
        rs_path = str(rs_file)

        # Skip test files and whitelisted files
        if any(pattern in rs_path for pattern in ['/tests/', '_test.rs', 'tests.rs']):
            continue
        if rs_path in WHITELISTED_FILES:
            continue

        try:
            with open(rs_file) as f:
                lines = f.readlines()
        except:
            continue

        for i, line in enumerate(lines, 1):
            if 'AuditContext::Unknown' in line:
                if not is_in_test_scope(rs_path, i):
                    found_violations.append(f"{rs_path}:{i}:{line.rstrip()}")

    if found_violations:
        print("FAIL: AuditContext::Unknown found in production code:", file=sys.stderr)
        for v in found_violations:
            print(v, file=sys.stderr)
        print("", file=sys.stderr)
        print("Construct a specific AuditContext variant at the call site.", file=sys.stderr)
        sys.exit(1)

    print("OK: no AuditContext::Unknown in production code.")

if __name__ == '__main__':
    main()
PYTHON_EOF

