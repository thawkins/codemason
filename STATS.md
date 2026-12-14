# Project Statistics

**Version:** 1.0.190

> **Research gap analysis, Phases 1 to 4 (unreleased).** No crate is added or
> removed. Twelve commits close the seven most common gaps against five
> leading AI research tools (`docs/research-gap-analysis.md`): site filters,
> export, scheduled updates, Ask, plan review, collections and extraction
> tables, then the HTTP routes, Material `chip_input` / `editable_list`
> components and GUI pieces those phases deferred. 85 files changed,
> +12,305/-115 lines. A full `cargo nextest` run executed 17,766 tests: all
> pass except one sandbox timeout test, whose cause (a watchdog race under
> load) is fixed in its own commit with a test that fails on the old script.

> **Bug-hunt fixes: 38 defects in the agent, its backends and the LLM providers
> (unreleased).** No crate is added or removed. Four commits fix 4 high, 19
> medium and 14 low findings of a bug hunt over the nine highest-risk units
> (`codemason-agent` `session/`, `backend/`, `file_ops/`, `autofix.rs`;
> `codemason-llm` `providers/`), plus a stale-credential LLM client cache found
> while fixing them (`CachedLlmClient` in `session/processor.rs`). 38 files
> changed, +2,715/-241 lines; each fix has a test shown to fail without it, and
> the 3,805 tests of the two crates pass.

> **Build, test and coverage costs re-measured (unreleased, `d8d0e7fa`).** The
> five phases were re-run on cargo 1.100.1 / rustc 1.100.1: `cargo clean` 5 s,
> release build 11 m 22 s, debug build 2 m 26 s, the full test suite 8 m 30 s
> and the coverage run 14 m 56 s ([`docs/BUILDSTATS.md`](docs/BUILDSTATS.md)).
> Line coverage is **87.32%** (181,353 of 207,677 instrumented lines) over the
> 19 packages, up from 86.7%. A full `--no-fail-fast` run executes **17,598
> passing / 3 failing / 16 ignored** tests across 40 reporting targets, and the
> three failures are process-global races that exist only in the one-process
> `cargo test` shape; all three pass under `cargo nextest`, which is what CI
> runs. The tree is 2,446 tracked Rust files and 944,580 Rust lines, and the
> workspace is 18 crates plus the root `codemason` binary package.

> **Telemetry and profiling removed (unreleased).** The `codemason-telemetry`
> crate is deleted, so the workspace has one crate fewer, and `Cargo.lock` drops
> 13 packages (the crate plus opentelemetry, opentelemetry_sdk,
> opentelemetry-otlp, opentelemetry-http, opentelemetry-proto, tonic,
> tonic-prost, tonic-types, prost, prost-derive, prost-types and
> hyper-timeout). The agent-loop profiler, `/telemetry`, `/telemetry_panel`,
> `/profile`, `/perf`, `/actionloop` and the Profile pane go with it. 222 files
> changed, +279/-24,069 lines, in one commit; 17,599 workspace tests ran.

> **Research Phase 4: run card next steps, List management, a reorganised
> Create dialog, a status-bar chip, a richer report viewer and readable CLI
> progress (unreleased).** No crate is added or removed. R-30 to R-40b touch
> `codemason-research` (`CliEventLine`, `render_session_event_cli`,
> `render_session_event_human`, the `unarchive` verb), `codemason-app-core`
> (`research_menu::research_view_meta`, `ResearchViewFind`, the List's row
> actions and Ctrl+F/Enter/Esc routing in `viewer_key`), `codemason-gui`
> (`status_bar::research_chip`, the Create dialog's Advanced tabs, the
> viewer's outline and find bar) and `src/cli.rs` (`--json` on `create`,
> `continue` and `update`). 47 files changed, +3,768/-354 lines, across 10
> commits.

> **A research run writes only to its own card (unreleased).** No crate is
> added or removed. `crates/codemason-app-core/src/app/research.rs` drops every
> `From: /research <verb>` message a run wrote beside its card: the command
> line, result and failure of `create`/`continue`/`update`/`cluster`/`deck` are
> card lines, and a run refused before it starts is a failed card of its own
> (`refuse_research_run`, `note_refused_second_run`). `ResearchProgress` gains
> `invocation` and `note`, `DeckTracker` gains `notes`, and the web phase's
> per-engine counts in `crates/codemason-research/src/session.rs` are a markdown
> table that the card's log draws with the transcript's markdown renderer
> (`crates/codemason-gui/src/panels/research_widget.rs`). 17 source and test files changed across
> the three crates and their tests; 6,694 tests pass in them.

> **The research create dialog cannot be typed wrong, a research run reports on
> its own card, a GPU device error drops the frame, a stdio MCP server's stderr
> is captured, and the code-index watcher stops watching the ignored tree
> (unreleased).** No crate is added or removed. The **Create research** dialog's
> four closed-set options (Depth, Tier, Mode, Format) became Material dropdowns
> over exactly the values `/research create` accepts, opened on the value the run
> actually uses when the flag is not given (`Choice::default_value_in` in
> `crates/codemason-app-core/src/app/research_menu.rs`, which names the same
> fallbacks `build_session_config` applies rather than the enums' `#[default]`),
> with Format following the Mode above it because a competitive run produces a
> `comparison-table` unless a format is named
> (`crates/codemason-gui/src/dialogs/research_create.rs` +92); a field left on
> its own default writes nothing, so the option is left out exactly as a typed
> command does. A `/research` run now reports **only** on its progress card in the
> transcript of the session that started it, never on the window's status line,
> and `App::research_runs_launched` counts claims so the deferred "Finished" log
> entry no longer keys off a `[wait]` prefix. `crates/codemason-gui/src/gpu.rs`
> (new, +108) installs a wgpu error handler before the first frame, so an
> out-of-memory acquire logs one throttled line and the frame is dropped instead
> of the process dying in wgpu's default panic, and
> `crates/codemason-agent/src/mcp/mod.rs` (+133) pipes and drains a stdio
> server's stderr into the log at `debug` level, redacted line by line and with a
> capped buffer. `crates/codemason-codeindex/src/watcher.rs` (+303/-44) walks the
> tree once and registers one non-recursive watch per directory the index reads
> (41,396 -> 26,585 directories here, 14,530 of them under `target/`), so a build
> no longer logs thousands of `unable to remove watch descriptor from inotify`
> records. Measured on this tree with
> `git ls-files 'crates/**/*.rs' 'src/*.rs'`: **2,469** Rust files and
> **947,127** lines, of which **1,591** files holding **499,450** lines sit
> under a `tests/` directory, across **19** crates (17,224 test attributes).
> `cargo check --workspace` is clean and `cargo audit` reports no vulnerabilities
> (1,640 advisories, 1,031 crates; three warnings for yanked `serde`,
> `serde_core` and `serde_derive` 1.0.229). The dialog, the card and the watcher
> are documented in `README.md`, `SPEC.md` (§8.3, §11.5.1),
> `docs/howtos/research.md` and `docs/howtos/codeindex.md`; `CHANGELOG.md`
> carries one entry per commit.
>
> **A finished request can be landed and a session wrapped up from the window,
> and the Tasks and Memory panes became cards (unreleased).** No crate is added
> or removed. The ribbon's **Agent > Run** group gains **Wrap it** and, directly
> after it, **Merge it** (`MenuAction::Command(UiCommand::WrapIt | MergeIt)`;
> `crates/codemason-app-core/src/app/wrap_it.rs`, new, and `app/merge_it.rs`,
> new), both applied from housekeeping rather than the UI thread
> (`App::poll_wrap_it_result`, `App::poll_merge_it_result`) so a slow checkout or
> forge cannot freeze the window. **Merge it** merges through the path Auto-merge
> already uses, `codemason_agent::autofix::merge_request` (+322 in
> `autofix.rs`), which names the repository and host from the session's
> *binding* and sends the checked head commit as the forge's `sha` precondition;
> `github_merge_pr` / `gitlab_merge_mr` gain that optional `sha` for their own
> callers (`crates/codemason-tools-vcs/src/github/github_prs.rs` +320,
> `gitlab/gitlab_mrs.rs` +249). Both entries count a press that is still running
> as outstanding work (`Arc::strong_count` on the result slot, the rule
> `pending::slot_outstanding` states), so a second press cannot start a competing
> check. The Tasks and Memory panes draw through one shared card painter
> (`crates/codemason-gui/src/panels/item_card.rs`, new, +548;
> `material/card.rs` +31 for `CardLine`/`LineTone`), and a memory card carries its
> own context menu keyed by the memory's id rather than by its row, so a list
> refresh cannot hand an open `Delete` to the card that took the vacated place
> (`panels/memory.rs` +428). `crates/codemason-storage/src/storage.rs` (+639/-)
> moves structured memories onto a project scope (schema 19), so a session in its
> own worktree recalls what the project's other sessions stored; pinned by
> `tests/test_memory_project_migration.rs` (+373) and
> `test_memory_crud.rs` (270/-). Measured on this tree at `1.0.188` with
> `git ls-files 'crates/**/*.rs' 'src/*.rs'`: **2,421** Rust files and
> **1,837,200** lines, of which **1,549** files sit under a crate's `tests/`.
> (The counts quoted in the notes below were taken with `find crates src -name
> '*.rs'`, which also walks the git-ignored `crates/*/target/temp/` scratch tree
> and so overstates the file count; the tracked figures above are the ones to
> compare across releases.) The two ribbon entries and the card panes are
> documented in `README.md`, `QUICKSTART.md`, `GUI-QUICKSTART.md` and `SPEC.md`;
> `CHANGELOG.md` carries the entries. `cargo check` and `cargo audit` (1,627
> advisories, 1,031 crates, no vulnerabilities) are clean on this tree; the
> per-feature suites named above are the pins the changes were landed with.
>
> **The Cleanup dialog became a tickable tree, worked through a step at a time
> (unreleased).** No crate is added or removed. The dialog gains three tabs -
> **Worktrees**, **Swarm folders**, **Team folders**, each labelled with its
> count - and its worktree list is now built from git's own `worktree list`
> rather than from the session table, so a checkout no session on record
> mentions is listed too: `codemason-agent/src/project/worktree.rs` (+151) adds
> `list_worktrees` and `delete_branch`, `codemason-storage` adds
> `Storage::session_worktrees_all` beside the unused-set query (+79 in
> `project_store.rs`), and `crates/codemason-app-core/src/app/cleanup.rs` (+533)
> grows `App::cleanup_inventory` and `CleanupEntry::protection` beside the
> conservative `cleanup_entries` the prune paths keep using. A protected row is
> removed only when the tab's **Force** checkbox is ticked, which routes through
> `remove_worktree(.., force)` and `git worktree remove --force` while still
> refusing a path that is no longer a session worktree of its project. The pass
> itself no longer runs inside one frame: `App::cleanup_selected_with` is now a
> steppable `CleanupRun` (`App::cleanup_run` / `App::cleanup_run_step`), the
> shell removes one entry per frame behind a non-dismissable **Cleaning up**
> modal with a progress bar and `2 of 5`, and a **Cleanup complete** modal
> reports what the pass took off disk and what it kept and why
> (`crates/codemason-gui/src/dialogs/cleanup_progress.rs`, new, +330;
> `dialogs/cleanup.rs` +227/-, `shell.rs` +89). `material::checkbox` gains `Tone`
> and `checkbox_row_toned` for the two worktree colours, `dialogs/confirm.rs`
> the worktree-and-branch box, and the pins live in
> `tests/test_cleanup_dialog_gui.rs` (+459/-) and
> `tests/test_cleanup_command.rs` (+388/-). Measured on this tree at `1.0.188`
> with `find crates src -name '*.rs'`: **3,965** Rust files and **959,572**
> lines (tests included; 1,534 of those files sit under a crate's `tests/`).
> The per-crate tables in this file are not re-derived for this pass. The
> Cleanup dialog, the two modals and the Force rule are documented in
> `README.md`, `QUICKSTART.md` and `SPEC.md`; `CHANGELOG.md` carries the entries.
> Verified with `cargo nextest run` over the cleanup, template-dialog and
> material-dialog suites (60 tests), `cargo clippy -p codemason-app-core
> -p codemason-gui --all-targets` and `cargo fmt --check`.

> **The Auto-fix pane answers the keyboard, milestone 4 (unreleased).** No
> crate is added or removed: five commits change five `codemason-gui` sources
> and add one, `panels/keyboard_owner.rs` (+89). `material::button` gains
> `focusable_small_button` (+62) so **Check now** takes focus, `Enter` or
> `Space` and a ring; `panels::keyboard_owner` records which pane control is
> acting from the keyboard so `panels::prompt` routes that frame as
> `Focus::Widget` - without it the same `Enter` that opened a card also
> submitted the prompt's draft; `panels::autofix` opens the card's **Remove**
> menu on `Shift+F10` and gives a cut header value back on hover;
> `panels/messages.rs` makes a wake-up row focusable (`Sense::click()` in
> place of `Sense::CLICK`) and hands a cut headline to
> `material::feedback::plain_tooltip`; `panels/sessions.rs` records the
> session-card request rows. Four test files carry the pins
> (`test_autofix_panel_gui.rs` +178, `test_autofix_row.rs` +159,
> `test_material_button.rs` +29, `test_sessions_row_card.rs` +38). Measured on
> this branch at `1.0.188`: **925,617** Rust lines in **2,425** files (from
> **924,920** in **2,424**). `cargo nextest run -p codemason-agent
> -p codemason-storage -p codemason-app-core -p codemason-gui` passes
> **8,230** tests (1 skipped) and `cargo test --doc --workspace` **343**;
> `cargo clippy --workspace --all-targets`, `cargo fmt --all -- --check`, the
> nine `scripts/check-*` guards and `scripts/check-doc-links.py` are clean.
> README.md and QUICKSTART.md describe the keyboard access; SPEC.md is
> unchanged (no user-facing command or tool moved).

> **Auto-fix acts on the request it was told about, leads with its own guard
> rail, and the watcher runs in every front end (unreleased).** No crate is
> added or removed. Two feature commits, one lint fix and this documentation
> pass. `crates/codemason-agent/src/autofix.rs`
> (+804) grows the review-thread and check-suite reads, a fail-closed readiness
> gate over lists the poll could not finish, a per-poll review-thread request
> budget and per-binding backoff that honours the forge's own `Retry-After`;
> `crates/codemason-storage/src/storage.rs` (+263) holds the wake-up dedup per
> commit and reason, the merged/closed lifecycle notice and
> `prune_autofix_history`; `crates/codemason-types/src/event/mod.rs` gains
> `RequestIdentity`, which `Event::AutofixTrigger` now carries so a wake-up
> computed for a replaced binding is dropped (`App::autofix_binding_is`);
> `crates/codemason-tools-vcs/src/vcs_error.rs` (+63) classifies a forge failure
> and carries a typed `RateLimited { retry_after }`; `codemason-config` gains
> `storage.retention.autofix_days` (30) and `autofix_commits` (50), and
> `src/main.rs` starts `start_headless_autofix` beside every headless event
> subscription and prunes the Auto-fix tables on the pass that already prunes
> messages. Six binding defects are fixed with a test each, and the wake-up
> prompt now leads with Auto-fix's own guard rail - the request's title and
> branch, chosen by whoever can open a pull request, are quoted below it - and
> is bounded: each quoted item is cut at 2 KiB with a `... (cut)` marker on a
> character boundary, at most 20 items are quoted, the whole prompt is held to
> 16 KiB, and the items that did not fit are counted in one
> `- N more not quoted` line. The new
> `test_autofix_headless.rs` and the tests added to `test_autofix_watcher.rs`,
> `test_autofix.rs`, `test_autofix_dedup.rs` and `test_vcs_error_classifier.rs`
> lock the surfaces, and `docs/plans/autofixplan.md` is the plan the work
> follows. Measured on this branch merged with `origin/main` (PR #176, the
> `target/temp` test scratch space) at `1.0.188`: **924,920** Rust lines in
> **2,424** files, **17,422** test attributes across **1,354**
> `tests/test_*.rs` files behind 20 `tests/all.rs` roots, 19 workspace crates
> and 64 spec directories carrying a `SPEC.md`. The 16 extra files against the
> branch's own count are main's `tests/target_temp.rs` helpers, which carry no
> tests.
> `cargo nextest run --workspace --no-fail-fast` passes **17,230** tests (16
> skipped) and `cargo test --doc --workspace` **343**;
> `cargo clippy --workspace --all-targets`, `cargo fmt --check`,
> `scripts/check-doc-links.py` and the thirteen `scripts/check-*` guards are
> clean (`check-bench-regression.sh` stops for want of a criterion baseline in
> this tree, not on a regression).

> **Deep-refactor car D (unreleased).** No crate is added or removed. Four
> Auto-fix fixes: the attempt-cap pause is guarded by the binding
> (`Storage::pause_autofix_if_current`), the GitLab legacy `cannot_be_merged`
> verdict wakes a session, the toggles report a removed binding, and Auto-merge
> leaves the branch to a repository that deletes it. The badge and the watcher
> now share one conflict predicate per forge and one `github_list`; storage's
> four copies of the binding check are one helper. One new test file
> (`test_autofix_pause_guard.rs`) and two new watcher tests lock them.

> **Test scratch space under `target/temp` (unreleased).** No crate or public
> API is added or removed; only test code changes. 16 crates gain a
> `tests/target_temp.rs` helper (`test_temp_dir()`, `test_temp_root()`), wired
> into each `tests/all.rs`. About 1,050 `TempDir::new()` / `tempdir()` calls,
> 128 `std::env::temp_dir()` sites and 9 `NamedTempFile` sites move from `/tmp`
> to `target/temp`; the tests that need a directory outside any repository
> (git "not a repo", code-index scans, parent-folder lookups, sandbox escapes)
> keep the system temp dir with a comment. Of 17,188 tests, the last full run
> failed only the tests since exempted; those crates then re-ran clean, and
> `cargo clippy --workspace --all-targets` is clean. README.md, SPEC.md and
> QUICKSTART.md are unchanged (no user-facing behaviour moved).

> **Deep-refactor car C (unreleased).** No crate is added or removed. One
> shared user-answer deadline (`codemason_types::question::ANSWER_TIMEOUT`) now
> sets the question card and the askpass broker, and the tool watchdog keeps a
> call alive for `TOOL_QUESTION_WINDOW` past every question it raises (the
> 5000 s base is unchanged); a team hook's stdin write runs inside its timeout;
> and the sync and async git-context builders share one command list and
> formatter. Two new test files (`test_answer_deadline.rs`,
> `test_git_context_sync.rs`) and one new test in `test_hook_failure_ledger.rs`
> lock them.

> **Deep-refactor car B (unreleased).** No crate or public API is added or
> removed. Two panics on non-ASCII input are fixed: an NBSP-indented
> `old_string` in the edit cascade (`replace::indent_shift`) and a lone-quote
> `@"` include line in an instruction file (`parse_include_directive`). One new
> test file (`test_replace_non_ascii_indent.rs`) and one new test in
> `test_instruction_includes.rs` lock them.

> **Material follow-ups (unreleased).** No crate is added or removed.
> `b508f4d` adds two public functions in `codemason-gui`,
> `material::text_field::outlined_dense_field` (with `DENSE_HEIGHT`) and
> `material::feedback::circular_progress_sized`, and removes
> `dialogs::confirm::NO` in favour of `CANCEL`: one key-hint separator,
> `Cancel` on every confirmation, a Material hex field in the theme editor and
> the Material spinner in the status bar. `366fc03` shortens the confirm hints
> to one line. Three tests are added (the dense field's height, editing and
> error outline; the sized spinner's size and 60 ms frame). `e468c10` fixes two
> clippy 1.97 `duration_suboptimal_units` warnings in `codemason-app-core`
> tests. `codemason-gui`: 968 tests pass. README.md is unchanged; SPEC.md,
> QUICKSTART.md, GUI-QUICKSTART.md and CHANGELOG.md describe the change.

> **Material consistency pass over the GUI dialogs (unreleased).** No crate is
> added or removed. `1209cd8` adds one public function,
> `material::dialog::dialog_error`, and changes eight dialogs, the store rail
> headings, the confirm action row, the Output view footer and the sessions
> row highlight in `codemason-gui`; three tests are added (the filled button
> follows the selection, shared error text, the Output view's Close at its
> foot), each shown to fail without its fix. `c162982` fixes the clippy 1.97
> `float_cmp` and `duration_suboptimal_units` warnings in eight GUI test files,
> the GUI test support and `codemason-server` without weakening any assertion.
> `codemason-gui`: 965 tests pass. README.md and QUICKSTART.md are unchanged
> (no command or setting moved); SPEC.md, GUI-QUICKSTART.md and CHANGELOG.md
> describe the change.

> **The root cause of the Ollama Cloud stalls (unreleased).** No crate, file or
> public API is added or removed. `2f623695` changes the wire encoders in
> `codemason-llm` only: native Ollama sends a step's text and tool calls as one
> assistant message and replays its reasoning as `thinking`
> (`OLLAMA_NATIVE.echo_reasoning` is now `true`), and OpenAI chat keeps a step's
> text beside its `tool_calls`. Three tests are added to
> `test_wire_encode_message.rs`; the replay and profile-table tests each have
> one assertion updated to the new contract. `codemason-llm`: 695 tests and 30 doc tests pass. README.md and
> QUICKSTART.md are unchanged (no user-facing command or setting moved); SPEC.md
> and CHANGELOG.md describe the change.

> **Deep-refactor audit 2026-12-05 and car A (unreleased).** No crate is added
> or removed. `docs/reports/deep-refactor-audit-2026-12-05.md` audits the 193
> commits since the previous train and plans a 14-car cleanup train. Car A fixes
> its four high defects: Auto-merge carried over to a newly bound request
> (`session_requests.automerge` now resets with the binding), an idle GitHub
> App's run-less check suite held "ready" back for ever
> (`autofix::IDLE_SUITE_GRACE`), `/team close` left teammates running
> (`TeamManager::stop_runtime`, called by `TeamManagers` on every unbind), and a
> parked `/swarm` worked in the focused session's project
> (`poll_background_sessions` runs in the parked session's directory). Two new
> test files (`test_automerge_rebind.rs`, `test_swarm_parked_session.rs`) and
> six new tests in existing files lock them. A separate commit pins the Cleanup
> tests' launch directory, which read a developer checkout's real
> `.codemason/teams`.

> **Documentation pass over the last ten commits (unreleased).** No crate, file
> or public API is added or removed; this is a documentation-only commit. The ten
> commits since `1.0.187` were all already described in `CHANGELOG.md` -
> `abf12ed0` (one `MenuAction` dispatch, `support::Scratch`), `eea2f951` (the
> scan, roster, reversed-range and dropped-selection fixes plus their
> deduplication), `94bb471e` (compaction on the provider-reported count),
> `d199dfbd` (bound dialog fields), `adb6a9d6` (the Cleanup dialog),
> `d6db4c0b` (the inline plan card), `1a937076` (a wake-up as one collapsed row),
> `2edc12b3` (the clicked-character caret), `ca870696` (the Spec menu) and
> `8d7e582a` (a wake-up ending its turn) - so this pass adds no changelog entry
> and instead closes the gaps the code reviews left in the prose: **README.md**
> now names **Agent > Cleanup** among the ribbon commands and says what it
> refuses, **GUI-QUICKSTART.md** carries a "Cleaning up unused folders" section
> and lists the **Maintenance** group in the **Agent** tab, and **QUICKSTART.md**
> points at the same sweep from its team close-out list. The figures below are a
> fresh measurement of the working tree at `1.0.187`: **893,421** Rust lines in
> **2,381** files (884,063 / 2,356 under `crates/`, 9,358 / 25 in the root
> package), **17,154** listed tests (17,158 `#[test]` / `#[tokio::test]`
> attributes, 16 skipped), 1,349 `tests/test_*.rs` files behind 20 `tests/all.rs`
> roots, 19 workspace crates plus the root binary, and 64 spec directories.
> `cargo check --workspace --all-targets` and `cargo audit` are clean; nothing
> else changed.

> **The ribbon dispatches each menu action once, and the test scratch fixture is
> shared (unreleased).** No crate is added or removed. A review pass found two
> leftovers from the review-fix commit. `Shell::run_ribbon_action` matched a
> `MenuAction` twice: an early match opened the six dialogs that need no runtime
> and returned, and a second, exhaustive match carried dialog arms that could
> never be reached, because the first match had already returned for every one of
> them - so the same six `dialogs::*::open` calls appeared twice. The duplication
> could not be removed by deleting arms, because the second match would then stop
> being exhaustive (E0004), which is what a reviewer's suggested one-arm deletion
> ran into; it is now a single match, the dialogs opening from egui memory and
> `Key` / `Command` / `SpecList` taking the runtime from `Shell::runtime()` and
> reporting a missing one at `debug` as before. That the dialogs still open
> *without* attached sources was the contract the restructure had to keep and had
> no test - every rig in the tree attaches sources - so
> `test_every_ribbon_dialog_entry_opens_without_sources` now clicks all six
> entries (About, Swarm, Cleanup, Template, Spec Create, Spec Implement) on a
> `Shell` built without `with_sources`; it fails, naming the entry, when one
> dialog's dispatch is moved behind the runtime gate. The second leftover was the
> GUI tests' scratch directory: the spec-menu and template-dialog files each built
> a `target/temp` path from `CARGO_MANIFEST_DIR` with a `process::id()` suffix,
> `remove_dir_all`'d it, `create_dir_all`'d it and removed it in `impl Drop` -
> three copies of the same lifecycle, and hand-named so two tests sharing a name
> would have shared a directory. `support::Scratch` owns it now on top of the
> existing `crate::scratch_tempdir`, so each instance gets its own `tempfile`
> directory and removal on drop, and each file keeps only its own layout (specs,
> or the `.codemason/templates` project); `Scratch::new`'s `name` is a caller-site
> label that no longer builds a path. `cargo nextest run -p codemason-gui` runs
> **951** tests (1 new), all passing; `cargo nextest run` passes **17,138** across
> the workspace. `cargo clippy --all-targets`, `cargo fmt --check`, `cargo audit`,
> `cargo deny check`, the supplementary `check-*` guards and every doc test are
> clean.

> **Review fixes across the dialog fields, the Cleanup dialog and the team
> teardown (unreleased).** No crate is added or removed. A `/simplify all` pass
> over the bound-dialog-field work and the Cleanup feature turned up four real
> defects beside the tidying, all of them in the same shape - a failure that
> nothing surfaced. The Cleanup dialog called an unreadable tree a clean one:
> every scan failure was dropped at `debug!`, so `App::cleanup_scan` now returns
> the entries *and* one line per group it could not read (also logged at `warn`)
> and the dialog draws them under `SCAN_INCOMPLETE`, withholding
> `NOTHING_TO_CLEAN`, because a destructive action must not be the one to guess
> that an empty list means an empty tree. `/team cleanup` guarded itself against
> the *cached* session view, so a teammate that was spawning, idle-with-a-claimed
> task or shutting down was invisible to it - it now runs the shared
> `cleanup_refusal` over the on-disk roster and marks the team `Disbanded` under
> `TeamStore::update`'s exclusive lock before `remove_dir_all`, which is what
> stops a spawn racing the removal. `Shell::run_cleanup` dropped the whole
> selection with one `debug!` line when no runtime was attached, so the dialog
> closed and nothing was reported; every ticked entry now comes back through
> `App::report_cleanup` as kept. And a right-to-left drag in the GitLab field set
> handed `String::replace_range` a reversed range, which panics - both
> `gitlab_remove_selection` and the paste path's duplicate in
> `app/models.rs` order the anchor and caret first. The rest is deduplication
> with a behaviour contract: `keys::press_after_edit` holds the one
> "a press after an edit waits" rule the prompt and a dialog both needed,
> `TeamStatus::accepts_new_work` holds the one "may this team take work" rule the
> spawn gate, the runtime bind and `team_is_live` asked three ways,
> `remove_unused_worktree` returns whether it removed a directory so callers stop
> testing the path ahead of it (its clean check also passes
> `--untracked-files=normal`, which beats a `status.showUntrackedFiles=no` config
> that made a worktree of new files read as clean), and the Cleanup re-checks
> gather the open-view directories and each project's unused-worktree list once
> per sweep instead of once per ticked row. `material::text_field` lost the
> surface the rework itself orphaned (`outlined_bound_secret_field`, three
> `BoundStyle` builders, a private `bound_field` wrapper and two
> `too_many_arguments` allows the workspace already grants). Four new cases in
> `test_gitlab_setup_unicode` pin the reversed-range fix - typing, `Backspace`,
> `Delete` and paste over a descending selection, plus the forward direction so
> ordering the ends fixes one without breaking the other; three of the four fail
> with the ordering removed, panicking in `replace_range`.
> `test_cleanup_dialog_does_not_call_a_failed_scan_unused` fails against the old
> dialog. Over `main`: 27 files changed, 735 insertions, 329 deletions, of which
> 24 are source or test files and 3 are `CHANGELOG.md`, `SPEC.md` and `STATS.md`.
> `cargo nextest run` passes **7,666** tests across the workspace - 950 in
> `codemason-gui`, 3,734 in `codemason-app-core` and 2,982 in `codemason-agent` -
> and `cargo clippy --all-targets`, `cargo fmt --check` and the security-unwrap,
> silent-error, inline-test, dead-code-reason and test-env-isolation guards are
> clean.

> **The dialog text fields are bound fields, and their key ordering is fixed
> (unreleased).** No crate is added or removed. The project **Properties**
> description, the **New session** name and branch, **Rename**, and all seven
> `/loop` setup fields are drawn as `material::text_field` bound fields rather
> than plain `TextEdit`s, so they share the prompt's click-and-drag selection,
> caret placement and `Ctrl+A`/`C`/`X`/`V` handling; a masked field still shows
> bullets. Three defects came out of that, all of them frame-ordering or stale
> state rather than policy (each fixed in `d5c1fcaa`): `bound_text` copied the
> editor's reported selection into the App's `(caret, selection)` on every frame,
> and an unfocused egui `TextEdit` never advances its stored cursor, so pasting
> `yz` into a box holding `x` gave `yzx` - the copy now happens only while
> `response.has_focus()`. Paste was separately dead, because egui turns `Ctrl+V`
> into an `Event::Paste` alone and `egui-winit` consumes the key press, so each of
> the four dialogs' `prepare` hooks is restored,
> guarded by `ctx.text_edit_focused()`. And a `Tab` that moved the App's focus
> was undone by the editor it left (`focus_led_by` takes the active field only
> from a *gained* focus and asks a still-focused editor to surrender), a
> `Text`/`Paste` that `Enter` settled in the same frame saved the value held
> before the edit (`defer_keys_after_edit` moves the settling press into the
> post-draw queue, leaving navigation in its frame position so a paste after a
> `Tab` still lands in the selected field), a collapsed `set_selection` left an
> anchor that deleted the next character typed, `project_properties::
> remove_selection` could hand `replace_range` a reversed range on a
> right-to-left drag (`replace_range` panics), and a reopened dialog restored
> the caret the last visit left behind instead of the binding's. A click on a
> Material value field also places the caret on the character it landed on: the
> provider dialog's fields report the hit through `ValuePress` and
> `dialogs::prepare` resolves it against `text_field::value_presses` before the
> key router runs, reading the press from the frame's events so a press and
> release delivered together count. Over `main`: 24 files changed, 1,360
> insertions, 416 deletions, of which 23 are source or test files and the rest is
> `CHANGELOG.md`; the new cases sit in `test_input_field_extra`,
> `test_dialogs_more`, `test_material_dialogs`,
> `test_provider_dialog_masking_gui` and `test_plugin_store_stores_report`.
> `cargo nextest run -p codemason-gui` runs **927** tests,
> `-p codemason-app-core` **3,708** and `-p codemason` **95**, all passing;
> `cargo clippy -D warnings`, `cargo fmt --check` and the security-unwrap,
> silent-error, inline-test, theme-literal, dead-code-reason, poison-lock,
> shared-guard, test-env-isolation, file-tool-containment, tool-rename and
> doc-link guards are clean, and `cargo test --doc` passes.

> **The plugin-store launch frame is deterministic (unreleased).** No crate is
> added or removed, and the only file changed is
> `crates/codemason-app-core/tests/test_plugin_store_stores_report.rs` (this
> entry covers `5b47e348`, kept separate from the feature above because it fixes
> a pre-existing failure). The file's two launch tests assert the browse panel is
> `Loading` after `/plugins codex` / `/plugins claude`, but
> `App::open_plugin_store_category` starts the store fetch on the runtime's
> blocking pool and polls it on the next line, so a descheduled launching thread
> let the in-memory `FixtureStoreFetcher` fill the cache and the launch frame
> read `Ready`. A live fetch cannot win that race, so it was an artefact of the
> fixture, and it reproduced only in the full suite (each file passed 40/40
> alone). `GatedFixtureFetcher` holds its index until a gate opens, so the fetch
> is genuinely in flight when the launch returns; `FetchGate` opens that gate on
> drop, because the runtime's drop waits for the blocking pool and a closed gate
> would stall the test into its timeout. `app_with_fixture_seam` now returns
> `(App, FetchGate)` and the five call sites keep the gate for their body. No
> assertion changed. Over `main`: 1 file changed, 72 insertions, 12 deletions.
> The full `codemason-app-core` suite that failed now passes (3,708/3,708) and
> this file passed 30 consecutive runs.

> **The session row card is the Material rich tooltip (unreleased).** No crate is
> added or removed. The Sessions pane's row card was a plain tooltip drawing the
> plain tooltip's `inverse_surface`/`inverse_on_surface` pair; it is now the
> Material **rich** tooltip, and its pull/merge requests are Material list items.
> `material::feedback::card_frame` is the rich container (`surface_container`,
> elevation 2, medium corners, a one point `outline_variant` edge, 16 by 12
> points of padding) with `card_divider` for the rule between a card's facts and
> its caller's rows, `CardInk` moves to `on_surface`/`on_surface_variant` (the
> roles checked against that surface), and `material::badge` gains `paint_badge`
> and `badge_size` so a state or a failure reason is drawn as a real M3 badge
> instead of a string. Each request row (`panels::sessions::request_entry`,
> `REQUEST_ENTRY_HEIGHT`) draws its state in a filled round container, the state
> again as a badge beside the repository and number, one `error_container` badge
> per reason it cannot land, its diff size in the theme's `diff_added`/`diff_removed`
> colours, and the `autorenew` icon instead of a painted eye; it draws the
> Material state layer on hover and press. A request's supporting line is
> laid out by `panels::sessions::supporting_line`, which reserves the repository
> and number's slot before placing the reasons: a second reason moves down a row
> rather than being dropped, and the number is never elided to make room, so a
> request that shows both reasons, its diff size and the Auto-fix icon still
> names every one of them (`REQUEST_ENTRY_HEIGHT` is 64 points for the second
> row). Over `main`: 9 files changed, 667 insertions, 187 deletions (2 of them
> new tests). `cargo nextest run -p codemason-gui` runs **886** tests, all
> passing; `cargo clippy -p codemason-gui --all-targets`, `cargo fmt --check` and
> the security-unwrap, silent-error, inline-test, theme-literal, dead-code-reason
> and doc-link guards are clean.

> **A click on the prompt places the caret (unreleased).** No crate is added or
> removed. `panels::prompt::prompt_ui` read the caret from
> `TextEditOutput::cursor_range`, which egui fills only on its keyboard-event
> path, so a pointer press (which moves `TextEditState::cursor` instead) wrote
> the pre-click index into `session.input_cursor` - or wrote nothing, leaving
> the old one - and the next frame's `push_app_cursor` pushed it back over the
> click. It now reads `output.state.cursor`, the state egui stores after the
> pointer interaction, the same one the right-click selection restore reads.
> Over `main`: 2 source files changed, 42 insertions, 1 deletion (1 new test).
> `cargo nextest run -p codemason-gui -E 'test(test_prompt::)'` runs **49**
> tests, all passing; `cargo clippy -p codemason-gui --all-targets`,
> `cargo fmt --check` and the security-unwrap, silent-error and inline-test
> guards are clean.

> **Empty replies after tool work no longer end the turn (unreleased).** No
> crate is added or removed. `session::stall_guard::is_stalled_turn` treats a
> reply with no text and no tool call after tool work as a stall (unless the
> turn was cancelled or content-filtered), so the loop sends its continue
> nudge instead of showing Ready. Over `main`: 6 files changed, 129
> insertions, 15 deletions. `cargo nextest run -p codemason-agent` runs
> **2,961** tests, all passing; `cargo clippy -D warnings`, `cargo fmt
> --check` and the security-unwrap, silent-error and env-isolation guards are
> clean.

> **Auto-fix review fixes and Auto-merge (unreleased).** No crate is added or
> removed. A review of the Auto-fix feature fixed: wake-up prompts expanded
> `@path`/`@url` references found in reviewer comments and CI logs (now sent
> verbatim through `MessageOrigin::Autofix`), an approving review's body woke
> the session, a wake-up arriving after `/autofix off` still ran, a failed CI
> read lost the whole request lookup and the badge missed `startup_failure`,
> a branch named like a tag broke `autofix_add` and `/autofix bind`, the
> session menu turned a paused binding off instead of resuming it, stale
> status-bar summaries survived unbind, a side panel opened behind the Auto-fix
> tab, the Auto-fix and Context tabs scrolled the wrong way, bind and Auto-fix
> on were two writes, a renamed repository's own PR was missed, the base guess
> dropped refs and ran one process per remote branch, and Check now could
> queue a second scan. **Auto-merge** is new: a `session_requests.automerge`
> column, `Storage::set_session_automerge`, `autofix::merge_request`,
> `GitHubClient::delete`, the `Auto-merge: on/off` session-menu item and the
> card's `auto-merge on` fact. Over `main`: 51 files changed, 1,625 insertions,
> 146 deletions. `cargo nextest run` over codemason-storage, -tools-vcs,
> -agent, -app-core and -gui runs **8,494** tests, all passing; `cargo clippy`,
> `cargo fmt --check` and the silent-error, security-unwrap, env-isolation,
> poison-lock, inline-test, VCS-duplication, dead-code and doc-link guards are
> clean.

> **The progress line moves into the ribbon (unreleased).** No crate is added or
> removed. The turn's progress line - the spinner while a turn runs, then the
> status text or `Ready` - is drawn at the right end of the ribbon's tab strip
> instead of as the first field of the status bar. `panels::status_bar::status_line_ui`
> is the one place it is drawn (accessible name `Status`), `ribbon.rs` sizes its
> slot from `status_line_width` up to 40% of the strip (`STATUS_LINE_SHARE`) and
> elides a longer line, so the tabs keep the rest and the overflow button's rule
> is unchanged; `status_bar::summary` no longer draws a status of its own. A
> status line also stops announcing a change as it happens: session select,
> rename, pin/unpin, mark read/unread, section create/rename/delete/move,
> archive/unarchive, fork, delete, `/name`, resume, `/session new` scaffolding,
> the "opened in"/"opened <url>" lines and the agent, model, theme and backend
> switch messages are gone from it (each still reaches the transcript, the log,
> the sidebar or the window title), while refusals and failures stay and gain a
> `[warn]` prefix (`session:`, `theme not saved:`, `theme not reset:`,
> `backend: ... not saved`); `App::arm_status_expiry` never expires a `[warn]`
> line. Over `main`: 37 files changed, 297 insertions, 223 deletions; 1 test file
> assertion added (`test_status_line_is_in_the_ribbon_not_the_status_bar`), 2
> renamed (`test_agent_switch_announces_nothing_in_the_status_line`,
> `test_load_session_leaves_the_status_line_alone`) and 24 assertion updates
> across the app-core and gui suites. `cargo nextest run -p codemason-app-core`
> runs **3,654** tests and `codemason-gui` **881**, all passing;
> `cargo check --workspace --all-targets`, `cargo clippy`, `cargo fmt --check`
> and the silent-error, security-unwrap and doc-link guards are clean.

> **Auto-fix watches a request the agent creates (unreleased).** No crate is
> added or removed. `VcsAutofixConfig::default_on` defaults to `true`, so the
> request `github_create_pr`, `gitlab_create_mr`, `autofix_add` or a
> `gh pr create` / `glab mr create` in a `Bash` call binds is polled from the
> start; `vcs.autofix.default_on: false` restores binding-without-watching, and
> `Storage::bind_session_request` still keeps a session's own setting, so
> `/autofix off` survives a rebind. Four missed triggers are closed in
> `codemason-agent`'s `autofix.rs`: GitHub pull-request conversation comments
> (`/issues/{n}/comments`, deduped `discussion:<id>`), a `CHANGES_REQUESTED`
> review with an empty body, a GitHub workflow that failed to start
> (`startup_failure`, read from the check **suite** list - that conclusion is
> never recorded on a check run, which is what an earlier form of this change
> got wrong), and GitLab notes that are not resolvable. Over `main`: 11 files
> changed, 419 insertions, 61 deletions; 5 tests added (3 in
> `test_autofix_watcher`, 2 in `test_request_binding`) and the GitLab note
> case extended.
> `cargo nextest run -p codemason-agent -p codemason-tools-vcs -p
> codemason-config` runs **3,901** tests (1 skipped), all passing; `cargo fmt
> --check`, `cargo clippy` for the three crates with `--all-targets` and the
> unwrap, silent-error and doc-link guards are clean.

> **A collapsed thought shows a five-line preview (unreleased).** No crate is
> added or removed. A collapsed thought in the transcript now draws its first 5
> lines in place instead of holding the whole thought behind a closed `Thinking`
> row, and a longer one ends in a `more...` control that opens the whole thought
> in place; collapsing the row again (on the row, or with **Collapse all**)
> returns it to that preview. `THINKING_AUTO_OPEN_LINES` (3) is replaced by
> `THINKING_PREVIEW_LINES` (5) and `THINKING_MORE_LABEL`, the `disclosure` row's
> open state moves into `messages::row_open`/`messages::set_row_open` so the row
> and the `more...` control agree on it, and `thinking_lines_label` is exported
> for the row's count. Over `main`: 6 files changed, 200 insertions, 72
> deletions; 3 thinking tests in `test_activity_rows` replace 1, and 1 is
> extended. `cargo nextest run -p codemason-gui` runs **820** tests, all passing;
> `cargo fmt --check`, `cargo clippy -p codemason-gui --all-targets` and the
> unwrap, silent-error and inline-test guards are clean.

> **A thought past the result cap opens in full (unreleased).** No crate is
> added or removed. `message_blocks::part_block` applied
> `activity::truncate_result_lines` to every tool call, so a `think` call's
> lines reached the transcript as the header, 20 thought lines
> (`RESULT_PREVIEW_MAX_LINES`) and a `... N more lines` marker, and the rest was
> out of reach of both `more...` and `/thinking-display show`. Those lines are
> left uncut for a `think` call (resolved through
> `message_text::canonical_tool_name`, so a retired spelling is covered too) and
> every other tool keeps the cap. Over `main`: 9 files changed, 350 insertions,
> 85 deletions (this fix alone 5 files, 135 insertions, 13 deletions, with 2
> tests in `test_message_blocks` and 1 in `test_activity_rows`).
> `cargo nextest run -p codemason-app-core -p codemason-gui` runs **4,430**
> tests (16 skipped), all passing; each of the 3 new tests was confirmed to fail
> with the fix removed. `cargo fmt --check`,
> `cargo clippy -p codemason-app-core -p codemason-gui --all-targets` and the
> unwrap, silent-error and inline-test guards are clean.

> **Answered question card stays at the call (unreleased).** No crate is added
> or removed. `App::on_question_requested` sets `SessionView::force_new_message`
> when a question arrives, so the message carrying the `AskUserQuestion` call
> ends at the call and the anchored settled record is never left below the reply
> the model writes once the answer returns (FR-013, FR-005). Over `main`: 12
> files changed, 437 insertions, 5 deletions; one test file added
> (`test_question_anchor`, 4 tests) plus a rendered-geometry test in
> `codemason-gui`'s `test_question_settled`. `cargo nextest run -p
> codemason-app-core -p codemason-gui` runs **4,414** tests, all passing; the
> 4 anchor tests and the placement test were each confirmed to fail without the
> fix. `cargo fmt --check`, `cargo clippy --all-targets`, the unwrap,
> silent-error, inline-test, env-isolation and dead-code-reason guards and the
> doc-link check are clean.

> **Red pull-request badge for a request that cannot land (unreleased).** No
> crate is added or removed. A session row's request badge is drawn red
> (`PrState::Failing`, `palette.error`) once its newest request's CI failed or
> it conflicts with its target branch, with `Merged` (purple) still winning
> because a merge is terminal. The reason is stored per request as
> `codemason_storage::RequestProblem` on `session_request_history`
> (`ci_failed`, `merge_conflict`; schema 15), read by the history refresh from
> the forge response (`mergeable`/`mergeable_state`, GitLab `has_conflicts` /
> `detailed_merge_status` / `merge_status` and `head_pipeline`) plus the two
> GitHub check calls, and named in the row's tooltip as
> `cannot land: CI failed, merge conflict`. `RequestInfo::from_github` /
> `from_gitlab` are widened to `pub` so the parsing can be tested directly.
> Over `main`: 13 files changed, 1,036 insertions, 30 deletions; one test file
> added (`test_request_problems`, 9 tests). `cargo nextest run --workspace`
> runs **16,508** tests (16 skipped), all passing in 335 s; the GUI sidebar
> suite is **21** and the storage history suite **9**. `cargo fmt --check`,
> `cargo clippy --workspace --all-targets` and the unwrap, silent-error,
> poison-lock, env-isolation, theme-literal, inline-test and doc-link guards
> are clean.

> **Window commands run the App, not slash text (unreleased).** No crate is
> added or removed. A ribbon, quick access, menu or status-bar command names a
> `UiCommand` and calls `App::run_ui_command` instead of queuing a
> `/<command>` line, and the commands that need data hand it over as a value
> (`App::start_swarm`, `App::apply_template`, `App::add_project`, the
> connector/plugin uninstall methods). Over `main`: 24 files changed, 1,419
> insertions, 288 deletions; 2 source files and 2 test files added (the
> Template dialog and its tests, `app/ui_command.rs` and `test_ui_command.rs`).
> `codemason-app-core` runs **3,500** tests and the swarm, history, project,
> template and clipboard suites pass; `codemason-gui` runs **682**; clippy is
> clean for both crates with `--all-targets`, and so is `cargo fmt --check`.

> **Auto-fix panel (unreleased).** No crate is added or removed. app-core gains
> `autofix_panel.rs` (413 lines: the pure `autofix_view` over
> `Storage::autofix_bindings` and `WatcherHeartbeat`) and
> `App::set_autofix_panel_shown` / `App::refresh_autofix_panel` (a 2 s paced
> re-read from housekeeping); the GUI gains `panels/autofix.rs` (197 lines), the
> `PaneId::Autofix` pane and `Icon::Autofix` (`autorenew`, the font re-subset to
> 52 glyphs). app-core gains `test_autofix_panel` (12 tests); gui gains 3
> assertions across `test_dock`, `test_menu` and `test_panels`. Over `main`: 27
> files changed, 255 insertions, 36 deletions. `codemason-app-core` runs
> **3,508** tests and `codemason-gui` **679**, all passing; `cargo fmt --check`,
> `cargo check --workspace --all-targets` and clippy for the two crates are
> clean.

> **The queue delete cross leads its row (unreleased).** No crate, file or public
> item is added. `panels/queue.rs::queue_entry_row` swaps its right-laid
> `egui::Sides` row for one horizontal row, button first, and the two doc
> comments that described the button's place are corrected (+16/-22 lines);
> `test_prompt.rs` gains `test_queue_entry_delete_button_sits_before_its_own_entry`
> (+33). Over `main`: 2 files changed, 52 insertions, 22 deletions. `cargo nextest
> run -p codemason-gui -E 'test(test_prompt::)'` runs **42**, all passing;
> `cargo fmt --check` and `cargo clippy -p codemason-gui --all-targets` are clean.
> The new test was proved to fail against the previous layout (button at x=757,
> text at x=243).
>
> **Per-entry delete on the queued list (unreleased).** No crate or file is
> added. Each queued entry listed above the GUI prompt gains a delete button;
> `panels/queue.rs` gains `queue_entry_row` and `delete_entry_label` (+60/-13
> lines, `queue_ui`/`queue_list` take `&mut App`), and app-core gains
> `App::queue_remove_entry` (+11/-1) with `queue_show_delete_selected` reduced
> to a delegation. Over `main`: 10 files changed, 203 insertions, 20 deletions;
> 5 tests added. `cargo nextest run -p codemason-gui -p codemason-app-core`
> runs **4,178**, all passing in 104 s; `cargo fmt --check` is clean and
> `cargo clippy -p codemason-gui -p codemason-app-core --all-targets` reports
> only the three pre-existing `redundant_pub_crate` warnings CI already allows.

> **Activity indicator at the start of an agent row (unreleased).** No crate or
> file is added. The Sessions pane's row indicator moves to the start of the
> row (`push_controls` pushes it left, ahead of the indent and text), is drawn
> a fifth larger (`ACTIVITY_SCALE`) and turns in cyan (`palette.info`). Over
> `main`: 6 files changed, 59 insertions, 35 deletions; no new test, one GUI
> test extended. `codemason-gui` runs **677** tests, all passing;
> `cargo fmt --check`, `scripts/check-theme-literals.sh` and
> `cargo clippy -p codemason-gui --all-targets -- -D warnings` are clean.

> **Profiler samples no longer exported (unreleased).** No crate or file is
> added or removed. The agent-loop profiler stops sending
> `codemason.profile.duration` to the OpenTelemetry endpoint: 13 files changed,
> 30 insertions, 456 deletions; 7 export-only tests and one dev-dependency
> removed. The telemetry crate runs **357** tests, all passing; workspace clippy
> and the dead-code lint are clean.

> **Car 27 remainders (car 28, unreleased).** No crate is added or removed.
> `codemason-tools-core` gains `permission_paths` for `multi_edit`, `patch` and
> `apply_patch`; `codemason-agent` gains `extract_resources_from_input` and one
> test file (`test_permission_multi_path`, 5 tests). 202 agent test functions
> take the new shared telemetry lock. `cargo test -p codemason-agent --test all`
> runs **2,473**, all passing; tools-core **394**; workspace clippy and the
> dead-code lint are clean.

> **Edit success rate (unreleased).** No crate or file is added. The edit log
> (12,022 edits, 1,076 failures) drove two matcher changes in
> `codemason-tools-core`: `replace.rs` gains `indent_shift` (150 indent-lane
> misses) and `edit_common.rs` gains `exact_unique_anchors` (247 retried
> stale-file rejections). Over `main`: 11 files changed, 290 insertions, 25
> deletions; 5 tests added. The crate runs **487** tests, all passing;
> `cargo clippy --all-targets` is clean.

> **Second deep-refactor audit pass (car 27, unreleased).** No crate is added
> or removed. Over `main`: 38 files changed, 718 insertions, 327 deletions; 3
> test files added, 2 orphan test files deleted, `flate2`/`tar`/`zip` moved to
> dev-dependencies in plugins and connectors, and 2 unused gui dev-dependencies
> removed. The 10 affected crates run **10,703** tests, all passing;
> `cargo clippy --workspace --all-targets -- -D warnings` and the dead-code
> lint are clean.

> **Sessions pane row actions; Teams and Active agents panes removed
> (unreleased).** No crate is added or removed. Every agent row in the Sessions
> pane gains an activity indicator, a run/pause toggle and a Delete icon (with
> confirmations, cascade on leaders and a status tooltip); finished sub-agents
> and background shell tasks become Sessions rows. The crates gain 1 source
> file and lose 2 (`panels/teams.rs`, `panels/agents.rs`), a net **247** source
> lines; tests gain 3 files and lose 27 window-only ones (**54** test attributes
> added, **131** removed). Across the branch: 105 files changed, 5,399
> insertions, 9,872 deletions. `cargo nextest run --workspace` runs **16,478**,
> all passing in 279 s with 16 skipped; `cargo fmt --check` and
> `cargo clippy --workspace --all-targets -- -D warnings` are clean.

> **Nested team leaders listed (unreleased).** No crate or file is added.
> `sessions_sidebar_state.rs` gains about 45 lines (a leader attaches to its
> top-level session; the sub-agent parent map is restored from storage) and
> `test_sidebar_team_rows` 3 tests. The app-core and gui crates run **4,265**
> tests, all passing.

> **Finished team leaders kept (unreleased).** No crate or file is added.
> `codemason-storage` gains `Storage::list_leader_sessions`;
> `sessions_sidebar_state.rs` records leaders before pruning the visible rows
> and lists stored leaders that lost their record. `test_sidebar_team_rows`
> gains 2 tests.

> **Team-leader agents and concurrent teams (unreleased).** No crate is added
> or removed. A per-team `TeamManagers` registry replaces the single
> `TeamManagerSlot`, a built-in `team-leader` agent (`AgentRole::TeamLeader`)
> creates, runs and summarises one team, `team_create` is leader-only, and the
> Sessions pane lists leaders and teammates under their primary. Over `main`
> the crates gain **15** source files, **5,572** lines, **12** test files and
> **75** test attributes (219 files changed, 7,979 insertions, 1,729 deletions
> across the branch). Tests in the agent, app-core, gui, plugins and tools-vcs
> crates no longer write into git-ignored `.codemason/` folders in the
> repository. `cargo nextest run --workspace` runs **16,545**, all passing in
> 319 s with 16 skipped; `cargo fmt --check` and
> `cargo clippy --workspace --all-targets -- -D warnings` are clean.

> **Deep-refactor train (unreleased, branch `claude/deep-refactor-8aed50`).**
>
> - **Shape:** no crate is added or removed.
> - **New shared modules:**
>   - `codemason-agent::child_process`;
>   - `codemason-surface::archive` and `codemason-surface::git_source`;
>   - `codemason_types::sanitize::CREDENTIAL_PREFIXES`.
> - **Removed duplicates:** the plugins and connectors copies of the archive and
>   `git+` code, and the Azure copy of the Anthropic stream parser.
> - **Monster functions split**, with line counts before and after:
>   - `process_user_message` 1,830 -> 99;
>   - `dispatch_key` 1,147 -> 28;
>   - `handle_key` 1,021 -> 48;
>   - `ResearchSession::run` 970 -> 123;
>   - `Storage::migrate` 670 -> 62;
>   - `merge_inner` 403 -> 241;
>   - `async_main` 497 -> 162.
> - **Measurement at this commit:** **2,299** crate `.rs` files, **843,443** crate
>   lines, **1,463** files under `crates/*/tests/` and **16,487** `#[test]` /
>   `#[tokio::test]` attributes (**2,324 / 852,805 / 1,478 / 16,576** with the root
>   package).
> - **Commands used:**
>   - `find crates -name '*.rs' | wc -l`;
>   - `xargs cat | wc -l` over the same files;
>   - `find crates -path '*/tests/*' -name '*.rs' | wc -l`;
>   - `grep -rhoE '#\[(tokio::)?test(\(|\])' crates | wc -l`.
>
>   The test-file count includes `tests/support` and `tests/inline` files, so it is
>   not directly comparable with the 1.0.185 figure.
> - **Structural batch (car 25), measured at `f12d4880` with the same commands:**
>   **2,288** crate `.rs` files, **840,216** crate lines, **1,449** crate test files
>   and **16,380** test attributes (**2,313 / 849,578 / 1,464 / 16,469** with the
>   root package). `git diff --shortstat 2878f3c f12d4880`: 78 files, 565
>   insertions, 5,404 deletions.
>- **Owner-decisions batch (car 26), measured at `5e524ad4` with the same commands:**
>   **2,286** crate `.rs` files, **839,667** crate lines, **1,450** crate test files
>   and **16,371** test attributes (**2,311 / 849,029 / 1,465 / 16,460** with the
>   root package). `git diff --shortstat 499257f 5e524ad4`: 37 files, 612
>   insertions, 1,186 deletions.

> **Material contrast, verb-labelled confirmations (1.0.185).** No crate is
> added or removed. `codemason-gui` gains 6 files and 5,192 lines over the
> 1.0.181 measurement (the Material dialog migration and this release's
> contrast and focus work); `codemason-app-core` gains 837 lines.
> `material::supporting_role` picks a selected component's supporting text
> colour (`on_secondary_container`) instead of painting `on_surface_variant` on
> a `secondary_container` fill, where it fell below 4.5:1 in catppuccin-mocha,
> gruvbox-dark and tokyo-night; `nord` and `gruvbox-dark` moved `bg.raised2` so
> `primary` clears AA on the dialog surface; and `M3Roles::check` now tests
> `primary` and `on_surface_variant` against `surface_container_high`, the
> surface dialogs are actually drawn on. The tree measures **2,278** crate
> files, **837,240** crate lines, **1,283** crate test files and **16,370**
> crate test attributes (**2,302 / 846,117 / 1,293 / 16,457** with the root
> package; `cargo nextest list --workspace` enumerates and runs **16,466**, all
> passing in 294 s with 16 skipped).

> **Git-fixture isolation and `/release` message (1.0.181).** No crate or tool is
> added or removed, and no library code changes. Three `git()` test helpers
> (`crates/codemason-agent/tests/test_autofix_add_tool.rs`,
> `crates/codemason-tools-extended/tests/test_project_scaffold_remote.rs`,
> `crates/codemason-tools-extended/tests/test_project_scaffold_gitlab_remote.rs`)
> remove `GIT_CONFIG_PARAMETERS`/`GIT_CONFIG_COUNT` from the child environment so
> the local bare-repository fixtures are readable when a harness exports
> `safe.bareRepository=explicit`; that recovered nine previously failing tests
> without changing any assertion. `/release` now composes a release message of at
> most 256 characters from the changes being released when none is supplied. The
> tree is unchanged at **2,268** crate files, **831,210** crate lines, **1,276**
> crate test files and **16,322** crate tests (**2,292 / 840,087 / 1,286 /
> 16,409** with the root package; `cargo nextest list --workspace` runs
> **16,387**).

> **Documentation pass on the 1.0.180 release tree.** No code changes: the
> tree is the release commit `7fbb9b5`, re-measured and unchanged at **2,268**
> crate files, **831,210** crate lines, **1,276** crate test files and
> **16,322** crate tests (**2,292 / 840,087 / 1,286 / 16,409** with the root
> package; `cargo nextest list --workspace` runs **16,387**). `cargo check
> --workspace`, `cargo audit` (1,027 dependencies, no vulnerabilities) and
> `cargo fmt --check` all exit 0. Two how-tos were brought up to the shipped
> behaviour: `slashcommands/swarm.md` gains the dependency-result, synthesis and
> `auto_claim_tasks`-off sections, and `tools/teams.md` gains
> `team_task_complete`'s `result` argument. All **24** top-level, **89**
> slash-command and **23** tool-category how-to PDFs were regenerated with
> pandoc/xelatex at A4 (0 conversion failures).

> **Compaction-summary pruning (1.0.180).** No crate is added. `/compact
> prune [--all] [--dry-run]` deletes the compaction summaries a long-lived
> session accumulates (`Storage::delete_compaction_messages` /
> `count_compaction_messages`, one shared candidate query so a dry run and the
> delete cannot disagree, with the transcript reloaded afterwards), and
> `session::history::drop_superseded_summaries` collapses them to the newest in
> the request so a superseded summary is never replayed. Three test suites are
> new, wired into their crates' `tests/all.rs`: 596 lines and 23 tests
> (`test_compaction_history_filter` 111/6, `test_compaction_prune` 151/6,
> `test_slash_compact_prune` 334/11). The feature adds 1,135 net lines (1,157
> inserted, 22 deleted across 20 files) in `codemason-agent`,
> `codemason-storage`, `codemason-app-core` and `codemason-gui`, for 2,268 crate
> files, 831,210 crate lines, 1,276 crate test files and 16,322 crate tests
> (2,292 / 840,087 / 1,286 / 16,409 with the root package). A full
> `cargo nextest run --workspace --no-fail-fast` ran **16,387 tests: 16,387
> passed, 0 failed, 16 skipped** (284 s), and `cargo test --workspace --doc`
> reported **51 passed, 0 failed, 3 ignored**. Re-confirmed on this release
> tree: `cargo nextest run -p codemason-agent -p codemason-storage -p
> codemason-app-core -E 'test(test_compaction_history_filter::) +
> test(test_compaction_prune::) + test(test_slash_compact_prune::)'` ran **23
> tests, all passing**.

> **PR review fixes (1.0.180).** No crate is added. Seven review findings on
> the compaction and Context work: `Storage::replace_messages` swaps a
> session's history in one transaction; pre-send compaction compacts the
> in-memory request again and stores
> `compaction::runner::compacted_stored_history` (the turn's own rows always
> kept); the tool-result estimate measures its cut slices in bytes; the shell
> pins the Context tab when a hidden sidebar returns and unfocuses the sidebar
> on Alt+C. Two test files are new (`test_replace_messages`,
> `test_compacted_stored_history`): 376 lines net (+508 / -132) and 8 tests,
> for **828,703** crate lines, **2,261** crate files, **1,269** crate test
> files and **16,246** crate tests (837,580 / 2,285 / 1,279 / 16,333 with the
> root package). `cargo nextest run -p codemason-storage -p codemason-agent -p
> codemason-app-core -p codemason-gui --no-fail-fast` ran **7,423 tests, all
> passing** (194 s); the full workspace was not re-run.

> **Compaction storage and Context history fix (1.0.180).** No crate or
> file is added. Pre-send auto-compaction now replaces the stored history with
> `[summary, ...recent]` like `/compact` (shared
> `SessionProcessor::persist_compacted_history` in
> `codemason-agent/src/session/compaction_ops.rs`, `keep_stored_tail` in
> `processor.rs`), instead of appending a summary every turn; the Context
> pane's history partition reads the stored history and costs it as the
> request carries it (`session::history::tool_result_bytes_for_llm`, reasoning
> only for an `echo_reasoning` wire profile). 362 lines net (+490 / -128) and
> 3 tests (`codemason-app-core`; `test_compaction_integration`'s pre-send case
> is extended): on the tree merged with 1.0.179, **828,327** crate lines, **2,259** crate
> files, **1,267** crate test files and **16,238** crate tests (837,204 /
> 2,283 / 1,277 / 16,325 with the root package). `cargo nextest run -p codemason-agent -p
> codemason-app-core -p codemason-gui --no-fail-fast` ran **6,924 tests, all
> passing** (237 s); the full workspace was not re-run.

> **Context panel v2 (1.0.180).** No crate is added or removed. The GUI
> Context pane is redrawn as a usage header, one stacked bar and colour-keyed,
> non-overlapping partition rows that open to list their items, and it becomes
> a pinned tab beside the sessions sidebar. `codemason-app-core` gains
> `context_items.rs` (the per-item breakdown) and replaces the styled-line
> builder in `context_panel.rs` with the `ContextView` model;
> `codemason-gui` gains `material::feedback::stacked_progress`/`swatch` and
> `material::list::dense_item`, redraws `panels/context.rs` and pins the tab
> in `dock.rs`/`shell.rs`. One test file is new (`test_context_items`), so the
> workspace adds 2 Rust files, 1,177 lines net (+1,607 / -430) and 13 tests
> (+7 in `codemason-app-core`, +6 in `codemason-gui`); the totals are in the
> entry above, measured after merging 1.0.179. A
> `cargo nextest run -p codemason-app-core -p codemason-gui --no-fail-fast`
> ran **4,126 tests, all passing** (84 s); the full workspace was not re-run.

> **Plugin Store and Connectors browsers (1.0.179).** No crate is added or
> removed. The GUI plugin browser becomes a three-pane Plugin Store dialog with
> a Codex | Claude switcher and a separate Connectors dialog, both backed by an
> in-memory store index cache prefetched at startup, opened from a new Addons
> group on the Agent tab, and drawing only the rows in view. The marketplace
> parsers now accept GitHub `owner/repo` shorthand and honour `path`/`ref` on
> `url` sources, and the connector catalogue follows `next_cursor` paging and
> keeps tenant-URL connectors behind a "Needs server URL" badge and an address
> prompt (`/connectors add <id> --url`). New Material components (`badge`,
> `drawer_item_with_count`, `avatar_list_item`) and a text caret in every
> key-driven field come with it; 10 test files are added, five each in
> `codemason-app-core` and `codemason-gui`, for 8,332 insertions against 1,546 deletions across 97 files. Re-measured on this
> tree: **826,783** crate lines, **2,257** crate files, **1,266** crate test
> files and **16,222** crate tests (835,660 / 2,281 / 1,276 / 16,309 with the
> root package). The full workspace suite was not re-run for this release; the
> four touched crates ran 5,074 tests, all passing.

> **Swarm result passing and synthesis (1.0.180).** No crate is added or
> removed. Team tasks carry an optional `result` (`team/task.rs`,
> `tool/team_task_complete.rs`), dependent swarm subtasks receive their
> predecessors' results (`team/swarm.rs` `build_swarm_task_prompt`,
> `app/swarm.rs` `poll_swarm_unblock`), and a finished swarm runs one synthesis
> call (`SYNTHESIS_SYSTEM_PROMPT`, `swarm_synthesis_result`). Three test files
> are new (`test_team_task_result` and, in `codemason-app-core`,
> `test_swarm_result_handoff` and `test_swarm_synthesis`), with additions to
> `test_team_swarm`: 17 Rust files changed, +936 / -53 lines. The tables below
> were not re-measured for this change; 329 tests across 11 swarm-related
> modules pass, and the full workspace suite was not run.

> **Theme editor review (1.0.178).** No crate is added or removed. The
> 1.0.177 theme editor is reviewed and de-duplicated. The review closes four
> defects in `theme_tokens.rs` (atomic uniquely named write temp file, the
> 64 KiB limit enforced on save as well as load), `app/theme_editor.rs` (Reset
> checks the canonical parent directory) and `codemason-gui` (`is_input_locked`
> covers the editor; `Focus::Modal` gains `widget_keys` so Tab, Enter and Space
> reach Save and Reset), covered by `test_theme_editor` (+42),
> `test_theme_save` (+36), `test_keys` (+54) and `test_theme_editor_dialog`
> (+97). The simplification pass then removes the duplication the feature left
> behind - `over_theme_limit`, `theme_file_is_in_user_dir`,
> `is_unmodified_by_command`, `app::workspace_scratch_dir`, and one
> `scratch_tempdir` per test crate in place of the `target/temp` path seven
> helpers each rebuilt - for 144 insertions against 155 deletions across the 11
> touched files. Net for the two passes: 2,241 files (unchanged), **820,493**
> crate lines (+261) and **16,132** crate tests (+6). The three tables below are
> re-measured on this tree: **820,493** crate lines, **2,241** crate files,
> **1,256** crate test files and **16,132** crate tests (829,370 / 2,265 /
> 1,266 / 16,219 with the root package), and a full workspace
> `cargo nextest run --no-fail-fast` ran **16,228 tests, all passing** in 271 s.

> **Theme editor (1.0.177).** No crate is added or removed. A theme can now be
> edited from the `/theme` picker and saved back to its file: `theme_tokens.rs`
> serialises the tokens and gains `save_theme`, `user_themes_dir` and
> `theme_file_name` (+219), `app/theme_editor.rs` holds the editor state
> (+166, with `ThemeEditorState` in `app/state.rs` +20), and the GUI's new
> `dialogs/theme_editor.rs` draws it (+193) with edit buttons in
> `dialogs/pickers.rs` (+75). Three test files are new (`test_theme_save` +158,
> `test_theme_editor` +313 in `codemason-app-core`, `test_theme_editor_dialog`
> +220 in `codemason-gui`), so the workspace adds 5 Rust files and 1,360 lines
> net (2,241 files / 820,198 lines). Also fixed here: a test process read the
> developer's own `~/.config/codemason/themes/`, so a theme saved with the
> editor leaked its contrast warnings into the app's log and broke eight
> "log is empty" assertions; `use_scratch_log_root_for_tests` now pins the
> themes directory to `target/temp/themes`. The three tables below are
> re-measured on this tree: **820,198** crate lines, **2,241** crate files,
> **1,256** crate test files and **16,126** crate tests (828,075 / 2,265 /
> 1,266 / 16,213 with the root package), and `cargo nextest run -p
> codemason-app-core -p codemason-gui --no-fail-fast` ran **4,107 tests, all
> passing**. The last full workspace run remains the 1.0.175 figure below.

> **Jump to the end of the transcript (1.0.176).** No crate is added or removed.
> A GUI-only pass: `panels/messages.rs` gains `scroll_to_bottom` and the
> request-take in `MessagesView::show_messages`, `panels/prompt.rs` draws the
> new button beside the collapse button, and `tests/test_prompt.rs` gains two
> cases, so the workspace adds 121 Rust lines and 2 crate tests. The tables
> below are re-measured on this tree: **818,838** crate lines, **2,236** crate
> files, **1,253** crate test files and **16,097** crate tests (827,715 /
> 2,260 / 1,263 / 16,184 with the root package). `cargo nextest run -p
> codemason-gui` on this tree ran **623 tests, all passing**; the last full
> workspace run remains the 1.0.175 figure below.

> **Prompt field and transcript polish (1.0.175).** No crate is added or
> removed. A GUI-only pass: `panels/diff.rs` and `page.rs` grow, a new
> `dialogs/diff_view.rs` holds the diff overlay, and two glyphs join the bundled
> Material Symbols subset (the `.ttf` goes 8,944 -> 9,200 bytes). Five GUI test
> files grow (`test_diff_pane` +300, `test_activity_rows` +55, `test_ribbon`
> +47, `test_dock` +42, `test_prompt` +42), so the workspace adds 3 Rust files
> and 619 lines; the tool-rename cost case then moved to measuring the guard's
> own CPU time instead of wall clock (+25 lines, `0234934`), and each inline
> diff gained its own egui id scope (+15 lines with its regression test,
> `05e9d54`). The three tables below are re-measured on this tree:
> **818,717** crate lines, **2,236** crate files, **1,253** crate test files and
> **16,095** crate tests (827,594 / 2,260 / 1,263 / 16,182 with the root
> package). `cargo nextest run --workspace --no-fail-fast` on the final tree ran
> **16,191 tests, 16,191 passing**, with 16 skipped. An earlier run of the same
> suite reported one failure -
> `test_tool_rename_guard::test_the_guard_finishes_in_a_few_seconds`, which
> timed the guard's subprocess on the wall clock and measured 10.07 s of it
> because every core was busy; the guard costs ~2.8 s of CPU, so the case now
> asserts the CPU time the guard reports for itself (`0234934`).

> **Session request history, shell-created PRs and attachment thumbnails
> (1.0.174).** No crate is added or removed. Three test files grow
> (`test_session_request_history` +4, `test_request_binding` +3,
> `test_markdown` +2). A single-process `cargo test --workspace --all-targets`
> reports two failures that pass under nextest: a process-wide git-size override
> leaking between test files, and an egui harness that installs no fonts and
> panics on a status glyph. Both are test-isolation bugs, not test gaps.

> **GUI clipboard and shutdown fixes (1.0.173).** No crate is added or removed.
> `codemason-app-core` gains two test files (`test_clipboard_routing`,
> `test_quit_force_exit_hook`); the clipboard routing, `/clip` copy buffer and
> quit safety-net hook are small edits to existing modules. `cargo nextest run
> -p codemason-gui -p codemason-app-core -p codemason` ran 4,112 tests, all
> passing.

**Update prompt:** Update @STATS.md to show the composition of the project, show breakdown by crate

> **Prompt field, thinking rows and diff overlay (unreleased).** `codemason-gui`
> gains one file, `dialogs/diff_view.rs` (the diff overlay); `page.rs`,
> `dock.rs`, `shell.rs`, `panels/prompt.rs`, `panels/messages.rs` and
> `panels/diff.rs` get edits. 8 tests are added across `test_prompt`,
> `test_dock`, `test_activity_rows` and `test_diff_pane`. `cargo nextest run
> -p codemason-gui` ran 617 tests, all passing. The tables below are not
> re-measured.

> **Shell-created PR binding, bare-URL links, request popup and attachments
> (1.0.174, measured on the `1.0.173` tree).** No crate is added or removed. `codemason-tools-vcs`
> gains `binding.rs` (`bind_from_shell`, +160 lines), `codemason-storage` grows
> `session_request_history` to schema 14 with `additions`/`deletions` (+173), and
> `codemason-app-core` gains `markdown::autolink_bare_urls` (+110) and
> `material/thumbnail.rs` in the GUI (+209). The three tables below are
> measured on that tree: `codemason-gui` 176 -> 179 files and 45,919 -> 47,801
> lines, `codemason-app-core` 165,228 -> 166,343, `codemason-storage` 22,807 ->
> 23,105, `codemason-tools-vcs` 19,216 -> 19,466 and `codemason-agent` 186,871 ->
> 187,150; the workspace stood at **2,233** crate files, **817,986** lines,
> **1,253** test files and **16,083** crate tests (2,257 files, 826,863 lines,
> 1,263 test files and 16,170 tests with the root package). `cargo nextest run
> --workspace --no-fail-fast` ran **16,117 tests, all passing**, with 16 skipped. The request popup's three review fixes (`712c179`, `012a146`) and the shell-binding hardening (`db2175a`) add no crate or file: they edit `panels/sessions.rs`, `binding.rs`, `markdown.rs`, `processor.rs` and `storage.rs`, with 4 new tests in `test_session_request_history`, 3 in `test_request_binding` and 2 in `test_markdown`.
> The per-crate test count now includes `#[rstest]` attributes, which the earlier
> `#[test]`/`#[tokio::test]`-only grep missed (it undercounted
> `codemason-app-core` by 431 cases); the 16,022 total in the previous revision
> was measured without them.

> **Removable attachment thumbnails (unreleased, branch `festive_easley`).**
> Staged images above the prompt are now thumbnails (`material/thumbnail.rs`,
> new, with `panels/prompt.rs::attachments_row` rewritten from a text row), each
> removable and double-clickable to open full size. No crate is added or
> removed. 3 test files are added or extended: `test_material_thumbnail.rs`
> (new, 9 widget tests), `test_remove_pending_attachment.rs` (new, 6 tests in
> `codemason-app-core`), and `test_prompt.rs` (4 new tests), so 19 tests are
> added. Four pre-existing rustdoc
> link errors in `palette.rs`, `platform/menu.rs`, `shell.rs` and `theme.rs` are
> fixed in a separate commit, so `cargo doc -p codemason-gui --no-deps` is clean
> under `RUSTDOCFLAGS=-D warnings`.
>
> **Sessions panel heading sizes and Help/About (unreleased).** Two GUI passes:
> the Sessions panel's project headings are drawn 20% larger than the session
> rows' titles with a 40% shorter blank row above them (`heading_size`,
> `section_gap_height`, `RowLayout` over `ScrollArea::show_viewport`), and the
> ribbon gains a Help tab with an About dialog (`dialogs::about`, plus the
> shared `material_modal_response` sizing). No crate is added or removed. The
> three tables below are re-measured on this tree: `codemason-gui` 174 -> 176
> files and 43,529 -> 45,919 lines, `codemason-storage` 22,756 -> 22,807 and
> `codemason-app-core` 165,162 -> 165,228; the workspace stands at **2,228**
> crate files, **814,155** lines, **1,248** test files and **16,022** crate
> tests (2,252 files, 823,008 lines, 1,258 test files and 16,108 tests with the
> root package). `cargo nextest run -p codemason-gui -E
> 'test(test_sessions_sidebar_gui::)'` ran 14 tests, all passing; the About
> suite (`test_about_gui`) covers the dialog's fit and its key gate.
>
> **Sessions panel restyle (unreleased, branch `claude/sessions-panel-styling-a32012`).**
> Session rows show a pull-request badge and an execution-backend icon. No
> crate is added or removed; 5 tests are added (1 in `codemason-storage`, 1 in
> `codemason-app-core`, 3 in `codemason-gui`).
>
> **Frontend migration (TUI to egui GUI).** The `codemason-tui` crate is
> removed (it held 322 files, 184,438 lines and about 4,014 tests). Its
> frontend-neutral code now lives in `codemason-app-core` and the window in
> the new `codemason-gui` crate, so the workspace has 20 crates (19 before,
> counting `codemason-tui`; `codemason-app-core` and `codemason-gui` are new
> and `codemason-tui` is gone). The three tables "Breakdown by Crate", "Crate Size
> Distribution" and "Test Distribution" below are re-measured on this tree
> (lines are `find crates/<crate> -name '*.rs' | xargs cat | wc -l`; test files
> are `tests/test_*.rs`; tests are the `#[test]` / `#[tokio::test]` / `#[rstest]`
> attribute count in `tests/` and `src/`, 16,094 in `crates/` and 87 in the root
> `src/`+`tests/` tree, 16,181 in all). A full `cargo nextest run --workspace`
> listed 16,117 tests at `1.0.174`, all passing. The attribute count differs from
> the runner's count (parameterised and macro-generated cases). The other
> sections below describe earlier releases and are not re-measured; the
> `codemason-tui` rows in them describe earlier releases.
>
> **opencode gap work (unreleased, branch `feat/ocgap`).** Adds `/stats` and
> `cdmn stats`, user-defined slash commands, formatters after edits, and
> `/undo` file restore with `/redo`. No crate is added or removed. The tables
> below are not re-measured; a full `cargo nextest run --workspace` on this tree
> ran 15,844 tests, all passing.
>
> **Status bar service chips (unreleased, branch
> `claude/status-bar-panel-indicators-ui-59168c`).** The status bar and Details
> service indicators become toggleable Material chips; adds `chip_dense` and
> `ChipKind::Status`. No crate is added or removed; the tables below are not
> re-measured. `cargo nextest run -p codemason-gui` ran 548 tests, all passing.
>
> **GUI phase 0 (unreleased, branch `feat/ui-phase0`).** Empty state for new
> sessions with the banner and logo removed, one-row status bar with a Details
> popup and a busy spinner, `/theme`, a label-free prompt
> that grows to eight rows, and the bundled Inter font. No crate is added or
> removed. The tables below are not re-measured; a full
> `cargo nextest run --workspace` on this tree ran 15,866 tests, all passing.
>
> **GUI phase 4 (unreleased, branch `feat/ui-phase4`).** One catalog of
> rebindable actions, a fuzzy matcher and the command palette, the leader key
> and which-key popup, agent and session pickers, model favourites and `F2`
> recent models, `@file#range` mentions and `/editor`. No crate is added or
> removed. The tables below are not re-measured; a full
> `cargo nextest run --workspace` on this tree ran 16,003 tests, all
> passing.
>
> **GUI phase 3 (unreleased, branch `feat/ui-phase3`).** `/verbosity` and
> `/thinking-display`, activity rows that fold tool calls and reasoning, inline
> diffs and the Diff pane, diff and command previews in the permission dialog,
> and the bundled Lucide icon font. No crate is added or removed. The tables
> below are not re-measured; a full `cargo nextest run --workspace` on this
> tree ran 15,947 tests, all passing (3,849 app-core and GUI tests after merging
> `main`).
>
> **GUI phase 2 (unreleased, branch `feat/ui-phase2`).** Transcript block
> model, Markdown rendering through `egui_commonmark`, tree-sitter code
> highlighting with Copy/Wrap/Insert, selectable text with Copy as Markdown and
> Quote in reply, image thumbnails and a streaming caret. No crate is added or
> removed. The tables below are not re-measured; a full
> `cargo nextest run --workspace` on this tree ran 15,910 tests, all passing
> once the tool-rename guard exempted the code-fence language names.
>
> **GUI phase 1 (unreleased, branch `feat/ui-phase1`).** Theme tokens, seven
> built-in JSON themes, a `system` default that follows the operating system,
> user themes, the `/theme` picker, spacing/radius/text-size scales and the
> `scripts/check-theme-literals.sh` guard. No crate is added or removed. The
> tables below are not re-measured; a full `cargo nextest run --workspace` on
> this tree ran 15,882 tests, all passing.
>
> **Rename:** the project is now codemason (crates `codemason-*`, binary
> `cdmn`). The rename changes names only - no crate, binary, tool or test
> target is added or removed - so every count below still holds.
>
> **`1.0.171` re-measures every table.** The Material Design 3 GUI work, the
> word-processor layout and the transcript media landed 257 commits since
> `1.0.170`, so this is the first revision in several releases whose counts are
> taken on the tree it ships: 19 packages in `crates/` plus the root binary
> package, 2,235 Rust files, 817,525 lines and 16,070 tests. The notes below
> describe earlier trees and their "no count moves" claims refer to those.
>
> **`1.0.170` is the first GUI release.** It publishes the TUI-to-egui
> migration the note above describes (20 crates, `codemason-tui` removed,
> `codemason-app-core` and `codemason-gui` added), the nine-commit
> post-migration review pass and the Context pane port. The three re-measured
> tables below already reflect that tree, so no count moves for this release.
>
> **`1.0.169` was a release-only bump.** It published the project Properties,
> project-heading/selection menus, PR/MR history, session context menu and
> PR/MR Auto-fix work that the paragraphs below describe as un-re-measured,
> plus their review fixes and a lockfile-only
> `quinn-proto`/`quinn-udp` security bump, so no table in this file moved.
> Those tables were measured against the `1.0.168` tree.
>
> **Post-migration review pass.** The nine commits after the GUI merge
> (`2590f1a`, `7c4df33`, `ff00f42`, `62a138e`, `d781ac0`, `35d3857`,
> `e5f06f7`, `f5557e0`, `a6d4b8e`) move the three re-measured tables by a few
> hundred lines: the Context pane port adds
> `crates/codemason-gui/src/panels/context.rs`,
> `codemason_app_core::context_panel` and their tests (gui 117 -> 122 files,
> 68 -> 71 test files, 401 -> 414 tests, 31,105 -> 31,799 lines), and the
> removal of the unread `StatusBarCache` and `ModelPickerRowsCache` modules
> trims `codemason-app-core` and `codemason-types`. No crate, binary or tool
> is added or removed.
>
> Metrics below are measured against the current working tree at the
> `1.0.168` release plus the telemetry review (`a861dd14`, `00d75a77`,
> `4b4302f7`). The telemetry review changes only `crates/codemason-telemetry`
> (+207 lines: the `RetiringPipeline` detach/retire machinery and its
> generation counter in `export_health.rs`), `crates/codemason-tui` (+275:
> `app/slash.rs`, `input.rs`, `layout.rs` and
> `test_telemetry_slash.rs`) and `crates/codemason-config` (+14:
> `OtelConfig::validate`), so the crate line totals move by under a fifth of a
> percent and no crate, binary, tool or test target is added or removed. It
> supersedes nothing: the `1.0.168` tree it measures is the spec-system repair
> pair (`6953c57c`, `9ed32bd8`, merged as PR #11) plus these three commits.
>
> The session context menu and PR/MR Auto-fix (`docs/plans/SESSIONMENU.md`,
> branch `session-menu-wip`) are not re-measured in the tables below either.
> Against `main` they add 7,729 and remove 162 lines across 60 files, tests
> and docs included: `crates/codemason-tui` +3,348 (`session_menu.rs`,
> `open_in.rs`, `app/autofix.rs`, the sidebar), `crates/codemason-agent` +1,873
> (the new `autofix` watcher module and request binding),
> `crates/codemason-storage` +1,312 (sections, fork, delete, bindings,
> `autofix_events`; schema 11), `crates/codemason-tools-vcs` +215
> (`binding.rs`), `crates/codemason-config` +134 (`vcs` block),
> `crates/codemason-server` +29 and `crates/codemason-types` +15. No crate or
> binary is added; 8 test files are added.
>
> The `autofix_status` and `autofix_add` tools and the sidebar layout
> change (branch `wip/next`, after PR #69 merged) are not re-measured either.
> Against `main` they add 1,657 and remove 36 lines across 20 files:
> `crates/codemason-agent` +1,362 (the two tools, the watcher heartbeat and
> their tests), `crates/codemason-tui` +192 (sidebar spacer rows, permanent
> `Pinned` heading, drag-to-pin) and `crates/codemason-storage` +60
> (`autofix_bindings`). The registry grows from 150 to 152 tools; no crate
> or binary is added; 2 test files are added.
>
> The project-heading and selection menus, the PR/MR history and the sidebar
> restyle (branch `wip/next2`, after PR #70 merged) are not re-measured
> either. Against `main` they add 2,307 and remove 134 lines across 22
> files: `crates/codemason-tui` +1,972 (the two menus, multi-selection,
> `branch_names`, the restyle and their tests), `crates/codemason-storage` +187
> (`session_request_history`, schema 11 to 12) and `crates/codemason-agent`
> +57 (`check_unchecked_remotes`). No crate, binary or tool is added; 2 test
> files are added.
>
> The review fixes for those menus (branch `wip/next3`, after PR #71
> merged) are not re-measured either. They add 415 and remove 207 lines
> across 10 files: `crates/codemason-tui` +350/-151 and
> `crates/codemason-storage` +65/-56. No crate, binary, tool or test file is
> added.
>
> The project Properties dialog and per-session backends (branch
> `wip/next4`, after PR #72 merged) are not re-measured either. They add
> 1,393 and remove 44 lines across 24 files: `crates/codemason-tui` +998
> (`project_properties.rs`, the menu entry, `/project describe` and
> `/project backend`, heading descriptions and their tests),
> `crates/codemason-storage` +204 (schema 12 to 13), `crates/codemason-agent`
> +105 (project setters, session backend at tool dispatch) and
> `crates/codemason-config` +40 (`Config::with_backend_kind`). No crate,
> binary or tool is added; 1 test file is added.
>
> The `projects` spec (`specs/projects/PLAN.md`), added on top of the
> multi-session work, is not re-measured in the tables below. It adds 6,879
> and removes 198 lines across 54 files, tests included:
> `crates/codemason-agent` +3,031 (the new `project` module: manager, remote
> detection, session worktrees, request counts, reports),
> `crates/codemason-tui` +1,631 (`app/projects.rs`, the sidebar),
> `crates/codemason-storage` +1,294 (`project_store.rs`, schema 6) and
> `crates/codemason-server` +827 (`routes/projects.rs`). No crate or binary is
> added; 12 test files are added.
>
> The `1.0.167` pass repairs a flaky ACP transport test
> (`test_mcp_acp_more`'s four ACP cases shared one scratch script path, so a
> sibling nextest process could hand `python3` a half-written script) and
> touches no production code; the spec repair changes only `crates/codemason-specs`,
> the `spec_*` tools and the TUI `/spec` handlers, so the crate line totals move
> by under half a percent there. The
> research, teams and agents release carries the substantive changes on top
> of the sub-agent lifecycle pass and the code-audit remediation pass. The
> research, teams and agents pass repairs the `/research` family end to end,
> binds the team runtime outside the TUI and makes it rebindable, adds
> per-tool caller checks inside teams, wakes idle teammates on mail, and
> restores one `TaskStatus::is_terminal()` definition of "finished" for
> sub-agents. The code-audit pass closes rows 1-25 of `docs/reports/code-audit.md`: it redacts credentials
> on five logging paths and two `Debug` impls, validates the `GITLAB_*` instance
> URL through one shared rule (`codemason_types::url_validation`), fences the LLM
> security analyzer's model-authored values, defaults an MCP server entry's
> `"type"` to `stdio`, moves the broken-pipe-safe output macros into
> `codemason_types::cli_out`, and completes `READ_ONLY_PERMISSION_CATEGORIES` so a
> pure inspection sub-agent no longer resolves a write scope. Seven new test
> modules land with it (`test_vault_id`, `test_untrusted_fence`,
> `test_permission_prompt`, `test_read_only_permission_categories`,
> `test_security_analyzer_request`, `test_mcp_type_default`, plus the extended
> `test_tool_param_schema`) and five new runtime modules
> (`codemason_types::cli_out`, `codemason_types::url_validation`,
> `codemason_types::tool_args::no_parameters_schema`).
>
> The `1.0.164` baseline is the deep-refactor audit train
> (`docs/reports/deep-refactor-audit.md`): fifteen defects fixed - a file-tool
> path-guard escape on the not-yet-existing tail, a runtime-flag toggle that
> rewrote the whole global `codemason.json` when it existed but could not be read,
> a cancelled sub-agent reported `Completed`, a dropped `MessageEnd` on an
> aborted turn, concurrent `team_task_create` id collisions, an unembedded web
> UI, and seven panics or off-by-one defects in `/swarm`, `/spec govcreate`,
> the router modifier and the research topic deriver - plus the dead-code drain
> (16 functions and one module with no callers) and the clippy 1.97 CI gate.
>
> The `1.0.163` pass adds the research diff deck (`/research deck <name>`),
> groups findings under the report's own concepts, makes the PowerPoint export
> actually write the `.pptx`, and moves `calamine` to 0.38 to clear
> RUSTSEC-2026-0436. The `1.0.161` baseline gave research output files a **dated
> name** (`RESEARCH-<YYYY-MM-DD>.md` / `CORPA-<YYYY-MM-DD>.md`, resolved through
> `ResearchIo::find_research_md` / `resolve_research_md` with the legacy undated
> `RESEARCH.md` still accepted), so a `/research update` re-run keeps the
> earlier report instead of overwriting it.
>
> The `1.0.159` baseline (OTLP log-export and endpoint-resolution
> pass on top of the session-message-retention and `/db` operator-surface work,
> which sits on `1.0.158`'s CI dead-code-lint fix, the `1.0.157` CI-fix and
> clippy-cleanup pass, and the `1.0.156` version bump that publishes the
> `docs/reports/code-audit.md` remediation pass). The uncommitted pass adds a
> `telemetry.otel.logs` config block, a new `codemason-telemetry/src/logs.rs`
> module with the composing `TracingLogsLayer`, `otlp_http_signal_endpoint`
> (the signal-path resolver both the metrics and logs exporters now share),
> `/telemetry logs` plus the `Logs level` row in `/telemetry setup`, the
> `Storage::prune_messages_older_than` / `count_messages_older_than` pair with
> the startup retention pass, `codemason db prune` and the TUI `/db` surface, and
> the `journal_size_limit` bound on `codemason.db-wal`. A follow-up noise-and-
> correctness pass sits on top of it: the code index counts its skip reasons
> instead of logging one `trace!` per path (roughly 6,000 events per reindex),
> Ollama Cloud's per-frame line drops to `DEBUG`, the `TuiTracingLayer` and
> mirrored-stderr drains stop re-emitting records the OTLP layer already
> exported, `--log-level` defaults to `info` so tool calls reach the export, MCP
> config validation runs in YOLO mode too, and `allowed-tools` resolution folds
> ASCII case with an `any` pseudo entry. The `1.0.159` pass adds the
> opt-in `storage.retention` config section, two storage
> methods, one `InputAction` pair, four `App` state fields, and 25 tests across
> three crates. The `1.0.158` pass changes nothing but item
> visibility: 57 items that were declared `pub` inside private modules are
> now `pub(crate)`, which is the exact reachability they had, so the
> `Dead-code lint` job's `-D unreachable_pub` passes again. The `1.0.157`
> pass is behaviour-neutral apart from one runtime fix: autopilot no longer keeps
> running after the primary agent calls `agent_complete`, because the
> `Event::MessageStart` arm clears the `last_task_completed_at` latch only
> while `autopilot_enabled` is true. It also de-flakes the
> `test_openai_surface` permission-prompt wait (a single 30-second deadline
> instead of a per-event 200 ms window) and clears every clippy
> `redundant_pub_crate` finding by narrowing the affected items to the
> visibility their module actually grants. That earlier pass collapses four
> duplicated-guard findings
> into shared implementations (one SSE accumulation helper instead of nine
> hand-written copies, one `ANTHROPIC_VERSION`, one root-key-parameterised
> marketplace ledger shared by `/plugins` and `/connectors`, one
> `DEFAULT_LISTEN_ADDR`), strengthens the two guards that police that
> duplication, puts `#![deny(unsafe_code)]` on all 19 crate and binary roots,
> removes the debug-only `/inputdiag` command, and fixes the
> `truncate_chars`/`truncate_bytes` visible-character budget. It sits on the
> `1.0.154` CI fixes, which ship the `agentssetup` / `teamssetup`
> state-machine tightening: the single member-status writer
> (`TeamManager::set_member_status`) and its on-disk `status-history.jsonl`,
> the shared `tool::param_schema` parameter validation enforced by every
> sub-agent tool, the `hook-failures.jsonl` ledger, `team_task_cancel`, the
> ownership rule on `team_task_complete`, the `agents` config section
> (`completed_history`, `max_launching`), and the shared sub-agent launch set in
> `codemason-tui/src/app/launch.rs`. It rebuilds on the v1.0.152 `/research --age`
> work (typed `AgeSpan`, the `DateTime` tool, the `Alt+O` autopilot toggle), the
> v1.0.150 `uniformtools` tool-call model, the v1.0.149 `agentui` keyboard-first
> rework, the v1.0.138 consolidated test layout (see the `[1.0.138]` CHANGELOG
> entry and `docs/reports/testconsolidation-review.md`) and the v1.0.137
> coverage campaign. Figures are a 2026-11-01 re-measurement of the working
> tree (`crates/` measured with `target/` pruned).


## Project-wide Metrics

| Metric | Value |
|---|---|
| Total Rust lines | 944,580 (934,394 in `crates/` + 10,186 in root `src/`/`tests/`) |
| Total Rust files | 2,446 (2,421 under `crates/` + 25 in root `src/`/`tests/`) |
| Tests defined | 17,619 (`#[test]` / `#[tokio::test]` attributes across `crates/`, `src/`, and root `tests/`; the tree has no `#[rstest]`) |
| Test files | 1,386 consolidated `tests/test_*.rs` files (1,376 under the crate `tests/` trees + 10 in the root `tests/` tree), plus the `tests/inline/*` modules, 19 `tests/all.rs` roots and the shared support/prelude helpers (counted from `git ls-files` on the current tree) |
| Test binaries | 19 consolidated `[[test]] name = "all"` integration targets (one per crate, plus the root `codemason` package) plus the crate lib targets and the root bin |
| Tests executed | 17,557 listed by `cargo nextest list --workspace` (19 consolidated `all` targets, 11 crate lib targets and the root bin); the 2026-12-13 `cargo test --workspace --all-targets --no-fail-fast` run executed 17,617 across 40 reporting targets (17,598 passed / 3 failed / 16 ignored; the three failures are one-process-only races that pass under `cargo nextest`) |
| Line coverage | 87.32% (181,353 of 207,677 instrumented lines; measured 2026-12-13) |
| Benchmark files | 16 (+1 in `vendor/html2text`) |
| Tools registered | 156 in 21 families (`mf_screenshot` engine-gated above the shown count); 152 at the `1.0.171` tree, +4 from the GitHub and GitLab review-thread pairs |
| Supported languages (code index) | 15+ (Rust, Python, TypeScript/JavaScript, Go, C/C++, Java, OpenSCAD, Terraform, CMake, Gradle, Maven) |
| Workspace crates | 18 crates in `crates/` plus the root `codemason` binary package (19 workspace members) |
| Specs on disk | 64 directories in `specs/` |
| Research output formats | 6 (`report`, `executive-summary`, `comparison-table`, `source-bibliography`, `imrad`, `newsletter`) |
| Documentation | 24 top-level how-tos (+ 48 generated PDFs), 23 files in `docs/howtos/tools/` (22 per-category tool how-tos + `INDEX.md`, + 46 generated PDFs), 84 files in `docs/howtos/slashcommands/` (command pages + `INDEX.md`, + 178 generated PDFs) |
| Authors | 1 |
| Version | 1.0.190 |

The registry stands at **156 tools across 21 families** at `1.0.190`: the GitHub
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
--dry-run --json <prompt>` prints the per-family breakdown, and 21 families
currently sum to
156 (`file: 27`, `team: 20`, `gitlab: 21`, `git: 19`, `github: 13`,
`codeindex: 10`, `none: 8`, `web: 5`, `cron: 5`, `spec: 5`, `agent: 5`,
`task: 4`, `bash: 3`, `system: 3`, `plan: 2`, and one each for `model`,
`network`, `shell`, `skill`, `storage`, `ask_user`). `team_task_cancel` is
what moved `team` 19 -> 20; the `agent` family reads 5 because `team_wait` is
classified `agent:spawn` (it always was), and `none` reads 8 because
`list_agents` moved to `agent:read`. `mf_screenshot` joins the registry only
when a drivable headless browser resolves on `PATH`, which is why the advertised
total is 156 rather than 157. MCP bridge tools are per-server and are not part
of the total; they are reported under the `mcp` section of the same output.

---

## Breakdown by Crate

The project is organised as a Cargo workspace of 18 crates plus the root
`codemason` binary package. The table below
shows the file count, line count, and test-file count for each crate (including
`src/`, `tests/`, `benches/`, and `examples/` directories where present, with
`target/` pruned).

| Crate | Rust files | Rust lines | Test files |
|---|---|---|---|
| `codemason-agent` | 515 | 203,466 | 300 |
| `codemason-app-core` | 424 | 204,306 | 303 |
| `codemason-bench` | 39 | 11,302 | 11 |
| `codemason-codeindex` | 83 | 26,233 | 50 |
| `codemason-config` | 88 | 21,095 | 60 |
| `codemason-connectors` | 46 | 20,331 | 21 |
| `codemason-gui` | 254 | 101,693 | 136 |
| `codemason-llm` | 104 | 40,328 | 43 |
| `codemason-plugins` | 68 | 24,144 | 38 |
| `codemason-research` | 212 | 87,033 | 91 |
| `codemason-server` | 29 | 13,960 | 15 |
| `codemason-specs` | 42 | 21,874 | 21 |
| `codemason-storage` | 82 | 29,928 | 73 |
| `codemason-surface` | 23 | 2,984 | 9 |
| `codemason-tools-core` | 79 | 23,296 | 36 |
| `codemason-tools-extended` | 166 | 62,885 | 84 |
| `codemason-tools-vcs` | 84 | 21,604 | 37 |
| `codemason-types` | 83 | 17,932 | 48 |
| **Total** | **2,421** | **934,394** | **1,376** |

The root package adds 25 files and 10,186 lines in `src/` and `tests/`, for
2,446 files and 944,580 lines workspace-wide. These figures are counted from
the tracked tree (`git ls-files`, `*.rs` only, so `target/` and anything
untracked is excluded by construction - note that
`crates/codemason-tools-core/target/` exists and would otherwise make that
crate read as far larger; a plain `find` over `crates/` reports 4,003 files and
985,421 lines for that reason). Against the previous measurement the tree is
+65 crate files and +50,331 crate lines, most of it `codemason-gui`
(+39 files, +26,923 lines: the Material dialog and ribbon migration, the
research List data table and the run card) and `codemason-app-core`
(+24 files, +17,742 lines: the research menu, card state and websearch
dialogs), less the deleted `codemason-telemetry` crate (-45 files, -15,162
lines).
`codemason-hyperresearch` appeared
in earlier revisions of this table; it was folded into `codemason-research` and
no longer exists as a directory, and `codemason-telemetry` was removed with the
OpenTelemetry export, which is why `crates/` holds 18 packages plus
the root binary package.

---

## Crate Size Distribution

```
codemason-app-core       ###########  204,306 lines (21.6%)
codemason-agent          ###########  203,466 lines (21.5%)
codemason-gui            #####        101,693 lines (10.8%)
codemason-research       #####         87,033 lines (9.2%)
codemason-tools-extended ###           62,885 lines (6.7%)
codemason-llm            ##            40,328 lines (4.3%)
codemason-storage        #             29,928 lines (3.2%)
codemason-codeindex      #             26,233 lines (2.8%)
codemason-plugins        #             24,144 lines (2.6%)
codemason-tools-core     #             23,296 lines (2.5%)
codemason-specs          #             21,874 lines (2.3%)
codemason-tools-vcs      #             21,604 lines (2.3%)
codemason-config         #             21,095 lines (2.2%)
codemason-connectors     #             20,331 lines (2.2%)
codemason-types          #             17,932 lines (1.9%)
codemason-server         #             13,960 lines (1.5%)
codemason-bench          #             11,302 lines (1.2%)
codemason-surface                       2,984 lines (0.3%)
```

---

## Test Distribution

| Crate | Test Files | Approx. Tests |
|-------|-----------:|--------------:|
| `codemason-app-core` | 303 | 3,975 |
| `codemason-agent` | 300 | 3,063 |
| `codemason-tools-extended` | 84 | 1,903 |
| `codemason-research` | 91 | 1,606 |
| `codemason-gui` | 136 | 1,269 |
| `codemason-specs` | 21 | 725 |
| `codemason-llm` | 43 | 697 |
| `codemason-tools-vcs` | 37 | 540 |
| `codemason-plugins` | 38 | 508 |
| `codemason-storage` | 73 | 497 |
| `codemason-types` | 48 | 481 |
| `codemason-config` | 60 | 469 |
| `codemason-codeindex` | 50 | 463 |
| `codemason-tools-core` | 36 | 455 |
| `codemason-connectors` | 21 | 381 |
| `codemason-server` | 15 | 253 |
| `codemason-bench` | 11 | 156 |
| `codemason-surface` | 9 | 74 |
| **Total** | **1,376** | **17,515** |

The per-crate test attributes above are counted directly from the tree
(`#[test]` / `#[tokio::test]` attributes, including `flavor = ...` variants; the
tree has no `#[rstest]`) and include both the external `tests/` suites
(included as child modules of each crate's single `tests/all.rs` target) and the
inline `#[cfg(test)]` modules in library sources (`crates/` totals 17,515, the root
`src/`+`tests/` tree adds 104, for 17,619 workspace-wide).

The runner and the static count agree closely at this release: `cargo nextest
list --workspace` enumerates **17,557** tests, the 2026-12-13 `--no-fail-fast`
`cargo test --workspace --all-targets` run executed **17,617** across 40
reporting targets (17,598 passing, 3 failing, 16 ignored), and the attribute
scan counts 17,619 workspace-wide (the root `codemason` package's 104 attributes
and 10 test files are outside the crate table above). The 62-test gap between
the attribute scan and the nextest listing is the tests the default build does
not compile: 9 behind the `acp-server` feature (`tests/test_acp_server.rs` is
`#![cfg(feature = "acp-server")]`) and 102 more under a `target_os`/`unix` gate
in sources this host does compile, less the macro- and `include!`-generated
tests `codemason-tools-core` contributes that no attribute scan can see.
Neither figure is a defect; use 17,557 when quoting what nextest runs, 17,619
when quoting what is written, and 17,617 for the single-process `cargo test`
run [`docs/BUILDSTATS.md`](docs/BUILDSTATS.md) measured.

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
16,228; the difference from today's 17,557 is the releases since then - the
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

- Test-to-code ratio: ~1 test per 54 lines (17,619 tests / 944,580 lines)
- Largest crate: `codemason-app-core` (204,306 lines, 21.6%)
- Smallest crate: `codemason-surface` (2,984 lines, 0.3%)
- Median crate size: ~23,720 lines (between `codemason-tools-core` and `codemason-plugins`)
- Crates over 10k lines: 17 of 18
- Crates under 5k lines: 1 of 18 (`codemason-surface`)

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

_Generated 2026-12-13 (documentation pass at `v1.0.190`, `d8d0e7fa`: the tables
above are re-measured on this tree - 2,446 tracked Rust files, 944,580 lines,
17,619 test attributes, 17,557 tests listed by `cargo nextest` and 17,617
executed by a full `cargo test --workspace --all-targets` run.
`codemason-telemetry` is deleted, so `crates/` holds 18 packages plus the root
binary package, and line coverage is 87.32%. This pass records the ten commits
since the last pass in `CHANGELOG.md`'s form and carries the re-measured build,
test and coverage costs from [`docs/BUILDSTATS.md`](docs/BUILDSTATS.md).)_

_Generated 2026-12-04 (documentation pass at `v1.0.187`, `abf12ed0`: the tables
above are re-measured on this tree - 2,381 Rust files, 893,421 lines, 17,158
test attributes and 17,154 nextest-listed tests. No crate, file or public API
changed in this pass; it records the ten commits since the last release in
`CHANGELOG.md`'s form and closes the prose gaps they left, so the Cleanup dialog
is documented in `README.md`, `GUI-QUICKSTART.md` and `QUICKSTART.md`.)_

_Generated 2026-11-20 (v1.0.171 release: 257 commits since `v1.0.170`, 185 of
them non-merge, across the Material Design 3 GUI component set and colour roles,
the word-processor layout for the `document-light`/`document-dark` themes, the
window-managed title bar, the command palette and leader key with a single
rebindable action catalog, transcript media (Mermaid diagrams, inline and
standalone images, SVG), teammate and team-tool I/O routed through
`spawn_blocking`, and provider/model setup rebuilt on Material lists. All three
tables above are re-measured on this tree: 2,235 Rust files, 817,525 lines,
16,070 tests. `crates/` holds 19 packages plus the root binary package, and
`codemason-hyperresearch` is gone, folded into `codemason-research`)._

_Generated 2026-11-15 (v1.0.170 release: the first GUI release, publishing the
TUI-to-egui migration - `codemason-tui` removed, `codemason-app-core` and
`codemason-gui` added - the nine-commit post-migration review pass
(`2590f1a`, `7c4df33`, `ff00f42`, `62a138e`, `d781ac0`, `35d3857`, `e5f06f7`,
`f5557e0`, `a6d4b8e`) and the Context pane port; the three re-measured tables
above are taken on this tree, so no count moves for the release)._

_Generated 2026-11-13 (v1.0.169 release: a version-only bump publishing the
project Properties, project-heading/selection menu, PR/MR history, session
context menu and PR/MR Auto-fix work, plus a lockfile-only `quinn-proto`/
`quinn-udp` security bump - the tables above are still measured on the v1.0.168
tree plus the telemetry review `a861dd14`,
`00d75a77` and `4b4302f7` - honest `/telemetry` reporting, a setup dialog that
merges instead of rebuilding, a reconfigure that retires the old pipeline off
the runtime lock, an export-health generation that isolates a retired
pipeline's final export, both signals attempted on flush/shutdown, and a
telemetry panel that reads the live subsystem and opens with a `Status` block -
on top of the `1.0.167` CI fix, the spec-system repair pair and the `1.0.166`
research, teams and agents release - which itself sits on the sub-agent
lifecycle and team-runtime release: one `TaskStatus::is_terminal()` predicate
behind reaping, injection, kill refusal and both wait tools; `wait_agents`
waiting on running tasks again;
`SubagentComplete` carrying `status` and `output_file`; the team runtime bound in
every entry point through a rebindable `TeamManagerSlot`; and per-tool caller
checks inside teams, on top of the code-audit remediation pass:
credential redaction on the remaining log and `Debug` paths, one shared
`codemason_types::url_validation` rule for the GitLab instance URL, prompt fenced
LLM security analyzer values, the `stdio` default for an MCP server entry that
omits `"type"`, the broken-pipe-safe `codemason_types::cli_out` macros, the shared
`no_parameters_schema()` helper and a completed
`READ_ONLY_PERMISSION_CATEGORIES`, on top of the v1.0.164 deep-refactor audit
train, the v1.0.163 research diff deck and the v1.0.161 dated research output
files; see the CHANGELOG for the full line). The
previous generation note is retained below for the tree it measured: the
Agents/Teams block cursor replacing mouse row clicks (FR-033..FR-046,
FR-065, FR-069..FR-070; click-to-select retained), the `Esc`-only dismissal with
the FR-077 footer key legend replacing the Close bar button (FR-007, FR-018,
FR-032, FR-074/FR-075), the 70%-width Agents modal, the
`/team forcecleanup` shutdown race fix, the tool watchdog raised to 5000 s, the
`/provider`+`/model` setup-dialog catalogue chrome with cursor-windowed scrolling,
the `/connectors claude` rebuild on the shared plugin-store design language
(FR-047; `Installed` pseudo-category, marketplace navigator, three focusable
panes), the process-global test-isolation guard
(`scripts/check-test-env-isolation.sh` plus the per-crate `global_env_lock`), and
the two `rustls` advisory bumps clearing RUSTSEC-2026-0382/0383. On top
of the v1.0.142/1.0.143-1.0.146 Windows portability releases
(the 32 MiB main-thread stack, `same-file` containment, cfg-gated libc twins,
re-enabled Windows CI), the Agent and Team Member panel per spec `agentui`
(the Agents and Teams popup
windows, the teammate strip, row actions with confirmation modals, cooperative
sub-agent suspension, and the live event plumbing), the widened text-format
tool-call recovery (a fifth dialect family plus reasoning-channel scanning and
the transcript narration scrub), `/yolo on|off|status` with the `--config`
write-target fix, the mailbox sender-session fix (SEC-codemason-team-003), and the
Windows-safe `same-file` path-alias check. On top of the v1.0.138 test-consolidation rollout - one
`tests/all.rs` integration target per crate, 19 binaries instead of
~948, with every test-name set verified identical to the pre-change set; the
test-coverage campaign -
roughly 80 new `tests/` suites raising 13 of 18 crates to >=85% line coverage,
plus 17 `codemason-tui` deep-coverage suites (642 tests) -
on top of the interactive `/plugins list` panel and
the manifest/runtime tool merge fix, on top of the v1.0.135
`docs/reports/security-audit.md` critical/high fix set:
`Config::merge_project` now drops a project overlay's `mcp`, `acp`, and provider
`api` blocks (SEC-001/002/005), the new `codemason_types::guard`
`reject_symlink_components`/`reject_symlink_escape`/`open_owner_only` guards close
the symlink escapes across the specs/config/crash/askpass/TUI image paths
(SEC-006/018/027/028/059), the bounded-HTTP read caps and redirect limits land in
the MCP/masterfetch/GitHub/open-access clients (SEC-014/032/033/036/042/065/066),
the binary updater requires a verified SHA-256 digest (SEC-043), the
`http_request` header allow-list replaces the deny-list (SEC-035), the plugin
host-call sinks and the connector command/env boundaries are bounded
(SEC-009/031/071), and the shared `strutil`/`sanitize`/`store` helpers are routed
through every call site - plus the `codemason --version` flag and the code-audit
Quick Wins on top of the
v1.0.134 MCP-discovery ergonomics, `/simplify all` working
tree - the four new `codemason-surface` shared modules (`config_splice`, `marketplace`,
`net`, `scan`) and the delegation of the plugin/connector marketplace writers to
`write_atomic_json`, the collapse of the four redacting `Debug` impls into
`macro_rules! redacted_debug_impl!`, the `redact_secrets_cow` allocation fix, the
`check_path_within_allowed_roots_cached` empty-roots fast path, and the TUI
`now_unix_ms` / `resolved_default_index` / `resolve_default_index` / `format_mmss`
de-duplication (with the question-expiry `unreachable!()` removed) - on top of the
v1.0.133 `/plugins` browse-panel refinements (reversed-video navigator titles above
each `ALL` row, hit-test areas moved below the header, and per-row `Name (N)` counts), the
bottom-edge search box with a click-to-clear button, and the `git+<url>#<ref>` install
checkout fix in `codemason-plugins` (`plugins` FR-024), on top of the v1.0.132 merged
connector and plugin marketplace browsers (additional marketplaces, a per-row
marketplace column, and off-loop description/version enrichment), the connector and
plugin-store alphabetical id sorts (`connectors` FR-046, `pluginstores` FR-050), the
connector-catalogue pinned heading row (`connectors` FR-045), and the plugin-store
navigator tag-row withdrawal (`catnav` FR-021) - on top of the v1.0.130 release line. The v1.0.130 set adds the OpenHands parity
delta on top of the release line: pluggable execution backends with a
health-visible registry and a TUI `/backend` switcher, sandbox secret injection,
an ACP client and a feature-gated ACP server, an OpenAI-compatible inbound surface
plus a generated OpenAPI 3.1 contract and HTTP MCP transport, the automation
service with webhook ingress, scheduler, run history, and backend confinement,
AgentSkills (`.agents/skills/`) discovery, and an LLM security analyzer; the
plugin-store category navigator (`catnav`); and the `browser` CDP tool and its
`browser` visibility switch removed, taking the registered count 152 -> 151 across
22 categories. **Dependency and standards work** on this tree: the `codemason-agent`,
`codemason-server`, and `codemason-tools-extended` manifests gain the new modules'
dependencies and the workspace gains the opt-in `acp-server` / `headless-browser`
features. **OpenHands quality gates** (spec `openhands` T-019): the engine-gated
`mf_screenshot` capability is registered only when a drivable headless browser is
present, so the default build advertises 148 tools across 21 categories. **Prior
release line.** Builds on v1.0.129: the `docs/plans/code-audit.md`
remediation plan through M9. Dependency upkeep
(M9): the yanked `yoke-derive` is cleared; all crates converge on `thiserror 2`,
`reqwest 0.13`, `rand 0.10`, and `criterion 0.8`; `codemason-storage` moves from
`rand 0.8` to `0.10`; `lopdf` converges on `0.44` and the dedicated `vendor/lopdf`
crate is deleted; `opentelemetry` 0.29 -> 0.33 (`experimental_metrics_custom_reader`
for the Prometheus scrape endpoint); `notify` 8.2, `rquickjs` 0.14, `tree-sitter`
0.27, `chacha20poly1305` 0.11, `which` 8. Dead-code removal (M5): the stale
`codemason-agent::snapshot` module and the duplicated inline schema test suite are
deleted, placeholder tests gain real assertions, the dead connector `NeverProbe`/
`NoProbe` fallbacks go, and the new 18th `codemason-surface` crate owns the shared
`/plugins`/`/connectors` surface glue. Test hygiene (M6): scratch paths move to
`target/temp`, `TempTree` support modules replace 28 copy-pasted sandboxes,
diagnostic and live-network tests are `#[ignore]`-gated, the config-key test
triples collapse to one table-driven test, and four test files are renamed to the
`test_<component>_<scenario>` convention. New coverage (M7): the calculator, the
small tools (`agent_complete`, `bash_reset`, `xlsx`, `get_env`), the Azure AI
Foundry provider, the agent-loop step harness, and the orchestrator `Coordinator`
all gain `tests/` suites (fixing a real `active_jobs` underflow). Standards (M8):
GitHub/GitLab acronym casing, the three user-facing unwraps, emoji/box-drawing
stripping, `//!` module headers, the `MultipleAdapter` rename, and the
source-scraping test rewrite. Security (M1): `.gitignore` gains the SQLite
sidecar and certificate/credential patterns, and a tracked `.env.example`
template lands. Also fixes the config-write comparison folding a corrupt file to
`Null`. Builds on
v1.0.128: the `codemason.json` write path lands in a uniquely named temp file,
`fsync`-ed and renamed over the target, so an interrupted write can no longer
silently reset a persisted YOLO flag; runtime-flag persistence edits only the
single top-level key in the raw global file (`Config::set_global_bool_key`); every
MCP connect runs under a bounded per-attempt timeout with a single timeout retry;
the TUI startup no longer blocks on the MCP connect loop; MCP connect failures are
recorded as `McpStatus::Failed` and reported instead of being dropped; the
`codemason_info` tool reports runtime execution details (pid, uptime, memory, thread
count) alongside build metadata; runtime-flag writes and the load-time state are
logged with attribution; and `/spec reverse --folder` scaffolds before the token
gate. Builds on
v1.0.126: the Office / LibreOffice document
tools (`office_read/write/info`, `libre_read/write/info`) and their
`office_common` / `libreoffice_*` modules removed (only the PDF family
`pdf_read` / `pdf_write` remains, sharing a new `pdf_common` helper), the
`tool_visibility.office` switch and the OOXML/ODF `DocumentFormat` variants
dropped, and a `/simplify all` pass over the changed set (pdf_write image-path
containment, single-parse pdf_read, single-pass connector lookup). Builds on
v1.0.125: the
`os_info` host-introspection tool (GPU adapters, graphics-API versions, physical
hardware) and its `/osinfo show [--no-probe]` slash command, the research
`--papers` default flip (scholarly engines now excluded by default), and three
new tracked research items (`codemigrate`, `connectors`, `vendormarketplace`) -
alongside earlier `/memory clear`, the session-start connector lifecycle, the
MCP orphan sweep, and the committed v1.0.122 security and anti-pattern
remediation sweep folding in the `ANTIPAT.md` M0 plus M2-M7 and `SECTASKS.md`
MS-05 work - `codemason-team` shim crate removed - and the `codemason_types::guard`
shared-guard module added. Earlier v1.0.121 work: rollback-capture
remove-after-restore race fix (CI flake
`test_rollback_accept_restores_snapshot`), OpenSkills `.agents` discovery, Claude
marketplace `*-lsp` inline-manifest materialisation, conventional `skills/`
directory bridging, plus a `/simplify all` pass over the 50-file changed set. Tool
count is 151 registered (the `browser` CDP tool and its `browser` visibility switch
removed this cycle; 6 Office/LibreOffice document tools removed in v1.0.126; 8 finance tools and 6 plot tools removed post v1.0.125; `os_info` added in v1.0.125; `tool_info` +
`commands_info` added in v1.0.120).)_
