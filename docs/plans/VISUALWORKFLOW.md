# VISUALWORKFLOW: visual agent workflows, using DeskDive's design

Status: direction agreed 2026-12-21 (section 7). Phase 1 (file format, runner,
`/workflow` and `cdmn workflow`) is built on branch `claude/visual-workflow-management-17747f`
and documented in SPEC.md section 19H; the run with a real model is still open.
Phases 2 to 5 are not started.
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
canvas) that reuses CodeMason's agents, teams and automations, apply DeskDive's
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
| Triggers | `AutomationDefinition`: webhook or schedule, run history, dispatch | Runs one agent with one prompt |
| Approval | Permission and question events | No approval step between agents; an unanswered question answers itself after 100 minutes |
| Drawing | Mermaid in the transcript, Material components, dockable panes | Mermaid is view-only; no canvas |

### Three findings that shape the design

1. **Swarm progress depends on the frontend.** Blocked teammates are released by
   `App::poll_swarm_unblock` (`app-core/src/app/swarm.rs:330`), polled by the app.
   The workflow runner must live in `codemason-agent`, so that scheduled and
   server runs work without a window.
2. **A stopped teammate counts as a finished dependency.** The same function
   treats `Idle` and `Stopped` members as complete (`swarm.rs:371`), even if their
   task is not. From reading the code, a stopped predecessor can release its
   dependents. This was not reproduced. The runner must use recorded step outcomes
   instead, and the swarm behaviour deserves its own check.
3. **MCP images reach the model as text.** `McpToolWrapper` serialises the whole
   result to a JSON string (`tool/mcp_tool.rs:147`). DeskDive's `desktop_observe`
   returns a base64 JPEG, so the model would get encoded text, not a picture.
   This must be fixed before desktop steps are useful.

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

| Step | Does | Exits | Release |
| --- | --- | --- | --- |
| Agent | Runs one agent with a prompt | done, failed | 1 |
| Command | Runs a shell command under existing permissions | done, failed | 1 |
| Check | Judges a result by exit code or a verifying agent | confirmed, contradicted, uncertain | 1 |
| Approval | Waits for a person | approved, rejected | 1 |
| Team | Runs a blueprint through a team leader | done, failed | 2 |
| For each | Runs a step per list item, with a parallel limit | done, failed | 2 |
| Desktop | Drives an application through DeskDive | confirmed, contradicted, uncertain | 3 |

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
- The terminal UI lists and runs workflows but does not edit them visually.

### 5.5 Running and safety

- **State:** record each run and step attempt in storage, like automation runs, so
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
- **Triggers:** `AutomationDefinition` gains an optional `workflow` field, so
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

## 6. Delivery order

| Phase | Delivers | Done when |
| --- | --- | --- |
| 1. Model and runner | File format, validation, Agent, Command, Check and Approval steps, `/workflow` commands | The example above runs headless; tests cover branch, join, repeat, cancel and resume |
| 2. Live view | Read-only canvas showing a run | A user can see which step is running, waiting or failed, and open its session |
| 3. Editor | Create, link, configure and save on the canvas; an agent can draft a workflow | Opening and saving an unchanged file leaves it identical |
| 4. Wider orchestration | Team and For each steps, triggers, "save this swarm as a workflow" | A finished swarm can be saved, edited and run again |
| 5. Desktop | MCP image support, DeskDive step | A workflow checks a real application window and stops cleanly |

Phase 1 comes before the canvas because the canvas is only as useful as what it
can run. Phase 2 comes before editing because it tests the drawing approach cheaply.

## 7. Decisions

Decided on 2026-12-21: DeskDive is used both as a design source and as a desktop
step, with the desktop step last (phase 5).

Still open:

1. **Is a graphical editor in the desktop GUI enough?** This assumes yes, with the
   terminal UI limited to listing and running.
2. **Should workflows replace blueprints eventually?** This assumes no: a
   blueprint stays the definition of a team, and a workflow can call one.
