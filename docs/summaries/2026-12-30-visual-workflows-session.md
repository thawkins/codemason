# Session summary: visual workflows

Written on 2026-12-30 and last updated that day at about 23:24 (+07),
for an agent that takes over this work. It describes the state at that moment. **Trust git and the ledger over
this page**, because work went on after it was written (see "Check the state first").

## In short

- The owner is building a visual workflow capability, by the plan in
  [VISUALWORKFLOW.md](../plans/VISUALWORKFLOW.md). Phases 1 to 3 are merged into `main`.
- **Phase 4a, triggers, is merged** (pull request 420, `dda6c271`): jobs (schedule, webhook, by
  hand) that run a workflow. The owner tried it in a window: "it looks fine".
- **The deny-rule fixes are merged** (pull request 421, `4ddc6709`).
- **Images in tool results** (thawkins/codemason#423) and the **path rules**
  (thawkins/codemason#424) are merged. **Next step:** the pull request of the `DESK` tool,
  thawkins/codemason#426 (branch `claude/desk-tool`), is open: CI, then the merge on the owner's
  word. The owner's trial in the app is not reported yet. After it: Team and For each steps (4b).
  Rulings are in the ledger `.superpowers/sdd/2026-12-30-desk-tool/progress.md` of the worktree.

- **State on 2027-01-02:** phases 1 to 5 are merged; the desktop step came last (pull request 440,
  `cf7321cb`) and has not been tried on a real desktop. Phase 6: its first item, the Condition step, is
  merged (pull request 442, `78b79800`). The second, the Ask for information step, is on the local branch
  `claude/ask-step`, not pushed. It is built, reviewed and tested (8,851 tests); the push and the pull request
  wait for the owner's word. Its design,
  [2027-01-02-ask-step-design.md](../superpowers/specs/2027-01-02-ask-step-design.md), is approved, with
  changes to four existing tests. Its build plan,
  [2027-01-02-ask-step.md](../superpowers/plans/2027-01-02-ask-step.md), is approved too. The worktree is `.claude/worktrees/desktop-step-type`.

## Log, newest first

One line for each significant event. If a line here differs from the text below, the line is
right. Times are +07, 2026-12-30.

- **2027-01-02** The Ask step is built on `claude/ask-step` and reviewed by a fresh agent: nothing
  critical, three important findings, all fixed with a test that failed first (a form that a loop asks again
  lost the typed text silently, long decimals were rounded, the HTTP job list called a form an approval). Full
  run at `4c83e28f`: 8,851 of 8,851 tests. Twelve deliberate breaks were all noticed.
- **2027-01-02** The owner approved the build plan of the Ask step, saw a picture of the form and found
  it good. They allowed one more line in eleven existing test files (`kind`), and the word `answer` in the list
  of `/workflow` commands that open in the main window. Push and pull request wait for their word.
- **2027-01-02** Pull request 442 (Condition step) was merged by auto-merge at the owner's word. The
  owner chose fixed options for the Ask for information step and approved its design, with the mark on
  the session row for a waiting form and a waiting approval.
- **2027-01-02** The Condition step is built, tested (5,643 tests and all checks) and reviewed on
  `claude/condition-step`; push and pull request wait for the owner's word. The review found that a
  cut webhook text with words around it gave a false answer; fixed. A cost limit typed as `1.5` became
  15, also on `main`; fixed in a commit of its own. Open question to the owner: whether the unfinished
  text of a failed agent is `uncertain`. Small points left for later are in the ledger.
  Builds of a worktree use its own `target`: a shared one mixed up two checkouts.
- **2027-01-02** The owner chose one comparison for each Condition step, with the exits yes, no and
  uncertain. Pull request 440 was merged by auto-merge at the owner's word.
- **03:31 on 2026-12-31** The pull request of the `DESK` tool is open: thawkins/codemason#426.
- **00:13 on 2026-12-31** The `DESK` tool passed all checks: 23,496 tests, doc tests, clippy,
  dead-code lint, rustdoc, guards, `cargo audit`, `cargo deny`. The final review found no way for a
  model to turn it on. Fixed from it: a closed window is reported as closed, Esc drops an unfinished
  name, a hung `cdmn-desk` is killed, and two wrong statements in the documents. Three small things
  are left for later; they are in the ledger as `minor (deferred)`.
- **23:24** Tasks 5 and 6 of the `DESK` tool are done: the dialog, the chip, `/desk`, CI, packages
  and documents. `cdmn-desk` now uses `ashpd` 0.13, because 0.14 brought a second `zbus` with two
  new security advisories; the capture must be tried again in the app for that reason. The full
  checks and the final review are running.
- **22:47** The owner's trial of `cdmn-desk` passed. Tasks 1 to 4 of the `DESK` tool are done:
  the capture program, the switch that only a person can turn on, the list of shared windows, and
  the tool `desk_look`. Decisions made on the way (also in the commit messages): a session may look
  only if the desktop app started its latest turn; a session last used over HTTP blocks its
  children too; window names match to the letter; only the desktop app registers the tool.
- **21:24** The owner approved the build plan of the `DESK` tool; it is built in the session itself,
  with one review at the end. Task 1: the program `cdmn-desk` (`crates/codemason-desk`) is written,
  9 tests pass, no `unsafe` of ours. The owner's trial with a real window is open; nothing else is
  built before it.
- **21:16** The owner approved the design of the `DESK` tool. The build plan is written and waits for
  approval: `docs/superpowers/plans/2026-12-30-desk-tool.md` (six tasks). Task 1 is a trial that the
  owner runs.
- **21:12** The path rules (thawkins/codemason#424) are merged. The owner chose **way A** for the
  `DESK` tool: the person chooses the windows and the capture stays open while the app runs. The
  design is written and waits for approval:
  `docs/superpowers/specs/2026-12-30-desk-tool-design.md`. Next after approval: the build plan.
- **21:10** **Window capture was tested on the owner's desktop** (GNOME Shell 51.2 on Wayland, the
  ScreenCast portal, a test program outside the repository). Findings for the `DESK` tool:
  - The person chooses the window in GNOME's dialog. The app gets a number and a size, no title.
  - The permission can be stored, but GNOME asks again when the title of the window has changed or
    the window was reopened.
  - A capture that stays open goes on with a new title and with the window covered. Closing the
    window ends it.
  - A minimised window gives an empty picture. Whether the capture recovers afterwards is unknown:
    the test could not be sure that the window was shown again.
  - The picture has the size of the screen; the window is at its top left and must be cut out.
- Images in tool results (thawkins/codemason#423) are merged. The path rules are
  thawkins/codemason#424, with Auto-fix and auto-merge. The `DESK` tool is on `claude/desk-tool`;
  its design comes next.
- **19:40** The **path rules** are built and reviewed (six important findings: five fixed, one
  stated as a limit in `permissions.md`). The complete check is green: 23,423 of 23,423 tests,
  clippy, lints, guards. The pull request waits for the owner's word. Images in tool results:
  thawkins/codemason#423 is open with Auto-fix and auto-merge. Its test check stopped once because
  GitHub lost its machine; it was started again.
- **18:36** `main` is merged into `claude/tool-images`; the complete check is green again (23,411
  of 23,411). The owner asked to open the pull request, with Auto-fix, and to merge it when its
  checks pass. They also approved the design of the **path rules** (`./secrets/x` gets past
  `deny secrets/**`): branch `claude/path-rules`, worktree `.claude/worktrees/path-rules`, not
  pushed yet. The code is written, its tests are running.
- **17:59** The owner tried `read` on a picture with a model that sees: "it looks ok", and the
  model described the picture in detail. They did not say whether they tried a model without
  vision, which automatic tests cover. The pull request waits for their word.
- **17:40** The complete check of images in tool results is green: 23,406 of 23,406 tests, doc
  tests, clippy, dead-code lint, rustdoc, format, guards. (Clippy asked for small style changes
  after the full test run; the 118 tests of that area ran again.) **It waits for the owner's
  trial:** `read` on a picture with a model that sees and with one that does not. Then a pull
  request at their word.
- **17:00** The fresh review found one critical and four important points; all are fixed, each
  with a test. The critical one: most Claude and OpenAI models counted as blind, because their
  lists say "no vision" where they do not know. Now only providers that report it are believed,
  and a refused picture is left out and the request repeated. Three minor points are deferred.
  Still to do: the complete check, then the owner's trial.
- **16:43** The owner approved the build plan of images in tool results with its three changes. It
  is built in this session, without subagents, with one fresh reviewer at the end. All six tasks
  are committed on `claude/tool-images`. Found on the way: the store of the pictures had to move
  beside the database, or a second profile could delete the pictures of the first. Still to do:
  the complete check, the final review, the owner's trial, then a pull request at their word.
- **15:55** The owner approved the design of images in tool results. The build plan is
  written, six tasks: `docs/superpowers/plans/2026-12-30-tool-images.md`. It changes three points
  of the design. It waits for the owner's approval and choice of the way to build.
- **15:51** The owner chose scope B: MCP tools and `read`. The design is written:
  `docs/superpowers/specs/2026-12-30-tool-images-design.md`. It waits for the owner's approval.
- **15:22** The owner chose images in tool results. Work is on the local branch
  `claude/tool-images` (from `main` at `4ddc6709`). The code is read, no code is changed. The
  owner is asked for the scope: A, images of MCP tools only, or B, also `read` of an image file.
- **15:20** The main checkout is at `4ddc6709`. The owner has not chosen what comes next; the
  forms of a path were proposed, before the images in tool results.
- **15:14** Pull request 421 merged into `main` (`4ddc6709`), at the owner's word.
- **14:12** Pull request thawkins/codemason#421 is open (deny-rule fixes). The owner turned on
  Auto-fix for it, the one of the Claude app. Merging still needs their word.
- **14:11** The owner tried it: `ask` cannot write a file, `general` can. They skipped the
  rest (`/plan`, reject, then accept), which only its automatic test covers. The pull request
  is opened at their word; Auto-fix and merging need their own word.
- **13:59** All checks pass and the work is committed. The final review found nothing critical and five important points. Four are fixed,
  each with a test that failed before: a plan accepted after a rejected one ran as `plan`,
  which only reads; the rules of an agent file were lost where the agent is looked up by its
  name alone (`--agent`, loops, skills, server); a team blueprint could run a tool that the
  leader may not use; a project could bind the user's agent to an ACP program, where no rule
  holds. The fifth, the forms of a path, gets a pull request of its own (see "After
  triggers"). The owner said yes to changing two existing tests: the marker in
  `load_own_is_the_user_and_the_folder_alone` (`username`), and the agent in
  `a_team_of_that_name_in_another_folder_is_not_its_team` (`team-leader`, because `ask` now
  only reads). Task 2 is no longer held up. Full test run before that second change: 23,352
  of 23,353 passed, all but that test.
- **12:36** The owner approved the build plan; it is built in this session, without subagents,
  with one fresh reviewer at the end. On `claude/deny-rules`: Tasks 1, 3 and 4 and the documents
  of Task 5 are committed. **Task 2 (`default_agent`) is written but waits for the owner:** the
  existing test `test_config_load_for::load_own_is_the_user_and_the_folder_alone` uses
  `default_agent` as its marker for whose config was loaded, and contradicts it. The change is
  the block "A default agent of the user's own" in `Config::merge_project` with three tests in
  `test_project_rules.rs`; the documents already describe it. Still to do: the complete check
  (the whole test suite is running), the final review, the owner's trial. Found on the way, not
  fixed: a pattern such as `secrets/**` is compared with the path as the model writes it, so
  `./secrets/x` and the absolute path get past it. `permissions.md` says so.
- **11:26** The owner approved the deny-rule design. The build plan is written, five tasks:
  `docs/superpowers/plans/2026-12-30-deny-rules.md`. It waits for the owner's approval and choice
  of the way to build (subagents, or in the session itself).
- **11:17** The owner chose scope B (first A, then B): gaps 1 to 4. The design is written:
  `docs/superpowers/specs/2026-12-30-deny-rules-design.md`. It waits for the owner's approval.
- **10:55** The owner said yes to the design of the deny-rule fixes. Work is on the local
  branch `claude/deny-rules`. The code is read, no code is changed. The owner is asked to choose
  the scope (A, B or C); after that comes the design in `docs/superpowers/specs/`.
- **10:54** The main checkout is at `dda6c271`.
- **10:31** Pull request 420 merged into `main` (`dda6c271`), at the owner's word. Next: the
  design of the deny-rule fixes, when the owner says so.
- **09:42** Dependency Audit and Cargo Deny failed on pull request 420: two new advisories for
  `zbus` and `zvariant`, also open on `main`. Fixed by patch updates; both checks pass here.
- **09:22** The owner turned on Auto-fix for pull request 420. This is the one of the Claude
  app and stops with it. Merging still needs the owner's word.
- **09:22** Pull request thawkins/codemason#420 opened at the owner's word. Auto-fix and
  merging need their own word.
- **09:21** The owner finished the trial: "it looks fine". Next is their word on the pull request.
- **09:20** The owner tries it in a window, with the trial database. Seen in its records: an
  approval from the notice ends the run, **Run now** works, a job with a workflow made in the
  form waits for its approval, and an approval outlives a restart. The owner's word on the
  look and on the notice is still open, and so is the pull request.
- **08:56** Tried from the command line with a config and database of its own, without a model:
  the job waits (exit 3) and a second start is refused. The owner's trial in a window starts
  with `target/temp/try/start.sh` (not in git).
- **08:54** All last checks pass: formatting, clippy, dead code, rustdoc, 15 guards, doc links,
  335 doc tests, 9 ACP tests. Next: the owner tries it.
- **08:50** Added how to make the worktree again from the backup on GitHub.
- **08:43** Full test run on `fb50bb74` finished: exit 0, no failure. The sentence in
  `scheduled.md` is corrected. The last checks run; output in `target/temp/final/`.
- **08:41** The owner agreed: push this branch after each update of this file, as a backup.
  This covers no pull request, no merge and no other branch.
- **08:41** Branch pushed to GitHub as a backup, at the owner's word. No pull request; that
  still needs their word.
- **08:38** The owner may move this work to another harness; this log is kept from now on.
- **08:35** Full test run: 13,789 of 23,317 passed, none failed, still running.
- **08:20** Check of the last fix (`fb50bb74`): clean. The code of triggers is complete.
- **07:45** `main` (`ac8185af`) merged again in `094a274c`, after the final review and its fixes.

## If you take over in another harness

- Work in the same folder on this computer:
  `/home/thawkins/Projects/codemason/.claude/worktrees/tear-off-tabs`. The branch
  is on GitHub as a backup, but the ledger and reports are not in git: a new clone lacks them.
- If that folder is gone, see "Make the worktree again from the backup" below.
- **If the new harness is codemason**, it has its own Auto-fix for the next pull request: `/autofix
  on`, `/autofix status`. Only one program may fix a request at a time, so Auto-fix in the Claude
  app must be off for it. `/autofix merge on` needs the owner's word.
- Background commands and agents of the old session end with it. The full test run is done; to
  run it again after a change of code, use the command below.
- The superpowers skills may be missing. What they amount to: design, the owner's approval,
  build plan, approval, then for each task: failing test, code, a review by a fresh agent that
  did not write it, fixes, a line in the ledger. At the end one review of the whole branch.
- The owner's standing wishes are in "How to work here" and "Decisions to keep". The memory of
  the old harness does not come with you.

```bash
cargo nextest run --workspace --features codemason-tools-extended/test-ssrf-bypass --no-fail-fast --build-jobs 4 > target/temp/final/suite.txt 2>&1
```

### Make the worktree again from the backup

**First look whether it is still there.** If the folder exists, use it: it can hold work that
is not in the backup, and git allows a branch in only one worktree.

```bash
git -C /home/thawkins/Projects/codemason worktree list
```

**A. The folder is gone, the main checkout is still there.** Run in the main checkout. It stays
on `main`; do not switch its branch.

1. Get the backup:

   ```bash
   git fetch origin
   ```

2. Compare the local branch with it. The first number counts commits that only the local
   branch has, the second those that only GitHub has:

   ```bash
   git rev-list --left-right --count claude/workflow-triggers...origin/claude/workflow-triggers
   ```

3. Make the worktree from the local branch. `-f` is only for the old entry of the folder that
   is gone:

   ```bash
   git worktree add -f .claude/worktrees/tear-off-tabs claude/workflow-triggers
   ```

   If step 2 said that the local branch does not exist, use this instead:

   ```bash
   git worktree add -f --track -b claude/workflow-triggers .claude/worktrees/tear-off-tabs origin/claude/workflow-triggers
   ```

4. If GitHub had more commits in step 2 and the local branch had none of its own:

   ```bash
   git -C .claude/worktrees/tear-off-tabs merge --ff-only origin/claude/workflow-triggers
   ```

   If both had commits, stop and ask the owner. Never force-push or reset.

**B. A new computer.** Clone, keep the worktree folder out of `git status`, and make the
worktree:

```bash
git clone https://github.com/thawkins/codemason.git
```

```bash
cd codemason && echo '**/.claude/worktrees/' >> .git/info/exclude
```

```bash
git worktree add --track -b claude/workflow-triggers .claude/worktrees/tear-off-tabs origin/claude/workflow-triggers
```

It needs Rust (`rust-toolchain.toml` picks the version) and `cargo-nextest`; `TOOLCHAIN.md` and
`QUICKSTART.md` say how to install them.

**Check it**, in the worktree. The first lines of the log at the top of this page must match
the newest commits:

```bash
git status -sb && git log --oneline -5 && cargo check --workspace --all-targets -j 4
```

**What the backup does not have:** `.superpowers/sdd/2026-12-29-workflow-triggers/` (ledger,
rulings, reports) and `target/temp/` (test output, pictures). If the old folder can still be
read, copy the first one to the same place in the new worktree. If not, this page and the
messages of the commits are the record; the pictures can be made again with the
`screenshots` feature of `codemason-gui`.

## Where things are

| What | Where |
| --- | --- |
| Worktree | `.claude/worktrees/tear-off-tabs` below the main checkout; run everything from its root |
| Branch | `claude/workflow-triggers`, with `main` merged at `89d515af` and again at `ac8185af` |
| Design | [workflow-triggers-design](../superpowers/specs/2026-12-29-workflow-triggers-design.md) |
| Build plan | [workflow-triggers plan](../superpowers/plans/2026-12-29-workflow-triggers.md), 9 tasks |
| Ledger | `.superpowers/sdd/2026-12-29-workflow-triggers/progress.md` in the worktree: every task, ruling and open point |
| Reports, rules | same folder: `task-N-brief.md`, `task-N-report.md`, `house-rules.md` (implementers), `reviewer-rules.md` (reviewers), `final-fix-report.md` |
| Full test run | `target/temp/final/suite.txt`; the commit it ran on is in `suite-head.txt` beside it |
| Pictures of the GUI | `target/temp/screenshots/task-07/` and `task-08/` |

The `.superpowers/` and `target/` folders are ignored by git. They exist only on this
computer, and `git clean -fdx` would destroy them.

## Check the state first

1. Read `AGENTS.md` and `AGENTS-LANGUAGE.md`. They bind every change.
2. In the worktree: `git status -sb`, `git log --oneline ac8185af..HEAD`, `git worktree list`.
3. Read the ledger to its end.
4. Look whether the session that wrote this page is still working in the worktree. **Only one
   writer at a time.**

## What was delivered (merged into `main`)

| Pull request | What |
| --- | --- |
| 319 | Live view of a run in the Workflow tab, with approvals |
| 335 | Editor: make and change a workflow in the app |
| 341, 346 | Tabs in windows of their own; these go on while the main window is minimized |
| 348, 356, 366 | A window for each session, with its own prompt |
| 374, 375 | Workflows in windows of their own |
| 389 | Dry run: step through a workflow without starting anything |
| 399, 401 | Drafts and changes proposed by an agent, accepted only by a person |
| 377, 378 | Not part of the plan: features animation, AMD PC research |

Phase 1 (model and runner, 311) was merged before the live view. All numbers are of
`thawkins/codemason`.

## The triggers branch

What exists, by task:

1. A job can name a workflow and its inputs (`ee56ef3c`).
2. Storage links a job's run to its workflow run and settles it (`4a95148f`;
   `crates/codemason-storage/src/storage/job_workflows.rs`).
3. A job's run keeps to the rules of its folder, not of the process that started it
   (`d6a74c49` and two fixes; `crates/codemason-agent/src/session/job_rules.rs`).
4. The engine runs workflows (`658c7eda`; `scheduled/workflow_run.rs`).
5. An approval in a job's run is announced and followed (`7d20f486`; `scheduled/settle.rs`,
   `Event::JobApprovalWaiting`).
6. Commands, lists and command line (`c49ee1ff` to `c3aa7c7e`;
   `crates/codemason-app-core/src/app/scheduled_workflow.rs`). `fe77e948` alone does not
   compile; `c9c8b999` repairs it. History is not rewritten.
7. A notice for waiting approvals, answered from any open project (`4e818e73`, `0e1aa82b`).
8. `New job` form, job cards, history with `Show run` (`07ee0874`, `32232044`, `9ad422de`,
   `d9f60b4d`; `crates/codemason-gui/src/dialogs/scheduled_workflow.rs`).
9. Clippy warnings (`12c46186`) and documentation (`56144e81`, corrected in three rounds).

**Merges of `main`:** `c4eb7275` and `094a274c`. Both sides had used database version 33, so
the step of this branch is now `SCHEMA_VERSION` 35; `main` has 34. Tests cover the four old
databases: 32, 33 and 34 of `main`, and 33 of this branch (`8f831a25`). `872a6171` clears
clippy warnings from `main`.

**Task reviews:** tasks 1 to 8 are clean. The review of Task 9 found sentences that promised
more protection than the code gives; the last of them were corrected in `dc84d093`.

**Final review:** no critical and no important fault. It read the code and ran nothing. One
round of fixes followed:

| Commit | What |
| --- | --- |
| `af27e4d3` | An engine knows its own runs after the computer slept; slow notification targets hold up nothing; an end message is left to a process that has targets; a session that is gone gets no rules |
| `45b5b617` | `GET /scheduled` and `/scheduled/runs/{id}` show the right backend and that a job waits |
| `7e38db6c` | Unseen characters no longer hide a closing tag in a payload |
| `78e7bda4` | The lead of a team is read once |
| `be41b31a` | The `New job` form scrolls to what changed, clears an old error, and has a true hint |
| `fb50bb74` | A fault made by `af27e4d3`: two runs of a job could work in one folder. A start now takes interrupted runs of the job from their owners |

The check of the first five found the fault that `fb50bb74` fixes. The check of `fb50bb74`
was clean, with three minor points.

**Tests:** after `fb50bb74`, storage 595 of 595, workflow 166 of 166, and 1416 of 1416 related
tests in agent and app-core. The complete suite (23,317 tests) passed
on `fb50bb74`; later commits change only documents. **Not run:** anything on Windows, a
real model, and a loop beside a workflow job. Nobody has looked at pictures of the form since
`be41b31a`.

## What to do next, in order

1. **Images in tool results:** the owner's choice of scope, then the design. See "After
   triggers".

### Known limits

- A run that slept notices after about 2 s that it was replaced, and stopping its agent can
  take up to 10 s more. Until then it can change files beside the new run.
- Another copy of the app can still end a run as interrupted while the computer of that run
  sleeps, because it knows only the heartbeat.
- `cdmn workflow resume` does not warn when a newer run of the same job works in the folder.
  This is older, and a question of design.
- A message is lost if the program ends before it has sent it. With a slow target, two
  messages of one run can arrive in the wrong order.
- A `/loop` typed in the session of a job's run takes its limits from the config of the
  process, not of the job's folder.

The ledger has the other small points, with the final review's choice of what can wait.

### Decisions made for the owner

Each can be changed; behind it is what that costs. The ledger has the reasons.

- **R1** Two storage functions keep their form, and also count runs that wait (small change).
- **R2, R5, R13, R14, R16, R17** Order and size of the work: which fix came in which step, and
  `main` merged before the final review (nothing left to change).
- **R3** Six clippy warnings in other files were fixed in a commit of their own (none).
- **R4** An interrupted run that can still be resumed stays in the history beyond its limit
  (one more line for each crash).
- **R6** An agent step that reads outside its folder without a rule asks, gets no answer and
  times out, as in jobs with an agent (one more setting).
- **R7** A job is offered only MCP servers that its own config defines in the same way. So
  servers of plugins and connectors are missing (loosen one filter).
- **R8** The approval text is not in the new event, messages and logs. The older event
  `WorkflowRunUpdated` still has it (blank one field).
- **R9** The form reads workflow files in the background; the slash command waits for them (none).
- **R10** The window wakes every 10 s while a notice is shown (one number).
- **R11** The YOLO and `--yes` texts do not say which rules still hold (one sentence).
- **R12** The form does not notice a changed agent prompt (compare the whole file).
- **R15** The deny-rule gaps get a pull request of their own (change the order).

### Small points left for later

- **Jobs:** `cdmn workflow resume` does not warn about a newer run in the same folder; messages of
  one run can change order when a target is slow; no index on `scheduled_runs.workflow_run_id`
  and `workflow_steps(status)`.
- **Form and notice:** warnings of a workflow are not shown in the form; the hint says "Enter
  create" while a radio button or `Back` has the keyboard; little room at 900x300; a very long
  path is cut in the notice; the dialog reads config files of agent and workflow jobs on the
  frame, at most every 30 s for each folder.
- **Agents in jobs:** forked skills and recorded teammate types, and some reads below a job's
  run, use the config of the process, not of the job; the tool registry is built again for each
  turn (time only); `skill/invoke.rs` names unknown tools from the unfiltered list.
- **Teams:** pause, resume, `/team close` and forcecleanup find a manager by its name only; a
  replaced manager's watchdog in another process can mark a new member as failed; a member with
  an old handle may not start after its team was made again.
- **Tests that are missing:** a loop beside a workflow job; compaction, resumed agents, ACP,
  remote backend and analyzer in a job; MCP servers for teammates; a webhook run of a job that
  was changed to an agent while its workflow run is live; four tests of Task 5 were not shown
  to fail. The test for the team lead does not run on Windows.
- **Names and words:** `RunView::own_folder`; `unreadable_choice` splits a message at ": "; the
  doc of `TeamManager::new`; the helper `agent_and_prompt` is copied in several test files.

### Needs the owner's word

- `running_job`, `delete_idle_app_jobs` and `job_workflow_sessions_of_project` are called only
  by tests. Removing them means changing existing tests.
- `test_event_variants.rs` checks a count of 86 and lacks the new event and some older ones.
  Changing the count changes an assertion.

## After triggers, in the order the owner decided on 2026-12-30

1. **Deny-rule fixes**: merged (pull request 421), see the design
   `docs/superpowers/specs/2026-12-30-deny-rules-design.md`. Known and not part of it:
   - **Forms of a path**, to propose as the next pull request: a pattern is compared with the
     path as the model writes it. `./secrets/x` gets past `secrets/**`, and `docs/../src/x`
     uses an exception for `docs/**`. `move_file` is judged by its destination only.
   - `--agent`, loops, skills and the server run an agent of a file without its own prompt and
     settings. Its rules do count now.
   - A project can bind an agent of its own, with a new name, to an ACP agent that the user
     enabled, if the user has no general `deny` rule.
   - Offered to the owner and not answered: jobs that run an *agent* still take allow and deny
     rules from the folder in which the app was started.
2. **Images in tool results, then a tool to look at windows with the `DESK` switch** (first
   part of phase 5, moved up). Nothing of it is built. Before the design of the window tool, a
   small test program shows whether GNOME on Wayland lets the app capture another window
   without asking each time.
3. **Team and For each steps** (plan 4b): the largest; file format `"version": 2`, storage.
4. **Save a swarm as a workflow** (4c): opens as an unsaved draft in the editor.
5. **The rest of phase 5:** review of DeskDive, then the desktop step.

Then phase 6: seven functions compared with Copilot Studio (plan 6.7).

Each one goes: design, the owner's approval, build plan, approval, build, the owner tries it,
pull request on their word.

## Phase 5, the desktop step (state on 2027-01-01)

Branch `claude/desktop-step`. The design is in the pull request for it, which is open.

- **Built:** acting in a captured window through the RemoteDesktop portal, one desktop step at
  a time, the loop of a step, and approvals that belong to the session that asks.
- **Built:** every permission request in the app is a card with Allow, Allow always and Deny,
  in the transcript of the session that asks and over the workflow in the Workflow tab. No
  key answers a card that was not drawn in view. SPEC.md, "Permission card".
- **Built:** the same three answers outside the GUI. The keys `y`, `a`, `n` and the server route
  had them; a remote session, the OpenAPI document and the event stream now do too. There is no
  separate TUI any more.
- **Built** on branch `claude/desktop-step-type`, made from `claude/desktop-step`: the `desktop` step
  type (file format version 3), its run, and its places in the editor, dry run, start dialog and job
  list. SPEC.md 19H.12. Items 6 and 7 are in it: the step waits only for its card, and a cancel or the
  time limit stops it.
- **Review of pull request 440** (2027-01-01): 15 comments, all fixed. The owner decided two: text, keys
  and scrolls name a point that is clicked first, and the lock is one of the operating system (the setup
  of the takeover test lets go of the first lock for it).
- **Not done:** the hands-on test on a real desktop. The owner skipped it while away from the computer.

Owner's decisions: the capability is CodeMason's own code, not DeskDive's MCP server; input
goes through the remote desktop portal and is confirmed by a person; a triggered run fails
at such a step; "Allow always" for the desktop holds for this session and window; wording and
alerts that exist are used again.

## Decisions to keep

- **Only a person approves** a workflow step. No agent, tool, trigger or HTTP route can.
  Drafting tools can never save, run, accept or approve.
- **Only a person can turn `DESK` on**, also not a model that can edit files. It is saved in
  the user's config like the other switches.
- **The consent text is the owner's choice** ("Choice A") and comes only from
  `App::unattended()`: "Nobody is there to answer: a command step that your permission rules
  do not allow fails. Agents can change files and run commands without asking, unless a rule
  denies it." The YOLO and `--yes` texts promise nothing about what still holds.
- An unfinished run holds back the next run of the same job.
- The workflow file as it is at the start of a run counts. A changed agent prompt is not
  noticed in the form (accepted, ruling R12).
- Rulings R1 to R17 in the ledger give the reasons for the rest.

## How to work here

- **Method:** the superpowers skills. Brainstorming, writing-plans, then
  subagent-driven-development: a new implementer for each task, a review, fix rounds, a line
  in the ledger. The owner chose this method for the triggers plan.
- **Answers to the owner:** English, short, plain words. Result or action first, state in a
  small table, at most five list items, one clear next step at the end. Times in +07.
- **Never change an existing assertion** without the owner's word, asked for each case.
- **Shared computer:** at most 4 build jobs. Other sessions work on it too; leave their
  processes and files alone. Commit by path.
- **Do not** open windows on the owner's desktop, push, merge or open a pull request unasked,
  poll pull requests, or read keys and the user's own config and credential files.
- The owner runs the app from the main checkout, which stays on `main`.
- Do not use `git checkout`, `restore`, `reset` or a bare `git stash` to undo work.
