# Deep-Refactor Audit, 2026-12-05

**Audited at:** `3953b623` (Version 1.0.188), branch `claude/deep-refactor-3cd9c5`.
**Relation to the previous audit:** `docs/reports/deep-refactor-audit-2026-11-27.md` was drained through car 28 (merged as `059d933`). This audit covers the 193 commits since then (`git log --oneline 059d933..HEAD | wc -l` at `3953b623`), which touched 389 files, +51,452 / -5,453 lines (`git diff --stat 059d933..HEAD -- crates src | tail -1`). It also takes a second look at files the previous audit only skimmed. Rows the previous report marked Deliberate or Rejected are not reopened.

**Method:**
- Five read-only passes over separate areas:
  - the Auto-fix feature (agent, storage, app-core, gui);
  - gui;
  - app-core except Auto-fix;
  - agent plus tools-core, telemetry, types, tools-vcs, config, storage;
  - build, dependency and CI hygiene, plus the crates that changed little.
- An adversarial verifier then tried to refute 18 defect claims: 2 were refuted, 7 narrowed and 9 confirmed.
- Pass 2: a fresh read of `session_ops.rs`, `event_handler.rs` and `state.rs`. It found a new defect shape (section 2e).
- Pass 3: an exhaustive sweep for that shape (section 2e).
- Scanners at `3953b623`:
  - `cargo clippy --workspace --all-targets -- -D warnings`: clean.
  - Every `scripts/check-*.sh` passes except `check-bench-regression.sh`, which needs a saved criterion baseline (it is not run in CI).
  - `cargo machete`: no unused dependencies.
- Per-area detail, with full quotes, traces and pin inventories, is in the git-ignored `target/temp/deep-refactor3/` tree:
  - `area-*.md`;
  - `verify-pass2.md`;
  - the probes.

Every count gives the command that produced it and the commit it was taken at. Re-derive a count on the branch point of the car that uses it.

**Verdicts:**
- **R**: reproduced (a probe, a test or a live run shows it).
- **C**: confirmed by an adversarial trace.
- **N**: narrowed (the true, narrower form is what is stated).
- **H**: hypothesis (unproven; do not fix without proof).

---

## 1. Architecture verdict

**The crate layering is still sound. The new debt is concentrated in the GUI-era features added in the last week:**
- Auto-fix;
- the multi-session app;
- the new dialogs.

The debt has three forms:
- **The same forge rules written in two places.** `agent/src/project/requests.rs` and `agent/src/autofix.rs` each hold a GitHub/GitLab client and the conflict and CI predicates. They have already drifted (AG3-12).
- **Session state is swapped, not owned.** A background session's event is handled by swapping `self.session` alone (`app-core/src/app/sessions.rs:432`). App-level fields that mean "this session" (`cwd_path`, `file_menu`, `pending_tool_args`) stay the focused session's (section 2e). This is the main structural defect: the `App` struct mixes per-session and per-window state.
- **Hand-rolled editors and dialogs beside Material components.** Three single-line editors exist (AC-07). Dialog list bodies, error lines and focus helpers are copied (GU-05/07/08).

Evidence:
- **Graph:** unchanged since the previous audit (`grep -oE '^codemason-[a-z-]+' crates/*/Cargo.toml` at `3953b623`). No new crate edges.
- **God files** (`wc -l` at `3953b623`):
  - `app-core/src/app/slash.rs`: 16,514 lines, 245 functions, 21 of them over 150 lines.
  - `app-core/src/app/session_ops.rs`: 7,207 lines.
  - `app-core/src/app/state.rs`: 6,084 lines.
  - `agent/src/session/processor.rs`: 6,041 lines (up from 5,327).
- **The `App` struct:** 226 fields, 218 of them public. The GUI touches 174 distinct members, and 219 test files build an `App`. Do not split it now: that would be an L car with test edits in most of those files. Fixing the per-session fields (section 2e) is the cheaper lever.
- **`slash.rs`:** one mechanical structural car is worth it. Move `spec_*` (~2.1k lines) and `team_*` (~1.3k lines) into `impl App` blocks in `app/slash_spec.rs` and `app/slash_team.rs`. Some arms are pinned to `slash.rs` by source-text guards (codeindex, mcp, the `bash` arm); see the car Z pins.

---

## 2. Defects

Ranked by impact. "Pins: none" means no test asserts the defective behaviour.

### 2a. High

| ID | V | Defect | Where | Pins |
|----|---|--------|-------|------|
| AF-01 | R | **Auto-merge carries over to a new pull request.** The rebind upsert resets `autofix_paused` and `head_sha` when the request identity changes, but not `automerge`. `autofix_add` also forces Auto-fix on. So a PR the agent opens later in an armed session is merged without the user arming it. Probe: `after rebind: automerge=true PR8 armed=true`. | `storage/src/storage.rs:2417-2430` (`ON CONFLICT ... DO UPDATE`) | none (`grep -rn automerge crates/*/tests`) |
| AF-04 | R (live) | **"Ready" and Auto-merge never fire on a repo with an idle GitHub App.** Every check suite that is not `completed` counts as in flight. On this repo, `gh api .../commits/<sha>/check-suites` returns a `claude` suite with status `queued`, conclusion `null` and 0 runs on all 6 recent `main` commits. | `agent/src/autofix.rs:683-687` | no test fixture has a queued suite |
| AC3-01 | C (trace) | **A parked `/swarm` builds its team in the wrong repository.** See section 2e. | `app-core/src/app/swarm.rs:88-91` | `test_multisession.rs:187-209` (`cwd_path` follows focus) |
| AG3-07 | C | **`/team close` leaves teammates running.** The watchdog, agent-loop and progress tasks each hold a strong `Arc<TeamManager>`, so `Drop` never runs unless `shutdown_all` is called. Production unbinds without it in three places: `/team close` (`drop_team_from_pane` then `remove_if`), `prune_stale` (`processor.rs:842`, `models.rs:1195`), and `bind` overwriting a non-live entry (`registry.rs:50`). A rebind also creates a second manager. | `agent/src/team/manager.rs:2472, 3080, 3810` | to inventory in car A |

### 2b. Medium

| ID | V | Defect | Where |
|----|---|--------|-------|
| AG3-01 | C | The tool watchdog (5,000 s) fires before the question card's own deadline (6,000 s). An unanswered AskUserQuestion therefore aborts the whole run while the card still promises a default answer. The 6,000 s constant is copied in two crates. | `agent/src/session/processor.rs:61`; `app-core/src/app/event_handler.rs:45`; `tools-core/src/askpass.rs:56-59` |
| AG3-02 | R | `indent_shift` slices by byte length. Indentation that is not ASCII (NBSP) panics: "start byte index 1 is not a char boundary". | `tools-core/src/replace.rs:606` |
| AG3-03 | R | An AGENTS.md line that is just `@"` or `@'` panics (`&rest[1..0]`). In the agent loop the panic is caught, and all project instructions silently drop out of the prompt. In the app-core path (`session_ops.rs:297`) it panics on the caller's thread. | `agent/src/agent/mod.rs:1971-1975` |
| GU-01 | C | The Template dialog is in neither GUI overlay gate. It paints over the quit confirmation and takes its Esc, and while it is open, keymap bindings and native-menu items run behind it. Both gates repeat the same six-dialog list (GU-06), which is how it drifted. | `gui/src/shell.rs:437-443, 627-628, 1218-1223` |
| AC-01 | C | GitLab provider setup: a click moves the caret but keeps the old selection, so the next keystroke deletes the stale range (Ctrl+A, click, type replaces the whole URL). The sibling arms clear the selection. | `app-core/src/app/models.rs:1128-1145` |
| AC2-01 | C | A queued prompt in a parked session resolves its `@` references against the focused session's `cwd_path`. | `app-core/src/app/session_ops.rs:1233` |
| AF-02 | C | The attempt-cap pause is written by `session_id` only, after an unguarded read. A rebind during the poll pauses the new binding. After `/autofix off` the row is left as `autofix=0, paused=1`, and a "paused" event is still sent. Every other watcher write re-checks the binding inside an IMMEDIATE transaction. | `agent/src/autofix.rs:1705-1718`; `storage.rs:3060` |

### 2c. Low

| ID | V | Defect | Where |
|----|---|--------|-------|
| AG3-12 | C | The GitLab conflict predicate counts `merge_status == "cannot_be_merged"` in `requests.rs` but not in `autofix.rs`, so the red badge and the Auto-fix wake-up disagree. The comment at `requests.rs:310` claims they agree. | `agent/src/project/requests.rs:320`; `autofix.rs:980` |
| AG3-05 | C | The team hook's stdin is written before the `HOOK_TIMEOUT` timer starts (the AG-04 shape again). It hangs only when the payload is over the ~64 KiB pipe buffer and the hook never reads. The Err arm skips `record_hook_failure`. | `agent/src/team/manager.rs:423-466` |
| AG3-04 | N | Two git-context builders have drifted. The sync one has no origin HEAD, no shortlog and ignores `NO_GIT_CONTEXT`, so `/context` counts a section the model never gets. The async one lacks `kill_on_drop`, so a timed-out git keeps running. | `agent/src/agent/mod.rs:155, 1502` |
| AC-02 | N | The "forget a removed team" reset is copied in 6 places and has drifted. Two effects are visible. `delete_leader` leaves `swarm_state` set, so `/swarm status` is stale and `start_swarm` refuses with "already active". `/team delete <name>` leaves a background view's `active_team` on the deleted team. | `cleanup.rs:600`; `slash.rs:7769, 7879, 8230, 8429`; `agent_rows.rs:812` |
| AC2-02 | C | Draining a parked session's queue runs `self.file_menu = None`, closing the `@` menu in the focused prompt. | `session_ops.rs:1195` |
| AC2-03 | C | A question is accepted from any session, but `QuestionAnswered` requires `is_current_session`. A sub-agent question answered from another surface stays pending until the 6,000 s sweep, which then sends a second answer. | `event_handler.rs:323-329` vs `:1508` |
| GU-02 | C | The draft a user types into a secret question, and its undo snapshots, stay in egui temp memory for the life of the process. They are not persisted and not painted. | `gui/src/panels/question_widget.rs:284, 299, 459-463, 513, 523` |
| GU-15 | R (egui probe) | The Rename and New session dialogs share one `TextEditState` through the same label, so Ctrl+Z in one can restore text typed in the other. Shown with an egui-level probe, not through the real dialog router. | `gui/src/material/text_field.rs:63` |
| AC-06 | C | The `UiCommand` toggles (gcf, alog, editlog, telemetry, yolo, autopilot) copy the `/command` on/off arms and have drifted in their text and status. For example, telemetry says `telemetry: on` in one and `telemetry: enabled` in the other, and yolo drops a line. Their doc says they are "identical to a typed command". | `app-core/src/app/ui_command.rs:210-388` vs `slash.rs` arms |
| AF-03 | N | `/autofix on` and the Auto-merge toggle ignore the "row changed" bool. Reporting success for a removed binding needs a second process to share the database within a very short window. | `app-core/src/app/autofix.rs:594, 651` |
| AF-05 | N | After a merge the watcher always deletes the branch. Where the repo deletes head branches itself, the two race, and the watcher can report "merged; branch not deleted". | `autofix.rs:1145-1155` |
| IN-01 | C (source) | The bench-regression guard always passes: it looks for `change/change.txt`, which criterion 0.8.2 never writes (it writes `change/estimates.json`). | `scripts/check-bench-regression.sh:52-53` |
| IN-02 | H | `benches/hot_paths.rs` uses `criterion_main!` with no `[[bench]] harness = false`, so it probably runs zero benchmarks. | `crates/codemason-agent/Cargo.toml:119-129` |
| IN-03 | C | A runtime crash marker is committed, holding a pid and an absolute local path. `.gitignore` covers `/log/`, not `scripts/log/`. | `scripts/log/panics/last-crash.json` |

### 2d. Refuted or demoted (do not fix)

| ID | Why |
|----|-----|
| AC-03 | Refuted: stopping the swarm's auto-complete job is undone within 2 s by `poll_swarm_completion`, and the open-teams check already skips live teams. |
| AF-12 | Refuted as a defect: `discussions?&per_page=` is a valid URL that GitLab accepts. Kept as a cosmetic item in car K. |
| AC-04 | Narrowed to a hypothesis: the containment check compares paths without canonicalising them, but two backstop checks remain. |
| AC-05 | Not reachable in production: both front ends run inside a tokio runtime. |

### 2e. Background-session field leaks (pass 2 and pass 3)

The shape: `App` handles a parked session's event by swapping `self.session`, but app-level fields that mean "the current session" are not swapped. AC2-01, AC2-02 and AC2-03 above are instances. The full sweep is in `target/temp/deep-refactor3/area-appcore-pass3.md`, and its rows are folded into car E.

**Pass-3 rows** (traced, not run; the call-graph data is in `p3_reach.txt` and `p3_origin.txt`):

| ID | Sev | Defect | Where |
|----|-----|--------|-------|
| AC3-01 | **high** | `/swarm` is started in session A, then A is parked. The decomposition result is applied while A is parked, and the team leader, the teammates and the team store are created in the focused session's project, because `swarm_working_dir` returns `self.cwd_path`. Agents then edit the wrong repository. | `app-core/src/app/swarm.rs:20-21, 53, 88-91`, reached from `sessions.rs:709` |
| AC3-02 | med | A parked swarm's unblock and completion polls look up the team in the focused project and do not find it. The swarm is finalised with a 0/0/0 tally, and its open tasks are not closed. | `swarm.rs:28-30, 362, 535, 558, 576-583`, reached from `sessions.rs:711` |
| AC3-03 | med | A `team_create` result or a `TeammateSpawned` event in a parked session loads the team from the focused `cwd_path`. `active_team` stays unset, so the team strip never appears. | `event_handler.rs:2196-2201, 2486-2497` |
| AC3-04 | med | A queued slash command drained in a parked session has three effects: it runs against the focused project's commands, agents and `cwd_path`; it closes the focused `/` menu; and a bare `/agent` opens its picker over the focused view. | `session_ops.rs:3789`; `slash.rs:14262, 14312, 4782, 4779, 4352` |
| AC3-05 | low | Only `status` is saved and restored around the swap. Parked work re-arms `status_set_at` and `status_snapshot`, so the focused session's short-lived status message never goes back to "ready". | `sessions.rs:635, 669, 715`; `event_handler.rs:1324-1325`; `compress.rs:57-58` |
| AC3-06 | low | A parked session opens the focused view's Teams popup (`show_teams`). That it can also close the popup is a hypothesis. | `event_handler.rs:2202, 2529, 3511-3512`; `swarm.rs:130` |

Checked and safe:
- the keyed maps (`pending_tool_args`, `tool_step_map`, the step counters, `sid_to_display_name`);
- the global registries;
- `notify_attention` and the Auto-fix path, which already read `session.directory`, the correct pattern.

**Canonical fix (car E):**
1. Add one `App::session_dir()` accessor that returns `session.directory`, falling back to `cwd_path` when empty.
2. Route through it every directory read that is reachable during the swap: `swarm_working_dir`, `event_handler.rs:2196` and `:2486`, AC2-01's `ref_root`, and `schedule_context_snapshot_refresh`.
3. Make the two background swap sites save and restore one small focused-UI bundle (`status`, `status_set_at`, `status_snapshot`, `file_menu`, `slash_menu`, `show_teams`), not `status` alone.
4. Keep queued slash commands in the queue until their session is focused. The command and agent lists for each project cannot be swapped cheaply, because `switch_project_services` opens code indexes and MCP.

**Pins:** keep these green:
- `test_multisession.rs:101` (extend it to cover `status_set_at`/`status_snapshot`);
- `test_multisession.rs:187-209` (`cwd_path` follows focus);
- `test_status_expiry.rs:21-53`;
- the swarm suites, which run focused, so the fallback keeps them passing;
- `test_ms04_tui_source_guards.rs:40`, which reads `session_ops.rs`.

**Loop status:** pass 3 swept this one shape across every path reachable from the two swap sites. No other area had a pass that found a new shape. The next audit should start with a fresh pass over `slash.rs`, the largest file that no pass here read end to end.

---

## 3. Measured or counted performance waste

| ID | V | Waste | Where | Fix |
|----|---|-------|-------|-----|
| GU-03 | C | The Template dialog re-reads every template file on every frame while it is open. The comment says it is "a directory read". | `gui/src/dialogs/template.rs:139-147` | Read once on open; refresh on an explicit reload |
| AF-06 | counted | At least 9 forge calls per GitHub binding per poll. `GET /user` is repeated for every binding that shares a token, and a rate limit gets no backoff. About 9 bindings use up the 5,000/h budget at the default 60 s poll. | `autofix.rs:619-894, 764, 1336-1346` | Cache `/user` per token per poll; back off on 403/429 |
| GU-04 | traced | `take_anchored_entries` rebuilds the transcript entry list and marks the offsets dirty on every frame: O(n) per idle frame. | `gui/src/panels/messages.rs:1251, 1332-1343, 1621` | Rebuild only when the transcript generation changes |
| AG3-13 | traced | The anchor estimate runs twice per successful step: once uncached, once memoised. | `agent/src/session/loop_steps.rs:1227`; `processor.rs:3202` | Use the memoised value |
| AC2-13 | H | `team_member()` loads every non-active team from disk on each call. | `event_handler.rs:3528` | Measure first |

---

## 4. Infra / hygiene

- IN-01, IN-03, IN-06 and IN-07 are **done**; IN-02 is **dropped** (section 2c, car L).
- **IN-04 (done, D-05 approved 2026-12-06):** stray files with no references, all from the initial commit:
  - `slice_panic.rs` (already marked for deletion at `docs/reports/code-audit.md:195`);
  - `spec.json`, `skills-lock.json`, `CleanAllProjects.sh`;
  - `scripts/fedora-dnf-grafana-repair.sh`, `scripts/install-artcraft-*.sh`, `scripts/research_baseline.sh`, `scripts/count_modules.py`.
- **IN-05 (done, D-05 approved 2026-12-06):** two overlapping, stale crate inventories (`CRATE_INVENTORY.*`, `crates-inventory.*`) and `function-counts.*`. They hold absolute local paths, and their `.md` files are root files that the AGENTS.md list does not allow.
- **IN-06 (done):** two different `count_functions.py` (in `tools/` and `scripts/`), each with its own doc. The older one is now `scripts/count_definitions.py`; both are kept because neither is a superset, and `tools/README.md` already framed them as a canonical counter plus an independent cross-check.
- **IN-07 (done):** normal dependencies were still declared with literal versions where a workspace entry would keep them in step:
  - flate2/tar (3 crates);
  - tree-sitter plus 16 grammars (app-core and codeindex, which must move together);
  - resvg and which;
  - `libc` in types, which ignored the workspace entry.

- **IN-10 (found in the #174 review):** test scratch goes to the system temp directory, which AGENTS.md ("Temporary Files": no `/tmp`; use `target/temp`) rules out. Counts are at `3be1258b`, with `P='TempDir::new\(\)|tempdir\(\)|std::env::temp_dir\(\)'`:
  - **1,247 calls:** `grep -rhoE "$P" crates/*/tests tests | wc -l`.
  - **319 files:** `grep -rlE "$P" crates/*/tests tests | wc -l`.
  - **Per crate:** `grep -rhoE "$P" crates/<crate>/tests | wc -l`. The largest are agent (456), app-core (149), research (136), tools-core (105), tools-extended (72) and tools-vcs (68).
  - **Against a commit rather than the working tree,** the same counts come from `git grep -hoE "$P" <commit> -- ':(glob)crates/*/tests/**' ':(glob)tests/**'`. A plain `crates/*/tests` pathspec does not recurse in `git grep`.

  136 of the calls are `std::env::temp_dir()` joins (`grep -rhoE 'std::env::temp_dir\(\)' crates/*/tests tests | wc -l`). These often use fixed names, so they can collide across concurrent nextest processes.

  The canonical owner is one helper per crate in its `tests/all.rs` over `tempfile::Builder::new().prefix(..).tempdir_in(<target/temp>)`. app-core and gui already have it: `scratch_tempdir` at `crates/codemason-app-core/tests/all.rs:718` and `crates/codemason-gui/tests/all.rs:273`, rooted at `codemason_app_core::app::workspace_scratch_dir()`. Effort: L, as one mechanical commit per crate.

---

## 5. Safe backlog (behaviour-preserving, frozen tests)

| ID | Candidate | Canonical owner after | Pins | Effort |
|----|-----------|-----------------------|------|--------|
| AF-07 | The "still bound and on" SQL check is copied 5 times, and the "woken at this commit" query twice. The AF-02 fix needs the same check, so add one helper first. | `storage.rs` private helper | none (private) | S |
| AG3-12b | `requests.rs` re-implements `github_get` and the conflict and CI predicates from `autofix.rs`. | One forge-predicate module in `agent` | `requests.rs` tests; the autofix watcher mocks match on path | M |
| AF-08 (part) | The `PR #12` label is built in 6 places, the mode in 3 and the attempt-kind list in 3. `TriggerKind` is not used for any of them. | `codemason_types` / agent `autofix` | `test_autofix_panel.rs:12` imports `request_label` and asserts its unknown-forge fallback; keep it as a re-export | S |
| AF-09 (agent) | A one-line wrapper around `AutofixBinding::is_watched`. | the method | `autofix_status.rs:36` (the app-core copy is blocked) | S |
| AF-13 | `current_branch` exists twice, one sync and one async. | one async helper plus `block_in_place` at the call site, or the reverse | none | S |
| AC-06 | Route the six `UiCommand` toggles through the slash arms, whose text is the pinned contract. | `slash.rs` arms | slash message asserts (the contract); ui_command tests, to re-check per toggle | M |
| AC-09 | The Rename and New session dialogs duplicate `session_name`, `fail` and the paste loop. | one helper in app-core | tests on both dialogs | S |
| AC-12 | Three team-directory resolvers, each with its own set of roots. | `TeamStore` | to inventory | M |
| GU-05 | Spec Implement and Template re-implement `pickers::entry_list_with`. | `dialogs/pickers.rs` | gui dialog tests | S |
| GU-06 | One `gui_overlay_open(ctx)` used by both gates (car F, with GU-01). | `shell.rs` | `test_ribbon` | S |
| GU-07 | The red error line is hand-built in 4 dialogs. | `material::feedback` | material tests | S |
| GU-08 | `ButtonFocus` and `ControlFocus` are near-copies. | one type | widget tests | S |
| GU-09 (part) | `dialogs::send_slash` has had zero callers since `7c77198d`. | (delete) | none for `send_slash` itself | S |
| GU-12/13/14 | A forwarding `paint_badge`; `holds_keyboard` evaluated twice per frame; the "scan incomplete" text built twice. | in place | none | S |
| AC2-06/07/08 | An unreachable `background.find` anchor branch (x2); a 24-line step/substep duplicate; a double insert in `load_session` and the unused `_short_sid`. | in place | none | S |
| AC2-11 | Two pub fns with no callers: `team_member_session_id_by_agent_id`, `PluginStoreBrowser::scroll_results_by`. | (delete) | `grep` across crates, src and tests is empty | S |
| Lying comments | AF-10, AF-11 (help text "Auto-fix never merges"; "TUI"; "default merge method"), GU-11 (x3), AG3-08, AG3-09 (x4, including the error text shown to the model at `structured_memory.rs:437`), AG3-10, AG3-11 / AC2-09, AC-08, AC-10, AC-11, AG3-06 (the `permissions.md` §10 list) | the code and the docs | re-grep the tests for each changed string | S |
| Monster fns | `run_tool_phase` 921 (blocked, see 6); `spawn_teammate_internal` 480; `execute_slash_command_inner` 379; `apply_input_action` 321 (deliberate, car 19); `slash_router` 313; `slash_dirs` 312; `github_snapshot` 275; `SessionsView::show` 236; `commit_member_status` 228; `start_watchdog` 207; `draw_blocks` 185; `advance_spec_impl` 184; `prompt_ui` 173 | phase helpers in the same file | `test_plan_approval_gate.rs:300` looks for one literal in `manager.rs` | M each |

Re-derive function lengths by brace counting: `awk -f target/temp/deep-refactor3/fnlen.awk <file>` (or `fnlen.py`).

---

## 6. Blocked by pins (needs a test-edit-sanctioned ticket)

| ID | Candidate | Pin |
|----|-----------|-----|
| GU-09 (rest) | Remove `take_slash_commands` and the always-empty slash queue. | `test_store_dialog_gui.rs:22, 104, 334` |
| GU-10 | `material::list::dense_link` has had no production caller since `92a8cfc3`. | `test_material_list.rs:224` |
| AC-07 | Replace the two hand-rolled single-line editors with `InputField`; this is the root of AC-01. | tests build `GitLabSetup { url_selection, .. }` (40 uses); gui `test_dialogs_more` (15) |
| AF-08/09 (app-core) | `request_label` and the `is_watched` wrapper in app-core. | `test_autofix_panel.rs:12, 130, 366-372, 729-750` |
| AC2-12 | 18 pub fns that only tests call, plus the `resolve_default_index` forwarder (class TL-22, deliberate last time). | `target/temp/deep-refactor3/p2/testonly.txt` |
| `run_tool_phase`, `finish_text_only_step` | Decompose. | `processor.rs` is read as text 14 times across 7 test files, and `test_approval_blocks_result` checks exact indentation |
| Car Z | Move the `slash.rs` spec and team arms into new files. | codeindex guard tests, `test_block_in_place_guard`, `check_tool_rename.py:655, 663`, and one `silent-error-baseline.txt` entry |


### Car Z test-edit list (2026-12-06)

**Approved by the owner, all items (2026-12-06).** Pins re-derived at `a43277cb`. Every edit below is listed in advance; nothing outside this list may be touched. Each item is approved or rejected on its own.

| # | Item | Production change | Test edits needed | Assertions removed |
|---|------|-------------------|-------------------|--------------------|
| Z1 | `slash.rs` move | Move the team arms (`slash_team` to `team_focus`, lines 7158-8575) and the spec arms (`slash_spec` to `spec_feedback`, lines 9646-11852) into `app/slash_team.rs` and `app/slash_spec.rs`, as `impl App` blocks | **None.** The pins listed above all sit outside these ranges: the one `Handle::current()` site the block_in_place guard checks (line 3616, `handle_prompt_render`), the one silent-error baseline site (6680), the `/bash` rename exemptions and the codeindex windows. Optional, comment only: `test_govcreate_dispatch.rs:2` names "the `/spec` arm of `slash.rs`" | none |
| Z2 | GU-09 rest | Delete `dialogs::take_slash_commands`, `slash_id` and the `lines` loop in `shell.rs::run_dialog_keys`. Nothing writes to that queue | `test_store_dialog_gui.rs`: drop the import (22), the `slashes` rig field (59, 104, 109) and the assertion at 333-337 | 1: "no slash text was queued". Once the queue is gone, no slash text can be queued at all, so the property holds by construction. The neighbouring `keys.is_empty()` assertion stays |
| Z3 | GU-10 | Delete `material::list::dense_link` and its two doc references (`list.rs:85, 742`) | `test_material_list.rs`: drop `dense_link` from the import (13) and delete `test_material_dense_link_is_a_clickable_link` (228-250) | 1 test (3 assertions). **Alternative:** keep `dense_link` as a Material component with no caller yet (AGENTS.md "Material First"), and drop Z3 |
| Z4 | AF-09 (app-core) | Delete `autofix_panel::is_watched`; its one caller (`autofix_panel.rs:690`) calls `binding.is_watched()` | `test_autofix_panel.rs`: drop `is_watched` from the import (13); rewrite the calls `is_watched(&x)` as `x.is_watched()` at 203, 1183, 1189, 1194 and 1200; drop 1179, which is 1180 once rewritten | 1 duplicate (1179 = 1180 once rewritten). All four conditions stay pinned |
| Z5 | AF-08 (app-core) | **Superseded**: `request_label` already lives in `codemason_agent::autofix` (#183), and app-core and its test import that one | none | none |
| Z6 | AC-07, GitLab setup | `ProviderSetupStep::GitLabSetup`'s `url_input/url_cursor/url_selection` and `token_*` become two `InputField`s (`url`, `token`). This removes `GitlabFields`, `gitlab_remove_selection` and the paste copy in `models.rs` | Mechanical, every value kept: build with `url: InputField::with_text(..)` (plus `set_selection` / `set_cursor` where a test seeds them), and read through `url.text()`, `url.cursor()`, `url.selection_range()`. Uses: `test_gitlab_setup_unicode.rs` 25, `test_session_models_state_deep.rs` 16, `test_input_deep3.rs` 8, `test_input_deep2.rs` 7, gui `test_provider_dialog_masking_gui.rs` 6 | none, provided `InputField` gives the same caret and selection result for each key. A test that disagrees stops the item for review instead of being edited |
| Z7 | AC-07, project properties | `ProjectProperties`'s `description/caret/selection` become one `InputField`. This removes `edit_key`'s hand-rolled arms and `remove_selection` | Same mapping: gui `test_dialogs_more.rs` 19 uses, gui `test_material_dialogs.rs` 4 | none, same condition as Z6 |

Validation per item: the touched crates' suites pass with only the listed edits. Z2 to Z4 are deletions: `grep` across `crates`, `src` and `tests` comes back empty afterwards. Z6 and Z7 each keep `test_gitlab_setup_{url,token}_click_drops_the_selection` (the AC-01 tests) passing unchanged. Effort: Z1 about 1 h; Z2 to Z4 about 30 min together; Z6 and Z7 an afternoon each.
---

## 7. Owner decisions

| ID | Question |
|----|----------|
| D-01 | AC2-04: should a sub-agent's permission prompt reach the user when its parent session is focused? Today it is ignored and the agent is denied after 120 s. The app-core side is traced; whether a sub-agent can reach a prompt at all is unproven. **Yes, in the parent's dialog** (owner, 2026-12-06). Proven reachable: a read-only call with no matching rule (for example a read outside the working directory) and a forced checkpoint still prompt in a sub-agent run. The request is now queued in the nearest open ancestor session (focused or background, walking through intermediate sub-agents), keeps the child's session id so the reply binds to the sub-agent, and is labelled `[sub-agent <name>]`. Fixed with `test_subagent_permission_route.rs` (3 of its 4 tests fail without the fix; the unrelated-session case passes both ways). |
| D-02 | AG3-06: should a global Deny rule on `memory_forget` beat the hardwired approval of memory tools? Today the hardwired list wins, and this is documented at stage 1 of `permissions.md`. **Yes, for all three memory tools** (owner, 2026-12-06): an explicit `deny` rule matching a memory call refuses it, checked just before the hardwired approval; with no matching rule they are still approved without a prompt. Fixed with `test_memory_tool_deny.rs` (the two deny cases fail without the fix); `permissions.md` section 10 updated. |
| D-03 | AG3-11: `recommended_option_index` matches a substring, so an option labelled "not recommended" becomes the default. Should it match a whole word or a marker? **Whole word, skipping a negation** (owner, 2026-12-06): `recommended` counts as a whole word unless `not`, `non` or `never` is the word before it; a marker-only rule would have broken the documented `Recommended: clippy` form. Fixed with `test_recommended_option_index_skips_a_negated_recommendation` and `..._needs_the_whole_word` (both fail without the fix). |
| D-04 | AC2-10: `event_handles_pending_args` says the drain "must not run after" these events, but the caller drains exactly when it returns true, and this goes back to the initial commit. Which is intended? **Neither: drain before every event** (owner, 2026-12-06). The predicate is removed, so a leaked buffer is applied on the next event of any kind; the drain returns at once when the buffer is empty. Fixed with `test_pending_args_drained_by_any_next_event` (fails without the fix). |
| D-05 | IN-04 and IN-05: delete the stray root files and stale inventories? **Yes** (owner, 2026-12-06): all 14 deleted in car L. |
| D-06 | AC2-05: the permission metadata hard-codes `timeout_secs: 120`, while a forced checkpoint waits the configurable `checkpoint_timeout_secs`. Carrying the real value needs a new event field (M). **Yes** (owner, 2026-12-06): `PermissionRequested` gained `timeout_secs: Option<u64>` (serde default, omitted when `None`); the prompt, the tool-repeat guard and `team:spawn_override` report their real wait, and the app queues it (`None` keeps 120). Fixed with `test_request_reports_the_checkpoint_timeout` and `test_permission_requested_event_queues_the_requested_timeout` (both fail without the fix); 16 test initializers gained `timeout_secs: None`, with no assertion changed. |
| D-07 | Still open from the last audit: O-05 (live Bedrock and Gemini credentials) and CO-16. |

---

## 8. Deliberate: do not fix

| Item | Why |
|------|-----|
| Everything in section 8 of the 2026-11-27 report | Not reopened. |
| No "ready" notice for a commit the session was woken about | Documented at `autofix.rs:1613` and in SPEC. |
| Several watcher processes sharing one database | The dedup and claim tokens are built for it. |
| PR conversation comments and GitLab notes that cannot be resolved do not block "ready" | By design. |
| `create_builtin_agents` (339 lines) | A data literal. |
| `handle_focused_event`, `apply_input_action` | One exhaustive match each (cars 19 and 24); splitting them needs `_ =>` arms. |
| `execute_slash_command_inner` | One dispatch `match` over the command word (car M); its arms already call one handler each. |
| GU-17: Sessions rows use plain `Button::selectable` | `docs/NEWUI.md:215`: the sidebar keeps its own rows. |
| IN-08: a literal `tokio` in types and specs | Keeps their features narrower than the workspace's `full`. |
| IN-09: 44 crates resolved at two versions | Each older copy comes from an upstream dependency. |
| Splitting `App` | 219 test files build it (section 1); fix the per-session fields instead. |

---

## 9. Cleanup train ledger

Statuses: `Proposed`, `Approved`, `In progress`, `Blocked`, `Superseded`, `Done`, `Rejected`. One car is one PR, in order. Each car states its preserved behaviour, re-derives its counts at its own branch point, and stops if it would need a test edit outside the structural car.

| Car | IDs | Preserved behaviour | Validation | Status |
|-----|-----|---------------------|-----------|--------|
| A. High defects | AF-01, AF-04, AG3-07, AC3-01 (+AC3-02, same swap site) | A same-request rebind keeps Auto-merge; a suite with runs, or a young run-less one, still holds "ready"; `cwd_path` still follows focus outside the background polls | Locking tests, each shown to fail with its fix reverted: `test_automerge_rebind` (2 of 3), `test_autofix_watcher_github_ready_ignores_an_idle_app_suite`, `test_team_registry_*_stops_*` (3), `test_swarm_parked_session`; storage, agent, app-core and gui suites; clippy; gates | **Done** (PR #172, merged as `f97fd8e1`). The review added three fixes to AG3-07: `/team close` runs `shutdown_all` so members end `Stopped` on disk; a terminal `stopped` flag refuses late spawns; dispatched tool tasks abort with their turn (`AbortTaskOnDrop`) |
| B. Panics | AG3-02, AG3-03 | ASCII inputs unchanged; `@""` and quoted paths unchanged | `test_replace_non_ascii_indent` (the NBSP case fails without the fix; the ASCII shift case passes before and after), `test_lone_quote_include_stays_literal` (fails without); tools-core, agent and app-core suites; clippy; gates | **Done** (PR #174, merged as `17729d14`). The review moved the new test's scratch under `target/temp`, which raised IN-10. Also logs a failed instruction load at `agent/mod.rs` instead of swallowing it, since that is what hid AG3-03 |
| C. Deadlines and child processes | AG3-01, AG3-05, AG3-04 | In-limit hooks and questions unchanged; the async git section is byte-identical | `test_answer_deadline` (the delayed-question case fails with the extension removed), `test_timeout_covers_a_stdin_payload_the_hook_never_reads` (hung past 40 s without the fix), `test_git_context_sync_matches_the_agent_loops_sections` (failed before the fix); agent, app-core, tools-core and gui suites; clippy; gates | **Done** (PR #177, merged as `5de5222b`; the review revised AG3-01 to a question-aware watchdog, and the same PR fixed the Windows verification-gate test #176 broke). AG3-01 (revised in the #177 review): the watchdog keeps its 5000 s base and extends to `TOOL_QUESTION_WINDOW` past every `QuestionRequested` for the session, which also covers a sudo prompt raised late in a long Bash call. The 6000 s deadline chosen in `d40d3a66` is kept. AG3-05 Err arm: **Deliberate**, because a wait I/O error is not one of FR-019's three "never ran" outcomes and recording it would need a new ledger reason token. AG3-04: `kill_on_drop` is review-only, because a timed-out git cannot be produced on demand |
| D. Auto-fix correctness | AF-02 (with the AF-07 helper), AF-03, AF-05, AG3-12 (with AG3-12b) | Watcher events unchanged for a stable binding; the SQL text of every guarded write is unchanged | `test_autofix_pause_guard` (3, fail unguarded), `test_autofix_watcher_gitlab_legacy_cannot_be_merged_wakes_on_conflict` and `test_autofix_watcher_automerge_leaves_the_branch_to_a_repo_that_deletes_it` (each fails without its fix); storage, agent, app-core and gui suites; clippy; gates | **Done** (PR #178, merged as `cd174d70`). AF-03 is review-only, because the race needs a second process inside one call. AF-05 reads `delete_branch_on_merge` rather than matching the 422 text. AG3-12b: `github_get` and `api_error` are removed in favour of `requests::github_list` and `FetchError::from_api` |
| E. Per-session state | AC3-01 (high, first), AC3-02..06, AC2-01, AC2-02, AC2-03 | Focused-session behaviour unchanged; `cwd_path` still follows focus | `test_parked_session_state` (5: the parked team strip and Teams popup, status expiry across a parked turn end, the parked slash queue, the focused `@` menu, a sub-agent answer from another surface; each fails with its fix disabled); `test_swarm_parked_session` (car A) covers the parked swarm's directory; app-core and gui suites; clippy; gates | **Done** (PR #179, merged as `6ea63795`). The review added: the focus wait clears only once the drain passes its boundary guards, so a compaction started before housekeeping postpones the command instead of stranding it. Both swap sites use one scoped helper (`App::enter_background`/`leave_background`) that saves and restores `status`, `status_set_at`, `status_snapshot`, `slash_menu`, `file_menu`, `show_teams` and `cwd_path`, and moves `cwd_path` to the parked session's directory, so no `session_dir()` accessor was needed: every read in step 2 follows `cwd_path`, and the swarm suites keep their `cwd_path`-only root. Queued slash commands wait for focus (`SessionView::queue_awaits_focus`, resumed by housekeeping). AC2-03: `QuestionAnswered` is no longer gated on the focused session |
| F. GUI defects | GU-01 (with GU-06), GU-02, GU-15, AC-01 | Dialogs look and route the same when nothing else is open | `test_template_dialog_yields_to_the_quit_confirmation`, `test_template_dialog_counts_as_an_overlay` (GU-01/06), `test_gitlab_setup_{url,token}_click_drops_the_selection` (AC-01), `test_an_answered_secret_question_leaves_no_draft_in_memory` and `test_a_secret_question_settled_elsewhere_leaves_no_draft_in_memory` (GU-02), `test_new_session_and_rename_name_fields_keep_their_own_editor_state` (GU-15); each fails with its fix disabled; app-core and gui suites; clippy; gates | **Done** (PR #180, merged as `ce24b72e`). The review moved GU-02's cleanup off drawing: `question_widget::reconcile` runs each frame and drops the state of any question no longer pending, so one that ends off-screen or parked keeps no draft. A pre-existing flake (`test_effective_snapshot_prefers_cache` read the checkout's live git status) was fixed in its own commit. GU-06: one `dialogs::overlay_open` serves the key router and the native-menu gate, and the Template dialog is drawn inside the quit-confirmation gate. GU-02: `question_widget::forget` drops the draft and the editor state when the question is answered here and when its settled record is drawn. GU-15: `outlined_bound_field_with_id`, with `rename::name_field_id` and `new_session::name_field_id`. AC-07 (replace the hand-rolled editors) stays a separate item |
| G. Team state | AC-02 (`forget_removed_team`), AC-12 | Same messages per command | `test_team_forget` (4: a deleted leader's swarm state, a parked view's open team after `/team delete`, another project's same-named team left open, the focused teammate cleared by its own team; each fails with its fix disabled); app-core and gui suites; clippy; gates | **Done** (PR #184, merged as `b376cc66`). The review scoped the removal reset to the removed team's folder (a view is cleared only when its directory resolves the name to that folder), and cleared the focused teammate by its own team key. A pre-existing Windows flake (the 1 s `bash -n` check ran before the static layers and could name the wrong one) was fixed in its own commit. AC-02: one `SessionView::forget_team` (active team, members, focused teammate, task counts, message counters, swarm state), applied to every view by `App::forget_removed_team` for the removal paths (`/team delete`, `/team cleanup`, its force path, Cleanup) and by `delete_leader`; `/team close` applies it to the focused view only, because the team stays on disk. AC-12: inventoried, no change. `find_team_dir`/`load_by_name`, `list_teams_checked` and `leader_team_dir` all read the same two roots (`find_project_teams_dir` then `global_teams_dir`; Cleanup calls `list_teams_checked` once per session directory). They differ by policy (first match wins; every match; exactly one match led by the session, for a delete), which is deliberate |
| H. UiCommand drift | AC-06 | The slash wording is the contract | `test_ui_command_toggle_parity` (each of the six toggles, on and off, against its typed command: transcript text and status; fails at `telemetry on` without the fix); the slash message asserts unchanged; app-core and gui suites; clippy; gates | **Done** (PR #185, merged as `e193e1f0`). The six toggles call their slash arm (`handle_gcf_command`, `handle_alog_command`, `slash_autopilot`, `handle_editlog_command`, `handle_telemetry_command`, `slash_yolo`) with `on`/`off`, and the six `set_*` copies are removed. Drift found: telemetry (text and status) and YOLO (a dropped line); the other four matched |
| I. Perf | GU-03, GU-04, AF-06, AG3-13 | Same results | `test_template_dialog_reads_the_templates_once_on_open` (GU-03), `test_message_view_idle_frames_do_not_rebuild_the_offsets` (GU-04, an offset-rebuild counter), `test_usage_anchor_uses_the_memoised_estimate` (AG3-13, a full-estimate counter), `test_autofix_watcher_reads_the_token_user_once_per_poll`, `test_autofix_watcher_stops_asking_a_rate_limited_host` and `test_autofix_watcher_a_rate_limited_log_read_stops_the_host` (AF-06, mock-server request counts); each fails with its fix disabled; agent, app-core and gui suites; clippy; gates | **Done** (PR #186, merged as `65c66214`). GU-03: the dialog holds the templates read on open (`Arc`, so the per-frame copy is cheap); reopening reads again, and no reload button was added. GU-04: the lift-and-replace is skipped while nothing is anchored; a transcript that has questions or plans still remakes them each frame, by design (FR-030). AG3-13: the turn's `RequestTokenTracker` is lent to the step, so the stream's anchor and the caller's are both memoised. AF-06: one token-user lookup per forge host per poll; a rate-limited host is skipped for the rest of the poll, whether the limit came from the snapshot or a job-log read (the #186 review; the CI wake-up still goes out without its log), and is not asked to auto-merge. The cross-poll backoff came separately from #183 (per binding, doubling, or the forge's `Retry-After`); the two compose |
| J. Docs and lying comments | section 5 "Lying comments" | Text only (plus the model-facing error at `structured_memory.rs:437`) | The links this car touches resolve under `cargo doc` (the crates carry about 240 older rustdoc warnings, which CI does not check: not fixed here); the tests re-grepped for each changed string (only `not found in this project` is pinned, and it is kept); storage, tools-core, agent, app-core and gui suites; clippy | Done (PR #187, merged as `ace170ce`). Text only: AF-10 corrects the comment (the tab still counts distinct requests; counting rows would change behaviour); AG3-10 documents that `deprecated_alias_for` returns the first declared alias, without changing it; AC-08 marks the rename dialog's guards as redundant rather than removing them (code removal is car K's); AC-10's second claim was wrong (the #187 review): `spec_index` and `discover_specs` both list an unparsable status as `Draft`, so only the broken links changed; the `swarm_team_test.rs` rename (AC-11) is not done. The approval log line now says "a hook or security analyzer approval", since both reach it |
| K. Small duplicates and dead code | AF-08 (part), AF-09 (agent), AF-12, AF-13, AC-09, AC2-06/07/08/11, GU-05, GU-07, GU-08, GU-09 (part), GU-12/13/14 | The suites pass unchanged; no test edits | each touched crate's suite | Done (PR #188, merged as `b0b23ae0`, with two Windows Cleanup path fixes from main's rework). AF-08 and AF-12 were already fixed on main by #183; GU-07 was already done (`material::dialog::dialog_error`). `current_branch` now lives once in `codemason_tools_vcs::git` (AF-13). GU-05 adds a `share` argument to `entry_list_with` so the spec and template lists keep their 0.5 height. AC-09's two `fail` helpers write different dialogs' fields and stay. GU-09 removes `send_slash` only (`take_slash_commands` is pinned) |
| L. Infra | IN-01, IN-03, IN-06, IN-07 (IN-02 dropped; IN-04 and IN-05 after D-05) | Same build | `cargo metadata --locked` (graph and `Cargo.lock` unchanged); `cargo check --locked` on the touched crates; `scripts/count_definitions.py --self-test` | **Done**: IN-01, IN-03, IN-06 and IN-07 earlier; IN-04 and IN-05 after D-05 (14 files deleted, car-L branch). IN-02 is **dropped with PERF-078**: it is a bench whose `[[bench]]` target was never registered, and with no perf gate there is nothing for that bench to feed. The bench half of the old validation (`cargo bench --no-run`, a non-vacuity run of the bench guard) went with it |
| M. Monsters | section 5 monster rows, one function per commit | Same behaviour | each crate's suite, unchanged (agent 3037, app-core 3798, gui 1025); workspace clippy; every `scripts/check-*.sh` | **Done** (car-M branch, 10 commits). Lengths re-derived at `6d5c9885`, before and after: `spawn_teammate_internal` 498 to 168 (its agent loop is now the `TeammateTurns` task, longest method 55); `commit_member_status` 228 to 79; `start_watchdog` 207 to 30; `github_snapshot` 320 to 147 (forge requests keep their order); `slash_router` 313 to 60; `slash_dirs` 312 to 75; `advance_spec_impl` 184 to 113; `draw_blocks` 185 to 137; `prompt_ui` 173 to 105; `SessionsView::show` 244 to 162. `execute_slash_command_inner` (379) is **Deliberate**: one dispatch `match`, like `handle_focused_event` (section 8). The `/dirs` help literal stays inline because its indentation is part of the text; a string check confirmed no moved arm carried such a literal |
| T. Test scratch out of `/tmp` | IN-10 | Same assertions; only where fixtures live changes | Re-derive the count at the branch point; per crate, the suite passes unchanged and its count goes to 0; a guard script (`check-test-scratch.sh`) fails on a reintroduced call; non-vacuity: seed one call and show the guard fails | **Superseded** by the test-scratch sweep merged to `main` alongside #177 (16 crates gained `tests/target_temp.rs`; the tests that need a directory outside any repository keep the system temp dir, with a comment). The planned guard script was not part of that sweep |
| Z. Structural | section 6 (GU-09 rest, GU-10, AC-07, AF-08/09 app-core, the `slash.rs` move) | Every sanctioned test edit listed in advance, then approved; guard rewrites get a non-vacuity proof | full workspace suite | **Done** (PR #191, merged as `6972c7f3`): Z1-Z4, Z6 and Z7 shipped as one commit each, plus a review fix (an empty GitLab paste still removes the selection); Z5 superseded by #183. The test-edit list (section 6) was approved in full on 2026-12-06; Z7 also needed the same `.text()` accessor change in gui `test_project_menu_gui.rs` (4 lines, no assertion changed), which the list missed. app-core + gui 4822/4822, workspace clippy, fmt and every `scripts/check-*.sh` pass |
| - | Section 7 | - | - | Owner decisions |
| - | Section 8 | - | - | Deliberate |

### Prevention decisions (planned)

- **Car A:** Guard added: one locking test per defect. Car A fixed AC3-01 at the background-poll swap site only (`poll_background_sessions` moves `cwd_path` to the parked session's directory for the polls). The other swap site, and the `session_dir()` accessor, remain car E's. Pin met: the swarm suites set `app.cwd_path` alone as the swarm root, so `swarm_working_dir` could not switch to `session.directory` without editing them.
- **Car B:** Guard added: non-ASCII fixtures.
- **Car C:** Guard added: one constant for the question deadline, with a test that it is below the watchdog.
- **Car D:** Ownership recorded: one forge-predicate module, so the badge and the wake-up cannot drift.
- **Car E:** Ownership recorded: the per-session fields move onto the session (or into one scoped swap helper).
- **Car F:** Guard added: one overlay predicate tested over every dialog's `is_open`.
- **Car T:** Guard added: a `scripts/check-*` grep over `crates/*/tests` and `tests/` for the system-temp calls. A source grep is justified here, because the rule is textual and nothing else enforces it.
- **Cars G to M:** No guard justified unless the car finds one; the crate suites prove the results are unchanged.

---

## 10. Lessons for the next audit

- **A git worktree nested inside the main checkout sees the main checkout's ignored state.** Found while verifying car A: the 11 Cleanup tests (`test_cleanup_command`, `test_cleanup_dialog_gui`) listed the developer's real `.codemason/teams` folders. Three routes led there: the process cwd, the upward `.codemason` search (`find_project_teams_dir`), and the git work tree of the session directory (`target/` is inside the repository). The tests pass on a clean CI checkout and fail on any machine that has run a swarm. Fixed in its own commit by pinning the launch directory to a fresh repository under `target/temp`; no assertion was changed. A fixture under `target/temp` is not isolated from the enclosing repository.

- **Fix commits cluster.** Auto-fix had 30+ fix commits in a week, and the defects that remain sit in the same functions. `git log --oneline <base>..HEAD -- <file> | wc -l` is a good first triage signal.
- **Check a forge assumption against a live repo when you can.** AF-04 was a hypothesis until one `gh api` call on this repository showed the stuck suite on every commit.
- **Swapping state is not owning it.** A multi-session refactor that swaps one field leaves every other "current" field global. Sweep for the shape, not the instance (section 2e).
- **Refute before you report.** The verifier refuted 2 of 18 defect claims and narrowed 7. Section 2 states the narrowed forms.
