# Session summary: costing each turn

Started on 2026-12-31, for an agent that takes over this work. **Trust git over this page**: work
may have gone on after the last line of the log.

## In short

- The owner wants every turn to show what it cost, from current prices, first of all on Ollama Cloud.
- Design: [2026-12-31-turn-costing-design.md](../superpowers/specs/2026-12-31-turn-costing-design.md),
  approved. Build plan, nine tasks:
  [2026-12-31-turn-costing.md](../superpowers/plans/2026-12-31-turn-costing.md), approved.
- Branch `claude/turn-costing`, from `main` at `ff1f43dc`, in the worktree
  `.claude/worktrees/turn-costing`. It is pushed as a backup after each update of this file.
  **Pull request [#431](https://github.com/thawkins/codemason/pull/431) was merged into `main` at the owner's word (merge commit, head `8d50e18e`).**
- **State:** All nine tasks are built and checked and are now on `main`. The real app turn (Task 9, step 4) was skipped at the owner's request, so the Ollama account format is not checked live.
- **Next step:** the banner placement (Task 7), and the real Ollama turn when the owner says yes.

## Log, newest first

One line for each significant event. Times are +07.

- **2027-01-01 06:16** Pull request [#433](https://github.com/thawkins/codemason/pull/433) (swarm as a workflow) merged into `main` at the owner's word. Not part of this work.
- **2027-01-01 06:15** Pull request [#431](https://github.com/thawkins/codemason/pull/431) merged into `main` at the owner's word, head `8d50e18e`.
- **2027-01-01** Main merged again (`31daf62f`, then `8d50e18e`): five conflicts in workflow and storage code. Storage version is now 38, because main took 37 for workflow blueprints. Team cost-limit test moved onto the billed test provider, since `ollama` is free and its spend never counts. Focused tests 738/738, team tests 81/81, clippy clean. Full workspace suite not run on the merge.
- **2027-01-01** CI "Check & Test" failed on `ba6768a2` in `test_compaction_default_threshold`. Cause: the test's temporary project sat inside the git checkout, so its prompt included the checkout's `git status`. Fix (test only, `7a96bb40`): the test uses its own git repository. No assertion was weakened.
- **23:36** The owner accepted both points of the merge as they are.
- **23:15** Main merged into the PR branch (`1be6a86c`), with one test fix (`5da38055`), pushed to PR #431. The
  merge kept one cost model: the workflow cost limit now uses the new prices. Database version 37. Decided by the
  owner: an `ollama` price no longer counts toward a workflow's cost limit (main counted it), and the
  compaction test keeps its reduced input.
- **21:44** The owner chose to skip the real app turn (Task 9, step 4). The Ollama account format is
  therefore still unchecked against the live service. Task 9 is otherwise complete.
- **20:29** Task 9 done (`5f73ad91`): documents, changelog, the full suite (23,558 passed, 31 skipped),
  the guards and the two feature-gated CI test runs, all clean. Still open: the one real app turn on the
  owner's Ollama credit, which needs their yes.
- **19:52** Task 8 complete (`ec92c07c`, `c3cec1c7`, `c6cbc4a1`): the Ollama credit lines in `/cost`, using
  the key of the turns. The re-review approved it. Known: after a key switch A to B and back to A,
  `/cost` can show A's figures for up to 5 s of B's request.
- **18:29** Task 7 complete (`5c402a7e`, `6196a357`): the banner is at the top of the window. Its review was
  clean. Open question for the owner: it covers the Transcript tab and part of the pane tabs until it is
  dismissed or expires; the option is to start it below the tab row. Work stops here.
- **17:58** Task 6 complete (`c8dc9b4c`, `79bb08bd`): the fix round passed its check. Work stops here,
  as the owner asked. Task 7 waits for their word.
- **17:07** The owner had the review restarted and it got through. One thing to fix: `/cost` shows too
  little for a running turn when its session was opened after the turn began. No turn is counted
  twice. The fixes are being made.
- **17:05** The review of Task 6 was cut off by the owner's Claude usage limit, without a verdict. The
  weekly limit resets on 2027-01-01 at 18:00. Work is paused.
- **17:04** Task 6 is built (`c8dc9b4c`): costs in the banner, `/cost`, `/stats` and the session export.
  Its review is running.
- **16:47** The owner said: halt work after the current task. Task 6 will still be finished, with its
  review and fixes. Task 7 does not start without their word.
- **16:05** Task 5 done (`498b1d55`, `0d01e436`, `fe2c493b`), review clean: the daily refresh with its
  switch. CI's clippy command passes on the whole workspace. Task 6 (what the user sees) is started.
- **15:56** The fixes of Task 5 are committed (`0d01e436`) and are being checked. The GUI tests are safe
  to run again: only `src/main.rs` names the real price source.
- **14:46** Review of Task 5: three things to fix, being done. Four startup tests of the GUI would start
  the real download (**do not run the `codemason-gui` tests until that is fixed**); switching the
  refresh on takes up to an hour; quitting can take up to 2 s longer.
- **14:43** Task 5 is built (`498b1d55`): the daily refresh with its switch. Its review is running.
- **14:17** The owner said yes to pushing this branch to GitHub as a backup after each update of this
  file: no pull request, no merge.
- **14:16** The owner asked to keep this file updated. Task 5 is being built; its changes are not
  committed yet.
- Task 4 done (`17a704ea`, `24821b5b`, `234b9a7e`): every request of a turn is metered. The review
  found four gaps, all fixed: timed-out requests, failed turns, a security "deny" that could become
  "ask" while waiting for usage, and output reported after the finish.
- Task 3 done (`604c15bf`): the parts of a turn are stored, database version 36. No fix needed.
- Task 2 done (`718fae7c`, `f7e6313b`): cached tokens and reported charges are read. Fixed after
  review: thinking tokens of xAI.
- With the owner's yes, two test requests went to Ollama Cloud: `prompt_eval_cached_count` is there
  and is part of `prompt_eval_count`. That yes is used up.
- Task 1 done (`d65688b2`, `df602330`): price book, bundled prices, Ollama corrections. Fixed after
  review: live prices take missing cache rates from the catalog.
- **09:25** The owner chose to build with subagents: one implementer per task, a fresh reviewer after
  each, and a review of the whole branch at the end.
- The owner had the turn banner moved to the top of the window (Task 7), chose to show sub-agent costs
  separately, and chose models.dev with a daily refresh, a switch, default on, that never hangs.

## Ask the owner first

- Task 9 step 4: one real turn in the app, which uses their Ollama credit.
- Any other request with one of their keys, a pull request, a merge, a push of another branch.

## Decisions made while building

They add to the plan, or replace what it says.

- The `prices` setting is merged by provider and model together.
- The router names the model that answered with the first real event, not earlier.
- Free and unknown requests together are "unknown". Old rows and old JSON with $0 are "unknown".
- A live price takes cache rates and tiers from the catalog only if both base rates are equal.
- xAI and Gemini: the total in the reply decides whether thinking tokens are already in the output.
- A request that timed out counts as unknown. One that was refused does not count.
- A turn that fails or is aborted stores its cost, but sends no "run complete" event.
- Checks and compaction hold the finish for up to 2 s until an output count arrives. A complete
  "deny" of the security check stands even at its time limit.
- Switching the refresh on starts it at once and forgets earlier failures. Exit never waits for a
  download, a name lookup or a parse. Prices that cannot be saved are used until the app closes.
- `--include-cost` of the session export does nothing today. Task 6 makes it work: `cost.json` in the
  archive, which an import ignores.

## Left for later tasks

- **Task 6:** a test of the `/stats` filters with parts, by date and folder; say in the comment of
  `CostDetail` that its default is "estimated"; `/stats` still prints 0.0000 for an unknown cost.
- **Task 8:** the design wants `/cost` to say so when an Ollama reply does not report cached tokens; a
  stored request cannot tell "none" from "not reported" yet.
- **Task 9:** `docs/howtos/slashcommands/cost.md` and its `INDEX.md`, the dead-code lint of `ci.yml`, the download path of the snapshot script (never run),
  and a changelog line that Bedrock Converse input now counts towards `loop.cost_limit`.
- **Final review decides:** a live price with its own cache rate but no tiers takes the cache rate of
  the catalog's tier; `create_run_cost_summary` is used only by tests; a turn that is running while the
  app shuts down can lose its cost; a test in `test_usage_details.rs` removes `AWS_*` variables instead
  of restoring them.

## Facts worth knowing

- An older build can use the upgraded database, and its turns still count. This comes from the code
  and tests; no old build was run.
- The full test suite has not been run on this branch. Each task ran the tests of its own crates. The
  full run is in Task 9.
- `.superpowers/sdd/2026-12-31-turn-costing/` in the worktree holds the ledger, briefs, reports and
  review diffs. Git ignores it.
