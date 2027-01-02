# /mcp
> MCP servers: /mcp [status] | /mcp config | /mcp discover | /mcp connect <id> | /mcp disconnect <id> | /mcp remove <id> | /mcp manage | /mcp add | /mcp help

## Overview

`/mcp` reports the state of Model Context Protocol servers, launches discovery,
and switches servers on or off. The bare form (the `status` token lands in the
same arm) prints a server table from the current config and runtime state;
`/mcp config` reports *where* codemason looks for MCP server definitions and what
it finds at each place; `/mcp discover` scans for available servers and opens an
interactive selection dialog; `/mcp connect <id>` and `/mcp disconnect <id>`
enable or disable a named server live; `/mcp remove <id>` deletes a configured
server's definition; and `/mcp manage` opens one dialog that inspects, enables,
disables, removes and adds servers, with `/mcp add` opening the same dialog on
its add form.

Whether a server is actually started is durable, user-owned state - it is not
just a side effect of being listed in `codemason.json`. The choice is persisted in
a **global ledger** (`<global state dir>/mcp_state.json`) so a server disabled
once stays disabled in every project, and so a plugin-contributed server (which
has no entry in `codemason.json` at all) can still be turned off. A server id
**absent** from the ledger is enabled, so a newly added server - written into
`codemason.json` or bridged from a plugin's `mcpServers` section - starts enabled
with no extra step. A `mcp.<id>.disabled: true` entry in `codemason.json` always
disables the server, whatever the ledger says.

The real subcommands are `config`, `discover`, `connect <id>`, `disconnect <id>`,
`remove <id>`, `manage`, `add` and `help`. There is no `/mcp call` subcommand -
tool calls to MCP servers go
through the `mcp_tool` tool in chat. The individual tool names are the
model-facing surface and are not enumerated by `/mcp`; the full per-server
inventory with the registry name each tool is callable under
(`<tool> -> mcp_<server>_<tool>`) is available via `/plugins list --mcp`.

## Syntax

```
/mcp                      # server status table (status token behaves the same)
/mcp status               # same table
/mcp config               # show where MCP definitions are looked for
/mcp discover             # scan for MCP servers, open selection dialog
/mcp connect <id>         # enable and connect a server now, persisting the choice
/mcp disconnect <id>      # disable and disconnect a server now, persisting the choice
/mcp remove <id>          # disconnect a configured server and delete its entry
/mcp manage               # open the management dialog (inspect, manage, add)
/mcp add                  # open the same dialog on its add form
/mcp help                 # usage help
```

## Options / Subcommands

| Form | Description |
| --- | --- |
| `/mcp` | Print the MCP server table |
| `/mcp status` | Same as the bare form |
| `/mcp config` | Report every location codemason scans for MCP definitions, the count found at each, and the servers discovered |
| `/mcp discover` | Run `McpClient::discover()` and open the interactive dialog |
| `/mcp connect <id>` | Enable `<id>`, connect it live, and register its tools now |
| `/mcp disconnect <id>` | Disable `<id>`, disconnect it live; the choice persists globally |
| `/mcp remove <id>` | Disconnect a configured server and delete its `codemason.json` entry; a bridged server is refused and its owner's command named instead |
| `/mcp manage` | Open the MCP management dialog on its Installed tab |
| `/mcp add` | Open the MCP management dialog on its add form |
| `/mcp help` | Print usage help |

## The management dialog

`/mcp manage` opens one Material dialog with three tabs.

| Tab | What it does |
| --- | --- |
| `Installed` | Every server the session has - configured and bridged - with its status word, transport, tool count and source. `Up`/`Down` select, `Space` enables or disables, `r` removes a configured server (twice: the first press asks, because the entry's credentials go with it), `Esc` answers the prompt or closes the dialog. A details pane shows the highlighted server's endpoint, the file that declares it, its owner, its tool names, and the **names** of the credentials its definition declares. A credential inside the command or the URL is redacted there too. |
| `Discover` | What the scan proposed, with whether each row is on. `Space` - or the **Enable / disable** button - adopts or switches off the highlighted row, writing a `codemason.json` entry only for a server that has none. |
| `Add` | A form: id, transport (`stdio`, `http`, `sse`), the command and arguments a stdio definition needs or the URL an HTTP/SSE one needs, plus environment variables and headers. `Tab`/`Up`/`Down` move between the fields the transport shows, `Space` cycles the transport, `Alt+Enter` starts a new line, `Enter` adds. |

Environment variables are entered one `NAME=value` per line and headers one
`Name: value` per line. `Alt+Enter` starts a new line, and a pasted block keeps
its own. A line is the only separator, so a comma is ordinary content: a header
such as `Accept: text/html,application/xml` survives intact. Arguments are split
on spaces, and a quoted run is one argument, so
`-p "/home/me/My Docs"` passes that path as a single argument.
The definition is validated before anything is written, and it is written as an
`mcp.<id>` entry in the user-global `codemason.json` with every other key left
alone. An id that already exists - configured or bridged - is refused rather than
overwritten.

`Ctrl+Tab` and `Ctrl+BackTab` change tab on every tab. `Tab` moves between fields
on `Add`, where `[`, `]` and `,` type normally so an IPv6 URL such as
`http://[::1]:8080/mcp` can be entered. `Esc` closes the dialog.

## Examples

Show the server table:

```
/mcp
```

Scan for servers and pick one interactively:

```
/mcp discover
```

Enable and connect a server without restarting:

```
/mcp connect filesystem
```

Disable and disconnect a server (the choice survives a restart and applies to
every project):

```
/mcp disconnect filesystem
```

Open the management dialog and inspect a server:

```
/mcp manage
```

Add a stdio server without editing `codemason.json` by hand:

```
/mcp add
```

Print the usage help:

```
/mcp help
```

Call an MCP tool from chat (the supported path):

```
mcp_tool(server: "filesystem", tool: "read_file", arguments: {"path": "README.md"})
```

## Output

Bare form (`From: /mcp`, `MCP Servers:`):

- With no servers configured, an advisory line suggests running
  `/mcp discover` to scan for available servers and then adding them to the
  `mcp` section of `codemason.json` to activate them; enabled plugins that declare
  an `mcpServers` section are bridged automatically.
- Otherwise a Markdown table with one row per server and the columns
  `Server`, `Enabled`, `Status`, `Transport`, `Tools` and `Endpoint`: the
  `Enabled` column is `yes`/`no` from the persisted enable ledger, `Status` is
  one of connected, disabled, needs auth, or failed with the error text,
  `Transport` is the declared wire protocol, `Tools` is the number the server
  advertises (printed even when it is zero, and kept ahead of the endpoint so a
  long stdio command line does not push it out of a narrow transcript), and
  `Endpoint` is the full launch invocation for a stdio server or its URL for
  `sse`/`http`. Every cell is escaped, so an endpoint carrying a pipe stays in
  its own cell.
- A summary line: `<connected>/<total> server(s) connected`.
- A `Defined in:` block naming the file each server is declared in (keyed by id
  rather than added as a seventh column, which would overflow the table).
- A `Managed by:` block for bridged servers, naming the plugin or connector that
  owns the definition.
- A footer listing the subcommands:
  `/mcp config`, `/mcp discover`, `/mcp connect <id>`, `/mcp disconnect <id>`.

`/mcp config` produces a discovery-location report: a table of every place codemason
looks for MCP server definitions - the codemason-native
`~/.config/codemason/servers/` directory first (so its definitions win
de-duplication), then npm global `node_modules`, `PATH`, and the
Claude/Cline/legacy/XDG registry directories - showing the path (an absent
directory is marked `(missing)`) and the number of definitions found at each,
followed by a table of the individual servers discovered (id, origin location,
and launch command). The scan is the same one `/mcp discover` uses; it is merely
reported per location. Backed by `McpClient::discover_locations`, which returns
the per-location results before the flat list `/mcp discover` de-duplicates.

The display list is built from the same merged server set the connect path uses
(`codemason_agent::plugin::plugin_mcp_servers`), so plugin-contributed servers
appear here alongside the ones in `codemason.json`, and the live status is read
from the session's MCP client.

`/mcp discover` produces no transcript output; it opens an interactive
dialog fed by `McpClient::discover()`. The dialog lists every discovered server
under a block cursor: `Up`/`Down` (or `k`/`j`, `Home`/`End`) move the cursor and
the list scrolls (with a scrollbar) to keep it visible, `Space` toggles the
highlighted server's enabled state, and `Esc` closes the dialog. Each row carries
an `[x]`/`[ ]` enabled marker. Toggling a server on adds a `mcp.<id>` entry to
the project `.codemason/codemason.json` when one is missing (or lifts a
`disabled: true` override), applies the choice to the global ledger, and connects
it live when the MCP client is running; toggling it off disables it in the ledger
and disconnects it. A feedback line reports each toggle.

`/mcp connect <id>`:

- Missing id: `Usage: /mcp connect <id>`
- Id found: enables the server in the global ledger, connects it, registers its
  tools into the session registry, and reports the outcome.

`/mcp disconnect <id>`:

- Missing id: `Usage: /mcp disconnect <id>`
- Id found: disables the server in the global ledger, disconnects it, and
  reports the outcome. `McpToolWrapper::execute` then refuses to call that
  server's tools - even one still registered from an earlier connection - naming
  the command that re-enables it.

## Related

- `mcp_tool` - the chat tool for calling MCP server tools
- `/reload mcp` - rescan MCP configuration after editing `codemason.json`
- `mcp` section in `codemason.json` - server definitions; `mcp.<id>.disabled` is the
  hard override that always wins over the ledger
- `/plugins list --mcp` - the live per-server tool inventory and registry names
- `/doctor` - includes MCP connectivity in its diagnostics
