# Dead Code Removal Plan

Scan date: 2026-12-13 (branch `claude/deadcode-removal-plan-77a61a`, base `10b0303b`).

## How the scan was done

| Check | Method | Result |
| --- | --- | --- |
| Unused dependencies | `cargo machete` | None found |
| Orphan source files | Every `crates/*/src/**/*.rs` and `src/**/*.rs` compared against rustc dep-info (`*.d`) after `cargo check --workspace --all-features` | 2 orphans |
| Suppressed dead code | Stripped all 63 `#[allow(dead_code)]` attributes from production sources, ran `cargo check --workspace --all-features`, restored | 25 items rustc reports as never used |
| Unused `pub` items | Token scan: `pub` items whose name appears nowhere outside their own definition; candidates then demoted to `pub(crate)` and confirmed with `cargo check` | 26 confirmed unused, 1 false positive (`openai_default_models`) |
| Test-only `pub` items | Same token scan: name used only under `tests/` | ~300 items; needs per-item review (Phase 5) |

All verification edits were made on backup copies and restored; the tree was left clean.

Caveat on Phases 1-4: several items are re-imported by tests through
`#[path = "../src/..."]`. Deleting a production item can break such a test
file. Each phase therefore runs `cargo check --workspace --all-targets`, not
only the lib check.

## Phase 1: Orphan files (not in any module tree)

| File | Lines | Notes |
| --- | --- | --- |
| `crates/codemason-agent/src/yolo.rs` | 31 | Stale copy of `codemason_config::yolo`; no `mod yolo` in the agent crate |
| `crates/codemason-research/src/chapter.rs` | 173 | No `mod chapter`; never compiled, so it may not even build |

Status: handled in a separate pull request; not part of this branch.

## Phase 2: Confirmed-unused `pub` items (no references anywhere)

Each was demoted to `pub(crate)` and rustc reported it as never used.

| Crate | Item (file:line) |
| --- | --- |
| codemason-agent | `AUTOMATION_PARENT_SESSION_ID` (automation/mod.rs:51) |
| codemason-app-core | `note_subagent_completed_for_tests` (app.rs:187), `connector_url_prompt_backspace` (app/session_ops.rs:3457), `ROW_ACTION_CANCEL_HINT` (app/state.rs:1454), `UiEvent` (input_event.rs:134), `input_prompt_prefix` (input_prompt.rs:12), `tool_call_status_labels` (message_lines.rs:64), `BRANCH_MARK` (sessions_sidebar_state.rs:72) |
| codemason-connectors | `scroll_results_by` (browse.rs:1009) |
| codemason-gui | `paint_stepper` (material/stepper.rs:276), `node_radius` (material/stepper.rs:306) |
| codemason-llm | `ResponsesApiUsage` (providers/openai_responses.rs:626), `score_image_attachment_pub` (providers/router_classifier.rs:894) |
| codemason-plugins | `is_inline` (command_adapter.rs:106), `MATERIALIZED_MANIFEST_REL` (marketplace.rs:45), `prompt_commands` (session.rs:399) |
| codemason-research | `has_recognised_section`, `enrichment_findings`, `contains_stamp` (deck.rs:328/1230/2489), `referenced_keys` (deck_enrich.rs:940), `SharedDeckProgress` (deck_progress.rs:249), `corpa_md_path` (io.rs:316), `with_max_tokens` (page_summarizer.rs:53) |
| codemason-server | `override_descriptor` (routes/automation.rs:46) |
| codemason-storage | `list_task_rows` (storage.rs:6233) |
| codemason-types | `drain_stages` (startup.rs:116) |

Status: done, one commit per crate. Removing them also emptied
`codemason-app-core/src/input_prompt.rs`, so that module was deleted, and the
imports they alone used were dropped. `docs/NEWUI.md` no longer mentions
`paint_stepper`.

## Phase 3: Dead code hidden behind `#[allow(dead_code)]`

rustc reports these as never used once the suppression is removed.

Delete (superseded or never wired):

| Item | Reason given in source |
| --- | --- |
| `session/refusal_outcome.rs`: `ToolOutcome`, `refusal`, `denial`, `synthesised` (agent) | "superseded by `ToolDispatchPipeline`". If the whole module is then empty, drop `mod refusal_outcome` |
| `session/loop_steps.rs:1881` `finalize_assistant_message` (agent) | No caller |
| `session/loop_steps.rs:104/143` fields `assistant_parts`, `cumulative_model_wait_ms`, `llm_request_start`, `should_break` (agent) | Written, never read |
| `masterfetch/links.rs` `CONTENT_ELEMENTS`, `is_in_content`; `masterfetch/security.rs` `CLOUD_METADATA_IP` (tools-extended) | No caller |
| `analysis/prompt.rs` `SynthesisPromptBuilder::cfg` (research) | No caller. (`config` is kept: the inline unit tests use it to set the T-003..T-008 knobs) |

Status: the delete list above is done. Deleting `finalize_assistant_message`
left `LoopState::assistant_parts` and `cumulative_model_wait_ms` unread, and
the `LlmStepResult` fields left `call_llm_step`'s and `run_llm_exchange`'s
`llm_request_start` parameter unused, so those went too. `CLOUD_METADATA_IP`
removal loses no protection: `169.254.0.0/16` is blocked as link-local.

Decide per item (reserved for planned work, or test-only):

| Item | Decision needed |
| --- | --- |
| `analysis/prompt.rs` fields `audience_scope`, `persona` (research) | "Reserved for T-008". Kept for now (owner decision, 2026-12-14) |
| `trigger/mcp_notification.rs` `persist_raw_payloads` (agent) | "Reserved for future persistence". Kept for now (owner decision, 2026-12-14) |
| `analysis/prompt.rs` `build_synthesis_prompt`; `web_gatherer/relevance.rs` `compute_relevance_label`, `term_matches` (research) | Kept only so tests can call them. Move tests onto the production entry points, then delete |

Keep (the suppression is correct; not dead code):

- `codemason-plugins/src/runtime.rs` `runtime` field: held to keep the QuickJS runtime alive (drop order).
- `codemason-llm` serde response fields (`azure_foundry.rs` `object`, `huggingface.rs` `error`, `ollama.rs`/`ollama_cloud.rs` `family`, `openrouter.rs` `description`): deserialize targets. Optional: delete the fields, since serde ignores unknown keys by default.
- `session/archive.rs:820` `CronEventExport` fields: kept for export round-trip fidelity.

## Phase 4: Stale `#[allow(dead_code)]` attributes

About 35 of the 63 suppressions hid nothing in the lib build (for example
`tools-core` `edit.rs`, `multiedit.rs`, `bash.rs`, `edit_log.rs`,
`cron_log.rs`, `edit_common.rs`; `app-core` `app/reverse.rs`;
`research` `session/fallback.rs`, `web_gatherer/title.rs`; `agent`
`prompt_builders.rs`). Most exist because a test re-imports the file with
`#[path]` and the item is dead *in that test binary*.

Status: done. With every suppression stripped, `cargo check --workspace
--all-targets` (with and without `--all-features`) still warned on 34 of the
47 attributes, so those stay. The 13 that hid nothing were removed with their
reason comments: `prompt_builders.rs` (1), `app/reverse.rs` (3),
`multiedit.rs` (4), `bash.rs` (4: `get_safe_commands`, `get_builtin_lists`,
`validate_shell_command`, `spawn_background_shell`), `cron_log.rs` (1).
`FailedEditRisk` keeps its attribute: it covers fields the test target warns
on.

## Phase 5: Test-only `pub` items (~300, review later)

`pub` items whose name appears only under `tests/`. Largest clusters:
`codemason-gui/src/panels/messages.rs` (13), `codemason-app-core/src/app.rs` (13),
`codemason-storage/src/activity_log.rs` (12), `app-core/src/app/state.rs` (10),
`storage/src/storage.rs` (9), `llm/src/providers/router_classifier.rs` (9).

These are production code with no production caller. For each: if the test
exercises behaviour reachable through a production entry point, retarget the
test and delete the item; if the item is a test seam (`*_for_tests`,
`#[doc(hidden)]` setters such as `set_log_root_override`), keep it. Regenerate
the list with the scan script (below) before starting; do this one crate per
PR.

Rescan on 2026-12-14: 330 items, 92 of them test seams (kept), 238
candidates. Rules applied, in addition to the above: keep accessors that
mirror a used sibling (e.g. `is_one_shot` beside `is_repeating`) and
guard-test helpers; ask the owner before deleting a spec'd feature that was
never wired.

Progress:

- `codemason-types`: done. Removed `html_to_plain_text`/`decode_entities`
  (served the removed browser module) and `instance_scheme`/`InstanceScheme`.
  Kept `clear_secret_registry` (seam), `is_rename_spelling` (guard helper),
  `is_one_shot`, `initial_next_due`.
- Activity-log resume/rollback API (types + storage): removed on the owner's
  decision (2026-12-14): `Projection` and its row types, `RollbackResult`,
  `ResumeResult`, the consistency validator, and `ActivityLog`'s replay,
  rollback, resume, branch and checkpoint/interruption helpers. The
  `EventKind` schema and `run_status` are unchanged.
- `codemason-config`: done. Removed `acp_enabled`, `enabled_acp_agents`,
  `resolve_acp_agent` (superseded by `acp_agent_for`, which never falls back
  to `default_agent`), both `stores_mut`, `invalidate_compiled_caches` and
  `global_instructions_dir`. Kept `is_denied`, `is_inject_and_run`.
  Resolved, wired:
  - `has_unknown_execution_backend`: a mistyped `execution_backend` is
    reported at startup and in the `/backend` panel, and the id of a
    `backends` entry is accepted as the docs said.
  - `automation_enabled`: automation is on when an `automation` block is
    present and does not set `enabled: false`. The scheduled job engine of the
    app, `cdmn serve` and `cdmn automation` takes its switch from this
    function, so no block means no job runs, and the docs say the same.
- `codemason-storage`: done. Removed `ActivityLog::next_seq`,
  `find_tool_call_pair` and `find_by_id` (query helpers nothing reads; tests
  use `read_run`/`last_seq`), and the background-task writers
  `append_background_task_output`, `set_background_task_output` and
  `delete_background_task` (superseded by
  `set_background_task_output_and_status` and `cleanup_background_tasks`).
  Kept: `has_reader` (PERF-069 observation), `get_event`, `count_memories`
  and `list_all_memories` (cross-project read-backs the agent tests rely on),
  `get_project_by_worktree` and `set_session_checkout` (mirror used
  siblings), and `set_autofix_paused` (test setup: production pauses
  through `pause_autofix_if_current` from the watcher, FR-19, and
  `set_session_autofix` clears the pause). Owner decisions open, each a
  spec'd feature never wired:
  - `ActivityLog::record_permission_decision`: resolved (owner decision
    2026-12-15). The permission stage now records each answered or timed-out
    prompt and each policy refusal; allows without a prompt are not logged.
  - `ActivityLog::expire_runs_older_than`: resolved (owner decision
    2026-12-15). Startup expires runs older than
    `storage.retention.activity_days` (default 30) while
    `storage.retention.enabled` is set, the same opt-in as messages.
    `run_last_activity`: deleted (2026-12-26). The expiry finds stale runs
    in one query and never needed it.
  - `delete_initiative`: deleted (owner decision 2026-12-24). The
    `initiative` tool ends a goal with `close`, which keeps its history;
    nothing ever deleted one.
- `codemason-tools-core`: done. Removed `edit_log_summary` (superseded by
  `edit_log_stats`, which `/editlog show` uses) and `clear_edit_logs`
  (superseded by `clear_edit_log_contents`, which `/editlog clear` uses).
  Kept `set_edit_log_enabled` and `check_path_within_root_cached` (mirror
  used siblings).
- `codemason-plugins`: done. Removed `IoError::message_str` (its `Display`
  prints the same text; tests use `to_string()`). Kept `time_remaining`
  (reads back the deadline `rearm_deadline` arms) and
  `FixtureStoreFetcher::with_index` (test fixture). Owner decision resolved:
  - `HostApiInstall::with_config`: wired (owner decision 2026-12-22). The
    loader and `/plugins test` attach the plugin's own
    `plugins.config.<pluginid>` section of `codemason.json`; before,
    `codemason.config.get` always returned `undefined`.
  - `PluginSession` in live sessions: wired (owner decision 2026-12-22, one
    host per project). `codemason_agent::plugin_host` keeps a session per open
    project, offers its tools to the agent and runs its JavaScript slash
    commands.
- `codemason-surface`, `codemason-tools-vcs`, `codemason-server`: done.
  Removed `store_entry_is_dir` (its own doc pointed callers to
  `store_entry_dir`, which avoids the SEC-025 check-then-use race) and
  `run_git_or_error` (the git tools moved to `run_git_output` in PERF-057;
  the per-tool single-spawn test remains). The server item,
  `descriptor_for`, is a test seam and stays.
- `codemason-connectors`: done. Removed the text-UI navigator helpers
  `category_row_display`, `category_scroll_by`, `marketplace_row_display`
  and `marketplace_scroll_by` (the GUI store dialog builds and scrolls its
  rows from `*_row_label`/`*_entry_count` itself), `selected_category_label`
  (same value as `active_category`), `CategoryFilterState::from_descriptors`
  (production uses `from_categories` with `build_categories`) and
  `ConnectorEntry::to_catalogue_descriptor` (wrapper over `to_descriptor`).
  Kept the fixture builders (`with_var`, `with_index`, `with_disabled`),
  `active_category`/`active_marketplace` (read-backs the tests use), and
  `servers_of`/`has_supported_server` (mirror used siblings).
- `codemason-llm`: done. Removed `Tier::from_str_insensitive` (tiers are
  read by serde; nothing parses them this way) and
  `ToolCallAccumulator::deferred_count` (its doc said Gemini used it to skip
  an empty flush; Gemini never called it). Kept the nine per-dimension
  `score_*` entry points (test seams over the `*_lower` scorers that
  `score_all_dimensions` uses), `AzureResourceProvider::with_path` and
  `trace::next_path` (test seams). Owner decision resolved:
  - `resolve_xai_model_id` and `XAI_MODEL_ALIASES`: deleted (owner decision
    2026-12-22). Nothing applied them, the six aliases named only Grok 2 and
    Grok 3 models, and the xAI catalog is discovered at runtime. A vendor
    suffix such as `grok-3@xai` still resolves: the registry's
    `find_model_in_list` strips it.
- `codemason-codeindex`: done. Removed `list_communities` (production runs
  `detect_communities`; export and traverse read the table directly),
  `SymbolGraph::build_for_language` with the `derive_and_store_for_language`
  it wrapped (the indexer runs the split phases via
  `derive_edges_from_inputs_for_language`), `ParserRegistry::supported_languages`,
  and `IndexStore::query_imports`, `get_dependents` and
  `query_community_members`. Tests now use `get_file_deps`,
  `query_all_communities` and `ParserRegistry::get`. Kept the five
  `lib.rs` `*_for_test` seams, `get_file_deps` (read-only verification
  accessor, T-030) and `upsert_edge_typed` (graph test fixture). Owner
  decision open:
  - `graph::resolve` (`resolve_symbol`, `resolve_all_symbols`,
    `is_definition_kind`): the ranked resolver from FR-001 (same file, then
    same module, language and visibility). Edge derivation does not use it:
    `derive_ref_edges` links a reference to the first
    `MAX_CANDIDATES_PER_REF` same-name symbols in database order, unranked.
    Wire the ranking into edge derivation or delete the module.
- `codemason-specs`: done. Removed `SpecCommand::build_tasks_status`,
  `build_tasks_message` and `build_govcreate_message` (`/spec tasks` reports
  only on completion; `/spec govcreate` shows a live progress block, a status
  line and a log entry), `Constitution::article_by_number` and
  `article_by_title` (production looks articles up with `article_for_gate`),
  `SpecTemplate::generate_with_research` (wrapper over
  `generate_with_checklist`), and the `impl_runner` helpers
  `build_progress_update`, `build_completion_summary`,
  `build_cancellation_summary`, `build_blocked_summary`, `find_dependents`
  and `parse_impl_args` (an in-process runner design: `/spec impl` is parsed
  by `SpecCommand::parse`, and the agent reports progress and marks blocked
  tasks itself). Kept `validate_amendments` (now called by
  `validate_constitution`), `SpecIo::create_spec_dir` (fixture used by tests
  in four crates), `Spec::feedback_md_path` (mirrors `spec_md_path` and
  `plan_md_path`), and the `Report` predicates (`has_errors`,
  `has_warnings`, `has_clarifications`, `has_consistency_issues`,
  `has_phase_gate_issues`, `phase_gate_issue_count`) and
  `PhaseMinusOneGates::is_all_checked` / `has_all_required_gates`: one-line
  queries over used siblings that about 70 test assertions read; rewriting
  them would cost more than the code saved.
- `codemason-gui`: done, nothing removed. Every candidate is a test seam:
  `PALETTE_TITLE` and `search_field_id` (accessibility lookups for the
  palette tests), `KeyRouter::pending_leader`, `card_max_height`,
  `Shell::with_external_editor` (keeps `/editor` tests out of the system
  temp directory) and `session_details` (the `label: value` view of
  `session_fields` that seven sidebar tests read).
- `codemason-research`: done. Removed the `search` query helpers
  `parse_search_filters`, `SearchFilters` and `build_index_name_map`, and
  `parse_output_format` (production calls `OutputFormat::parse`);
  `SourceVault::read_summary` and the async wrappers `search_async`,
  `find_by_url_async`, `read_content_async`, `list_async` and `count_async`
  (the gatherer calls the sync API inside `spawn_blocking`; `store_async`
  stays); `ResearchState::add_gap` / `resolve_gap` (the engine writes
  `gaps` directly) and `ResearchPlan::status_counts`;
  `SupervisorState::set_in_progress` (researchers go straight to completed
  or failed); `TierRouter::from_manifest` and `skip_remaining` (resume runs
  from checkpoints through `/research continue`, which `resume` aliases);
  `ContradictionGraph::edges_for_source`, `DeckDiff::changed_elements`,
  `DeckRenderOptions::with_findings` (`new` already sets the findings),
  `DeckPptxOutcome::written_path`, `deck_progress::element_label` and
  `ResearchRunRequest::missing_subject`. Kept
  `AnalysisEngine::with_persona` (sets the reserved `persona` field the
  owner chose to keep), `FLAG_ALIASES` (parity table the completion test
  checks), and the seams `with_retry_backoff`, `directory_scans`,
  `walk_remaining`, `with_oa_client` and `term_matches`. `chapter.rs`
  (`total_queries`, `queries_by_chapter`) is left to Phase 1.
- `codemason-app-core`: done. Removed the plugin-store navigator helpers
  `category_row_display`, `category_scroll_by`, `marketplace_row_display`
  and `marketplace_scroll_by` (the GUI store dialog reads `*_row_label` and
  `*_entry_count`; the wheel helpers were text-UI only), the
  `agents_md_token_count`, `memory_injection_token_count` and
  `skills_token_count` duplicates of `compute_disk_context_partitions`
  (the FR-009 bound check now reads the snapshot), the connector-catalogue
  `uninstall_commands` / `uninstall_selected` variants and
  `next_category` (the GUI calls `connector_catalogue_uninstall` and the
  category cursor), `usage_display` and its helper
  `context_window_display` (the GUI status bar reads `quota_percent`
  itself), and `toolchain::is_application` (tests use `lookup`). Kept the
  `*_for_test(s)` seams, `LoopSetupState::field_ref` (mirrors `field_mut`),
  `leader_resume_in_flight`, `open_startup_session` (the session-selection
  slice of startup that `test_startup_session` drives),
  `ContextPartitionSnapshot::total_percent`, and the plugin browser's
  `active_category` / `active_marketplace` (one-line queries a dozen tests
  read).
- `codemason-agent`: clean deletions done. Removed `serialize_system` (no
  system role to serialise), `SystemPromptCache::get_codeindex_guidance_with`
  (backward-compatible wrapper), `SessionState::set_thinking`,
  `StopCondition::from_str_label`, `ToolInputError::into_anyhow`,
  `RelationType::from_str_lossy`, `MetadataBuilder::edit_lines`,
  `param_schema::declared_properties`, `BackendRegistry::register_remote` /
  `active_id` and the orphaned `remote_from_descriptor` (`from_config`
  builds remote entries from `backends`), `TeamStore::
  initialize_existing_without_config`, `TeamManager::invalidate_task_cache`
  (mtime invalidation already covers it), and the unused PERF-016 wrappers
  `Mailbox::push_blocking` / `drain_unread_blocking` / `mark_read_blocking`
  / `read_all_blocking`, `TeamStore::save_blocking` and
  `TaskStore::update_task_blocking` (the last one,
  `Mailbox::mark_all_read_blocking`, went with #70, which moved the team
  tools' writes into one spawned job per tool instead). Kept as test seams or accessors that
  mirror a used sibling: `AcpClient::is_alive`,
  `ContainerBackend::injected_env_summary` (the secret-redaction tests read
  it), `RemoteBackend::has_url`, `HttpMcpClient::is_disconnected`, the
  `StructuredMemory` builders, `Coordinator::metrics_snapshot` /
  `with_router`, `LoopTracker::stop_condition`, `SessionProcessor::
  loop_active`, `stall_pattern_set`, `SkillRegistry::list_agent_invocable`
  (mirrors `list_user_invocable`) and `TeamManager::approve_plan`.
  Owner decisions open (each is built and tested but never reached from
  production; wire it or delete it).
  Resolved: dynamic trigger rules (owner decision 2026-12-14, wired up):
  the LLM-condition `DynamicTriggerEngine` was deleted and replaced by
  stored rules with checkable conditions, a background poller (which also
  calls `TriggerRuntime::purge_expired` every tick) and storage-backed
  `/triggers` and session archives. Still open:
  - MCP notification push (FR-003): resolved, wired.
    `McpNotificationAdapter` now receives server notifications through the
    MCP client's `NotificationForwarder` and delivers them to the focused
    session (SPEC.md section 16C).
  - Unwired subsystems: `goal::GoalEvaluator` / `GoalCondition::record_evaluation` (blocked on
    goal persistence, per the `/goal test` note).
    `file_ops::ConcurrentFileReader`: deleted (owner decision 2026-12-26).
  - Hooks: resolved, wired. `fire_turn_start_hooks` and
    `fire_turn_end_hooks` now run for every agent-loop step, and
    `fire_compaction_hooks` runs after `/compact`, pre-send and overflow
    compaction.
  - Loop constraints: resolved. Enforcement was already wired
    (`LoopSpec::deny_reason` runs on every tool call of a loop), so the
    unused `path_in_scope` / `path_is_read_only` copies were deleted. Paths
    are now resolved against the working directory before matching, and a
    loop without a `scope` is held to its working directory (owner decision
    2026-12-15).
  - Prompt cache: resolved, deleted (owner decision 2026-12-25). Removed
    `SessionProcessor::invalidate_system_prompt_cache`, every `invalidate_*`
    method of `SystemPromptCache`, its unused agent-prompt, tool-reference and
    team-guidance caches, the global cache version with `Cached<T>`, and the
    `CachedSessionProcessor` trait. The caches that stay (tool definitions,
    code-index guidance) are keyed by their inputs. The cached spec section
    was in use but went stale; it is now rendered every turn.
  - `SessionProcessor::announce_instruction_files` (#38) and
    `history::detect_incomplete_file_task`: deleted (owner decision
    2026-12-26). The app already logs which instruction file was loaded at
    startup (`App::poll_startup_notices`).
  - `SnapshotRepo::forget_turn` (drop a turn's git ref): resolved, wired
    (owner decision 2026-12-24). Nothing ever removed an `/undo` snapshot;
    startup now expires those older than `storage.retention.snapshot_days`.
    (`AgentManager::cancel_all` is in use: workflows call it through
    `cancel_tree`.)

## Execution order and verification

1. Phase 1 - in a separate pull request.
2. Phase 2 - done.
3. Phase 3 delete list - done; decisions list needs an owner answer first.
4. Phase 4 - done.
5. Phase 5 - about 1 to 2 days, one crate per PR.

Each phase must pass before commit:

- `cargo fmt --check`
- `cargo check --workspace --all-targets --all-features`
- `cargo clippy --workspace --all-targets`
- `bash scripts/check-dead-code-reasons.sh`
- `cargo nextest run -p <touched crates>`
- CI's dead-code job (`RUSTFLAGS='-D unreachable_pub -D dead_code -D unused_imports'`, `.github/workflows/ci.yml:115`)

Deleted items are not public API outside this workspace, so no CHANGELOG
entry beyond one "Removed dead code" line per release is needed.

## Reproducing the scan

- Unused deps: `cargo machete`
- Hidden dead code: strip `#[allow(dead_code)]` from `crates/*/src`, run `cargo check --workspace --all-features --message-format short`, restore.
- Unused `pub` items: the token scan used for this plan lists `pub` items whose
  name has no use outside its definition; confirm each candidate by demoting it
  to `pub(crate)` and reading rustc's `never used` warnings.
