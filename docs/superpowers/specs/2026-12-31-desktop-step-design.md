# Desktop step (phase 5, items 2 to 7)

**Status:** draft for approval, 2026-12-31. Items 1 (images in tool results, the `DESK`
switch, `desk_look`) are built; their design is
`2026-12-30-desk-tool-design.md` and `2026-12-30-tool-images-design.md`.

## Intent

A workflow can act on a real application window: look at it, operate it for one goal,
and report whether the goal was met. DeskDive does the looking and the acting; CodeMason
decides when a step runs, keeps the run safe, and records the result.

## What was checked (item 2)

DeskDive is at v0.5.2 (released 2026-12-26), Apache-2.0, not archived, last pushed
2026-12-29. Its MCP tools match section 5.6: `desktop_observe`, `desktop_act`,
`overlay_annotate`, `session_status`, `session_resume`, `session_stop`. The plan reviewed
v0.4.1. Not verified here: its Windows binaries are signed or not, and its performance
figures. Pin the version in config; do not follow "latest".

## Goals

- A `desktop` step: a goal, the application it concerns, a time limit, and exits
  `confirmed`, `contradicted` and `uncertain`.
- Only one desktop step runs at a time, across every workflow and every CodeMason process.
- A step that waits for a person at DeskDive's own confirmation card shows as
  "waiting for you at the desktop" on the canvas.
- A desktop step in a triggered run fails at once, because nobody is there to confirm.
- Cancel, time-out and Ctrl+C all call `session_stop` and confirm the session ended.
- "Acted, but could not check" is `uncertain` and never repeats on its own.

## Non-goals

- Linking DeskDive's code. It is reached through CodeMason's MCP client only.
- CodeMason's own click or keystroke confirmation. The plan leaves that to DeskDive's card.
- Whole-screen capture, video, or sessions that outlive the run.

## Approaches for the lock (item 5)

1. **Lock file in the app data folder (chosen).** Holds the owner's process id and a
   start time. A later process takes it when that process is gone. Works across processes
   with no new service.
2. A lock in the storage database. Shared, but a crashed run must be cleaned up by
   hand, and the database is per-project.

## Design

- **Step type:** `desktop`, version 3 of the file format, with `goal`, `app` (the window's
  title or process name), `timeout_secs`, and the three exits. Validation rejects a desktop
  step when `DESK` is off, as `desk_look` is unavailable then.
- **Run:** the step opens a DeskDive session with `session_status` to check it exists, then
  calls `desktop_observe` and `desktop_act` through the MCP client until the goal is met,
  the time limit passes, or the session reports that it needs a person.
- **Waiting:** a session that reports it is waiting for a person moves the step to the
  waiting state and keeps the lock. Resuming the step calls `session_resume`.
- **Lock:** taken before the session opens, released after `session_stop` has been
  confirmed. A lock whose owner process is gone is taken over, and the takeover is logged.
- **Stopping:** every exit path calls `session_stop`, then checks with `session_status`
  that the session ended; if it did not, the step reports that and keeps the lock until the
  owner exits.

## Open choices for you

1. **Confirmation.** (a) Rely on DeskDive's on-screen card for every action, as the plan
   says. (b) Also require a confirmation in CodeMason before each `desktop_act`. I recommend
   (a), because the card is shown on the real screen where the action happens.
2. **Triggered runs.** Fail at once, as the plan says. Recommended.
3. **Version.** Pin v0.5.2 in config and check its tool names at start. Recommended.

## Left to the builder

- The lock file's name and format, and the log line for a takeover.
- The text of the `DESK` consent, which already says screenshots go to the model.

## Tests

A scripted MCP server stands in for DeskDive: image result, unclear result, lost
connection, cancel during an action, a session that will not stop, and a second desktop
step while one holds the lock. The real product is tried by hand before release.
