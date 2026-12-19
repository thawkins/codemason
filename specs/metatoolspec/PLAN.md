---
spec_id: metatoolspec
---
# Implementation Plan: Meta-Tools, Lazy Tool Loading and the Tool Table

Each task maps to one or more requirements in [`SPEC.md`](SPEC.md). Manual
verification lives in [`TESTPLAN.md`](TESTPLAN.md).

## Summary

| Item | Value |
|------|-------|
| Spec ID | `metatoolspec` |
| Config section | `tools.lazy_load` (`mode`, `always_load`, `auto_threshold_percent`, `search_results`), default `off`, omitted while default |
| Runtime value | `codemason_config::tools_lazy_load` process-wide mode (mirrors `gcf`'s `RuntimeFlag`) |
| Slash command | `/tools lazy on\|off\|auto[:N]\|show\|help\|refresh` and `/tools list [<filter>]` (a `TOOLS_SUBS` entry - never a second command table) |
| Deferral choke point | `SessionProcessor::turn_tool_definitions` (`crates/codemason-agent/src/session/processor.rs`) |
| Meta-tools | `tool_search` (read-only ranking), `load_tools` (append-only adoption) |
| Ordering rule | Base set (core + meta-tools + pinned bundles), then one contiguous block per load, appended at the end |
| Rebuild points | Session start, `/tools lazy` mode change, `/tools lazy refresh`, `/compact` (the only cache-epoch resets) |
| Prompt surface | Bundle-level deferred manifest section, computed once per epoch, never rewritten by a load |
| `/tools list` view | `ToolTableView` (four columns, bundle sections, status totals) built once per command; GUI table from `codemason_gui::material`, fixed-width text elsewhere |
| Markdown record | Flat `From: /tools` + `Tools (N total):` + `\|`-table, one row per registered tool, unchanged for copy and FR-030 |
| New dependencies | none |

## Tasks

| ID | Title | Requirement | Effort | Priority | Status | Dependencies |
|----|-------|-------------|--------|----------|--------|--------------|
| T-001 | Add `ToolsLazyLoadConfig` (`mode`, `always_load`, threshold, `search_results`) with `core` bundle default | FR-001, FR-015 | S | Critical | completed (2026-12-19T07:35:06Z) | None |
| T-002 | Process-wide lazy mode value, startup sync, and persist-to-source helper | FR-002, FR-012, FR-013 | S | Critical | completed (2026-12-19T07:36:48Z) | T-001 |
| T-003 | Bundle catalogue derived from the registry (families, `mcp:<id>`, `plugin:<id>`, `core`), frozen per epoch | FR-015 | M | Critical | completed (2026-12-19T07:52:13Z) | T-001 |
| T-004 | Session adopted-set state: base set, ordered appends, epoch, per-session store | FR-003, FR-004, FR-008 | L | Critical | completed (2026-12-19T08:07:41Z) | T-003 |
| T-005 | Prefix-invariant guard and the epoch-reset entry points | FR-016, FR-021 | M | Critical | completed (2026-12-19T08:49:40Z) | T-004 |
| T-006 | `tool_search` meta-tool: keyword ranking over the deferred catalogue, no schemas | FR-005 | M | Critical | completed (2026-12-19T08:34:50Z) | T-003 |
| T-007 | `load_tools` meta-tool: validation, bundle expansion, `already loaded` no-op | FR-006, FR-010, FR-019 | M | Critical | completed (2026-12-19T09:17:59Z) | T-004, T-006 |
| T-008 | Assemble the outbound array in `turn_tool_definitions` and extend the definitions cache key | FR-003, FR-008, FR-012 | L | Critical | completed (2026-12-19T09:32:51Z) | T-004, T-005 |
| T-009 | Same-turn dispatch of a loaded tool, and refusal of a never-loaded deferred tool | FR-007, FR-020 | M | Critical | completed (2026-12-19T10:09:54Z) | T-007, T-008 |
| T-010 | Bundle-level deferred manifest in the system prompt, frozen for the epoch | FR-009 | M | High | completed (2026-12-19T10:52:34Z) | T-003, T-008 |
| T-011 | `always_load` pins join the base set | FR-011 | S | High | completed (2026-12-19T11:12:36Z) | T-004, T-008 |
| T-012 | `auto` decision at the session's first request, from the model's context window | FR-013 | M | High | completed (2026-12-19T11:13:52Z) | T-002, T-008 |
| T-013 | Fail-open path with a single warning line | FR-014 | S | High | completed (2026-12-19T11:35:08Z) | T-008 |
| T-014 | Unregistered-tool-mid-epoch policy and the FR-021 guard's permitted-exception path | FR-021, FR-016 | S | Medium | completed (2026-12-19T09:47:14Z) | T-005 |
| T-015 | `/tools lazy` subcommand and its `TOOLS_SUBS` / command-catalogue entry | FR-002 | S | Critical | completed (2026-12-19T10:27:21Z) | T-002, T-005 |
| T-016 | `/tools list` `Model` values (`sent`/`pinned`/`loaded`/`deferred`/`not sent`) and GUI colouring | FR-017 | M | High | completed (2026-12-19T11:43:44Z) | T-004, T-015 |
| T-017 | Context panel and `tool_info` accounting for advertised vs deferred definitions | FR-018, NFR-001 | M | High | completed (2026-12-19T12:16:06Z) | T-008, T-016 |
| T-018 | Agent tests: ordering, byte-identical prefix, epoch guard, dispatch, ranking, fail-open | FR-003-FR-021, NFR-002 | L | High | completed (2026-12-19T11:55:49Z) | T-007, T-009, T-010, T-012, T-014 |
| T-019 | App-core and GUI tests: command, persistence, list statuses, colouring, counts | FR-002, FR-017, FR-018 | M | High | completed (2026-12-19T12:23:23Z) | T-015, T-016, T-017 |
| T-020 | Docs: `SPEC.md` `/tools` row and FR-030 section, tools how-to, README, QUICKSTART, CHANGELOG | NFR-004 | S | Medium | completed (2026-12-19T12:24:54Z) | T-016, T-017 |
| T-021 | Manual TESTPLAN pass over TC-001..TC-020 | All FR | S | Medium | completed (2026-12-19T12:36:11Z) | T-018, T-019, T-020 |
| T-022 | `ToolTableView` model: bundle sections, fixed four columns (Tool, Status, Source, Summary), summary line, totals read from the adopted set | FR-034, FR-035, FR-041 | M | High | completed (2026-12-19T12:30:51Z) | T-016, T-017 |
| T-023 | `/tools list <filter>`: bundle, status-word and name-substring matching, match counts, unmatched argument stays a usage error | FR-036 | M | High | completed (2026-12-19T12:52:09Z) | T-022 |
| T-024 | Summary cell rules: first sentence, one line, 80-character cap, `(no description)` placeholder | FR-038 | S | High | completed (2026-12-19T12:56:59Z) | T-022 |
| T-025 | `TranscriptBlock::ToolList` carrying the view; build it from the report rows instead of the monospace `Notice` lines | FR-037, FR-040 | M | Critical | completed (2026-12-19T13:08:30Z) | T-022 |
| T-026 | GUI table renderer from `material::table` and status chips, one-line rows, hover/expand full description, accesskit names | FR-037, NFR-006 | L | Critical | completed (2026-12-19T13:24:45Z) | T-025 |
| T-027 | Fixed-width plain-text rendering for the headless CLI output, copy-out and `part_lines` | FR-039 | S | Medium | completed (2026-12-19T13:31:25Z) | T-024, T-025 |
| T-028 | Keep the Markdown record flat and FR-030-parsable; build the report once per command | FR-040, NFR-005 | S | High | completed (2026-12-19T13:16:32Z) | T-022 |
| T-029 | Row-virtualised drawing of the table and the frame-budget test | NFR-005 | M | Medium | completed (2026-12-19T13:34:46Z) | T-026 |
| T-030 | App-core and GUI tests: grouping order, section counts, totals, filter forms, truncation, status word + colour, accesskit labels, 157 rows | FR-034-FR-041, NFR-006 | M | High | completed (2026-12-19T13:40:13Z) | T-023, T-024, T-026, T-027, T-028 |
| T-031 | Docs: `/tools` how-to sample output and filter forms, `SPEC.md` command row, CHANGELOG | NFR-004 | S | Medium | completed (2026-12-19T13:43:46Z) | T-030 |

## Task details

### T-001 — Add `ToolsLazyLoadConfig` to `codemason-config`

- New module `crates/codemason-config/src/tools_lazy_load.rs`, shaped like
  `src/gcf.rs`: `LazyLoadMode` (`Off` as `#[default]`, `On`, `Auto`, snake_case
  serde, `Display` as `off`/`on`/`auto`) and
  `ToolsLazyLoadConfig { mode, always_load, auto_threshold_percent, search_results }`
  with `Default` = `Off`, `[]`, `10`, `8`; a `clamp()` holding the threshold in
  0-100 and the result count in 1-20; and `is_default()`.
- Extend `crates/codemason-config/src/tools.rs`: add the field next to
  `expose_alias_names` with `#[serde(default, skip_serializing_if =
  "ToolsLazyLoadConfig::is_default")]`, include it in `ToolsConfig::default()`,
  in `ToolsConfig::merge` (last-wins, no `..` destructure) and in
  `ToolsConfig::is_unspecified`.
- `core` bundle membership lives in the agent crate (T-003), not here; the
  config names bundles only.
- Verify: `cargo check -p codemason-config`; a config file without the section
  deserialises to `Off` and never serialises the key; a malformed `mode` is a
  load error naming `tools.lazy_load.mode`.

### T-002 — Runtime mode, startup sync, persistence

- Add `static TOOLS_LAZY_MODE: AtomicU8` beside `RuntimeFlag` in
  `crates/codemason-config/src/gcf.rs` (or a new `runtime_flags` module) with
  `mode()`, `set_mode(mode)`, `persist_mode(mode) -> anyhow::Result<()>` (via
  `Config::set_source_value(&["tools", "lazy_load", "mode"], json!("on"))` so the
  file the process loaded is the one written) and `sync_from_config(&Config)`.
- Call `sync_from_config` from `sync_runtime_flags` (`crates/codemason-config/src/lib.rs`)
  and confirm `src/main.rs`'s startup path covers it.
- Verify: toggling through the API and re-reading the config file shows the
  section and no other key rewritten.

### T-003 — Bundle catalogue from the registry

- New `crates/codemason-agent/src/tool/lazy_load.rs` (registered in
  `tool/mod.rs`): `pub struct ToolBundle { pub name: String, pub tools: Vec<String> }`
  and `pub struct ToolCatalogue { pub bundles: Vec<ToolBundle> }` built from one
  `ToolRegistry::definitions()` snapshot:
  - family bundles from the leading segment of `Tool::permission_category()`
    (look `permission_category` up from the live registry, not from names - the
    `team_wait` -> `agent:spawn` rule `SPEC.md` §3 records);
  - `mcp:<server-id>` per bridged server, from `Tool::mcp_wrapper_info()` (the
    same authoritative source `/tools list`'s `Source` column uses);
  - `plugin:<plugin-id>` per plugin prefix;
  - `core`, from one `pub const CORE_BUNDLE: &[&str]` (proposed: the core file
    read/write pair, `Edit`, `Bash`, `Glob`, `Grep`, `read`, `list`,
    `AskUserQuestion`; pinned by a test).
- Tools of one bundle are ordered by registry name; bundle order is
  deterministic (families sorted, then `mcp:*`, then `plugin:*`), which is the
  order FR-034's sections use.
- Verify: a unit-level test over the default registry shows every tool in
  exactly one bundle, no empty bundle, and `core` naming only registered tools.

### T-004 — Session adopted set

- New state in the agent crate keyed by session id (an `Arc<RwLock<HashMap<String,
  AdoptedSet>>>` on `SessionProcessor`, beside `active_loop_specs`):
  `pub struct AdoptedSet { pub epoch: u64, pub bundle: String /* reason */,
  pub base: Vec<String>, pub loaded: Vec<Vec<String>>, pub resolved:
  Arc<Vec<ToolDefinition>>, pub catalogue: Arc<ToolCatalogue> }`.
- `base` = core tools + meta-tool names + pinned bundles' tools, resolved by the
  same pipeline as the eager array; `loaded` is one `Vec<String>` per append, in
  load order.
- `impl AdoptedSet { pub fn names(&self) -> Vec<&str>; pub fn append(&mut self,
  bundle: &str, tools: Vec<String>) -> Vec<String> /* newly added only */ }`.
- The resolved `Vec<ToolDefinition>` is the concatenation of `base` then each
  block of `loaded`, filtered and ordered; it is rebuilt only when the set
  changes (not per request), which is what keeps a steady-state turn O(advertised).
- A read-only `ToolListStatus` view (name -> `sent`/`pinned`/`loaded`/`deferred`/
  `not sent`) is what T-016 and T-022 read, so the table and the request cannot
  disagree (FR-041).
- Verify: appending a bundle twice adds nothing the second time and leaves the
  vector untouched.

### T-005 — Prefix guard and epoch resets

- `pub fn reset_epoch(session_id: &str, reason: EpochReason)` on the processor:
  clears `loaded`, rebuilds `base`/`catalogue`, bumps `epoch`, logs one debug
  line naming `reason`.
- `EpochReason`: `SessionStart`, `ModeChanged`, `Refresh`, `Compaction`.
- `append` refuses any input that would remove, reorder or re-encode an already
  resolved entry (a `debug_assert` plus a runtime check for the release build)
  and logs one warning naming the entry, per FR-021.
- Wire `reset_epoch` into session creation, the `/tools lazy` handler,
  `/tools lazy refresh`, and the `/compact` completion path.
- Verify: a test that tries to append a name already earlier in `base` leaves the
  set unchanged and logs the warning.

### T-006 — `tool_search`

- `crates/codemason-agent/src/tool/tool_search.rs`: read-only tool `tool_search`,
  parameters `{ "query": string, "limit"?: integer }`, closed parameter set
  (`tool::param_schema`, FR-004 of `agentssetup`).
- Ranks `catalogue.bundles`' deferred tools (everything registered, not in the
  adopted set, not withheld by the filters) by BM25 over name, bundle and the
  description's first sentence; ties broken by name; returns at most
  `search_results` entries `{ name, bundle, summary, loaded }` with **no**
  parameter schema.
- Registered always (`create_default_registry`), advertised only when lazy mode
  is active and never when `off` (a filter in `turn_tool_definitions`, not in the
  registry).
- Verify: a query for "merge requests" ranks `gitlab_list_mrs`/`github_list_prs`
  above `task_list`, and the JSON result carries no `parameters` key.

### T-007 — `load_tools`

- `crates/codemason-agent/src/tool/load_tools.rs`: parameters
  `{ "tools"?: [string], "bundles"?: [string] }`, closed set, at least one of the
  two required.
- Validation order (FR-010): must be registered; must survive the session's
  filters (forge family via `filter_forge_tools`, agent allowlist, loop tool set,
  sub-agent interactive filter) by the same helper `turn_tool_definitions` uses -
  factor that predicate into one `pub(crate) fn session_may_advertise(name, ...)`
  so the two cannot drift.
- On success: `AdoptedSet::append` the resolved tools, return `{ "loaded": [{name,
  bundle}], "already_loaded": [name], "appended": n }`; on failure: error naming
  the offending entry and the reason, set untouched.
- Access to the session's `AdoptedSet`: through `ToolContext` (the same way team
  tools reach the team store) - never a global lookup by name alone.
- Verify: `load_tools(bundles: ["git"])` appends the git family in name order;
  `load_tools(tools: ["github_list_issues"])` in a GitLab checkout fails naming
  the forge and appends nothing.

### T-008 — Assemble the outbound array in `turn_tool_definitions`

- Insert one stage after the existing filters and `filter_forge_tools`: when the
  session's mode is `Off`, return the eager `Arc` **unchanged** (FR-012 - the
  `Arc` is shared, not copied, so the `off` path allocates nothing).
- When active, return `AdoptedSet::resolved` filtered by the same forge/loop/
  allowlist predicates (filtering happens when the set is built, not per request).
- Extend the `get_cached_tool_definitions` key with the adopted-set fingerprint
  (`epoch`, `base` hash, `loaded` hash) so a load is never served a stale cache
  entry; keep the `expose_alias_names` and alias-table parts of the key.
- The wire byte cache (`codemason_llm::provider::tool_cache`) needs no change; a
  new content fingerprint naturally misses.
- Verify: with mode `off`, the returned `Arc` is pointer-equal to the eager one;
  with mode `on`, the returned array begins with the base set and ends with the
  loaded blocks.

### T-009 — Same-turn dispatch and deferred-call refusal

- Dispatch gate (`processor.rs` around the inbound-name resolution): a name in
  the adopted set dispatches as today; a name in the deferred catalogue but not
  the adopted set is refused with an error result naming the bundle and the
  `load_tools` call (FR-020); a name in neither is the existing unknown-tool
  path.
- Because `turn_tool_definitions` runs per step, a tool appended during step N
  is in the adopted set for step N+1 of the same turn (FR-007).
- Alias spellings resolve through `resolve_inbound_tool_name` first, so a
  deferred tool's alias is refused the same way.
- Verify: a scripted turn that calls `load_tools` then the loaded tool succeeds;
  calling the loaded tool without the load step returns the refusal.

### T-010 — Deferred manifest

- One system-prompt section computed once per epoch (cached beside the
  `system_prompt_cache` entry, keyed by epoch), listing bundles and their tool
  counts only - never individual deferred tool names (FR-009), so a load cannot
  change it.
- Cap at 4,096 characters; an overflow lists the first bundles and a
  `+ N more bundles` line.
- Verify: the system prompt's hash is identical before and after a `load_tools`
  call; the manifest text contains no deferred tool's name.

### T-011 — `always_load` pins

- At epoch reset, expand `tools.lazy_load.always_load` through the catalogue into
  `base` after the core tools, in registry-name order, and mark those names
  `Pinned` for `/tools list` (FR-017, FR-041).
- An unknown bundle name in `always_load` logs one warning at epoch reset and is
  ignored (it must not fail the session).
- Verify: `always_load: ["git"]` makes `git_status` dispatchable on the first
  request of a new session with no `load_tools` call, and `/tools list` shows the
  git rows as `pinned`.

### T-012 — `auto` decision

- At epoch reset, compute the estimated deferred-definition size (bytes/4, the
  Context panel's convention) and the model's context window (the same read the
  compaction logic uses), and choose deferral when the ratio exceeds
  `auto_threshold_percent`; store the choice on the `AdoptedSet` (`deferred:
  bool`) so it cannot flip mid-session (FR-013).
- No resolvable model/context window: choose deferral (the mode's purpose) and
  log one debug line.
- Verify: 157 tools on a 32K-window model defers; with `auto_threshold_percent:
  100` it does not; the decision is unchanged on later turns of a session.

### T-013 — Fail-open

- Wrap the lazy stages of `turn_tool_definitions` so an error returns the eager
  `Arc` and publishes exactly one `Event::AgentNotice`/status line per session
  naming the failure and the fallback (FR-014), deduplicated per epoch.
- Verify: a test that makes the catalogue build fail sends the full registry and
  sees one warning, not a failed turn.

### T-014 — Unregistered tool mid-epoch

- Decide and implement the open question from `SPEC.md`: keep the position, drop
  the definition from the next request, log one warning, and let the FR-021 guard
  treat a registry disappearance as a permitted removal.
- Verify: deregistering a loaded tool (an MCP server disconnecting) leaves the
  rest of the array in place; the next request omits only that entry.

### T-015 — `/tools lazy`

- Add `lazy` to `command_catalog::TOOLS_SUBS` (FR-033: nowhere else), extend
  `slash_tools` with the `lazy` arm: `on`, `off`, `auto`, `auto:N`, `show`,
  `help`, `refresh`; persist via T-002; reset the epoch (T-005); set `app.status`
  to `"tools lazy"` / `"tools lazy help"` / `"tools lazy error"`.
- Unknown argument: print the usage line naming the accepted forms derived from
  `TOOLS_SUBS`, change nothing.
- Verify: `/tools lazy on` writes the config source and `/tools lazy show`
  reports the mode; `/tools lazy nonsense` changes nothing.

### T-016 — `/tools list` model statuses

- `render_tool_list` (`crates/codemason-app-core/src/app/models.rs`) takes the
  session's adopted-set view (T-004) and writes `Model` as `sent`, `pinned`,
  `loaded`, `deferred` or `not sent` (withheld by a filter) as FR-017 defines;
  with mode `off` it keeps today's `sent`/`not sent` output unchanged.
- Carry the bundle name and the status on each report row (`ToolListRow` gains
  `bundle: Option<String>` and a `status` parsed from the `Model` cell) so T-022
  builds the view from the record's rows without a second registry read (FR-040).
- Status colour mapping used from here on: `not sent` -> `ThemeColor::Error`,
  `deferred` -> `ThemeColor::Warning`, `pinned`/`loaded` -> `ThemeColor::Muted`,
  `sent` -> default (FR-037).
- Keep the `/tools list` row count and the `Tools (N total):` header unchanged
  (`test_fr030_surface_agreement.rs` must pass untouched).
- Verify: the statuses match `AdoptedSet` for a session with one pinned and one
  loaded bundle; the header still parses to 157.

### T-017 — Accounting

- Context panel's tool partition and the tool token estimate count only the
  advertised definitions and report the deferred count and its estimated tokens
  beside it; `tool_info` adds `advertised` and `deferred` counts to its metadata
  without changing its existing fields.
- Both read `AdoptedSet` (one source), never recompute membership.
- Verify: the counts equal `AdoptedSet::names().len()` and
  `catalogue.len() - advertised` on a session with one loaded bundle.

### T-018 — Agent tests

- Byte-level: `off` request array identical to the eager array; a load appends a
  suffix and never changes the prefix; a second load's prefix equals the first's
  whole array; the system prompt hashes identically across a load.
- Behaviour: `tool_search` ranking and no-schema result; `load_tools` validation,
  bundle expansion and `already loaded`; same-turn dispatch; deferred-call
  refusal; epoch reset rebuilds; the FR-021 guard refuses a reordering; fail-open
  sends the eager array with one warning.
- Each assertion is red-proved by disabling the change it pins.

### T-019 — App-core and GUI tests

- `/tools lazy` forms, persistence to the config source, `app.status`, usage
  errors; `/tools list` statuses with mode `off` and `on` (all 157 rows still
  present); Context panel and `tool_info` counts.

### T-020 — Documentation (lazy-load half)

- `SPEC.md`: the `/tools` row in the command table and the FR-030 section
  (status wording), `docs/howtos/slashcommands/tools.md` (the `lazy` subcommand
  and the status words), a `docs/howtos/` configuration note for
  `tools.lazy_load`, `README.md`, `QUICKSTART.md`, `CHANGELOG.md`.

### T-021 — Manual test pass

- Walk `TESTPLAN.md` TC-001..TC-020 against a debug build and record any
  divergence as a defect against the matching FR.

### T-022 — `ToolTableView`: the grouped, fixed-column model

- New `crates/codemason-app-core/src/tool_list_view.rs` (exported from
  `lib.rs`): `pub struct ToolTableView { pub total: usize, pub counts:
  StatusCounts, pub sections: Vec<ToolSection>, pub filter: Option<String> }`
  with `ToolSection { name: String, rows: Vec<ToolRow> }` and
  `ToolRow { name, status: ToolStatus, source: String, summary: String,
  description: String }`; `ToolStatus` is `Sent | Pinned | Loaded | Deferred |
  NotSent` with `label()` (`sent`, `pinned`, `loaded`, `deferred`, `not sent`)
  and `theme_color()` (the T-016 mapping).
- `pub fn build(rows: &[ToolListRow]) -> ToolTableView` groups the rows by the
  `bundle` each report row carries (T-016), orders sections `core`, families
  alphabetical, then `mcp:*`, then `plugin:*`, and orders rows by name inside a
  section (FR-034). A row with no bundle falls into the section its `source`
  implies (`mcp:<id>`, `plugin:<id>`) and otherwise `other`, so nothing is lost.
- The summary line (FR-035) is one formatted line built from `total` and
  `counts` - `157 tools - 12 sent, 3 pinned, 4 loaded, 130 deferred, 8 not
  sent` - omitting zero counts; it never begins with `Tools (`.
- `StatusCounts` comes from the same rows as the sections (one pass), never a
  second derivation - FR-041's equality is by construction.
- Verify: a table over the default registry has no empty section, every row in
  exactly one section, `counts` summing to `total`, and the section order holds.

### T-023 — `/tools list <filter>`

- Extend the `["list"] | ["show"]` arm of `slash_tools` to take one optional
  argument; document the `<filter>` argument in the `/tools` help page and the
  `commands_info` description, keeping `command_catalog::TOOLS_SUBS` the single
  source of the forms (FR-033).
- `ToolTableView::filtered(&self, filter: &str) -> Option<ToolTableView>` matches
  a bundle name (exact, case-insensitive, e.g. `git`, `mcp:files`), a status
  word (exact phrase, e.g. `deferred`, `not sent`), or a case-insensitive
  substring of a tool name (e.g. `log`); empty sections are dropped and the
  sections of FR-034 are kept for what matched.
- An argument matching nothing returns `None`, so the caller sets
  `app.status = "tools error"` and prints the existing usage line, changing
  nothing - `/tools list extra` keeps `test_slash_tools::tools_too_many_args_shows_usage`
  green.
- The summary line gains `Showing {matched} of {total} tools - ...` when a
  filter is present.
- Verify: `/tools list git` lists the git family, `/tools list deferred` lists
  the deferred rows, `/tools list log` matches by substring, `/tools list extra`
  is a usage error.

### T-024 — Summary cell rules

- `pub fn summary_cell(description: &str) -> String` (in `tool_list_view.rs`):
  collapse newline, tab and `|` to a single space, take the first sentence (up
  to the first `.`, `!` or `?`), trim, cut at 80 characters with a trailing `…`,
  and return `(no description)` when the result is empty (FR-038).
- Unit cases in the same file's test: a one-line description unchanged, a
  multi-sentence one cut to the first sentence, a 400-character one cut at 80
  with `…`, a value with embedded newline/tab/`|` collapsed to spaces, `""` and
  a whitespace-only string as `(no description)`.

### T-025 — `TranscriptBlock::ToolList`

- Add `TranscriptBlock::ToolList(Box<ToolTableView>)` (boxed to keep the enum
  small) beside `Notice` in `crates/codemason-app-core/src/message_blocks.rs`,
  with `plain_text()` rendering the FR-039 fixed-width text and the exhaustive
  matches in `activity.rs` (never folded) and the GUI message panel updated.
- `part_block` builds the block where `split_tool_list` currently returns a
  `Notice` of monospace lines, from the same rows; `tool_list_lines` goes away
  with it. The message text is unchanged (FR-040).
- `split_tool_list` keeps parsing the record (`From: /tools`, `Tools (N total):`,
  the `|`-table) and now also accepts the optional summary line before the table
  (FR-035) without treating it as a row.
- Verify: `message_to_blocks` on a `/tools list` message yields exactly one
  `ToolList` block whose rows equal `split_tool_list`'s rows and whose sections
  and counts match FR-034/FR-035.

### T-026 — GUI table renderer

- In `crates/codemason-gui/src/panels/messages.rs`, a `tool_list_ui` drawn from
  `codemason_gui::material::table` (a header row per section reading
  `<bundle> - <n> tools`, `material::chip` for the Status cell, `Palette::m3`
  roles), one line per row; the Summary cell shows the ellipsised text and the
  full description opens on hover or by expanding the row in place (the row's
  click toggles it) (FR-037).
- The chip carries the status **word** from `ToolStatus::label()` and the colour
  from `theme_color()`, so colour is never the only signal (NFR-006).
- Publish the accesskit name `<tool>: <status>` on each row (the pattern the
  tool-call rows already use).
- The summary line of T-022 is drawn above the sections in the block.
- Verify: a GUI test asserts the Status chips carry the words, the row count is
  157, each section header states its count, and no row's height exceeds one
  text line.

### T-027 — Plain-text rendering

- `ToolTableView::to_text(width: usize) -> String` pads each column to its
  widest cell (Tool and Status capped, Summary at the FR-038 cap), prints the
  summary line, one header line per section (`git - 19 tools`), one line per
  row, and never wraps (FR-039).
- Used as the block's `plain_text()` and as the `part_lines` rendering of the
  `/tools list` message, so the headless CLI and copy-out print the same table.
- Verify: no line is wider than the sum of the column caps, and the section
  headers and row order match FR-034.

### T-028 — Record and build contract

- `render_tool_list` keeps writing the flat `From: /tools` + `Tools (N total):`
  + `|`-table record (no section rows inside the table, the `Model` column
  carries the status word) and inserts the FR-035 summary line between the
  header and the table; it builds the `ToolTableView` beside it from those rows
  so the GUI has both from one pass (NFR-005's "one build per command").
- Verify: `test_fr030_surface_agreement` and `test_slash_tools` pass untouched
  (the `Tools (N total):` line is still the first line starting with `Tools (`
  and still carries one number); the GUI block's rows equal the record's rows.

### T-029 — Virtualised drawing

- Draw the table inside a row-virtualised scroll area (`ScrollArea::show_rows`
  or the `material::table` equivalent) keyed by the section/row layout, so only
  the visible rows are laid out each frame (NFR-005).
- Verify: a GUI test with 157 rows records the laid-out row count from a
  counter and asserts it is at most `visible rows + 2`.

### T-030 — Tests for the table view

- App-core: grouping order (`core`, families alphabetical, `mcp:*`,
  `plugin:*`), section counts, the summary line's numbers, every filter form
  (`git`, `deferred`, `not sent`, `log`, unknown), the `(no description)` / bar /
  tab / 80-character `…` summary cases, one row per registered tool (157) in
  every mode, `ToolList` block rows equal the record rows, and a narrow width
  producing no wrapped `to_text` line.
- GUI: Material table drawn, chips carry the status word, colour mapping
  (`deferred` warning, `not sent` error, `pinned`/`loaded` muted, `sent`
  default), accesskit names, row height ≤ 1 line, virtualised row count, full
  description reachable from the row.
- Each assertion red-proved by disabling the change it pins.

### T-031 — Documentation (table-view half)

- `docs/howtos/slashcommands/tools.md`: the new sample output (summary line,
  sections, four columns), the `<filter>` argument and its forms, and that the
  record stays the same Markdown table; `SPEC.md`'s `/tools` row in the command
  table; `CHANGELOG.md` entry for the readable table view.
