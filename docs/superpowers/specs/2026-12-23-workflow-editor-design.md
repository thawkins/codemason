# Workflow editor (visual workflows, phase 3, first part)

Status: draft for approval, 2026-12-23. Scope and order come from section 6.3 of
[VISUALWORKFLOW.md](../../plans/VISUALWORKFLOW.md). It builds on the live view,
[2026-12-22-workflow-live-view-design.md](2026-12-22-workflow-live-view-design.md).

## Intent

Make and change a workflow in the app without writing JSON, while the file stays
easy to review in git.

**Done when** a person can create, link, configure, save and run a workflow in the
app, by mouse or by keyboard only, and opening and saving an unchanged file leaves it
byte-identical.

## Not included

- **The second pull request of phase 3:** the dry run and drafting by an agent. No
  agent tool can open, change or save anything in the editor.
- Editing a run that has started. A run keeps its own copy of the file.
- Renaming, copying or deleting a workflow file. The name is shown, not edited.
- Editing a file that does not parse. The editor shows the error and the path.
- Several open workflows at once, and recovering unsaved changes after a crash.
- New step types, and any change to the file format.

It must never lose a person's text: not in the file, not on disk, not in the editor.

## Approaches

Decided with the user: phase 3 is split into two pull requests, and the hand editor
comes first. The other choices are proposals that this document asks to approve.

| Question | Choice | Not chosen |
| --- | --- | --- |
| How a file is changed | Find the edited value in the text and replace only that part, with a small scanner in `codemason-workflow` | Write the whole file again: reorders steps and adds `limits`. Keep the key order with a `serde_json` feature: still loses the formatting, and changes every crate. A JSON-editing crate: a new dependency for a few operations |
| Where it lives | Its own tab in the centre, beside the chat, because it needs width. It can be moved like any pane | Inside the Workflow pane: a run could not be watched while editing |
| How it is drawn | The live view's `Scene`, cards and link routing, shared by both | A second canvas |

## Behaviour

```text
+- Editor: build-and-review * -------------------------------------------+
| [Undo] [Redo] [Arrange] [Fit]                     2 problems [Save] [Run] |
|-----------+--------------------------------------+-------------------|
| + Agent   | [build]--done-->[test]               | Step   review     |
| + Command |     ^              | done            | Type   Check      |
| + Check   |     :              v                 | Role   [v]        |
| + Approval|     :.........[review] ! 1           | Prompt ...        |
|-----------|      contradicted, max 3             | Repeat from [v]   |
| build     |                                      | Links             |
| test      |                                      |  confirmed -> [v] |
| > review !|                                      | ! needs a prompt  |
+-----------+--------------------------------------+-------------------+
```

**Opening.** `/workflow edit <name>`, `/workflow new <name>`, and `Edit Workflow` in
the command palette, which offers the workflows found. `new` refuses a name that is
already used where it would be saved, and writes nothing until the first Save. It is
saved in the project's `.codemason/workflows`, found as `/workflow` finds it, or
made in the focused session's folder. A new workflow starts without steps.

**Editing**

- Add a step from the palette. It gets a free id such as `agent-1`. An agent step
  takes the first role; when there is none, a role `worker` with agent `general` is
  added in the same edit.
- Drag a card to move it. Drag from a named exit to a card to link them. Delete
  removes the selected step or link.
- Renaming a step also changes links, `repeat.from`, `layout` and
  `{{steps.<id>.output}}` in prompts and messages. An id that is used or not valid is
  refused and says why.
- Deleting a step also removes its links and its `layout` entry. A `repeat.from` or
  a template that names it stays and is shown as a problem, because removing it
  would silently change what another step does.
- With nothing selected, the settings show description, inputs, roles and limits.
  Roles and inputs are renamed with their references, as steps are.
- **Positions.** A file without `layout` is arranged automatically. The first move
  stores the position of every step, so that no other card jumps. From then on a new
  step gets a stored position too. `Arrange` removes `layout`.

**Undo and redo** restore the exact text. Typing in one field is one undo step. They
go back past a save.

**Keyboard.** Every action works without a mouse. The step list selects, the settings
panel links and unlinks with an exit and a target, and keys move the selected card.
A key typed in the editor never reaches the chat's prompt.

**Problems.** The same `validate` as `run`, plus the check that each role's agent
exists, after every edit. A problem is shown by icon and text on its step, in full in
the settings, and in the count at the top. A workflow with errors can be saved, but
not run. Warnings do not block a run.

**Saving**

- The file is replaced in one operation and keeps its access permissions, line
  endings and byte-order mark. A symbolic link stays a link; its target is changed.
- If the file on disk is no longer the one that was opened, or was deleted, nothing
  is written. The editor shows the difference and offers `Overwrite`,
  `Load from disk` and `Cancel`.
- A failed save keeps the changes and says why.
- Closing the tab, opening another workflow and quitting the app ask first when there
  are unsaved changes: `Save`, `Discard`, `Cancel`.

**Running**

- `Run` is available when everything is saved, there are no errors, and the focused
  session's folder finds this same file under this name.
- It first shows the agents, commands and warnings, as `/workflow run` does, and a
  field for each input. Pressing `Start` there is the consent.
- What starts is exactly the text on screen. If the file changed on disk, it does
  not start, and the save question above is shown.
- The run opens in the Workflow pane.

File text is drawn literally, as in the live view: no Markdown, links or images.

## Structure

| Part | Contents |
| --- | --- |
| `codemason-workflow` | `edit`: pure operations from a text to a new text. No I/O |
| `codemason-agent` | Finding a file to edit, reading it with its path, creating and saving it with the conflict check |
| `codemason-app-core` | The open document: text, saved text, undo, selection, problems, and `/workflow edit` and `new` |
| `codemason-gui` | The editor tab, its dialogs, and the canvas shared with the live view |

**Safety net for edits.** Each operation also makes its change on the parsed
`Workflow`. The new text must parse to exactly that value; if not, the edit is
refused and the text stays as it was. A fault in the scanner can then never damage a
file silently.

Reading, writing and agent lookup happen off the draw thread.

## Fix first

Each is its own commit, with a test that fails without the fix.

1. `validate` does not check `version`.
2. A link from an unknown step names no step. It is reported on the step it leads to,
   when that exists.
3. An empty `prompt`, `run` or `message` passes without a word. It becomes a warning,
   not an error, so that existing files keep running.

## Tests

- **Text:** open and save is byte-identical for every example file, and for CRLF, a
  byte-order mark, one-line JSON, tabs and unusual key order. Each operation changes
  only its part. Random edits on random files always satisfy the safety net.
- **References:** renaming updates every one, and leaves similar text alone.
- **Undo:** any sequence of edits, undone, gives back the exact text.
- **Saving:** a changed, deleted, read-only and linked file; permissions are kept.
- **Running:** refused for unsaved changes, errors, another folder and a file changed
  on disk.
- **Pane, with `egui_kittest`:** build a workflow by keyboard only, from `new` to
  `Start`; drag a card and a link; no key reaches the prompt.
- **By hand:** the same in the real window, by the user.

## Left to the builder

Card and panel sizes, key choices, icons, wording, how long a pause ends an undo step,
the undo limit, and names of types and functions. New Material components go in
`codemason_gui::material`. SPEC.md, QUICKSTART.md, CHANGELOG.md and the phase status in
VISUALWORKFLOW.md are updated in the same pull request.
