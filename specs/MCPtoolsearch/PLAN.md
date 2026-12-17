---
spec_id: MCPtoolsearch
---
# Implementation Plan: MCP Tool Search Mode

Each task maps to one or more requirements in [`SPEC.md`](SPEC.md). Manual
verification lives in [`TESTPLAN.md`](TESTPLAN.md).

## Summary

| Item | Value |
|------|-------|
| Spec ID | `MCPtoolsearch` |
| Config section | `mcp_tool_search` (`mode`, `auto_threshold_percent`, `search_results`), default `off`, omitted while default |
| Per-server key | `mcp.<server>.always_load` (bool, default `false`) |
| Runtime value | `codemason_config::mcp_tool_search` process-wide mode (mirrors `gcf`'s `RuntimeFlag`) |
| Slash command | `/mcpsearch on\|off\|auto[:N]\|show\|help` |
| UI command | `UiCommand::McpToolSearch(bool)` |
| GUI surface | `status_bar::Service::McpTools` chip in the status bar **Details** popup (`material::chip::chip_dense`) |
| Deferral choke point | `SessionProcessor::turn_tool_definitions` (`crates/codemason-agent/src/session/processor.rs`) |
| Search tool | `tool_search` (reserved name, read-only, always advertised) |
| Prompt surface | Deferred-tool manifest section appended like the GCF primer |
| New dependencies | none |

## Tasks

| ID | Title | Requirement | Effort | Priority | Status | Dependencies |
|----|-------|-------------|--------|----------|--------|--------------|
| T-001 | Add `McpToolSearchConfig` (mode, threshold, results) to `codemason-config` | FR-001 | S | Critical | Pending | None |
| T-002 | Add the process-wide runtime mode and startup sync | FR-002 | S | Critical | Pending | T-001 |
| T-003 | Config tests: default off, omitted-when-default, mode parse, malformed rejection | FR-001, FR-014 | S | High | Pending | T-001 |
| T-004 | Persist the mode to the loaded config source and invalidate caches | FR-003 | M | Critical | Pending | T-002 |
| T-005 | Capture MCP server instructions from the handshake and expose them | FR-009 | M | High | Pending | None |
| T-006 | Implement the `tool_search` tool: keyword ranking, schema-bearing results, reveal | FR-005, FR-006 | M | Critical | Pending | T-002, T-005 |
| T-007 | Defer MCP definitions in `turn_tool_definitions` with reveal set and cache key | FR-004, FR-008, FR-018 | L | Critical | Pending | T-002, T-006 |
| T-008 | Reserve `tool_search` in the dynamic-bridge guard and search MCP tools only | FR-005, FR-015 | S | High | Pending | T-006 |
| T-009 | Per-server `always_load` exemption | FR-010 | S | High | Pending | T-001, T-007 |
| T-010 | `auto` budget: fit whole servers inside N% of the context window, defer the rest | FR-011 | M | High | Pending | T-007, T-009 |
| T-011 | Deferred-tool manifest in the system prompt with 4,096-character truncation | FR-007 | M | High | Pending | T-005, T-007 |
| T-012 | Fail-open path with a single warning | FR-016 | S | High | Pending | T-007 |
| T-013 | Register `/mcpsearch` with autocomplete and command-catalog entry | FR-013 | M | Critical | Pending | T-004 |
| T-014 | Add `UiCommand::McpToolSearch` and hold click/typed parity | FR-012, FR-013 | S | Critical | Pending | T-013 |
| T-015 | GUI `MCP` status-bar chip with mode and deferred/loaded tooltip | FR-012, FR-017 | M | Critical | Pending | T-014 |
| T-016 | Context-panel accounting for advertised, deferred and eased tokens | FR-017, NFR-001 | M | High | Pending | T-007 |
| T-017 | Agent tests: deferral, reveal, same-turn dispatch, ranking, determinism | FR-004, FR-005, FR-006, FR-007, FR-008, FR-015, NFR-002 | M | High | Pending | T-007, T-010, T-011 |
| T-018 | App-core and GUI tests: command, persistence, parity, chip | FR-003, FR-012, FR-013, FR-014 | M | High | Pending | T-014, T-015 |
| T-019 | Docs: configuration reference, `/mcpsearch` how-to, README, QUICKSTART, CHANGELOG | NFR-003 | S | Medium | Pending | T-015, T-016 |
| T-020 | Manual TESTPLAN pass over AC-1..AC-12 | All FR | S | Medium | Pending | T-017, T-018, T-019 |
| T-021 | Spike: provider-native `defer_loading` / `tool_reference` path, behind a capability flag | FR-019 | L | Low | Pending | T-017 |

## Task details

### T-001 — Add `McpToolSearchConfig` to `codemason-config`

- New module `crates/codemason-config/src/mcp_tool_search.rs`, following
  `src/gcf.rs`: `McpToolSearchMode` (`Off` as `#[default]`, `On`, `Auto`, with
  snake_case serde and `Display` as `off`/`on`/`auto`), and
  `McpToolSearchConfig { mode, auto_threshold_percent, search_results }` with
  `Default` = `Off`, `10`, `5`, a `clamp()` that holds the threshold in 0-100
  and the result count in 1-20, and `is_default()`.
- `Config` field next to `gcf`: `#[serde(default, skip_serializing_if =
  "McpToolSearchConfig::is_default")] pub mcp_tool_search: McpToolSearchConfig`.
- Add it to `Config::default()`, to the `Config::merge_inner` destructure (CO-24,
  no `..`) and merge it last-wins like `gcf`, and add it to
  `strip_unprivileged_project_sections` so repository content cannot raise the
  auto threshold or switch deferral on for the user.
- Re-export from `lib.rs`.
- Verify: `cargo check -p codemason-config`; a config file without the section
  deserialises to `Off` and never serialises the key.

### T-002 — Add the process-wide runtime mode and startup sync

- `RuntimeFlag` is boolean-only, so add a sibling in the same module:
  `static MCP_TOOL_SEARCH_MODE: AtomicU8` (index of the mode) with
  `mode()`, `set_mode(McpToolSearchMode)`, `persist_mode(..) -> anyhow::Result<()>`
  and `sync_from_config(&Config)`, and have `persist_mode` delegate to
  `Config::set_source_value(&["mcp_tool_search", "mode"], json!("on"))` so it
  writes the file the process loaded (as `/gcf` does), never a different layer.
- Add the sync line to `sync_runtime_flags` (`crates/codemason-config/src/lib.rs`)
  and confirm `src/main.rs`'s startup call covers it, including the attribution
  log line so the effective mode is visible at startup.
- Verify: `cargo check --workspace`; a unit test that `sync_from_config` sets the
  value from a loaded `Config` and that `mode()` reads it from another thread.

### T-003 — Config tests

- New `crates/codemason-config/tests/test_mcp_tool_search_config.rs`, mirroring
  `test_gcf_config.rs`: absent section -> `Off`; each mode string parses; an
  unknown mode, a bare `true` for the section, and a threshold of 200 all fail
  with actionable diagnostics naming file, line and column (FR-014); a default
  section serialises to no key; the merge respects a project overlay that turns
  it off; the section is stripped from a project overlay.
- Register the file in `crates/codemason-config/tests/all.rs`.
- Verify: `cargo nextest run -p codemason-config -E 'test(test_mcp_tool_search_config::)'`.

### T-004 — Persist the mode and invalidate caches

- Implement the single writer `App::set_mcp_tool_search(&mut self, mode)` in
  app-core that: calls `mcp_tool_search::persist_mode(mode)`, on success calls
  `self.session_processor.invalidate_config_cache()`, always calls
  `invalidate_tool_cache()` (the surface cache keys on registry version, which
  the mode does not change), appends the same transcript line and sets the same
  status text for both the chip and the typed command, and on a write failure
  still applies the mode in-session with an `(unsaved)` status suffix.
- Verify: an app-core test that a temp project config gains
  `"mcp_tool_search": {"mode": "on"}` and that a second toggle writes `"off"`.

### T-005 — Capture MCP server instructions

- Confirm where the current `rmcp` version exposes the initialise result's
  `instructions` (and whether `HttpMcpClient` receives it); store it as
  `pub instructions: Option<String>` on `crates/codemason-agent/src/mcp/mod.rs`'s
  `McpServer`, set it in `connect_inner`, and include it in the server listing
  the bridging code already reads.
- Truncation belongs to the consumer (T-011), not to the field, so the raw text
  stays available.
- Verify: `crates/codemason-agent/tests/test_mcp_instructions.rs` with a stdio
  fixture that returns instructions, and the HTTP path noted in the report if it
  cannot supply them (SPEC OQ-3).

### T-006 — Implement the `tool_search` tool

- New `crates/codemason-agent/src/tool/tool_search.rs` implementing `Tool`:
  `name()` = `tool_search`, `description()` naming the deferred-tool purpose,
  `parameters_schema()` with exactly `query` and optional `limit`,
  `permission_category()` = `mcp`, and `execute()` that reads the deferred set
  from the session (`ToolContext`), ranks it, and returns the matches with their
  full schemas plus the reveal bookkeeping.
- Ranking: lower-case whitespace-split query terms, score by matches in server
  id, tool name and description (name matches weighted above description), ties
  broken by the surfaced tool name so the order is deterministic (NFR-002); no
  allocation of a full-text index, the catalogue is small enough to scan.
- Register it in the same place the built-in tools are registered so it is
  present in `ToolRegistry::definitions()`; add it to the always-allowed set so
  loop and subagent filters cannot hide it (FR-005).
- Verify: `crates/codemason-agent/tests/test_tool_search_tool.rs` covering match,
  no-match, limit clamping, schema presence and repeatability.

### T-007 — Defer definitions in `turn_tool_definitions`

- Add the deferral branch to `SessionProcessor::turn_tool_definitions`, after the
  existing `loop_tool_set` branch: compute the deferred name set for the turn,
  filter those names out of the surface, and extend the cache key with the mode
  and a revealed-set revision so a toggle or a reveal cannot serve a stale
  surface.
- Store the revealed set on the session (a `HashSet<String>` plus a revision
  counter), cleared on session switch, and add a `reveal(names)` entry point the
  `tool_search` tool calls.
- Widen the dispatch gate (`write_capable_tools`) so a name in the revealed set
  is callable even when it was revealed earlier in the same turn (FR-008).
- Leave `ToolRegistry` untouched: `tool_info`, the GUI and plugin listings must
  still see deferred tools (FR-004).
- Verify: `crates/codemason-agent/tests/test_mcp_tool_search_surface.rs` asserting
  the advertised set, the retained registry, the cache-key behaviour and the
  same-turn dispatch.

### T-008 — Reserve `tool_search` and scope the search to MCP tools

- Add `tool_search` to the reserved/retired names in
  `crates/codemason-types/src/tool_bridge.rs` so `check_dynamic_bridge` refuses
  an MCP tool that would fold to it (`server = "tool"`, `tool = "search"`), and
  extend `crates/codemason-types/tests/test_fr032_dynamic_bridge.rs`.
- Make the search source the connected, ledger-enabled MCP servers only: read
  `McpEnableLedger` at search time so a disabled server whose tools linger in a
  listing is never returned (FR-015), and never index built-in, plugin or skill
  tools.
- Verify: the guard test plus a case that disables a server and asserts its tools
  are not returned.

### T-009 — Per-server `always_load`

- Add `#[serde(default)] pub always_load: bool` to `McpServerConfig`
  (`crates/codemason-config/src/config.rs`) and to the project-layer copy, and
  carry it through the discovery/`mcp add` surfaces that write server config.
- Honour it in the deferred-set computation: such a server is never deferred and
  its tools always enter the auto budget.
- Verify: a config test for the default and a surface test that an `always_load`
  server's definitions are advertised in `On` mode.

### T-010 — `auto` budget

- Compute the budget from the connected model's context window (the value the
  Context panel's percentage already uses) times `auto_threshold_percent`,
  converted with `estimate_tool_definition_bytes` and `bytes_to_tokens`.
- Load whole servers in configuration order while they fit, defer each server
  that would exceed the budget and every server after it, and never defer an
  `always_load` server. Keep the function pure over (catalogue, always-load set,
  budget) so it is directly testable and deterministic (FR-011).
- Verify: `crates/codemason-agent/tests/test_mcp_tool_search_auto.rs` with a
  small-catalogue case, an exact-boundary case and an `auto:0` case.

### T-011 — Deferred-tool manifest in the system prompt

- Append the manifest where the GCF primer is appended
  (`crates/codemason-agent/src/agent/mod.rs`): one heading, one line per server
  with its instructions truncated at 4,096 characters, the server's deferred tool
  names, and one line telling the model to call `tool_search` with a description
  of the task before concluding a capability is missing.
- Emit nothing when nothing is deferred, so `Off` produces a byte-identical
  prompt to today.
- Verify: `crates/codemason-agent/tests/test_mcp_tool_search_manifest.rs`
  asserting presence, absence under `Off`, the truncation boundary and a
  server with no instructions.

### T-012 — Fail-open path

- Wrap the deferred-set computation and the manifest assembly so any error
  degrades to "advertise everything" with one `tracing::warn!` naming the cause,
  and never yields an empty or partially built MCP surface (FR-016).
- Verify: a test that injects a failing catalogue provider and asserts the full
  surface plus exactly one warning.

### T-013 — `/mcpsearch` command

- `SlashCommandDef` in `crates/codemason-app-core/src/app/state.rs`
  (`trigger: "mcpsearch"`, description naming the subcommands), dispatch arm in
  `slash.rs`, autocomplete row `&["on", "off", "auto", "show", "help"]`, the
  handler `handle_mcpsearch_command(args)` with `on`/`off`/`auto`/`auto:<N>`/
  `show`/`help` (bare and `--help`/`-h`), the usage rejection for anything else
  (FR-014), and the `COMMAND_CATALOG` entry so `commands_info` reports it.
- `show` reports effective mode, persisted mode, source (persisted config,
  in-session change, default) and the current deferred/loaded counts, worded like
  `/gcf show`.
- Verify: `crates/codemason-app-core/tests/test_mcpsearch_command.rs` and the
  registration test pattern of `test_gcf_slash_registration.rs`.

### T-014 — `UiCommand::McpToolSearch` and parity

- Add `UiCommand::McpToolSearch(bool)` (`crates/codemason-app-core/src/app/ui_command.rs`)
  routing to `handle_mcpsearch_command(on_off(on))`, reusing the existing
  `on_off` helper so the report and status line cannot drift from the typed
  command, and add the `("mcpsearch", UiCommand::McpToolSearch)` pair to
  `crates/codemason-app-core/tests/test_ui_command_toggle_parity.rs`.
- Verify: the parity test fails if the chip's path reports anything different.

### T-015 — GUI `MCP` chip

- Add `Service::McpTools` to `status_bar.rs` with `label() = "MCP"`,
  `title() = "MCP tool search"`, `is_on` reading
  `codemason_config::mcp_tool_search::mode() != Off`, `command()` =
  `UiCommand::McpToolSearch(!on)`, `command_label()` = `/mcpsearch on|off`, and
  `kind()` = `ChipKind::Status { on, caution: false }`; add it to `Service::ALL`
  after `Gcf` so the Details popup order is stable.
- Build the hover text from the mode, the deferred and loaded counts and the
  command (FR-017); nothing else changes, because the chip draw, click ->
  `UiCommand` -> `run_service_command` -> `run_ui_command` -> `request_repaint`
  chain is already generic.
- Verify: `crates/codemason-gui/tests/test_mcp_tool_search_chip.rs` (chip present
  once in Details, selected state follows the mode, click flips it) and add the
  label to `crates/codemason-gui/tests/test_status_bar.rs`.

### T-016 — Context-panel accounting

- Make the Context panel's MCP partition report advertised tokens, the deferred
  count and the tokens not sent, and make the used-token total reflect the
  advertised surface rather than the whole registry (FR-017). Reuse
  `context_items::tool_items` over the resolved surface and
  `estimate_tool_definition_bytes` for the deferred sum; keep the existing
  partition names so the panel and its tests stay comparable.
- Verify: `crates/codemason-app-core/tests/test_context_panel.rs` cases for
  `Off` (no deferred row), `On` (deferred row equals the withheld cost) and one
  revealed tool moving both numbers.

### T-017 — Agent test suite

- Cover the whole agent-side surface: deferral filtering, registry retention,
  cache keying, same-turn dispatch, reveal across requests, ranking and
  determinism at 500 tools (NFR-002), no-match wording, disabled-server
  exclusion, manifest truncation, fail-open, and the 8,000-token 90% saving
  (NFR-001) measured from `estimate_tool_definition_bytes`.
- Add every new file to `crates/codemason-agent/tests/all.rs`.
- Verify: `cargo nextest run -p codemason-agent -E 'test(test_mcp_tool_search_) + test(test_tool_search_)'`.

### T-018 — App-core and GUI test suite

- Command parsing and rejection, persistence and restart, the parity pair, the
  chip's presence/selection/click, and the tooltip contents.
- Add the new files to each crate's `tests/all.rs`.
- Verify: `cargo nextest run -p codemason-app-core -E 'test(test_mcpsearch_)'`
  and `cargo nextest run -p codemason-gui -E 'test(test_mcp_tool_search_)'`.

### T-019 — Documentation

- Configuration reference entry for `mcp_tool_search` and `always_load`,
  `docs/howtos/slashcommands/mcpsearch.md` plus its `INDEX.md` row (following
  `gcf.md`), the MCP section of `README.md`, `QUICKSTART.md`, and a
  `CHANGELOG.md` entry under `### Added`.
- Verify: `scripts/check-doc-links.py` passes.

### T-020 — Manual TESTPLAN pass

- Execute `TESTPLAN.md` cases TC-001..TC-012 against a debug build and record
  the result of each acceptance criterion AC-1..AC-12.

### T-021 — Provider-native deferral spike

- Investigate emitting `defer_loading: true` plus a platform search tool for the
  Anthropic profile only, behind a capability flag, and report whether it beats
  the client-side path. No production code in this task; it produces a written
  recommendation for a follow-up spec (FR-019).

## Risks

- **The reveal/wire mismatch is the sharp edge.** A name the model saw only in a
  search result must be callable immediately, which means the dispatch gate, not
  just the advertised surface, has to consult the revealed set. Getting this
  wrong reads as "the model keeps calling a tool it cannot use", and it will
  only appear in multi-tool turns.
- **Silent over-deferral.** If the deferred computation drops a server by
  accident (a config typo, an unconnected server at startup), the agent looks
  incapable rather than degraded. T-012's fail-open path and the manifest's name
  list are the guard rails; the manual plan checks them explicitly.
- **`auto` on a large window loads everything.** This is the documented Claude
  Code behaviour and it will look like the feature is broken on a 1M-token
  model. The chip tooltip and `/mcpsearch show` must say "auto:10 - fits, nothing
  deferred" rather than leaving the user guessing.
- **Cache accounting drift.** Two caches key on the registry version, which the
  mode does not change. Missing one leaves a session advertising the old surface
  until the next MCP change; T-004 centralises the invalidation.
- **Instruction capture may not exist on every transport.** If the HTTP path
  cannot surface `instructions`, those servers get names only, which is
  acceptable but must be said in the docs rather than discovered.

## Definition of done

- `cargo fmt --check`, `cargo clippy` and `cargo check --workspace` are clean
  with no new warnings.
- `cargo nextest run -p codemason-config -p codemason-agent -p codemason-app-core -p codemason-gui`
  passes, and the existing FR-032 bridge-containment and dynamic-bridge suites
  still pin `mcp_<server>_<tool>` naming unchanged.
- `cargo test --doc` passes for every crate the change touches.
- `scripts/check-security-unwraps.sh`, `scripts/check-silent-errors.sh`,
  `scripts/check-test-env-isolation.sh` and `scripts/check-doc-links.py` pass.
- With two servers and tool search on, the Context panel's MCP token row drops
  by the deferred amount and the model can still call a deferred tool in one
  search round trip.
- `spec_task_update` marks T-001..T-020 completed only after T-020's manual pass
  records every acceptance criterion as met.
