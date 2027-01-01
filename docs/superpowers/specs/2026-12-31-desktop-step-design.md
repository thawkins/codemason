# Desktop step (phase 5, items 2 to 7)

**Status:** revised 2026-12-31 after the owner's correction: the capability is built into
CodeMason itself, not reached through DeskDive's MCP server. Items 1 (images in tool results,
the `DESK` switch, `desk_look`) are built; their design is `2026-12-30-desk-tool-design.md` and
`2026-12-30-tool-images-design.md`.

**Built so far:** item 2 (this design), and items 4 and 5 — the observe/act loop
(`codemason_agent::workflow::desktop_step`) and the one-at-a-time lock
(`codemason_agent::workflow::desktop_lock`), both tested against fakes.
**Not built:** items 6 and 7 — the workflow format's `desktop` step
(`codemason_workflow::Step` has no `Desktop` variant and `MAX_VERSION` is still 2), its
validation, the runner branch that takes the lock and calls `run_goal`, and the actor that
sends `Request::Act` through `desk::Helper`. Until those land, both modules are
`#[doc(hidden)]` and no workflow can ask for a desktop step: a file that says
`type: desktop` is refused as an unknown step.

## Intent

A workflow can act on a real application window: look at it, operate it towards one goal, and
report whether the goal was met. CodeMason does the looking and the acting itself. Nothing is
linked to or called through DeskDive.

## Review of DeskDive (item 2, for reference only)

DeskDive v0.5.2 (released 2026-12-26) is Apache-2.0 and not archived. Its design was read for
ideas: an observe/act loop over the desktop, a goal, and a session that can wait for a person.
No code or protocol from it is used.

## Goals

- A `desktop` step: a goal, the window it concerns, a time limit, and exits `confirmed`,
  `contradicted` and `uncertain`.
- Each round: look at the window (as `desk_look` does), decide the next action with the
  configured model, act, look again, until the goal is seen or the time limit passes.
- Only one desktop step runs at a time, across every workflow and every CodeMason process.
- A desktop step in a triggered run fails at once: nobody is there to give consent.
- Cancel and time-out stop the loop and release the desktop; Ctrl+C does the same.
- "Acted, but could not check" is `uncertain` and never repeats on its own.

## Non-goals

- Any link to, or call through, DeskDive's MCP server or code.
- Whole-screen capture, video, or sessions that outlive the run.
- Windows and macOS input in this part. Their window capture is not built either (see
  `2026-12-30-desk-tool-design.md`), so the step is Linux-only until they are.

## Approaches for the action layer (open)

1. **Input through the XDG RemoteDesktop portal, in `cdmn-desk` (recommended).** The same
   portal family as the window capture, so it works under Wayland and needs no new unsafe code.
   The desktop shows its own consent dialog when the session starts. Cost: a second portal
   session, and its consent appears each time the step starts.
2. Input injected by X11 calls (`XTEST`). Simpler, but does not work under Wayland, and a
   crate for it would need an audit and the unsafe policy.

## Design

- **Step type:** `desktop` in a version 3 file, with `goal`, `app` (the window's title or
  process name), `timeout_secs`, and the three exits. Validation rejects it while `DESK` is off.
- **Loop:** the step starts one capture (as `desk_look`) and one input session in `cdmn-desk`.
  Each round it sends the picture and the goal to the step's model, which answers with one
  action (click, type, key, or done with a verdict). `cdmn-desk` performs the action and
  returns the next picture. The loop ends on the model's verdict, the time limit, or an error.
- **Lock:** `codemason-agent/src/workflow/desktop_lock.rs`, already built and tested. Taken
  before the session opens and released after both portal sessions are closed. A lock whose
  owner process is gone is taken over.
- **Stopping:** every exit closes the input and capture sessions, then checks that they closed.
  If a session did not close, the step reports that and keeps the lock until CodeMason exits.
- **Waiting:** the desktop's own consent dialog is the only wait. The step shows "waiting for
  you at the desktop" while that dialog is open.

## Open choices for you

1. **Input.** The RemoteDesktop portal in `cdmn-desk` (approach 1). Recommended.
2. **Confirmation per action.** (a) The model's action runs without a question, bounded by the
   goal and the time limit. (b) Each action also needs a confirmation in CodeMason. I recommend
   (b) for the first release: an action on a real window should not run unseen.
3. **Triggered runs.** Fail at once. Recommended.

## Left to the builder

- The action vocabulary (click, type, key, scroll) and its validation.
- The lock log line for a takeover.
- The consent text: screenshots go to the configured model, as `DESK` already says.

## Tests

The loop runs against an in-memory desktop: a scripted model and a fake window whose picture
changes with each action. Cases: goal reached, time limit, unclear result (`uncertain`), a
lost portal session, cancel during an action, a session that will not close, and a second step
while one holds the lock. A hand test on Linux against a real desktop is the final check.
