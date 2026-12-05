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
#   2 — the agent_loop suite has no saved baseline (or only part of one); run
#       `cargo bench -p codemason-bench --bench agent_loop -- --save-baseline main`
#
# Wired into `pre-flight.sh` so CI catches regressions before they ship.

set -euo pipefail

THRESHOLD="${1:-10}"
if [[ "${1:-}" == "--threshold" ]]; then
    THRESHOLD="${2:-10}"
fi

CRITERION_DIR="target/criterion"
BASELINE_NAME="main"
BENCH_ARGS=(-p codemason-bench --bench agent_loop)

# Ask criterion for the benchmarks this suite runs instead of guessing from the
# filesystem: it names every id it was compiled with and exits without measuring
# (`--list`), so the guard reads only the agent_loop suite's own results. A
# criterion directory left behind by some other bench - a stale `calibration_*`
# from a removed bench, another crate's suite - says nothing about this one, and
# both the baseline test and the change scan below were once fooled by it: a
# stray `<other>/main` satisfied the baseline test (so the comparison panicked
# and the guard exited 1 where the contract says 2), and a stray stale
# `change/estimates.json` could fail pre-flight on a regression this run had not
# measured.
bench_list=""
if ! bench_list="$(cargo bench "${BENCH_ARGS[@]}" -- --list 2>/dev/null)"; then
    echo "check-bench-regression: could not list the agent_loop benchmarks" >&2
    exit 1
fi
# Each line is `<benchmark id>: benchmark`; the id is the path criterion uses
# under target/criterion (`as_directory_name()` pushes the whole slash-joined
# name at once).
mapfile -t bench_ids < <(printf '%s\n' "${bench_list}" | sed -n 's/^\(.*\): benchmark$/\1/p')

if [[ ${#bench_ids[@]} -eq 0 ]]; then
    echo "check-bench-regression: the agent_loop bench listed no benchmarks" >&2
    exit 1
fi

# A baseline is per benchmark, so a partially saved suite cannot be compared
# either: criterion panics on the first id that has none. Ask for a full save
# rather than reporting the panic as a regression.
missing_baseline=()
for bench_id in "${bench_ids[@]}"; do
    if [[ ! -d "${CRITERION_DIR}/${bench_id}/${BASELINE_NAME}" ]]; then
        missing_baseline+=("${bench_id}")
    fi
done
if [[ ${#missing_baseline[@]} -ne 0 ]]; then
    echo "check-bench-regression: no '${BASELINE_NAME}' baseline for ${#missing_baseline[@]} of ${#bench_ids[@]} agent_loop benchmark(s), first: ${missing_baseline[0]}" >&2
    echo "run: cargo bench ${BENCH_ARGS[*]} -- --save-baseline ${BASELINE_NAME}" >&2
    exit 2
fi

# Run the bench comparing against the saved baseline. Criterion writes one
# `<bench>/change/estimates.json` per benchmark when --baseline is used, holding
# the change statistics; `median.point_estimate` there is the fractional change
# (0.25 means +25%).
echo "check-bench-regression: running agent_loop bench vs baseline '${BASELINE_NAME}' (threshold ${THRESHOLD}%)"

if ! cargo bench "${BENCH_ARGS[@]}" -- --baseline "${BASELINE_NAME}" --warm-up-time 0.2 --measurement-time 1.0 2>/dev/null; then
    echo "check-bench-regression: bench run failed" >&2
    exit 1
fi

# Read the change report of each benchmark this run compared - the ids above,
# not a recursive scan: a stale report left by a bench that no longer exists (or
# a case removed from this one) would otherwise fail pre-flight on a regression
# nothing measured. A benchmark that produced no report at all did not compare,
# so it is an error rather than a silent pass.
# ANTIPAT-style note: this used to grep `change/change.txt`, a file criterion
# 0.8 never writes, so the guard passed no matter what the measurements said
# (deep-refactor audit IN-01).
regressed=0
checked=0
for bench_id in "${bench_ids[@]}"; do
    change_file="${CRITERION_DIR}/${bench_id}/change/estimates.json"
    if [[ ! -f "${change_file}" ]]; then
        echo "check-bench-regression: ${bench_id} produced no change report at ${change_file}" >&2
        exit 1
    fi
    checked=$((checked + 1))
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
            echo "check-bench-regression: ${bench_id} regressed by ${pct}% (>${THRESHOLD}%)" >&2
            regressed=1
        fi
    fi
done

if [[ "${regressed}" -ne 0 ]]; then
    echo "check-bench-regression: FAIL — at least one benchmark regressed past ${THRESHOLD}%" >&2
    exit 1
fi

echo "check-bench-regression: PASS — ${checked} benchmark(s) compared, none regressed past ${THRESHOLD}%"
exit 0