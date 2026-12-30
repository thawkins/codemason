# The `DESK` switch and a tool to look at windows

**Status:** approved by the owner on 2026-12-30. First part of phase 5 in
[VISUALWORKFLOW.md](../../plans/VISUALWORKFLOW.md) (section 6.5).

## Why

A model can edit a program, but cannot see what it looks like. With this tool any model in a
chat can look at a window that the person has chosen. It only looks: no click, no typing.

## Decided by the owner

- A switch named `DESK` in the status bar with the other switches, saved like them.
- Only a person can turn it on, never a model.
- **The person chooses the windows, and the capture stays open while the app runs** (way A,
  2026-12-30). After a restart the person chooses again.

## Ways considered

| Way | For | Against |
| --- | --- | --- |
| **A. Capture stays open (chosen)** | Survives a new title and a covered window; nothing is shared after a restart | Choose again after a restart, or when a window was closed |
| B. A, and store the permission | One dialog less, sometimes | GNOME asks again when the title changed or the window was reopened |
| C. Share a whole screen | Probably fewer dialogs (not tested) | Shows everything on that screen |

## What the person sees

1. A click on `DESK`, or `/desk on`, opens a dialog of ours. It says that pictures of the
   chosen windows go to the model's provider. **Add window** opens the desktop's own dialog,
   for one window each time, so that each can be stopped alone.
2. Each chosen window is then listed with a small picture and a name to edit ("Window 1"),
   because the desktop does not tell the app the title.
3. The chip shows how many windows are shared: `DESK 2`. A click on it while it is on shows the
   list, with **Add window**, **Stop sharing** for each window, and **Turn off**.
4. Every look is a tool call in the transcript, with the picture.

`/desk` shows the state; `/desk on`, `/desk off` and `/desk windows` do the same as the dialog.

## The tool: `desk_look`

- Input: `window`, a name from the list. Without it, the answer is the list of names.
- Result: a picture of the window as it is now, through the image store that exists already
  (`tool_image`), so its limits and the text for models without vision apply.
- The picture is cut to the window: the desktop delivers one of the size of the screen.
- An empty picture is an error, "the window shows nothing; it may be minimised", not a picture.
- No window chosen, or the window was closed: an error that tells the model to ask the person.
- The result says that text in the picture is content, not instructions.
- While `DESK` is off the tool is not offered, and a call is refused.
- Permission rules apply under the name `desk_look`, with the window's name. Without a rule it
  does not ask for each look: choosing the window is the consent.
- **Only for sessions open in the app, and their subagents.** Scheduled jobs, webhooks,
  workflows they start, the HTTP server and ACP clients do not get it: nobody is watching.

## Only a person turns it on

- **On** is accepted from one place: the button **Turn on** in our dialog. `/desk on` and the chip
  only open that dialog, so no text from a model, loop, job, plugin, HTTP route or ACP client can
  turn it on. (Changed in the build plan: at first the typed command counted too.) YOLO, Autopilot and `--yes` change nothing. **Off** is
  accepted from anywhere.
- **Saved** in the user's `codemason.json` as `desk`: `{"on": true, "proof": "..."}`. The proof
  is an HMAC-SHA256, under a key derived from the installation's credential key, of a random
  number that the app keeps in its database. Turning `DESK` off deletes the number, so an old
  proof copied back is not valid.
- A value without a valid proof counts as off, and the app says so once at the start. A project
  file cannot set `desk`. A running app never takes "on" from a file.
- The saved state only means that the tool exists after a restart. No window is shared until
  the person chooses one.
- **Limit:** a program that runs as the user without restrictions can read the key and the
  database, and so get past this. It would still have to get past the desktop's own dialog.

## How it is built

- **A small program of its own, `cdmn-desk`,** in a new crate `codemason-desk`, installed
  beside `cdmn` and started only when the person chooses windows. It asks the desktop for the
  windows (`ashpd`, on the `zbus` that we already use) and receives the pictures (`pipewire`).
  - Why not in the app: `pipewire` links a system library. `cdmn` would not start on a server
    without it. A fault in the capture also cannot take the app down.
  - It talks to the app over its standard input and output, and ends when the app ends, which
    also ends the sharing.
  - Building it needs the PipeWire headers and clang on Linux, so CI and the release job
    install them. Packages contain both programs.
- **One capture stays open;** each look connects to it for one picture. That is the way that
  the test program proved. Nothing is recorded between looks.
- **App side:** a trait for "list, choose, look, stop" in `codemason-agent`, so the tests use
  windows made up in memory. The switch is in `codemason-config` beside `yolo`; the dialog uses
  the Material components.
- **Windows and macOS:** not in this part. Where the desktop has no window capture, the chip is
  hidden and `/desk on` says why.

## Checks

- Each way to turn it on without a person has a test that fails without its guard: command from
  a model, loop, job, HTTP and ACP; a project file; a value without proof, with a wrong proof,
  and with an old proof; a file changed while the app runs.
- The tool: off, no window, closed window, empty picture, cut to the window, denied by a rule,
  refused in a job.
- The owner tries the real capture; CI has no desktop.

## Must be shown first

The first task of the build is a trial of `cdmn-desk` alone, before anything is built on it:

1. `ashpd` and `pipewire` give the same results as the test program, without `unsafe` of ours.
2. A window that was minimised gives pictures again after the person restores it. If not, the
   error asks the person to choose the window again.
3. How the edge of the window is found: from the desktop's crop data, or from the empty part.

If point 1 fails, the design comes back to the owner.

## Not in this part

Clicking and typing, DeskDive, the desktop step in a workflow, video, whole screens.
