# /tools
> List every registered tool or control lazy loading: /tools (help) | /tools list [<filter>]|show [<filter>] | /tools lazy on|off|auto[:N]|show|refresh|help | /tools help

## Overview

`/tools` reports the live tool registry and controls meta-tool lazy loading
(spec `metatoolspec`). The bare form prints the help page; `/tools list` (alias
`/tools show`) prints the registry as a grouped, four-column table - **Tool**,
**Status**, **Source** and **Summary** - with one row per registered tool;
`/tools list <filter>` narrows it to the matching rows; `/tools lazy ...` sets,
reports or resets the lazy-load mode.

`/tools list` lists every registered tool, including the ones the next request
does not carry: a session is offered only the forge family of its checkout's
hosting system, so a GitHub checkout is not sent the `gitlab_*` tools, a GitLab
checkout is not sent the `github_*` tools, and a directory with neither remote
is sent neither family (except the repository-independent review-thread tools).
A tool absent from the list means the subsystem that registers it is not active -
for example the ten codeindex tools register only while the code index is on.

### The table

The report opens with one summary line naming the total number of registered
tools and how many carry each status present (`159 tools - 10 sent, 149
deferred`), omitting any status whose count is zero. With a filter the line
states the match count instead: `Showing 19 of 159 tools - 19 deferred`.

Rows are grouped into sections named for the bundle that owns each tool: `core`
first, then the permission families in alphabetical order, then `mcp:*`, then
`plugin:*`. Each section opens with its bundle name and row count
(`git - 19 tools`), and the rows inside a section are ordered by tool name. The
grouping is stable across runs and across a reload of the same registry.

The four columns are Tool (the registered name), Status (the status word below),
Source (`internal`, `mcp:<id>` or `plugin:<id>`) and Summary. The Summary cell
is the description's first sentence on one line, with newlines, tabs and `|`
collapsed to a space, cut at 80 characters with a trailing `…`, and
`(no description)` when there is nothing to show - so no row grows taller than
its one line.

The desktop GUI draws the report as a Material table: the section headings above
one-line rows, the Status cell as a chip carrying the status word as well as its
colour, the tool's full description reachable without leaving the transcript (on
hover, or by clicking the row to open it in place), and only the rows in view
laid out each frame. The headless CLI, the terminal `messages_to_lines` path and
the copy-out text print the same rows as fixed-width columns, one line per row.

The message text itself stays the flat Markdown record - `From: /tools`, the
`Tools (N total):` header, the summary line, then one `| Tool | Model | Source |
Description |` table with no section rows - so copying the reply and the FR-030
guard keep reading the rows they read today. Its `Model` column carries the
same status word as the table's Status column.

### The Status column

With lazy mode `off` every row reads `sent` or `not sent`. With lazy mode `on`,
or `auto` once the session decided to defer, the column is the tool's status in
the session's adopted set:

| Status | Meaning |
| --- | --- |
| `sent` | In the base set (a core tool, a meta-tool, or a code-index tool while the code index is enabled) |
| `pinned` | Advertised from the first request by `tools.lazy_load.always_load` |
| `loaded` | Appended to the adopted set this epoch by `load_tools` |
| `deferred` | Reachable through `tool_search` and `load_tools`, not advertised |
| `not sent` | Withheld by a filter (the other forge's tools, an allowlist, ...) |

In every mode the table keeps one row per registered tool. The GUI draws the
Status chip for `not sent` in the error colour (red), `deferred` in a distinct,
non-error colour (the warning colour, yellow), `pinned` and `loaded` muted and
`sent` in the default text colour; the colour is never the only signal, because
the chip always carries the status word.

### Filters

`/tools list <filter>` (or `/tools show <filter>`) takes one filter, matched in
this order:

| Filter | Matches | Example |
| --- | --- | --- |
| Bundle name | That bundle's whole section, case-insensitively | `git`, `mcp:files` |
| Status word | The rows carrying that status, the exact phrase | `sent`, `pinned`, `loaded`, `deferred`, `not sent` |
| Tool-name substring | Any tool whose name contains it, case-insensitively | `log` (matches `git_log`) |

A filter keeps the sections of the full report for what matched (empty sections
dropped), and the summary line states the match count (`Showing 19 of 159 tools -
19 deferred`). A filter that matches no tool, bundle or status word - for example
`/tools list extra` - prints the usage line naming the accepted forms and sets
`app.status` to `tools error`, changing nothing.

## One table, four readers (FR-033)

`command_catalog::TOOLS_SUBS` is the single source of the forms `/tools`
accepts. Everything that offers one reads it:

- the autocomplete menu (`get_command_suggestions`) - so the menu offers exactly
  these words;
- the parameter hint (`get_parameter_hint`), rendered as `[<word>|<word>|...]`;
- this command's handler, which derives both its accepted set and the forms its
  help page and every usage warning print;
- `commands_info`, whose `tools` entry publishes the same `subcommands` array.

If you add a `/tools` form, add it to `TOOLS_SUBS` and nowhere else.

## Syntax

```
/tools                        # help
/tools list                   # list every registered tool
/tools list git               # only the git bundle's rows
/tools list deferred          # only the rows carrying that status
/tools list not sent          # the two-word status phrase is one filter
/tools list log               # tool names containing `log`
/tools show                   # same as list
/tools show git               # same as list <filter>
/tools lazy                   # /tools lazy help
/tools lazy on                # advertise the core base set; persist mode = "on"
/tools lazy off               # advertise the full registry (the default)
/tools lazy auto              # defer only when the deferred definitions exceed the threshold
/tools lazy auto:25           # auto with a 25% of the model's context-window threshold
/tools lazy show              # mode, threshold, pinned bundles and the epoch's counts
/tools lazy refresh           # start a new epoch: rebuild the base set, clear loaded tools
/tools lazy help              # usage help for /tools lazy
/tools help                   # usage help (aliases: --help, -h, usage)
```

## Options / Subcommands

| Form | Description |
| --- | --- |
| `/tools` | Show the help page |
| `/tools list [<filter>]` | List every registered tool in its bundle section with its status, source and one-line summary; `<filter>` is a bundle name (`git`, `mcp:files`), a status word (`sent`, `pinned`, `loaded`, `deferred`, `not sent`) or a tool-name substring (`log`) |
| `/tools show [<filter>]` | Same as `/tools list` |
| `/tools lazy on` | Advertise the core base set (core tools, `tool_search`, `load_tools`, pinned bundles) and load the rest on demand; persist `tools.lazy_load.mode = "on"` and start a new epoch |
| `/tools lazy off` | Advertise the full registry (the default); persist `mode = "off"` |
| `/tools lazy auto[:N]` | Defer only when the deferred definitions exceed `N`% of the model's context window (default `auto_threshold_percent`, 10), decided once per session; persist `mode = "auto"` and, with `:N`, `auto_threshold_percent` |
| `/tools lazy show` | Report the mode, the `auto` threshold, the pinned bundles and the session epoch's counts (`advertised`, `sent`, `pinned`, `loaded`, `deferred`); changes nothing |
| `/tools lazy refresh` | Start a new lazy-load cache epoch: rebuild the bundle catalogue and base set, clearing every loaded tool |
| `/tools lazy help` | Print the `/tools lazy` help (also the bare `/tools lazy`) |

An unrecognised argument (including an out-of-range `auto:N`) prints the usage
line naming the accepted forms and changes nothing; `app.status` is
`tools lazy error`.

## Examples

Show the help page:

```
/tools
```

List the registered tools:

```
/tools list
```

The reply is the Markdown record (numbers illustrative):

```markdown
From: /tools

Tools (159 total):

159 tools - 10 sent, 149 deferred

| Tool | Model | Source | Description |
| --- | --- | --- | --- |
| AskUserQuestion | sent | internal | Ask the user a question and wait for their typed response. ... |
| Bash | sent | internal | Execute a shell command and return its stdout and stderr. ... |
| Edit | deferred | internal | Edit a file by replacing exactly one occurrence ... |
```

The GUI and the plain-text frontends render those same rows as the grouped
four-column table, the summary line above the sections:

```
159 tools - 10 sent, 149 deferred

core - 10 tools
AskUserQuestion  sent      internal  Ask the user a question and wait for their typed response.
Bash             sent      internal  Execute a shell command and return its stdout and stderr.
...

git - 19 tools
git_status       deferred  internal  Show the working tree status.
...
```

Narrow the list to the git bundle:

```
/tools list git
```

Its summary line states the match count, and only the git section is kept:

```
Showing 19 of 159 tools - 19 deferred

git - 19 tools
git_status       deferred  internal  Show the working tree status.
...
```

Other filters: `/tools list deferred`, `/tools list not sent`, `/tools list log`.
A filter that matches nothing is a usage error:

```
/tools list extra
```

```
From: /tools
[warn] Usage: `/tools list`, `/tools show`, `/tools lazy`, `/tools help`. No tool, bundle or status matches `extra`.
```

with `app.status` = `tools error`.

Turn lazy loading on and inspect the session's epoch:

```
/tools lazy on
/tools lazy show
```

```markdown
| Setting | Value |
|---|---|
| Mode | `on` |
| Auto threshold | 10% of the model's context window |
| Pinned bundles | `(none)` |
| Epoch | 1 (mode changed) |
| Counts | 10 advertised (8 sent, 0 pinned, 0 loaded), 149 deferred |
```

## Output

Help page:

```
/tools

## /tools - Tool list

| Subcommand | Description |
|---|---|
| `/tools` | Show this help |
| `/tools list` | List every registered tool with its source and description |
| `/tools list <filter>` | Narrow the list to a bundle name (`git`, `mcp:stub`), a status word (`sent`, `pinned`, `loaded`, `deferred`, `not sent`) or a tool-name substring (`log`) |
| `/tools show` | Same as `/tools list` |
| `/tools lazy` | Control meta-tool lazy loading: `/tools lazy on|off|auto[:N]|show|refresh|help` |
| `/tools help` | Show this help |

Accepted forms: `/tools list`, `/tools show`, `/tools lazy`, `/tools help`.
```

Usage warning for an unrecognised form:

```
From: /tools
[warn] Usage: `/tools list`, `/tools show`, `/tools lazy`, `/tools help`.
```

Usage warning for a filter that matches nothing:

```
From: /tools
[warn] Usage: `/tools list`, `/tools show`, `/tools lazy`, `/tools help`. No tool, bundle or status matches `extra`.
```

## Related

- `/config show` - inspect the resolved configuration
- `/reload config` - re-read `codemason.json` after manual edits
- [`docs/howtos/lazytools.md`](../lazytools.md) - lazy tool loading configuration
  (`tools.lazy_load`) and the two meta-tools
- [`docs/howtos/tools/INDEX.md`](../tools/INDEX.md) - the tool catalogue by
  category
