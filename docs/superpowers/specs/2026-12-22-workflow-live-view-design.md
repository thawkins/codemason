# Workflow live view (visual workflows, phase 2)

Status: approved 2026-12-22. Scope and order come from section 6.2 of
[VISUALWORKFLOW.md](../../plans/VISUALWORKFLOW.md). Phase 1 is described in
[2026-12-21-workflow-runner-design.md](2026-12-21-workflow-runner-design.md).

## Intent

See a workflow run as a graph while it happens: which step is running, waiting or
failed, and what it produced. It also tests the drawing approach before the
phase 3 editor is built on it.

**Done when** a user can see which step is running, waiting or failed, and open its
session.

## Not included

- Any change to a workflow file, including moving a step card.
- Starting a run from the pane, or opening the pane when a run starts.
- Team, For each and Desktop steps, and triggers.

The pane must never decide what runs next, and must never make approval possible
for anything but a person.

## Approaches

| Question | Choice | Not chosen |
| --- | --- | --- |
| Where it lives | A dockable pane in the right column beside Diff: the chat stays visible, and the pane can be widened or floated. It starts narrow | A full-window view: more room, but hides the chat |
| How it is drawn | egui's `Scene` with our own cards and links | Mermaid: its steps cannot be selected. A node-editor crate: a new dependency for few step types |

## Behaviour

**Opening.** `/workflow view [run]` or a command palette entry. Without a run it
shows the newest run of the focused session's folder. The pane closes like Diff.

**Layout, top to bottom:** run picker and actions, graph, step list, details of the
selected step.

```text
+- Workflow ------------------------------------------+
| [implement-and-review 3f2a  waiting v]  Fit  Cancel |
|  +-------+ done +-------+ done +---------+          |
|  | build |----->| test  |----->| review  |--+       |
|  | done  |      | done  |      |confirmed|  |       |
|  +-------+      +-------+      +---------+  v       |
|      ^---- contradicted, max 3 ----+   +---------+  |
|                                        | accept  |  |
|                                        | waiting |  |
|                                        +---------+  |
| Steps: build done | test done | > accept waiting    |
| Accept this change?            [Approve] [Reject]   |
| Attempts, output, reason             [Open session] |
+-----------------------------------------------------+
```

**Graph**

- Steps run left to right in columns by distance from the start. A saved `layout`
  position wins; only steps without one are arranged.
- A card shows the step id, its type and its state. State is shown by icon and text
  as well as colour. A step that has not started is "not started".
- Each link carries its exit name. A repeat link is drawn back to the step it
  returns to, with its exit and attempt limit.
- Pan, zoom, and a Fit button. Clicking a card selects the step.

**Step list.** Holds every step in run order. Everything the graph offers can be
done from here by keyboard. The graph and the list share one selection.

**Details.** Output, reason and earlier attempts of the selected step, and Open
session when the attempt has one.

**Actions.** Approve and Reject (with an optional note), Cancel and Resume call the
same `WorkflowService` methods as `/workflow`, and a run continued here is followed
the same way. Cancel asks for confirmation. A run of another folder is view-only,
and the pane names that folder.

**Refresh.** On `WorkflowRunUpdated`, and every 3 seconds while the pane is visible,
because a run in another process sends no events. Reads happen off the UI thread; a
late answer for a run no longer selected is dropped. A failed read keeps the last
state and says so. A run whose stored file cannot be parsed shows its step list
without a graph.

## Structure

| Part | Contents |
| --- | --- |
| `codemason-workflow` | `layout`: a pure function from a workflow to step positions |
| `codemason-storage` | Run queries limited by folder and count, and a list query without the stored text |
| `codemason-agent` | `WorkflowService` uses those queries |
| `codemason-app-core` | The pane's state and actions, and `/workflow view` |
| `codemason-gui` | A step card in `material`, the pane in `panels`, and its `PaneId` |

## Fix first

Each is its own commit, with a test that fails without the fix.

1. `status` without a run id loads every stored run with its full text.
2. A step agent that was stopped or panicked stays listed as running in the Agents
   view until the application exits.
3. The `uncertain` check seen in the phase 1 real-model run. Its cause is unknown:
   reproduce it and record the reply before changing anything.

## Tests

- Layout: branch, join, loop, disconnected step, partly saved positions.
- State: changes from events, a run owned by another process, a late answer.
- Actions: view-only for another folder, Cancel confirmation.
- Pane, with `egui_kittest`: reach, select and act on every step by keyboard.
- By hand: a real run watched in the application.

## Left to the builder

Card size and spacing, link curves, icons, the number of runs in the picker, and
names of types and functions. SPEC.md, QUICKSTART.md and CHANGELOG.md are updated in
the same pull request.
