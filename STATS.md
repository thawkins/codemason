# Project Statistics

**Version:** 1.0.202

**Change history:** this file records project statistics only. Release notes,
per-version change summaries and the commits behind the figures below live in
[`CHANGELOG.md`](CHANGELOG.md); build, test and coverage timings are recorded in
[`docs/BUILDSTATS.md`](docs/BUILDSTATS.md).

## Project-wide Metrics

| Metric | Value |
|---|---|
| Total Rust lines | 1,338,605 (1,329,176 in `crates/` + 9,429 in root `src/`/`tests/`) |
| Total Rust files | 3,146 (3,108 under `crates/` + 38 in root `src/`/`tests/`) |
| Tests defined | 23,208 (`#[test]` / `#[tokio::test]` attributes across `crates/`, `src/`, and root `tests/`; the tree has no `#[rstest]`) |
| Test files | 1,756 consolidated `tests/test_*.rs` files (1,738 under the crate `tests/` trees + 18 in the root `tests/` tree), plus 124 `tests/inline/*` modules, 21 `tests/all.rs` roots and the shared support/prelude helpers (counted from `git ls-files` on the current tree) |
| Test binaries | 21 consolidated `[[test]] name = "all"` integration targets (one per crate, plus the root `codemason` package) plus the crate lib targets and the root bin |
| Tests executed | 24,054 run by `cargo nextest run --workspace --no-fail-fast` on 2027-01-02 in 1,371 s, all passed (31 more skipped, 10 of them the tests against a Kubernetes cluster); nextest counts every generated case, so the run is larger than the `#[test]` attribute count above |
| Line coverage | 87.32% (181,353 of 207,677 instrumented lines; measured 2026-12-13, not re-measured this pass) |
| Benchmark files | 17 (+1 in `vendor/html2text`) |
| Tools registered | 159 in 22 families, and 3 more in the desktop app (`workflow_read`, `workflow_draft`, `workflow_propose`) (`mf_screenshot` engine-gated above the shown count); 152 at the `1.0.171` tree, +4 from the GitHub and GitLab review-thread pairs, +1 `trigger_add`, +2 the lazy-loading meta-tools `tool_search` and `load_tools` |
| Supported languages (code index) | 15+ (Rust, Python, TypeScript/JavaScript, Go, C/C++, Java, OpenSCAD, Terraform, CMake, Gradle, Maven) |
| Workspace crates | 20 crates in `crates/` plus the root `codemason` binary package (21 workspace members) |
| Specs on disk | 69 directories in `specs/` |
| Research output formats | 6 (`report`, `executive-summary`, `comparison-table`, `source-bibliography`, `imrad`, `newsletter`) |
| Documentation | 28 top-level how-tos (+ 51 generated PDFs), 23 files in `docs/howtos/tools/` (22 per-category tool how-tos + `INDEX.md`, + 46 generated PDFs), 83 files in `docs/howtos/slashcommands/` (command pages + `INDEX.md`, + 174 generated PDFs) |
| Authors | 1 |
| Version | 1.0.202 |

The registry stands at **156 tools across 21 families** at `1.0.191`: the GitHub
and GitLab review follow-through added four tools (`github_reply_review_thread`
and `github_resolve_review_thread`, `gitlab_reply_to_discussion` and
`gitlab_resolve_discussion`), taking `github` 11 -> 13 and `gitlab` 19 -> 21 on
top of the `autofix_status` / `autofix_add` pair that took the total from 150 to
152 (`system` 2 -> 3, `git` 18 -> 19). Earlier passes changed
tool *behaviour* rather than the registry (one `TaskStatus::is_terminal()`
predicate behind reaping, injection, kill refusal and both wait tools), and the
code-audit remediation only routed the eight parameterless tools through the
shared `no_parameters_schema()` helper. The crate count is now 18 plus the root
binary package: the TUI migration removed `codemason-tui` and added
`codemason-app-core` and `codemason-gui`, and the telemetry removal took
`codemason-telemetry` out.

The spec-repair pair (`6953c57c`, `9ed32bd8`) moves `crates/` from 801,292 to
803,408 lines (+2,116): `codemason-specs` +592 (`io.rs`, `manager.rs`,
`plan_parser.rs`, `spec.rs` and the new `test_spec_roundtrip` suite),
`codemason-tui` +1,151 (`slash.rs`, `event_handler.rs` and the extended
`test_slash_spec_deep` / `test_event_swarm_research_deep` suites) and
`codemason-agent` +17 (`spec_read.rs`), with the rest in `tests/all.rs` wiring.

The 1.0.165-1.0.166 passes move `crates/` from 760,840 to 801,292 lines (+40,452) and the
test tree from 1,211 to 1,253 files, most of it the `test_subagent_lifecycle_review`
modules in `codemason-agent` (8 cases) and `codemason-tui` (5 cases), the
`test_team_manager_binding` / `test_team_caller_roles` / `test_team_store_atomic_update`
/ `test_team_teammate_wake` suites, and the per-crate `tests/all.rs` rewiring that
moved every crate's test tree onto the consolidated target. `codemason-research` (+11,871 lines) is the largest single mover across the
1.0.161 -> 1.0.164 span, carrying the research diff deck (`deck.rs`,
`deck_enrich.rs`, `deck_pptx.rs`), its concept-grouped model stage and the
`imrad`/`newsletter` assembly; `codemason-tui` (+1,641) and `codemason-agent` (+3,331)
move by the deep-refactor fixes and their regression tests, and `codemason-types`
(+541) by `cli_out`, `url_validation` and `tool_args`.

The test-binary count is the headline effect of the consolidation rollout: the
tree holds 1,186 consolidated `test_*.rs` files plus 131 `tests/inline/*`
modules and 11 shared `support/` / prelude helpers, but each crate compiles
them into ONE `tests/all.rs` target (`autotests = false` +
`[[test]] name = "all"` + `#[path = "test_x.rs"] mod test_x;`), so a full run
links one integration binary per crate plus one for the root package
(`ls crates/*/tests/all.rs tests/all.rs`) instead of one per test file. Tests run under `cargo nextest`
(`.config/nextest.toml`); run one file by filter:
`cargo nextest run -p <crate> -E 'test(test_foo::)'`.

The registered-tool count is a live registry fact, not a constant: `cdmn run
--dry-run --json <prompt>` prints the per-family breakdown, and 22 families
currently sum to
159 (`file: 27`, `team: 20`, `gitlab: 21`, `git: 19`, `github: 13`,
`codeindex: 10`, `none: 10`, `web: 5`, `scheduled: 5`, `spec: 5`, `agent: 5`,
`task: 4`, `bash: 3`, `system: 3`, `plan: 2`, and one each for `model`,
`network`, `shell`, `skill`, `storage`, `ask_user`, `trigger`). `team_task_cancel` is
what moved `team` 19 -> 20; the `agent` family reads 5 because `team_wait` is
classified `agent:spawn` (it always was), and `none` reads 10 because
`list_agents` moved to `agent:read` and the two lazy-loading meta-tools
(`tool_search`, `load_tools`) register there; `trigger_add` opened the `trigger`
family at `1.0.193`. `mf_screenshot` joins the registry only
when a drivable headless browser resolves on `PATH`, which is why the advertised
total is 159 rather than 160. MCP bridge tools are per-server and are not part
of the total; they are reported under the `mcp` section of the same output.

---

## Breakdown by Crate

The project is organised as a Cargo workspace of 19 crates plus the root
`codemason` binary package. The table below
shows the file count, line count, and test-file count for each crate (including
`src/`, `tests/`, `benches/`, and `examples/` directories where present, with
`target/` pruned).

| Crate | Rust files | Rust lines | Test files |
|---|---|---|---|
| `codemason-agent` | 633 | 282,604 | 360 |
| `codemason-app-core` | 550 | 283,705 | 379 |
| `codemason-bench` | 39 | 11,385 | 11 |
| `codemason-codeindex` | 87 | 26,100 | 54 |
| `codemason-config` | 97 | 24,143 | 66 |
| `codemason-connectors` | 46 | 20,609 | 21 |
| `codemason-gui` | 396 | 191,370 | 198 |
| `codemason-llm` | 112 | 48,079 | 50 |
| `codemason-plugins` | 69 | 25,099 | 39 |
| `codemason-research` | 300 | 134,508 | 125 |
| `codemason-server` | 31 | 17,872 | 16 |
| `codemason-specs` | 55 | 24,657 | 31 |
| `codemason-storage` | 92 | 36,635 | 78 |
| `codemason-surface` | 23 | 2,970 | 9 |
| `codemason-tools-core` | 78 | 23,410 | 37 |
| `codemason-tools-extended` | 176 | 72,414 | 87 |
| `codemason-tools-vcs` | 87 | 23,840 | 40 |
| `codemason-types` | 87 | 17,945 | 51 |
| `codemason-workflow` | 20 | 8,075 | 9 |
| **Total** | **2,978** | **1,275,420** | **1,661** |

The root package adds 36 files and 13,777 lines in `src/` and `tests/`, for
3,014 files and 1,289,197 lines workspace-wide. These figures are counted from
the tracked tree (`git ls-files`, `*.rs` only, so `target/` and anything
untracked is excluded by construction - note that
`crates/codemason-tools-core/target/` exists and would otherwise make that
crate read as far larger). The 1.0.200 -> 1.0.201
pass was +2 crate files and +1,779 crate lines, most of it `codemason-agent`
(+1,148 lines) and `codemason-app-core` (+398). The 1.0.199 -> 1.0.200
pass was +13 crate files and +6,283 crate lines, most of it `codemason-agent`
(+3,116 lines), `codemason-app-core` (+1,583) and `codemason-storage` (+789). The 1.0.198 -> 1.0.199
pass was +21 crate files and +13,430 crate lines, most of it `codemason-gui`
(+4,575 lines), `codemason-app-core` (+4,428) and `codemason-agent` (+2,515). The 1.0.197 -> 1.0.198
pass was +80 crate files and +52,631 crate lines, most of it `codemason-app-core`
(+32 files, +21,783 lines), `codemason-gui` (+36, +21,250) and `codemason-agent`
(+8, +6,176). The 1.0.196 -> 1.0.197
pass was +283 crate files and +180,567 crate lines, most of it `codemason-gui`
(+79 files, +53,721 lines), `codemason-research` (+71, +42,046),
`codemason-agent` (+57, +31,766) and `codemason-app-core` (+41, +30,890), with
the new `codemason-workflow` crate (16 files, 5,962 lines). The 1.0.195 -> 1.0.196 pass was +177 crate lines and no
new files (`codemason-app-core` +115: the lazy status
reported before a session's first request and its tests; `codemason-agent`
+62: `display_adopted_set` and the shared epoch inputs). The 1.0.194 -> 1.0.195
pass was +1 crate file and +1,081 crate lines
(`codemason-app-core` +1 file, +702 lines: the
`test_codeindex_lazy_epoch` suite and the grouped Context tool items;
`codemason-gui` +212 lines: the Context group headings and the LAZY chip;
`codemason-agent` +167 lines: the code-index base bundle). The 1.0.193 -> 1.0.194
pass was +31 crate files and +16,221 crate lines, most of it
`codemason-agent` (+15 files, +8,328 lines: the lazy-load and tool-search
suites and `lazy_load.rs`), `codemason-app-core` (+8 files, +4,153 lines:
`tool_list_view.rs` and the tool-list and lazy-surface suites) and
`codemason-gui` (+5 files, +2,811 lines: the Dirs dialog, the trust-folder
confirm and the `/tools list` table), with `codemason-config` (+3 files, +929
lines: the lazy-load config) behind them. The earlier 1.0.190 -> 1.0.193 pass
was +103 crate files and +52,450 crate lines, most of it `codemason-agent`
(+25 files, +22,846 lines), `codemason-app-core` (+28 files, +10,941 lines:
the Reviews dialog, the review model pickers and the pre-send compaction
window resolution) and `codemason-gui` (+12 files, +5,430 lines), with
`codemason-research` (+17 files, +5,126 lines) and `codemason-specs` (+13
files, +2,770 lines) behind them; three crates shed code in the 1.0.191
dead-code pass: `codemason-types` (-961 lines), `codemason-codeindex`
(-730) and `codemason-tools-core` (-126).
`codemason-hyperresearch` appeared
in earlier revisions of this table; it was folded into `codemason-research` and
no longer exists as a directory, and `codemason-telemetry` was removed with the
OpenTelemetry export, which is why `crates/` holds 18 packages plus
the root binary package.

---

## Crate Size Distribution

```
codemason-app-core         ########## 283,705 lines (22.2%)
codemason-agent            ########## 282,604 lines (22.2%)
codemason-gui              ####### 191,370 lines (15.0%)
codemason-research         ##### 134,508 lines (10.5%)
codemason-tools-extended   ### 72,414 lines (5.7%)
codemason-llm              ## 48,079 lines (3.8%)
codemason-storage          # 36,635 lines (2.9%)
codemason-codeindex        # 26,100 lines (2.0%)
codemason-plugins          # 25,099 lines (2.0%)
codemason-specs            # 24,657 lines (1.9%)
codemason-config           # 24,143 lines (1.9%)
codemason-tools-vcs        # 23,840 lines (1.9%)
codemason-tools-core       # 23,410 lines (1.8%)
codemason-connectors       # 20,609 lines (1.6%)
codemason-types            # 17,945 lines (1.4%)
codemason-server           # 17,872 lines (1.4%)
codemason-bench             11,385 lines (0.9%)
codemason-workflow          8,075 lines (0.6%)
codemason-surface           2,970 lines (0.2%)
```

---

## Test Distribution

| Crate | Test Files | Approx. Tests |
|-------|-----------:|--------------:|
| `codemason-app-core` | 379 | 5,311 |
| `codemason-agent` | 360 | 4,349 |
| `codemason-gui` | 198 | 2,683 |
| `codemason-research` | 125 | 2,351 |
| `codemason-tools-extended` | 87 | 2,031 |
| `codemason-specs` | 31 | 792 |
| `codemason-llm` | 50 | 781 |
| `codemason-tools-vcs` | 40 | 590 |
| `codemason-storage` | 78 | 558 |
| `codemason-config` | 66 | 541 |
| `codemason-plugins` | 39 | 526 |
| `codemason-codeindex` | 54 | 475 |
| `codemason-types` | 51 | 476 |
| `codemason-tools-core` | 37 | 465 |
| `codemason-connectors` | 21 | 389 |
| `codemason-server` | 16 | 315 |
| `codemason-bench` | 11 | 157 |
| `codemason-workflow` | 9 | 163 |
| `codemason-surface` | 9 | 74 |
| **Total** | **1,661** | **23,027** |

The per-crate test attributes above are counted directly from the tree
(`#[test]` / `#[tokio::test]` attributes, including `flavor = ...` variants; the
tree has no `#[rstest]`) and include both the external `tests/` suites
(included as child modules of each crate's single `tests/all.rs` target) and the
inline `#[cfg(test)]` modules in library sources (`crates/` totals 23,027, the root
`src/`+`tests/` tree adds 164, for 23,191 workspace-wide).

The runner and the static count differ by what a host compiles: `cargo nextest
list --workspace` enumerates **18,931** tests on 2026-12-22, the 2026-12-13
`--no-fail-fast` `cargo test --workspace --all-targets` run executed **17,617**
across 40 reporting targets (17,598 passing, 3 failing, 16 ignored), and the
attribute scan counts 19,084 workspace-wide (the root `codemason` package's 125
attributes and 11 test files are outside the crate table above). The gap
between the attribute scan and the nextest listing is tests the default build
does not compile (the 2026-12-22 listing is from Windows, which leaves out every
Unix-only test): 9 behind the `acp-server` feature
(`tests/test_acp_server.rs` is `#![cfg(feature = "acp-server")]`) and the rest
under a `target_os`/`unix` gate in sources this host does compile, less any
macro- and `include!`-generated tests `codemason-tools-core` contributes that no
attribute scan can see.
Neither figure is a defect; use 18,931 when quoting what nextest runs, 19,084
when quoting what is written, and 17,617 for the 2026-12-13 single-process
`cargo test` run [`docs/BUILDSTATS.md`](docs/BUILDSTATS.md) measured.

The three failures are **not** product defects and are not a regression in
behaviour: they appear only in the single-process shape of `cargo test`, where
every child module of a crate's `tests/all.rs` shares one process, and all
three pass under `cargo nextest`, which gives each test its own process (that
is what CI runs). [`docs/BUILDSTATS.md`](docs/BUILDSTATS.md) names them and
records the fix already applied to a fourth:
`test_project_base_model_seeds_each_new_session_and_model_stays_per_session`
(now pinned to `crate::global_env_lock()`, `634a9ef6`),
`test_run_counters_count_every_llm_request_and_fetched_byte`
(`crates/codemason-research`) and two parse-counter cases in
`crates/codemason-gui/tests/test_research_menu_gui.rs`.

At 1.0.178 the runner counted
16,228; the difference from today's 18,931 is the releases since then - the
1.0.179 to 1.0.185 additions (23 in 1.0.181 and the telemetry, spec and
code-audit suites below) plus this cycle's 688, the largest single group being
the bound-dialog-field work and the plan, question and Cleanup cards in
`codemason-gui` (+214 tests) and the provider-reported compaction accounting in
`codemason-agent` (+146). The telemetry review extends five suites: `test_telemetry_slash`
(+109 lines: the `on|off|logs|setup|counters|help` replies and the
merge-on-save behaviour), `test_subsystem_reconfigure` (+30, the retire/join
and cache-rebuild cases), `test_export_health` (+30, generation isolation
between a retired and a live pipeline), `test_telemetry_config` (+15, the
chained endpoint validation) and `test_input_deep2` (+39, the
protocol/port-swap and setup-merge cases). The spec repair adds
`test_spec_roundtrip` (round-trip and frontmatter cases in `codemason-specs`) and
extends `test_slash_spec_deep`, `test_event_swarm_research_deep`, `test_manager`,
`test_spec_impl` and the inline `plan_parser`, `impl_runner` and `manager`
modules. The code-audit
remediation pass adds `test_vault_id` (note-id path traversal), `test_untrusted_fence`
(fence-escape resistance), `test_permission_prompt` (timeout, forged approval,
`Always` grant, `--yes`), `test_read_only_permission_categories` (read/write
classification over the live registry), `test_security_analyzer_request` (the
analyzer's bounded request shape) and `test_mcp_type_default` (the `stdio`
default from both ends). The
v1.0.137 test-coverage campaign added 170 new external test files (roughly 80 in
`codemason-agent` plus suites across 12 further crates) and a set of inline test
files, moving 13 of the 19 crates past 85% line coverage; the follow-up
`codemason-tui` deep-coverage work adds 17 more files (642 tests, ~16.1k lines) on
top of the phase-1 TUI suites, and the `agentui` line adds about 20
more TUI suites (roughly 900 tests) plus the suspension, write-target, and
recovery suites in `codemason-agent` and `codemason-config`. The keyboard-first rework
added the `test_agents_teams_cursor` (17 cases) and `test_output_view_footer`
suites and rewrote the window, hit-rect, keyboard-control, row-action, and wheel
suites around the block cursor; the setup-dialog chrome work adds
`test_setup_dialog_chrome` (14 cases) and `test_setup_selector_scroll` (7 cases),
and the connector-catalogue rebuild grows `test_connector_catalogue_*` to 54
cases across the panel, mouse and acceptance suites.

[`docs/BUILDSTATS.md`](docs/BUILDSTATS.md) records that a full `cargo test --workspace --all-targets` run
executes **15,240 passed / 0 failed / 16 ignored** across 40 reporting test
targets (the 19 consolidated `tests/all.rs` integration targets, 18 crate
`src/lib.rs` targets, the 1 root `src/main.rs` target and the doc-test targets
`--all-targets` reports), measured on the 2026-11-02 1.0.161
tree against the v1.0.138 baseline of 13,862 passed; the 1.0.161 -> 1.0.164
span does not re-run the full count (`cargo check` is the gate for this pass).
Note this is the
single-process `cargo test` shape that exposed the three isolation defects the
same report documents; the CI runner uses `cargo nextest`, which runs every test
in its own process.

---

## Test Coverage

Measured with `cargo llvm-cov --workspace --all-targets --no-fail-fast` (line
coverage, test/bench/example sources excluded). Reproduce with:

```bash
cargo llvm-cov --workspace --all-targets --no-fail-fast \
  --json --output-path target/temp/cov-full.json
```

The figures below were **re-measured 2026-12-13** against the current working
tree ([`docs/BUILDSTATS.md`](docs/BUILDSTATS.md)), with `--ignore-filename-regex
'(^|/)(tests|benches|examples)/|target/'` so test, bench and example sources are
excluded from both numerator and denominator.

**Workspace line coverage: 69.8% -> 73.9% -> 86.58% -> 86.7% -> 87.32%** across
the campaign, the deep-coverage follow-up, the telemetry review and this
re-measurement. The instrumented line total is now 207,677, of which 181,353
are executed. The pre-campaign baseline was 158,446 instrumented lines,
110,596 executed, 47,850 missed. The prior v1.0.95 measurement was 68.9% line /
67.8% function, but it predated the `codemason-plugins`, `codemason-connectors`, and
`codemason-surface` crates, so the totals are not directly comparable.

The `2026-12-13` column is the current figure; it moves by tenths of a point
rather than points because the intervening releases added production code
(the research run card and List, the websearch dialogs, the Material ribbon and
dialog migration) alongside its tests, and because the telemetry crate - which
read 88.60% - is no longer part of the workspace.

| Crate | Baseline | After phase 1 | 2026-10-18 | 2026-11-01 | 2026-12-13 |
|---|---:|---:|---:|---:|---:|
| `codemason-types` | 82.2% | 96.3% | 96.24% | 96.22% | 94.91% |
| `codemason-gui` | — | — | — | — | 93.73% |
| `codemason-specs` | 88.1% | 88.1% | 90.11% | 90.18% | 93.14% |
| `codemason-config` | 75.4% | 90.5% | 92.21% | 91.14% | 92.27% |
| `codemason-storage` | 81.1% | 91.5% | 91.59% | 92.01% | 91.54% |
| `codemason-plugins` | 90.2% | 90.3% | 90.27% | 90.34% | 89.57% |
| `codemason-server` | 67.4% | 88.2% | 88.07% | 88.62% | 89.09% |
| `codemason-research` | 83.2% | 85.8% | 86.20% | 85.96% | 88.62% |
| `codemason-codeindex` | 83.0% | 88.8% | 89.31% | 89.32% | 87.84% |
| `codemason-tools-vcs` | 75.4% | 86.9% | 87.58% | 87.53% | 87.52% |
| `codemason-tools-core` | 73.2% | 85.7% | 86.99% | 87.09% | 87.17% |
| `codemason-surface` | 70.2% | 90.9% | 90.89% | 90.37% | 87.11% |
| `codemason-llm` | 70.4% | 86.1% | 86.11% | 87.33% | 86.68% |
| `codemason-app-core` | — | — | — | — | 86.55% |
| `codemason-agent` | 65.1% | 85.6% | 86.73% | 86.74% | 85.80% |
| `codemason-tools-extended` | 79.1% | 86.0% | 86.27% | 86.31% | 85.39% |
| `codemason-bench` | 75.2% | 86.0% | 86.01% | 86.01% | 85.03% |
| `codemason-connectors` | 85.9% | 85.9% | 86.74% | 86.46% | 84.53% |
| root bin (`src/`) | 31.3% | ~31% | 31.94% | 32.74% | 42.92% |
| **Workspace** | **69.8%** | **73.9%** | **86.58%** | **86.70%** | **87.32%** |

**16 of the 18 crates are above 85% line coverage**; the two below it are
`codemason-connectors` (84.53%) and the root binary (42.92%), the latter being
the CLI presentation surface, exercised through subprocess tests the profiler
does not see. The largest single gain remains
`codemason-tui` (75.14% -> 87.28% before it was removed with the TUI) from the
17 deep-coverage suites. `codemason-research` (+2.66 pts to 88.62%) and
`codemason-specs` (+2.96 pts to 93.14%) are the largest movers this cycle, both
from suites added alongside their features.

Notes:

- The workspace figure is the one measured 2026-12-13 and published in
  [`docs/BUILDSTATS.md`](docs/BUILDSTATS.md): 181,353 of 207,677 instrumented
  lines. Re-measure with the command above; `cargo llvm-cov` discards its JSON
export when the test command it wraps exits non-zero, so add
  `cargo llvm-cov report --json` over the profraw data in
  `target/llvm-cov-target` when the suite reports failures.
- `codemason-telemetry` and `codemason-tui` were removed (the OpenTelemetry
  export and the TUI respectively), so neither appears in the table; their last
  recorded figures were 88.60% and 87.28%.
- The campaign covers 15 of the 18 crates with new or expanded suites. Tests
  only: no production logic changed (three `pub(crate)` items in
  `codemason-tools-vcs` - `run_status`, `filter_log_text`, and the GitLab
  `make_client`/`detect_project`/`detect` helpers - were widened to `pub` so
  their helpers could be exercised directly).
- The workspace total folds in all 18 crates, including `codemason-plugins` (added
  v1.0.112), `codemason-connectors` (added v1.0.123), and `codemason-surface` (added
  v1.0.129) that the pre-v1.0.95 measurement predated.
- Line counts here are executable lines under LLVM profiling, which is smaller
  than the raw `wc -l` figures in the crate table above (declarations, blank
  and comment-only lines are not instrumented).
- The deep-coverage follow-up closed most of the TUI gap: the 17 suites drive
  `app/slash.rs`, `app/event_handler.rs`, `layout.rs`,
  `widgets/message_widget.rs` and `input.rs` through public entry points,
  lifting `codemason-tui` from 75.14% to 87.28%.
- The largest remaining gap is the agent session processor's live-LLM paths -
  the parts that require a real provider stream to exercise.
- Root binary sources (`src/cli.rs`, `src/main.rs`, `src/plugins.rs`,
  `src/connectors.rs`, `src/panic_hook.rs`) remain lightly covered (32.74%)
  because `cargo llvm-cov` does not drive the interactive TUI.
- `codemason-research` slipped 0.24 pts to 85.96% in the 2026-11-01 re-measurement
  even though it gained coverage: the dated-naming resolution helpers add
  branches (a `try_exists` fast path, a directory scan, an error arm) that the
  new tests reach but cannot exercise exhaustively, so both numerator and
  denominator grew, the latter slightly faster.

---

## Key Architecture Ratios

- Test-to-code ratio: ~1 test per 55 lines (23,191 tests / 1,275,420 crate lines)
- Largest crate: `codemason-app-core` (283,705 lines, 22.2%)
- Smallest crate: `codemason-surface` (2,970 lines, 0.2%)
- Median crate size: 24,657 lines (`codemason-specs`)
- Crates over 10k lines: 17 of 19
- Crates under 5k lines: 1 of 19 (`codemason-surface`)

Function definitions by crate (lexical lower bounds, 2026-10-21 tree):

```
codemason-tui             ############# 6,054 fns (22.8%)
codemason-agent           ########## 4,630 fns (17.4%)
codemason-tools-extended  ###### 2,956 fns (11.1%)
codemason-research        ##### 2,513 fns (9.4%)
codemason-codeindex       ## 1,130 fns (4.2%)
codemason-llm             ## 1,102 fns (4.1%)
codemason-tools-core      ## 1,001 fns (3.8%)
codemason-plugins         # 991 fns (3.7%)
codemason-specs           # 981 fns (3.7%)
codemason-tools-vcs       # 941 fns (3.5%)
codemason-connectors      # 907 fns (3.4%)
codemason-config          # 787 fns (3.0%)
codemason-types           # 590 fns (2.2%)
codemason-storage         # 585 fns (2.2%)
codemason-telemetry       # 550 fns (2.1%)
codemason-bench           # 412 fns (1.5%)
codemason-server          # 363 fns (1.4%)
codemason (root binary)   # 159 fns (0.6%)
codemason-surface         # 114 fns (0.4%)
```

Test share: 17,667 of 26,768 definitions (66%) live under `tests/`; the
most test-dominant crates by ratio are `codemason-tui` (82%), `codemason-tools-extended`
(73%) and `codemason-specs` (73%). These function counts, and the `codemason-tui`
rows in them, are a 2026-10-21 snapshot taken before that crate was removed; the
ratios are kept as history rather than re-derived.

---

_Generated 2027-01-02 (`v1.0.202`): the tables above are re-measured on this
tree - 3,146 tracked Rust files (3,108 in `crates/` plus 38 in the root `src/` and
`tests/`), 1,338,605 lines and 23,208 test attributes. The coverage figure
(87.32%) is the 2026-12-13 measurement recorded in
[`docs/BUILDSTATS.md`](docs/BUILDSTATS.md) and was not re-run for this pass.
`codemason-telemetry` is deleted, so `crates/` holds 20 packages plus the root
binary package. Build, test and coverage costs are recorded in
[`docs/BUILDSTATS.md`](docs/BUILDSTATS.md); what each release changed is in
[`CHANGELOG.md`](CHANGELOG.md)._
