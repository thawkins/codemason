# VISUALWORKFLOW: visual agent workflows, using DeskDive's design

Status: direction agreed 2026-12-21 (section 7). Phase 1 (file format, runner,
`/workflow` and `cdmn workflow`) is built on branch `claude/visual-workflow-management-17747f`
and documented in SPEC.md section 19H; a run with a real model completed on
2026-12-22. Phase 2 (live view) was merged on 2026-12-23 (pull request 319) and is
documented in SPEC.md section 19H.7. Phase 3: the editor was merged (pull request 335)
and the dry run was merged (thawkins/codemason#389), and so was drafting by an agent
(2026-12-29). All three are documented in SPEC.md section 19H.8. The dry run was
tried in a real window on 2026-12-28; a noted look at the rest of phases 2 and 3 there
is still to be done. Phase 4a (triggers) was merged on 2026-12-30 and is documented in SPEC.md
sections 16A and 19F.7. Phase 4b is merged: the For each step (pull request 429) and the Team
step (pull request 430), documented in SPEC.md sections 19H.9 and 19H.10. Phase 4c (save a swarm as a
workflow, pull request 433) is merged and documented in SPEC.md section 19H.11. Phase 5 has its images in tool results (pull request 423) and `DESK` and `desk_look`
(pull request 426) merged, and so was the desktop step on 2027-01-02 (pull request 440), documented in
SPEC.md section 19H.12. It is CodeMason's own code, not DeskDive's, by the owner's decision, and has not been
tried on a real desktop yet. The first item of phase 6, the Condition step, is built and documented in
SPEC.md section 19H.13 and merged (pull request 442). The second, the Ask for information step, is built and
documented in SPEC.md section 19H.14; its pull request waits for the owner's word. The rest is planned in
section 6.
Reviewed: [DeskDive](https://github.com/lymvista/DeskDive) v0.4.1 on 2026-12-21
(README, architecture and CLI docs, `SKILL.md`, and parts of `src/control`,
`src/daemon`, `src/models` and `src/mcp.rs`). It was read, not installed or run.

## 1. Conclusion

**DeskDive has no workflow editor.** It is a desktop-control runtime: it lets a
model see the screen and use the mouse and keyboard, under local safety gates.
No node canvas, saved workflow or multi-agent graph appears in its docs or file
tree (its `canvas.rs` draws circles, boxes, arrows and labels over the screen).
The canvas and the workflow format have to be CodeMason's own.

DeskDive is still useful in two ways:

1. **As a design source.** Its control rules (typed outcomes, verification,
   human-only approval, one writer) are what a dependable workflow runner needs.
2. **As an optional step type.** A workflow could drive a desktop application
   through DeskDive's MCP server.

**Recommendation:** build a native workflow graph (file format, runner and egui
canvas) that reuses CodeMason's agents, teams and scheduled jobs, apply DeskDive's
control rules to the runner, and add DeskDive desktop steps last.

## 2. What DeskDive is

A Rust binary (MIT OR Apache-2.0) for Linux, macOS and Windows, in four layers:

| Layer | Contents |
| --- | --- |
| Entry points | Terminal UI, CLI, MCP server, local ACP agent links, on-screen overlay |
| Resident daemon | One process owns the desktop, held by an exclusive file lock |
| Inference roles | Speech, Brain, Decide, Motor, Verify; only Brain is required |
| Desktop backends | X11, Wayland, macOS, Windows |

Its longest planned unit is an `ActionBlock` of at most three input steps, off in
the example config. It is short-horizon control, not orchestration.

### Design ideas worth taking

| DeskDive design | Use in CodeMason workflows |
| --- | --- |
| Verdicts are `Confirmed`, `Contradicted` or `Uncertain`, each with a reason | A check step has three exits, so "could not tell" is never treated as a pass |
| `AppliedUnverified`: the action happened but the check failed, so do not retry | A step with side effects is never retried automatically after an unclear result |
| Roles are bound to models separately from the logic | Steps name a role; a table in the workflow maps roles to agents and models |
| `Confirm` can only be given locally; MCP callers cannot approve | An approval step accepts only a person's answer, never an agent's |
| Execution modes only get stricter (`Standard`, `StepConfirm`, `DryRun`, `Guide`) | A run can be made stricter than its file says, never looser |
| Stops after 3 actions without progress, blocks the 4th identical action | Every loop has a mandatory limit and a no-progress stop |
| Every command carries a session, generation and sequence number | Late results from a cancelled or superseded attempt are discarded |
| One owner holds the desktop lock | One runner owns a run's state; desktop steps run one at a time |

### Not worth taking

The overlay, capture and input code, the voice pipeline and the companion solve a
different problem. DeskDive's keyword list for spotting destructive actions is
also weaker than CodeMason's permission rules, which should stay in charge.

## 3. What CodeMason already has

| Need | Existing part | Gap |
| --- | --- | --- |
| Run one agent step | `AgentManager`; `SubagentComplete` carries status, finish reason and report path | None for a basic step |
| Dependency graph | Team `Task.depends_on`, with missing-id and cycle checks (`team/task.rs:325`) | No branches, conditions or loops |
| Parallel agents | Swarm: a goal becomes a task graph, one teammate per task | Generated each time; cannot be saved or edited |
| Saved team | Blueprints: `spawn-prompts.json`, `task-seed.json` | Lists of tool calls, not a graph |
| Triggers | `ConfigJob`: webhook or schedule, run history, dispatch | Runs one agent with one prompt |
| Approval | Permission and question events | No approval step between agents; an unanswered question answers itself after 100 minutes |
| Drawing | Mermaid in the transcript, Material components, dockable panes | Mermaid is view-only; no canvas |

### Three findings that shape the design

1. **Swarm progress depends on the frontend.** Blocked teammates are released by
   `App::poll_swarm_unblock` (`app-core/src/app/swarm.rs:330`), polled by the app.
   The workflow runner must live in `codemason-agent`, so that scheduled and
   server runs work without a window.
2. **A stopped teammate counted as a finished dependency.** At the review, the same
   function treated `Idle` and `Stopped` members as complete, even if their
   task was not. The runner uses recorded step outcomes instead. *Fixed since* in the
   swarm itself: the task list alone now decides what is completed.
3. **MCP images reach the model as text.** `McpToolWrapper` serialises the whole
   result to a JSON string (`tool/mcp_tool.rs:147`). DeskDive's `desktop_observe`
   returns a base64 JPEG, so the model would get encoded text, not a picture.
   This must be fixed before desktop steps are useful. *Fixed on 2026-12-30:* the model and the
   transcript get the picture (SPEC.md section 3.11.1).

## 4. Options

| Option | Gains | Costs |
| --- | --- | --- |
| A. Canvas over blueprints and swarm | Least new code | No branches, approvals or loops; inherits findings 1 and 2 |
| **B. Native graph, runner and canvas (recommended)** | Full control, works headless, files can be reviewed in git | Most work: a format, a runner and an editor |
| C. Draw in another app, read it through DeskDive | No canvas to build | A drawing has no exact meaning; results vary by model; needs a desktop session |

Option C could later help *import* a whiteboard sketch as a draft. It should not
be the source of truth.

## 5. Proposed design

The detailed phase 1 design is
[2026-12-21-workflow-runner-design.md](../superpowers/specs/2026-12-21-workflow-runner-design.md);
where the two differ, that document wins.

### 5.1 Structure

```mermaid
flowchart LR
  Canvas["GUI canvas"] --> File["Workflow file"]
  Chat["Agent drafts from chat"] --> File
  File --> Check["Validate"]
  Check --> Runner["Workflow runner"]
  Trigger["Slash command, schedule, webhook"] --> Runner
  Runner --> Agents["AgentManager"]
  Runner --> Teams["Team leader"]
  Runner --> Person["Approval"]
  Runner --> Desk["DeskDive over MCP"]
  Runner --> Events["Run events"] --> Canvas
```

| Part | Location | Responsibility |
| --- | --- | --- |
| Model | New crate `codemason-workflow` | Types, parsing, validation and the pure "what runs next" logic. No agent or GUI dependency |
| Runner | `codemason-agent/src/workflow/` | Starts steps, records outcomes, handles cancel and resume |
| Commands | `codemason-app-core` | `/workflow list`, `run`, `status`, `cancel` |
| Canvas | `codemason-gui` | Edit and watch workflows |

Keeping the scheduling logic pure means branches, joins and loops can be tested
without a model.

### 5.2 Step types

| Step | Does | Exits | Phase |
| --- | --- | --- | --- |
| Agent | Runs one agent with a prompt | done, failed | 1 |
| Command | Runs a shell command under existing permissions | done, failed | 1 |
| Check | Judges a result by exit code or a verifying agent | confirmed, contradicted, uncertain | 1 |
| Approval | Waits for a person | approved, rejected | 1 |
| Team | Runs a blueprint through a team leader | done, failed | 4 |
| For each | Runs a step per list item, with a parallel limit | done, failed | 4 |
| Desktop | Drives an application through DeskDive | confirmed, contradicted, uncertain | 5 |
| Condition | Compares a value with a text or a number | yes, no, uncertain | 6 |
| Ask | Shows a person a form and waits | answered, declined | 6 |

Rules:

- A step waits until each incoming link has either fired or can no longer fire,
  and runs if at least one fired.
- An exit with no link ends that path. An unlinked `failed`, `contradicted`,
  `uncertain` or `rejected` exit fails the run.
- Links form no cycles. Repetition is a `repeat` setting on a Check, used only when
  it is contradicted, naming the step to return to and a required maximum number of
  attempts. When the attempts
  run out, the exit is treated as unlinked and the run fails.
- A step reads earlier output with `{{steps.<id>.output}}`. Output is inserted as
  marked data, because it may hold untrusted text.
- Parallel steps that edit files need separate git worktrees or no overlap;
  validation warns when two parallel steps can both write.

### 5.3 File format

One JSON file per workflow, found like blueprints (closest wins):
`.codemason/workflows/<name>.json` in the project, then the user config folder.

```json
{
  "version": 1,
  "name": "implement-and-review",
  "inputs": { "goal": { "required": true } },
  "roles": {
    "builder": { "agent": "general" },
    "reviewer": { "agent": "general" }
  },
  "steps": {
    "build": { "type": "agent", "role": "builder", "prompt": "Implement: {{inputs.goal}}" },
    "test": { "type": "command", "run": "cargo nextest run" },
    "review": {
      "type": "check",
      "role": "reviewer",
      "prompt": "Does the change meet the goal? {{steps.build.output}}",
      "repeat": { "from": "build", "max_attempts": 3 }
    },
    "accept": { "type": "approval", "message": "Accept this change?" }
  },
  "links": [
    { "from": "build", "on": "done", "to": "test" },
    { "from": "test", "on": "done", "to": "review" },
    { "from": "review", "on": "confirmed", "to": "accept" },
    { "from": "review", "on": "uncertain", "to": "accept" }
  ],
  "layout": {
    "build": [0, 0], "test": [240, 0], "review": [480, 0], "accept": [720, 0]
  }
}
```

`layout` is separate so that moving a box never touches the logic in a diff. A
workflow without `layout` is arranged automatically, which lets an agent draft one.

### 5.4 Canvas

```text
+- Workflows ----------------------------------------------------------------+
| implement-and-review            [Validate] [Dry run] [Run]                 |
+----------+------------------------------------------------+----------------+
| Agent    |  +--------+    +--------+    +---------+       | review         |
| Command  |  | build  |--->|  test  |--->| review  |--+    | Type   Check   |
| Check    |  | done   |    | running|    | waiting |  |    | Role   reviewer|
| Approval |  +--------+    +--------+    +---------+  |    | Prompt ...     |
|          |      ^                            |       v    | Repeat max 3   |
|          |      +---- contradicted, max 3 ---+  +--------+|                |
|          |                                      | accept ||                |
+----------+--------------------------------------+--------++----------------+
```

- The same canvas edits a workflow and shows a live run. Selecting a step opens
  its settings, or its session and output during a run.
- Build it on egui's own pan-and-zoom `Scene`, which is in the pinned egui fork,
  with step cards added to `codemason_gui::material`. The step types are few, so a
  general node-editor crate adds little. `egui-snarl` 0.13 targets egui 0.37 and is
  the fallback if drawing links by hand proves costly.
- Every edit must also work by keyboard, with a step list beside the canvas.
- `cdmn workflow` lists and runs workflows but does not edit them.

### 5.5 Running and safety

- **State:** record each run and step attempt in storage, like scheduled runs, so
  a restart can resume. A step interrupted mid-run is marked uncertain and asks
  the person; it is not repeated silently.
- **Permissions:** steps use the normal permission rules. A project workflow file
  is untrusted content, as blueprint seeds already are, and cannot grant itself
  permissions or approve its own Approval steps.
- **Limits:** each run has a maximum number of agent starts, a time limit and an
  optional cost limit. The default cap of 8 background agents still applies, so
  the runner queues extra steps.
- **Unattended runs:** an Approval step pauses the run and notifies; it never
  approves itself on a timeout.
- **Triggers:** `ConfigJob` gains an optional `workflow` field, so
  schedules and webhooks work without a second trigger system.

### 5.6 DeskDive desktop steps

Connect through CodeMason's existing MCP client to `deskdive mcp`; do not link its
code. Six tools are offered: `desktop_observe`, `desktop_act`, `overlay_annotate`,
`session_status`, `session_resume` and `session_stop`.

- Fix finding 3 first, so that screenshots arrive as images.
- Run one desktop step at a time across all workflows.
- Leave confirmation to DeskDive's own on-screen card and show the step as
  "waiting for you at the desktop". Such a step cannot finish unattended.
- Cancelling the run calls `session_stop`.
- Screenshots can hold private data and go to the configured model, so desktop
  steps are off until the user enables them.

DeskDive is young: the repository was created on 2026-12-15 and has had six
releases since. Its Windows binaries are unsigned. Keep it optional, pin a version,
and treat its published performance figures as unverified.

## 6. Delivery plan

| Phase | Delivers | Done when | Status |
| --- | --- | --- | --- |
| 1. Model and runner | File format, validation, Agent, Command, Check and Approval steps, `/workflow` and `cdmn workflow` | The example runs headless; tests cover branch, join, repeat, cancel and resume | Built and merged 2026-12-22 |
| 2. Live view | Read-only canvas showing a run | A user can see which step is running, waiting or failed, and open its session | Built and merged 2026-12-23; look in a real window still to be done |
| 3. Editor | Create, link, configure and save on the canvas; an agent can draft a workflow | Opening and saving an unchanged file leaves it identical | Merged: editor, dry run, and drafting by an agent (2026-12-29) |
| 4. Wider orchestration | Team and For each steps, triggers, "save this swarm as a workflow" | A finished swarm can be saved, edited and run again | Triggers (4a) merged 2026-12-30; For each (pull request 429) and Team (pull request 430) merged; 4c merged (pull request 433) |
| 5. Desktop | Images in tool results, a tool to look at windows with the `DESK` switch, DeskDive step | A workflow checks a real application window and stops cleanly | Images in tool results merged (pull request 423); `DESK` and `desk_look` merged (pull request 426); the desktop step merged 2027-01-02 (pull request 440), as our own code without DeskDive; trial on a real desktop still to be done |
| 6. Richer steps | The major functions of Copilot Studio flows that CodeMason lacks (6.7) | Each function is usable in the editor, in a run and in a job, by mouse and by keyboard | Item 1 (Condition step): built on 2027-01-02, not merged yet |

Phase 1 comes before the canvas because the canvas is only as useful as what it
can run. Phase 2 comes before editing because it tests the drawing approach
cheaply. Phase 4 needs only phase 1, so it can move ahead of phase 3 if triggers
matter more than editing. Phase 5 needs only phase 1 and its own first step.

**Order after triggers** (decided by the owner on 2026-12-30):

1. The deny-rule fixes, a pull request of its own.
2. Images in tool results, then the tool to look at windows with the `DESK` switch (6.5,
   point 1).
3. Team and For each steps (4b).
4. Save a swarm as a workflow (4c).
5. The rest of phase 5: the review of DeskDive and the desktop step. Phase 6 follows.

The sections below set scope and order. Each phase still gets its own approved
design in `docs/superpowers/specs/` and its own pull request, as phase 1 did.

### 6.1 Phase 1: model and runner (built)

Design: [2026-12-21-workflow-runner-design.md](../superpowers/specs/2026-12-21-workflow-runner-design.md).
User documentation: SPEC.md section 19H and QUICKSTART.md.

A real-model run on 2026-12-22 stopped at the approval with exit code 3, and
approving it from a new process completed it. In that run the reviewing agent gave
no verdict, so the check was `uncertain`. On 2026-12-23, 8 of 8 real checks were read
correctly, so that result was not reproduced. They led to a fault in the code: when the
agent did not give its verdict in `agent_complete`, all the text of its run was
joined, so a sentence before a tool call spoiled a correct verdict after it. A check
now reads only the text after the agent's last tool call. This is a likely cause of
the original `uncertain`, not a proven one.

Known problems are filed as GitHub issues
[299](https://github.com/thawkins/codemason/issues/299),
[307](https://github.com/thawkins/codemason/issues/307) and
[308](https://github.com/thawkins/codemason/issues/308).

### 6.2 Phase 2: live view (built)

Design: [2026-12-22-workflow-live-view-design.md](../superpowers/specs/2026-12-22-workflow-live-view-design.md).
User documentation: SPEC.md section 19H.7 and QUICKSTART.md.

On 2026-12-23 the application was driven in the window test harness with real
storage, a real runner and a real model, in 6 runs: running, failed, repeated and
waiting steps, a decision from the pane, a run of another process, a run of another
folder, and interrupt and resume. That harness has no real window, so window
focus, a real mouse or trackpad and dragging the pane are still to be looked at.

Known limits: in a graph of about seven columns `Fit` makes the text on the cards
very small, and unreadable in a narrow pane; zoom in or use the step list. The run
picker does not say which folder a run belongs to.

Both problems under "Fix first" are fixed.

What was planned:

**Goal:** see a run as a graph while it happens, without being able to change the
file.

**Builds on:** `WorkflowRunUpdated`, which already carries the run, step, status and
step session; `WorkflowService::status`, which returns every attempt; the
dockable panes in `codemason-gui/src/dock.rs`.

1. **Automatic layout** in `codemason-workflow`: a pure function from a workflow to
   positions, in columns by distance from the start. Saved `layout` positions win;
   steps without one are arranged.
2. **View model** in `codemason-app-core`: the run's steps, states, attempts and
   waiting approvals, loaded from `status` and refreshed by the event.
3. **Step card** in `codemason_gui::material`, with a test. State is shown by icon
   and text as well as colour.
4. **Workflow pane:** pan and zoom on egui's `Scene`, links with their exit names,
   the repeat link drawn back to its start, and a fit-to-window command.
5. **Run list and step list** beside the canvas. Everything on the canvas can also
   be reached from the step list by keyboard.
6. **Opening a step** shows its session, output, reason and earlier attempts.
7. **Approve, reject, cancel and resume** from the pane, through the same service
   calls as `/workflow`.

**Fix first**, because the pane would expose them:

- `status` without a run id loads every stored run with its full text. The pane
  needs a query limited by folder and count.
- A step agent that was stopped or panicked stays listed as running in the Agents
  view until the application exits.

**Watch for:** a run started by `cdmn workflow` in another process sends no events to
the application. While the pane is visible it must also re-read the stored run
every few seconds.

**Tests:** layout of a branch, join, loop and disconnected step; state changes from
events; a run owned by another process; `egui_kittest` tests of the pane by keyboard.

**Not included:** any change to a workflow file.

### 6.3 Phase 3: editor (built)

Design: [2026-12-23-workflow-editor-design.md](../superpowers/specs/2026-12-23-workflow-editor-design.md).
Design of the dry run:
[2026-12-28-workflow-dry-run-design.md](../superpowers/specs/2026-12-28-workflow-dry-run-design.md).
Design of drafting by an agent:
[2026-12-28-workflow-drafting-design.md](../superpowers/specs/2026-12-28-workflow-drafting-design.md).
User documentation: SPEC.md section 19H.8 and QUICKSTART.md.

The first pull request has points 1 to 7 below and is merged. Point 8 (dry run) is merged
too (thawkins/codemason#389). Point 9 (drafting by an agent) is merged as well
(thawkins/codemason#399), and was tried by hand with a real model. Both problems under "Fix first" are fixed.

The editor was driven in the window test harness, by mouse and by keyboard only, with
real files and a real runner but without a model. That harness has no real window, so
window focus and a real mouse or trackpad are still to be looked at.

What was planned:

**Goal:** make and change a workflow without writing JSON, while keeping the file
readable in review.

**Builds on:** the phase 2 pane and the existing `validate`.

1. **Edits that preserve the file.** The model keeps steps, roles and inputs in
   sorted maps and always writes `limits`, so parsing and re-writing a file changes
   it even when nothing was edited. Editing must change only the affected part of
   the text and keep key order and formatting. Settle this first: the phase's "done
   when" depends on it.
2. **Edit operations** as pure functions in `codemason-workflow`: add, rename and
   delete a step, link and unlink, set a field, move a box. Renaming also updates
   links, `repeat.from`, `layout` and `{{steps.<id>.output}}` references.
3. **Undo and redo** over those operations.
4. **Canvas editing:** a palette of step types, dragging boxes, and drawing a link
   from a named exit. Each has a keyboard equivalent.
5. **Settings panel** for the selected step, and one for inputs, roles and limits.
6. **Validation as you edit**, with each problem shown on its step. An invalid
   workflow can be saved but not run.
7. **Saving:** write to a temporary file and replace. If the file changed on disk
   since it was opened, show the difference and ask; never overwrite silently.
8. **Dry run:** show the order, agents, commands and approvals without starting
   anything.
9. **Drafting by an agent.** The agent's draft opens on the canvas as unsaved. A
   person saves it and a person runs it; the agent tool can do neither.

**Fix first:** `validate` does not check `version`; parsing does, but an editor also
checks workflows that never went through a file. A link from an unknown step is
reported without naming a step, so the canvas could not show where the problem is.

**Tests:** every example file is byte-identical after open and save; moving a box
changes only `layout`; renaming a step updates every reference; undo restores the
exact text; a conflicting change on disk is not lost.

**Not included:** editing a run that has started. A run keeps its own copy of the
file, as in phase 1.

### 6.4 Phase 4: wider orchestration

**Goal:** run whole teams and lists of work as steps, and start workflows without a
person at the keyboard.

This is three separate pieces. Design and ship them one at a time. Point 1 of phase 5 comes
between 4a and 4b (see the order in section 6).

**4a. Triggers** (merged 2026-12-30; design:
`docs/superpowers/specs/2026-12-29-workflow-triggers-design.md`). Jobs made in the app can run
a workflow too. For point 5: a job starts no new run while its last one is unfinished. A
schedule and a webhook record a skipped run, and the sender of the webhook gets `409`.

1. `ConfigJob` gains an optional `workflow` with `inputs`, as an
   alternative to `agent` and `prompt`; setting both is an error.
2. A webhook payload can fill an input. It reaches prompts as marked data and never
   reaches a command.
3. Triggered runs use the non-prompting mode, so a command without a permission
   rule fails at once.
4. An approval leaves the run `waiting` and sends a notification through the
   job's dispatch targets. The run history needs a "waiting" state.
5. Decide what happens when a trigger fires while its last run is unfinished. The
   safe default is to skip it and record that.

**4b. Team and For each steps** (design, approved 2026-12-31:
`docs/superpowers/specs/2026-12-31-workflow-for-each-and-team-design.md`, which replaces points 4
and 5 where they differ; For each and Team steps are merged, with their texts, editor and session
map)

1. **Format:** both are new step types. A file that uses one declares `"version": 2`,
   so an older CodeMason refuses it with a clear message. Version 1 files stay valid.
2. **Team step:** runs a blueprint through the `team-leader` agent and waits. Its
   exit comes from the recorded task outcomes, so a cancelled or given-up task makes
   the step `failed`, whatever the leader's summary says.
3. **For each step:** runs one agent or command step per item of a JSON list, from an
   input or an earlier output, with a required maximum item count and a parallel
   limit. A list that does not parse is `failed`. Items reach a command only as
   environment variables, never as text in the command.
4. **State:** `RunState` and the `workflow_steps` key gain an item number, which needs
   a storage migration. Resume repeats only unfinished items.
5. **Limits:** teammates and items count towards `agent_starts` and the process-wide
   agent limit. An optional cost limit per run is added here, because this is where
   spending can grow without being noticed.
6. **Canvas:** a Team or For each card shows progress such as "3 of 8" and opens to
   list its members or items.

**4c. Save a swarm as a workflow**

1. Turn each subtask into an agent step and each dependency into a `done` link,
   keeping its agent type and model as a role.
2. Open the result on the canvas as an unsaved draft. Without phase 3, write it as a
   new file and refuse to replace an existing one.
3. Say what was lost: teammates can message each other, workflow steps cannot.

**Separate worktrees for parallel steps** stay out until the merge back is designed.
Until then validation keeps warning when two parallel steps can both write.

**Tests:** a trigger during an unfinished run; a payload containing instructions and
template syntax; a team with one cancelled task; a For each with a failed item, a
resume halfway and an over-long list; a saved swarm that validates and runs.

### 6.5 Phase 5: desktop steps

**Goal:** a workflow can look at and operate a real application window, with
DeskDive's own safety gates left in place. Section 5.6 has the rules.

Point 1 comes before 4b, the other points after 4c (see the order in section 6).

1. **MCP images**, useful without DeskDive and shipped on its own.
   `McpToolWrapper` still turns the whole result into JSON text
   (`tool/mcp_tool.rs:147`). Image content must reach models that accept images as an
   image, and be described in text to those that do not, with a size limit.
   No tool result can carry an image today, so this is new for every tool, not only MCP.
   *Both are built, 2026-12-30:* the design in
   [2026-12-30-desk-tool-design.md](../superpowers/specs/2026-12-30-desk-tool-design.md) is what
   holds where it differs from the text here.
   **A tool to look at a window** (asked for by the owner on 2026-12-29) comes right after
   it: any model in a chat can use it, not only a workflow step. It only looks; it does not
   click or type. It is off until a person turns it on, and a person decides which window
   is seen. Whether it is our own code or `desktop_observe` of DeskDive is for its design.
   Before that design, a small test program shows whether GNOME on Wayland lets the app
   capture another window without asking each time.
   **The switch is a `DESK` chip** (asked for by the owner on 2026-12-29) beside `LAZY` and
   `YOLO` in the status bar's Details (`Service` in `panels/status_bar.rs`), with a
   `/desk on|off` command. One switch covers looking at windows and, later, operating them.
   It is off by default, saved in the user's `codemason.json` with the same helper as `yolo`
   (`RuntimeFlag::persist_to_global`), and a project file cannot turn it on. While it is off
   no model is offered the desktop tools. It is a caution chip. It allows the tools to be
   used; it does not replace the confirmation of a click or of typing. The chip ships
   together with the first desktop tool, so that it never switches nothing.
   **Only a person can turn it on** (asked for by the owner on 2026-12-29): with a click on
   the chip or by typing the command. No tool, agent, workflow step, trigger, HTTP route or
   ACP client can, and YOLO and `--yes` do not. The saved value alone is not trusted, because
   a model that can edit files could write it: the app saves a proof with it that only the app
   makes, and a value without a valid proof counts as off and is reported. A running app never
   takes "on" from the file. Its design must say how the proof is made and state the limit: a
   program that runs as the user with no restrictions can get past any check of this kind.
   Each of these ways needs a test.
2. **Review DeskDive again** before building on it: its current release, tool names,
   licence and Windows signing. Section 2 describes v0.4.1 only. Pin the version.
3. **Setup and consent:** desktop steps are off by default, behind the `DESK` switch. Turning them on says that
   screenshots go to the configured model.
4. **Desktop step:** a goal, the application it concerns and a time limit, with exits
   `confirmed`, `contradicted` and `uncertain`. "Acted, but could not check" is
   `uncertain` and never repeats automatically.
5. **One at a time:** a lock covering every run and every CodeMason process, released
   if its owner dies.
6. **Waiting at the desktop** is its own state on the canvas. A desktop step in a
   triggered run fails at once instead of waiting for nobody.
7. **Stopping:** cancel, a time-out and Ctrl+C all call `session_stop` and check that
   the session ended.

**Tests:** a scripted MCP server stands in for DeskDive in the test suite: image
result, unclear result, lost connection, cancel during an action. The real product is
tried by hand on Windows, Linux and macOS before release.

**Stop here if** step 2 finds the project abandoned or its tools changed beyond
section 5.6. Step 1 keeps its value either way.

### 6.6 Rules for every phase

- Only a person approves. No agent tool, trigger, HTTP route or DeskDive result can.
- Step output, webhook payloads and screen contents are data, never instructions.
- A run cannot be made looser than its file or the user's permission rules.
- The runner works without a window. The canvas shows and edits; it never decides
  what runs next.
- Existing version 1 files keep working.
- SPEC.md, QUICKSTART.md and CHANGELOG.md are updated in the same pull request.

### 6.7 Phase 6: richer steps, compared with Copilot Studio

Asked for by the owner on 2026-12-29. Source: the
[flows overview](https://learn.microsoft.com/en-us/microsoft-copilot-studio/flows-overview)
and seven pages around it, read that day. They name conditions, loops, error handling and
requests to a person without describing how they behave, so the design of each function
below starts by reading its own page.

**Already there or planned:** the canvas, checking while editing, drafting by an agent,
approvals, a path for a failed step, stopping and resuming (built); schedules and webhooks
(4a); loops over a list (4b).

**To add,** one design and one pull request each, in this order. All need a newer file
`version`, as in 4b:

1. **Condition step.** Chooses a path by comparing an input or a step's output with text or
   a number, or a field of a JSON output. No model is used, so the same values always take
   the same path. A value that cannot be compared is an exit of its own, never a pass.
2. **Ask for information step.** Stops and shows a person a small form: text, number,
   choice, yes or no. Later steps read the answers. Only a person can answer, under the same
   rules as an approval, and a triggered run waits and notifies as in 4a.
3. **Outputs and workflows inside workflows.** A workflow names its results. A step runs
   another workflow, waits for it and reads them. Its agents count towards the limits of the
   outer run, its approvals still go to a person, and a workflow cannot contain itself.
4. **Tool step.** Calls one tool of a connected MCP server without an agent; this takes the
   place of connectors. The permission rules apply, and in a triggered run a tool without a
   rule fails at once. Inputs and outputs reach it only as argument values.
5. **An agent can start a workflow** as a tool and read its outputs. Starting one is consent
   for its agents to change files, so a person agrees to each start after seeing its steps.
   YOLO and `--yes` do not replace that, and an unattended agent cannot start one.
6. **Run again and figures.** Start an ended run again with the same inputs, as a new run.
   For each workflow: runs, share that succeeded, duration, tokens and cost.
7. **Versions.** Keep earlier saved versions, compare them and restore one as an unsaved
   change. A run already keeps its own copy.

**Left out:** billing by action, the hosted packaging and publishing, conversion of Power
Automate flows and the time-limited express mode belong to Microsoft's service. AI actions
are covered by the agent step, and data operations and the Python code node by the command
step.

## 7. Decisions

Decided on 2026-12-21: DeskDive is used both as a design source and as a desktop
step, with the desktop step last (phase 5).

Still open, with the answer this plan assumes:

| Question | Needed by | Assumed |
| --- | --- | --- |
| Is a graphical editor in the desktop GUI enough? | Phase 3 | Yes; `cdmn workflow` lists, runs and validates only |
| Should triggers come before the editor? | Phase 3 | No; the order above stands |
| May a person approve over the HTTP server? | Phase 4 | No; only in the application or a real terminal |
| Should workflows replace blueprints eventually? | Phase 4 | No; a blueprint defines a team, and a workflow can call one |
