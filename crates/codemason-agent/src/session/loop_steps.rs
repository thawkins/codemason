//! Extracted setup and loop steps for `process_user_message` (T6.5).
//!
//! These methods split the 2,273-line `process_user_message` into named
//! steps per the REMPLAN.md plan. Each step is `<= ~400 lines`.
//! `process_user_message` in `processor.rs` becomes a thin orchestrator
//! that calls them in order.
//!
//! ## Step order
//!
//! 1. `Self::prepare_client` - resolve model / provider / API key / client.
//! 2. `Self::collect_turn_prompt` - collect the inputs the system prompt
//!    (`TurnPrompt`) is rendered from.
//! 3. `Self::build_turn_chat_messages` - load history, optionally compress,
//!    convert to `ChatMessage`s.
//! 4. (loop) `Self::call_llm_step` - call the LLM with retry + stream
//!    event handling.
//! 5. (loop) `Self::dispatch_tool_calls` - execute tool calls and collect
//!    results.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Result, bail};
use futures::StreamExt;
use tracing::debug;
use uuid::Uuid;

use codemason_types::cost::CostPurpose;

/// Upper bound on a single tool call's accumulated `args_json` (1 MiB).
///
/// Deltas past the cap are dropped so the malformed buffer fails the
/// dispatch-time JSON parse and the model receives a corrective error
/// instead of the accumulator growing without bound.
const MAX_TOOL_CALL_ARGS_BYTES: usize = 1024 * 1024;

/// Marker appended once when the args accumulator first trips the cap. The
/// appended text guarantees the dispatch-time JSON parse fails (so the model
/// still receives the corrective parse error) while making the truncation
/// visible in logs exactly once per call.
const TRUNCATED_ARGS_SENTINEL: &str = "\" __args_truncated__";

use crate::agent::AgentInfo;
use crate::cost::TurnMeter;
use crate::event::{Event, FinishReason};
use crate::llm::{ChatContent, ChatMessage, ChatRequest, StreamEvent, ToolDefinition};
use crate::session::history::{
    PendingToolCall, estimate_request_bytes_with_tool_bytes, history_to_chat_messages,
    history_version_of, is_permanent_llm_api_error, is_token_overflow_error_message,
    should_retry_stream_error, stream_has_meaningful_partial_output,
};
use crate::session::processor::SessionProcessor;
use crate::session::prompt_builders::{
    TOOL_CALLING_GUIDANCE, build_codeindex_guidance_section_active,
    build_codeindex_guidance_section_disabled, build_goal_loop_section,
    build_tool_reference_from_defs,
};
use crate::session::stream_buffer::StreamBuffer;
use crate::tool::TeamContext;

/// Returns once `flag` is set.
async fn cancelled(flag: &std::sync::atomic::AtomicBool) {
    while !flag.load(std::sync::atomic::Ordering::Relaxed) {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

/// Immutable per-turn context created by [`SessionProcessor::prepare_client`].
pub(crate) struct TurnClient {
    /// The agent's model reference (provider id + model id).
    pub model_ref: crate::agent::ModelRef,
    /// The client for the steps of the conversation.
    pub client: Arc<dyn crate::llm::LlmClient>,
    /// The same client, for compactions.
    pub compaction_client: Arc<dyn crate::llm::LlmClient>,
    /// The created LLM client. Its requests are not metered: a check that uses
    /// the turn's model wraps it for a purpose of its own.
    pub unmetered: Arc<dyn crate::llm::LlmClient>,
    /// The per-turn config wrapped in `Arc` for cheap cloning into `ToolContext`.
    pub session_config: Arc<codemason_config::Config>,
    /// The rules of the job this session works for, if any. `session_config` is
    /// then built from theirs.
    pub job_rules: Option<crate::session::job_rules::JobRules>,
    /// Parsed hook configs derived from `session_config.hooks`.
    pub parsed_hook_configs: Vec<crate::hooks::HookConfig>,
    /// The session's working directory.
    pub working_dir: PathBuf,
    /// Keeps the project's plugins open until the turn ends.
    pub _plugin_lease: Option<crate::plugin_host::PluginLease>,
    /// Team context for this session, if it participates in a team.
    pub team_context: Option<Arc<TeamContext>>,
    /// The declarative tool-name alias table for this turn (spec
    /// `uniformtools` FR-015).
    ///
    /// Built once per turn from `tools.aliases` rather than read on the
    /// dispatch path, so resolving an inbound spelling is a short linear scan
    /// over a handful of entries. Empty - the default, and therefore the
    /// pre-existing behaviour - means every name resolves against the registry
    /// alone, and [`resolve_inbound_tool_name`] returns `None` for every name.
    ///
    /// [`resolve_inbound_tool_name`]: crate::tool::alias_table::resolve_inbound_tool_name
    pub alias_table: crate::tool::alias_table::AliasTable,
    /// The tool registry for the session's project (spec MULTISESSION M8):
    /// the base registry, or the project's own when it opened its MCP
    /// servers. Every list, lookup and dispatch in the turn reads this one.
    pub tool_registry: Arc<crate::tool::ToolRegistry>,
}

impl TurnClient {
    /// Sends the requests of the turn through `meter` from now on.
    pub(crate) fn meter_with(&mut self, meter: &TurnMeter) {
        let wrap = |purpose| {
            meter.wrap(
                Arc::clone(&self.unmetered),
                &self.model_ref.provider_id,
                purpose,
            )
        };
        let (client, compaction_client) = (wrap(CostPurpose::Chat), wrap(CostPurpose::Compaction));
        self.client = client;
        self.compaction_client = compaction_client;
    }
}

/// Mutable state shared across loop iterations.
pub(crate) struct LoopState {
    /// Provider-facing chat messages (mutated each step: assistant + tool results appended).
    ///
    /// P-6: held as `Arc<Vec<ChatMessage>>` so the per-retry `ChatRequest`
    /// can share the history by refcount bump instead of cloning the entire
    /// `Vec` (including all tool-result `ContentPart`s) on every attempt.
    /// Mutation is performed via `Arc::make_mut`, which clones only when
    /// another `Arc` reference is still live - so an unchanged history is
    /// shared for free.
    pub chat_messages: Arc<Vec<ChatMessage>>,
    /// Hysteresis flag: compression already ran this turn.
    pub compressed_this_turn: bool,
    /// Hysteresis flag: a compaction attempt (success or failure) already ran
    /// this turn. Prevents repeated user-visible "compaction skipped" notices
    /// and wasted re-serialisation when the runner bails out.
    pub compaction_attempted_this_turn: bool,
    /// Last LLM-reported input token count (0 if provider omits usage).
    ///
    /// Mirrored from the stream's usage event so the step's own error paths see
    /// it; [`LlmStepResult::last_input_tokens`] is what the caller persists.
    pub last_reported_input_tokens: u64,
    /// Finish signal observed most recently this turn (the loop re-checks it
    /// on every step since a single step can contain several retry attempts).
    pub last_finish_reason: Option<FinishReason>,
    /// The turn's memoised request-token tally, lent for the step so the
    /// stream's usage write estimates its anchor incrementally instead of
    /// re-summing the whole history (AG3-13). Returned to the turn after the
    /// step.
    pub token_tracker: crate::compaction::estimator::RequestTokenTracker,
}

/// Result of [`SessionProcessor::call_llm_step`].
pub(crate) struct LlmStepResult {
    pub text_buffer: String,
    pub reasoning_buffer: String,
    /// FR-011: the provider's signature over `reasoning_buffer`, when it sent
    /// one. Persisted alongside the reasoning text so a profile that declares
    /// `echo_reasoning` can replay the signed block.
    pub reasoning_signature: Option<String>,
    pub tool_calls: Vec<PendingToolCall>,
    pub last_input_tokens: u64,
    pub last_output_tokens: u64,
}

/// The per-turn system-prompt inputs that do not depend on which MCP tool
/// definitions survive the request fit: the collected context on either side of
/// the tool reference, and the definitions that reference is rendered from.
///
/// Assembled once per turn by [`SessionProcessor::collect_turn_prompt`];
/// [`Self::render`] then produces the prompt for a step's excluded-tool set
/// without repeating the file-tree, skill, memory, initiative, spec or `git`
/// reads.
pub(crate) struct TurnPrompt {
    /// Everything before the tool reference: the base prompt, the goal loop
    /// section and the initiatives section.
    head: String,
    /// Everything after the tool reference: the question flow, the codeindex
    /// guidance, the tool-calling guidance, the team rules and the active spec.
    tail: String,
    /// The definitions the tool reference is rendered from (allowlist, loop
    /// tool set, sub-agent interactive filter and forge filter applied).
    effective_defs: Arc<Vec<ToolDefinition>>,
}

impl TurnPrompt {
    /// Render the system prompt for a step that excludes `excluded_tools`.
    ///
    /// The excluded names are the MCP bridge definitions dropped to fit the
    /// model's request window; the advertised tool reference must name the same
    /// surface the wire list carries.
    ///
    /// # Arguments
    ///
    /// * `excluded_tools` - names of the definitions not sent on the wire; an
    ///   empty set renders the full surface.
    ///
    /// # Returns
    ///
    /// The assembled system prompt, frozen into an `Arc<str>` (PERF-006).
    #[must_use]
    pub(crate) fn render(&self, excluded_tools: &std::collections::HashSet<String>) -> Arc<str> {
        // Sub-agents use the compact reference too: the full tool schemas are
        // already on the wire, and duplicating them as a detailed prose
        // reference added ~78k characters to every sub-agent request (enough
        // to exceed a 32k-context model before the task prompt). `/prompt
        // subagent` still renders the detailed form for inspection.
        let reference = if excluded_tools.is_empty() {
            build_tool_reference_from_defs(&self.effective_defs)
        } else {
            let kept: Vec<ToolDefinition> = self
                .effective_defs
                .iter()
                .filter(|d| !excluded_tools.contains(&d.name))
                .cloned()
                .collect();
            build_tool_reference_from_defs(&kept)
        };
        let mut prompt = String::with_capacity(self.head.len() + reference.len() + self.tail.len());
        prompt.push_str(&self.head);
        prompt.push_str(&reference);
        prompt.push_str(&self.tail);
        Arc::from(prompt)
    }
}

impl SessionProcessor {
    /// Resolve the model, provider, API key, base URL, and construct the LLM
    /// client for the turn. Also loads the config once (PERF-001), wraps it in
    /// `Arc` (PERF-009), and resolves the working directory + team context.
    ///
    /// `job_rules` are those that [`Self::job_rules`] has for the session.
    ///
    /// On any failure this ends the turn on the event bus with
    /// [`Self::publish_turn_error`] and returns `Err`.
    pub(crate) async fn prepare_client(
        &self,
        session_id: &str,
        user_msg_id: &str,
        agent: &AgentInfo,
        job_rules: Option<crate::session::job_rules::JobRules>,
        cancel_flag: &std::sync::atomic::AtomicBool,
    ) -> Result<TurnClient> {
        // PERF-001 / P-2: load the config once for the whole turn. The
        // `load_config_cached` helper caches the resolved config keyed by
        // the mtimes of every contributing file, so a session whose config
        // has not changed pays zero disk I/O on subsequent turns.
        // Resolve working directory. A deleted CWD falls back to `.` (never
        // an empty path, which would silently misdirect context collection).
        let working_dir = {
            self.session_manager.get_session(session_id)?.map_or_else(
                || {
                    std::env::current_dir().unwrap_or_else(|e| {
                        tracing::warn!(
                            error = %e,
                            "current_dir failed; using '.' as working directory",
                        );
                        std::path::PathBuf::from(".")
                    })
                },
                |s| s.directory,
            )
        };

        let cfg = match &job_rules {
            Some(rules) => Arc::clone(&rules.config),
            // MULTISESSION M6: the session's own project config, so a session
            // in another directory runs under that project's settings.
            None => self.load_config_for(&working_dir),
        };

        let model_ref = {
            if let Some(m) = agent.model.as_ref() {
                m.clone()
            } else {
                let err = format!("Agent '{}' has no model configured", agent.name);
                self.publish_turn_error(session_id, user_msg_id, &err);
                bail!("{err}");
            }
        };

        let provider = {
            match self.provider_registry.get(&model_ref.provider_id) {
                Some(p) => p,
                None => {
                    let err = format!("Provider '{}' not found", model_ref.provider_id);
                    self.publish_turn_error(session_id, user_msg_id, &err);
                    bail!("{err}");
                }
            }
        };

        let api_key = {
            match self.resolve_api_key(&model_ref.provider_id).await {
                Ok(k) => k,
                Err(e) => {
                    let err = e.to_string();
                    self.publish_turn_error(session_id, user_msg_id, &err);
                    return Err(e);
                }
            }
        };

        // For Copilot, pass the stored plan-specific API base URL
        let base_url = match model_ref.provider_id.as_str() {
            "copilot" => self
                .storage_op(|s| Ok(s.get_setting("copilot_api_base").ok().flatten()))
                .await
                .ok()
                .flatten(),
            "generic_openai" => {
                self.resolve_api_base(&cfg, "generic_openai", Some("GENERIC_OPENAI_API_BASE"))
                    .await
            }
            "azure_foundry" => {
                self.resolve_api_base(&cfg, "azure_foundry", Some("AZURE_AI_FOUNDRY_BASE"))
                    .await
            }
            "openai_account" => {
                self.resolve_api_base(
                    &cfg,
                    crate::provider::openai_account::OPENAI_ACCOUNT_PROVIDER_ID,
                    None,
                )
                .await
            }
            "azure_resource" => self
                .storage_op(|s| {
                    Ok(s.get_setting("azure_resource_last_selection")
                        .ok()
                        .flatten())
                })
                .await
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
                .and_then(|parsed| {
                    parsed
                        .get("endpoint")
                        .and_then(|v| v.as_str())
                        .map(String::from)
                })
                .filter(|s| !s.trim().is_empty()),
            _ => None,
        };
        tracing::info!(
            provider = %model_ref.provider_id,
            model = %model_ref.model_id,
            endpoint = %crate::sanitize::redact_secrets(&format!("{base_url:?}")),
            "creating LLM client"
        );
        let client = {
            // PERF-001: reuse the `cfg` loaded once at the top of the turn.
            let options = cfg.provider_client_options(&model_ref.provider_id, &model_ref.model_id);

            // H2: reuse a warm per-(provider,model,key) client across turns so
            // the connection pool (TLS, keep-alive) built by the provider's
            // `create_client` is amortised over the whole session instead of
            // being re-created on every turn.
            let cache_key = format!("{}/{}", model_ref.provider_id, model_ref.model_id);
            // The entry is reused only when it was built with the credentials
            // and base URL resolved for this turn; otherwise it is rebuilt and
            // replaced. The fingerprint covers the AWS credentials Bedrock
            // resolves inside `create_client`, which ignore `api_key`. That
            // resolution reads `~/.aws/credentials`, so it runs on the blocking
            // pool rather than on the async worker thread.
            let credential_fingerprint = {
                let provider_id = model_ref.provider_id.clone();
                let key_for_hash = api_key.clone();
                let options_for_hash = options.clone();
                tokio::task::spawn_blocking(move || {
                    codemason_llm::providers::bedrock_credentials::client_credential_fingerprint(
                        &provider_id,
                        &key_for_hash,
                        &options_for_hash,
                    )
                })
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(error = %e, "bedrock credential fingerprint task failed");
                    0
                })
            };
            let cached = self
                .llm_client_cache
                .read()
                .get(&cache_key)
                .and_then(|entry| entry.client_for(credential_fingerprint, base_url.as_deref()));
            if let Some(cached) = cached {
                cached
            } else {
                match provider
                    .create_client(&api_key, base_url.as_deref(), &options)
                    .await
                {
                    Ok(c) => {
                        let arc: Arc<dyn crate::llm::LlmClient> = Arc::from(c);
                        // R-21: Bound the LLM client cache so cycling
                        // through many models does not accumulate one
                        // `reqwest::Client` (connection pool, TLS state)
                        // per model for the session lifetime.
                        {
                            let mut cache = self.llm_client_cache.write();
                            const MAX_LLM_CLIENTS: usize = 8;
                            // A rebuilt entry replaces its own slot, so only a
                            // new key needs room.
                            if cache.len() >= MAX_LLM_CLIENTS && !cache.contains_key(&cache_key) {
                                // Evict an arbitrary entry (HashMap has no
                                // ordering, so this is effectively random).
                                if let Some(key) = cache.keys().next().cloned() {
                                    cache.remove(&key);
                                }
                            }
                            cache.insert(
                                cache_key,
                                crate::session::processor::CachedLlmClient::new(
                                    Arc::clone(&arc),
                                    credential_fingerprint,
                                    base_url.as_deref(),
                                ),
                            );
                        }
                        arc
                    }
                    Err(e) => {
                        let err = e.to_string();
                        self.publish_turn_error(session_id, user_msg_id, &err);
                        return Err(e);
                    }
                }
            }
        };

        // Resolve team context with 5-second cache (M8-T1).
        let team_context = {
            const TEAM_CONTEXT_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(5);
            let session_key = session_id.to_string();
            let cached = {
                let cache = self.team_context_cache.read();
                cache.get(&session_key).cloned()
            };
            if let Some((ctx, fetched_at)) = cached
                && fetched_at.elapsed() < TEAM_CONTEXT_CACHE_TTL
            {
                Some(Arc::new(ctx))
            } else {
                let resolved = crate::session::history::resolve_team_context_for_session(
                    session_id,
                    &working_dir,
                );
                if let Some(arc) = resolved.as_ref() {
                    let mut cache = self.team_context_cache.write();
                    cache.insert(session_key, ((**arc).clone(), std::time::Instant::now()));
                } else {
                    let mut cache = self.team_context_cache.write();
                    cache.remove(&session_key);
                }
                resolved
            }
        };

        // PERF-009 / P-2: `load_config_cached` already returns an `Arc<Config>`,
        // so we reuse it directly instead of re-wrapping.
        //
        // FR-033: a run of a config job installs a per-session execution-backend
        // override before its first turn; a session created in a project with
        // its own backend runs on that. Either is applied here so the whole
        // turn (and every tool dispatch in it) uses it, the run's winning. A
        // session with neither keeps the shared `Arc` unchanged so the common
        // path stays allocation-free.
        let session_config: Arc<codemason_config::Config> =
            match self.session_config_for(&cfg, session_id).await {
                Ok(config) => config,
                Err(e) => {
                    self.publish_turn_error(session_id, user_msg_id, &format!("{e:#}"));
                    return Err(e);
                }
            };
        // FR-033: configured hooks run first, then hooks contributed by enabled
        // plugins, so a user's own hooks always precede a plugin's at the same
        // trigger.
        let parsed_hook_configs = {
            let configured = crate::hooks::parse_hook_configs(&session_config.hooks);
            let plugin_hooks = codemason_plugins::scanned_plugin_hooks(
                &crate::skill::plugin_store_dirs(&working_dir),
            );
            let merged = crate::hooks::merge_hook_configs(&configured, &plugin_hooks);
            // FR-028: report a hook whose `matcher` names only a retired
            // spelling. The headless surfaces (`codemason run`, the server, ACP)
            // have no separate load step, so the point where a turn's hooks are
            // built is their load. The ledger makes this free once the TUI has
            // already reported the same entry, so a per-turn call does not
            // repeat the warning.
            crate::hooks::report_retired_matcher_spellings_once(&merged);
            merged
        };

        // Fire on_session_start hook when this is the first message. A
        // storage error defaults to "messages exist" (the conservative
        // choice: suppresses duplicate hook firing) and is logged.
        let has_prior_messages = {
            match self
                .session_manager
                .storage()
                .has_assistant_messages(session_id)
            {
                Ok(exists) => exists,
                Err(e) => {
                    tracing::warn!(
                        session_id = %session_id,
                        error = %e,
                        "has_assistant_messages failed; assuming history exists so \
                         on_session_start does not re-fire",
                    );
                    true
                }
            }
        };
        if !has_prior_messages {
            crate::hooks::fire_hooks(
                &parsed_hook_configs,
                crate::hooks::HookTrigger::OnSessionStart,
                &working_dir,
                &[],
            );
        }

        // FR-015: build the alias table once for this turn, and report any entry
        // whose target this build does not register *once* per process (FR-031) -
        // a plugin or MCP tool may be bridged after the configuration loaded, so
        // the target cannot be refused at load time and is refused when used
        // instead.
        let alias_table =
            crate::tool::alias_table::AliasTable::from_tools_config(&session_config.tools);
        // A cancelled turn stops waiting; the loop's first check then ends it.
        let plugin_lease = tokio::select! {
            lease = self.plugins_ready_under(session_id, &working_dir, job_rules.as_ref()) => Some(lease),
            () = cancelled(cancel_flag) => None,
        };
        let tool_registry = self.tool_registry_under(&working_dir, job_rules.as_ref());
        alias_table.report_unresolved_targets_once(&tool_registry);

        // FR-017: the payload trace is process-wide, so it is set here - once per
        // turn, from the turn's resolved config (after the backend override
        // above, so what is read is what the turn runs with). A config change
        // therefore takes effect on the next turn, and a default config leaves
        // every provider writing nothing at all.
        codemason_llm::provider::wire::trace::set_enabled(session_config.tools.wire_trace);

        Ok(TurnClient {
            model_ref,
            client: Arc::clone(&client),
            compaction_client: Arc::clone(&client),
            unmetered: client,
            session_config,
            job_rules,
            parsed_hook_configs,
            working_dir,
            team_context,
            alias_table,
            tool_registry,
            _plugin_lease: plugin_lease,
        })
    }

    /// Collect the per-turn system-prompt inputs: the base prompt with its goal
    /// and initiative sections, everything that follows the tool reference
    /// (question flow, codeindex guidance, tool-calling guidance, team rules,
    /// active spec), and the tool definitions the reference is rendered from.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session whose loop spec, goal and active spec are
    ///   read.
    /// * `agent` - the agent profile the prompt is written for.
    /// * `session_config` - the turn's resolved config (skills, memory, tools).
    /// * `working_dir` - the checkout whose files, git state and README are
    ///   summarised.
    /// * `team_context` - the team membership, when the session is in a team.
    /// * `alias_table` - the tool alias table the advertised names come from.
    /// * `tool_registry` - the tools the session has.
    ///
    /// # Returns
    ///
    /// The collected prompt inputs, renderable once per drop set.
    pub(crate) async fn collect_turn_prompt(
        &self,
        session_id: &str,
        agent: &AgentInfo,
        model_ref: &crate::agent::ModelRef,
        session_config: &codemason_config::Config,
        working_dir: &std::path::Path,
        team_context: Option<&Arc<TeamContext>>,
        alias_table: &crate::tool::alias_table::AliasTable,
        tool_registry: &crate::tool::ToolRegistry,
    ) -> Result<TurnPrompt> {
        let is_subagent = agent.mode == crate::agent::AgentMode::Subagent;
        // Load skill registry for system prompt injection. C-001: the
        // registry is cached keyed by skill-directory mtimes, so this only
        // touches disk on the first turn (or when a skill directory changes).
        let skill_registry = { self.skill_registry(working_dir, &session_config.skill_dirs) };
        let (git_status, readme, agents_md, file_tree) =
            { crate::agent::collect_prompt_context(working_dir).await };
        let memory_section = {
            let wd = working_dir.to_path_buf();
            let storage = Arc::clone(self.session_manager.storage());
            let memory_cfg = session_config.memory.clone();
            spawn_blocking_section(move || {
                crate::agent::build_memory_prompt_section(&wd, Some(&storage), Some(&memory_cfg))
            })
            .await
        };
        // jcodeport spec M8 (T-070): surface active durable initiatives on every
        // turn so the agent stays aware of long-term goals across sessions.
        let initiatives_section = {
            let wd = working_dir.to_path_buf();
            let storage = Arc::clone(self.session_manager.storage());
            spawn_blocking_section(move || {
                crate::tool::initiative::build_initiatives_prompt_section(&storage, &wd)
            })
            .await
        };
        let mut head = {
            crate::agent::build_system_prompt_with_storage_and_memory_and_config(
                agent,
                working_dir,
                if is_subagent { "" } else { &file_tree },
                skill_registry.as_ref(),
                Some(&git_status),
                if is_subagent { Some("") } else { Some(&readme) },
                Some(&agents_md),
                Some(self.session_manager.storage()),
                Some(&session_config.memory),
                Some(&memory_section),
                Some(&session_config),
            )
        };

        let allowed_set = crate::tool::build_allowed_tool_set(agent.offered_tools().as_deref());
        // T-016 (FR-006): compose the structured goal section once per loop
        // turn so the model knows its success state, verification command,
        // scope, constraints, and budget before the first action.
        let goal_section = {
            let spec = self.active_loop_specs.read().await.get(session_id).cloned();
            spec.as_deref().map(build_goal_loop_section)
        };
        if let Some(section) = goal_section {
            head.push_str(&section);
        }
        // T-009 (FR-008): when a goal-driven loop with a configured tool set
        // is active, the system-prompt tool reference is restricted to that
        // set plus the mandatory safety tools - matching the filtered tool
        // definitions sent on the wire.
        let loop_tool_set: Option<std::collections::HashSet<String>> = {
            let specs = self.active_loop_specs.read().await;
            specs
                .get(session_id)
                .filter(|spec| spec.has_tool_set())
                .map(|spec| {
                    if spec
                        .tool_set
                        .iter()
                        .any(|entry| crate::tool::allowed_tools::is_any_tool_entry(entry))
                    {
                        // `any` (any case) names every tool: an empty set is the
                        // shape in which the filter admits everything (FR-029).
                        return std::collections::HashSet::new();
                    }
                    let mut allowed: std::collections::HashSet<String> =
                        spec.tool_set.iter().cloned().collect();
                    for name in crate::session::loop_state::LOOP_ALWAYS_ALLOWED_TOOLS {
                        allowed.insert((*name).to_string());
                    }
                    for name in crate::tool::always_allowed_tool_names() {
                        allowed.insert(name.to_string());
                    }
                    allowed
                })
        };
        let effective_defs: Arc<Vec<ToolDefinition>> = if allowed_set.is_empty()
            && loop_tool_set.is_none()
        {
            // FR-015: `tools.expose_alias_names` advertises each alias
            // spelling alongside its canonical name, so the prompt's tool
            // reference lists exactly the names the wire list carries.
            self.system_prompt_cache()
                .get_tool_definitions(
                    tool_registry,
                    &alias_table,
                    session_config.tools.expose_alias_names,
                )
                .unwrap_or_else(|| {
                    alias_table.outbound_definitions(
                        &tool_registry.definitions(),
                        session_config.tools.expose_alias_names,
                    )
                })
        } else {
            // One fused pass: the agent allowlist (when non-empty) and the
            // loop tool set (when configured) both filter in a single
            // iteration, avoiding an intermediate allocation. An advertised
            // alias spelling is filtered by the name it is advertised under,
            // matching the wire list the same allowlist shapes.
            alias_table
                .outbound_definitions(
                    &tool_registry.definitions(),
                    session_config.tools.expose_alias_names,
                )
                .iter()
                .filter(|d| {
                    (allowed_set.is_empty() || crate::tool::is_allowed_tool(&d.name, &allowed_set))
                        && loop_tool_set.as_ref().is_none_or(|allowed| {
                            allowed.is_empty()
                                || allowed.contains(d.name.as_str())
                                || crate::tool::is_allowed_tool(&d.name, allowed)
                        })
                })
                .cloned()
                .collect::<Vec<ToolDefinition>>()
                .into()
        };
        // Interactive-tool block (subagent): interactive tools are removed
        // from the advertised tool reference so a sub-agent is never told to
        // ask a user it does not have.
        let effective_defs: Arc<Vec<ToolDefinition>> = if is_subagent {
            Arc::new(
                effective_defs
                    .iter()
                    .filter(|d| !crate::session::permissions::is_interactive_tool(&d.name))
                    .cloned()
                    .collect(),
            )
        } else {
            effective_defs
        };
        // Only the forge family the checkout belongs to is advertised, matching
        // the wire list `turn_tool_definitions` sends: the GitHub tools for a
        // GitHub remote, the GitLab tools for a GitLab one, and neither
        // otherwise.
        let forge = self.repo_forge_kind(working_dir, session_config).await;
        let effective_defs: Arc<Vec<ToolDefinition>> =
            crate::tool::filter_forge_tools(effective_defs, forge, alias_table);
        let backend = session_config.effective_execution_backend();
        let effective_defs = crate::tool::filter_editor_tools(effective_defs, backend, alias_table);
        let desk_withheld = crate::desk::is_withheld(session_id, self.session_manager.storage());
        let effective_defs =
            crate::tool::filter_desk_tool(effective_defs, desk_withheld, alias_table);

        // Lazy tool loading (spec `metatoolspec` FR-009, FR-012, FR-013): in
        // lazy mode the system prompt's tool reference and the deferred manifest
        // come from the session's cache epoch and are frozen for it, so a
        // `load_tools` call changes the tool array only - never the prompt. The
        // epoch is started here when the turn has not yet (with the same
        // filtered definitions the wire array would carry).
        let defers = match codemason_config::tools_lazy_load::mode() {
            codemason_config::LazyLoadMode::Off => false,
            codemason_config::LazyLoadMode::On => true,
            codemason_config::LazyLoadMode::Auto => {
                // FR-013: the `auto` decision needs the model's context window;
                // it is taken once per session and then reused.
                let context_window = self.resolve_context_window(model_ref).await;
                self.session_defers(
                    session_id,
                    tool_registry,
                    context_window,
                    effective_defs.as_slice(),
                )
            }
        };
        // FR-014: a lazy-resolution failure falls back to the eager prompt (no
        // manifest, the full tool reference) with one warning line on the
        // session, never a failed turn.
        let lazy_failure = if defers {
            crate::tool::lazy_load::resolve_failure()
        } else {
            None
        };
        if let Some(reason) = &lazy_failure {
            self.warn_lazy_fallback(session_id, reason);
        }
        let (effective_defs, deferred_manifest) = if !defers || lazy_failure.is_some() {
            (effective_defs, String::new())
        } else {
            let set = match tool_registry.adopted_sets().get(session_id) {
                Some(set) => Some(set),
                None => self.start_epoch(
                    session_id,
                    crate::tool::lazy_load::EpochReason::SessionStart,
                    tool_registry,
                    Arc::clone(&effective_defs),
                ),
            };
            match set {
                Some(set) => {
                    // The prompt's tool reference lists the base set (the
                    // epoch's frozen advertised surface), filtered with this
                    // turn's allowlist, loop and sub-agent rules.
                    let base: Vec<ToolDefinition> = set
                        .base_definitions()
                        .iter()
                        .filter(|d| {
                            (allowed_set.is_empty()
                                || crate::tool::is_allowed_tool(&d.name, &allowed_set))
                                && loop_tool_set.as_ref().is_none_or(|allowed| {
                                    allowed.is_empty()
                                        || allowed.contains(d.name.as_str())
                                        || crate::tool::is_allowed_tool(&d.name, allowed)
                                })
                                && !(is_subagent
                                    && crate::session::permissions::is_interactive_tool(&d.name))
                        })
                        .cloned()
                        .collect();
                    let base = crate::tool::filter_forge_tools(Arc::new(base), forge, alias_table);
                    let base = crate::tool::filter_editor_tools(base, backend, alias_table);
                    let base = crate::tool::filter_desk_tool(base, desk_withheld, alias_table);
                    (base, set.manifest().to_string())
                }
                None => (effective_defs, String::new()),
            }
        };
        if !initiatives_section.is_empty() {
            head.push_str(&initiatives_section);
        }
        if !deferred_manifest.is_empty() {
            head.push_str(&deferred_manifest);
        }
        let mut tail = String::new();

        // Interactive-tool block (subagent): do not advertise the question
        // flow to runs that have no user attached.
        if !is_subagent {
            tail.push_str(
                "\n## Question Tool Usage\n\
                 When you need to ask the user a question, use the `question` tool. \
                 If the answer should be one of a fixed set of choices, provide the `options` \
                 parameter as an array of strings. The user will see a multiple-choice dialog \
                 instead of a free-text input, which is faster and less error-prone.\n\n\
                 Example - multiple choice:\n\
                 ```\n\
                 question(question: \"Which build profile?\", options: [\"Debug\", \"Release\", \"Check only\"])\n\
                 ```\n\n\
                 Example - free-text input (no options):\n\
                 ```\n\
                 question(question: \"What is your name?\")\n\
                 ```\n\n",
            );
        }

        let code_index_active = self.code_index_for(&working_dir).is_some();
        let codeindex_section = {
            let cache = self.system_prompt_cache();
            cache
                .get_codeindex_guidance(code_index_active, |is_active| {
                    if is_active {
                        build_codeindex_guidance_section_active()
                    } else {
                        build_codeindex_guidance_section_disabled()
                    }
                })
                .unwrap_or_default()
        };
        tail.push_str(&codeindex_section);

        tail.push_str(TOOL_CALLING_GUIDANCE);

        if team_context.map(|tc| tc.is_lead).unwrap_or(false) {
            tail.push_str(
                "\n## Team Lead - Task Distribution Rules\n\n\
                 When you receive a request that involves a list of N independent items \
                 (e.g. N competitors, N modules, N documents), ALWAYS spawn **exactly one \
                 teammate per item** - never assign multiple items from the list to a single \
                 teammate.\n\n\
                 **Why:** Each teammate has a finite context window.  Assigning all items \
                 to one teammate will overflow its context and cause it to fail.\n\n\
                 **Rules:**\n\
                 1. **Count first.** Before spawning, enumerate the items to process.\n\
                 2. **One teammate per item.** Spawn one `team_spawn` call per item in the \
                    same response turn (all in parallel).\n\
                 3. **Bounded prompt per teammate.** Each teammate's `prompt` must reference \
                    **only its one assigned item** - never a list.  Keep the prompt under \
                    ~500 words; link to files rather than pasting large content.\n\
                 4. **Pre-assign tasks.** When spawning, always include `task_id` parameter \
                    to pre-claim the work item on the teammate's behalf. This ensures they \
                    start with a claimed task and can focus on work instead of claiming.\n\
                    **IMPORTANT:** Only spawn teammates for tasks that are claimable (no \
                    unsatisfied dependencies). If a task has blockers, wait for its dependencies \
                    to complete first, then spawn its teammate later.\n\
                 5. **Then wait.** After all spawns, call `team_wait` once to block until \
                    all teammates report idle or complete.\n\
                 6. **Synthesise.** Read each teammate's output and combine results yourself.\n\
                 7. **Iterate if needed.** If you have more items than available teammates, \
                    distribute in waves - spawn a batch, wait, synthesise, then spawn the \
                    next batch with freshly-idle teammates.\n\n\
                 **Example - analysing 3 competitors A, B, C:**\n\
                 ```\n\
                 team_spawn(teammate_name: \"analyst-A\", task_id: \"s1\", prompt: \"Analyse competitor A only ...\")\n\
                 team_spawn(teammate_name: \"analyst-B\", task_id: \"s2\", prompt: \"Analyse competitor B only ...\")\n\
                 team_spawn(teammate_name: \"analyst-C\", task_id: \"s3\", prompt: \"Analyse competitor C only ...\")\n\
                 team_wait()\n\
                 ```\n\
                 Never: `team_spawn(prompt: \"Analyse competitors A, B, and C ...\")`\n\n\
                 **Critical:** The `team_spawn` tool **rejects multi-item prompts**. If your \
                 prompt contains patterns like \"1.\", \"2.\", \"- Item\", or \"and\" joining multiple \
                 items, the spawn will fail. This is intentional - it forces correct distribution.\n\n",
            );
        } else if team_context.is_some() {
            tail.push_str(
                "\n## Teammate - Task Workflow\n\n\
                 You are a member of a team. Always follow this workflow:\n\n\
                 **CRITICAL:** Before starting any work:\n\
                 1. Call `team_task_claim` to claim your assigned task. This returns the task ID \
                    and details.\n\
                 2. Perform the work described in the task.\n\
                 3. Call `team_task_complete(task_id)` with the task ID you claimed in step 1 - \
                    **never guess or try to complete a different task**.\n\
                 4. Call `team_idle` to signal you are done and ready for new assignments.\n\n\
                 If the task cannot be done, skip step 3 and call `team_idle` with \
                 `gave_up_reason` saying why: that cancels the task. Never do that for \
                 finished work.\n\n\
                 **Do NOT:**\n\
                 - Start work without calling `team_task_claim` first\n\
                 - Try to complete a task without its task_id\n\
                 - Complete a task that you did not claim\n\
                 - Go idle while you still have an uncompleted task assigned to you, \
                    unless you give it up with `gave_up_reason`\n\n\
                 If `team_task_claim` returns \"already has task\", complete that task first \
                 (step 3-4 above), then call `team_task_claim` again.\n\n",
            );
        }

        // Inject active spec context into the system prompt.
        let active_spec_opt = self.active_spec.read().await.clone();
        if let Some(ref active_spec_id) = active_spec_opt
            && let Some(ref spec_mgr) = self.spec_manager.get()
            && let Some(spec_id) = codemason_specs::spec::SpecId::new(active_spec_id)
        {
            // Rendered from disk every turn. SPEC.md's modification time cannot
            // key a cache of it: the tasks come from PLAN.md, and the time has
            // only one-second resolution.
            match spec_mgr.read_spec(&spec_id).await {
                Ok(spec) => {
                    tail.push_str(&format!(
                        "\n## Active Specification: {}\n\n\
                         **Status:** {}\n\
                         **Title:** {}\n\n\
                         ### Requirements\n\n",
                        spec.id,
                        spec.status.as_str(),
                        spec.title
                    ));
                    for req in &spec.requirements {
                        tail.push_str(&format!(
                            "- `{}` ({:?}) - {}\n",
                            req.id, req.template, req.text
                        ));
                    }
                    tail.push_str("\n### Tasks\n\n");
                    for task in &spec.tasks {
                        tail.push_str(&format!(
                            "- `{}` - {} ({})\n",
                            task.id,
                            task.title,
                            task.status.as_str()
                        ));
                    }
                    tail.push_str(
                        "\nWhen implementing this spec, use the spec_task_update tool to mark tasks as completed.\n",
                    );
                    tracing::info!(spec_id = %active_spec_id, "Injected active spec into system prompt");
                }
                Err(e) => {
                    tracing::warn!(spec_id = %active_spec_id, error = %e, "Failed to read active spec for prompt injection");
                }
            }
        }

        Ok(TurnPrompt {
            head,
            tail,
            effective_defs,
        })
    }

    /// Resolve the context window (tokens) of `model_ref`.
    ///
    /// Providers with a static catalogue answer from
    /// [`crate::provider::ProviderRegistry::resolve_model`]. Providers whose
    /// catalogue is empty (such as Ollama Cloud, whose models are discovered at
    /// runtime) answer from the persisted discovered-model cache the model
    /// picker reads, where the window the provider's own metadata reported is
    /// kept. When no window is known - a virtual Model Router, or a model never
    /// discovered - the 128,000-token default applies so compaction does not
    /// fire on the first turn (`context_window - buffer` underflowing to 0).
    pub(crate) async fn resolve_context_window(&self, model_ref: &crate::agent::ModelRef) -> usize {
        if let Some(window) = self
            .provider_registry
            .resolve_model(&model_ref.provider_id, &model_ref.model_id)
            .map(|m| m.context_window)
            .filter(|w| *w > 0)
        {
            return window;
        }
        self.discovered_model(model_ref)
            .await
            .map(|m| m.context_window)
            .filter(|w| *w > 0)
            .unwrap_or(128_000)
    }

    /// The most tokens a reply of the model may have, or `0` when unknown. The
    /// sources are those of [`Self::resolve_context_window`].
    ///
    /// # Arguments
    ///
    /// * `model_ref` - the provider and model to look up.
    pub(crate) async fn resolve_max_output(&self, model_ref: &crate::agent::ModelRef) -> usize {
        if let Some(max_output) = self
            .provider_registry
            .resolve_model(&model_ref.provider_id, &model_ref.model_id)
            .and_then(|m| m.max_output)
        {
            return max_output;
        }
        self.discovered_model(model_ref)
            .await
            .and_then(|m| m.max_output)
            .unwrap_or(0)
    }

    /// Whether the model takes pictures: as the user's config says, else unless it
    /// is known to take none. If one that is not known takes none, its provider
    /// refuses the request, which is then repeated without them.
    async fn takes_images(&self, turn: &TurnClient) -> bool {
        self.model_takes_images(&turn.model_ref, &turn.session_config)
            .await
    }

    /// [`Self::takes_images`] for a model outside a turn.
    pub(crate) async fn model_takes_images(
        &self,
        model_ref: &crate::agent::ModelRef,
        config: &codemason_config::Config,
    ) -> bool {
        let (provider_id, model_id) = (&model_ref.provider_id, &model_ref.model_id);
        let configured = config
            .provider
            .get(provider_id.as_str())
            .and_then(|provider| provider.models.get(model_id.as_str()))
            .and_then(|model| model.capabilities.as_ref());
        if let Some(capabilities) = configured {
            return capabilities.vision;
        }
        let registry = &self.provider_registry;
        let model = if provider_id == "ollama" {
            // Asked once per process: a stored list can be from before the app
            // asked Ollama for vision, and then calls every model blind.
            registry.resolve_model_async(provider_id, model_id).await
        } else if let Some(model) = registry.resolve_model(provider_id, model_id) {
            Some(model)
        } else {
            self.discovered_model(model_ref).await
        };
        !model.is_some_and(|model| model.is_known_blind())
    }

    /// The model's entry in the stored list of runtime-discovered models.
    async fn discovered_model(
        &self,
        model_ref: &crate::agent::ModelRef,
    ) -> Option<crate::provider::ModelInfo> {
        let provider_id = model_ref.provider_id.clone();
        let json = self
            .storage_op(move |s| s.get_discovered_models(&provider_id))
            .await
            .ok()??;
        match serde_json::from_str::<Vec<crate::provider::ModelInfo>>(&json) {
            Ok(models) => models.into_iter().find(|m| m.id == model_ref.model_id),
            Err(e) => {
                tracing::debug!(
                    provider_id = %model_ref.provider_id,
                    error = %e,
                    "ignoring unreadable discovered-model cache"
                );
                None
            }
        }
    }

    /// Load the session history and convert to provider-facing `ChatMessage`s
    /// with the per-session version cache (FR-006 / PERF-007).
    ///
    /// Returns `(chat_messages, last_reported_input_tokens, context_window,
    /// reported_anchor_estimate)`. The anchor is the local estimate of the
    /// request the reported count describes, so the turn can measure growth
    /// since that request rather than trusting the raw estimate (which charges
    /// every tool definition). Compression hysteresis lives in
    /// [`crate::session::loop_steps::LoopState`] (set by the LLM stage itself);
    /// the loader no longer reports it.
    pub(crate) async fn build_turn_chat_messages(
        &self,
        session_id: &str,
        _agent: &AgentInfo,
        model_ref: &crate::agent::ModelRef,
        _session_config: &codemason_config::Config,
    ) -> Result<(Arc<Vec<ChatMessage>>, u64, usize, Option<usize>)> {
        let mut history = {
            // P-1: route `get_messages` through `storage_op` so the SQLite
            // read runs on a dedicated blocking thread instead of stalling
            // the async runtime.
            let sid = session_id.to_string();
            self.storage_op(move |s| s.get_messages(&sid)).await?
        };
        // Only the newest compaction summary is meaningful: each compaction
        // anchors on the previous one, so every older summary is already merged
        // into it. The pre-send path only appends, so without this the
        // transcript builder replays one assistant turn per compaction. The
        // stored rows are untouched - `/compact prune` is the delete.
        super::history::drop_superseded_summaries(&mut history);

        let (last_reported_input_tokens, reported_anchor_estimate): (u64, Option<usize>) = {
            let session_state_lock = self
                .session_manager
                .as_ref()
                .session_state_cache(session_id);
            match session_state_lock.lock() {
                Ok(guard) => (
                    guard.last_reported_input_tokens(),
                    guard.reported_anchor_estimate(),
                ),
                Err(_) => {
                    tracing::warn!(session_id, "session_state cache lock poisoned");
                    (0, None)
                }
            }
        };

        // P-3: resolve the model's context window, including models the
        // provider discovers at runtime (which its static catalogue omits).
        let context_window = self.resolve_context_window(model_ref).await;

        // PERF-032/PERF-033: cache hits and stores are refcount operations on
        // the shared `Arc<Vec<ChatMessage>>`; a pure append (the history grew
        // and its cached prefix is unchanged) converts only the appended tail
        // and appends it, instead of rebuilding the whole transcript.
        let history_version = history_version_of(&history);
        let cached = {
            let session_state_lock = self
                .session_manager
                .as_ref()
                .session_state_cache(session_id);
            let mut state_guard = session_state_lock
                .lock()
                .map_err(|_| anyhow::anyhow!("session_state cache lock poisoned"))?;
            state_guard.cached_chat_messages_for_version(history_version)
        };
        let chat_messages = match cached {
            Some(messages) => messages,
            None => {
                // Try the append fast path before falling back to a full rebuild.
                let append = {
                    let session_state_lock = self
                        .session_manager
                        .as_ref()
                        .session_state_cache(session_id);
                    match session_state_lock.lock() {
                        Ok(mut state_guard) => state_guard.take_cached_for_append(&history),
                        Err(_) => None,
                    }
                };
                let built = match append {
                    Some((base, base_len)) => {
                        // `take_cached_for_append` moved the Arc out of the
                        // cache, so this unwrap never clones the whole vector.
                        let mut rebuilt =
                            Arc::try_unwrap(base).unwrap_or_else(|arc| (*arc).clone());
                        let tail = history_to_chat_messages(&history[base_len..]).await;
                        rebuilt.extend(tail);
                        let mut rebuilt = Arc::new(rebuilt);
                        super::history::drop_old_tool_images(&mut rebuilt);
                        rebuilt
                    }
                    None => Arc::new(history_to_chat_messages(&history).await),
                };
                let session_state_lock = self
                    .session_manager
                    .as_ref()
                    .session_state_cache(session_id);
                match session_state_lock.lock() {
                    Ok(mut state_guard) => {
                        state_guard.store_chat_messages_for_version(
                            Arc::clone(&built),
                            None,
                            history_version,
                        );
                        state_guard.record_history_base(&history);
                    }
                    Err(_) => {
                        tracing::warn!(session_id, "session_state cache lock poisoned");
                    }
                }
                built
            }
        };

        // P-3: return `context_window` so the orchestrator can reuse it
        // instead of resolving the identical value a second time, and the
        // anchor so the first pre-send check measures growth against the
        // request the provider's count describes.
        Ok((
            chat_messages,
            last_reported_input_tokens,
            context_window,
            reported_anchor_estimate,
        ))
    }

    /// Call the LLM with retry on transient failures, process stream events,
    /// and collect the response buffers. This is the largest single step
    /// in the agent loop.
    ///
    /// Returns the text/reasoning/tool-call buffers and token counts.
    pub(crate) async fn call_llm_step(
        &self,
        session_id: &str,
        agent: &AgentInfo,
        turn: &TurnClient,
        loop_state: &mut LoopState,
        tool_definitions: &Arc<Vec<ToolDefinition>>,
        system_prompt: &Arc<str>,
        context_window: usize,
    ) -> Result<LlmStepResult> {
        let max_retries = self.stream_config.max_retries;
        let backoff_secs = self.stream_config.retry_backoff_secs;
        let mut text_buffer = String::new();
        let mut reasoning_buffer = String::new();
        // FR-011: the provider's signature over `reasoning_buffer`, kept apart
        // from the text so the replayed signed block is byte-identical to the
        // one the provider signed.
        let mut reasoning_signature: Option<String> = None;
        let mut tool_calls: Vec<PendingToolCall> = Vec::new();
        let mut attempted_truncation_continuation = false;
        // An empty truncated reply is retried once (see `settle_finish_reason`).
        let mut attempted_empty_truncated_retry = false;
        // Armed by that retry: the retry is the one attempt that must not
        // resend the identical request. A cut that carried no content at all
        // came back empty because the reasoning pass spent the whole output
        // budget (the Codex backend answers `response.incomplete` with
        // `max_output_tokens` while thinking), so the retry is sent at the
        // lowest reasoning effort the model accepts instead of repeating the
        // same cut.
        let mut retry_without_reasoning = false;
        let mut last_input_tokens: u64 = 0;
        let mut last_output_tokens: u64 = 0;
        // Asked for each request: the model can change within a session.
        let has_images = super::history::tool_images_sent(&loop_state.chat_messages) > 0;
        if has_images
            && !self.takes_images(turn).await
            && let Some(messages) = crate::llm::without_tool_images(&loop_state.chat_messages)
        {
            loop_state.chat_messages = Arc::new(messages);
        }

        'retry: for attempt in 0..=max_retries {
            let mut saw_completed_tool_call = false;
            // True once the provider has opened ANY tool call this attempt.
            // FR-022 keys on "no complete call", not on "no start": a call
            // whose arguments were cut off mid-delta still opened, and its
            // truncated arguments are a dispatch problem the normal pipeline
            // reports, not a lost call.
            let mut tool_calls_ever_started = false;
            // Truncation-continuation pass (background sub-agents only).
            //
            // The default sub-agent path keeps buffers from the previous
            // attempt when retrying, so output is NOT cleared when this flag
            // is set: the continuation response Appends to the text recorded
            // so far rather than replacing it. The flag is cleared below as
            // soon as the continuation attempt consumed it, so a following
            // ordinary retry clears buffers as before.
            let is_truncation_continuation = attempted_truncation_continuation;
            if attempt > 0 && !is_truncation_continuation {
                text_buffer.clear();
                reasoning_buffer.clear();
                // FR-011: the signature belongs to the reasoning text that was
                // just discarded. Keeping it would pair a fresh block with the
                // previous attempt's signature, and a provider verifies the two
                // together - an echoed block whose signature covers different
                // text is rejected rather than merely unverified.
                reasoning_signature = None;
                tool_calls.clear();
                last_input_tokens = 0;
                last_output_tokens = 0;
                saw_completed_tool_call = false;
                tool_calls_ever_started = false;

                let wait_secs = attempt as u64 * backoff_secs;
                self.event_bus.publish(Event::AgentNotice {
                    session_id: session_id.to_string(),
                    message: format!(
                        "Retrying LLM request (attempt {}/{}), waiting {}s...",
                        attempt + 1,
                        max_retries + 1,
                        wait_secs
                    ),
                });
                {
                    tokio::time::sleep(std::time::Duration::from_secs(wait_secs)).await;
                }
            }

            // Build request (fresh for each attempt)
            // P-6: share the history by refcount bump instead of cloning
            // the entire `Vec<ChatMessage>` (including all tool-result
            // `ContentPart`s) on every retry attempt.
            let attempt_messages =
                build_attempt_messages(loop_state, &text_buffer, is_truncation_continuation);
            // Keep the reply-language rule next to the point of generation; the
            // copy is made only when a reminder is configured.
            let attempt_messages = match turn.session_config.response_language.as_deref() {
                Some(language) if !language.trim().is_empty() => {
                    let mut msgs = (*attempt_messages).clone();
                    crate::session::prompt_builders::append_language_reminder(
                        &mut msgs,
                        Some(language),
                    );
                    Arc::new(msgs)
                }
                _ => attempt_messages,
            };
            // Keep this attempt's request messages for the anchor estimate
            // below. A stream can report usage at any point, so the estimate is
            // computed lazily when it does rather than eagerly on every attempt;
            // `attempt_request` moves the original Arc into `chat()`, so take a
            // refcount bump now.
            let usage_anchor_messages = Arc::clone(&attempt_messages);
            let attempt_thinking = if retry_without_reasoning {
                retry_without_reasoning = false;
                // The lowest level every supported reasoning model declares.
                // No Codex or GPT-6 model accepts `reasoning.effort: "none"`
                // (gpt-6.3-astra answers HTTP 400 "does not support 'none' with
                // this model", and the gpt-5.x-codex family starts at "low"),
                // so the retry asks for the least reasoning the model will do
                // rather than a value it rejects.
                Some(codemason_types::ThinkingConfig::new(
                    codemason_types::ThinkingLevel::Low,
                ))
            } else {
                agent.thinking.clone()
            };
            let attempt_request = ChatRequest {
                model: turn.model_ref.model_id.clone(),
                messages: attempt_messages,
                tools: tool_definitions.clone(),
                temperature: agent.temperature,
                top_p: agent.top_p,
                max_tokens: None,
                system: Some(std::sync::Arc::clone(system_prompt)),
                options: (*agent.options).clone(),
                session_id: Some(session_id.to_string()),
                request_id: Some(Uuid::new_v4().to_string()),
                stream_timeout_secs: Some(self.stream_config.initial_response_timeout_secs),
                thinking: attempt_thinking,
            };
            self.event_bus.publish(Event::RequestStarted {
                session_id: session_id.to_string(),
                outbound_bytes: estimate_request_bytes_with_tool_bytes(
                    &attempt_request,
                    self.get_cached_tool_definition_bytes(),
                ),
            });
            // H4: surface provider progress so long `create_stream` waits do not
            // feel like hangs. A background task publishes an AgentNotice every 30s
            // after the first 30s, until the first stream event arrives.
            let first_event_arrived = Arc::new(AtomicBool::new(false));
            // R-1: Wrap the notice task in an `AbortOnDrop` guard so it is
            // aborted on every scope exit - including the `continue 'retry`
            // and `bail!` error paths below - not just the success path.
            let notice_handle = self.spawn_first_event_notice(
                session_id,
                &turn.model_ref.provider_id,
                &first_event_arrived,
            );
            // First-byte guard: bound the initial `chat()` await so a provider
            // that accepts the connection then goes silent cannot hang the loop
            // forever (the H4 progress notices would tick indefinitely). Only
            // ollama/ollama_cloud/copilot/openrouter wrap their own `.send()`;
            // every other provider (openai, anthropic, gemini, bedrock,
            // huggingface, azure, router, ...) has an unguarded send, and
            // `create_streaming_http_client` sets no request timeout. Owning the
            // budget here makes the retry path reachable for every provider.
            let initial_secs = self.stream_config.initial_response_timeout_secs;
            let mut stream = {
                let chat_result = match tokio::time::timeout(
                    std::time::Duration::from_secs(initial_secs),
                    turn.client.chat(attempt_request),
                )
                .await
                {
                    Ok(result) => result,
                    Err(_) => Err(anyhow::anyhow!(
                        "initial response timed out after {initial_secs}s"
                    )),
                };
                match chat_result {
                    Ok(s) => s,
                    Err(e) => {
                        // Else each later request would fail as well: the
                        // pictures stay in the conversation.
                        if attempt < max_retries
                            && super::history::may_refuse_images(&e.to_string())
                            && let Some(messages) =
                                crate::llm::without_tool_images(&loop_state.chat_messages)
                        {
                            loop_state.chat_messages = Arc::new(messages);
                            self.event_bus.publish(Event::AgentNotice {
                                session_id: session_id.to_string(),
                                message: format!(
                                    "The request with the pictures of tools was refused ({}). \
                                     Asking again without them.",
                                    crate::sanitize::redact_secrets(&e.to_string())
                                ),
                            });
                            continue 'retry;
                        }
                        // Returns only to retry; every other path bails.
                        self.handle_chat_failure(
                            session_id,
                            turn,
                            loop_state,
                            context_window,
                            attempt,
                            e.to_string(),
                        )
                        .await?;
                        continue 'retry;
                    }
                }
            };
            // Stop the H4 progress-notice task immediately now that the stream
            // has been created. The `AbortOnDrop` guard (R-1) also aborts on
            // scope exit, but we cancel here for promptness so the notice task
            // does not fire during stream processing.
            notice_handle.0.abort();

            let mut had_retryable_error = false;
            let mut first_stream_event_pending = true;
            let mut saw_finish_reason: Option<FinishReason> = None;
            let mut fatal_stream_error: Option<String> = None;
            let mut stream_buffer = StreamBuffer::new();
            {
                loop {
                    // Per-chunk stall safety net. The H1 optimisation assumed
                    // every provider wraps `stream.next()` in its own timeout,
                    // but only Ollama does - all other providers (OpenAI,
                    // Anthropic, Gemini, Bedrock, Copilot, Azure, Router, etc.)
                    // have an unguarded `stream.next().await` that hangs forever
                    // on a stalled connection (low CPU, no progress). We wrap the
                    // poll in `stream_config.timeout_secs` (default 120s) and
                    // synthesise a retryable `StreamEvent::Error` on timeout so
                    // the existing retry logic can re-attempt the call.
                    let stall_secs = agent
                        .stall_timeout_secs
                        .unwrap_or(self.stream_config.timeout_secs);
                    // Set when the poll below timed out. The stalled stream is
                    // never polled again: the synthesised error is handled and
                    // the read loop ends, so the retry / fatal checks after it
                    // run. Polling it again only timed out again, forever.
                    let mut stream_stalled = false;
                    let next_event = match tokio::time::timeout(
                        std::time::Duration::from_secs(stall_secs),
                        stream.next(),
                    )
                    .await
                    {
                        Ok(event) => event,
                        Err(_) => {
                            stream_stalled = true;
                            debug!(
                                stall_secs,
                                "Stream stalled - no data for {stall_secs}s, \
                                 treating as retryable error"
                            );
                            Some(StreamEvent::Error {
                                message: format!(
                                    "stream stalled - no data received for {stall_secs}s"
                                ),
                            })
                        }
                    };
                    if first_stream_event_pending {
                        if next_event.is_some() {
                            first_event_arrived.store(true, Ordering::Relaxed);
                        }
                        first_stream_event_pending = false;
                    }
                    let Some(event) = next_event else {
                        self.flush_stream_buffer(session_id, &mut stream_buffer);
                        break;
                    };
                    match event {
                        StreamEvent::TextDelta { text } => {
                            if let Some(flushed) = stream_buffer.push_text(&text) {
                                self.event_bus.publish(Event::TextDelta {
                                    session_id: session_id.to_string(),
                                    text: flushed,
                                });
                                stream_buffer.reset_timer();
                            }
                            text_buffer.push_str(&text);
                        }
                        StreamEvent::ReasoningStart => {}
                        StreamEvent::ReasoningDelta { text } => {
                            if let Some(flushed) = stream_buffer.push_reasoning(&text) {
                                self.event_bus.publish(Event::ReasoningDelta {
                                    session_id: session_id.to_string(),
                                    text: flushed,
                                });
                                stream_buffer.reset_timer();
                            }
                            reasoning_buffer.push_str(&text);
                        }
                        StreamEvent::ReasoningEnd => {}
                        // FR-011: the provider's signature over the block it
                        // just streamed. It is recorded apart from the
                        // reasoning text so the turn's history can echo the
                        // signed block back verbatim on the next step.
                        StreamEvent::ReasoningSignature { signature } => {
                            reasoning_signature = Some(signature);
                        }
                        StreamEvent::ToolCallStart { id, name } => {
                            self.flush_stream_buffer(session_id, &mut stream_buffer);
                            stream_buffer.reset_timer();
                            tool_calls_ever_started = true;
                            tool_calls.push(PendingToolCall {
                                id,
                                name,
                                args_json: String::new(),
                            });
                        }
                        StreamEvent::ToolCallDelta { id, args_json } => {
                            if let Some(tc) = tool_calls.iter_mut().find(|t| t.id == id) {
                                append_tool_call_args(tc, &args_json);
                            }
                        }
                        StreamEvent::ToolCallEnd { id } => {
                            if let Some(_tc) = tool_calls.iter().find(|t| t.id == id) {
                                saw_completed_tool_call = true;
                            }
                        }
                        StreamEvent::Usage {
                            input_tokens,
                            output_tokens,
                        } => {
                            last_output_tokens = output_tokens;
                            // Anthropic and Bedrock emit a second, output-only
                            // usage event (`message_delta`) carrying
                            // `input_tokens: 0`. A zero input count means "not
                            // reported in this event", so it must not overwrite
                            // the real count from `message_start`.
                            if input_tokens > 0 {
                                last_input_tokens = input_tokens;
                                // Persist the count now, while the request it
                                // describes is still known - a stream can report
                                // usage and then fail, and `call_llm_step` then
                                // returns through the error path without the
                                // caller ever reaching its own write. The count
                                // is already published to the frontend, so
                                // discarding it left the next turn with a stale
                                // figure (or the tool-heavy local estimate) and
                                // compacted prematurely.
                                //
                                // The anchor is written beside it, from this
                                // attempt's own request, so the persisted pair
                                // describes one request even when the stream
                                // fails before the caller reaches its own
                                // write. It is dropped when `auto` is off, for
                                // the same reason the post-exchange write drops
                                // it: a pair whose halves describe different
                                // requests would double-count growth once
                                // `auto` is turned back on.
                                let anchor = turn.session_config.compaction.auto.then(|| {
                                    loop_state.token_tracker.estimate(
                                        Some(system_prompt.as_ref()),
                                        &usage_anchor_messages,
                                        tool_definitions,
                                        self.get_cached_tool_definition_bytes(),
                                    )
                                });
                                loop_state.last_reported_input_tokens = input_tokens;
                                self.persist_reported_input_tokens(
                                    session_id,
                                    input_tokens,
                                    anchor,
                                );
                            }
                            self.event_bus.publish(Event::TokenUsage {
                                session_id: session_id.to_string(),
                                input_tokens,
                                output_tokens,
                            });
                        }
                        // Only of use for costing: the meter of the client has them.
                        StreamEvent::UsageDetails { .. } | StreamEvent::ServedBy { .. } => {}
                        StreamEvent::Error { message } => {
                            // Redact once at receipt: the message is published
                            // as AgentNotice/AgentError and passed as
                            // CODEMASON_ERROR to OnError hooks, not only logged.
                            let message = crate::sanitize::redact_secrets(&message);
                            debug!("Stream error (attempt {}): {}", attempt + 1, message);
                            let has_meaningful_partial_output =
                                stream_has_meaningful_partial_output(
                                    &text_buffer,
                                    &reasoning_buffer,
                                    saw_completed_tool_call,
                                );
                            match self
                                .handle_stream_error(
                                    session_id,
                                    turn,
                                    loop_state,
                                    context_window,
                                    attempt,
                                    message,
                                    has_meaningful_partial_output,
                                )
                                .await
                            {
                                StreamErrorAction::Retry => had_retryable_error = true,
                                StreamErrorAction::KeepPartial => {}
                                StreamErrorAction::Fatal(message) => {
                                    fatal_stream_error = Some(message);
                                }
                            }
                            if stream_stalled {
                                self.flush_stream_buffer(session_id, &mut stream_buffer);
                                break;
                            }
                        }
                        StreamEvent::RateLimit {
                            requests_used_pct,
                            tokens_used_pct,
                        } => {
                            let percent = requests_used_pct.or(tokens_used_pct);
                            if let Some(pct) = percent {
                                self.event_bus.publish(Event::QuotaUpdate {
                                    session_id: session_id.to_string(),
                                    percent: pct,
                                });
                            }
                        }
                        StreamEvent::Finish { reason } => {
                            // Providers may emit a second, generic
                            // `Finish { Stop }` for the SSE `[DONE]` sentinel
                            // after the real finish (e.g. `ToolUse`, `Length`)
                            // already arrived. Keep the first specific reason;
                            // only let a plain `Stop` fill an empty slot so the
                            // caller can distinguish tool-use turns from clean
                            // stops.
                            match &saw_finish_reason {
                                Some(existing) if !matches!(existing, FinishReason::Stop) => {}
                                _ => saw_finish_reason = Some(reason),
                            }
                        }
                    }
                }
            }

            if had_retryable_error {
                // A retry loop due to a transient error; the truncation
                // continuation flag is only consumed when we have real
                // text output to append to, so leave it armed if the
                // buffer is still empty.
                if text_buffer.trim().is_empty() {
                    attempted_truncation_continuation = false;
                }
                continue 'retry;
            }

            // A fatal stream error ends the attempt before the finish-reason
            // settlement runs: the stream never completed, so there is no
            // finish to settle (the empty-truncated retry in
            // `settle_finish_reason` would otherwise swallow the failure and
            // resend the request).
            if let Some(error) = fatal_stream_error {
                let error_message = error.clone();
                crate::hooks::fire_hooks(
                    &turn.parsed_hook_configs,
                    crate::hooks::HookTrigger::OnError,
                    &turn.working_dir,
                    &[("CODEMASON_ERROR", &error_message)],
                );
                bail!(
                    "LLM stream failed (attempt {}): {}",
                    attempt + 1,
                    error_message
                );
            }

            let was_empty_truncated_retry = attempted_empty_truncated_retry;
            if self.settle_finish_reason(
                session_id,
                turn,
                agent,
                loop_state,
                saw_finish_reason,
                tool_calls_ever_started,
                &tool_calls,
                &text_buffer,
                &mut attempted_truncation_continuation,
                &mut attempted_empty_truncated_retry,
                attempt < max_retries,
            ) {
                // The flag flipping false -> true names the empty-truncated
                // retry: the next attempt drops reasoning rather than
                // resending the request that was just cut with nothing in it.
                if !was_empty_truncated_retry && attempted_empty_truncated_retry {
                    retry_without_reasoning = true;
                }
                continue 'retry;
            }

            break;
        }

        // Capture the LLM-reported input token count for the next
        // iteration's threshold check.
        if last_input_tokens > 0 {
            loop_state.last_reported_input_tokens = last_input_tokens;
        }

        self.recover_narrated_tool_calls(
            session_id,
            &mut tool_calls,
            &mut text_buffer,
            &mut reasoning_buffer,
        );

        Ok(LlmStepResult {
            text_buffer,
            reasoning_buffer,
            reasoning_signature,
            tool_calls,
            last_input_tokens,
            last_output_tokens,
        })
    }

    /// H4: publish an `AgentNotice` every 30s, after the first 30s, until the
    /// first stream event arrives, so a long `create_stream` wait does not look
    /// like a hang. R-1: the returned guard aborts the task on every scope exit.
    fn spawn_first_event_notice(
        &self,
        session_id: &str,
        provider_id: &str,
        first_event_arrived: &Arc<AtomicBool>,
    ) -> crate::session::AbortOnDrop {
        use crate::session::AbortOnDrop;
        let event_bus = Arc::clone(&self.event_bus);
        let session_id = session_id.to_string();
        let first_event_arrived = Arc::clone(first_event_arrived);
        let provider_id = provider_id.to_string();
        AbortOnDrop(tokio::spawn(async move {
            let interval = std::time::Duration::from_secs(30);
            let mut elapsed = 0u64;
            loop {
                tokio::time::sleep(interval).await;
                elapsed += 30;
                if first_event_arrived.load(Ordering::Relaxed) {
                    break;
                }
                let message = if elapsed == 30 && provider_id == "ollama" {
                    "Waiting for model response (Ollama may be loading the model)...".to_string()
                } else {
                    format!("Waiting for model response... ({elapsed}s)")
                };
                event_bus.publish(Event::AgentNotice {
                    session_id: session_id.clone(),
                    message,
                });
            }
        }))
    }

    /// Handle a failed `chat()` call (no stream was opened).
    ///
    /// Returns `Ok(())` when the attempt should be retried - after an emergency
    /// overflow compaction (FR-004) or a plain "will retry" notice - and an
    /// error once the failure is permanent or the retry budget is spent.
    async fn handle_chat_failure(
        &self,
        session_id: &str,
        turn: &TurnClient,
        loop_state: &mut LoopState,
        context_window: usize,
        attempt: u32,
        error_message: String,
    ) -> Result<()> {
        // Redact once at receipt: the same text is published to the
        // transcript/log (AgentNotice/AgentError) and passed as CODEMASON_ERROR
        // to OnError hooks, not only logged.
        let error_message = crate::sanitize::redact_secrets(&error_message);
        let max_retries = self.stream_config.max_retries;
        debug!(
            "LLM call failed (attempt {}): {}",
            attempt + 1,
            error_message
        );
        if is_token_overflow_error_message(&error_message) {
            // A context overflow is deterministic: retrying the same request
            // cannot succeed. Compact once when the turn has not tried yet;
            // when compaction is skipped, fails, or the retry still overflowed,
            // stop rather than burn the remaining retries on the same 4xx.
            if attempt < max_retries && !loop_state.compaction_attempted_this_turn {
                if self
                    .emergency_overflow_compact(
                        session_id,
                        turn,
                        loop_state,
                        context_window,
                        &error_message,
                        false,
                    )
                    .await
                {
                    return Ok(());
                }
                bail!(
                    "LLM call failed after {} attempts: {}",
                    attempt + 1,
                    error_message
                );
            }
            self.event_bus.publish(Event::AgentError {
                session_id: session_id.to_string(),
                error: error_message.clone(),
            });
            crate::hooks::fire_hooks(
                &turn.parsed_hook_configs,
                crate::hooks::HookTrigger::OnError,
                &turn.working_dir,
                &[("CODEMASON_ERROR", &error_message)],
            );
            bail!(
                "LLM call failed after {} attempts: {}",
                attempt + 1,
                error_message
            );
        }
        if attempt < max_retries && !is_permanent_llm_api_error(&error_message) {
            self.event_bus.publish(Event::AgentNotice {
                session_id: session_id.to_string(),
                message: format!("{error_message} - will retry"),
            });
            return Ok(());
        }
        self.event_bus.publish(Event::AgentError {
            session_id: session_id.to_string(),
            error: error_message.clone(),
        });
        crate::hooks::fire_hooks(
            &turn.parsed_hook_configs,
            crate::hooks::HookTrigger::OnError,
            &turn.working_dir,
            &[("CODEMASON_ERROR", &error_message)],
        );
        bail!(
            "LLM call failed after {} attempts: {}",
            max_retries + 1,
            error_message
        );
    }

    /// Record this attempt's finish reason in `loop_state` and normalise it.
    ///
    /// A silent end of stream with no tool calls is a truncation; a tool-use
    /// finish with no parsed call is too (FR-022); a truncation before tool
    /// calls is relabelled `ToolUse`. Returns `true` when the request must be
    /// sent again: a truncated reply that carried no content at all is retried
    /// once (only while the retry budget can still send another attempt), and
    /// a background sub-agent's truncated text reply is retried once as a
    /// truncation continuation.
    fn settle_finish_reason(
        &self,
        session_id: &str,
        turn: &TurnClient,
        agent: &AgentInfo,
        loop_state: &mut LoopState,
        saw_finish_reason: Option<FinishReason>,
        tool_calls_ever_started: bool,
        tool_calls: &[PendingToolCall],
        text_buffer: &str,
        attempted_truncation_continuation: &mut bool,
        attempted_empty_truncated_retry: &mut bool,
        can_retry: bool,
    ) -> bool {
        // A cut the provider itself reported (`FinishReason::Length` or an
        // explicit `Truncation`). A silent end of stream or the FR-022 relabel
        // below is codemason's own reading, not the provider saying it ran out
        // of output, so the lower-effort retry is not for those.
        let provider_reported_cut = matches!(
            &saw_finish_reason,
            Some(FinishReason::Length | FinishReason::Truncation)
        );
        // Propagate the finish reason observed for this attempt into the
        // shared loop state so the caller (processor / sub-agent runner)
        // can flag truncated results.
        if let Some(reason) = saw_finish_reason {
            loop_state.last_finish_reason = Some(reason);
        } else if tool_calls.is_empty() {
            // Stream ended silently - the provider never emitted an
            // explicit `Finish` signal. This is the signature of an
            // output-truncating provider: the response simply stops.
            // Mark it so the task-layer can retry / flag the result.
            loop_state.last_finish_reason = Some(FinishReason::Truncation);
        } else {
            loop_state.last_finish_reason = None;
        }

        // FR-022: a provider that reports a tool-use finish while the
        // accumulator produced zero COMPLETE tool calls has lost a tool
        // call. No tool phase will advance the conversation, so the step
        // would otherwise end the turn as if the model had answered. Treat
        // it as truncation instead, which (a) records the provider-side cut
        // so the final message is not presented as a clean reply, and (b)
        // arms the text-recovery path below: several providers report a
        // tool-use finish while narrating the invocation as text, and the
        // recovery scan is the only thing that can still salvage the call.
        if Self::finish_was_tool_use_without_a_call(
            loop_state.last_finish_reason.as_ref(),
            tool_calls_ever_started,
            tool_calls.len(),
        ) {
            tracing::warn!(
                session_id = %session_id,
                provider = %turn.model_ref.provider_id,
                "tool-use finish with zero parsed tool calls; treating the \
                 step as truncated and entering text recovery"
            );
            self.event_bus.publish(Event::AgentNotice {
                session_id: session_id.to_string(),
                message: "The provider reported a tool call but none could be \
                          parsed - checking the reply text for a recoverable \
                          call."
                    .to_string(),
            });
            loop_state.last_finish_reason = Some(FinishReason::Truncation);
        }

        // A truncated reply that carried no content at all is not a partial
        // answer - the provider cut the response before it produced anything
        // (the Codex backend answers `response.incomplete` with
        // `max_output_tokens`, for example while reasoning). Ending the turn
        // there leaves an empty assistant message and a notice with no reply,
        // so the request is sent again once (within the existing retry budget)
        // instead of presenting the cut as the answer. The retry carries no
        // reasoning (`call_llm_step` arms `retry_without_reasoning`): the cut
        // came back empty because thinking spent the output budget, and an
        // identical resend reproduces the same cut.
        if matches!(
            loop_state.last_finish_reason,
            Some(FinishReason::Length | FinishReason::Truncation)
        ) && tool_calls.is_empty()
            && text_buffer.trim().is_empty()
            && !*attempted_empty_truncated_retry
            && can_retry
            && provider_reported_cut
        {
            *attempted_empty_truncated_retry = true;
            self.event_bus.publish(Event::AgentNotice {
                session_id: session_id.to_string(),
                message: "The provider ended the response without completing it \
                          and sent no content - retrying the request once at \
                          the lowest reasoning effort..."
                    .to_string(),
            });
            tracing::warn!(
                session_id,
                provider = %turn.model_ref.provider_id,
                "empty truncated reply; retrying the request once"
            );
            return true;
        }

        // Truncation-continuation kick: for background sub-agents, the
        // only way to recover from a provider-side silent cut is to ask
        // the model to continue. We do it once per step (bounded by the
        // existing retry budget) and only when there is something
        // non-empty to continue from. This path only makes sense when
        // the reply was text-only (no pending tool calls).
        if matches!(
            loop_state.last_finish_reason,
            Some(FinishReason::Truncation)
        ) && agent.mode == crate::agent::AgentMode::Subagent
            && tool_calls.is_empty()
            && !text_buffer.trim().is_empty()
            && !*attempted_truncation_continuation
        {
            *attempted_truncation_continuation = true;
            self.event_bus.publish(Event::AgentNotice {
                session_id: session_id.to_string(),
                message: "Provider truncated the reply without an explicit \
                           finish signal - asking the model to continue from \
                           where it stopped..."
                    .to_string(),
            });
            tracing::warn!(
                session_id = %session_id,
                "silent end-of-stream detected for sub-agent; retrying with truncation continuation"
            );
            return true;
        }

        if matches!(
            loop_state.last_finish_reason,
            Some(FinishReason::Truncation)
        ) && !tool_calls.is_empty()
        {
            // A truncation observed on a step that produced tool calls is
            // most likely a pre-tool preamble cut - the tool phase will
            // advance the conversation anyway, so no continuation is
            // required. Log it for diagnostics, then normalise the
            // recorded reason back to `ToolUse` so the final message is
            // not mislabelled as truncated when the run ends.
            tracing::info!(
                session_id = %session_id,
                "silent end-of-stream before tool calls; continuing via tool phase"
            );
            loop_state.last_finish_reason = Some(FinishReason::ToolUse);
        }
        false
    }

    /// Decide what one `StreamEvent::Error` does to the current attempt:
    /// emergency-compact and retry on an early context overflow (FR-004),
    /// retry a transient error, keep the partial output of an attempt that
    /// already produced some, or fail. Publishes the matching notice or error.
    async fn handle_stream_error(
        &self,
        session_id: &str,
        turn: &TurnClient,
        loop_state: &mut LoopState,
        context_window: usize,
        attempt: u32,
        message: String,
        has_meaningful_partial_output: bool,
    ) -> StreamErrorAction {
        let max_retries = self.stream_config.max_retries;
        if is_token_overflow_error_message(&message) {
            let is_emergency_overflow = attempt < max_retries
                && !loop_state.compaction_attempted_this_turn
                && !has_meaningful_partial_output;
            if !is_emergency_overflow {
                self.event_bus.publish(Event::AgentError {
                    session_id: session_id.to_string(),
                    error: message.clone(),
                });
                return StreamErrorAction::Fatal(message);
            }
            // FR-004 / FR-008: emergency overflow compaction.
            // The stream failed with a context-overflow error
            // before any assistant tokens were produced, so
            // run the OpenCode-derived summarisation runner
            // with reason "overflow" and retry the turn once
            // with the compacted history. This path is
            // eligible regardless of `compaction.auto` (when
            // `auto` is false the runner relies solely on
            // emergency summarisation - FR-008). The
            // `compaction_attempted_this_turn` guard ensures
            // only a single compaction attempt per turn, so a
            // skipped emergency compaction is not retried.
            if self
                .emergency_overflow_compact(
                    session_id,
                    turn,
                    loop_state,
                    context_window,
                    &message,
                    true,
                )
                .await
            {
                return StreamErrorAction::Retry;
            }
            return StreamErrorAction::Fatal(message);
        }
        if should_retry_stream_error(
            &message,
            attempt,
            max_retries,
            has_meaningful_partial_output,
        ) {
            self.event_bus.publish(Event::AgentNotice {
                session_id: session_id.to_string(),
                message: format!("{} - will retry", message),
            });
            StreamErrorAction::Retry
        } else if crate::session::history::is_retryable_stream_error(&message)
            && has_meaningful_partial_output
        {
            self.event_bus.publish(Event::AgentNotice {
                session_id: session_id.to_string(),
                message: format!("{} - keeping partial output from this attempt", message),
            });
            StreamErrorAction::KeepPartial
        } else {
            self.event_bus.publish(Event::AgentError {
                session_id: session_id.to_string(),
                error: message.clone(),
            });
            StreamErrorAction::Fatal(message)
        }
    }

    /// FR-004 / FR-008: emergency overflow compaction after a context-overflow
    /// error, eligible regardless of `compaction.auto`. Marks the turn as
    /// having attempted compaction so it runs at most once.
    ///
    /// Returns `true` when the history was compacted (the caller retries) and
    /// `false` after publishing the original error as an `AgentError`.
    /// `from_stream` only selects the log line.
    async fn emergency_overflow_compact(
        &self,
        session_id: &str,
        turn: &TurnClient,
        loop_state: &mut LoopState,
        context_window: usize,
        message: &str,
        from_stream: bool,
    ) -> bool {
        loop_state.compaction_attempted_this_turn = true;
        let compact_result = crate::compaction::emergency_compact(
            session_id,
            Arc::make_mut(&mut loop_state.chat_messages),
            &turn.model_ref.model_id,
            context_window,
            self.resolve_max_output(&turn.model_ref).await,
            &self.fitted_compaction(session_id, &turn.session_config.compaction, context_window),
            &turn.compaction_client,
            &self.event_bus,
            &self.stream_config,
            // Emergency compaction runs after the LLM call
            // already failed with a context-overflow; the
            // loop-level cancel flag is unrelated to this
            // sub-call.
            &std::sync::atomic::AtomicBool::new(false),
        )
        .await;
        match compact_result {
            Ok(outcome) => {
                crate::hooks::fire_compaction_hooks(
                    &turn.parsed_hook_configs,
                    &turn.working_dir,
                    "overflow",
                    outcome.original_tokens,
                    outcome.compressed_tokens,
                );
                loop_state.compressed_this_turn = true;
                // The history was replaced: no provider count describes it
                // yet. `compressed_tokens` is a local estimate of the new
                // history, not a report about a request the provider
                // received, so storing it as the reported count would pin
                // the effective size there - `anchored_request_tokens`
                // returns a count with no anchor verbatim - and the history
                // could grow back past the threshold without compacting
                // again. Clear both so the local estimate decides until the
                // provider reports a real count for the compacted history.
                loop_state.last_reported_input_tokens = 0;
                self.note_compaction(session_id, outcome.compressed_tokens);
                if from_stream {
                    tracing::info!(
                        original_tokens = outcome.original_tokens,
                        compressed_tokens = outcome.compressed_tokens,
                        kept_messages = outcome.kept_message_count,
                        "emergency overflow compaction applied (stream error)"
                    );
                } else {
                    tracing::info!(
                        original_tokens = outcome.original_tokens,
                        compressed_tokens = outcome.compressed_tokens,
                        kept_messages = outcome.kept_message_count,
                        "emergency overflow compaction applied"
                    );
                }
                self.event_bus.publish(Event::AgentNotice {
                    session_id: session_id.to_string(),
                    message: format!("{message} - emergency-compacted, will retry"),
                });
                true
            }
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    "emergency overflow compaction failed; surfacing original error"
                );
                self.event_bus.publish(Event::AgentError {
                    session_id: session_id.to_string(),
                    error: message.to_string(),
                });
                false
            }
        }
    }

    /// Publish whatever text and reasoning the stream buffer still holds.
    fn flush_stream_buffer(&self, session_id: &str, stream_buffer: &mut StreamBuffer) {
        let text = stream_buffer.drain_text();
        if !text.is_empty() {
            self.event_bus.publish(Event::TextDelta {
                session_id: session_id.to_string(),
                text,
            });
        }
        let reasoning = stream_buffer.drain_reasoning();
        if !reasoning.is_empty() {
            self.event_bus.publish(Event::ReasoningDelta {
                session_id: session_id.to_string(),
                text: reasoning,
            });
        }
    }

    /// F9: text-format tool-call recovery. Some providers and models
    /// cannot emit native tool-call fields and narrate the invocation
    /// as text (markup dialects or bare tool-call JSON). When the step
    /// produced NO native tool calls, attempt a conservative extraction
    /// from the TEXT buffer first, then the REASONING buffer - several
    /// reasoning-capable models narrate their invocations inside the
    /// reasoning channel instead of the visible text. Ordinary prose
    /// never matches (markup tags must be literally present, or the
    /// whole response must be the JSON). Recovered spans are blanked
    /// from the buffer so the model does not see its own narration
    /// duplicated alongside the ToolUse part on the next round-trip.
    /// Performing this here keeps every caller's saved text/reasoning
    /// parts blanked without each caller reordering its own code.
    fn recover_narrated_tool_calls(
        &self,
        session_id: &str,
        tool_calls: &mut Vec<PendingToolCall>,
        text_buffer: &mut String,
        reasoning_buffer: &mut String,
    ) {
        if tool_calls.is_empty() {
            if !text_buffer.is_empty() {
                let (recovered, spans) =
                    crate::session::text_toolcalls::extract_text_tool_calls_with_spans(text_buffer);
                if !recovered.is_empty() {
                    tracing::info!(
                        session_id = %session_id,
                        count = recovered.len(),
                        surface = "text",
                        "recovered tool call(s) from text-format output"
                    );
                    self.event_bus.publish(Event::AgentNotice {
                        session_id: session_id.to_string(),
                        message: format!(
                            "Recovered {} tool call(s) from text-format output.",
                            recovered.len()
                        ),
                    });
                    *tool_calls = recovered;
                    crate::session::text_toolcalls::blank_spans(text_buffer, &spans);
                }
            }
            if tool_calls.is_empty() && !reasoning_buffer.is_empty() {
                let (recovered, spans) =
                    crate::session::text_toolcalls::extract_text_tool_calls_with_spans(
                        reasoning_buffer,
                    );
                if !recovered.is_empty() {
                    tracing::info!(
                        session_id = %session_id,
                        count = recovered.len(),
                        surface = "reasoning",
                        "recovered tool call(s) from reasoning-channel output"
                    );
                    self.event_bus.publish(Event::AgentNotice {
                        session_id: session_id.to_string(),
                        message: format!(
                            "Recovered {} tool call(s) from reasoning-channel output.",
                            recovered.len()
                        ),
                    });
                    *tool_calls = recovered;
                    crate::session::text_toolcalls::blank_spans(reasoning_buffer, &spans);
                }
            }
        }
    }

    /// FR-022: a tool-use finish with no complete tool call is a truncation.
    ///
    /// Returns `true` when the provider finished the step reporting tool use
    /// but the accumulator produced no complete tool call and no call ever
    /// started. In that case the turn would otherwise end as if the model had
    /// answered, hiding a lost tool call; the caller must treat the step as
    /// truncated (the reason is already recorded as `Truncation` by
    /// `call_llm_step`) and let the text-recovery path have the buffers.
    ///
    /// A call that *started* but never completed counts as parsed: its
    /// truncated argument deltas are reported by the normal dispatch pipeline,
    /// which is louder than a truncation notice.
    pub fn finish_was_tool_use_without_a_call(
        finish_reason: Option<&FinishReason>,
        saw_tool_call_start: bool,
        tool_call_count: usize,
    ) -> bool {
        matches!(finish_reason, Some(FinishReason::ToolUse))
            && !saw_tool_call_start
            && tool_call_count == 0
    }

    /// Resolve the API base URL for a provider, falling back through the
    /// persisted setting, the provider's config block, and an optional
    /// environment variable. Shared by the `generic_openai`, `azure_foundry`
    /// and `openai_account` arms so the resolution order stays identical.
    async fn resolve_api_base(
        &self,
        cfg: &Arc<crate::Config>,
        provider_id: &str,
        env_var: Option<&str>,
    ) -> Option<String> {
        let setting_key = format!("{provider_id}_api_base");
        let provider_cfg = cfg.provider.get(provider_id).cloned();
        self.storage_op(move |s| Ok(s.get_setting(&setting_key).ok().flatten()))
            .await
            .ok()
            .flatten()
            .filter(|s: &String| !s.trim().is_empty())
            .or_else(|| {
                provider_cfg
                    .and_then(|p| p.api.and_then(|a| a.base_url))
                    .filter(|s| !s.trim().is_empty())
            })
            .or_else(|| env_var.and_then(codemason_config::credential_env::read_credential_env))
    }
}

/// What a stream error does to the current LLM attempt.
enum StreamErrorAction {
    /// Retry the attempt (transient error, or the history was compacted).
    Retry,
    /// Keep this attempt's partial output; the stream is still read to its end.
    KeepPartial,
    /// Fail the step with this error message.
    Fatal(String),
}

/// The history sent on one LLM attempt.
///
/// An ordinary attempt shares the loop's history by refcount (P-6). A
/// truncation-continuation attempt sends a copy with the partial reply and a
/// continue-from-here request appended; the loop's own history is unchanged.
fn build_attempt_messages(
    loop_state: &LoopState,
    text_buffer: &str,
    is_truncation_continuation: bool,
) -> Arc<Vec<ChatMessage>> {
    if is_truncation_continuation {
        // Append an out-of-band user-side message to the request for
        // this attempt, asking the model (invisible to the caller)
        // to continue exactly from where it stopped. The shared
        // history itself is only mutated inside the request copy,
        // so the main loop's `chat_messages` stay unchanged.
        let mut msgs = (*loop_state.chat_messages).clone();
        msgs.push(ChatMessage {
            role: "assistant".to_string(),
            content: ChatContent::Text(text_buffer.to_string()),
        });
        msgs.push(ChatMessage {
            role: "user".to_string(),
            content: ChatContent::Text(
                "Your previous response was cut off mid-message. \
                 Continue EXACTLY from where you stopped, outputting only the remaining \
                 continuation text (no preamble, no recap, no repeating what you already \
                 wrote, no formatting restarts). If your previous output cannot be \
                 continued faithfully, restart the full answer from the beginning."
                    .to_string(),
            ),
        });
        Arc::new(msgs)
    } else {
        Arc::clone(&loop_state.chat_messages)
    }
}

/// B4: append one argument delta to a tool call, bounded by
/// [`MAX_TOOL_CALL_ARGS_BYTES`].
fn append_tool_call_args(tc: &mut PendingToolCall, args_json: &str) {
    // B4: bound the accumulation buffer. A
    // provider that streams endless argument
    // deltas could otherwise grow the buffer
    // without limit; past the cap the remaining
    // deltas are dropped so dispatch fails the
    // args-JSON parse and the model receives a
    // corrective error. The drop is logged (once
    // per call) so legitimate large-args calls
    // are visible instead of failing silently.
    if tc.args_json.len() + args_json.len() > MAX_TOOL_CALL_ARGS_BYTES
        && !tc.args_json.ends_with(TRUNCATED_ARGS_SENTINEL)
    {
        tracing::warn!(
            tool = %tc.name,
            id = %tc.id,
            cap = MAX_TOOL_CALL_ARGS_BYTES,
            "tool-call arguments exceeded the accumulation cap; \
             further deltas dropped"
        );
        tc.args_json.push_str(TRUNCATED_ARGS_SENTINEL);
    } else if tc.args_json.len() + args_json.len() <= MAX_TOOL_CALL_ARGS_BYTES {
        tc.args_json.push_str(args_json);
    }
}

/// Run a blocking prompt-section builder on a dedicated thread, logging and
/// swallowing the "task failed" JoinError so a background panic does not tear
/// down the turn. Returns an empty section on failure.
async fn spawn_blocking_section<F, T>(f: F) -> String
where
    F: FnOnce() -> T + Send + 'static,
    T: std::fmt::Display + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map(|t| t.to_string())
        .unwrap_or_else(|e| {
            tracing::warn!(error = %e, "prompt section task failed");
            String::new()
        })
}
