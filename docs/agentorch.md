# codemason — Agent Loop & Orchestrator Internals

This document is a component-by-component map of codemason's **agent loop** (the
`SessionProcessor` that drives a single user message through LLM streaming and
tool execution) and the **orchestrator** (the multi-agent coordination layer).
Every entry names the file and the symbol where the component lives, so you can
find the code with `codeindex_search` or `grep -n`. Line numbers are left out on
purpose: they drift with every edit.

All paths are relative to `crates/codemason-agent/src/` unless stated otherwise.

---

## 1. Architecture at a glance

```
User message
   │
   ▼
SessionProcessor::process_user_message        (session/processor.rs)
   ├─ 1. persist user message                  (store_turn_user_message)
   ├─ 2. prepare_client                        (session/loop_steps.rs)
   ├─ 3. collect_turn_prompt + render          (session/loop_steps.rs)
   ├─ 4. build_turn_chat_messages              (session/loop_steps.rs)
   │
   ▼  main loop  (run_loop_step, session/processor.rs)
   ├─ compaction trigger check                 (maybe_compact_before_send)
   ├─ call_llm_step   ──► StreamBuffer ──► events      (session/loop_steps.rs)
   ├─ no tool calls: finish or nudge           (finish_text_only_step)
   ├─ tool dispatch (one tokio task per call)  (run_tool_phase)
   ├─ background task / shell injection        (inject_background_and_save)
   └─ interim save                             (save_interim_assistant)
   │
   ▼
finalize / run-cost summary / MessageEnd       (finish_turn, publish_turn_end)
```

The **orchestrator** module (`orchestrator/*`) is a parallel, higher-level
abstraction used for multi-agent job coordination — it is *not* the loop that
`SessionProcessor` runs. See §8.

---

## 2. The SessionProcessor struct

`SessionProcessor` holds every shared dependency the loop needs. It lives in
`session/processor.rs` and is the single struct that drives an agent turn.

Key fields:

| Field | Purpose |
| ----- | ------- |
| `session_manager` | session CRUD + persistence |
| `provider_registry` | LLM provider lookup |
| `tool_registry` | registered tools |
| `permission_checker` | allow/deny/ask policy gate |
| `event_bus` | tokio broadcast of all lifecycle events |
| `agent_manager` | sub-agent spawning (`OnceLock`) |
| `team_managers` | team/teammate coordination, one runtime per team name (`TeamManagers`) |
| `mcp_client` | dynamic MCP tools (`OnceLock`) |
| `code_index` | codebase search (`OnceLock`) |
| `bg_service` | background shell tasks (`OnceLock`) |
| `active_spec` | active spec id for prompt injection |
| `spec_manager` | spec CRUD (`OnceLock`) |
| `cached_tool_definitions` | tool defs cache, reused across steps |
| `cached_tool_names` | tool-name list primed with the defs cache (PERF-003) |
| `cached_tool_definition_bytes` | serialised size cache (PERF-014) |
| `stream_config` | timeouts / retries / backoff |
| `auto_approve` | `--yes` YOLO-style flag |
| `system_prompt_cache` | prompt component cache, shared across turns |
| `read_timestamps` | stale-file edit detection |
| `cached_config` | mtime-keyed config cache (P-2) |
| `skill_body_cache` | per-session skill body cache |

Tool-definition caching is managed by these methods in `session/processor.rs`:

- `set_mcp_client` (registers MCP tools, invalidates cache)
- `invalidate_tool_cache`
- `get_cached_tool_definitions` (also primes names + bytes)
- `get_cached_tool_definition_bytes`

Config resolution, in the same file:

- `system_prompt_cache`
- `invalidate_config_cache`
- `load_config_cached` (mtime-keyed `CachedConfig`)
- `load_config_for` (the config of a session's own directory; what a turn uses)

---

## 3. Storage bridging

SQLite work in the loop is kept off the async runtime where it can be.
`storage_op` spawns a blocking thread:

- `SessionProcessor::storage_op` — `session/processor.rs`
  (`tokio::task::spawn_blocking`)

The loop's message reads and writes route through this helper (e.g.
`get_messages`, `create_message`, `update_message`). `prepare_client` is an
exception: it reads the session row (`get_session`) and calls
`has_assistant_messages` directly.

---

## 4. The agent loop — step by step

`process_user_message` (`session/processor.rs`) is the orchestrator entry point.
It delegates to the extracted steps in `session/loop_steps.rs` and to the
per-step methods in `session/processor.rs`.

### 4.1 Persist user message (`store_turn_user_message`)

The incoming `Message` is written via `storage_op(s.create_message)`, then
`Event::MessageStart` is published.

### 4.2 Run-cost meter (`cost/meter.rs`)

Once `prepare_client` (§4.3) has returned, the turn's client is wrapped in a
`TurnMeter`, which records and prices every request that goes through it: the
steps of the conversation, compactions, goal checks and security checks. Each
request is published as `Event::RequestCosted` when it ends. `RunCost`
(`session/processor.rs`) adds them up (`RunCostSummary` in `cost/mod.rs`),
publishes `Event::RunCostSummary` at the end, and stores the turn with its parts
(`RunCostSummaryRow`, FR-018). A turn that fails or is aborted is stored but
publishes no summary.

### 4.3 prepare_client (`session/loop_steps.rs`)

Resolves everything needed to talk to the model:

1. Resolve working dir
2. Load that directory's config once (cached) — `load_config_for`
3. Resolve model ref
4. Resolve provider
5. Resolve API key — `resolve_api_key`
6. Provider-specific base URL (copilot / generic_openai / azure_foundry /
   openai_account / azure_resource)
7. Reuse the cached `LlmClient` (`llm_client_cache`) or create one with provider
   options
8. Resolve team context (5s TTL cache)
9. Parse hook configs, merge in plugin hooks, and fire `OnSessionStart` on the
   first message

Returns a `TurnClient` holding the model ref, client, config, hook configs,
working dir, team context, tool alias table and tool registry.

### 4.4 collect_turn_prompt (`session/loop_steps.rs`)

Collects the per-turn system prompt from:

- skill registry (`skill_registry`)
- git status / README / AGENTS.md / file tree (`collect_prompt_context`); a
  sub-agent gets neither the README nor the file tree
- memory section via `spawn_blocking` (`build_memory_prompt_section`)
- durable initiatives section (`build_initiatives_prompt_section`)
- base prompt via `build_system_prompt_with_storage_and_memory_and_config`
- tool reference (compact for lead and subagent alike), from the tool
  definitions in `SystemPromptCache`
- question-tool usage guidance (not for a subagent)
- codeindex guidance (active/disabled, cached)
- tool-calling directive `TOOL_CALLING_GUIDANCE` (`session/prompt_builders.rs`)
- team-lead task-distribution rules or teammate workflow
- active spec section (read from disk every turn, not cached)

Returns a `TurnPrompt`; `TurnPrompt::render` turns it into an `Arc<str>`
(PERF-006), leaving out the MCP tools a step had to drop to fit the request. The
codeindex and tool-reference builders live in `session/prompt_builders.rs`.

### 4.5 build_turn_chat_messages (`session/loop_steps.rs`)

1. Load persisted history via `storage_op(get_messages)`
2. Resolve the model's context window — `resolve_context_window` (provider
   catalogue, then the discovered-model cache, then 128k, which is what the
   virtual router gets)
3. Convert history → `ChatMessage`s via `history_to_chat_messages`
   (`session/history.rs`), cached by history version in `SessionState`
   (`session/cache.rs`)

Returns `(chat_messages, last_reported_input_tokens, context_window,
reported_anchor_estimate)`.

### 4.6 The main loop (`run_loop_step` in `session/processor.rs`)

The loop body per iteration:

1. **Increment step** — `advance_step` (`event_bus.set_step`); stop when
   `step > max_steps` or the cancel flag is set. `run_step_gates` runs before it
   (goal-loop stop, interrupt, suspension and budget checks).
2. **Pre-send compaction check** — `maybe_compact_before_send` (see §5).
3. **Publish `ToolsSent`** on step 1 only (PERF-004) — `publish_tools_sent`,
   after `fit_tools_for_step` has settled the tools this step sends.
4. **call_llm_step** — through `run_llm_exchange` (see §4.7).
5. **Collect response parts** (reasoning + text) — `collect_response_parts`.
6. **No tool calls** — `finish_text_only_step` (see §4.9).
7. **Tool dispatch** — `run_tool_phase` (see §4.10).
8. **Background task / shell injection** — `inject_background_and_save` (see
   §4.11).
9. **Interim save** — `save_interim_assistant` (skipped when no part was added,
   see §4.12).

### 4.7 call_llm_step (`session/loop_steps.rs`)

The largest single step. With `max_retries` + linear backoff:

1. Retry loop with backoff sleep
2. Build `ChatRequest` (sharing history by `Arc` refcount, PERF-006)
3. Publish `Event::RequestStarted`
4. Call `client.chat`; on failure, `handle_chat_failure` classifies the error:
   - token overflow → **emergency compaction** (`emergency_compact`) then retry,
     once per turn
   - transient → backoff retry
   - permanent, or no retry left → fire `OnError` hook, bail
5. Stream events through a read loop whose every `stream.next()` is bounded by a
   stall timeout:
   - `TextDelta` / `ReasoningDelta` → buffered via `StreamBuffer`
     (`session/stream_buffer.rs`), flushed to the bus
   - `ToolCallStart` / `ToolCallDelta` / `ToolCallEnd` → accumulated into
     `PendingToolCall`s
   - `Usage` → recorded + `Event::TokenUsage`
   - `Error` → `handle_stream_error`: emergency overflow / retry / keep the
     partial output / fatal
   - `RateLimit` → `Event::QuotaUpdate`
6. Settle the finish reason (`settle_finish_reason`), which can send the request
   once more after a truncated reply, and recover tool calls the model wrote as
   text (`recover_narrated_tool_calls`).
7. Return `LlmStepResult` with text/reasoning/tool-call buffers and token counts.

### 4.8 Stream buffering & stall detection (`session/stream_buffer.rs`)

- `StreamBuffer` coalesces small deltas; flush on `256` bytes
  (`STREAM_BUFFER_SIZE_THRESHOLD`) or `50` ms (`STREAM_BUFFER_FLUSH_MS`).
- `stall_pattern_set()` — a `OnceLock<RegexSet>` of Ollama "planning" phrases.
  The loop no longer calls it; a stalled turn is detected by `is_stalled_turn`
  (`session/stall_guard.rs`, see §4.9).

### 4.9 finish_text_only_step (`session/processor.rs`)

When the LLM returned no tool calls, the checks run in this order. Each one that
applies continues the loop with another step; if none does, the loop ends:

1. A user message is waiting in this sub-agent's inbox: keep the answer and
   continue, so the next step reads the message.
2. Sub-agent narration: after tool work, a reply under
   `SUBAGENT_NARRATION_BYTE_LIMIT` that does not look like a report gets
   `SUBAGENT_SUMMARY_NUDGE`, once per turn (`inject_subagent_summary_nudge`).
3. Primary-agent stall: `is_stalled_turn` (`session/stall_guard.rs`) is true when
   a reply after tool work is empty, was truncated, or is a short note announcing
   a next step. `inject_stall_nudge` then appends the reply and `STALL_NUDGE` to
   `chat_messages`, at most `MAX_CONSECUTIVE_STALL_NUDGES` times in a row and
   `MAX_STALL_NUDGES_PER_TURN` times per turn.
4. Goal-loop verification: `run_verification_gate` runs the loop's verification
   command, if it has one. A failure is appended as an observation and the loop
   continues; a pass, or a failure with no budget left, ends it.
5. The goal loop, if any, is terminated as `GoalAchieved`, then the
   `OnSessionEnd` hooks run (`run_stop_hooks`). Findings they return are fed back
   to the model at most `MAX_STOP_CONTINUATIONS` times per turn.

It returns `StepExit::Continue` or `StepExit::Break`.

### 4.10 Tool dispatch (`run_tool_phase` in `session/processor.rs`)

- Build a single `ToolContext` per step and clone it per call (PERF-008/009).
- `resolve_tool_call` (`session/dispatch.rs`) decodes the arguments, looks the
  tool up and validates the schema. A refused call is answered without running.
- Each remaining tool call is `tokio::spawn`ed and runs
  `ToolDispatchPipeline::run` (`session/dispatch.rs`) under a watchdog
  (`run_under_tool_watchdog`):
  1. Publish `ToolCallStart`, then apply the goal-loop, plan-approval and
     interactive-tool restrictions
  2. Run **pre-tool-use hooks** (`run_pre_tool_use_hooks_decoded` in
     `hooks/mod.rs`), then the agent's own deny rules, the repeat guard
     (`check_tool_repeat_guard`) and the optional security analyzer
  3. Permission gate via `check_permission_with_prompt`
     (`session/permissions.rs`), called from `dispatch_tool_with_permissions`
     (`session/processor.rs`); bash sub-commands split and checked individually
  4. Prepare the execution backend, then acquire a tool permit
     (`acquire_tool_permit` in `codemason_types::resource`) —
     `dispatch_tool_leaf`
  5. Execute the tool on that backend
  6. Run **post-tool-use hooks** (`run_post_tool_use_hooks_decoded` in
     `hooks/mod.rs`)
  7. Publish `ToolCallEnd` + `ToolResult`
  8. Feed `ExtractionEngine` for memory candidates
- **Parallel vs serial**: when `experimental.parallel_tool_calls` is set (off by
  default) and the provider's wire profile supports parallel calls, the futures
  are `join_all`ed; otherwise each call is awaited before the next one starts.
  Results are applied in the provider's order either way.
- Publish a single `ToolCallBatch` (PERF-015).
- Agent switch / task complete / a watchdog timeout break the loop.
- Append assistant + tool-result `ChatMessage`s to history.

### 4.11 Background task / shell injection

- Sub-agent completions drained from `AgentManager` and injected as a user
  `ContentPart::Text` — `inject_background_task_results`.
- Background shell task completions drained from `bg_service` —
  `inject_background_shell_results`.

### 4.12 Interim save (`save_interim_assistant`)

Compares the number of assistant parts with the count at the last save and only
writes when it changed (M-008), avoiding redundant SQLite updates every step.
The write skips the full-text index (`update_message_parts_skip_fts`); the final
save re-syncs it.

### 4.13 Finalize

`finish_turn` (`session/processor.rs`):

- Final save (moving the message into the closure, PERF-020)
- Publish the run-cost summary (§4.2)
- Publish `MessageEnd` with the last recorded finish reason
  (`FinishReason::Stop` when there is none) — `publish_turn_end`

The `OnSessionEnd` hook does not fire here; it already ran in
`finish_text_only_step` (§4.9).

---

## 5. Compaction

The compaction pipeline replaces the old Headroom compression module. Module
root: `compaction/mod.rs`.

| Component | Location | Purpose |
| --------- | -------- | ------- |
| Estimator + trigger | `compaction/estimator.rs` | local token estimate + decide whether to compact |
| Prompt builder | `compaction/prompt.rs` | Markdown summarisation template |
| Serialiser | `compaction/serializer.rs` | flatten history → transcript |
| Runner | `compaction/runner.rs` | select tail, call LLM, build replacement |
| Converters | `compaction/convert.rs` | `ChatMessage` ↔ `Message` |

### 5.1 Estimator (`compaction/estimator.rs`)

- `estimate_text_tokens` (chars ÷ 4, OpenCode-compatible)
- `estimate_message_tokens`
- `estimate_tool_tokens`
- `estimate_request_tokens`
- `estimate_chat_request_tokens`
- `RequestTokenTracker` (the incremental form of `estimate_request_tokens` the
  loop uses)
- `anchored_request_tokens` (provider-reported input plus the growth since that
  request)
- `effective_request_tokens` (prefer provider-reported input)
- `compaction_threshold` (percentage or buffer model)
- `evaluate_trigger` → returns `TriggerDecision`
- constants: `CHARS_PER_TOKEN`, `MESSAGE_OVERHEAD_TOKENS`,
  `IMAGE_TOKEN_ESTIMATE`

### 5.2 Runner (`compaction/runner.rs`)

- `select` (choose verbatim recent tail within `keep_tokens`, always keep last
  message) → `SelectedSplit`
- `summarize_via_client` (heartbeat + stall and overall timeouts)
- `build_summary_request`
- `build_compaction_message`
- `compact` → `CompactionOutcome`:
  1. select tail
  2. nothing-to-summarise guard
  3. build prompt + overflow guard
  4. publish `CompressionStarted` + call LLM
  5. build `[compaction_msg, ...recent]`
  6. publish `CompressionFinished` with token stats
- `emergency_compact` (replaces `chat_messages` in place for the overflow path)
- `compacted_stored_history` (the stored history after a pre-send compaction)
- `cap_head_transcript`
- `MAX_COMPACTION_PROMPT_CHARS`, `SUMMARY_HEARTBEAT_SECS`

### 5.3 Serialiser (`compaction/serializer.rs`)

- `serialize_messages`
- `serialize_message`
- `truncate`
- `TOOL_OUTPUT_MAX_CHARS`

### 5.4 Converters (`compaction/convert.rs`)

- `chat_messages_to_messages`
- `messages_to_chat_messages`

### 5.5 Where compaction is invoked from the loop

- **Pre-send** (checked per iteration when `compaction.auto` is on):
  `maybe_compact_before_send` (`session/processor.rs`) →
  `RequestTokenTracker::estimate` → `anchored_request_tokens` →
  `evaluate_trigger` → `run_pre_send_compaction` → `compact(...)`; then
  `store_pre_send_compaction` replaces the stored history with the compacted
  form.
- **Emergency overflow** (request failure): `handle_chat_failure`
  (`session/loop_steps.rs`)
- **Emergency overflow** (stream error, before any output): `handle_stream_error`
  (`session/loop_steps.rs`)
- Both go through `emergency_overflow_compact`, which calls `emergency_compact`
  (`compaction/runner.rs`) with `reason = "overflow"`.

---

## 6. Event bus

The event bus is a tokio `broadcast` channel over the `Event` enum with
per-session step and tool-call counters.

| Item | Location |
| ---- | -------- |
| Re-export | `event/mod.rs` |
| `EventBus` struct | `crates/codemason-types/src/event/mod.rs` |
| `EventBus::new` | same file |
| `set_step` / `current_step` | same file |
| `subscribe` | same file |
| `publish` | same file |

Key events the loop emits: `MessageStart`, `ToolsSent`, `RequestStarted`,
`TextDelta`, `ReasoningDelta`, `TokenUsage`, `ModelResponse`, `ToolCallStart`,
`ToolCallArgs`, `ToolCallEnd`, `ToolResult`, `ToolCallBatch`, `AgentNotice`,
`AgentError`, `RunCostSummary`, `CompressionStarted`, `CompressionFinished`,
`MessageEnd`.

---

## 7. Supporting modules used by the loop

### 7.1 History helpers (`session/history.rs`)

- `PendingToolCall`
- `resolve_team_context_for_session`
- `history_to_chat_messages`
- `tool_result_content_for_llm` (12k char cap, head/tail)
- `estimate_request_bytes`
- `estimate_tool_definition_bytes`
- `is_token_overflow_error_message`
- `is_permanent_llm_api_error`
- `stream_has_meaningful_partial_output`
- `should_retry_stream_error`

### 7.2 Permissions (`session/permissions.rs` + `permission/mod.rs`)

- `permission/mod.rs` re-exports the canonical types from
  `codemason_config::permission` and `codemason_types::permission`.
- `check_permission_with_prompt` — `session/permissions.rs`
- bash splitting / resource extraction helpers (`split_bash_command`,
  `extract_command_name`, `extract_resource_from_input`) — same file, imported by
  `session/processor.rs`.

### 7.3 Prompt builders (`session/prompt_builders.rs`)

- `TOOL_CALLING_GUIDANCE`
- `build_codeindex_guidance_section_active`
- `build_codeindex_guidance_section_disabled`
- `build_tool_reference_from_defs` — the compact tool reference in the system
  prompt of lead and sub-agent runs (`build_tool_reference_section` is the same
  for a whole registry)
- `build_detailed_tool_reference_from_defs` — detailed tool reference rendered by
  `/prompt subagent`; runtime sub-agents use the compact form so the wire schemas
  are not duplicated in the prompt

### 7.4 Session-state / system-prompt cache (`session/cache.rs`)

- `SystemPromptCache` (tool definitions, sub-agent tool definitions, codeindex
  guidance), each keyed by its inputs
- `SessionState` (chat-message cache by history version,
  `cached_chat_messages_for_version`; serialised cache, `cached_serialised`)

### 7.5 Hooks (`hooks/mod.rs`)

- `HookTrigger`
- `parse_hook_configs`
- `run_pre_tool_use_hooks`, and `run_pre_tool_use_hooks_decoded`, which the
  dispatch pipeline calls
- `run_post_tool_use_hooks`, and `run_post_tool_use_hooks_decoded`, likewise
- `run_stop_hooks` (the `OnSessionEnd` hooks)
- `fire_hooks`

### 7.6 Tool registry (`tool/mod.rs`)

- `Tool::execute` trait method
- `ToolRegistry::get`
- `ToolRegistry::definitions`

---

## 8. The orchestrator module

`orchestrator/mod.rs` provides a separate, higher-level multi-agent coordination
layer (capability registry, in-process router, coordinator). It is not the loop
that `SessionProcessor` runs. Its callers are the server's `/orchestrator` routes
(`crates/codemason-server/src/routes/mod.rs`) and the CLI's orchestration example
(`run_orchestration_example` in the root `src/cli.rs`).

### 8.1 Module map (`orchestrator/mod.rs`)

| Submodule | File | Role |
| --------- | ---- | ---- |
| coordinator | `orchestrator/coordinator.rs` | job dispatch + aggregation |
| registry | `orchestrator/registry.rs` | capability-based agent registry |
| router | `orchestrator/router.rs` | routing trait + in-process router |

### 8.2 Types

In `orchestrator/coordinator.rs`:

- `OrchestrationMessage`
- `JobDescriptor` (id + required capabilities + payload)
- `JobEvent` (started / assigned / completed / failed)
- `Coordinator`
  - `start_job_sync`
  - `start_job_async`
  - `subscribe_job_events`

In `orchestrator/registry.rs`:

- `AgentRegistry` (`RwLock<HashMap<AgentId, AgentEntry>>`)
  - `AgentEntry` (id + capabilities + mailbox + heartbeat)
  - `Responder` (callback for in-process agents)

### 8.3 How it fits together

1. Agents register with the `AgentRegistry` by id + capabilities
   (`AgentRegistry::register`), optionally providing a `Responder` callback.
2. A `Coordinator` takes a `JobDescriptor`, matches agents by required
   capabilities, and runs the job synchronously (`start_job_sync`) or
   asynchronously (`start_job_async`) with event subscription
   (`subscribe_job_events`), concatenating the responses of every matched
   agent that answered.

The leader-election (`leader.rs`), conflict-policy (`policy.rs`) and HTTP
transport (`transport.rs`) modules had no production caller and were removed
(AG-20, owner decision O-06).

Note: the production team/sub-agent flow (`/swarm`, `team_spawn`, `new_agent`)
lives in `team/` and `task/` and routes through `SessionProcessor`'s
`agent_manager` / `team_managers`, not through this orchestrator module.

---

## 9. Quick reference: key symbols

| Concern | Symbol (file) |
| ------- | ------------- |
| Loop entry point | `SessionProcessor::process_message` (`session/processor.rs`) |
| Tool dispatch | `dispatch_tool_with_permissions` (`session/processor.rs`) |
| Finalize | `SessionProcessor::finish_turn` (`session/processor.rs`) |
| prepare_client | `prepare_client` (`session/loop_steps.rs`) |
| collect_turn_prompt | `collect_turn_prompt` (`session/loop_steps.rs`) |
| build_turn_chat_messages | `build_turn_chat_messages` (`session/loop_steps.rs`) |
| call_llm_step | `call_llm_step` (`session/loop_steps.rs`) |
| Storage bridge | `SessionProcessor::storage_op` (`session/processor.rs`) |
| Event bus | `EventBus` (`crates/codemason-types/src/event/mod.rs`) |
| Compaction runner | `compact` (`compaction/runner.rs`) |
| Emergency compaction | `emergency_compact` (`compaction/runner.rs`) |
| Token estimator | `RequestTokenTracker`, `estimate_request_tokens` (`compaction/estimator.rs`) |
| Trigger decision | `TriggerDecision` (`compaction/estimator.rs`) |
| Coordinator | `Coordinator` (`orchestrator/coordinator.rs`) |
| Agent registry | `AgentRegistry` (`orchestrator/registry.rs`) |

---

## 10. Performance remediation register (PERF-032..082)

The workspace-wide performance audit and its remediation backlog live in
[`docs/PERFPLAN.md`](PERFPLAN.md). This table tracks which `PERF-NNN` items have
landed and where the code lives. Items marked *shipped* have their acceptance
test in the crate's `tests/` directory (or a bench) behind them.

| ID | Milestone | Area | Location | Status |
| -- | --------- | ---- | -------- | ------ |
| PERF-032 | M1 | Agent per-turn hot path | `session/loop_steps.rs`, `session/cache.rs` | shipped |
| PERF-033 | M1 | Agent per-turn hot path | `session/cache.rs`, `session/loop_steps.rs` | shipped |
| PERF-034 | M1 | Agent per-turn hot path | `session/cache.rs`, `session/processor.rs` | shipped |
| PERF-035 | M1 | Agent per-turn hot path | `session/loop_state.rs` | shipped |
| PERF-036 | M1 | Agent per-turn hot path | `compaction/runner.rs`, `compaction/estimator.rs` | shipped |
| PERF-037 | M1 | Agent per-turn hot path | `compaction/convert.rs` | shipped |
| PERF-038 | M1 | Agent per-turn hot path | `compaction/runner.rs`, `compaction/serializer.rs`, `compaction/prompt.rs` | shipped |
| PERF-039 | M1 | Agent per-turn hot path | `agent/mod.rs`, `session/prompt_builders.rs` | shipped |
| PERF-040 | M1 | Agent per-turn hot path | `session/processor.rs`, `src/main.rs` | shipped |
| PERF-041 | M2 | TUI render loop | `codemason-app-core/src/message_lines.rs`, `codemason-app-core/src/app/session_ops.rs` | shipped |
| PERF-042 | M2 | TUI render loop | `codemason-app-core/src/message_lines.rs`, `codemason-app-core/src/app/session_view.rs` | shipped |
| PERF-043 | M2 | TUI render loop | `codemason-app-core/src/app/session_view.rs`, `codemason-app-core/src/app/session_ops.rs` | shipped |
| PERF-044 | M2 | TUI render loop | `codemason-app-core/src/app/state.rs` | shipped |
| PERF-045 | M2 | TUI render loop | `codemason-app-core/src/app/state.rs`, `codemason-app-core/src/app/housekeeping.rs` | shipped |
| PERF-046 | M2 | TUI render loop | `codemason-app-core/src/app/state.rs`, `codemason-app-core/src/app/session_view.rs` | shipped |
| PERF-047 | M2 | TUI render loop | `codemason-app-core/src/message_lines.rs`, `codemason-app-core/src/message_text.rs` | shipped |
| PERF-048 | M2 | TUI render loop | `codemason-app-core/src/app/state.rs` | shipped |
| PERF-049 | M3 | Async runtime hygiene | `codemason-research/src/gather_log.rs` | shipped |
| PERF-050 | M3 | Async runtime hygiene | `codemason-research/src/gather_log.rs` | shipped |
| PERF-051 | M3 | Async runtime hygiene | `codemason-agent/src/reference/fuzzy.rs` | shipped |
| PERF-052 | M3 | Async runtime hygiene | `codemason-tools-core/src/glob.rs` | shipped |
| PERF-053 | M3 | Async runtime hygiene | `codemason-tools-core/src/read.rs` | shipped |
| PERF-054 | M3 | Async runtime hygiene | `codemason-types/src/event/mod.rs` | shipped |
| PERF-055 | M3 | Async runtime hygiene | `codemason-types/src/sanitize.rs` | shipped |
| PERF-056 | M3 | Async runtime hygiene | `codemason-server/src/routes/mod.rs` | shipped |
| PERF-057 | M4 | Network & resource reuse | `codemason-tools-vcs/src/git/mod.rs` | shipped |
| PERF-058 | M4 | Network & resource reuse | `codemason-tools-vcs/src/http_client.rs` | shipped |
| PERF-059 | M4 | Network & resource reuse | `github/auth.rs`, `gitlab/auth.rs`, `gitlab/client.rs` | shipped |
| PERF-060 | M4 | Network & resource reuse | `codemason-llm/src/providers/copilot.rs` | shipped |
| PERF-061 | M4 | Network & resource reuse | `codemason-llm/src/providers/azure_foundry.rs` | shipped |
| PERF-062 | M4 | Network & resource reuse | `codemason-llm/src/providers/ollama_cloud.rs` | shipped |
| PERF-063 | M4 | Network & resource reuse | 12 streaming providers (Appendix B) | shipped |
| PERF-064 | M5 | Regex hoisting | `masterfetch/metadata.rs`, `masterfetch/youtube.rs` | shipped |
| PERF-065 | M5 | Regex hoisting | `codemason-research/src/web_date.rs` | shipped |
| PERF-066 | M5 | Regex hoisting | `clarify.rs`, `planner.rs`, `cluster.rs`, `topic.rs`, `document.rs` | shipped |
| PERF-067 | M5 | Regex hoisting | `codemason-agent/src/template/mod.rs` | shipped |
| PERF-068 | M5 | Regex hoisting | `web_gatherer/relevance.rs` | shipped |
| PERF-069 | M6 | Data layer | `codemason-storage/src/storage.rs` | shipped |
| PERF-070 | M6 | Data layer | `codemason-storage/src/snapshot.rs` | shipped |
| PERF-071 | M6 | Data layer | `activity_log.rs`, `storage.rs` | shipped |
| PERF-072 | M6 | Data layer | `codemason-codeindex/src/store.rs` | shipped |
| PERF-073 | M6 | Data layer | `codemason-codeindex/src/store.rs` | shipped |
| PERF-074 | M6 | Data layer | `codemason-codeindex/src/store.rs` | shipped |
| PERF-075 | M6 | Data layer | `codemason-codeindex/src/search.rs` | shipped |
| PERF-076 | M6 | Data layer | `codemason-agent/src/mcp/mod.rs` | shipped |
| PERF-077 | M6 | Data layer | `codemason-research/src/web_gatherer.rs` | shipped |
| PERF-078 | M7 | Guardrails | none (dropped: bench noise 94% median against a 10% threshold) | dropped |
| PERF-079 | M7 | Guardrails | `crates/*/benches/` | shipped |
| PERF-080 | M7 | Guardrails | hasher policy (Appendix C sites) | shipped |
| PERF-081 | M7 | Guardrails | `docs/agentorch.md` (this table) | shipped |
| PERF-082 | M7 | Guardrails | `agent/mod.rs`, `compaction/prompt.rs` | shipped |

Notes:

- **PERF-032..040 + PERF-048** landed in the M1 pass: the per-turn `Arc`
  transcript, the pure-append fast path, the cached subagent tool surface, the
  `Copy` `LoopTracker`, the incremental `RequestTokenTracker` (§5.1), the
  single-pass tool pairing, the single-buffer compaction prompt, the memoised
  memory-entry token costs, the background activity-log writer, and the
  single-copy TUI viewers. The table names the file of each.
- **PERF-078/079** are the guardrail pair. PERF-079 shipped: the benches
  under `crates/codemason-agent/benches/` cover the M1 turn-loop targets
  (`turn_loop`, `hot_paths`, `m3_hot_paths`, `agent_loop`). PERF-078 was dropped:
  `scripts/check-perf-regression.sh` was never added, and the criterion benches
  are CI-only — `.github/workflows/ci_benchmarks.yml` (manual dispatch) runs
  `cargo bench --workspace`, but no CI job gates on a regression and no local
  script or `pre-flight.sh` step does either. A local same-machine gate was built
  and then dropped on measurement, which is why none exists: two back-to-back
  runs of the same binary differed by 94% median (199% worst case) under sibling
  build load, and normalising against a fixed-work reference bench still left the
  reference spread 39%, so a threshold on one machine's numbers reports machine
  load rather than code changes.
