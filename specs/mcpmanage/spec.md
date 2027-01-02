# MCP Management - Specification

## Purpose

An MCP server can be connected, refreshed, disconnected and bridged today, but
it cannot be **added**, and the only management surface is the `/mcp` slash
command plus a list-only `/mcp discover` dialog. This spec adds one Material
dialog that inspects, manages and installs MCP servers, and keeps every change
on the same code paths the slash commands already use.

Scope is the management layer only. Transport, launch, discovery scan,
notification routing and bridging are unchanged.

## Terminology

| Term | Meaning |
|---|---|
| configured server | A server whose definition is an entry in the `mcp` section of `codemason.json`. |
| bridged server | A server whose definition lives in an installed plugin's `mcpServers` section or a connector's `connector.json`, under a `<owner-id>.<server-id>` id. |
| discovered server | A definition the discovery scan proposes but that is not configured yet. |
| owner | The plugin or connector that declares a bridged server. |

## Functional Requirements

### The dialog

- **FR-001** A new dialog (`AppDialog::McpServers`) shows every MCP server the
  session has: configured, bridged and discovered. It is opened by
  `/mcp manage` and by the GUI's MCP entry point. Every other `/mcp` subcommand
  keeps its current behaviour.
- **FR-002** The dialog has three tabs, in this order: `Installed`, `Discover`,
  `Add`. `Installed` is shown when the dialog opens, except that `/mcp add`
  opens it on `Add`.
- **FR-003** The dialog is a Material modal sized like the other wide dialogs,
  built from `codemason_gui::material` components only, with a headline that
  names it and a close control that is Escape's click.
- **FR-004** The dialog takes every key while it is open. Escape closes it.
  Its state is `None` when closed, so `AppDialog::McpServers` reports closed.

### Installed tab - inspection

- **FR-005** Each row shows the server id, its status **as a word**
  (`connected`, `disabled`, `needs auth`, `failed: <error>`), its transport, its
  tool count and its source: `codemason.json` for a configured server, or the
  owner label and id for a bridged one. The status is a word and not a coloured
  badge so the row keeps one accessible name and its state never depends on
  colour alone (NFR-005); the dense list row carries a single text label.
- **FR-006** A details pane shows the highlighted row's definition: the
  transport, the endpoint (the command and its arguments for stdio, the URL for
  HTTP/SSE), the file that declares it, the owner when it is bridged, the
  advertised tool names, and - for a server with `needs auth` - which `env` or
  `header` names it declares, never their values.
- **FR-007** The rows are the same merged set `/mcp` prints
  (`mcp_bridge::merged_mcp_servers`), so the dialog and the command cannot
  disagree about which servers exist or what state they are in.

### Installed tab - management

- **FR-008** `Space` (and the Enable/Disable button) toggles the highlighted
  server's enabled state and applies it live, through the same path as
  `/mcp connect` / `/mcp disconnect`.
- **FR-009** `r` (and the Remove button) removes the highlighted configured
  server through the same path as `/mcp remove`, in **two steps**: the first
  press arms the removal and says what it will delete, the second performs it,
  and Escape cancels the armed removal without closing the dialog. A removal
  deletes the entry's `env` and `headers` values and there is no undo, so one
  stray press must not do it. Moving the highlight or switching tab drops the
  armed removal, because it names the row it was raised on.
- **FR-010** Remove is refused for a bridged server, with the owner's own
  removal command named in the row's feedback, exactly as `/mcp remove` refuses
  it. The refusal is not a silent no-op.
- **FR-011** After a toggle or a removal the dialog rebuilds its rows from the
  live state, so the status word and tool count are never stale.
- **FR-012** Feedback for the last action is shown in the dialog: the message
  the slash command would have printed, or a one-line failure.

### Discover tab - installation from the machine

- **FR-013** The tab lists every server the discovery scan proposes, plus every
  bridged server (`mcp_bridge::bridged_discover_rows`), with its source and
  whether it is currently enabled.
- **FR-014** `Space` enables or disables the highlighted discovered server
  through the same path as the `/mcp discover` dialog
  (`toggle_discovered_mcp_server`), including writing the `codemason.json` entry
  for a server that has none and skipping that write for a bridged row.
- **FR-015** The tab states in one line what discovery searched, so an empty
  list reads as "nothing installed on this machine" rather than as a failure.

### Add tab - installation from a definition

- **FR-016** The tab is a form: an id, a transport (`stdio`, `http`, `sse`), and
  the fields the transport needs - command plus arguments for stdio, URL for
  HTTP/SSE - plus environment variables and headers. Arguments are split on
  whitespace with `"..."` and `'...'` grouping and the quotes are not part of the
  argument, so a path containing a space is one argument.
- **FR-017** Environment variables are entered one `NAME=value` per line and
  headers one `Name: value` per line; a malformed line is reported against the
  field, not silently dropped. `Alt+Enter` starts a line, so the per-line form is
  reachable from the keyboard, and a newline is the only separator so a comma is
  ordinary content.
- **FR-018** Submitting the form validates the definition with
  `codemason_agent::mcp::validate_mcp_config` before anything is written. A
  definition that fails validation is refused with the error shown and nothing
  written.
- **FR-019** A valid definition is written as an `mcp.<id>` entry in the
  user-global `codemason.json`, and only the entry it names is touched: every
  other key in that file is preserved. An id that already exists is refused
  rather than overwritten.
- **FR-020** After a successful write the server is connected live and enabled,
  the dialog switches to `Installed` with the new row highlighted, and the write
  path is named in the feedback.

### Cross-cutting

- **FR-021** Every mutation the dialog performs is one of the paths a slash
  command performs, so there is no second implementation of enable, disable,
  remove or config-write.
- **FR-022** The dialog reports what it changed in the session status line, so
  the status bar and the transcript agree with it.
- **FR-023** An MCP value is never printed unredacted: `env` and `headers` are
  named in the details pane, never shown, and the endpoint is redacted too, so a
  credential passed as a command argument or carried in the URL (user info or a
  `?token=` query) is not readable there.

## Non-Functional Requirements

- **NFR-001** Material first: buttons, chips, badges, text fields, tabs, cards,
  lists and dialogs come from `codemason_gui::material`; no plain widget is used
  where the module has an equivalent.
- **NFR-002** The row list virtualises: only rows intersecting the viewport are
  laid out, so a machine with a hundred discovered servers does not lay out a
  hundred rows per frame.
- **NFR-003** No new dependency.
- **NFR-004** No `unsafe`, no production `unwrap`/`expect`, no silent error.
- **NFR-005** Every surface is reachable by keyboard alone and reports its
  accessible name, role and state (`Role::Dialog`, `Role::ListBoxOption`,
  `Role::Tab`).
- **NFR-006** A test proves each requirement, and each new test is shown to fail
  without its change.
- **NFR-007** No test writes into the repository: scratch state goes under
  `target/temp/`.

## Out of Scope

- A remote catalogue of MCP servers. Discovery stays local to the machine; a
  fetched index is a separate spec.
- Editing an existing server's definition in the dialog. Add refuses a duplicate
  id; changing one is still a `codemason.json` edit.
- Per-server credential collection. Connectors own that flow; MCP servers
  declare `env` and `headers` and the dialog names them.
- The `/mcp discover` dialog and the `/mcp` table. Both keep their behaviour.
