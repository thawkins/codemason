# Build statistics

Measured on 2026-12-13 on `TimWorkFed01.local`
(Linux, btrfs on `/dev/nvme0n1p3`, mounted at `/home`).

- `cargo 1.100.1 (3acc79c0c 2026-11-05)`
- `rustc 1.100.1 (20ddd0171 2026-11-25)`
- `cargo-llvm-cov`, `jq`, `python3`

Disk figures are free-space deltas on the filesystem holding the repository,
probed with `df -Pk` immediately before and immediately after each step, with
nothing else inside that window. A negative delta is reported as space *freed*.

## Phase timings

| Step | Command | Time | Disk consumed | Disk free before | Disk free after |
|------|---------|------|---------------|------------------|-----------------|
| clean | `cargo clean` | 5s | freed 23.08 GiB | 804.56 GiB | 827.63 GiB |
| release | `cargo build --release --workspace` | 11m 22s | 2.26 GiB | 827.65 GiB | 825.40 GiB |
| debug | `cargo build --workspace` | 2m 26s | 2.86 GiB | 825.40 GiB | 822.53 GiB |
| tests | `cargo test --workspace --all-targets` | 8m 30s | 15.54 GiB | 822.52 GiB | 806.98 GiB |
| tests-rerun | `cargo test --workspace --all-targets` (after the isolation fix) | 6m 55s | 0.02 GiB | 793.24 GiB | 793.22 GiB |
| coverage | `cargo llvm-cov --workspace --all-targets` | 14m 56s | 17.16 GiB | 793.22 GiB | 776.07 GiB |

Both test rows and the coverage row exited non-zero; see
[Test totals](#test-totals) for what failed and why. The `tests-rerun` row is
cheap because the debug test binaries already existed — only the fix's crate
rebuilt.

`df` understates the artifact sizes on btrfs: the apparent size after the
coverage run was `target/debug` 27 GiB, `target/release` 4.2 GiB,
`target/llvm-cov-target` 21 GiB, `target` 52 GiB in total, against the 38.6 GiB
the `df` deltas account for. Treat the per-step deltas as *trend*, and `du` as
*size*.

The first `tests` row **did not run the whole workspace**: `cargo test` stops at
the first failing target, so it covered 7 test binaries (7,114 tests) before
aborting on `codemason-app-core`. The coverage step's underlying
`cargo test --no-fail-fast` is the only run that executed every target.

## Line coverage

`overall: 181353/207677 lines = 87.32%`

Method: `cargo llvm-cov --workspace --all-targets --no-fail-fast --json`, with
`--ignore-filename-regex '(^|/)(tests|benches|examples)/|target/'`, so test,
bench and example sources are excluded from both numerator and denominator.
`cargo llvm-cov` skips the export when the test command it wraps exits non-zero,
so the JSON was produced by a follow-up `cargo llvm-cov report --json` over the
profraw data the run left in `target/llvm-cov-target` (252 profile files); no
test was re-run for it.

Per-crate figures are summed from `.data[0].files` by the `crates/<name>/` path
prefix; everything else is the root binary, labelled `codemason(bin)`.

| Crate | Lines covered | Lines total | Coverage |
|-------|---------------|-------------|----------|
| codemason(bin) | 1371 | 3194 | 42.92% |
| codemason-agent | 35147 | 40964 | 85.80% |
| codemason-app-core | 41831 | 48330 | 86.55% |
| codemason-bench | 3618 | 4255 | 85.03% |
| codemason-codeindex | 7391 | 8414 | 87.84% |
| codemason-config | 2961 | 3209 | 92.27% |
| codemason-connectors | 3715 | 4395 | 84.53% |
| codemason-gui | 22528 | 24034 | 93.73% |
| codemason-llm | 6516 | 7517 | 86.68% |
| codemason-plugins | 4527 | 5054 | 89.57% |
| codemason-research | 18807 | 21221 | 88.62% |
| codemason-server | 3151 | 3537 | 89.09% |
| codemason-specs | 4070 | 4370 | 93.14% |
| codemason-storage | 5932 | 6480 | 91.54% |
| codemason-surface | 615 | 706 | 87.11% |
| codemason-tools-core | 4655 | 5340 | 87.17% |
| codemason-tools-extended | 8861 | 10377 | 85.39% |
| codemason-tools-vcs | 3589 | 4101 | 87.52% |
| codemason-types | 2068 | 2179 | 94.91% |

The root `codemason(bin)` entry is low by construction: `src/main.rs` and its
`cli*` siblings are the presentation surface, exercised through subprocess CLI
tests that run the built binary rather than calling into the library, so
llvm-cov sees little of their code as covered.

## Test totals

Full workspace, `cargo test --workspace --all-targets --no-fail-fast`
(the run underlying the coverage step):

```
40 test binaries: 17,598 passed, 3 failed, 16 ignored
```

The three failures are one-process global-state races, not product defects:

1. `codemason-gui` `test_research_menu_gui::test_research_view_prepares_the_report_once`
   — `assertion left == right failed: ten frames prepare the report once`
   (`tests/test_research_menu_gui.rs:1286`).
2. `codemason-gui` `test_research_menu_gui::test_research_repaint_work_stays_flat_over_100_frames`
   — `assertion left == right failed: 100 frames parse the report once`
   (`tests/test_research_menu_gui.rs:1767`).
3. `codemason-research` `test_run_counters::test_run_counters_count_every_llm_request_and_fetched_byte`
   — `assertion left == right failed: every LLM request is counted`,
   `left: 4, right: 1` (`tests/test_run_counters.rs:115`), because a sibling case
   in the same binary incremented the shared counter.

All three pass under `cargo nextest run -p codemason-gui -p codemason-agent
-E 'test(test_research_menu_gui::) + test(test_run_counters::)'` — 41/41 passed —
because nextest gives every test its own process. `cargo test` runs every child
module of a crate's `tests/all.rs` in **one** process on the default parallel
harness, so a process-global (a parse counter, a request counter, the cwd, a
config static) is shared between tests that were written assuming isolation.

`--all-targets` excludes doctests. CI does not run `cargo test --workspace`: it
runs `cargo nextest run --workspace --no-fail-fast` plus `cargo test
--workspace --doc` for the doctests (nextest does not run them), so the CI pass
count differs from this figure.

## Defects fixed during measurement

**`test_project_base_model` (3 cases, `codemason-app-core`).** The case
`test_project_base_model_seeds_each_new_session_and_model_stays_per_session`
failed in the measured run: a new session started on the focused session's model
(`openai/gpt-picked`) instead of the project base (`anthropic/claude-base`).
`support::make_app()` builds an `App` whose launch directory comes from
`App::new`'s `std::env::current_dir()`, a process global; 31 test files in the
crate call `set_current_dir`, and under one-process `cargo test` a sibling could
move it between the fixture's `set_base_model` and the `/session new` that reads
it back, so the session resolved to no project and was never seeded. The
assertion was correct; the test inherited a global it depends on instead of
pinning it. All three cases in the file that build an app now take
`crate::global_env_lock()` — the same lock the file's fourth case already took
for exactly this reason, and the one every cwd-mutating test in the crate holds
(`scripts/check-test-env-isolation.sh` passes). Verified: all four cases pass in
two full 3,812-test in-process runs and under nextest.

That fix is not a fix for the remaining races above. They are separate globals in
two other crates, they are not CI-blocking (CI runs nextest), and each needs its
own analysis; they are reported here rather than changed. Cases observed flaking
across repeated in-process runs, for a follow-up to start from:

- `codemason-app-core` `test_gcf_command::test_gcf_help_renders_usage_without_state_change`
  and `test_gcf_unknown_subcommand_rejected_without_state_change` — asserts on the
  process-global `codemason_config::gcf::is_enabled()` and on `Config::load()`.
- `codemason-app-core` `test_store_cache_open::refetch_does_not_repost_unchanged_warnings`
  — warning-repost count.
- `codemason-app-core` `test_memory_panel::test_save_memory_content_rewrites_the_memory_and_refreshes_the_panel`.
- the two `test_research_menu_gui` parse-count cases and the
  `test_run_counters` request-count case listed under [Test totals](#test-totals).

`cargo fmt --all --check` and `cargo clippy -p codemason-app-core --all-targets`
pass on the result.
