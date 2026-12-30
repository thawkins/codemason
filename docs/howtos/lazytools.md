# How-To: Lazy Tool Loading (`tools.lazy_load`)

codemason can advertise a small, stable tool set at the start of a session and
let the model load the rest on demand (spec `metatoolspec`). This note covers
the `tools.lazy_load` configuration section, the `/tools lazy` command and the
two meta-tools the mode works through.

Lazy mode is **off** by default: a request carries the full filtered registry,
byte-identical to a build without the feature. Nothing changes until you opt in.

## The two meta-tools

- **`tool_search`** - search the deferred catalogue. Returns candidate tool
  names with their bundle, a one-line summary and whether they are already
  loaded - never a parameter schema - and changes nothing about the advertised
  set. It is part of the base set, so it is always advertised while lazy mode is
  active.
- **`load_tools`** - append tools or whole bundles to this session's adopted
  set. `{"bundles": ["git"]}` loads every git tool, `{"tools": ["git_status"]}`
  one tool, and both may be combined. A tool or bundle already advertised is a
  no-op that reports `already loaded` and leaves the array byte-identical. A
  tool the session cannot call - an unknown name, another forge's family, a
  tool a filter withholds (an agent allowlist, a restricted loop, a sub-agent's
  interactive tools) - is refused with an error naming the entry and the reason,
  and the adopted set is unchanged.

Calling a deferred tool that has not been loaded is refused: the error names the
tool's bundle and the `load_tools` call that would make it callable, and the
tool does not run.

## Configuration

```json
{
  "tools": {
    "lazy_load": {
      "mode": "auto",
      "auto_threshold_percent": 10,
      "always_load": ["git"]
    }
  }
}
```

| Key | Values | Default | Meaning |
| --- | --- | --- | --- |
| `mode` | `"off"`, `"on"`, `"auto"` | `"off"` | Whether a session defers its tool definitions, and how the choice is made. The process-wide runtime mode starts from this value and `/tools lazy` updates both. |
| `auto_threshold_percent` | `0`-`100` | `10` | In `auto` mode, defer when the deferred definitions' estimated size (bytes / 4 tokens, the Context panel convention) exceeds this share of the model's context window. |
| `always_load` | array of bundle names | `[]` | Bundles pinned into the base set from a session's first request, advertised as `pinned` in `/tools list`. A bundle name the catalogue does not have is ignored with one warning at epoch reset. |

A bundle is a coarse group derived from the registry: the permission family of
the tools (the leading segment of `permission_category()`, e.g. `git`, `file`,
`team`, `none`), `mcp:<server-id>` for a bridged MCP server, `plugin:<id>` for a
plugin, and `core` for the always-sent tools (the everyday file, shell and search
tools, `AskUserQuestion`, `Skill`, `agent_complete`, `list_agents` and
`wait_agents`).

## Modes

- **`off`** - the full filtered registry is advertised on every request, with
  no meta-tools, no manifest and no adopted-set machinery: the pre-lazy
  behaviour, unchanged.
- **`on`** - the request advertises the base set only: the core tools, the two
  meta-tools, the code-index tools while `code_index.enabled` is true (default)
  and the pinned bundles, in registry-name order. Every loaded bundle is
  appended as one contiguous, name-sorted block in load order. The array is
  append-only within a session epoch, so the prompt-cache prefix stays valid.
- **`auto`** - decides once per session, at its first request: defer when the
  deferred definitions' estimated size exceeds `auto_threshold_percent` of the
  model's context window, otherwise keep the eager array. The decision does not
  flip on later turns of the same session.

## The adopted set, epochs and the frozen prompt

Each session holds one ordered *adopted set*: the base set, then one block per
load. The wire array is exactly that order, filtered by the agent allowlist, the
active loop's tool set, the sub-agent interactive-tool filter and the forge
filter. Nothing already sent in an epoch is removed, reordered or re-encoded by
a load; a guard refuses any change that would, keeping the previous array.

The deferred-bundle manifest in the system prompt and the prompt's tool
reference are computed once per epoch and never change when a tool or bundle is
loaded - a load changes the tool array only.

An epoch is reset - rebuilding the base set, the manifest and the adopted set
from scratch and clearing every loaded tool - when a session starts, when
`/tools lazy` changes the mode, on `/tools lazy refresh`, and when the
conversation is compacted (`/compact`).

A tool that leaves the registry mid-epoch (an MCP server disconnecting) keeps
its position in the adopted set but is dropped from the next request with one
warning; if it reconnects within the same epoch it returns to the same slot.

## `/tools lazy`

```
/tools lazy on|off|auto[:N]|show|refresh|help
```

- `on`, `off`, `auto` and `auto:N` persist the mode (and the `auto` threshold
  for `auto:N`) to the config source the process loaded, set the process-wide
  mode, start a new epoch and set the status to `tools lazy`.
- `show` reports the mode, the `auto` threshold, the pinned bundles and the
  session epoch's counts (`advertised`, `sent`, `pinned`, `loaded`, `deferred`),
  and changes nothing.
- `refresh` starts a new epoch and changes nothing else.
- No argument or `help` prints the usage table; anything else prints the usage
  line naming the accepted forms and changes nothing.

The same counts are reported by the Context panel (whose tool partition and
token estimate count the advertised definitions only, with the deferred count
and their estimated tokens beside it) and by `tool_info` (`advertised`,
`deferred` and `loaded` beside the whole-registry `total`). Those surfaces and
`/tools list` report the base set as `sent`/`pinned` and the rest as `deferred`
even before the session's first request, when no epoch is stored yet
(`metatoolspec` FR-016): they read the set lazy mode would install, without
installing it, so the first turn's epoch is still built from the array that
turn's filters allow. The GUI status bar's
**Details** popup also carries a **LAZY** chip: click it to turn lazy loading on
or off, which persists `tools.lazy_load.mode` (`on`/`off`) exactly like `/tools
lazy on|off`, and the startup config sync restores that value on the next run
(`auto` counts as on; clicking it turns it off). The Context panel's
Built-in and MCP tool rows list every tool the session can advertise - the sent,
pinned and loaded ones marked `sent`, the deferred ones behind `load_tools`
marked `deferred` - and their labels count the sent tools against the listed
total, e.g. `Built-in tools (12 sent of 140)`. Those lists are grouped by the
tool's bundle (its permission family, `core`, `mcp:<server>` or `plugin:<id>`)
under a `<group> - <n> tools` heading, sorted by tool name inside each group
rather than by descending token size, and their groups follow `/tools list`'s
section order. Toggling the code index (`/codeindex on`/`off`) starts a new epoch
so the code-index bundle joins or leaves the base set. `code_index.enabled` is a
project-wide setting, so that reset clears the whole adopted-set store and
rebuilds each session's base set from the new value; it runs only when the
toggle actually persisted, so a toggle that failed to save leaves the epoch
alone and the announced state and the base set cannot disagree.

## Failure behaviour

If the lazy machinery cannot resolve a session's advertised set, the request
still goes out with the full filtered registry (the `off` behaviour) and the
session gets exactly one warning line naming the failure and the fallback; the
turn is never aborted. The notice is deduplicated per session per epoch.
