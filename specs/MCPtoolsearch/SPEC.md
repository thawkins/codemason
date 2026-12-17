---
status: draft
---
# Specification: MCP Tool Search Mode

## Overview

An MCP server costs context before the first prompt is typed. codemason turns
every tool of every connected server into its own `Tool` registry entry
(`McpToolWrapper`) and sends every one of those definitions to the provider on
every request: name, description and full JSON Schema, for all servers, whether
the turn needs them or not. A handful of servers is tens of thousands of tokens
of standing overhead, and the larger the catalogue the worse tool selection
gets, because similarly named tools (`notification_send_user` next to
`notification_send_channel`) are indistinguishable without reading the schema.

Claude Code solved this with **MCP tool search** (also called tool search,
ToolSearch, or deferred tool loading), which is the feature this spec ports:
only the tool *names* and each server's own instructions enter context at
session start, and a tool's full schema is loaded on demand when the model
searches for it.

This spec defines the same capability for codemason as a **persistent, config
gated mode** with a GUI on/off chip in the status bar, implemented exactly the
way the GCF toggle is (`specs/gcf/SPEC.md`): a config section, a process-wide
runtime value, a slash command, a `UiCommand`, a status-bar `Service` chip, and
one choke point that changes what the model sees.

## Research: how Claude Code's MCP tool search works

Findings that constrain the design (sources at the end of this section).

1. **Two layers exist, and only one is portable.** The Anthropic API has a
   native mechanism: every tool definition is still sent, but marked
   `defer_loading: true`, and a platform-supplied search tool
   (`tool_search_tool_regex_20251119` or `tool_search_tool_bm25_20251119`)
   returns `tool_reference` content blocks that the API expands into full
   definitions. Claude Code additionally implements deferral **client side**
   (`ToolSearchTool`, `src/utils/toolSearch.ts`, modes `tst` and `tst-auto`):
   deferred tools are removed from the request's `tools` array and listed in an
   `<available-deferred-tools>` block, and the search tool matches against
   names and descriptions itself.
   codemason talks to 15 provider integrations, 14 of which have no
   `tool_reference` equivalent, so **v1 is client side and provider agnostic**:
   the deferral happens in codemason before the wire encoder
   (`encode_tools`) ever sees the definitions.
2. **What stays in context is names plus server instructions.** Tool names load
   at session start together with each server's `instructions` from the MCP
   handshake, truncated (2 KB originally, 4,096 characters since v2.1.296).
   Descriptions and schemas do not load until searched.
3. **The search itself is keyword/BM25 over names and descriptions.** The
   model does not need an exact name; relevance ranking is what makes an
   80-tool catalogue navigable.
4. **The knob is a mode, not a boolean.** `ENABLE_TOOL_SEARCH` accepts unset or
   `true` (defer everything), `auto` (load up front only if the definitions fit
   in 10% of the context window, defer the overflow), `auto:N` (threshold 0-100
   percent), and `false` (old behaviour, everything up front). It defaults to
   deferral, and Claude Code falls back to loading everything when the backend
   or model cannot support it.
5. **A per-server exemption exists.** `alwaysLoad: true` in a server's config
   keeps that server's schemas in context without a search round trip, for a
   server the session uses on every turn. Exempted schemas then live in the
   prompt-cache prefix, so this is the one setting that makes adding or
   removing a server invalidate the cache.
6. **Prompt caching survives deferral**, because deferred definitions are
   excluded from the initial prompt entirely; they are added only after the
   model searches.
7. **The saving is large and measured.** A five-server setup (GitHub 35 tools,
   Slack 11, Sentry 5, Grafana 5, Splunk 2 = 58 tools) costs roughly 55K tokens
   up front. Independent measurement of three servers with 58 tools: 32.4K
   tokens at session start with deferral off versus about 1.4K with it on, and
   the one tool actually used cost about 75 tokens to load. Anthropic reports a
   five-server example dropping from about 72K to about 8.7K tokens and MCP
   evaluation accuracy rising from 49% to 74% (Opus 4) and 79.5% to 88.1%
   (Opus 4.5).
8. **The costs of the mode are real and must be respected.** A search round trip
   is added before a rarely used tool can be called; `auto` on a very large
   context window loads everything because the total fits under 10%; putting
   `alwaysLoad` on a big server (a 48-tool server is about 26K tokens) defeats
   the purpose; and tool definitions are only one part of the bill, so tool
   *results* are unchanged by this feature.

**Sources**

- Anthropic, "Introducing advanced tool use on the Claude Developer Platform"
  (Tool Search Tool: `defer_loading`, search tool cost, accuracy deltas).
- Claude Platform Docs, "Tool search tool" (deferred loading semantics,
  `tool_reference` expansion, regex and BM25 search variants).
- Claude Code Docs, "Connect Claude Code to tools via MCP" (tool search keeps
  MCP context low by deferring definitions until needed).
- wmedia.es, "MCP in Claude Code: connect 20 servers without eating your
  context" (session-start contents, 4,096-character instruction truncation,
  `ENABLE_TOOL_SEARCH` values, `alwaysLoad`, prompt-cache behaviour,
  gateway/Vertex/model caveats).
- aiparabellum.com, "Claude Code MCP Lazy Loading: Tokens Saved" (measured
  32.4K versus 1.4K session-start cost, 75-token load, common mistakes).

## Background: what codemason already has

- `McpToolWrapper` (`crates/codemason-agent/src/tool/mcp_tool.rs`) is one
  registry entry per MCP tool, named `mcp_<server>_<tool>` by
  `codemason_types::tool_bridge::mcp_tool_name`, carrying `description` and
  `input_schema` copied verbatim from the server.
- `bridge_server_tools` builds those wrappers for one server;
  `SessionProcessor::set_mcp_client` (`session/processor.rs`) registers them at
  startup and `App::register_mcp_tools`
  (`crates/codemason-app-core/src/app/state.rs`) reconciles them at runtime,
  removing stale `mcp_*` entries on disconnect.
- `ToolRegistry` (`crates/codemason-agent/src/tool/mod.rs`) is interior
  mutable (`RwLock<HashMap<..>>` plus a monotonic `version`), so tools can be
  registered and removed after it is wrapped in an `Arc`.
- `SessionProcessor::turn_tool_definitions` is the **single** function that
  decides the model-facing tool surface for a turn, and it already contains a
  name-set filter precedent (`loop_tool_set`). `get_cached_tool_definitions`
  caches that surface keyed on the registry version;
  `invalidate_tool_cache` clears three caches plus
  `codemason_llm::provider::tool_cache::invalidate_tool_cache()`.
- `crates/codemason-llm/src/providers/wire/encode.rs::encode_tools` is the one
  encoder that turns `ToolDefinition`s into every provider's `tools` array, and
  `tool_cache::cached_tools` caches the encoded bytes by format.
- `estimate_tool_definition_bytes` (`session/history.rs`) and
  `bytes_to_tokens` are the existing size heuristic;
  `context_items::tool_items` and `context_panel::context_view` already split
  catalog tokens into built-in and MCP tools for the Context panel.
- The GCF toggle is the pattern to copy: `GcfConfig` plus a `RuntimeFlag`
  static (`crates/codemason-config/src/gcf.rs`, `runtime_flag.rs`),
  `sync_runtime_flags`, `/gcf` in `slash.rs`, `UiCommand::Gcf` in
  `ui_command.rs`, and `status_bar::Service::Gcf` drawn with
  `material::chip::chip_dense` as `ChipKind::Status`.

## User Stories

### US1 (P1) - One click turns MCP tool search on and it stays on

As a codemason user with several MCP servers configured, I want to turn MCP tool
search on from the status bar, so that the next session starts without every MCP
schema in context and the choice is remembered after a restart.

**Requirements:** FR-001, FR-002, FR-003, FR-012, FR-013

**Independent test:** Launch the GUI with two MCP servers configured, open the
status bar's **Details** popup, click the **MCP** chip, and confirm the chip is
now selected and `~/.config/codemason/codemason.json` (or the project config)
contains `"mcp_tool_search": { "mode": "on" }`. Restart codemason and confirm
the chip is still selected before touching anything else.

### US2 (P1) - Deferred schemas actually leave the request

As a user paying for context, I want the deferred MCP definitions withheld from
the provider request, so that the tokens they used to cost are available for my
work instead.

**Requirements:** FR-004, FR-007, FR-017, NFR-001

**Independent test:** With tool search on and a server whose tools total some
thousands of tokens, open the Context panel and record the `MCP tools` token
row, then turn the mode off and reopen it: with the mode on the row reports the
deferred tools as not sent and the total used tokens fall by the same amount.
The system prompt for the turn contains the deferred-tool manifest (names only)
and no `input_schema` for any deferred tool.

### US3 (P2) - The model finds a deferred tool by describing it

As an agent, I want to search for a tool by what I need to do, so that I can call
a deferred MCP tool without its schema having been in my context from the start.

**Requirements:** FR-005, FR-006, FR-008, FR-009, FR-010

**Independent test:** With tool search on and a filesystem MCP server connected,
prompt "list the files in this project using the MCP filesystem server". The
transcript shows a `tool_search` call, its result names the matching tool and
carries that tool's schema, and the following `mcp_<server>_<tool>` call
succeeds in the same turn.

### US4 (P2) - A small catalogue keeps loading up front

As a user with one small MCP server, I want an automatic mode that only defers
when the definitions are actually expensive, so that a two-tool server does not
pay a search round trip for no reason.

**Requirements:** FR-011, FR-002

**Independent test:** Set the mode to `auto` with the threshold at 10% on a
model with a large context window and a two-tool server: the Context panel still
shows both tools as loaded and no `tool_search` call is needed. Raise the server
to a catalogue that exceeds the threshold (or lower the threshold with
`/mcpsearch auto:1`) and the same server's tools become deferred.

### US5 (P3) - I can see what was deferred and what it saved

As a user tuning my configuration, I want the chip and the Context panel to tell
me how many MCP tools are deferred, how many are loaded, and roughly how many
tokens that removed, so that I can decide whether to add `always_load` to a
server.

**Requirements:** FR-017, FR-010, FR-018

**Independent test:** With tool search on, hover the MCP chip: the tooltip names
the mode and the deferred/loaded counts. Open the Context panel: the `MCP tools`
partition lists only the loaded tools and states the deferred count and the
tokens no longer sent. Load one tool via `tool_search` and both numbers move by
one without a restart.

## Requirements

Requirements use EARS notation. **Ubiquitous** = always true, **WHEN** =
event-driven, **WHILE** = state-driven, **IF/THEN** = optional behaviour,
**SHALL NOT / IF ... THEN** = unwanted behaviour. Where a requirement mixes
templates the dominant one is listed in its heading.

### FR-001 — Config section `mcp_tool_search` with default off (ubiquitous)

The `Config` struct (`crates/codemason-config`) **shall** expose
`pub mcp_tool_search: McpToolSearchConfig`, where

```rust
pub enum McpToolSearchMode { #[default] Off, On, Auto }
pub struct McpToolSearchConfig {
    pub mode: McpToolSearchMode,     // #[serde(default)]
    pub auto_threshold_percent: u8,  // #[serde(default = default_auto_threshold)] default 10
    pub search_results: usize,       // #[serde(default = ...)] default 5, clamped to 1..=20
}
```

and the section **shall** be omitted from serialisation while it equals its
default (`skip_serializing_if = "McpToolSearchConfig::is_default"`), so a
config file that never used the feature stays byte-identical.

### FR-002 — The mode is a process-wide runtime value (state-driven)

WHILE a codemason process is running, the effective MCP tool search mode
**shall** be readable from any thread without a config load or file access, and
**shall** be set from the config at startup by `sync_runtime_flags`
(`crates/codemason-config/src/lib.rs`) and restored by the `/config list`
reload path, so the request builder, the GUI chip and the slash command all
observe one value.

WHILE the runtime mode is `Off`, the effective behaviour **shall** be identical
to a build without this feature: every MCP tool definition is advertised on
every request.

### FR-003 — Toggling persists to the loaded config source (event-driven)

WHEN the mode is set through the GUI chip, its slash command, or its
`UiCommand`, the system **shall** write it to the config file the running
process loaded (`--config <file>`, else the project
`.codemason/codemason.json`, else the global `codemason.json`), using the same
`Config::set_source_value` / atomic file editor path the `/gcf` toggle uses, and
**shall** invalidate both the session's config cache
(`SessionProcessor::invalidate_config_cache`) and the tool-definition caches
(`invalidate_tool_cache`) so the next request reflects the new mode.

WHILE the process keeps running, a later restart **shall** restore the same
effective mode from that file, and WHEN the write fails the mode **shall** still
apply in-session and the status text **shall** say the change is unsaved.

### FR-004 — Deferred MCP definitions are withheld from the request (state-driven)

WHILE the effective mode is `On`, or is `Auto` and the catalogue exceeds the
auto budget (FR-011), the tool surface built for a provider request **shall**
omit the `ToolDefinition` of every deferred MCP tool, and **shall** keep every
built-in tool, every `always_load` server's tools and the `tool_search` tool
itself in that surface.

The deferral **shall** be applied in
`SessionProcessor::turn_tool_definitions` (the single model-facing surface
building point), **shall not** remove tools from `ToolRegistry` (so `tool_info`,
the GUI and dispatch still see them), and the surface cache key **shall**
include the mode and the set of revealed tool names, so a toggle or a reveal
cannot serve a stale surface.

### FR-005 — A `tool_search` tool is registered and always advertised (ubiquitous)

The system **shall** register a built-in tool named `tool_search` with
permission category `mcp`, described as the way to discover deferred MCP tools
by describing the task, whose parameter schema declares exactly:

- `query` (string, required): what the caller wants to do;
- `limit` (integer, optional, 1-20, defaulting to the configured
  `search_results`).

`tool_search` **shall** be treated as a read-only metadata tool that needs no
permission prompt (the same hardwired-always-allowed treatment the code-index
tools get), **shall** be exempt from every loop/subagent tool filter that would
otherwise hide it, and its name **shall** be reserved: the dynamic-bridge guard
(`codemason_types::tool_bridge::check_dynamic_bridge`) **shall** refuse an MCP
tool that would fold to `tool_search`, so a server named `tool` with a tool
named `search` cannot shadow it.

### FR-006 — A search returns and reveals matching definitions (event-driven)

WHEN `tool_search` is called with a query, the system **shall** rank the
deferred MCP tools by a deterministic keyword match over the server id, tool
name and description (term frequency on lower-cased whitespace-split query
terms, ties broken by tool name), return at most `limit` matches as a
human-readable list naming each match's `mcp_<server>_<tool>` name, its server
and its one-line description, and **shall** include each match's full JSON
parameter schema in the result content so the caller can build a valid call
without waiting for another request.

WHEN a search returns matches, the system **shall** add those names to the
session's revealed set, so the next request's surface (FR-004) advertises them,
and **shall** return a clear "no tool matched `query`" result, revealing
nothing and raising no error, when nothing matches.

### FR-007 — The deferred manifest enters the system prompt (ubiquitous)

WHILE at least one MCP tool is deferred, the assembled system prompt **shall**
include a manifest section listing the deferred tools' names grouped by server
and each server's instructions, and a one-line instruction to call `tool_search`
with a description of the task before concluding that a capability is missing.

WHILE the mode is `Off`, or nothing is deferred, that manifest section **shall
not** appear in any system prompt. The section **shall** be added alongside the
existing conditional sections in the agent's system-prompt assembly, in the same
way the GCF primer is conditionally appended.

### FR-008 — Dispatch accepts a tool revealed earlier in the same turn (state-driven)

WHILE a turn's dispatch gate limits callable tools to the advertised surface
(`write_capable_tools`), a call **shall** be accepted when its name is in the
revealed set, even if the name was revealed by a `tool_search` call executed
earlier in the same turn, so parallel tool calls emitted alongside the search
are not refused.

### FR-009 — Server instructions are captured from the MCP handshake (event-driven)

WHEN an MCP server connects, the system **shall** capture the `instructions`
string the server returns in its initialise result, store it on `McpServer`
alongside `tools`, and expose it through the MCP client's server listing so the
manifest (FR-007) and the search ranking can use it.

WHEN a server advertises no instructions, or its instructions exceed 4,096
characters, the manifest **shall** list that server's tool names only and
truncate at 4,096 characters respectively, with no error raised.

### FR-010 — Per-server `always_load` exemption (optional)

IF a server's configuration sets `always_load: true`, THEN that server's tools
**shall** never be deferred, **shall** be advertised on every request in every
mode, and **shall** count against the auto budget (FR-011) rather than being
the reason it is exceeded.

IF every configured server sets `always_load`, THEN the effective behaviour
**shall** equal `Off` and the chip **shall** say so in its tooltip (nothing to
defer) rather than claiming a saving.

### FR-011 — `auto` defers only what exceeds the context budget (state-driven)

WHILE the effective mode is `Auto`, the system **shall** treat
`auto_threshold_percent` percent of the connected model's context window (the
same value the Context panel's percentage uses) as a byte budget computed with
`estimate_tool_definition_bytes` and `bytes_to_tokens`, load whole servers in
configuration order while they fit, defer each server that would exceed the
budget together with every server after it, and never defer a server whose
`always_load` is true.

The decision **shall** be deterministic for a given configuration, catalogue and
context window, so two processes started with the same inputs defer the same set
of tools.

### FR-012 — GUI status-bar chip (ubiquitous)

The GUI **shall** draw an `MCP` chip for this setting in the status bar's
**Details** popup, using `material::chip::chip_dense` with
`ChipKind::Status { on, caution: false }` where `on` means the effective mode is
not `Off`, exactly as the existing `Service::Gcf` chip does, and the chip
**shall** be reachable by mouse and never take keyboard focus.

WHEN the chip is clicked, the GUI **shall** run the toggle through
`UiCommand::McpToolSearch(bool)` and `App::run_ui_command`, so the click and the
typed slash command produce the identical transcript text, status line and
persisted value; the chip **shall** read the process-wide mode each frame, and
the click **shall** repaint the frame.

The chip's hover text **shall** name the mode (`off`, `on`, or `auto:N`), the
number of deferred and loaded MCP tools, and the slash command the click runs.

### FR-013 — `/mcpsearch` command surface (event-driven)

WHEN the user submits `/mcpsearch` with a subcommand, the system **shall**
handle `on`, `off`, `auto`, `auto:<0-100>`, `show` and `help` (with `--help` and
`-h` as help aliases, and a bare `/mcpsearch` showing help), persisting through
FR-003 for every state-changing subcommand, and `show` **shall** report the
effective mode, the persisted mode, the source of the value, and the current
deferred/loaded counts.

The command **shall** be registered in `SLASH_COMMANDS`
(`crates/codemason-app-core/src/app/state.rs`) with its subcommands offered by
autocomplete, and in `COMMAND_CATALOG`
(`crates/codemason-agent/src/tool/command_catalog.rs`) so `commands_info`
reports it.

### FR-014 — Invalid input changes nothing (unwanted)

IF `/mcpsearch` is given an unrecognised subcommand, an `auto:` value that is
not an integer in 0-100, or extra arguments where none are accepted, THEN the
system **shall** reject it with a usage notice naming the valid subcommands and
**shall not** change the effective mode or write the config file.

IF the config file contains a malformed `mcp_tool_search` section (an unknown
`mode` string, a non-object shape, a threshold out of 0-100), THEN config load
**shall** fail with the existing actionable JSON diagnostics naming the file,
line and column, and **shall not** silently coerce the value.

### FR-015 — Search reveals only callable tools (unwanted)

IF an MCP server is disabled, has failed to connect, has been removed, or its
tools were refused by the dynamic-bridge guard, THEN `tool_search` **shall not**
return or reveal any of its tools, even when its names are still present in a
stale listing.

`tool_search` **shall not** return or reveal built-in, plugin or skill tools; it
searches deferred MCP tools only.

### FR-016 — Discovery failure fails open (unwanted)

IF the deferred set cannot be computed, or the manifest cannot be assembled,
THEN the system **shall** advertise every tool as if the mode were `Off`, log
one warning naming the cause, and continue the turn, rather than sending a
request with an empty or truncated MCP surface.

### FR-017 — Deferred/loaded counts are reported honestly (ubiquitous)

The Context panel **shall** report, in its MCP partition, the token cost of the
tools actually advertised, the number of tools deferred, and the estimated
tokens not sent, and its used-token total **shall** reflect the advertised
surface rather than the whole registry, so the panel never reports tokens the
provider was not charged for.

### FR-018 — The deferred set tracks server changes without a restart (state-driven)

WHILE the mode is not `Off`, connecting or disconnecting an MCP server
mid-session **shall** add or remove its tools from the deferred set on the next
request, without a codemason restart, and **shall** leave the prompt-cache
prefix of `always_load` tools and built-in tools unchanged when the changed
server was deferred.

### FR-019 — Provider-native deferral is a later, optional path (optional)

IF a connected provider declares native deferred-tool support (Anthropic's
`defer_loading` with `tool_search_tool_regex_20251119` /
`tool_search_tool_bm25_20251119`, returning `tool_reference` blocks), THEN the
system MAY use that mechanism instead of the client-side one for requests to
that provider, and the client-side path **shall** remain the default and the
fallback for every other provider.

Version 1 of this spec **shall not** emit `defer_loading` or any search-tool
type on the wire: the deferral is entirely client side, so behaviour is
identical across all 15 provider integrations.

## Non-Functional Requirements

### NFR-001 — Measured context saving

With at least one MCP server whose tools total 8,000 tokens or more, turning the
mode from `Off` to `On` **shall** reduce the token cost of the advertised tool
definitions by at least 90% while no tool has been searched, and the Context
panel, a debug log line and the chip tooltip **shall** report the same measured
figure (within rounding).

### NFR-002 — Search cost and determinism

`tool_search` **shall** complete without any network call or MCP round trip,
over a catalogue of 500 tools, within 10 milliseconds on the development
machine, and the same query against the same catalogue and revealed set
**shall** return the same ordered results on every call.

### NFR-003 — Testability and documentation

Each requirement **shall** be covered by an implementation test in the owning
crate's `tests/` directory using the one-binary `tests/all.rs` layout, with the
toggle's persistence tests following
`crates/codemason-config/tests/test_gcf_config.rs` and the chip's parity
assertions following
`crates/codemason-app-core/tests/test_ui_command_toggle_parity.rs` and
`crates/codemason-gui/tests/test_status_bar.rs`.

The change **shall** update `QUICKSTART.md`, the configuration reference in
`docs/`, `README.md`'s tool/MCP section, `CHANGELOG.md` and a
`docs/howtos/slashcommands/mcpsearch.md` page following the `gcf.md` precedent.

## Scope

### In scope

- `mcp_tool_search` config section: mode (`off`/`on`/`auto`), threshold percent,
  search result count; per-server `always_load`.
- Process-wide runtime mode, startup sync, persisted toggling.
- Deferral of MCP tool definitions at `turn_tool_definitions`, with the
  reveal set and the surface cache key.
- The `tool_search` tool: keyword ranking, schema-bearing results, reveal,
  reserved name, no-match result.
- The deferred-tool manifest in the system prompt, using server instructions
  captured from the handshake (4,096-character truncation).
- `always_load` exemption and the `auto` budget.
- GUI `MCP` chip in the status bar Details popup, `UiCommand`, `/mcpsearch`
  with autocomplete and catalog entry.
- Context-panel and tooltip reporting of deferred/loaded/eased tokens.
- Tests and documentation.

### Out of scope

- Provider-native deferral (`defer_loading`, `tool_reference`, platform search
  tools) on the wire; v1 stays client side (FR-019 names it as the later path).
- Deferring built-in, plugin or skill tools: only MCP tool definitions are
  deferred, because they are the ones with unbounded schema cost.
- Semantic, embedding or LLM-assisted ranking for `tool_search`; v1 is keyword
  matching with deterministic tie-breaking.
- A per-tool opt-out (`defer_loading: false` at tool granularity); only the
  per-server `always_load` exemption exists, as in Claude Code.
- Automatic mode selection from measured cost; the mode is chosen by the user.
- Any change to how MCP tool *results* are returned (`mcp_tool` output size is
  untouched).
- A keyboard chord for the toggle; the chip and `/mcpsearch` are the surfaces.

## Open Questions

- OQ-1: Should `/mcpsearch` be a subcommand of the existing `/mcp` command
  instead of its own trigger? It is specified as its own trigger to mirror
  `/gcf` exactly and to avoid perturbing `/mcp add|remove|list|enable|disable`;
  revisit if `/mcp` gains subcommand grouping.
- OQ-2: Should the reveal set persist across a session restart (so a tool used
  yesterday is advertised at startup tomorrow), or stay per session? Specified
  per session, matching Claude Code's "only what was used costs context".
- OQ-3: Which `McpServer` field carries the handshake instructions in the
  current rmcp version (`initialize` result vs `server_info`), and whether the
  HTTP transport exposes it at all; if the HTTP path cannot, FR-009 degrades to
  names only for those servers.
- OQ-4: Whether `auto` should count the deferred manifest's own cost (names plus
  instructions) against its budget. Specified as not counting it, for
  predictability; revisit if measurements show the manifest is material.

## Acceptance Criteria

- AC-1: With no `mcp_tool_search` section, the chip reads off, `/mcpsearch show`
  reports `off` with source `default`, and every MCP definition is advertised
  (FR-001, FR-002).
- AC-2: Clicking the chip persists the new mode to the loaded config source, the
  transcript and status line match the typed `/mcpsearch on|off`, and a restart
  restores it (FR-003, FR-012, FR-013).
- AC-3: With the mode on, deferred MCP definitions are absent from the request's
  `tools` array, present in `ToolRegistry`, and their names appear in the system
  prompt manifest; built-in and `always_load` tools are still advertised
  (FR-004, FR-007, FR-010).
- AC-4: `tool_search` returns ranked matches with full schemas, reveals them for
  the next request, allows the follow-up call in the same turn, and says so
  plainly when nothing matches (FR-005, FR-006, FR-008).
- AC-5: A server's instructions appear in the manifest truncated at 4,096
  characters, and a server without instructions contributes names only
  (FR-009).
- AC-6: `auto` loads a small catalogue up front and defers a large one, with
  `auto:N` moving the boundary and the same inputs always deferring the same set
  (FR-011).
- AC-7: Invalid subcommands and malformed config values are refused with usage
  or parse diagnostics and change nothing (FR-014).
- AC-8: Tools of a disabled, failed or removed server are never returned or
  revealed, and built-in tools never appear in search results (FR-015).
- AC-9: A forced manifest/search failure advertises every tool and logs one
  warning instead of sending an empty MCP surface (FR-016).
- AC-10: The Context panel reports advertised tokens, the deferred count and the
  tokens not sent, and the total matches what the provider received (FR-017).
- AC-11: Adding or removing a deferred server mid-session changes the deferred
  set on the next request without a restart (FR-018).
- AC-12: A 58-tool, multi-server configuration drops the advertised definition
  cost by at least 90% at session start with the mode on (NFR-001).

## Verification Approach

- Config default-off, omission when default, malformed-value diagnostics and
  mode parsing: `crates/codemason-config/tests/test_mcp_tool_search_config.rs`
  mirroring `test_gcf_config.rs`, plus the runtime-mode cases in
  `test_runtime_flag_toggles.rs` style.
- Deferral, reveal set, cache keying and same-turn dispatch:
  `crates/codemason-agent/tests/test_mcp_tool_search_surface.rs` and
  `test_tool_search_tool.rs`, with the bridge/name contract left pinned by the
  existing `test_fr032_bridge_containment.rs` and
  `crates/codemason-types/tests/test_fr032_dynamic_bridge.rs`.
- Manifest and instruction truncation:
  `crates/codemason-agent/tests/test_mcp_tool_search_manifest.rs`.
- Command surface, persistence and parity:
  `crates/codemason-app-core/tests/test_mcpsearch_command.rs` and the new pair
  in `test_ui_command_toggle_parity.rs`.
- Chip presence, label and click:
  `crates/codemason-gui/tests/test_status_bar.rs` and
  `test_mcp_tool_search_chip.rs`.
- Context reporting: `crates/codemason-app-core/tests/test_context_panel.rs`.
- End-to-end manual verification: `TESTPLAN.md`.
