#!/usr/bin/env bash
# Perf-regression guard (PERFPLAN PERF-078): fail when a tracked criterion bench
# regresses by more than the threshold against the checked-in baseline.
#
# Each tracked bench's median is divided by the median of the fixed-work
# reference bench measured moments earlier, so the comparison survives a slower
# machine and a checked-in baseline is meaningful. See
# scripts/check_perf_regression.py for the tracked set, the baseline format and
# the self-test assertions.
#
# Usage:
#   bash scripts/check-perf-regression.sh [--threshold N] [--strict]
#   bash scripts/check-perf-regression.sh --record     # re-record the baseline
#   bash scripts/check-perf-regression.sh --self-test  # prove the guard catches
#
# Exit codes: 0 = within the threshold, 1 = a regression (or nothing compared),
# 2 = no verdict could be produced (no baseline, no criterion output, no
# reference bench, or a machine too busy to measure - the guard reads the
# reference bench three times back to back and refuses to report or record when
# those readings disagree).

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

python3 "$ROOT/scripts/check_perf_regression.py" "$@"
