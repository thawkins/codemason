# Tear-off tabs and session windows

Status: approved 2026-12-24. All three parts are built (`SPEC.md`, 6.1d, 6.1e and
6.1f). It builds on the two tabs of the
[workflow editor](2026-12-23-workflow-editor-design.md).

## Intent

Watch and steer several sessions at the same time, on several monitors, without
switching between them in one window.

**Done when** a person can drag the transcripts of three sessions out of the app, put
them on another monitor, and work in each one as in the main window, while two
workflows are open in windows of their own.

It is built in three parts, each a pull request that is useful by itself:

1. **Single tabs:** a panel or the workflow in its own window.
2. **Session windows:** one transcript with its prompt per session.
3. **Workflow windows:** several workflows at once.

## Not included

- Opening the windows again after a restart. The sessions come back, as today; the
  windows do not. On Wayland the app could not put them back in place anyway.
- Dragging a window back into the app. Wayland gives no window positions, so it could
  not work there; closing the window does the same everywhere.
- Joining torn-off tabs into one window, and splitting a torn-off window.
- Tearing off `Prompt` or `Queue`. The prompt goes with its transcript. (`Sessions` was
  in this list as well; the user asked for its window on 2026-12-28.)
- The terminal frontend.

It must never lose a draft, an attachment, a queued prompt or a workflow change
because a window was closed, and never send a prompt or an answer to another session
than the one its window shows.

## Approaches

Decided with the user on 2026-12-24.

| Question | Choice | Not chosen |
| --- | --- | --- |
| How a window is made | The app opens it, in the same process. While a window draws or takes input, the app works on the session of that window, as it already does for background sessions | The docking library's floating windows: off on Wayland, no taskbar entry, and one transcript only. A process per window: the runs live in the main one, so everything would have to be sent across |
| What the main window shows for a session that has its own window | A note, `This session is open in its own window`, with `Show window` and `Bring it back` | A second live copy: two prompts over one draft |
| A prompt in each window | Yes, with everything the main prompt can do | Windows to read only |

## Behaviour

### Tearing off and bringing back

- Drag a tab and let go outside the app's window: the tab opens in its own window.
  Letting go inside does what it does today. While the pointer is outside, a small
  label says that letting go opens a window. `Esc` cancels. On X11 and Windows the
  release outside may not reach the app; there, leaving the window with the tab opens it
  at once.
- `Move to own window` in the tab's right-click menu and in the command palette does
  the same without dragging. The fixed tabs of the left column have no such menu today;
  they get one with this entry only.
- Closing the window puts the tab back where it was, in the state it has.
  `Bring it back` in the palette and in the note does the same.
- Quitting or closing the main window ends the app, with the same question as today,
  and closes every window.
- The window has the frame the main window has (the app's own title bar, or the
  desktop's), a taskbar entry, and a size of its own. Where it opens is the desktop's
  choice on Wayland; elsewhere it opens at the pointer, or beside the main window.
- The interface scale and the theme are the same in all windows.

### Part 1: single tabs

`Workflow`, `Diff`, `Context`, `Auto-fix`, `Log`, `Tasks` and `Memory` can be torn
off. There is one window for each. They show what they would show in the main window,
so they follow the session that is selected there, the workflow too until part 3. The
title is the title of the tab.

- A shortcut that brings such a tab to the front (`Alt+2`, `Alt+L`, ...) brings its
  window to the front instead. If the desktop refuses that, the window asks for
  attention.
- Hiding the session list does not close them. The left column shows the remaining tabs.
- The palette has one entry for each tab (`Move Log to Own Window`, ...), because it
  cannot know which tab is meant, and `Bring All Tabs Back`.
- What is typed in such a window never reaches the prompt and never answers a question.
- Until part 2, every dialog opens in the main window, which comes to the front. The
  other windows are dimmed meanwhile, except for permission requests and rollback offers.

### Part 2: session windows

- Select a session, tear `Transcript` off, select the next one, and repeat. The main
  window always keeps a `Transcript` tab: it shows the selected session, or the note.
- With the note there is no prompt in the main window for that session, and typing
  goes nowhere. There is one window per session; asking again shows that window.
- The title is `codemason - <session name>`, as in the main window, and follows a
  renaming. While something waits for a person it is
  `codemason - <session name> (answer needed)`.

```text
+- codemason - Fix login timeout ------------------- _ [] X -+
| you    the login test fails on CI                          |
| agent  The token expires before ...                        |
|                                                       [v]  |
| +- queued (1) ------------------------------------------+  |
| | [+]  also update the changelog_                [clear] | |
| +-------------------------------------------------------+  |
| running 0:42 | opus | ~/Projects/shop                      |
+------------------------------------------------------------+
```

- **Prompt:** everything the main one does, through the same code: attachments (menu,
  paste and dropping a file), clear, the queue, growing and expanding, jump to end,
  history, the external editor, `@` files, `/` commands, `!` commands and `Esc` to stop
  the turn. The `/` and `@` menus belong to the window they were opened in and offer
  what the project of that session has.
- **Status line:** a short one: state, model, folder, and the messages that commands
  write there. A message appears in the window whose command wrote it.
- **Questions:** permission requests, questions, plan approvals, rollback offers,
  force-cleanups and the lists of a research to be checked of a session appear in its
  window and block only that window.
- Work in one window does not disturb another: each keeps its own scroll position,
  text selection, draft and open menu.
- When the session is deleted or closed, its window closes. A finished sub-agent's
  window stays until the person closes it.
- A session counts as read while its window has the keyboard.

### Which session a command works on

A command typed in a window runs for the session and the project of that window. What
differs is where the person sees the result. The rule is per subcommand:

| Group | Examples | In a session window |
| --- | --- | --- |
| Works on the session or its project | `/clear`, `/compact`, `/cancel`, `/resume`, `/context`, `/model`, `/agent`, `/undo`, `/queue`, `/loop`, `/spec`, `/research`, `/team`, `/review`, `/triggers`, `/project rename` | Same as in the main window |
| Shows another session | `/session switch`, `/session new` and every other subcommand that selects a session | The main window changes and comes to the front. The window keeps its session |
| Shows a panel or a workflow of the session | `/log`, `/memory`, `/task`, `/workflow view`, `/workflow edit`, and the shortcuts for `Tasks`, `Memory`, `Context` | The main window selects this session, so that the panel is about it, and the panel comes to the front, in the main window or its own |
| Changes the whole app | `/theme`, `/config`, `/provider`, `/router`, `/mcp`, `/plugins`, `/connectors`, `/yolo`, `/security`, `/i18n`, `/verbosity`, `/thinking-display`, `/mouse`, `/websearch`, `/webapi`, `/alog`, `/editlog`, `/gcf`, `/db`, `/cron`, `/update`, `/reload`, `/quit` | Works at once for all windows |

- The plan lists every command and subcommand with its group, and a test fails when one
  has no group.
- **Shortcuts** follow the same rule: those for the prompt, the transcript and the turn
  act on the window that has the keyboard, those that select a session act on the main
  window. The palette opens in the window where it was asked for.
- **A queued command** of a session with a window runs at its turn. Today it waits until
  the session is selected; an open window counts as that.
- **Dialogs** that exist once in the app (theme, provider, plugins, and also the pickers
  for model, agent and history, the loop setup and the output view) open in the window
  that asked, and apply to its session. There is one at a time, and until it is closed
  the other windows are dimmed and say which window has the dialog. This keeps today's
  rule that one dialog has the keyboard. Permission requests and the other questions
  above are not among them: they block only their own window.

### Part 3: workflow windows

- Tearing `Workflow` off leaves a new, empty `Workflow` tab in the main window, so the
  next workflow can be opened and torn off too. Each has its own file or run, undo
  history, zoom, selection and questions.
- A torn-off workflow keeps the session and folder it had, and a run started from it asks
  its permissions in that session. The tab in the main window follows the selection.
- A file is open for editing once. Opening it again shows the window that has it.
  A run can be shown in several windows.
- The title is `codemason - <workflow>`, with `*` for unsaved changes.
- Closing a window puts the workflow back in the main tab if that is empty. Otherwise
  the workflow is closed, after the usual question about unsaved changes.
- `/workflow edit` and `/workflow view` use the main tab, or the window that has the
  workflow already.
- Quitting asks once and names every workflow with unsaved changes.

## How it is built

- **Windows:** `codemason-gui` keeps a list of open windows: what each shows, its view
  state (transcript scroll and caches, prompt state, key routing) and its frame. Each
  draws by itself (an egui deferred viewport) and borrows the one shell, on the same
  thread. They were drawn in the main window's pass at first, but GNOME does not draw a
  minimized main window, and they stood still with it.
- **The session of a window:** app-core gets one public way to run something "as" an
  open session. It is the existing swap of a background session, extended to keep the
  menus and status line per window. Drawing and typing use only the swap. The commands,
  skills and agents that the `/` menu offers are kept per project, so that typing reads
  no files. A command that runs, typed or from the queue, also switches the project's
  services, and switches them back afterwards.
- **Results that arrive later** go to the session they were started for, never to "the
  selected one". `with_origin_session` is a start, but it falls back to the selected
  session when the other one was closed. Such a result goes to the log, and to the
  session's stored messages if it would have been one. The plan lists the places that use
  the selected session after waiting, and fixes each.
- **Drag:** the docking library lets the app decide about a release
  (`DockContent::resolve_drag`), which gives the pointer position. Tabs that are fixed
  today can be picked up but still dropped only outside.
- **Workflows (part 3):** the one editor and the one run view of the `App` become a
  list, each with a number that its window holds.

## Speed

- Windows in which nothing changes cost no redraw while the app is idle.
- One session that streams must not lay the transcripts of the other windows out again.
- Four session windows of 1,000 messages each, one of them streaming, stay under 16 ms
  of app-core and layout time per frame in a release build. A bench measures this.
- A minimized or covered window must not hold up the others.

## Not confirmed yet

Two things depend on the desktop and cannot be proven by an automatic test. A small
test program exists, but no result from a person's desktop was recorded:

1. That GNOME on Wayland reports a release outside the window. If it does not, tearing
   off by dragging does not work there, and `Move to own window` is the way. (X11 and
   Windows: see "Tearing off".)
2. That a minimized window does not slow the others down on GNOME.

Part 1 is where both show up. The user tries them there by hand, before part 2 is built.
If the second fails, the design of the windows is looked at again before part 2.

## Tests

- **app-core:** acting as a session changes only that session, for typing, sending,
  queueing, attaching, stopping and answering a permission, also when the selected
  session changes in between. Every command is in one group. A late result lands in its
  own session.
- **GUI (`egui_kittest`):** tear off by drag and by menu, close to bring back, the note
  and its buttons, one window per session, the title with and without a waiting
  question, a dialog in one window blocking the others, a permission request blocking
  only its own.
- **By hand:** the two points above, moving to another monitor, and two scale factors.

## Documents to change

`SPEC.md`, `GUI-QUICKSTART.md`, `QUICKSTART.md`, `CHANGELOG.md` and `docs/NEWUI.md`,
each with the part it describes.
