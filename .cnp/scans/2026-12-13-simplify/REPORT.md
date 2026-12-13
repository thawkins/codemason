# cnp-review report

**Incomplete:** nothing blocks, but 433 part(s) were not reviewed. This is not a pass.

Confirmed: 0 critical, 0 high, 0 medium, 12 low, 2 info. Needs validation: 12. Unclear: 1. Known from baseline: 0.

## Not reviewed

- unit U050 simplify: pending
- unit U072 simplify: pending
- unit U051 simplify: pending
- unit U073 simplify: pending
- unit U052 simplify: pending
- unit U029 simplify: pending
- unit U053 simplify: pending
- unit U032 simplify: pending
- unit U037 simplify: pending
- unit U124 simplify: pending
- unit U265 simplify: pending
- unit U046 simplify: pending
- unit U054 simplify: pending
- unit U058 simplify: pending
- unit U062 simplify: pending
- unit U063 simplify: pending
- unit U116 simplify: pending
- unit U125 simplify: pending
- unit U126 simplify: pending
- unit U237 simplify: pending
- unit U291 simplify: pending
- unit U370 simplify: pending
- unit U397 simplify: pending
- unit U399 simplify: pending
- unit U400 simplify: pending
- unit U117 simplify: pending
- unit U140 simplify: pending
- unit U204 simplify: pending
- unit U215 simplify: pending
- unit U225 simplify: pending
- unit U336 simplify: pending
- unit U373 simplify: pending
- unit U025 simplify: pending
- unit U027 simplify: pending
- unit U030 simplify: pending
- unit U034 simplify: pending
- unit U039 simplify: pending
- unit U040 simplify: pending
- unit U044 simplify: pending
- unit U047 simplify: pending
- unit U048 simplify: pending
- unit U057 simplify: pending
- unit U059 simplify: pending
- unit U060 simplify: pending
- unit U064 simplify: pending
- unit U127 simplify: pending
- unit U128 simplify: pending
- unit U228 simplify: pending
- unit U238 simplify: pending
- unit U266 simplify: pending
- unit U270 simplify: pending
- unit U271 simplify: pending
- unit U279 simplify: pending
- unit U305 simplify: pending
- unit U328 simplify: pending
- unit U329 simplify: pending
- unit U360 simplify: pending
- unit U371 simplify: pending
- unit U379 simplify: pending
- unit U420 simplify: pending
- unit U026 simplify: pending
- unit U042 simplify: pending
- unit U061 simplify: pending
- unit U074 simplify: pending
- unit U129 simplify: pending
- unit U186 simplify: pending
- unit U195 simplify: pending
- unit U205 simplify: pending
- unit U206 simplify: pending
- unit U242 simplify: pending
- unit U267 simplify: pending
- unit U357 simplify: pending
- unit U361 simplify: pending
- unit U375 simplify: pending
- unit U376 simplify: pending
- unit U378 simplify: pending
- unit U401 simplify: pending
- unit U408 simplify: pending
- unit U431 simplify: pending
- unit U028 simplify: pending
- unit U031 simplify: pending
- unit U033 simplify: pending
- unit U041 simplify: pending
- unit U055 simplify: pending
- unit U065 simplify: pending
- unit U066 simplify: pending
- unit U070 simplify: pending
- unit U075 simplify: pending
- unit U184 simplify: pending
- unit U196 simplify: pending
- unit U234 simplify: pending
- unit U243 simplify: pending
- unit U268 simplify: pending
- unit U276 simplify: pending
- unit U292 simplify: pending
- unit U304 simplify: pending
- unit U317 simplify: pending
- unit U349 simplify: pending
- unit U362 simplify: pending
- unit U374 simplify: pending

## Confirmed

### F001 Consider: SLASH_COMMANDS table spends 4 lines per entry (357 lines for 89 commands)

`crates/codemason-app-core/src/app/state.rs:952` (low, confidence 75, simplify, introduced, fix: manual)

**What goes wrong:** Behavior identical: SLASH_COMMANDS keeps type, order and contents.

**Evidence:**

- `crates/codemason-app-core/src/app/state.rs:953`: `    SlashCommandDef {
        trigger: "about",
        description: "Show application info, version, and authors",
    },`
- `crates/codemason-app-core/src/app/state.rs:946`: `pub struct SlashCommandDef {`

**Fix:** [~-160 lines] Add `const fn cmd(trigger: &'static str, description: &'static str) -> SlashCommandDef` next to the struct and write each entry as `cmd("about", "Show ..."),`. 56 of 89 fit on one line under rustfmt width 100; the other 33 wrap to 4 lines. Same const, same order, same type.

### F002 Consider: get_command_suggestions is a 280-line match building Vec<String> from repeated .to_string() literals

`crates/codemason-app-core/src/app/slash.rs:962` (low, confidence 75, simplify, introduced, fix: manual)

**What goes wrong:** Behavior identical; rustfmt keeps most arms to one line.

**Evidence:**

- `crates/codemason-app-core/src/app/slash.rs:985`: `            "memory" => {
                // Mirrors the subcommands the '/memory' arm actually handles.
                vec!["show".to_string(), "clear".to_string(), "help".to_string()]
            }`
- `crates/codemason-app-core/src/app/slash.rs:1281`: `let suggestions = self.get_command_suggestions(cmd.trigger);`

**Fix:** [~-170 lines] Make the match return `&'static [&'static str]` (`"memory" => &["show", "clear", "help"],`) and convert once at the end (`.iter().map(|s| (*s).to_string()).collect()`). Keep the four computed arms (tools, research, connectors) as they are by returning an owned Vec from a small enum or handling them before the table. Order of each list must be preserved. Public signature unchanged.

### F003 Consider: spec.rs: update/plan/tasks/feedback/jtbd/impl repeat the invalid-id block and the 'spec not found + list available specs' block

`crates/codemason-app-core/src/app/slash/spec.rs:1635` (low, confidence 75, simplify, introduced, fix: manual)

**What goes wrong:** Lines saved mostly from removing ~25-line closures x5 and ~13-line invalid-id blocks x5.

**Evidence:**

- `crates/codemason-app-core/src/app/slash/spec.rs:1676`: `                        let avail_str = if available.is_empty() {
                            "  (none found)".to_string()
                        } else {
                            available.join("`
- `crates/codemason-app-core/src/app/slash/spec.rs:1647`: `                    "From: /spec update\n\n**Error:** Invalid spec ID \`
- `crates/codemason-app-core/src/app/slash/spec.rs:1733`: `        tokio::spawn(async move {
            if let Err(e) = processor.process_message(&sid, &prompt, &agent, flag).await {`

**Fix:** [~-170 lines] Add (1) `fn spec_id_or_report(&mut self, cmd: &str, spec_id: &str) -> Option<SpecId>` (message text takes `cmd`, identical wording for update/plan/tasks/feedback/jtbd; tasks wraps differently but the string is the same after line-continuation), (2) `async fn read_spec_or_list(mgr, id, spec_id, reject_archived: bool) -> Result<Spec, String>` for the 'Spec `x` not found / Available specs' text (feedback must pass reject_archived=false; impl returns different wrapper text so keep its prefix by mapping the error), (3) optionally `fn spawn_spec_turn(&mut self, sid, prompt, agent, label)` for the 3 identical processor.spawn tails. Diffed the four copies: only the returned tuple and archived guard differ (feedback has no archived guard). Edge case: the archived error text says 'cannot be updated' in plan/tasks too; keep it verbatim.

### F004 Consider: execute_slash_command_inner: 30 arms of 'if self.slash_x(args).is_break() { return; }'

`crates/codemason-app-core/src/app/slash.rs:3638` (low, confidence 75, simplify, introduced, fix: manual)

**What goes wrong:** Behavior identical; early return preserved because the macro expands inline.

**Evidence:**

- `crates/codemason-app-core/src/app/slash.rs:3684`: `            "agent" => {
                if self.slash_agent(args).is_break() {
                    return;
                }
            }`

**Fix:** [~-105 lines] Add a file-local `macro_rules! brk { ($e:expr) => { if $e.is_break() { return; } }; }` and write `"agent" => brk!(self.slash_agent(args)),`. `.await` inside the expr works unchanged. 29 arms go from 5 lines to 1.

### F005 Consider: slash_codeindex: 4 graph-guard arms and 8 'index not active' messages repeated

`crates/codemason-app-core/src/app/slash.rs:8337` (low, confidence 75, simplify, introduced, fix: manual)

**What goes wrong:** Diffed the four arms: only the label and the called method differ.

**Evidence:**

- `crates/codemason-app-core/src/app/slash.rs:8485`: `                    // FR-015: empty-graph guard.
                    if idx.graph_edge_count().unwrap_or(0) == 0 {`
- `crates/codemason-app-core/src/app/slash.rs:8498`: `"[warn] Code index is not active. Enable it first with '/codeindex on'.",`

**Fix:** [~-75 lines] Add `fn codeindex_graph_ready(&mut self, label: &str) -> Option<Arc<CodeIndex>>` that emits the 'not active' or 'empty graph' message plus status `codeindex: {label} (empty graph)` and returns the index only when edges exist. The four arms collapse to `if let Some(idx) = self.codeindex_graph_ready("godnodes") { self.codeindex_godnodes(&idx, n); }`. Keep the emoji variant for the graph build/lang arms.

### F006 Consider: 70 hand-written 14-field Symbol literals across all tree-sitter parsers

`crates/codemason-codeindex/src/parser/gradle.rs:102` (low, confidence 75, simplify, introduced, fix: manual)

**What goes wrong:** Each push is ~16-17 lines of which ~9 are constant (id, file_id: 0, the four position fields, name.clone()).

**Evidence:**

- `crates/codemason-codeindex/src/parser/gradle.rs:114`: `start_line: node.start_position().row as u32 + 1,`
- `crates/codemason-codeindex/src/parser/rust.rs:327`: `ctx.symbols.push(Symbol {`

**Fix:** [~-650 lines] Add `Ctx::push_symbol(&mut self, node: Node, parent_id: Option<i64>, spec: SymbolSpec) -> i64` in parser/ctx.rs (SymbolSpec = name, qualified_name, kind, visibility, signature, doc_comment, body_hash; struct avoids clippy too_many_arguments). It allocs the id, fills file_id 0 and the four position fields from `node`, pushes and returns the id. Each call site drops to ~8 lines. Mechanical; tests in parser tests/ cover symbol output. Risk low-med (70 sites, but a typo changes a position field, so run codeindex tests).

### F007 Consider: Near-identical class/interface/enum extractors per parser

`crates/codemason-codeindex/src/parser/gradle.rs:140` (low, confidence 75, simplify, introduced, fix: manual)

**What goes wrong:** Three (or four) copies of: name-empty guard, qname, hash, push symbol, recurse children with extended scope.

**Evidence:**

- `crates/codemason-codeindex/src/parser/gradle.rs:140`: `fn extract_interface(ctx: &mut Ctx, node: Node, parent_id: Option<i64>, scope: &[String]) {`
- `crates/codemason-codeindex/src/parser/gradle.rs:178`: `fn extract_enum(ctx: &mut Ctx, node: Node, parent_id: Option<i64>, scope: &[String]) {`
- `crates/codemason-codeindex/src/parser/java.rs:131`: `fn extract_interface(ctx: &mut Ctx, node: Node, parent: Option<i64>, scope: &[String]) {`

**Fix:** [~-130 lines, additional to the push_symbol finding] Collapse each trio into one `extract_container(ctx, node, parent, scope, kind, sig)` and keep the per-kind arms in walk() as one-line calls. Confirm each copy against its siblings first (java/typescript differ on signature building and the typescript `exported` flag, which must be threaded through). Do it after push_symbol so the saving is not double counted. Risk low-med.

### F008 Consider: Per-parser one-line wrappers over parser/util.rs helpers

`crates/codemason-codeindex/src/parser/go.rs:378` (low, confidence 75, simplify, introduced, fix: auto)

**What goes wrong:** util.rs was created to dedupe these helpers (ANTIPAT M3.4) but each parser re-wraps it, ~35 wrappers at 5-8 lines including docs/#[inline].

**Evidence:**

- `crates/codemason-codeindex/src/parser/go.rs:394`: `fn hash_node(ctx: &Ctx, node: Node) -> String {
    super::util::node_hash(ctx.source, node)
}`
- `crates/codemason-codeindex/src/parser/go.rs:390`: `fn ext_scope(scope: &[String], name: &str) -> Vec<String> {
    super::util::extend_scope(scope, name)
}`
- `crates/codemason-codeindex/src/parser/go.rs:378`: `fn field_text(ctx: &Ctx, node: Node, field: &str) -> Option<String> {
    super::util::field_text(ctx.source, node, field)
}`

**Fix:** [~-150 lines] Add `Ctx::hash(node)` and `Ctx::field(node, name)` methods in ctx.rs (Ctx already has `text`), import `util::extend_scope` / `first_child_by_kind` / `find_child` directly, and sed the call sites. Keep the per-language build_qname (separator differs). Call-site line counts stay roughly constant. Risk low.

### F009 Consider: store.rs repeats the same row-to-struct closures and row-collect loops

`crates/codemason-codeindex/src/store.rs:1215` (low, confidence 75, simplify, introduced, fix: manual)

**What goes wrong:** Edge tuples are also mapped twice (query_edges_for_symbol, query_all_edges) and the *_typed variants re-map the tuples into GraphEdge twice.

**Evidence:**

- `crates/codemason-codeindex/src/store.rs:1232`: `file_path: row.get(5)?,`
- `crates/codemason-codeindex/src/store.rs:1060`: `source_module: read_source_module(row, owning_file)?,`
- `crates/codemason-codeindex/src/store.rs:917`: `Ok(RawSymbolRow {`
- `crates/codemason-codeindex/src/store.rs:1598`: `for r in rows {`

**Fix:** [~-170 lines] Extract `fn symbol_ref_from_row`, `import_from_row`, `raw_symbol_row`, `raw_file_row`, `edge_from_row` (+ `GraphEdge::try_from` for the typed pair) as private fns passed to query_map, and replace the manual push loops with collect(). Pure refactor, covered by store tests. Also dead-looking (only test callers): query_imports, query_community_members, get_dependents, get_file_deps (~60 more lines if their tests are deleted too; not proven unused, so left out). Risk low.

### F010 Consider: Column-existence probe copy-pasted 17 times in storage migrations

`crates/codemason-storage/src/storage.rs:1028` (low, confidence 75, simplify, introduced, fix: manual)

**What goes wrong:** Each probe is 6-9 lines for a boolean; the ALTER TABLE ... ADD COLUMN guard is likewise repeated.

**Evidence:**

- `crates/codemason-storage/src/storage.rs:1097`: `.prepare_cached("SELECT COUNT(*) FROM pragma_table_info('sessions') WHERE name='pinned'")?`
- `crates/codemason-storage/src/storage.rs:1359`: `"SELECT COUNT(*) FROM pragma_table_info('memories') WHERE name='project_id'",`

**Fix:** [~-90 lines] Add `fn column_exists(conn: &Connection, table: &str, col: &str) -> bool` and `fn add_column_if_missing(conn, table, col, decl) -> Result<bool>`. Keep the existing `unwrap_or(0)` semantics (probe error == missing) so behavior is unchanged; the sessions.format_version site must still set the has_format_version atomic. Verify each of the 17 sites for variant error handling (1746 is a read-path cache, 1034/1177 loop over a table/col list) before replacing. Risk low (migrations run on every open and are covered by migration tests).

### F011 Consider: SessionRow mapped inline four times although session_row_v5 exists

`crates/codemason-storage/src/storage.rs:2165` (low, confidence 75, simplify, introduced, fix: manual)

**What goes wrong:** Edge case: the legacy branch (no format_version column) shifts indexes 6..9 by one; the shared helper must take the has_format_version flag so that branch is preserved.

**Evidence:**

- `crates/codemason-storage/src/storage.rs:2413`: `format_version: row.get(6)?,`
- `crates/codemason-storage/src/storage.rs:2183`: `format_version: if has_format_version { row.get(6)? } else { 1 },`
- `crates/codemason-storage/src/storage.rs:8022`: `progress_json: row.get(7)?,`

**Fix:** [~-70 lines] Add `fn session_row_with(has_format_version: bool) -> impl Fn(&Row) -> rusqlite::Result<SessionRow>` used by get_session/list_sessions, use session_row_v5 in list_archived_sessions, and add `background_task_from_row`. Risk low.

### F012 Consider: delete_memories_by_filter and delete_memories_by_filter_in_scope duplicate the filter builder

`crates/codemason-storage/src/storage.rs:7438` (low, confidence 75, simplify, introduced, fix: manual)

**What goes wrong:** Differences to preserve: unscoped version takes the connection lock before computing the cutoff, scoped computes the cutoff first (no observable effect); both bail with the same message when no criterion is given.

**Evidence:**

- `crates/codemason-storage/src/storage.rs:7288`: `pub fn delete_memories_by_filter(`
- `crates/codemason-storage/src/storage.rs:7438`: `pub fn delete_memories_by_filter_in_scope(`

**Fix:** [~-50 lines] Have the unscoped fn call a shared `delete_memories_matching(scope: Option<&MemoryScope>, ...)`; scoped passes Some(scope). Same SQL and param order, so behavior is unchanged. Risk low.

### F013 Nit: Interleaved blank lines inside stream! macro bodies (rustfmt does not touch macro bodies)

`crates/codemason-llm/src/providers/copilot.rs:434` (info, confidence 75, simplify, introduced, fix: manual)

**Evidence:**

- `crates/codemason-llm/src/providers/copilot.rs:436`: `// SEC-codemason-llm-004 (SECTASKS T-028): fail the stream when a

                // peer dribbles bytes without ever emitting a newline instead`
- `crates/codemason-llm/src/providers/huggingface.rs:530`: `(same double-spaced append_chunk_guarded block, 15 lines + 7-line tool_call key block at 619)`
- `crates/codemason-llm/src/providers/ollama_cloud.rs:510`: `(15 blank lines in the append_chunk_guarded block)`

**Fix:** [~-90 lines] Delete the blank lines between consecutive statements in these runs: copilot.rs (22), huggingface.rs (22), anthropic.rs (15, ~453), ollama_cloud.rs (15, ~510), openai_responses.rs (15, ~425). Zero behavior change; the compact form already exists in ollama.rs:413 and bedrock.rs:593. Detected by a line/blank/line/blank scan; spot-checked copilot, anthropic, ollama_cloud with cat -A.

### F014 Nit: SessionProcessor struct literal copy-pasted in 58 test sites

`crates/codemason-agent/tests/test_loop_error_stop.rs:216` (info, confidence 75, simplify, introduced)

**What goes wrong:** 58 literal sites (2740 lines) across 49 agent test files, 20 more in other crates. Every field line except provider_registry/permission_checker/config/auto_approve is identical, so adding a SessionProcessor field means editing 78 places.

**Evidence:**

- `crates/codemason-agent/tests/test_loop_error_stop.rs:216`: `let processor = SessionProcessor {`
- `crates/codemason-agent/tests/test_tool_repeat_guard.rs:204`: `let processor = SessionProcessor {`
- `crates/codemason-agent/tests/test_loop_checkpoints.rs:216`: `let processor = Arc::new(SessionProcessor {`

**Fix:** [~-2600 lines] Add crates/codemason-agent/tests/support/processor_fixture.rs with build_processor(storage, session_manager, provider_registry, tool_registry, permission_checker, event_bus, config, auto_approve) -> SessionProcessor holding the ~42 field literal once. Copies differ only in: provider registry, permission rules (vec![] vs Allow file:write), config JSON ({} / loop.max_steps 25 / +checkpoint_timeout_secs 100 / Config::default), auto_approve bool, Arc-wrapped result, and a few use stream_config override or a custom tool registry (test_tool_task_abort, test_system_prompt_cache). Pass those as args; keep the rare overrides by mutating the returned struct (fields are pub). Same 44-line literal also in 20 sites in app-core/gui/server tests and src/main.rs; a #[doc(hidden)] SessionProcessor::for_test in codemason-agent would serve them too (est. another -700) but touches src.

## Unclear after second check

### F015 Question: Three source files are compiled by no crate

`crates/codemason-research/src/chapter.rs:1` (info, confidence 75, simplify, pre-existing, fix: manual)

**What goes wrong:** No `mod chapter;` or `mod yolo;` exists in any crate root, so chapter.rs (173), tests/inline/chapter_tests.rs (50) and yolo.rs (31) never compile. The spec marks FR-013 completed.

**Evidence:**

- `crates/codemason-research/src/chapter.rs`: `//! Dissertation chapter partitioning (FR-013, T-016).`
- `crates/codemason-agent/src/yolo.rs`: `//! YOLO mode - bypass all command validation and tool restrictions.`
- `specs/hyperresearch/PLAN.md`: `| T-016 | Implement dissertation chapter partitioning with '--chapter-count' | FR-013 | L | Medium | completed | T-005 |`

**Fix:** [~-254 lines] Delete the three files, or wire chapter.rs in if FR-013 is meant to ship. Author decision.

## Needs validation

### F016 Question: input.rs provider-setup handlers rebuild ProviderSetupStep::EnterKey/SetupRouter field-by-field 17 times

`crates/codemason-app-core/src/input.rs:1947` (low, confidence 50, simplify, introduced, fix: manual)

**What goes wrong:** Estimate is conservative; only the error text differs between the repeated blocks.

**Evidence:**

- `crates/codemason-app-core/src/input.rs:1960`: `                app.provider_setup = Some(ProviderSetupStep::EnterKey {
                    provider_id,
                    provider_name,
                    key_field,
                    endpoint_`

**Fix:** [~-60 lines] Hold the fields in one local struct (or add `fn with_error(self, msg) -> ProviderSetupStep` / `fn redisplay(...)` helpers) so each early-exit is one call. Needs a careful pass because fields are moved into the step; medium risk of borrow churn.

**Blocked on:** Line-by-line comparison of every copy and a compiling build with the helper applied

### F017 Question: Dead pub fns with no callers

`crates/codemason-app-core/src/app/session_ops.rs:3457` (low, confidence 50, simplify, introduced, fix: manual)

**What goes wrong:** Below the 40-line threshold; listed for completeness.

**Evidence:**

- `crates/codemason-app-core/src/app/session_ops.rs:3457`: `    pub fn connector_url_prompt_backspace(&mut self) {`
- `crates/codemason-app-core/src/message_lines.rs:64`: `pub fn tool_call_status_labels(msg: &Message) -> Vec<String> {`

**Fix:** [~-25 lines] Remove connector_url_prompt_backspace, tool_call_status_labels (and note_subagent_completed_for_tests if no test file uses it). Token-count verified only; confirm with a build.

**Blocked on:** Line-by-line comparison of every copy and a compiling build with the helper applied

### F018 Question: Static model catalogs repeat a 20-line ModelInfo literal per model

`crates/codemason-llm/src/providers/bedrock.rs:246` (low, confidence 50, simplify, introduced, fix: manual)

**Evidence:**

- `crates/codemason-llm/src/providers/bedrock.rs:250`: `request_multiplier: None,
            thinking_config: None,`
- `crates/codemason-llm/src/providers/xai.rs:52`: `pub fn xai_default_models(provider_id: &str) -> Vec<ModelInfo> {`
- `crates/codemason-llm/src/providers/huggingface.rs:147`: `pub fn huggingface_default_models() -> Vec<ModelInfo> {`

**Fix:** [~-400 lines] Add one const-friendly constructor/builder in providers/mod.rs (e.g. ModelInfo::catalog(id, provider, name).cost(i,o).window(ctx,max_out).caps(reasoning,vision,tool_use,levels)) that fills streaming:true, request_multiplier:None, thinking_config:None. Rewrite ~30 static literals in bedrock, gemini, xai, huggingface, openai_responses, openai to 4-5 lines each. Pure data move; existing default-model tests (tests/inline/xai.rs, huggingface.rs, bedrock_tests.rs, gemini_tests.rs) guard the values. Avoid a 10-positional-arg fn (clippy too_many_arguments). Keep each fn docblock. Not verified field-by-field: check that every literal has streaming:true before defaulting it.

**Blocked on:** Line-by-line comparison of every copy and a compiling build with the helper applied

### F019 Question: Research CLI create/continue/update repeat session construction and the clarification-retry block

`src/cli.rs:1330` (low, confidence 50, simplify, introduced, fix: manual)

**Evidence:**

- `src/cli.rs:1371`: `Err(codemason_research::ResearchError::NeedsClarification { question }) => {`
- `src/cli.rs:1330`: `let session = codemason_agent::research_adapter::build_research_session(`

**Fix:** [~-140 lines] Extract a local async helper run_with_clarification(session, req, name, title, config, verb, json_events, cancel) that runs, prints the success line, and on NeedsClarification re-prompts and reruns with build_session_config(&req). Extract build_cli_session(...) for the 3 session constructions. Create keeps its PDF/YouTube suffix via a closure or Option<fn>; Continue keeps config.resume=true on the first run only (retry rebuilds config from req without resume today - preserve that). Risk: this worktree is research-list-update-confirm, so Update flow may be mid-change; sequence after that lands. CliObserver is a fn-local struct so the helper must live in the same fn or the struct must be hoisted.

**Blocked on:** Line-by-line comparison of every copy and a compiling build with the helper applied

### F020 Question: OpenAI-style SSE loop hand-rolled in Copilot and HuggingFace instead of using sse::parse_openai_sse_stream

`crates/codemason-llm/src/providers/copilot.rs:339` (low, confidence 50, simplify, introduced, fix: manual)

**Evidence:**

- `crates/codemason-llm/src/providers/sse.rs:96`: `pub(crate) fn parse_openai_sse_stream(`
- `crates/codemason-llm/src/providers/copilot.rs:406`: `let mut acc = ToolCallAccumulator::new(OPENAI_CHAT, "copilot");`
- `crates/codemason-llm/src/providers/huggingface.rs:430`: `let mut acc = ToolCallAccumulator::new(OPENAI_CHAT, "huggingface");`

**Fix:** [~-200 lines, NOT behavior-neutral as-is] Copilot (~160 lines of loop) and HuggingFace (~170) differ from sse.rs: Copilot keys tool deltas with StreamKey::from_frame(index,id) (id fallback) where sse.rs skips index-less frames; Copilot/HF do not emit the 'stream ended without events' error nor the decode-error hint; HF renames tools via strip_tool_prefix. A merge needs 3 new OpenAiSseSpec switches (id-fallback keying, silent-empty-stream, tool-name map). Doing it would change nothing only if all three switches are faithfully added; otherwise Copilot/HF get new Error events. Treat as medium risk; diff confirmed the remaining loop body is line-identical.

**Blocked on:** Line-by-line comparison of every copy and a compiling build with the helper applied

### F021 Question: BedrockAnthropicClient copies the Anthropic Messages SSE loop that anthropic::messages_event_stream already exposes

`crates/codemason-llm/src/providers/bedrock.rs:502` (info, confidence 50, simplify, introduced, fix: manual)

**Evidence:**

- `crates/codemason-llm/src/providers/anthropic.rs:410`: `pub(crate) fn messages_event_stream(`
- `crates/codemason-llm/src/providers/bedrock.rs:545`: `let mut acc = ToolCallAccumulator::new(ANTHROPIC_MESSAGES, "bedrock");`

**Fix:** [~-130 lines, NOT behavior-neutral] Diff vs anthropic.rs shows real differences: Bedrock skips (continue) a frame with a missing block index while Anthropic uses unwrap_or(0); Bedrock keys starts with StreamKey::from_frame (id fallback); Bedrock handles a top-level 'error' key and does not emit the rate-limit event or the mid-stream 'error' arm that returns. Safe only if MessagesStreamLabels grows switches for those; otherwise skip. Listed so the owner knows the 51 shared 6-line windows are drift, not accidental copies.

**Blocked on:** Line-by-line comparison of every copy and a compiling build with the helper applied

### F022 Question: Ollama and Ollama Cloud duplicate the /api/tags response types and discovery fn

`crates/codemason-llm/src/providers/ollama_cloud.rs:58` (info, confidence 50, simplify, introduced, fix: manual)

**Evidence:**

- `crates/codemason-llm/src/providers/ollama_cloud.rs:58`: `async fn discover_models(&self, _api_key: &str) -> Result<Vec<OllamaModelEntry>> {`
- `crates/codemason-llm/src/providers/ollama.rs:106`: `async fn discover_models(&self) -> Result<Vec<OllamaModelEntry>> {`

**Fix:** [~-35 lines] Move OllamaTagsResponse/OllamaModelDetails and a fetch_tags(base_url, timeout, label) fn into the existing ollama_shared.rs (T-307 already centralised estimate_context_window there). Keep OllamaModelEntry per provider (cloud has the extra field) or add the field with serde default to both. format_model_name differs between the two and must stay separate. Below the ~40-line bar once helper lines are counted; low value.

**Blocked on:** Line-by-line comparison of every copy and a compiling build with the helper applied

### F023 Question: Scripted mock LlmClient/Provider/ScriptedReply duplicated in 25 agent test files

`crates/codemason-agent/tests/test_loop_checkpoints.rs:46` (info, confidence 50, simplify, introduced)

**What goes wrong:** Each file re-implements chat() replaying replies and Provider::default_models (a 25-line ModelInfo literal); support/ only has project_fixture.rs and tool_context.rs.

**Evidence:**

- `crates/codemason-agent/tests/test_tool_repeat_guard.rs:37`: `enum ScriptedReply {`
- `crates/codemason-agent/tests/test_tool_repeat_guard.rs:46`: `struct ScriptedProvider {`
- `crates/codemason-agent/tests/test_loop_checkpoints.rs:60`: `struct ScriptedClient {`

**Fix:** [~-1800 lines] Create tests/support/scripted_llm.rs with one ScriptedProvider/ScriptedClient (id 'ollama', model qwen3:latest, call_count, captured requests) and a union ScriptedReply { TextOnly, ToolCall{name,args}, Events(Vec<StreamEvent>), Error, SlowChat... }. ~14 files (verification_gate, tool_repeat_guard, loop_checkpoints, loop_capture, loop_interrupt, loop_restrictions, interim_tool_call_persist, approval_blocks_result, task_suspend_resume, loop_stop_guard, loop_steps_extra, tool_alias_resolution, parallel_gate, unified_dispatch) have the same ~110-155 line block and differ only by variant naming (ToolCall vs ToolCallNamed, Text vs TextOnly) - rename at call sites or add thin constructor fns. Files with extra variants (loop_steps_harness: 7, processor_more_paths: Stall, subagent_interactive_block: AskUserCall, loop_error_stop: ProviderError/SlowChat) keep an Events escape hatch or stay local. Total scripted block ~3500 lines in 25 files; realistic reduction ~1800 net.

**Blocked on:** Line-by-line comparison of every copy and a compiling build with the helper applied

### F024 Question: Research session/web_gatherer tests re-declare tiny fetch/search mocks inside each test

`crates/codemason-research/tests/inline/session_tests.rs:554` (info, confidence 50, simplify, introduced)

**What goes wrong:** ~32 duplicated 10-line fetch_with_limit bodies and ~20 near-identical NoSearch/OkFetch/PageFetch impls in two files (805 + 708 exact-dup 8-line windows).

**Evidence:**

- `crates/codemason-research/tests/inline/session_tests.rs:554`: `struct NoSearch;`
- `crates/codemason-research/tests/inline/session_tests.rs:588`: `async fn fetch_with_limit(`
- `crates/codemason-research/tests/inline/web_gatherer_tests.rs:577`: `struct SlowFetch;`

**Fix:** [~-650 lines] 16 identical fetch_with_limit bodies in session_tests.rs (14 in web_gatherer_tests.rs, 'let mut page = self.fetch(url).await?; if page.body.len() > max_bytes {...truncate_body_to_bytes...}'), plus 26/15 local unit structs (NoSearch x7, OkFetch x9, NoFetch x3, PanicSearch/PanicFetch x3). Add file-level helpers: NoSearch, NoFetch, StaticFetch{title,body,url_echo} whose fetch_with_limit calls one shared truncate fn, and fn page(title, body) -> WebFetchedPage to drop the 6 None fields. Differences to parametrize: page title/body, whether url is echoed, error/slow/panic behavior (those stay local). No test body changes.

**Blocked on:** Line-by-line comparison of every copy and a compiling build with the helper applied

### F025 Question: make_ctx ToolContext builder repeated in 30 tool crate test files

`crates/codemason-tools-core/tests/test_calculator.rs:20` (info, confidence 50, simplify, introduced)

**What goes wrong:** ToolContext literal differs only by session_id/dir/event bus capacity.

**Evidence:**

- `crates/codemason-tools-core/tests/test_calculator.rs:20`: `fn make_ctx() -> ToolContext {`
- `crates/codemason-tools-core/tests/test_bash_reset_tool.rs:18`: `fn make_ctx(session_id: &str) -> ToolContext {`
- `crates/codemason-tools-core/tests/test_read_output_cap.rs:16`: `fn make_ctx(dir: &std::path::Path) -> ToolContext {`

**Fix:** [~-250 lines] Add crates/codemason-tools-core/tests/support/mod.rs (none exists) with make_ctx(session_id, dir) -> ToolContext (6-field literal; EventBus capacity 16 vs 1024 and dir 'target/temp' vs per-test path are the only differences). 12 files in tools-core, 5 extended, 4 vcs, 9 agent (agent already has support/tool_context.rs - reuse). Each copy 10-14 lines becomes a 1-3 line wrapper or direct call. Cross-crate needs a copy per crate or a shared dev-dep.

**Blocked on:** Line-by-line comparison of every copy and a compiling build with the helper applied

### F026 Question: App builder copies in app-core tests duplicate support::make_app_with_storage

`crates/codemason-app-core/tests/test_cron_add_positional.rs:25` (info, confidence 50, simplify, introduced)

**What goes wrong:** support/mod.rs exists but 8-10 files kept private full copies.

**Evidence:**

- `crates/codemason-app-core/tests/test_cron_add_positional.rs:25`: `fn make_app_with_storage(storage: Arc<Storage>) -> App {`
- `crates/codemason-app-core/tests/test_configured_provider_selection.rs:31`: `fn make_app_with_storage(storage: Arc<Storage>) -> App {`
- `crates/codemason-app-core/tests/test_agent_switching.rs:22`: `fn make_app(event_bus: Arc<EventBus>) -> App {`

**Fix:** [~-300 lines, counted partly in the SessionProcessor group] test_cron_add_positional, test_configured_provider_selection, test_session_resume, test_agent_switching, test_active_tasks_reconcile, test_loop_dialog, test_research_clarification, test_rollback_flow, test_router_setup and inline cron_tests/tests_app_tests each rebuild the ~70-line App; support::make_app_with_storage already does the same. Only test_agent_switching (shared EventBus) and test_session_resume (returns SessionManager) need a make_app_with_bus / manager-returning variant added to support. Most of the 26 make_app copies are already 3-line wrappers over support::make_app (set show_log) and are not worth touching.

**Blocked on:** Line-by-line comparison of every copy and a compiling build with the helper applied

### F027 Question: Repeated spec fixture and joined-message extraction inside single test files

`crates/codemason-specs/tests/inline/validate.rs:1` (info, confidence 50, simplify, introduced)

**What goes wrong:** Exact 8-line windows repeat 11x and 10x.

**Evidence:**

- `crates/codemason-app-core/tests/test_slash_commands.rs:1`: `let joined: String = app`

**Fix:** [~-130 lines] validate.rs: 11 copies of 'let id = SpecId::new("testspec")...spec.spec_md = r"---status: draft...' -> local fn spec_with(md). test_slash_commands.rs: 10+6 copies of the 7-line app.session.messages.iter().map(text_content).collect().join("\n") -> fn joined_text(&App). Pure local helpers, no assertion changes.

**Blocked on:** Line-by-line comparison of every copy and a compiling build with the helper applied
