#!/usr/bin/env bash
# CI guard: fail if a test file is not reached from its crate's tests/all.rs (or
# from a #[cfg(test)] #[path] hook), because its tests would silently never run.
#
# See scripts/check_test_registration.py for the scanner.
#
# Usage: bash scripts/check-test-registration.sh [--self-test]
# Exit code: 0 = clean, 1 = an unregistered test file was found.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

python3 "$ROOT/scripts/check_test_registration.py" "$@"
