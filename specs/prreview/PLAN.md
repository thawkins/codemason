---
spec_id: prreview
---

# Implementation Plan: `/review` - Copilot-Style Pull Request Review

**Spec:** [SPEC.md](SPEC.md) · **Test plan:** [TESTPLAN.md](TESTPLAN.md)

## Overview

The work is built from the bottom up, and nothing posts to GitHub until the engine is
tested:

1. **Settings and record.** `vcs.review` in `codemason-config`, and the `pr_reviews`
   table in `codemason-storage`.
2. **Engine.** A new module, `crates/codemason-agent/src/pr_review/`: `diff.rs` (hunk
   parsing), `prompt.rs` (prompt and answer parsing), `compose.rs` (pure construction of
   the review body and comments) and `mod.rs` (`PrReviewer`, the only part that does I/O).
   It runs the `general` agent with all tools in a temporary worktree.
3. **Command.** `/review` in a new `crates/codemason-app-core/src/app/review.rs`. The
   feature is usable by hand at the end of this milestone.
4. **Auto-fix acts on findings.** Comments of recorded reviews count as another
   reviewer's, and hold back ready and Auto-merge.
5. **Automatic review.** `AutofixWatcher::with_reviewer`, wired in both the window and
   headless start-up paths.
6. **Docs and manual check.**

Each task adds its own tests in the same task, written first and seen to fail.

## Milestones

### Milestone 1: Settings and record
**Deliverable:** The settings load, merge and persist, and a review can be claimed and finished in storage.

- T-001
- T-002
- T-003

### Milestone 2: Review engine
**Deliverable:** `PrReviewer` reviews a pull request end to end against mock GitHub and model servers.

- T-004
- T-005
- T-006
- T-007
- T-008
- T-009

### Milestone 3: Review command
**Deliverable:** `/review` works in the app: settings, status and review on demand.

- T-010
- T-011

### Milestone 4: Auto-fix acts on findings
**Deliverable:** Findings wake the bound session and hold back ready and Auto-merge until resolved.

- T-012
- T-013

### Milestone 5: Automatic review
**Deliverable:** A watched pull request is reviewed once without being asked for.

- T-014
- T-015

### Milestone 6: Docs and verification
**Deliverable:** Documentation is current and the manual test plan has been run.

- T-016
- T-017

## Tasks

| ID | Title | Requirement | Effort | Priority | Status | Dependencies |
|----|-------|-------------|--------|----------|--------|--------------|
| T-001 | Add `VcsReviewConfig` and `ReviewModelRef` under `vcs.review` and merge them in `merge_vcs` | FR-001, FR-002 | S | Critical | completed (2026-12-16T22:21:12Z) | — |
| T-002 | Add `persist_review_enabled` and `persist_review_model` through `Config::edit_global_config` | FR-002, FR-007, FR-008, FR-009 | S | Critical | completed (2026-12-16T23:26:58Z) | T-001 |
| T-003 | Add the `pr_reviews` table, raise `SCHEMA_VERSION`, and add the claim, finish and read methods | FR-012, FR-017, FR-027, FR-029 | M | Critical | completed (2026-12-16T22:27:47Z) | — |
| T-004 | Parse `patch` hunks into commentable lines | FR-021 | S | Critical | completed (2026-12-16T22:45:59Z) | — |
| T-005 | Build the review prompt and parse the JSON answer with any number of findings | FR-004, FR-005, FR-020, FR-022, FR-023 | M | Critical | completed (2026-12-16T23:04:35Z) | — |
| T-006 | Compose the review body, one inline comment for each finding and suggestion blocks | FR-003, FR-004, FR-006, FR-015, FR-021, FR-023 | M | Critical | completed (2026-12-17T00:07:03Z) | T-004, T-005 |
| T-007 | Add `create_review_worktree`, detached at a fetched commit, and its forced removal | FR-013, FR-025, FR-034 | M | Critical | completed (2026-12-16T23:24:04Z) | — |
| T-008 | Add `PrReviewer` to check out the change and run the reviewing agent with all tools on the model in effect | FR-005, FR-013, FR-018, FR-019, FR-020, FR-022, FR-025, FR-026, FR-034, NFR-002, NFR-003 | L | Critical | completed (2026-12-17T00:46:33Z) | T-001, T-003, T-005, T-007 |
| T-009 | Post the review, fall back to a body-only review on 422, and record and announce the outcome | FR-003, FR-014, FR-024, FR-028, NFR-003 | M | Critical | completed (2026-12-17T02:02:17Z) | T-006, T-008 |
| T-010 | Add `/review` with on, off, model, status and help to the handler, completion and command catalogue | FR-007, FR-008, FR-009, FR-011, FR-016 | M | High | completed (2026-12-17T01:08:08Z) | T-002, T-003 |
| T-011 | Run `/review` on a number, URL or the bound pull request off the UI thread | FR-010, FR-014, FR-016, FR-017, FR-019, FR-025 | M | Critical | completed (2026-12-17T02:21:18Z) | T-009, T-010 |
| T-012 | Count comments and bodies of recorded reviews as review items and wake the session for them | FR-029, FR-030, FR-031 | M | Critical | completed (2026-12-16T23:47:34Z) | T-003 |
| T-013 | Hold back the ready verdict and Auto-merge for unresolved findings and for a due or running review | FR-032, FR-033 | M | Critical | completed (2026-12-17T01:31:31Z) | T-001, T-012 |
| T-014 | Add `AutofixWatcher::with_reviewer`, start one review for an unreviewed open pull request and poll again when it posts | FR-012, FR-016, FR-027, FR-029, NFR-001, NFR-002 | M | High | completed (2026-12-17T02:47:24Z) | T-009, T-013 |
| T-015 | Pass the reviewer to the watcher in `start_autofix_watcher` and `start_headless_autofix` | FR-012, FR-019 | S | High | completed (2026-12-17T03:02:47Z) | T-014 |
| T-016 | Update SPEC.md, QUICKSTART.md, README.md, CHANGELOG.md and the slash command docs | FR-001, FR-010, FR-012, FR-029 | S | Medium | completed (2026-12-17T03:07:46Z) | T-011, T-015 |
| T-017 | Run the crate tests, clippy and guard scripts, then the manual test plan | NFR-003, NFR-004 | M | High | completed (2026-12-17T03:22:57Z) | T-016 |

## Task notes

### T-001, T-002

- Fields are `Option` with accessor methods, as in `VcsAutofixConfig`, so `merge_vcs`
  can use `override_some` and `VcsConfig::is_default` keeps working.
- **Verify:** a project file with `vcs.review.enabled: true` does not turn the feature
  on; with a project config present, the persist functions change only the global file.

### T-003

- The automatic claim inserts with `WHERE NOT EXISTS` any row for the pull request. The
  `/review` claim runs in one immediate transaction: fail an abandoned `running` row, then
  insert. The partial unique index decides a race.
- **Verify:** two claims on one database, one winner; a database at the previous schema
  version opens and gains the table; ids of an earlier review are still returned after a
  later one.

### T-004 to T-006

- These modules are pure: strings and values in, values out. Test them with recorded
  `patch` strings: several hunks, a new file, a deleted file, a rename with no patch, and
  `\ No newline at end of file`.
- A `+` line and a context line are commentable; a `-` line is not, and does not advance
  the new-file line number.
- **Verify:** an answer with 30 findings, some sharing a file or line, gives 30 reported
  findings; a finding on an uncommentable line reaches the body only; a replacement
  containing three backticks stays inside its fence; `@someone` is posted as code.

### T-007

- `create_session_worktree` cannot be reused as it is: it checks out or creates a branch,
  and git refuses a branch that another worktree has checked out, which is the normal case
  for a pull request the agent just opened. Use `git worktree add --detach <path> <sha>`.
- Include the pull request number and short commit in the path, under
  `default_worktree_root()`. Remove a leftover at that path before creating it.
- **Verify:** it works while the head branch is checked out in the project; the project's
  own status and branch are unchanged.

### T-008, T-009

- Run the agent with `AgentManager::spawn_sync`: agent `general`, the starting session as
  parent, the worktree as working directory, the model always passed explicitly, and a
  1800-second bound. Take the manager from `SessionProcessor::agent_manager`.
- Passing `general` by name is safe in a pull request's worktree: a custom agent file never
  shadows a built-in (`resolve_agent_with_customs`).
- Use a guard for the worktree and for the claim, so that every exit, errors included,
  removes the one and finishes the other.
- `PrReviewer` is shared as one `Arc` by the command and the watcher, with a one-permit
  semaphore, so the limit in NFR-002 covers both.
- Read `vcs.review` when the review starts and again just before posting. That is what
  makes `/review off` take effect without a restart.
- `GitHubClient::post` must let the caller tell 422 from other failures, and today it
  cannot: `VcsStatus` folds 422 into `Other`. Add a typed error beside `RateLimited` in
  `vcs_error.rs` with the same `Display` text as now, and downcast to it. Do not match on
  message text.
- **Verify:** with `wiremock`, assert the exact JSON posted; assert zero posts for each
  failure case; a scripted model that calls `Bash` in the run gets its result back.

### T-010, T-011

- Register the command everywhere `autofix` is: `SlashCommandDef` in `app/state.rs`,
  `CommandCatalogEntry` in `tool/command_catalog.rs`, subcommand completion and dispatch in
  `app/slash.rs`, and the parameter hint in `app/session_ops.rs`.
- Call `invalidate_config_cache` after each save, as `/security` does.

### T-012, T-013

- Pass the recorded review ids into `github_snapshot`. An inline comment belongs to a
  recorded review when its `pull_request_review_id` is one of them. A reply by the agent
  has a different review id, so it stays excluded.
- `github_review_threads` sees GraphQL node ids only. Build the set of recorded comments'
  `node_id` from the REST list, which is read first, and count an unresolved thread holding
  one of them as unresolved, even though every comment in it is by the token's user.
- A recorded review's body is an item only when `body_findings` is above zero. Like other
  bodies it has no thread, so it wakes once and does not hold back readiness.
- Put the FR-033 hold in `AutofixWatcher::check`, which has the storage, not in the
  snapshot. It must cover both `ready_notice` and `auto_merge`, and set the same
  `problems` text that other not-ready reasons use.
- Add the FR-031 line in `prompt` where `quote_details` left items out.
- **Verify:** the agent's own reply does not wake it; 25 findings give one wake-up naming 5
  missing; a resolved thread stops holding; no merge call is made while a review runs. All
  existing watcher tests pass unchanged.

### T-014, T-015

- The hook goes in `check`, after `record_autofix_poll` has accepted the poll and the
  request is known to be open and from the same repository. It claims, spawns and returns.
- When a review posts, notify the watcher's `wake_handle`, so Auto-fix starts at once
  instead of at the next interval.
- A watcher built without a reviewer behaves exactly as it does now.
- **Verify:** a model server that never answers does not delay the next tick; a second
  tick and a new head commit start no second review; a fork's pull request starts none.

## Dependencies and ordering notes

- T-001, T-003, T-004, T-005 and T-007 have no dependencies and can start in any order.
- Milestone 4 lands before Milestone 5, so that no automatic review is ever posted that
  Auto-merge could merge past.
- Milestone 3 ships first so that review quality can be judged by hand before anything is
  posted unasked.

## Risks

| Risk | Mitigation |
| --- | --- |
| One invalid line makes GitHub reject the whole review. | T-006 checks every line against the parsed hunks; T-009 falls back to a body-only review. |
| A wrong finding sends the fixing agent off track. | The reviewer can verify before reporting; the fixing agent may reject a finding; one automatic review for each pull request; Auto-fix attempt limits. |
| The two agents keep answering each other. | Only recorded reviews count, not replies (T-012), and a push starts no new review (FR-012). |
| Text in a pull request manipulates an agent that has `Bash`. | Fork pull requests are never reviewed automatically; the permission rules apply; review text is labelled as data. Residual risk under `/yolo on`, stated in SPEC.md. |
| The reviewing agent changes files. | It works in a detached worktree that is always discarded (FR-034). |
| A review never finishes and blocks a merge. | 30-minute bound (NFR-002); failed, abandoned or turned off ends the hold (FR-033). |
| A weak model does not return JSON. | One request to restate it, then a failure that posts nothing (FR-022). |
| Turning the feature on starts reviews for every watched pull request. | One at a time (NFR-002), one for each pull request (FR-012). |

## Definition of Done

1. Every acceptance criterion in SPEC.md passes.
2. `cargo fmt --check` and `cargo clippy` are clean, and the tests of
   `codemason-config`, `codemason-storage`, `codemason-agent` and `codemason-app-core` pass.
3. `scripts/check-security-unwraps.sh` and `scripts/check-silent-errors.sh` pass.
4. The manual cases in TESTPLAN.md have been run against a scratch GitHub repository.

---

*End of Implementation Plan*
