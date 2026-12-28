# Workflow dry run (visual workflows, phase 3, second part)

Status: approved 2026-12-28, built, not merged. Scope from point 8 of section 6.3 of
[VISUALWORKFLOW.md](../../plans/VISUALWORKFLOW.md). It builds on the editor,
[2026-12-23-workflow-editor-design.md](2026-12-23-workflow-editor-design.md).

## Intent

Find mistakes in a workflow before it spends money or changes files. `Start this
workflow?` already lists the steps, but not what happens when a step fails, a check
says no or a person rejects. In a dry run a person chooses the result of each step and
sees where the workflow goes.

**Done when** a person can walk any path of an open workflow to its end, by mouse or by
keyboard only, the path is the one a real run with the same results takes, and nothing
was started, written or sent.

## Not included

- Drafting by an agent (point 9). It gets its own design and pull request.
- A dry run on the command line or as a slash command.
- Saying whether a command would be allowed, asked about or refused. Hooks and the
  security analyzer decide that only when the command runs.
- Time and cost. The `minutes` limit is not simulated.
- Typing what a step would answer, and saving or sharing a path.

## Approaches

| Question | Choice | Not chosen |
| --- | --- | --- |
| What it is | Step through it, choosing each result (chosen by the user) | A fuller list on one page: the reader works out the branches alone |
| Where it lives | In the editor, as a mode of the `Edit` side (chosen by the user) | The `Run` side: a pretend run among real ones. A text command: no canvas, and it cannot see unsaved changes |
| How the path is found | `RunState`, which the real runner uses, with the start rules of the runner added in the same crate | A second set of rules, which could differ from a real run |

## Behaviour

```text
 implement-and-review   DRY RUN - nothing is started
 [Back] [Restart] [Fit] [Close dry run]
+----------------+---------------------------+--------------------+
| Path so far    |  [build]  -->  [test]     | review             |
| 1 build  done  |   done          done      | check by "general" |
| 2 test   done  |                  |        | Prompt: ...        |
| 3 review ?     |               [review]    | Result:            |
|                |                now        | confirmed          |
| Agent starts   |                  |        | contradicted       |
| 2 of 20        |               [accept]    | uncertain          |
+----------------+---------------------------+--------------------+
```

**Starting.** `Dry run` is next to `Run`. It needs a workflow without errors or
unfinished fields; otherwise the reason is written below the buttons, as for `Run`.
Unsaved changes are allowed: what is on screen is what is walked. Warnings do not block
and are shown.

**Choosing.** The steps that would be running or waiting now are marked on the canvas
and in the path, and the first is selected. Its panel shows the agent and model, the
command or the message, the prompt, and one button for each exit. Choosing one moves on
and selects the next step. When several steps run at once, the person can select any of
them, so the order in which they finish can be tried too.

**What is shown of the text**

- `Inputs` are fields in the panel, filled with their defaults. A required one that is
  empty does not block; its place in a prompt reads `(input goal)`. Values are kept
  while the workflow is open, so they survive an edit and another dry run. They are not
  passed on to a real run.
- The output of an earlier step reads `(output of build)`. A step that did not run
  reads as in a real run.
- Hidden characters are written out, as in the start question.

**Repeats.** `contradicted` on a repeating check goes back to its first step, and the
panel says `attempt 2 of 3`. After the last attempt it follows its link or fails.

**Limits.** `parallel` and `agent_starts` count as in a real run: a step beyond
`parallel` shows `queued`, and the run fails when an agent step has no start left. The
count of agent starts is always in sight.

**The end.** The panel says `The run would complete` or `The run would fail`, with the
step and exit or the limit that caused it. Steps that never ran are shown as skipped or
not reached. Steps still running at a failure are named, because a real run lets them
finish.

**Back and Restart.** `Back` takes back the last choice, also from the end. `Restart`
goes to the beginning.

**While it is open** the workflow cannot be edited, saved or run; those buttons are
not shown and their keys do nothing. `Close dry run` returns to the editor with the same selection and
undo history. A question of the editor, such as about unsaved changes, comes first as
always. Closing the file, opening another or quitting ends the dry run without asking
about it.

**In a window.** It works in a workflow window as in the tab, and each has its own.

**Keyboard.** The path, the canvas and the exits are reached as in the editor, and
nothing typed there reaches the prompt. No key other than Enter or Space on a focused
exit chooses a result.

## Structure

| Where | What |
| --- | --- |
| `codemason-workflow`, new `dry_run.rs` | `DryRun`: the workflow, the choices made, what is running, waiting or queued, the agent starts, the outcome, and the filled-in text of a step. Pure: this crate cannot start, read or write anything |
| `codemason-app-core`, editor | Holds the open `DryRun` and the input values beside the document |
| `codemason-gui`, new panel file under `workflow_editor/` | Draws it with the existing canvas, step cards and step list |

`Back` replays the choices but the last, so no state has to be undone.

The runner is not changed. Its rules for `parallel` and `agent_starts` are inside its
async loop; the dry run states them again, and a test runs both on the same results.

## Tests

- For the same results a `DryRun` and the real runner, with stand-in agents, start the
  same steps in the same order and end the same way: a straight path, both sides of a
  branch, a join, parallel steps with a limit, a repeat that ends well and one that runs
  out, a rejected approval, and the agent limit.
- `Back` restores exactly the state before, also after a repeat and from the end.
- A dry run of an unsaved workflow leaves the file, the list of runs and the session
  database unchanged.
- Only a press on an exit chooses it. A key held from before does not.
- The whole path can be walked by keyboard only, and each control has a name for screen
  readers.

## Documentation

SPEC.md 19H.8 (and its last limit, which says there is no dry run), QUICKSTART.md,
GUI-QUICKSTART.md, CHANGELOG.md, and the status of phase 3 in VISUALWORKFLOW.md.

## Calls made here

These were not discussed. Each can be changed:

1. Agents, commands and limits are shown, but not whether a command needs permission.
2. An empty required input does not block a dry run.
3. The workflow cannot be edited while its dry run is open.
4. There is no slash command for it.
