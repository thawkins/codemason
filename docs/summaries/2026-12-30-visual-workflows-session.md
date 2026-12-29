# Session summary: visual workflows

Written on 2026-12-30 and updated the same day after the merge of `main`, for an agent that
takes over this work. It describes the state at that moment. **Trust git and the ledger over
this page**, because work went on after it was written (see "Check the state first").

## In short

- The owner is building a visual workflow capability, by the plan in
  [VISUALWORKFLOW.md](../plans/VISUALWORKFLOW.md). Phases 1 to 3 are merged into `main`.
- **Now:** phase 4a, *triggers*: jobs (schedule, webhook, by hand) that run a workflow. All
  nine build tasks are written, on the local branch `claude/workflow-triggers`. It is
  **not pushed** and has no pull request.
- `main` is merged into the branch, and the documentation of Task 9 is corrected.
- **Next steps:** final review, one round of fixes, full test run, the owner tries it, and a
  pull request only when the owner says so.

## Where things are

| What | Where |
| --- | --- |
| Worktree | `.claude/worktrees/tear-off-tabs` below the main checkout; run everything from its root |
| Branch | `claude/workflow-triggers`, with `main` merged at `89d515af` |
| Design | [workflow-triggers-design](../superpowers/specs/2026-12-29-workflow-triggers-design.md) |
| Build plan | [workflow-triggers plan](../superpowers/plans/2026-12-29-workflow-triggers.md), 9 tasks |
| Ledger | `.superpowers/sdd/2026-12-29-workflow-triggers/progress.md` in the worktree: every task, ruling and open point |
| Reports, rules | same folder: `task-N-brief.md`, `task-N-report.md`, `house-rules.md` (implementers), `reviewer-rules.md` (reviewers) |
| Pictures of the GUI | `target/temp/screenshots/task-07/` and `task-08/` |

The `.superpowers/` and `target/` folders are ignored by git. They exist only on this
computer, and `git clean -fdx` would destroy them.

## Check the state first

1. Read `AGENTS.md` and `AGENTS-LANGUAGE.md`. They bind every change.
2. In the worktree: `git status -sb`, `git log --oneline 89d515af..HEAD`, `git worktree list`.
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

**Merge of `main`:** `c4eb7275`. Both sides had used database version 33, so the step of this
branch is now `SCHEMA_VERSION` 35. Tests cover the four old databases: 32, 33 and 34 of
`main`, and 33 of this branch (`8f831a25`). `872a6171` clears clippy warnings from `main`.

**Reviews:** tasks 1 to 8 are clean. The review of Task 9 found sentences that promised more
protection than the code gives; the ledger says how its last round ended.

**Tests, as reported by the agents that ran them:** 3701 of 3701 focused tests after the merge,
and no known failing test. **Not run yet:** the complete suite, and anything on Windows.

## What to do next, in order

1. **Final review of the whole branch** on the most capable model, and the
   `material-reviewer` for the GUI. Then **one** round of fixes, with the list below. Look in
   the ledger first: the review may be running or done.
2. **Checks:** the `guards` skill, CI's dead-code lint and rustdoc check, then the complete
   suite once, with its output in a file.
3. **The owner tries it** in a real window. A real model is used only if the owner says so.
4. **Pull request** only when the owner asks. Offer Auto-fix afterwards; approval for
   Auto-fix or merging counts for one pull request only.

### Small points for the round of fixes

- **Notifications:** a target that hangs can delay scheduled starts by up to 10 s (send from
  a spawned task); `publish_waiting` comes after the sends in `workflow_run.rs`; `READ_WAIT`
  (500 ms) is not part of `EngineTiming`; five tests were not shown to fail, the one for
  server-sent events matters most.
- **Payload:** zero-width characters inside a closing tag pass the neutralising in
  `template.rs` (`after_closing_tag_name`); a payload into a role check and into an approval
  message is untested.
- **Form:** after a change of only an input or default it scrolls to unchanged steps; a
  refused job name stays visible after the form was left; the hint says "Enter create" while
  the Workflow field has the focus.
- **Server texts:** the doc line at `crates/codemason-server/src/routes/scheduled.rs:10` is
  wrong about the backend; the 409 text of `/scheduled/{id}/run` lacks the waiting case.
- **Other:** `TeamManager::try_new(Refuse)` reads the config twice; `RunView::own_folder`
  needs a better name; `unreadable_choice` splits a message at ": ". The ledger has the rest.

### Needs the owner's word

- `running_job`, `delete_idle_app_jobs` and `job_workflow_sessions_of_project` are called only
  by tests. Removing them means changing existing tests.
- `test_event_variants.rs` checks a count of 86 and lacks the new event and some older ones.
  Changing the count changes an assertion.

## After triggers, in the order the owner decided on 2026-12-30

1. **Deny-rule fixes**, a pull request of its own. Older gaps:
   - The config of a project can cancel deny rules of the user: its `agent.<name>` entry
     replaces the user's whole entry (`base.agent.extend(agent)` in
     `crates/codemason-config/src/config.rs`). Also check an `ask` rule of the project after a
     `deny` of the user, and `default_agent`.
   - `permissions` in an agent's profile file (`.codemason/agents/`) are not checked when a
     tool runs. `agent_deny_checker` in `session/permissions.rs` reads only the config.
   - The built-in `explore` is not limited to reading: it is offered the same tools as
     `general` and, as a sub-agent, changes files without asking. Fixing it is agreed.
   - For its design to propose: `plan`, `ask` and `security-auditor` have the same gap, the
     tool policy of a team leader is not checked, and `/plan` in a chat does not ask.
   - Found by reading the code, not reproduced yet: begin with failing tests. The owner
     expects a short design first.
   - Related, offered to the owner and not answered: jobs that run an *agent* still take
     allow and deny rules from the folder in which the app was started.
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
- Rulings R1 to R15 in the ledger give the reasons for the rest.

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
