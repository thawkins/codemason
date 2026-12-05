#!/usr/bin/env python3
"""Criterion perf-regression guard (PERFPLAN PERF-078).

`scripts/check-bench-regression.sh` compared one bench pair against a Criterion
baseline that lives in `target/`, which is never checked in. A checkout with no
saved baseline therefore made that guard exit 2 (skip), so nothing gated a
performance regression: a 40% slowdown in the agent turn loop shipped green.

This guard compares *ratios* instead of times. Every tracked bench's median is
divided by the median of the fixed-work reference bench
(`codemason-bench/benches/calibration.rs`, `calibration_fnv_64k`), measured on
the same machine moments before, and the quotient is compared against
`bench-baselines/perf-baseline.json`, which is checked in. That makes the gate
portable: a slower CI runner or a throttled laptop lowers both medians, so the
ratio holds, while a change to codemason's own code moves one and not the other.

Usage:
    scripts/check-perf-regression.sh [--threshold N] [--strict]
    scripts/check-perf-regression.sh --record
    scripts/check-perf-regression.sh --self-test

Exit codes:
    0 - every tracked bench is within the threshold
    1 - at least one bench regressed past the threshold (or nothing was compared)
    2 - the guard could not produce a verdict: no baseline file, no criterion
         output, no reference bench, or a machine too busy for the reference
         bench to reproduce itself. CI treats this as a failure, because its
         runner is idle and the baseline is checked in; `pre-flight.sh` treats it
         as a skip, because a developer machine running a build cannot measure
"""

from __future__ import annotations

import argparse
import json
import platform
import shutil
import statistics
import subprocess
import sys
from pathlib import Path
from typing import Callable, Iterable, Mapping

#: Where criterion writes its report tree.
DEFAULT_CRITERION_DIR = Path("target/criterion")

#: The checked-in baseline the guard compares against.
DEFAULT_BASELINE = Path("bench-baselines/perf-baseline.json")

#: Regression percentage that fails the guard.
DEFAULT_THRESHOLD_PCT = 10.0

#: Bumped when the baseline file's shape changes.
BASELINE_VERSION = 1

#: The package and bench target that hold the reference measurement.
CALIBRATION = ("codemason-bench", "calibration")

#: The reference bench id inside that target. Must match `REFERENCE_ID` in
#: `crates/codemason-bench/benches/calibration.rs`. Neither id carries a `/`:
#: criterion 0.8.2 substitutes `_` for `/` in the directory it creates, so a
#: slash would put the source's id and the criterion path out of step.
REFERENCE_BENCH = "calibration_fnv_64k"

#: Criterion arguments that keep a run short enough for CI while still sampling
#: enough iterations for a stable median. `--noplot` skips the HTML report,
#: which would otherwise dominate the run time on a slow runner. Two seconds of
#: measurement per bench is deliberate: the shorter 1 s run used while this gate
#: was designed left single-draw medians that disagreed by up to 15% between
#: back-to-back runs on the recording machine, and that is the noise a 10%
#: threshold has to sit on top of.
CRITERION_ARGS = (
    "--warm-up-time",
    "0.5",
    "--measurement-time",
    "2.0",
    "--sample-size",
    "50",
    "--noplot",
)

#: How many consecutive reference readings the guard takes before it trusts the
#: machine enough to measure at all, and the spread (max/min) that still counts
#: as quiet. See [`assert_machine_quiet`].
STABILITY_SAMPLES = 3
STABILITY_LIMIT_PCT = 25.0

#: The benches under the gate: the hot paths PERF-079 added benches for, plus
#: `agent_loop`, which the older `check-bench-regression.sh` covered. Every
#: entry is (package, bench target); all of a target's benches are tracked.
#: `codemason-tui` ships no benches, so the UI cost the plan names is covered by
#: `codemason-app-core`'s markdown renderer instead.
TRACKED: tuple[tuple[str, str], ...] = (
    ("codemason-agent", "turn_loop"),
    ("codemason-agent", "m3_hot_paths"),
    ("codemason-agent", "agent_loop"),
    ("codemason-app-core", "bench_markdown"),
    ("codemason-codeindex", "bench_indexing"),
    ("codemason-research", "gather_log_bench"),
    ("codemason-server", "bench_sse"),
    ("codemason-storage", "activity_log_bench"),
)

#: Directories under a bench that hold a different statistic, not a bench.
_NON_BENCH_DIRS = frozenset({"base", "change", "new", "report"})

# A runner takes (package, target) and runs that bench target; the guard keeps
# it injectable so the self-test never needs to compile anything.
Runner = Callable[[str, str], None]


class GuardError(Exception):
    """A state in which the guard cannot produce a verdict (exit code 2)."""


def read_medians(criterion_dir: Path) -> dict[str, float]:
    """Return ``bench path -> median nanoseconds`` from a criterion tree.

    Criterion writes ``<bench>/new/estimates.json`` for the run just finished,
    where ``<bench>`` is one path component for a bare ``bench_function`` and
    several for a benchmark group (``<group>/<function>`` or
    ``<group>/<value>``). Whatever precedes ``new`` is the bench id; the
    sibling ``base``, ``change`` and ``report`` directories hold other
    statistics for the same bench and are skipped.
    """
    medians: dict[str, float] = {}
    if not criterion_dir.is_dir():
        return medians
    for estimates in criterion_dir.rglob("estimates.json"):
        if estimates.parent.name != "new":
            continue
        parts = estimates.relative_to(criterion_dir).parts[:-2]
        if not parts or any(part in _NON_BENCH_DIRS for part in parts):
            continue
        try:
            data = json.loads(estimates.read_text(encoding="utf-8"))
            median = float(data["median"]["point_estimate"])
        except (OSError, ValueError, KeyError, TypeError):
            continue
        medians["/".join(parts)] = median
    return medians


def bench_key(package: str, target: str, bench: str) -> str:
    """Return the baseline key for one bench: ``package::target::bench``.

    The package and target are part of the key because two crates may declare
    benches with the same id (``agent_loop`` exists in both `codemason-agent`
    and `codemason-bench`), and criterion's own directory names carry neither.
    """
    return f"{package}::{target}::{bench}"


def cargo_runner(criterion_dir: Path) -> Runner:
    """Return a runner that executes ``cargo bench`` for a target.

    The criterion tree is cleared first so the readings after the call describe
    this target alone: criterion appends to an existing tree, and a stale
    ``new/`` from the previous target would otherwise be attributed to this one.
    """

    def run(package: str, target: str) -> None:
        shutil.rmtree(criterion_dir, ignore_errors=True)
        command = [
            "cargo",
            "bench",
            "-p",
            package,
            "--bench",
            target,
            "--",
            *CRITERION_ARGS,
        ]
        completed = subprocess.run(command, check=False)  # noqa: S603 - fixed argv
        if completed.returncode != 0:
            raise GuardError(
                f"`{' '.join(command)}` failed with exit code {completed.returncode}"
            )

    return run


def measure_target(
    criterion_dir: Path, package: str, target: str, runner: Runner
) -> dict[str, float]:
    """Run one bench target and return its ``bench path -> median`` readings."""
    runner(package, target)
    return read_medians(criterion_dir)


def reference_reading(criterion_dir: Path, runner: Runner) -> float:
    """Run the calibration target and return the reference bench's median."""
    calibration = measure_target(criterion_dir, *CALIBRATION, runner)
    reference = calibration.get(REFERENCE_BENCH)
    if not reference:
        raise GuardError(
            f"the reference bench `{REFERENCE_BENCH}` did not run; "
            "cannot normalise the measurements"
        )
    return reference


def assert_machine_quiet(criterion_dir: Path, runner: Runner) -> float:
    """Return the reference's mean, or exit 2 if the machine is too busy.

    Criterion's medians describe the machine as much as the code: on a machine
    with another build running, two back-to-back runs of the *same* binary were
    measured 94% apart (median across 17 benches, worst 199%), which is larger
    than any regression the gate exists to catch. Recording a baseline from that
    state would poison every later run, and checking against one would report a
    regression that no commit caused, so both refuse to continue unless the
    reference bench reproduces itself.
    """
    readings = [
        reference_reading(criterion_dir, runner) for _ in range(STABILITY_SAMPLES)
    ]
    low, high = min(readings), max(readings)
    spread_pct = (high / low - 1.0) * 100.0 if low > 0.0 else float("inf")
    if spread_pct > STABILITY_LIMIT_PCT:
        readings_us = ", ".join(f"{reading / 1000.0:.1f}" for reading in readings)
        raise GuardError(
            "the machine is too busy to measure: the reference bench read "
            f"[{readings_us}] us back to back, a {spread_pct:.0f}% spread "
            f"(limit {STABILITY_LIMIT_PCT:.0f}%). Re-run on an idle machine; "
            "no verdict and no baseline is produced from this one"
        )
    return statistics.fmean(readings)


def collect(
    criterion_dir: Path, runner: Runner
) -> tuple[dict[str, dict[str, float]], float]:
    """Measure every tracked bench, normalised against the reference.

    Returns ``(rows, reference_ns)`` where each row is
    ``{"median_ns", "reference_ns", "ratio"}`` keyed by [`bench_key`].
    ``reference_ns`` is the mean of every reference reading taken.

    The reference is measured on *both sides* of each tracked target and the two
    readings are averaged, so the normaliser describes the machine while that
    target was measured. Measuring it once per target on one side is not enough:
    the target's own build runs between the two, and a build is minutes of saturating
    every core, so a single pre-build reading describes a cooler machine than the
    one the bench then runs on. On the machine this gate was recorded from, that
    gap alone moved the reference by 50%, which is larger than any regression the
    gate is meant to catch.
    """
    rows: dict[str, dict[str, float]] = {}
    readings: list[float] = []
    for package, target in TRACKED:
        before = reference_reading(criterion_dir, runner)
        medians = measure_target(criterion_dir, package, target, runner)
        if not medians:
            raise GuardError(f"{package}::{target} produced no criterion measurements")
        after = reference_reading(criterion_dir, runner)
        reference = (before + after) / 2.0
        readings.append(reference)
        for bench, median in sorted(medians.items()):
            rows[bench_key(package, target, bench)] = {
                "median_ns": median,
                "reference_ns": reference,
                "ratio": median / reference,
            }
    mean_reference = statistics.fmean(readings) if readings else 0.0
    return rows, mean_reference


def baseline_document(rows: Mapping[str, Mapping[str, float]]) -> dict[str, object]:
    """Build the JSON document written by ``--record``.

    Every stored row keeps the raw median for a human reading the file and the
    ratio the guard actually compares. The host is recorded for diagnostics
    only: it is not a gate condition, because the ratio is meant to be portable.
    """
    return {
        "version": BASELINE_VERSION,
        "reference": f"{CALIBRATION[0]}::{CALIBRATION[1]}::{REFERENCE_BENCH}",
        "threshold_pct": DEFAULT_THRESHOLD_PCT,
        "recorded_on": {
            "platform": platform.platform(),
            "machine": platform.machine(),
            "python": platform.python_version(),
        },
        "benches": {key: dict(row) for key, row in sorted(rows.items())},
    }


def load_baseline(path: Path) -> dict[str, dict[str, float]]:
    """Read the checked-in baseline's ``benches`` map, validating its shape."""
    try:
        document = json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError:
        raise GuardError(
            f"no baseline at {path}; record one with "
            "`scripts/check-perf-regression.sh --record`"
        ) from None
    except (OSError, ValueError) as error:
        raise GuardError(f"baseline {path} could not be read: {error}") from None
    if not isinstance(document, dict):
        raise GuardError(f"baseline {path} is not a JSON object")
    version = document.get("version")
    if version != BASELINE_VERSION:
        raise GuardError(
            f"baseline {path} has version {version!r}, expected {BASELINE_VERSION}"
        )
    benches = document.get("benches")
    if not isinstance(benches, dict) or not benches:
        raise GuardError(f"baseline {path} lists no benches")
    rows: dict[str, dict[str, float]] = {}
    for key, row in benches.items():
        if not isinstance(row, dict) or "ratio" not in row:
            raise GuardError(f"baseline {path} entry `{key}` has no ratio")
        ratio = float(row["ratio"])
        if ratio <= 0.0:
            raise GuardError(f"baseline {path} entry `{key}` has a non-positive ratio")
        rows[str(key)] = dict(row)
    return rows


def compare(
    baseline: Mapping[str, Mapping[str, float]],
    fresh: Mapping[str, Mapping[str, float]],
    threshold_pct: float,
) -> dict[str, list[tuple[str, float]]]:
    """Compare fresh ratios against the baseline.

    A bench's *ratio* change is what matters, not its absolute time: a run on a
    machine half as fast reports the same numbers for the bench and the
    reference, so it cancels. ``missing`` are baselined benches this run did not
    produce (a rename or a deleted bench); ``extra`` are benches the baseline
    does not know about yet, which only ``--record`` picks up.
    """
    result: dict[str, list[tuple[str, float]]] = {
        "regressions": [],
        "improvements": [],
        "missing": [],
        "extra": [],
    }
    for key, base in baseline.items():
        current = fresh.get(key)
        if current is None:
            result["missing"].append((key, 0.0))
            continue
        change_pct = (float(current["ratio"]) / float(base["ratio"]) - 1.0) * 100.0
        if change_pct > threshold_pct:
            result["regressions"].append((key, change_pct))
        elif change_pct < -threshold_pct:
            result["improvements"].append((key, change_pct))
    for key in fresh:
        if key not in baseline:
            result["extra"].append((key, 0.0))
    return result


def report(outcome: Mapping[str, list[tuple[str, float]]], compared: int) -> None:
    """Print the comparison, worst regression first."""
    regressions = sorted(outcome["regressions"], key=lambda row: -row[1])
    improvements = sorted(outcome["improvements"], key=lambda row: row[1])
    for key, change in regressions:
        print(f"check-perf-regression: {key} regressed by {change:.1f}%", file=sys.stderr)
    for key, change in improvements:
        print(f"check-perf-regression: {key} improved by {-change:.1f}%")
    for key, _ in outcome["missing"]:
        print(
            f"check-perf-regression: {key} is baselined but did not run "
            "(renamed or removed?)",
            file=sys.stderr,
        )
    for key, _ in outcome["extra"]:
        print(f"check-perf-regression: {key} is not baselined yet (run --record)")
    print(f"check-perf-regression: compared {compared} bench(es)")


def parse_args(argv: Iterable[str]) -> argparse.Namespace:
    """Parse the command line."""
    parser = argparse.ArgumentParser(
        description="Fail when a tracked criterion bench regresses against the "
        "checked-in ratio baseline.",
    )
    parser.add_argument(
        "--record",
        action="store_true",
        help="run the tracked benches and rewrite the baseline file",
    )
    parser.add_argument(
        "--threshold",
        type=float,
        default=None,
        help=f"regression percentage that fails (default: {DEFAULT_THRESHOLD_PCT})",
    )
    parser.add_argument(
        "--baseline",
        type=Path,
        default=DEFAULT_BASELINE,
        help=f"baseline file (default: {DEFAULT_BASELINE})",
    )
    parser.add_argument(
        "--criterion-dir",
        type=Path,
        default=DEFAULT_CRITERION_DIR,
        help=f"criterion output directory (default: {DEFAULT_CRITERION_DIR})",
    )
    parser.add_argument(
        "--strict",
        action="store_true",
        help="treat a baselined bench that did not run as a failure",
    )
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="check that the guard catches a regression it is meant to catch",
    )
    return parser.parse_args(list(argv))


def check(
    baseline_path: Path,
    criterion_dir: Path,
    threshold_pct: float,
    strict: bool,
    runner: Runner,
) -> int:
    """Run every tracked bench and return this guard's exit code."""
    baseline = load_baseline(baseline_path)
    assert_machine_quiet(criterion_dir, runner)
    fresh, _ = collect(criterion_dir, runner)
    outcome = compare(baseline, fresh, threshold_pct)
    compared = len(fresh) - len(outcome["extra"])
    report(outcome, compared)
    if compared == 0:
        print(
            "check-perf-regression: none of the baselined benches ran; the gate "
            "would be vacuous",
            file=sys.stderr,
        )
        return 1
    if outcome["regressions"]:
        print(
            f"check-perf-regression: FAIL - a bench regressed past {threshold_pct}%",
            file=sys.stderr,
        )
        return 1
    if strict and outcome["missing"]:
        print(
            "check-perf-regression: FAIL - `--strict` and a baselined bench did not run",
            file=sys.stderr,
        )
        return 1
    print(f"check-perf-regression: PASS - no bench regressed past {threshold_pct}%")
    return 0


def record(baseline_path: Path, criterion_dir: Path, runner: Runner) -> int:
    """Measure every tracked bench and write the baseline file."""
    assert_machine_quiet(criterion_dir, runner)
    rows, _ = collect(criterion_dir, runner)
    baseline_path.parent.mkdir(parents=True, exist_ok=True)
    baseline_path.write_text(
        json.dumps(baseline_document(rows), indent=2, sort_keys=False) + "\n",
        encoding="utf-8",
    )
    print(
        f"check-perf-regression: recorded {len(rows)} bench(es) to {baseline_path}"
    )
    return 0


def _write_estimate(root: Path, bench: str, median_ns: float) -> None:
    """Write a criterion-shaped ``<bench>/new/estimates.json`` for the self-test."""
    directory = root / bench / "new"
    directory.mkdir(parents=True, exist_ok=True)
    payload = {
        "mean": {"point_estimate": median_ns},
        "median": {"point_estimate": median_ns},
    }
    (directory / "estimates.json").write_text(json.dumps(payload), encoding="utf-8")


def _fixture_runner(
    root: Path,
    medians: Mapping[tuple[str, str], Mapping[str, float]],
    *,
    strict_tree: bool,
) -> Runner:
    """Build a runner that writes fabricated criterion output for the self-test."""

    def run(package: str, target: str) -> None:
        shutil.rmtree(root, ignore_errors=True)
        for bench, median in medians.get((package, target), {}).items():
            _write_estimate(root, bench, median)
        if strict_tree:
            # A stale sibling statistic must NOT be read as a bench.
            stale = root / "stale_group" / "change"
            stale.mkdir(parents=True, exist_ok=True)
            (stale / "estimates.json").write_text(
                json.dumps({"median": {"point_estimate": 1.0}}), encoding="utf-8"
            )

    return run


def _all_fixture_medians(
    reference_ns: float, scale: float, *, spike: str | None = None, spike_pct: float = 0.0
) -> dict[tuple[str, str], dict[str, float]]:
    """Every tracked target's benches at ``scale``, optionally one spiked."""
    medians: dict[tuple[str, str], dict[str, float]] = {
        CALIBRATION: {REFERENCE_BENCH: reference_ns}
    }
    for package, target in TRACKED:
        bench = f"{target}_bench"
        median = 1_000.0 * scale
        if spike == bench_key(package, target, bench):
            median *= 1.0 + spike_pct / 100.0
        medians[(package, target)] = {bench: median}
    return medians


def self_test() -> int:
    """Prove the guard fails on a regression and passes through machine speed."""
    root = Path("target/temp/perf-regression-selftest")
    baseline_path = root / "baseline.json"
    criterion_dir = root / "criterion"
    failures: list[str] = []

    def expect(name: str, actual: object, wanted: object) -> None:
        if actual != wanted:
            failures.append(f"{name}: got {actual!r}, wanted {wanted!r}")
        else:
            print(f"check-perf-regression: self-test ok - {name}")

    # 1. A run of the same tree records a baseline the guard then passes.
    base_runner = _fixture_runner(
        criterion_dir, _all_fixture_medians(10_000.0, 1.0), strict_tree=True
    )
    code = record(baseline_path, criterion_dir, base_runner)
    expect("record exits 0", code, 0)
    expect("record wrote the baseline", baseline_path.is_file(), True)
    if not baseline_path.is_file():
        return 1
    rows = load_baseline(baseline_path)
    expect("baseline covers every tracked bench", len(rows), len(TRACKED))
    expect("no stale statistic was recorded", any("stale" in key for key in rows), False)

    # 2. The same measurements pass, and a *uniform* slowdown passes too: that
    #    is the property the guard exists for, and the one a raw-time
    #    comparison would fail.
    steady = _fixture_runner(
        criterion_dir, _all_fixture_medians(10_000.0, 1.0), strict_tree=False
    )
    expect("steady run passes", check(baseline_path, criterion_dir, 10.0, False, steady), 0)
    slower = _fixture_runner(
        criterion_dir, _all_fixture_medians(25_000.0, 2.5), strict_tree=False
    )
    expect(
        "a uniformly slower machine still passes",
        check(baseline_path, criterion_dir, 10.0, False, slower),
        0,
    )

    # 3. One bench past the threshold fails, and names itself.
    spiked_key = bench_key("codemason-agent", "turn_loop", "turn_loop_bench")
    spiked = _fixture_runner(
        criterion_dir,
        _all_fixture_medians(10_000.0, 1.0, spike=spiked_key, spike_pct=25.0),
        strict_tree=False,
    )
    expect(
        "a 25% regression fails",
        check(baseline_path, criterion_dir, 10.0, False, spiked),
        1,
    )

    # 4. A change inside the threshold passes.
    inside = _fixture_runner(
        criterion_dir,
        _all_fixture_medians(10_000.0, 1.0, spike=spiked_key, spike_pct=5.0),
        strict_tree=False,
    )
    expect(
        "a 5% change passes",
        check(baseline_path, criterion_dir, 10.0, False, inside),
        0,
    )

    # 5. A baselined bench that no longer runs is reported; `--strict` fails it.
    partial = _all_fixture_medians(10_000.0, 1.0)
    partial[("codemason-agent", "turn_loop")] = {}
    partial_runner_target = _fixture_runner(criterion_dir, partial, strict_tree=False)

    def renamed_runner(package: str, target: str) -> None:
        if (package, target) == ("codemason-agent", "turn_loop"):
            shutil.rmtree(criterion_dir, ignore_errors=True)
            _write_estimate(criterion_dir, "another_bench", 1_000.0)
            return
        partial_runner_target(package, target)

    expect(
        "a renamed bench passes by default",
        check(baseline_path, criterion_dir, 10.0, False, renamed_runner),
        0,
    )
    expect(
        "a renamed bench fails under --strict",
        check(baseline_path, criterion_dir, 10.0, True, renamed_runner),
        1,
    )

    # 6. No baseline file is "not applicable", not a pass.
    missing = root / "absent.json"
    expect(
        "a missing baseline exits 2",
        _exit_of(
            lambda: check(missing, criterion_dir, 10.0, False, steady),
        ),
        2,
    )

    # 7. A missing reference bench is "not applicable" too.
    no_reference = _all_fixture_medians(10_000.0, 1.0)
    no_reference[CALIBRATION] = {}
    expect(
        "a missing reference exits 2",
        _exit_of(
            lambda: check(
                baseline_path,
                criterion_dir,
                10.0,
                False,
                _fixture_runner(criterion_dir, no_reference, strict_tree=False),
            )
        ),
        2,
    )

    # 8. A machine too busy to measure produces no verdict instead of a
    #    regression report: the reference must reproduce itself across three
    #    back-to-back readings before anything is compared.
    noisy = iter([10_000.0, 30_000.0, 12_000.0])
    steady_medians = _all_fixture_medians(10_000.0, 1.0)

    def noisy_reference_runner(package: str, target: str) -> None:
        shutil.rmtree(criterion_dir, ignore_errors=True)
        if (package, target) == CALIBRATION:
            _write_estimate(criterion_dir, REFERENCE_BENCH, next(noisy, 30_000.0))
            return
        for bench, median in steady_medians.get((package, target), {}).items():
            _write_estimate(criterion_dir, bench, median)

    expect(
        "a machine too busy to measure exits 2",
        _exit_of(
            lambda: check(
                baseline_path, criterion_dir, 10.0, False, noisy_reference_runner
            )
        ),
        2,
    )

    shutil.rmtree(root, ignore_errors=True)
    if failures:
        for failure in failures:
            print(f"check-perf-regression: self-test FAILED - {failure}", file=sys.stderr)
        return 1
    print("check-perf-regression: self-test PASS")
    return 0


def _exit_of(call: Callable[[], int]) -> int:
    """Return the exit code of ``call``, mapping [`GuardError`] to 2."""
    try:
        return call()
    except GuardError:
        return 2


def main(argv: Iterable[str] | None = None) -> int:
    """Entry point."""
    args = parse_args(sys.argv[1:] if argv is None else argv)
    if args.self_test:
        return self_test()
    runner = cargo_runner(args.criterion_dir)
    try:
        if args.record:
            return record(args.baseline, args.criterion_dir, runner)
        threshold = args.threshold
        if threshold is None:
            threshold = DEFAULT_THRESHOLD_PCT
        return check(
            args.baseline, args.criterion_dir, threshold, args.strict, runner
        )
    except GuardError as error:
        print(f"check-perf-regression: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
