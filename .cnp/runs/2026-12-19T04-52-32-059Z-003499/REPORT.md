# Code review: uncommitted working tree

**Verdict**: Passes: A 20, B 15, C 12 (subagents). 26 findings (8 Fix, 18 Consider / needs validation).

## Reviewed

- **Target**: current working tree (99 changed files, 2606+ 205-, 1 untracked), run `.cnp/runs/2026-12-19T04-52-32-059Z-003499`
- **Passes**: A (inputs) 20 candidates, B (callers) 15, C (behavior) 12 - three subagents
- **Tools run**: leads (1 timing-compare lead, false positive), gate-integrity (0), blast-radius (47 symbols with outside references)
- **Not run**: no tests, builds or external calls (review is read-only by default)

## Findings

### Fix (medium, confirmed)

1. **crates/codemason-agent/src/session/processor.rs:2844** - `ToolBudgetFit::fits()` is never consulted. When the request still cannot fit after every MCP tool is dropped, the turn strips them all and publishes "Dropped N ... to fit what the provider accepts". Fix: gate on `fit.fits()`. (A8, B1, C10)
2. **crates/codemason-llm/src/providers/openai_responses.rs:839** - `FinishReason::ContentFilter` has no user-facing notice (`publish_turn_end` only notices Length|Truncation; the stall guard exempts it), so an empty content-filtered reply looks like a clean stop. (A1)
3. **crates/codemason-llm/src/providers/openai_responses.rs:870** - the refusal heuristic counts a missing `output` key, `"usage": null` and zero/absent counters as "refused", turning a real `max_output_tokens` truncation into a fatal error. (A2, B12, C2)
4. **crates/codemason-agent/src/tool/mod.rs:1654** - the forge filter drops `github_reply_review_thread` / `github_resolve_review_thread`, which need no repository (they take only a `thread_id`) and are demanded by the Auto-fix prompt. (B7)
5. **crates/codemason-agent/src/session/processor.rs:4299** - `repo_forge_kind` collapses every git failure into `None` with no log, silently removing all 33 forge tools for the turn. (A12)
6. **crates/codemason-agent/src/session/processor.rs:4285** - `gitlab::auth::load_config` (sync SQLite read + `Config::load()`) runs on the async worker before `spawn_blocking`, 2-3 times per turn. (B6)
7. **crates/codemason-agent/tests/all.rs:212** - declares `mod test_empty_truncated_retry`, but `crates/codemason-agent/tests/test_empty_truncated_retry.rs` is untracked in git; committing without `git add` breaks the `all` test target. (C1)
8. **crates/codemason-agent/src/session/processor.rs:2837** - the fit runs once at turn start on pre-compaction history and never re-runs, so tools drop on turns compaction would have fixed and requests can grow past the budget mid-turn. (A9, B4, C11)

### Consider (low, confirmed)

9. **crates/codemason-agent/src/session/processor.rs:2848** - the system prompt is rebuilt a second time whenever any MCP tool is dropped. (B5)
10. **crates/codemason-agent/src/compaction/estimator.rs:670** - `fit_mcp_tools_to_budget` clones every tool definition on the already-fits path and the caller discards it. (B14)
11. **crates/codemason-agent/src/session/loop_steps.rs:1445** - the "retrying the request once with reasoning off" notice is published on the final attempt, when no retry is sent. (A17, C7)

### Needs validation (confidence 50, plausible)

12. **crates/codemason-agent/src/session/loop_steps.rs:1092** - the empty-truncated retry forces `reasoning.effort: "none"`, which no Codex catalog model declares; may be a 400. (A15, B9, C8)
13. **crates/codemason-agent/src/tool/mod.rs:1654** - the forge filter offers `github_*` tools on a GHE checkout that `detect_repo` cannot resolve; a self-hosted GitLab without `instance_url` hides `gitlab_*` tools. (A13, C3) - pre-existing
14. **crates/codemason-agent/src/compaction/estimator.rs:539** - the Codex-calibrated 2.4 chars/token ratio is applied to every provider. (B2)
15. **crates/codemason-agent/src/compaction/estimator.rs:648** - the Codex-measured 380-definition cap is applied to every provider. (A10, B3)
16. **crates/codemason-agent/src/tool/mod.rs:1626** - name-based filters miss alias-spelled duplicates (MCP drop and forge filter). (A14, B8)
17. **crates/codemason-agent/src/compaction/estimator.rs:677** - only `mcp_*` is droppable while the 380 cap counts everything, so `plugin_*` over the cap cannot be fixed. (A7)
18. **crates/codemason-llm/src/providers/openai_responses.rs:567** - `response.incomplete` never yields `StreamEvent::Usage`. (A3, C6)
19. **crates/codemason-llm/src/providers/openai_responses.rs:470** - `output_item.done` emits delta/end without ever emitting `ToolCallStart`. (A4, B10, C5)
20. **crates/codemason-llm/src/providers/openai_responses.rs:450** - a done frame's complete arguments are ignored once any delta was seen, including an empty one. (A5, C4)
21. **crates/codemason-llm/src/providers/openai_responses.rs:773** - `responses_call_id` prefers `call_id` while `output_item.added` keys the start on `item_id`. (A6, B11)
22. **crates/codemason-agent/src/session/loop_steps.rs:1678** - the retry also fires on the synthesised FR-022 Truncation and on a silent EOF. (A16, B13)
23. **crates/codemason-llm/src/providers/openai_account.rs:922** - vision derives only from `input_modalities`, disagreeing with the fallback catalog. (A19)
24. **crates/codemason-llm/src/providers/openai_account.rs:759** - gpt-5.6-* fallback entries carry `max_context_window: 872_000`. (B15)
25. **crates/codemason-app-core/src/app/models.rs:1509** - the fallback picker entry carries the runtime budget and no `max_context_window`. (C12)
26. **crates/codemason-agent/src/compaction/estimator.rs:695** - per-tool rounded drop cost drifts from the recomputed estimate. (C9)

## Pre-existing findings

- #13 (GHE/self-hosted GitLab classification vs `GitHubClient::detect_repo`) - the remote-detection gap predates this change; the new filter now depends on it.

## Accepted trade-offs

- `temperature` and `top_p` are dropped for every Responses client (documented, deliberate - reasoning models reject them). (A18)
- `display_context_window` (advertised maximum) vs runtime budget in `context_window` is a documented split by design. (A20)
- `request_input_budget` uses `context_window - buffer` (output_tokens = 0) as documented. (A11)

## Set aside

| Candidate | File:line | Reason |
| --- | --- | --- |
| A11 | estimator.rs:607 | Doc comment states the budget model is `context_window - buffer`. |
| A18 | openai_responses.rs:715 | Comment states sampling params are deliberately not forwarded. |
| A20 | state.rs:598 | Documented split between advertised maximum and runtime budget. |

## Not reviewed

- Files outside the changed set; only changed files and the files the passes were led to were read.
- No build or test run (read-only review).

## Open questions

- Does the Codex backend accept `reasoning.effort: "none"` on the empty-truncated retry? (#12)
- Is the tool-definition ceiling real on any non-Codex provider? (#15)
- Is `872_000` the advertised max for gpt-5.6-*? (#24)

## Fix status (applied on request, uncommitted)

| Finding | Status | Change |
| --- | --- | --- |
| F1 fit gate (`processor.rs:2844`) | Fixed | `!fit.fits()` branch keeps every tool and publishes a "needs about X tokens ... budget Y" notice instead of the drop notice. Test: `test_processor_more_paths::test_turn_that_cannot_fit_keeps_mcp_tools_and_says_so`. |
| F2 content-filter notice (`processor.rs:4984`) | Fixed | `publish_turn_end` now also notices `FinishReason::ContentFilter`. Test: `test_processor_more_paths::test_finish_content_filter_records_reason` (updated). |
| F3 refusal heuristic (`openai_responses.rs:853`) | Fixed | requires a present usage object, present integer counters and a present empty `output` array. Test: `test_codex_client_incomplete_without_usage_or_output_is_a_length_cut`. |
| F4 forge filter keep-list (`tool/mod.rs:1636`) | Fixed | `REPO_INDEPENDENT_FORGE_TOOLS` (the two review-thread tools) survives the forge filter. Tests: `filter_forge_tools_keeps_the_repo_independent_review_thread_tools`, `test_processor_deep_paths` forge tests (updated). |
| F5 git failure swallowed (`processor.rs:4306`) | Fixed | `repo_forge_kind` logs the `JoinError` at warn and the no-forge result at debug. |
| F6 blocking config read on the async worker | Fixed | `gitlab::auth::load_config` moved inside the `spawn_blocking` closure. |
| F7 untracked test file | Fixed | `git add crates/codemason-agent/tests/test_empty_truncated_retry.rs`. |
| F10 needless clone (`estimator.rs:670`) | Fixed | `ToolBudgetFit::definitions` is `Option<Vec<_>>`, `None` when nothing was dropped. Tests updated. |
| F11 retry notice on the last attempt (`loop_steps.rs:1678`) | Fixed | `settle_finish_reason` takes `can_retry` (`attempt < max_retries`). Test: `test_an_empty_cut_with_no_retry_budget_is_not_announced_as_a_retry`. |
| F8 fit runs once, before compaction | Fixed | Fit moved out of `prepare_turn_loop` into `SessionProcessor::fit_tools_for_step`, run per step right after `maybe_compact_before_send`; the effective prompt, definitions and write-capable set live on `TurnState` and are updated only when the drop set changes. `ToolsSent` is published after the fit. Test: `test_processor_more_paths::test_mcp_tools_survive_when_compaction_brings_the_request_under_budget`. |
| F9 prompt rebuilt twice when tools drop | Fixed | `build_turn_system_prompt` split into `collect_turn_prompt` (once per turn: file tree, skills, memory, initiatives, spec, git, forge) and `TurnPrompt::render(&excluded)` (cheap per drop set). The unused wrapper was removed. |

Claims checked for F8/F9: **targeted** - the fit now sees the post-compaction history and re-runs each step; the prompt context is collected once per turn and only re-rendered when the drop set changes. **No new defect** - the drop set is still `fit.dropped` (MCP-only), an over-budget request still keeps every tool and says so (`fits()` is consulted for the full surface), and `write_capable_tools` is recomputed from the surface actually sent. **Behaviour unchanged** - on a turn that fits, the prompt, tool list and event sequence are identical; only the ordering inside a step changed (`ToolsSent` now after the fit) and a turn that cannot fit no longer loses tools.

Verification: `cargo fmt --check` clean; `cargo clippy -p codemason-agent -p codemason-llm --all-targets` clean apart from the pre-existing `redundant_pub_crate` in `drift/watch.rs` (CI passes `-A clippy::redundant_pub_crate`); nextest 196 processor/loop/forge/subagent tests + 412 `codemason-agent --lib` tests + 17 `codemason-llm` Responses tests pass; the six `scripts/check-*` guards pass.

Not fixed (needs_validation, confidence 50): all other findings stay open pending the answers in "Open questions".

## Low-severity findings fixed (second pass, uncommitted)

All 14 low-severity (confidence 50) findings were addressed; the one medium confidence-50 finding (Codex `reasoning.effort: "none"`) stays open because it needs a backend answer.

| Finding | Change | Test |
| --- | --- | --- |
| A19 vision from `input_modalities` only | `parse_account_model_entry` treats an absent field as vision-capable (matching the fallback catalog); an explicit list without `image` still means text-only. | `test_parse_account_models_sets_vision_from_input_modalities` (updated). |
| B15 `gpt-5.6-*` fallback `max_context_window: 872_000` | gpt-5.6 entries carry `None` (the gpt-6.x 872,000 figure is the only known one); live discovery supplies the real maximum. | `test_fallback_catalog_gpt_5_6_carries_no_advertised_maximum`. |
| C12 fallback picker row missing the max window | `selected_model_fallback_entries` fills `max_context_window` from `ProviderRegistry::resolve_model` when the catalog knows the model. | `test_model_picker_fallback_window::fallback_picker_row_carries_the_advertised_max_context_window`. |
| B2 2.4 ratio applied to every provider | `request_fit_chars_per_token(provider_id)`: Codex measured 2.4, others use `CHARS_PER_TOKEN` (their over-window failure is a loud error the loop compacts on). | `test_request_fit_limits_apply_the_codex_measurements_only_to_codex`. |
| A10/B3 380-definition cap applied to every provider | `request_fit_max_tools(provider_id)`: 380 only for `openai_account`, `usize::MAX` otherwise. | same test. |
| A7 only `mcp_*` droppable | `is_droppable_tool` accepts `mcp_*` and `plugin_*`; notice wording changed to "optional tool definition(s)". | `test_fit_mcp_tools_to_budget_drops_plugin_definitions_but_never_builtins`. |
| A14/B8 alias spellings bypass filters | `fit_mcp_tools_to_budget` and `filter_forge_tools` resolve an advertised alias through `AliasTable` before deciding. | `test_fit_mcp_tools_to_budget_drops_alias_spellings_of_dropped_definitions`, `filter_forge_tools_withholds_alias_spellings_of_the_other_forges_tools`. |
| C9 per-tool rounded drop cost drift | the drop loop re-measures from the remaining bytes, stopping on the same estimate it reports. | `test_fit_mcp_tools_to_budget_drops_until_the_recomputed_estimate_fits`. |
| A3/C6 `response.incomplete` never yields `Usage` | non-refusal incomplete frames yield `StreamEvent::Usage` when both counters are present. | `test_codex_client_incomplete_with_usage_still_finishes_as_length` (assertion added). |
| A4/B10/C5 `output_item.done` never emits `ToolCallStart` | the done arm opens the call when no start was emitted yet. | `test_codex_client_output_item_done_alone_opens_the_call`. |
| A5/C4 done frame ignored after any delta | `delta_args` accumulates the argument text; a done frame contributes the whole string or the missing suffix. | `test_codex_client_done_frame_completes_the_arguments_after_deltas`. |
| A6/B11 `responses_call_id` precedence | resolves through the item-id map first, then `call_id`, then the item id. | `test_codex_client_call_id_from_the_item_map_wins_over_a_frame_call_id`. |
| A16/B13 retry fired on synthesised truncation / silent EOF | the empty-truncated retry requires a provider-reported `Length`/`Truncation` cut. | `test_a_silent_eof_is_not_retried_with_reasoning_off`. |
| A13/C3 GHE classification vs `detect_repo` | `GitHubClient::detect_repo_with_hosts` accepts configured `vcs.github.hosts`; `helpers::detect_repo` passes them from `ToolContext::config`. (The self-hosted-GitLab half is consistent: without an instance URL the GitLab client cannot work.) | `test_detect_repo_with_hosts_accepts_a_configured_enterprise_host`. |

Separate fix (not from this review): `test_slash_commands::test_slash_mcp_list_shows_transport_and_endpoint` failed against the reordered `/mcp list` columns in the working tree; the expected cells were updated to transport=4, tools=5, endpoint=6.

Verification after this pass: `cargo fmt --check` clean; clippy clean on codemason-agent/llm/app-core/tools-vcs (only the pre-existing `redundant_pub_crate` in `drift/watch.rs`); nextest: codemason-llm 777 passed, codemason-tools-vcs 587 passed, codemason-agent 322 processor/loop/forge/subagent tests + 416 lib tests passed, codemason-app-core 278 model/slash/provider tests + the new picker test passed; six `check-*` guard scripts pass.

## Last open finding (A15/B9/C8) - confirmed by public documentation and fixed

The empty-truncated retry forced `ThinkingLevel::Off`, which `build_responses_request_body` encodes as `reasoning.effort: "none"`. Public sources confirm the Codex models reject that value:

- OpenAI API docs, Reasoning guide: "GPT-6 Astra does not support none reasoning effort. Setting reasoning.effort (Responses) or reasoning_effort (Chat Completions) to none returns HTTP 400."
- Microsoft Learn, Azure OpenAI reasoning models: "gpt-6.3-astra doesn't support none as a reasoning_effort value", rejected as `Unsupported value: 'reasoning_effort' does not support 'none' with this model`.
- Published per-model effort table: gpt-5.5 / gpt-5.4 / gpt-5.2 / gpt-5.1 accept `none`; **gpt-5.3-codex, gpt-5.2-codex, gpt-5.1-codex do not** (levels start at `low`, default `low`); the GPT-6 Codex catalog lists low/medium/high/xhigh/max.

So the retry, which runs on exactly those models after an empty `Length` cut, would have been answered with HTTP 400 and surfaced as a fatal error.

Fix: `retry_without_reasoning` now sends `ThinkingLevel::Low` (the lowest level every supported reasoning model declares) instead of `Off`, and the retry notice reads "retrying the request once at the lowest reasoning effort...". Test renamed and updated: `test_the_empty_truncated_retry_is_sent_at_the_lowest_reasoning_effort`.

Verification: `cargo fmt --check` clean; clippy clean on `codemason-agent` apart from the pre-existing `redundant_pub_crate`; nextest green for `test_empty_truncated_retry::` (5), `test_loop_steps*` and `test_processor_loop_paths::`.
