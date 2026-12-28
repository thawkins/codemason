#!/usr/bin/env bash
# CI guard: fail when a name that scheduled jobs replaced (cron, automation) is
# used in the code or the documents. The rules are in scripts/check_old_names.py.
#
# Usage: bash scripts/check-old-names.sh [--self-test]
# Exit code: 0 = clean, 1 = an old name found or the self-test failed.

set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

exec python3 scripts/check_old_names.py "$@"
