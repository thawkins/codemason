---
status: draft
audit:
  - { time: 1797665497, from: "none", to: "draft", actor: "system" }
---
# Specification: Meta-Tools and Lazy Tool Loading

## Overview

A codemason session advertises its whole tool registry on every request. The
registry holds 157 built-in tools (`specs/uniformtools/T-041-BASELINE.md`,
`FR-030` pins the count), each with a description and a JSON Schema, plus every
tool of every connected MCP server and every enabled plugin. That is tens of
thousands of characters of standing payload before the user has typed
anything, and the cost is paid on every request: the definitions are the head
of the prompt, so they crowd the context window, invite wrong tool choices
between similarly named tools, and dominate Time-To-First-Token (TTFT).

The obvious fix - decide "which tools does this turn need" from the user's
message and send only those - is worse than the problem for a cached prompt.
Inference providers, and local engines such as `llama.cpp`, cache the KV state
of the prompt *prefix*, and the tool array sits in that prefix. Recomputing the
array every turn changes the prefix bytes and invalidates the cache, so the
next request re-reads the whole system prompt; the token saving is real but the
latency cost usually is not worth it. The comparison that drives this spec:

| Strategy | Token & accuracy gain | Latency / cache impact |
|---|---|---|
| Semantic retrieval (pick tools per turn) | High (keeps context small) | Breaks prompt caching if the tool array changes every turn |
| **Meta-tools / lazy load (this spec)** | **High (loads only what is used)** | **Cache-friendly (append-only); adds one extra round-trip** |
| State-machine gating | Medium-High (prevents invalid calls) | Moderate cache invalidation on state transitions only |
| Sub-agent delegation | Highest (isolates noisy schemas) | Higher orchestration overhead; preserves main-thread cache |

This spec defines the **meta-tools / lazy load** mechanism for codemason: a
session starts with a small, stable advertised tool set (a core of everyday
tools plus two meta-tools, `tool_search` and `load_tools`), and every other tool
is reachable on demand. The defining property is not the search - it is the
**ordering rule**: a tool, once advertised, keeps its position for the life of
the session's cache epoch, and a newly loaded tool is *appended to the end* of
the tool array. The prefix stays byte-identical, so the KV cache survives the
load; only the appended suffix is recomputed.

The mechanism is a config-gated mode (`off` by default, so nothing changes for
an existing configuration) with a slash-command surface (`/tools lazy ...`),
built the way the GCF toggle (`specs/gcf/SPEC.md`) and MCP tool search
(`specs/MCPtoolsearch/SPEC.md`) are built.

## Research: prompt caching and the precedents that constrain the design

1. **The tool array is prefix, not payload.** OpenAI Chat Completions,
   Anthropic Messages, Gemini and `llama.cpp`'s server all place the tool
   definitions ahead of the conversation (or serialise them into the same
   leading block). Two requests that share the leading tool entries share the
   KV state for those entries; a request whose tool array is a strict extension
   of the previous one reuses the whole old prefix and computes only the
   appended definitions plus the message block. A request that reorders,
   removes or replaces an entry invalidates everything after the first byte
   that differs.
2. **Therefore the invariant is "append-only within an epoch".** Removing an
   unused tool, re-sorting by usage, or dropping a tool to save tokens on turn
   N all cost more than they save: they invalidate the cache for turn N+1. Only
   a deliberate *cache epoch* reset (a new session, an explicit mode toggle, an
   explicit refresh, a compaction boundary) may rebuild the array.
3. **Group into coarse, stable bundles.** Loading one tool at a time means one
   round trip and one append per tool. Bundles (a permission family, an MCP
   server, a plugin) are loaded in one call and appended as one contiguous
   block, so "load the git tools" is one round trip and one cache mutation.
4. **Keep the manifest stable, too.** Anything that lists deferred tools and
   lives *before* the tool array (a system-prompt section) must not churn when
   a tool is loaded: changing the system prompt is a prefix change, which
   invalidates the cache more completely than appending to the tool array does.
   The manifest is therefore computed once per epoch and names bundles, not
   tools.
5. **Precedent inside codemason.** `specs/MCPtoolsearch/SPEC.md` already defines
   `tool_search` for MCP servers, with a deferred manifest in the system prompt
   and a per-server `always_load` exemption. This spec is the generalisation:
   the same meta-tools cover the whole registry (built-in, MCP, plugin), and the
   deferral decision is the session's, not one family's. Where both specs touch
   `tool_search`, this spec wins on ordering, epoch and accounting rules; the
   MCP spec's per-server exemption becomes a pinned bundle ([FR-011](#fr-011--always_load-pins-a-bundle-up-front-optional)).
6. **What the mode costs.** Every deferred tool needs one round trip before it
   can be called; a model that does not know a tool exists will not search for
   it, so the manifest and the two meta-tool descriptions carry the discovery
   path; and a provider that places tools after the messages gains nothing from
   the ordering rule (the spec still holds, it just does not help there).
7. **Fail open.** A lazy-load failure must never make a session unusable: the
   previous behaviour (advertise everything) is always available and is the
   documented fallback.

## Background: what codemason already has

These are the seams this feature is built on; no new architecture is invented.

- **One choke point for the outbound surface.**
  `SessionProcessor::turn_tool_definitions`
  (`crates/codemason-agent/src/session/processor.rs`) builds the
  `Arc<Vec<ToolDefinition>>` a turn sends: it applies the agent allowlist, the
  active loop's tool set, the sub-agent interactive-tool filter, and
  `codemason_agent::tool::filter_forge_tools` (the checkout's forge family
  only). Lazy loading is one more stage in this pipeline and reuses the same
  filters for validation ([FR-010](#fr-010--load_tools-refuses-anything-the-session-cannot-call-unwanted)).
- **A stable, sorted registry.** `ToolRegistry::definitions()` returns the
  registry's definitions sorted by name, cached behind an `Arc` and keyed by a
  registry version (`PERF-012`). The base order of the advertised array comes
  from it, so it is deterministic across runs.
- **A serialised-shape byte cache.** `codemason_llm::provider::tool_cache`
  caches the encoded tool JSON keyed by the format and a content fingerprint,
  so an appended array simply misses the old fingerprint and builds a new one;
  nothing there needs to change.
- **A per-request definitions cache keyed by the turn.** `get_cached_tool_definitions`
  is keyed by `(registry version, expose_alias_names, alias table)`. The adopted
  set is a fourth input and must enter that key, or a load would be served a
  stale array.
- **The `/tools` command already reports model status.**
  `/tools list` (alias `/tools show`) prints one row per registered tool and,
  since the forge-filter change, a `Model` column reading `sent` or `not sent`
  (the GUI draws `not sent` names in the error colour). `TOOLS_SUBS` in
  `codemason_agent::tool::command_catalog` is the single source of the accepted
  forms (`FR-033`), so a new form is added there and nowhere else.
- **FR-030 pins the `/tools list` row count to the registry.** All 157 tools
  keep a row in every mode; lazy mode changes the *Model* column of a row, never
  the set of rows.
- **Toggle precedent.** `specs/gcf/SPEC.md` and `specs/MCPtoolsearch/SPEC.md`
  define the shape of a runtime toggle: a config section, a process-wide runtime
  value, a slash command that persists to the loaded config source, and a
  `UiCommand`.
- **The context panel** reports what the next request will send, by category,
  including the tool definitions; the deferred/loaded split is accounted there.

## User Stories

### US1 (P1) - Lazy mode shrinks the standing request without making any tool unreachable

As a codemason user with a large tool catalogue (built-in tools plus MCP
servers), I want to turn lazy tool loading on so that a session sends a small
core of tools and a deferred catalogue, and every other tool can still be loaded
on demand, so that the standing request is a fraction of its size and nothing I
could call before has become impossible to call.

**Requirements:** FR-001, FR-002, FR-003, FR-004, FR-012, FR-015

**Independent test:** With lazy mode `off`, record the Context panel's tool
token figure for a session. Run `/tools lazy on`, start a new session, and
re-read the figure: it has fallen by the deferred tools' cost while
`/tools list` still shows a row for every registered tool, now with `deferred`
in the `Model` column. In the same session, prompt "use the git log tool to
show the last five commits"; the transcript shows one `load_tools` call and then
the `git_log` call succeeds.

### US2 (P1) - The model searches, loads and calls a tool in one turn

As an agent whose tool array no longer carries every schema, I want to search
for a tool by what it does and load the bundle or tools I need, so that I can
call a deferred tool in the same turn without the operator's help.

**Requirements:** FR-005, FR-006, FR-007, FR-008, FR-019

**Independent test:** In a lazy-mode session prompt "find what tools can read a
PDF and read `sample.pdf`". The transcript shows a `tool_search` call returning
candidates with names and one-line descriptions and no schemas, a `load_tools`
call naming the PDF bundle or tool, and then a `pdf_read` call that succeeds in
the same turn. A second `load_tools` for the same name reports `already loaded`
and leaves the tool array unchanged.

### US3 (P2) - Loading a tool does not invalidate the prompt cache

As a user paying for Time-To-First-Token as well as tokens, I want a tool load
to append to the tool array rather than rearrange it, and to leave the system
prompt alone, so that the KV cache for the prefix survives and only the appended
suffix is recomputed.

**Requirements:** FR-009, FR-010, FR-016, FR-021, NFR-002

**Independent test:** With `tools.wire_trace` on, compare the request bodies of
two consecutive steps in a lazy-mode session where the second step follows a
`load_tools` call: the second body's `tools` array begins with the first body's
array byte-for-byte, and the `system` field is identical. The appended entries
are the loaded bundle, in registry-name order.

### US4 (P2) - The operator can see and control what is deferred

As a user tuning my configuration, I want `/tools list` to say which tools are
sent, loaded, pinned or deferred, and `/tools lazy show` to report the mode and
the epoch's counts, so that I can tell what a session is carrying without
reading a wire trace.

**Requirements:** FR-013, FR-014, FR-017, FR-018

**Independent test:** In lazy mode, `/tools list` shows `sent` for the core
and meta-tools, `loaded` for a tool loaded this session, `pinned` for a bundle
named in `always_load`, `deferred` for the rest, and `not sent` for a forge
family the checkout is not on (still drawn red in the GUI). `/tools lazy show`
prints the mode and the four counts, and the Context panel's tool partition
reports the advertised and deferred counts separately.

### US5 (P3) - Coarse bundles and pins make the common case one round trip

As a user who uses one family every turn (say, git or an MCP server), I want to
pin that bundle so it is advertised from the first request, and to load a whole
bundle at once, so that I do not pay a search round trip for tools I always use
and never load tools one by one.

**Requirements:** FR-006, FR-011, FR-015

**Independent test:** Add `"always_load": ["git"]` to the `tools.lazy_load`
config block and restart: the git tools are advertised from the first request of
a new session (`pinned` in `/tools list`) and no `load_tools` call is needed to
call `git_status`. Without the pin, one `load_tools` call naming the bundle
`git` appends all git tools in one step.

## Requirements

Requirements use EARS notation. The template in each heading is the dominant
one: **ubiquitous** = always true, **event-driven** = WHEN, **state-driven** =
WHILE, **optional** = WHERE, **unwanted** = IF/THEN.

### FR-001 — `tools.lazy_load` config section, inert at its default (ubiquitous)

The `Config` struct (`crates/codemason-config`) **shall** expose a
`tools.lazy_load` block with:

- `mode`: `"off"` (the default), `"on"` or `"auto"`;
- `always_load`: an array of bundle names to advertise from the first request
  (default: empty), the generalisation of `specs/MCPtoolsearch`'s per-server
  `always_load`;
- `auto_threshold_percent`: the share of the model's context window above which
  `auto` defers (integer 0-100, default `10`, clamped on load);
- `search_results`: the maximum candidates `tool_search` returns (default `8`,
  clamped to 1-20).

The block **shall** be omitted from serialised output while every field holds its
default, **shall** merge last-wins like the rest of the `tools` section, and
**shall** carry no privilege rule of its own (it is a name-and-schedule section,
not a capability grant: the permission layer, the loop restriction and the
7-layer bash validation still apply to every loaded tool).

### FR-002 — The mode is toggled by `/tools lazy` and persisted (event-driven)

When the user runs `/tools lazy on`, `/tools lazy off`, or `/tools lazy auto[:N]`,
the `/tools` command **shall** set the process-wide lazy mode to the requested
value, persist it to the config source the process loaded (as `/gcf` does, via
`Config::set_source_value(&["tools", "lazy_load", "mode"], …)`), append one
status line naming the new mode, and set `app.status` to `"tools lazy"`.

When the user runs `/tools lazy show`, the command **shall** report the mode,
the `auto` threshold, the pinned bundles and the epoch's counts (`sent`,
`pinned`, `deferred`, `loaded`), and change nothing.

`/tools lazy` (no argument) and `/tools lazy help` **shall** print the usage line
and set `app.status` to `"tools lazy help"`. Every accepted form **shall** be
registered in `command_catalog::TOOLS_SUBS` so the autocomplete menu, the help
page and `commands_info` name the same set (`FR-033`).

### FR-003 — The advertised set is the base plus the loaded tools (state-driven)

While the session's lazy mode is `on` (or `auto` and the session chose deferral,
FR-013), the tool definitions the turn sends **shall** be exactly, in this order:

1. the **base set**: the always-sent core tools, the two meta-tools of FR-005 and
   FR-006, the code-index tools while `code_index.enabled` is true, and every tool
   of a pinned bundle (FR-011);
2. then, in load order, every definition the session has loaded, each bundle's
   tools appended contiguously in registry-name order.

No tool outside that set **shall** be advertised, and every registered tool
**shall** remain discoverable through `tool_search` and loadable through
`load_tools`.

### FR-004 — One adopted set is the single source of the order (ubiquitous)

The session **shall** keep one ordered *adopted set* which is the single source
of the outbound order: the base set in registry-name order, then one contiguous
block per load. Re-loading a tool or bundle already in the set
**shall** be a no-op that neither moves, duplicates nor re-encodes an entry.

The adopted set **shall** be resolved by the same pipeline as today's eager
array (agent allowlist, active loop tool set, sub-agent interactive-tool filter,
`filter_forge_tools`), applied to the base set and to each load.

### FR-005 — `tool_search` lists candidates without sending schemas (ubiquitous)

`tool_search` **shall** be registered and advertised whenever lazy mode is
active, and **never** when it is `off`. A call with a free-text `query`
**shall** rank the deferred catalogue over names, bundle names and one-line
descriptions and return at most `search_results` candidates, each with its name,
bundle, one-line description and whether it is already loaded. The result
**shall not** contain a parameter schema, and the call **shall not** change the
advertised set.

### FR-006 — `load_tools` appends a tool or a whole bundle (event-driven)

When the model calls `load_tools` with `tools` (an array of tool names) and/or
`bundles` (an array of bundle names), the system **shall** resolve the entries
against the deferred catalogue, append the definitions not yet adopted to the end
of the adopted set in registry-name order per bundle, and return a result naming
each tool loaded, its bundle, and a count of what was appended.

When an entry names a tool that is already in the adopted set, the call
**shall** report it as `already loaded` and **shall not** change the order
(FR-019).

### FR-007 — A loaded tool is callable in the same turn (event-driven)

When a `load_tools` call returns inside a turn, the next step of that turn
**shall** be able to dispatch a tool it loaded: the dispatch gate
**shall** accept the tool's name as callable, and the step's request
**shall** carry its definition appended after the previous step's array.

### FR-008 — The tool array is prefix-preserving within an epoch (state-driven)

While a session is in one cache epoch, every request **shall** send a tool array
whose leading entries are byte-identical to those of the previous request for the
same session, with new definitions only ever appended after them. No step
**shall** remove, reorder, re-describe or re-encode an entry already in the
array.

### FR-009 — A load never changes the system prompt or the manifest (ubiquitous)

The deferred manifest (the prompt-side section naming what can be loaded) **shall**
be computed once per cache epoch and **shall** name bundles only, never the
deferred tools individually. Loading a tool or bundle **shall not** alter the
system prompt, the manifest, or any other text before the tool array: a load
changes the tool array only.

### FR-010 — `load_tools` refuses anything the session cannot call (unwanted)

If `load_tools` names an unknown tool or bundle, or a tool the session's own
filters withhold (a forge family the checkout is not on, a denied agent-allowlist
entry, an excluded sub-agent interactive tool, a tool outside the active loop's
tool set), or an alias spelling resolving onto such a tool, then the call
**shall** fail with an error result naming the offending entry and the reason,
and the adopted set **shall** be unchanged.

### FR-011 — `always_load` pins a bundle up front (optional)

Where `tools.lazy_load.always_load` names bundles, those bundles' tools
**shall** be part of the base set from the session's first request, advertised
without a `tool_search` or `load_tools` round trip, and reported as `pinned` in
`/tools list`. A pinned bundle **shall** keep the same registry-name order as it
would have on a load.

### FR-012 — Lazy mode `off` is the existing behaviour, unchanged (state-driven)

While the lazy mode is `off` (the default), the system **shall** advertise the
full filtered registry exactly as it does today - no meta-tools, no manifest, no
adopted-set machinery in the array, and the existing order - so that an
upgraded installation with no configuration change sends byte-identical requests.

### FR-013 — `auto` decides once per session from the model's context window (state-driven)

While the lazy mode is `auto`, the system **shall** compute the deferred-mode
saving for the session's model (the base-plus-deferred split) and choose deferral
when the deferred definitions' estimated size exceeds `auto_threshold_percent` of
the model's context window, and the eager array otherwise. The decision
**shall** be taken once per session, at its first request, and the session
**shall** not flip between the two on later turns.

### FR-014 — A resolution failure fails open with one warning (unwanted)

If the lazy machinery cannot resolve a session's advertised set (the config
read fails, the bundle catalogue cannot be built, the adopted set cannot be
rebuilt), then the request **shall** still be sent, with the full filtered
registry (the `off` behaviour), and **shall** emit exactly one warning line on
that session's status naming the failure and that the session fell back to the
eager tool set. The failure **shall not** abort the turn.

### FR-015 — Bundles are coarse, stable and derived from the registry (ubiquitous)

The deferred catalogue **shall** be grouped into bundles derived from the
registry, not hand-maintained:

- one bundle per permission family (the leading segment of
  `Tool::permission_category()`, as the families the README groups tools by:
  `file`, `bash`, `web`, `codeindex`, `git`, `github`, `gitlab`, `team`, `agent`,
  `spec`, `task`, `cron`, `plan`, `memory`, `pdf`, `none`, …);
- one bundle per MCP server (`mcp:<server-id>`), matching the `Source` column
  `/tools list` already prints;
- one bundle per plugin (`plugin:<plugin-id>`);
- a `core` bundle for the always-sent tools, listed in one place.

The bundle membership **shall** be frozen for the session's cache epoch; a
registry change mid-epoch (an MCP server connecting) **shall** add its bundle to
the *deferred* catalogue only (reachable through `tool_search`), never to the
advertised array.

### FR-016 — Only an epoch reset may rebuild the array (event-driven)

When a session's cache epoch is reset - the session is created, `/tools lazy`
changes the mode, the user runs `/tools lazy refresh`, or the session's history
is compacted (`/compact`) - the system **shall** rebuild the base set, the
manifest and the adopted set from scratch, and **shall** log one debug line
naming the epoch reason. Those resets **shall** be the only code paths permitted
to change an entry's position in the array.

### FR-017 — `/tools list` names each tool's model status (event-driven)

When the user runs `/tools list` (alias `/tools show`), each row's `Model`
column **shall** read one of:

- `sent` — in the base set (core, meta-tool, or a code-index tool while the code
  index is enabled);
- `pinned` — advertised from the first request by `always_load`;
- `loaded` — appended to the adopted set this epoch by `load_tools`;
- `deferred` — reachable through `tool_search` and `load_tools`, not advertised;
- `not sent` — withheld by a filter (the forge family of another hosting system,
  or another filter of FR-010), unchanged from today's semantics.

The table **shall** keep one row per registered tool (`FR-030` row count
unchanged); the GUI **shall** keep drawing `not sent` names in the error colour
and **shall** draw `deferred` names in a distinct, non-error colour. With lazy
mode `off`, every row **shall** read `sent` or `not sent` exactly as today.

### FR-018 — Advertised and deferred counts are reported separately (state-driven)

While a session is in lazy mode, `tool_info`, the Context panel's tool
partition, and `/tools lazy show` **shall** report the number of advertised tool
definitions, the number deferred, and the number loaded this session, and the
Context panel's tool token estimate **shall** count only the advertised
definitions. The Context panel's Built-in and MCP tool lists **shall** hold every
advertisable tool, marking each as sent or deferred, grouped by the tool's
bundle in catalogue section order and sorted by tool name inside each group, and
its tool row labels **shall** count the sent tools against the listed total. The same figures
**shall** be computed from the adopted set the request was built from, never
re-derived independently.

### FR-019 — Re-loading an already advertised tool is a no-op (optional)

Where a `load_tools` entry names a tool already advertised (base set, pinned, or
loaded earlier this epoch), the call **shall** succeed and report that tool as
`already loaded`, and the request that follows **shall** be byte-identical to
the one that would have been sent without the call.

### FR-020 — Calling a deferred tool that was never loaded is refused (unwanted)

If the model calls a tool that the deferred catalogue holds but the adopted set
does not advertise, then the dispatch gate **shall** refuse the call with an
error result naming the tool's bundle and the `load_tools` call that would make
it callable, and **shall not** execute the tool. The refusal **shall** leave the
adopted set and the advertised array unchanged.

### FR-021 — The prefix invariant is enforced, not assumed (unwanted)

If any change to the adopted set would remove, reorder or re-encode an entry
already sent in this epoch, then the system **shall** refuse the change, keep the
previous array, and log one warning naming the entry and the attempted change.
Only the epoch resets named in FR-016 may bypass this guard.

### NFR-001 — The saving is measured, not asserted

A test **shall** derive the advertised definition bytes for the default registry
in `off` and `on` modes from the same `definitions()` snapshot and assert the
`on` figure is at most 25% of the `off` figure for a default session (no pins,
no MCP servers). The Context panel figure of FR-018 **shall** agree with that
computation to within 1% on a real session.

### NFR-002 — The steady state is deterministic and free

With nothing loaded between two steps, the request body's `tools` array
**shall** be byte-identical; a load **shall** cost exactly one round trip
(`load_tools`), append one contiguous block, and recompute nothing else - the
system prompt **shall** hash identically before and after. Building the adopted
set **shall** be O(advertised) on a steady-state turn, not O(registry), and
**shall not** re-sort the array per request.

### NFR-003 — No new dependencies; the seams are the existing ones

The feature **shall** add no crate dependency: the ranking is keyword/BM25 over
the existing strings, the persisted config uses the existing
`Config::set_source_value`, and the choke point stays
`SessionProcessor::turn_tool_definitions`. New public items **shall** carry
rustdoc with their arguments and returns, and **shall** compile clean under
`RUSTFLAGS='-D unreachable_pub -D dead_code -D unused_imports'`.

### NFR-004 — Documentation and the existing contracts hold

`SPEC.md` (the `/tools` row in the command table and the FR-030 section),
`docs/howtos/slashcommands/tools.md`, a `docs/howtos/` configuration note,
`README.md`, `QUICKSTART.md` and `CHANGELOG.md` **shall** describe the mode and
its two meta-tools. `FR-030`'s row count, the `FR-033` single-subcommand-table
rule, and the existing `/tools list` forge-filter tests **shall** keep passing
unchanged.

### FR-034 — `/tools list` renders a grouped, fixed-column table (ubiquitous)

The `/tools list` (alias `/tools show`) report **shall** present the registry as
a table with exactly four columns, in this order: **Tool** (the registered
name), **Status** (the model status word of FR-017: `sent`, `pinned`, `loaded`,
`deferred` or `not sent`), **Source** (`internal`, `mcp:<id>` or `plugin:<id>`,
the same value the `Source` column carries today) and **Summary** (the cell
FR-038 builds from the tool's description).

The rows **shall** be grouped into sections named for the bundle (FR-015) that
owns each tool: `core` first, then the permission families in alphabetical
order, then `mcp:*`, then `plugin:*`. Each section **shall** open with its
bundle name and its row count (`git - 19 tools`), and the rows inside a section
**shall** be ordered by tool name. The grouping **shall** be stable across runs
and across a reload of the same registry.

### FR-035 — The header states every status total (ubiquitous)

The report **shall** open with one summary line naming the total number of
registered tools and how many carry each status present (`157 tools - 12 sent,
3 pinned, 4 loaded, 130 deferred, 8 not sent`), omitting any status whose count
is zero and keeping a single separator style.

The existing `Tools (N total):` header line **shall** remain, with its single
number and its place as the first line starting with `Tools (`, so the FR-030
guard still reads the tool count from it unchanged; the summary line of this
requirement **shall not** begin with `Tools (`.

### FR-036 — `/tools list` takes a filter (event-driven)

When the user runs `/tools list <filter>` (or `/tools show <filter>`), where
`<filter>` is a bundle name (`git`, `mcp:files`), a status word (`sent`,
`pinned`, `loaded`, `deferred`, `not sent`), or a case-insensitive substring of
a tool name (`log`), the command **shall** list only the matching rows, keep
the sections of FR-034 for what matched, and state the match count in the
summary line (`Showing 21 of 157 tools - ...`).

When `<filter>` matches no tool, bundle or status word, the command **shall**
fail with the usage line naming the accepted forms and set `app.status` to
`"tools error"`, changing nothing - so the existing
`test_slash_tools::tools_too_many_args_shows_usage` case (`/tools list extra`)
keeps its error status. The accepted `/tools` forms **shall** stay in
`command_catalog::TOOLS_SUBS` (`FR-033`), and the help page **shall** name the
filter form.

### FR-037 — The GUI draws the report as a real table (state-driven)

While the GUI draws the `/tools list` reply, the report **shall** come from a
structured transcript block built from the same rows as FR-034 - not from
monospace styled lines - and **shall** be drawn as a column-aligned table with a
header row per section, one one-line row per tool, and a Status cell drawn as a
chip that carries the status **word** as well as its colour (`deferred` in the
warning colour, `not sent` in the error colour, `pinned`/`loaded` in the muted
colour, `sent` in the ordinary text colour, as FR-017 requires).

The Summary cell **shall** show one line with an ellipsis where FR-038 cut it,
and the tool's full description **shall** be reachable from the row without
leaving the transcript (hover, or expanding the row in place). Each row's
accessible name **shall** read `<tool>: <status>`.

### FR-038 — Long or malformed cells never break the table (unwanted)

If a tool's description is empty, carries a newline, tab or `|`, or runs past
the Summary cap, then the Summary cell **shall** be exactly one line: the
description's first sentence (up to the first `.`, `!` or `?`), every newline,
tab and `|` collapsed to a space, cut at 80 characters with a trailing `…`, and
`(no description)` when there is nothing to show.

No row **shall** grow taller than its one line, and no cell **shall** spill into
a neighbouring column, widen the table past its pane, or break the row order -
including for a tool registered by an MCP server or plugin whose description is
arbitrary text.

### FR-039 — Plain-text frontends get fixed-width columns (optional)

Where the report is drawn by a frontend with no table widget - the headless CLI
output, the terminal `messages_to_lines` path and the copy-out text - the rows
**shall** be rendered as fixed-width columns padded to the widest cell of each
column (Tool and Status capped, Summary at the FR-038 cap), with one header line
per section and one line per row, and no row **shall** wrap onto a second line.

### FR-040 — The Markdown record stays a flat one-row-per-tool table (ubiquitous)

The `/tools list` message text **shall** keep its Markdown record: `From:
/tools`, the `Tools (N total):` header, then a `|`-table whose first column is
`Tool` and whose `Model` column carries the status, with exactly one row per
registered tool and no section rows inserted into the table (`FR-030` counts
those rows).

The GUI block of FR-037 and the plain rendering of FR-039 **shall** be derived
from that record's rows rather than from a second, independently assembled
listing, so copying the reply, the FR-030 guard and the existing `/tools list`
tests keep reading the rows they read today.

### FR-041 — Every status cell agrees with the session's adopted set (state-driven)

While a session holds an adopted set (loaded, pinned, deferred or withheld
tools), every Status cell **shall** be read from the same adopted set the next
request is built from (FR-017, FR-018): a tool added by `load_tools` reads
`loaded` in the table with no restart, a pinned bundle reads `pinned`, and the
counts in the summary line of FR-035 **shall** equal the table's own row counts
for those statuses.

With lazy mode `off`, the table **shall** show the same `sent` / `not sent`
split as today, and in every mode the table **shall** have one row per
registered tool (`FR-030`).

### NFR-005 — One build per command; only visible rows are laid out

The report **shall** be built once when `/tools list` runs and reused by the
message record (FR-040), the GUI block (FR-037) and the plain rendering
(FR-039) - never rebuilt per frame or per resize. The GUI **shall** lay out only
the rows in view (a row-virtualised scroll area), and a GUI test **shall** show
that drawing a 157-row table lays out at most the visible rows plus two per
frame and that no row is taller than one line of text.

### NFR-006 — Material-first, and colour is never the only signal

The GUI table **shall** be built from the `codemason_gui::material` components
(the table/list and chip modules, with `Palette::m3` roles) rather than
one-off painting, per the repository's "GUI Design: Material First" rule. Every
status **shall** carry its word as well as its colour, so `deferred`, `loaded`,
`pinned`, `sent` and `not sent` remain distinguishable without colour vision,
and each row **shall** publish the accesskit name of FR-037.

## Scope

**In scope**

- The `tools.lazy_load` config block and its runtime mode.
- `/tools lazy on|off|auto[:N]|show|help|refresh`.
- The two meta-tools `tool_search` and `load_tools`, the bundle catalogue, and
  the adopted-set/epoch machinery in `turn_tool_definitions`.
- The prompt-side bundle manifest, the appended-only ordering, the guard of
  FR-021, and the fail-open path.
- `/tools list`'s new `Model` values, the GUI colouring of `deferred`, and the
  advertised/deferred accounting in `tool_info` and the Context panel.

**Out of scope**

- Provider-native deferral (`defer_loading` / `tool_reference`) - owned by
  `specs/MCPtoolsearch/SPEC.md` FR-019, and a later, optional path.
- Per-turn semantic tool selection, embeddings, or any ranking model - the
  rejected strategy in the Overview table.
- State-machine gating of tool calls (`specs/agentorch`, tool preconditions).
- Sub-agent isolation of noisy schemas (the delegation row of the table).
- Automatic eviction of a loaded tool to reclaim context: the cache cost of a
  shrink is the whole point; an explicit `/tools lazy refresh` is the reset.

## Open Questions

1. **Core bundle membership.** Which tools are everyday enough to be always
   sent? Proposed default: the `file` read/write pair, `Edit`, `Bash`, `Glob`,
   `Grep`, `read`, `list`, `AskUserQuestion`, plus the two meta-tools. Whether
   `TaskCreate`/`TaskUpdate` and `team_*` belong is a measurement, not a
   preference; answer it in T-001's default and pin it with a test.
2. **Where the manifest lives.** A dedicated system-prompt section (like the
   GCF primer) is the natural place, but it is prefix text; if the manifest is
   large it may cost more than it saves. Cap it at 4,096 characters, listing
   bundles only (FR-009), or move it into the `tool_search` description.
3. **Whether `auto` measures tokens or bytes.** The Context panel's estimate is
   provider-agnostic; the provider tokeniser is not available offline. Proposal:
   bytes/4 with a documented tolerance, as the Context panel already does.
4. **Behaviour when a loaded tool is later unregistered** (an MCP server
   disconnects mid-epoch). Proposal: keep the position in the array but drop the
   definition from the next request, log one warning, and let FR-021's guard
   report the removal as permitted-by-disconnect - decide in T-014.

## Acceptance Criteria

- **AC-1.** With mode `off`, the request body for a session is byte-identical to
  the one built by the pre-change build (`FR-012`).
- **AC-2.** With mode `on`, the default registry's advertised definition bytes
  are at most 25% of the eager figure, and `/tools list` still reports 157 rows
  (`FR-003`, `FR-017`, `NFR-001`).
- **AC-3.** In one turn, `tool_search` → `load_tools` → call-the-loaded-tool
  succeeds with exactly one `load_tools` round trip (`FR-005`, `FR-006`,
  `FR-007`).
- **AC-4.** Across that load, the tool array of the following request begins
  with the previous request's array byte-for-byte, and the system prompt is
  identical (`FR-008`, `FR-009`, `NFR-002`).
- **AC-5.** Re-loading a loaded tool leaves the array unchanged and reports
  `already loaded` (`FR-019`).
- **AC-6.** `load_tools` naming a withheld or unknown tool fails, names the
  entry, and leaves the array unchanged (`FR-010`).
- **AC-7.** A call to a deferred tool that was never loaded is refused and names
  its bundle (`FR-020`).
- **AC-8.** `/tools lazy on` persists to the loaded config source, survives a
  restart, and is reported by `/tools lazy show` (`FR-002`, `FR-016`).
- **AC-9.** `auto` defers for a large catalogue on a small context window and
  does not defer for a small catalogue on a large one; the choice is stable for
  the session (`FR-013`).
- **AC-10.** A forced resolution failure sends the eager array and emits one
  warning (`FR-014`).
- **AC-11.** `always_load: ["git"]` makes `git_status` callable from the first
  request of a session with no `load_tools` call, and `/tools list` prints
  `pinned` (`FR-011`, `FR-017`).
- **AC-12.** Context panel, `tool_info` and `/tools lazy show` agree on the
  advertised/deferred/loaded counts (`FR-018`).

## Verification Approach

- **Automated (as the repository lays tests out):** the ordering and prefix
  invariants as byte-level comparisons of the assembled `Vec<ToolDefinition>`
  and its encoded JSON; the meta-tools' ranking, validation and same-turn
  dispatch in `crates/codemason-agent/tests/`; the command, persistence,
  `/tools list` statuses and GUI colouring in `crates/codemason-app-core/tests/`
  and `crates/codemason-gui/tests/`. Every new assertion is red-proved by
  disabling the change it pins (the append-only assembler, the validation, the
  epoch guard).
- **Manual:** [`TESTPLAN.md`](TESTPLAN.md), covering AC-1..AC-12 by driving the
  GUI and the headless CLI and reading the Context panel, `/tools list`,
  `/tools lazy show`, and a `tools.wire_trace` request body.
