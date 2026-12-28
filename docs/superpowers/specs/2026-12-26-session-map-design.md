# Session map

Status: approved 2026-12-26, from a mockup.

## Intent

One window shows every active session, what each is doing, how sessions, projects and
pull requests belong together, and what waits for a person, with a way to go there.

**Done when** a person with several projects sees at a glance which session needs them,
presses its button, and is in front of the question, in whichever window shows it.

## Not included

- The terminal frontend.
- Answering a question, approving a workflow step, resuming Auto-fix or merging from the
  map: it only goes there.
- A card for a workflow run: what waits in it is on the card of its session.
- Moving cards by hand.
- Dependencies that are only written in a pull request's description.
- A card for the schedule of a job (`/scheduled`): only the session it runs in is shown.
- Work done by another CodeMason process: its sessions are listed, but as idle, because
  only the process that runs a session knows its state.

## Approaches

| Question | Choice | Not chosen |
| --- | --- | --- |
| Where it lives | A `Session map` tab beside `Workflow`, which tears off with the existing panel windows | A window of its own kind: a second way to do the same thing |
| How it is drawn | Our own cards and lines in an egui `Scene`, as the workflow canvas does | The workflow canvas itself: it knows steps of one size in one graph, not projects with nested agents. A graph crate: a new dependency |
| How lines find their target | The target branch of a pull request, read from the forge and stored | Asking the forge from the map: slow, and against its rate limits |
| When the jump is built | Last, on the finished session windows | A version for the main window first: it would be written twice |

## What it shows

```text
+- codemason - Session map ------------------------------------------------+
| [v Working 4] [v Needs you 3] [v Waiting for Auto-fix 1] [v Open PR 5]   |
| [ Idle 14 ]                                                              |
|                     (Go to next waiting (3) >)  Fit  ||  [Update every v]|
| +- codemason  github.com/acme/codemason -----+ +- parcel-tracker ------+ |
| | [Session map window  ] -opened-> (#358 ..) | |                       | |
| |   |- [explore    running]             |    | |                       | |
| |   '- [reviewer   waits for ...]   waits for| |                       | |
| | [Store the PR base   ] -opened-> (#355 ..) | |                       | |
| +--------------------------------------------+ +-----------------------+ |
| Events: now    #43 Retry-After  conflict with its base -> woke Client .. |
| legend                 Sessions updated 1 s ago - PRs checked 2 min ago  |
+--------------------------------------------------------------------------+
```

- **Projects** are boxes, in the order of the sessions sidebar. A project without a
  shown session has no box. A session without a project is under `No project`.
- **Sessions** are cards: title, branch, state. States: `working`, `needs you:
  permission` / `question` / `plan` / `approval`, `waits for Auto-fix on #N`,
  `finished, unread`, `failed`, `idle`. A working or waiting card says since when.
  The session of a job that was created in the app is shown, since it can
  wait for you too, and is working while the job runs, open or not. Runs of jobs from the config file are not shown.
  A session whose workflow runs a command step is working too.
- **Agents** are small cards below their session: running, paused and waiting ones,
  teammates (`waits for <names>` when blocked), and the 3 newest finished ones. A leader
  that is collapsed in the sidebar is open here, so that nothing that waits is hidden.
- **Pull requests** are cards at the right: number, title, one detail, state. Only open
  ones. A request that several sessions share is drawn once, below the first of them,
  with a line from each.
- **Request states**, the first that applies: `Auto-fix paused`, `conflict with its
  base`, `checks failed`, `checks running`, `ready to merge`, `open`. `checks running` and
  `ready to merge` need what Auto-fix reads; a request it does not watch can show failed
  checks or a conflict, and is `open` otherwise. When the stored state
  cannot be read, the card says `state unavailable`, never that all is well.
- **Lines:** `opened` (session to request), session to agent, `forked from` (dashed),
  `waits for` (request to request).

**Waits for.** Request A waits for B when both are open, in the same repository of the
same host, and A targets the branch B comes from. A target that is the project's default
branch never counts. When the target is another branch without a known request, the
detail line says `into <branch>`.

**Forks.** CodeMason does not record which session a fork was copied from. The map
needs that stored. Forks made before this change show no line.

**Loops.** A session that runs a `/loop` says `working in a loop` and has a loop card below
it, before its agents:

- the goal, on one line;
- `Done when <command> passes`, or `Done when the agent says so` without a check command;
- a bar for the budget nearest to its limit, and `step 12 of 64`, `1.2M of 5M tokens`; the
  tokens stand alone when there is no limit;
- what it is held to, when set: `may change <paths>`, `must not change <paths>`, `N tools`.
  What does not fit is in the tooltip, with the whole goal, the agent and whether
  checkpoints are on.

A loop that waits for a person has the state of its session (`needs you: ...`) and keeps
its card.

When the loop ends, however it ends, the card becomes a completion card: `Loop finished:
goal reached`, `Loop finished: budget used up`, `Loop stopped` or `Loop failed`, the goal,
the steps, and the result of the check or the reason. It has the button `Acknowledged`,
which takes the card away and does nothing else. Until then the session says `needs you:
loop finished` and counts as waiting. The card also goes when a new loop starts in that
session; opening the session does not remove it. It is stored, so it is still there after a
restart, until it is acknowledged or the session is deleted. A loop that is still running
when CodeMason is closed has not ended and leaves no card.

**Spec runs.** A session that runs `/spec impl` says `working on a spec` and has a run card
like that of a loop:

- `Spec: <name>`, and the task being worked on, with its id and title. Tasks that run at
  the same time (`--parallel`) are given as `T-008, T-009 and 1 more`;
- a bar and `6 of 14 tasks done`, then `next: <task>`. The tooltip lists every task with its
  state;
- halted: `paused at T-007`, counts as waiting, with the button `Open session`.

When the run ends, the card becomes a completion card, as for a loop: `Spec finished:
<name>` with `Next: /spec converge checks the code` (or why the spec's own status was left
alone), or `Spec stopped: <name>` with `stopped at T-007` and the reason. It has the button
`Acknowledged`, which takes the card away and does nothing else. Until then the session says
`needs you: spec finished` or `needs you: spec stopped` and counts as waiting. The card also
goes when a new run starts in that session; opening the session does not remove it. It is
stored in the same way as that of a loop.

Beside it is the button `Check coverage`. It shows the report of `/spec coverage` (which
requirement is covered by which finished task) in a dialog over the map. The card stays, no
agent runs, and nothing is written to the session. When the spec cannot be read, the dialog
says why.

Done means what it means in the transcript's own progress card: the task's turn ended
without the agent reporting it as blocked. The map does not check the code.

**Waits for Auto-fix.** A session that does nothing itself while Auto-fix watches its open
request: it is woken when checks fail, a conflict appears or a review comment arrives. It
has a state, an icon and a chip of its own, and is not counted as needing the person.

**Active.** Shown by default: working, needs you, waiting for Auto-fix, or with an open
request; `failed` is
always shown. `Idle` adds the other sessions that are not archived. Each chip turns its
group on and off; a session is shown while one of its groups is on.

## Updates and motion

- `Update every`: 1, 2, 5, 10 or 30 seconds, 2 at first, remembered. It sets how often the
  map reads the state of the sessions. Requests keep the schedule of the forge refresh.
- Pause stops both the reading and all motion. The footer then says `Paused`.
- Dots run along the lines of work in progress; icons turn; the cards of sessions that
  wait pulse. Cards slide to a new place in 0.2 s. 30 frames a second at most. While nothing moves or
  the app's animations are off, an update costs two frames, one that reads and one for the
  housekeeping that follows. There are none for the map while it is not visible or paused.
- The view is fitted when the map is first shown and with `Fit`, never by an update. A
  person can pan and zoom.
- Drawing reads no files and no database; only an update does.

## Events

Every Auto-fix event is shown when it happens, not with the next update: checks failed,
conflict, new review comment, ready to merge, Auto-fix paused, merged or closed, and a
failed Auto-merge. The end of a loop is one too: `Loop reached its goal after N steps`,
`Loop used up its budget`, `Loop stopped` or `Loop failed`, with the reason when there is one. So are the steps of a
spec run: `T-006 done (6 of 14)`, `Spec finished`, and `Spec stopped` with the reason.

- **On the map:** for 5 seconds a pulse runs from the request to its session, both cards
  are outlined (for a loop or a spec only its session, without a pulse), and a label says what happened and what it did: `session woken`, `queued`
  (the session is busy), `not delivered` (its queue is full), or nothing more for a notice.
- **In the `Events` strip** below the map: time, request, what happened, and what it did.
  Newest first, three lines high, scrollable, the last 50 since the app was started.
  Pressing a line goes to the session, by the same rule as the buttons.
- A session that a chip hides still has its events in the strip. An event that is dropped
  because Auto-fix was turned off or the session has another request now is not shown.
- While paused, events are added to the strip, without motion. Without animations the
  label and outlines are shown still.
- "When it happens" is when CodeMason learns of it: Auto-fix asks the forge on its own
  schedule (`vcs.autofix.poll_secs`).

## Going to a session

**What waits:** a permission request, a question, a plan to approve, a paused
Auto-fix, a paused spec run, a workflow run with an approval to decide, or a
loop or spec run that has ended (`Acknowledged`). Each has a button: `Answer`, `Open
session` on a request or a run, or `Open workflow` on the session of a workflow run, whose
approval is given in the workflow. A run whose session has no card is counted too.
`Go to next waiting (N)` goes
through them, the longest wait first, and is not there when nothing waits. Pressing a
session or agent card goes there too; pressing a request opens it in the browser.

1. The session has a window of its own: that window comes to the front with the keyboard.
   The main window keeps its place and its selected session.
2. Otherwise the main window comes to the front, selects the session and shows its
   transcript.
3. For an agent the same holds for the session in which its question can be answered.
4. For a workflow run it is the workflow window that has the run open, else the main window
   with the `Workflow` tab and the session of the run.
5. If the desktop refuses to bring a window forward, that window asks for attention.

The map stays open. `Open session` does not resume Auto-fix or a spec run, and
`Open workflow` approves nothing.

## Constraints

- Material components first (`codemason_gui::material`); state is never shown by colour
  alone; every card and button has an accessible name and can be reached with the keyboard.
- 100 sessions with 100 requests: layout and drawing under 8 ms in 95 of 100 frames, release build.
- Session windows (`docs/superpowers/plans/2026-12-25-session-windows.md`) must be in
  `main` before the jump is built. Its window list and `has_session_window` are used as
  they are.

## Left to the builder

Exact spacing, line routing, and how many boxes stand side by side.
