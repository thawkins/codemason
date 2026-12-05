#!/usr/bin/env bash
# PERFPLAN Milestone F-5: CI guard that fails when the `agent_loop` bench
# regresses by more than 10% versus the saved Criterion baseline.
#
# Usage:
#   scripts/check-bench-regression.sh [--threshold N]
#
# Options:
#   --threshold N   regression percentage that triggers failure (default: 10)
#
# Exit codes:
#   0 — no benchmark regressed by more than the threshold
#   1 — at least one benchmark regressed past the threshold (or bench failed)
#   2 — no saved baseline found (run `cargo bench ... -- --save-baseline main`)
#
# Wired into `pre-flight.sh` so CI catches regressions before they ship.

set -euo pipefail

THRESHOLD="${1:-10}"
if [[ "${1:-}" == "--threshold" ]]; then
    THRESHOLD="${2:-10}"
fi

CRITERION_DIR="target/criterion"
BASELINE_NAME="main"

# Criterion keeps a saved baseline at `<criterion>/<benchmark>/<baseline>` (or
# `<criterion>/<group>/<benchmark>/<baseline>` for a grouped bench), so a
# criterion directory left behind by some other bench says nothing about this
# one. Testing the directory alone reported "bench run failed" (exit 1, a hard
# failure in `pre-flight.sh`) on a tree whose only results were stale
# directories from an unrelated bench and where no `main` baseline had ever been
# saved - the state the exit-2 contract exists to describe.
baseline_dir="$(find "${CRITERION_DIR}" -mindepth 2 -maxdepth 3 -type d -name "${BASELINE_NAME}" -print -quit 2>/dev/null || true)"
if [[ -z "${baseline_dir}" ]]; then
    echo "check-bench-regression: no '${BASELINE_NAME}' baseline found under ${CRITERION_DIR}" >&2
    echo "run: cargo bench -p codemason-bench --bench agent_loop -- --save-baseline ${BASELINE_NAME}" >&2
    exit 2
fi

# Run the bench comparing against the saved baseline. Criterion writes one
# `<bench>/change/estimates.json` per benchmark when --baseline is used, holding
# the change statistics; `median.point_estimate` there is the fractional change
# (0.25 means +25%).
echo "check-bench-regression: running agent_loop bench vs baseline '${BASELINE_NAME}' (threshold ${THRESHOLD}%)"

if ! cargo bench -p codemason-bench --bench agent_loop -- --baseline "${BASELINE_NAME}" --warm-up-time 0.2 --measurement-time 1.0 2>/dev/null; then
    echo "check-bench-regression: bench run failed" >&2
    exit 1
fi

# Scan each benchmark's change report for a regression > threshold.
# ANTIPAT-style note: this used to grep `change/change.txt`, a file criterion
# 0.8 never writes, so the guard passed no matter what the measurements said
# (deep-refactor audit IN-01).
regressed=0
while IFS= read -r change_file; do
    bench_dir="$(dirname "${change_file}")"
    name="${bench_dir#"${CRITERION_DIR}"/}"
    name="${name%/change}"
    pct="$(python3 -c '
import json, sys

try:
    with open(sys.argv[1], encoding="utf-8") as handle:
        data = json.load(handle)
    change = float(data["median"]["point_estimate"]) * 100.0
except (OSError, ValueError, KeyError, TypeError):
    raise SystemExit(1)
print(f"{change:.2f}")
' "${change_file}" 2>/dev/null || true)"
    if [[ -n "${pct}" ]]; then
        if awk "BEGIN{exit !(${pct} > ${THRESHOLD})}"; then
            echo "check-bench-regression: ${name} regressed by ${pct}% (>${THRESHOLD}%)" >&2
            regressed=1
        fi
    fi
done < <(find "${CRITERION_DIR}" -type f -path "*/change/estimates.json" 2>/dev/null)

if [[ "${regressed}" -ne 0 ]]; then
    echo "check-bench-regression: FAIL — at least one benchmark regressed past ${THRESHOLD}%" >&2
    exit 1
fi

echo "check-bench-regression: PASS — no benchmark regressed past ${THRESHOLD}%"
exit 0