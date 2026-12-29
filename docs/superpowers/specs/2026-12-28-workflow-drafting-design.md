# Workflow drafting by an agent (visual workflows, phase 3, last part)

Status: approved 2026-12-28; built and merged 2026-12-29 (thawkins/codemason#399). Scope from point 9 of section 6.3 of
[VISUALWORKFLOW.md](../../plans/VISUALWORKFLOW.md). It builds on the editor,
[2026-12-23-workflow-editor-design.md](2026-12-23-workflow-editor-design.md), and the dry
run, [2026-12-28-workflow-dry-run-design.md](2026-12-28-workflow-dry-run-design.md).

## Intent

Get a first version of a workflow by describing the job in the chat, and correct it in
words, without placing every step by hand. The agent draws; a person decides.

**Done when** a person can ask for a workflow in the chat and get it on the canvas
unsaved, can ask for a change to the open workflow and accept or refuse it as one list,
by mouse or by keyboard only, and no call of the new tools can save, run, accept or
approve anything.

**It has failed if** a person loses an edit of their own through a proposal, or accepts a
command that was not shown to them.

## Not included

- Accepting single items of a list.
- Drafting from a picture, and a request box in the editor.
- Changing a workflow that is not open in the editor. The agent asks the person to open
  it.
- Changing the name of a workflow, or the positions of its steps.
- Stopping an agent that may write files from writing a workflow file with the file
  tools, as it can today. The rule "a person saves" is about the new tools.

## Approaches

| Question | Choice | Not chosen |
| --- | --- | --- |
| What the agent may do | New drafts and changes to an open workflow (chosen by the user) | New drafts only: every correction by hand or by a whole new draft |
| How a change is handed over | In the chat, as a list of edit operations (chosen by the user) | A complete new text: key order and spacing change everywhere, and a rename looks like a deletion and an addition. A request box in the editor: it knows nothing of the chat, and is a second place to talk to an agent |

The cost of the choice: a large rework is a long list, in which an agent is likelier to
make a mistake. The list is then refused as a whole, with the reason, so that the agent
can correct it.

## Behaviour

### A new draft

- The person asks in the chat. The agent sends a name and a complete workflow.
- If the `Workflow` tab holds no workflow, and the session that drafted is the selected
  one or has the same folder, the draft opens there as a new workflow with `Unsaved
  changes`. It does not take the keyboard or bring the tab to the front: the
  title of the tab says that a draft is there, and the transcript gets a line with
  `Show`.
- Otherwise the draft waits, and what is in the tab stays. The line in the transcript of
  the session that drafted says that a draft is ready and has `Open in a window` and
  `Discard`. The window belongs to that session and its folder, whichever session is
  selected then. A waiting draft is lost on quitting and when its session is deleted,
  without a question; the transcript still has what the agent sent.
- While a draft waits, a new one from the same session takes its place, so that it can be
  corrected in words before it is opened. Once it is open it is changed by proposals.
- The name follows the rules of `/workflow new`: a name that is used where the file would
  be saved is refused, and so is that of a workflow that is open, or that waits from
  another session.
- The steps are arranged automatically. A `layout` from the agent is dropped.
- From then on it is an ordinary unsaved workflow: edit, dry run, undo, save, close.

### A change to an open workflow

```text
implement-and-review                      Unsaved changes
+-- The agent proposes 3 changes ---------------------------+
| + step  security-review   check, reviewer                 |
| ~ link  test: done -> security-review   (was: accept)     |
| + link  security-review: confirmed -> accept              |
|                  [Accept] [Refuse]  [ ] Show on canvas    |
+-----------------------------------------------------------+
```

- The list is above the editor of that workflow, in the tab or in its window. It names
  the session it comes from. The title of the tab or window says that a proposal waits,
  and the transcript gets a line with `Show`. It does not take the keyboard.
- **What is shown.** Every item in words, with `+`, `~` or `-`. Commands, prompts and
  messages are there in full, a changed one with its text before and after. Hidden
  characters are written out, as in the start question.
- **Effects on other steps are shown too:** the links that go when a step is deleted, and
  each prompt, message or role reference that a rename rewrites, before and after.
- **Accept** applies the whole list to the workflow as it is now, as one undo step.
  Nothing is saved. **Refuse** changes nothing.
- **Show on canvas** shows the result in the graph, for looking only. Steps and links are
  marked `new`, `changed` or `removed` in words, not by colour alone.
- **The person can go on editing** while a proposal waits. Each item remembers what it
  replaces or removes, with its effects on other steps. If that is no longer the same,
  for example because the person has since linked to a step that would be deleted, or has
  edited a prompt that a rename would rewrite, or the item cannot be applied, then
  `Accept` changes nothing and says which item no longer fits. The list stays, so that
  the person can undo the edit, or refuse.
- `Accept` is not available, with the reason written below it, during a dry run, while a
  question of the editor is open, and while a field is unfinished.
- **One proposal per workflow.** A new one from the same session takes the place of the
  waiting one. A press that was meant for the old list must not accept the new one; the
  same holds for the buttons of a waiting draft. One
  from another session is refused while one waits.
- Closing the workflow, or opening another in its place, ends the proposal without a
  question. So does deleting its session.

### What the agent sees

- **It does not wait.** The tool returns when the draft or proposal has been handed over.
  The agent is told that a person decides, and not to say that the change was made.
- **The decision** (a proposal accepted, refused, or ended because the workflow was
  closed; a waiting draft opened or discarded) goes to
  the agent with the next message the person sends in that session. It starts no turn. It
  can also be read with the reading tool.
- **Mistakes come back at once.** A draft with errors in the checks of `run`, and a
  proposal that adds an error the workflow did not have, are refused with those errors.
  Warnings are returned but do not refuse. So a person is not shown a draft that cannot
  run.

## The tools

| Tool | Input | Result |
| --- | --- | --- |
| `workflow_read` | `name`, optional; `format`, optional | Without a name: the open workflows, each with name, whether it is unsaved, and the state of its last proposal; and the waiting draft of this session. With one: its text as on screen, its problems and its `revision`. With `format`, or when none is open: the file format with an example, and the names of the agents |
| `workflow_draft` | `name`, `workflow` | Handed over, with warnings; or the reasons for refusal |
| `workflow_propose` | `name`, `revision`, `changes` | Handed over, with warnings; or the first item that cannot be applied, and why |

- **Changes** are the editor's own operations (`Edit` in `codemason-workflow`): add,
  delete, rename and set a step; add and delete a link; set the description and limits;
  set, delete and rename an input or a role. `SetName`, `MoveSteps` and `Arrange` are not
  offered. A step that is added gets a stored position only if the file stores positions,
  as with `Add agent`.
- **Revision.** If the workflow was edited after the agent read it, the proposal is
  refused and the agent is told to read again.
- **Which workflows.** Only those the folder of the session finds or would save there. An
  open workflow of another project is neither listed nor readable.
- **Limits.** At most 50 steps in a draft or in the result of a proposal, and 256 KiB of
  text. Checking a long chain is slow (about 7 seconds for 99 steps in a debug build).
- **Untrusted text.** A workflow file can come from a stranger's repository. Its text is
  returned to the agent marked as data, not instructions.
- **Permission.** They do not ask, because they change nothing outside the editor. Their
  permission category is `workflow`, so rules and hooks can refuse them, and they are
  loaded when needed rather than sent with every request.

**Who has them.** Only the agent a person chats with in the desktop app. Sub-agents,
teammates, workflow steps, scheduled and triggered runs, `cdmn run`, the server, sessions
that run on another machine, and sessions that use a sandbox do not have them. A call from
there is refused. In a sandbox session every tool call goes into the sandbox, unless the
tool only asks the user something; these tools read, so they would need a new exception to
that rule, which is a security decision of its own.

## Structure

| Where | What |
| --- | --- |
| `codemason-workflow`, new `proposal.rs` | A list of edits with what each replaces: check it, apply it whole or not at all, and describe the result step by step for the list and the canvas. Pure |
| `codemason-agent`, new tool file | The three tools, the file format text, and the interface through which they reach the open editor. Without it (all surfaces but the app) the tools are not registered |
| `codemason-app-core`, editor | Implements that interface, holds the waiting draft and the proposal beside the document, and passes the decision on with the next message |
| `codemason-gui` | The list, the marks on the canvas, the line in the transcript, the titles |

A tool runs outside the thread that owns the editor. It sends a request and waits for the
reply, at most 10 seconds, then reports that the editor did not answer. A request that has
timed out must not be carried out later.

The interface has no function that saves, runs, accepts or answers a question, so a tool
cannot be made to do so by its input.

## Tests

- A property of the interface and of each tool: after any call, the workflow files, the
  list of runs and the text of an open workflow are unchanged.
- Applying a list gives the same text as doing the same edits by hand, and one undo
  restores the exact text before. Text that no item touches stays identical.
- A person's edit of something that an item replaces, removes or rewrites, also in another
  step, is kept and named, and nothing is applied. Any other edit is kept and the proposal
  still applies.
- A list with one bad item changes nothing. An outdated revision is refused.
- A draft of a session with another folder never opens in the tab, and its window has the
  folder of that session.
- A draft arriving while a workflow with unsaved changes is open leaves that one as it
  is.
- A press on `Accept` during the exchange of one proposal for another accepts neither.
- Commands, prompts and hidden characters of every kind of item are in the list.
- The tools are absent or refused for each surface named under "Who has them", and an
  open workflow of another folder is not readable.
- The example in the format text parses and has no errors, and every step type, exit and
  change operation is described in it.
- Accept, refuse, show on canvas and the lines in the transcript work by keyboard only,
  and each control has a name for screen readers.

A test with a real model costs money and needs the user's word. Without one it is not
known how good the drafts are, and the pull request must say so.

## Documentation

SPEC.md 19H.8 (and its last limit, which says that no agent can draft) and the tool list,
QUICKSTART.md, GUI-QUICKSTART.md, CHANGELOG.md, and the status of phase 3 in
VISUALWORKFLOW.md, which still says that the dry run is not merged.

## Left to the builder

The names of types and files, the wording of the tool descriptions and of the format
text, the exact JSON of a change, how a long list scrolls, and where the line in the
transcript is drawn, as long as the behaviour above holds.

## Calls made here

These were not discussed. Each can be changed:

1. Drafts and proposals never take the keyboard or bring a tab to the front.
2. A draft with errors is sent back to the agent, not shown.
3. A proposal of a second session is refused while one waits.
4. At most 50 steps.
5. The tools do not ask for permission.
6. A waiting draft is lost on quitting, without a question.
7. Sessions that use a sandbox do not have the tools.
8. The draft of a session with another folder than the selected one waits for `Open in a
   window`.
9. If the person has edited something a proposal would change, the whole proposal is
   refused, not merged.
