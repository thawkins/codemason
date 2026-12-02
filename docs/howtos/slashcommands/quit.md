# /quit

> "Exit codemason" (SlashCommandDef, crates/codemason-app-core/src/app/state.rs).

## Overview

`/quit` asks for confirmation before it exits: it arms the quit dialog
(`App::request_quit`), which names how many sessions are open and how many of
them are running an agent turn. Nothing stops while the dialog asks. `Quit`
sets the application's running flag to false, which unwinds the main event loop
and returns to the shell; `Cancel` (or `Esc`) dismisses the dialog and leaves
every session and its turn exactly as it was. `/exit` is an alias handled by
the same code path, so both commands behave identically and either name can be
used.

The same dialog answers every quit path: the File tab's `Quit`
(`UiCommand::Quit`), `Ctrl+D` after `Ctrl+C`, and the window's close button or
`Cmd+Q` while a turn runs. One dialog, one rule, so no surface can end the
process without an answer.

`/quit` and `/exit` are the only slash commands that bypass the
`ensure_session()` gate in the dispatcher: they run even when no session is
active, because asking to exit must always be possible. They take no
arguments, have no help form, and produce no message-window output.

The handler is the single `quit`/`exit` arm in
`crates/codemason-app-core/src/app/slash.rs`, which calls
`App::request_quit`.

## Syntax

```
/quit
/exit
```

Both forms are exact aliases: the dispatcher matches `"quit" | "exit"` to one
arm that arms the confirmation dialog.

## Options / Subcommands

None. `/quit` (and `/exit`) take no forms, arguments, or help variant.

## Examples

### Leave the GUI

```
/quit
```

The quit dialog appears, naming the sessions it would close. `Quit` closes the
window and the launching shell prompt returns; `Cancel` keeps everything as it
was. No `From: /quit` block is printed; the command acts by ending the event
loop.

### Alias form

```
/exit
```

Identical behaviour to `/quit`.

### Quit without an active session

```
/quit
```

Because the session gate is bypassed, this works even in a freshly launched
GUI with no conversation started. Contrast with most other commands, which
report `[warn] No active session` when `ensure_session()` fails.

## Output

- No message-window output. The effect is the quit dialog
  (`App::quit_confirm_open`); confirming it sets `is_running = false` on the app
  state, which the main loop observes and uses to shut down.
- The status bar does not receive a new entry; the window closes directly once
  the dialog is confirmed.

Note: `Ctrl+C` then `Ctrl+D` and the window's close button arm the same dialog,
so all three ask identically; the shortcuts themselves are documented in
GUI-QUICKSTART instead.

## Related

- `codemason session resume <id>` (CLI) - return to a stored session in a future run
- `/name` - label the session before quitting so it is easy to find again
- GUI-QUICKSTART.md - quit shortcuts (`Ctrl+D` | `Cmd+Q`) and the close-window confirmation