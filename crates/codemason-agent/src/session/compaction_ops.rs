//! Session compaction operations (`/compact` and auto pre-send compaction).
//!
//! This module provides [`SessionProcessor::compact_session`], the single
//! entry point for running the OpenCode-derived compaction runner against a
//! session's persisted history. It deliberately bypasses the full agent loop
//! (`process_message`): the legacy TUI fallback spawned an entire agent turn
//! for the summarisation request, which re-sent the whole history plus ~169
//! tool definitions, ran the AGENTS.md init acknowledgement exchange (an extra
//! LLM call), applied the current model's thinking configuration, and allowed
//! the in-loop pre-send compaction trigger to fire again - producing up to
//! three summarisation LLM calls for one `/compact`.
//!
//! The runner path makes exactly one no-tools LLM call with a lean,
//! no-thinking request (see [`crate::compaction::build_summary_request`]) and
//! publishes `CompressionStarted` / `CompressionFinished` events itself.

use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context as _, Result, bail};
use tracing::info;

use std::sync::Arc;

use crate::agent::{AgentInfo, AgentMode, ModelRef};
use crate::compaction::{CompactionOutcome, estimate_text_tokens, estimate_tool_tokens};
use crate::message::Role;
use crate::session::processor::SessionProcessor;
use crate::tool::alias_table::AliasTable;

impl SessionProcessor {
    /// Compact a session's history via the dedicated compaction runner.
    ///
    /// Loads the persisted history from storage, runs a single no-tools LLM
    /// summarisation call through [`crate::compaction::compact`], and - on
    /// success - replaces the persisted history with
    /// `[compaction_message, ...recent]` so the next turn loads history from
    /// the compaction point forward (FR-005 / FR-007).
    ///
    /// Unlike [`SessionProcessor::process_message`], this never enters the
    /// agent loop: no tool definitions are sent, no system prompt is built,
    /// and the current model's thinking configuration is not applied.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session to compact.
    /// * `model_ref` - provider/model used for the summarisation call.
    /// * `reason` - label carried on compaction lifecycle events (e.g.
    ///   `"manual"` for `/compact`, `"auto"` for pre-send compaction).
    /// * `cancel` - cooperative cancellation flag checked before the LLM call.
    ///
    /// # Errors
    ///
    /// Returns an error when compaction is cancelled, the provider/model
    /// cannot be resolved, the API key is missing, the model is known but the
    /// summarisation prompt would overflow its context window, the LLM call
    /// fails, or the summary comes back empty. Single-message sessions bail
    /// with "nothing to summarise" before any LLM call.
    ///
    /// On success the returned [`CompactionOutcome`] mirrors the new persisted
    /// history (`new_messages` = `[compaction_message, ...recent]`).
    pub async fn compact_session(
        &self,
        session_id: &str,
        model_ref: &ModelRef,
        reason: &str,
        cancel: &AtomicBool,
    ) -> Result<CompactionOutcome> {
        if cancel.load(Ordering::Relaxed) {
            bail!("compaction cancelled");
        }

        // Load the persisted history the compaction runner operates on.
        let messages: Vec<crate::message::Message> = {
            let sid = session_id.to_string();
            self.storage_op(move |s| s.get_messages(&sid)).await?
        };

        // Feed any previous compaction summary as prior context (mirrors the
        // in-loop pre-send path).
        let previous_summary = messages
            .iter()
            .rev()
            .find(|m| m.role == Role::Compaction)
            .map(|m| m.text_content());

        let rules = self.job_rules(session_id).await?;
        let cfg = self.config_under(rules.as_ref());

        // Resolve the model used for the summarisation call: the explicit
        // `compaction.model` override wins over the session's primary model so
        // users can point compaction at a fast/cheap model.
        let effective_model_ref: ModelRef = match cfg.compaction.model.as_ref() {
            Some(override_ref) => ModelRef {
                provider_id: override_ref.provider_id.clone(),
                model_id: override_ref.model_id.clone(),
            },
            None => model_ref.clone(),
        };

        // Resolve the context window the same way `build_turn_chat_messages`
        // does, including runtime-discovered models (128k fallback for
        // virtual/unknown windows).
        let context_window = self.resolve_context_window(&effective_model_ref).await;

        let compaction_client: Arc<dyn crate::llm::LlmClient> = if cfg.compaction.model.is_some() {
            // Build a fresh client for the override model (the provider may
            // differ from the session's client). The API key resolution is
            // identical to the main agent path.
            let provider = self
                .provider_registry
                .get(&effective_model_ref.provider_id)
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "compaction model provider '{}' is not registered",
                        effective_model_ref.provider_id
                    )
                })?;
            let api_key = self
                .resolve_api_key(&effective_model_ref.provider_id)
                .await?;
            Arc::from(
                provider
                    .create_client(
                        &api_key,
                        None,
                        &cfg.provider_client_options(
                            &effective_model_ref.provider_id,
                            &effective_model_ref.model_id,
                        ),
                    )
                    .await
                    .map_err(|e| {
                        anyhow::anyhow!(
                            "failed to create compaction client for '{}': {e}",
                            effective_model_ref.model_id
                        )
                    })?,
            )
        } else {
            // Reuse the warm per-(provider, model) client cache via a synthetic
            // subagent agent that carries no prompt, no thinking config, and a
            // one-step bound. `prepare_client` publishes `AgentError` +
            // `MessageEnd` itself on failure, so TUI/server error surfacing
            // keeps working.
            let mut compaction_agent = AgentInfo::new(
                "compaction",
                "One-shot context compaction summariser (not user-selectable)",
            );
            compaction_agent.mode = AgentMode::Subagent;
            compaction_agent.max_steps = Some(1);
            compaction_agent.temperature = Some(0.2);
            compaction_agent.model = Some(model_ref.clone());
            let never = std::sync::atomic::AtomicBool::new(false);
            self.prepare_client(
                session_id,
                "compaction",
                &compaction_agent,
                rules.clone(),
                &never,
            )
            .await?
            .client
        };

        if cancel.load(Ordering::Relaxed) {
            bail!("compaction cancelled");
        }

        self.measure_fixed_tokens(session_id, model_ref).await;
        // What is kept goes to the session's model, so it takes a share of that
        // window. The runner takes it of the window of the model that it asks.
        let own_window = self.resolve_context_window(model_ref).await;
        let mut fitted = self.fitted_compaction(session_id, &cfg.compaction, own_window);
        if context_window > 0 && context_window != own_window {
            let kept_tokens = fitted.keep_fraction() * own_window as f64;
            fitted.keep.tokens = Some(kept_tokens / context_window as f64);
        }
        let outcome = crate::compaction::compact(
            session_id,
            messages,
            &effective_model_ref.model_id,
            context_window,
            self.resolve_max_output(&effective_model_ref).await,
            &fitted,
            previous_summary.as_deref(),
            &compaction_client,
            &self.event_bus,
            reason,
            &self.stream_config,
            cancel,
        )
        .await?;

        // Replace the persisted history with the compacted form so the next
        // turn loads `[compaction_message, ...recent]` and not the full
        // pre-compaction history again.
        //
        // `get_messages` orders rows by `created_at ASC`, but the synthetic
        // compaction message carries `Utc::now()` - newer than every retained
        // message - which would sort it to the END of the persisted history
        // and send the summary as the last context entry. Backdate it to one
        // millisecond before the oldest retained message so the chronological
        // order matches the FR-005 conceptual order.
        let mut new_messages = outcome.new_messages;
        if let Some(oldest_recent) = new_messages.get(1).map(|m| m.created_at) {
            let seeded = oldest_recent - chrono::Duration::milliseconds(1);
            if let Some(first) = new_messages.first_mut() {
                first.created_at = seeded;
                first.updated_at = seeded;
            }
        }
        let compaction_message = new_messages
            .first()
            .cloned()
            .unwrap_or_else(|| outcome.compaction_message.clone());
        self.persist_compacted_history(session_id, new_messages.clone())
            .await
            .context("failed to persist compacted history")?;
        // The stored history was replaced: the provider count and its anchor
        // describe the pre-compaction request, so leaving them cached would
        // make the next turn's pre-send check fire another automatic
        // compaction on the history just compacted.
        self.note_compaction(session_id, outcome.compressed_tokens);
        let outcome = CompactionOutcome {
            new_messages,
            compaction_message,
            ..outcome
        };

        info!(
            session_id,
            reason,
            original_tokens = outcome.original_tokens,
            compressed_tokens = outcome.compressed_tokens,
            kept_messages = outcome.kept_message_count,
            "session compaction complete"
        );
        // Hooks come from the session's own project config and run in its
        // working directory, as a turn's do: `cfg` above is the launch
        // project's, which would run the wrong project's hooks.
        let working_dir = self.session_manager.get_session(session_id)?.map_or_else(
            || std::env::current_dir().unwrap_or_default(),
            |s| s.directory,
        );
        let session_cfg =
            rules.map_or_else(|| self.load_config_for(&working_dir), |rules| rules.config);
        crate::hooks::fire_compaction_hooks(
            &crate::hooks::session_hook_configs(&session_cfg, &working_dir),
            &working_dir,
            reason,
            outcome.original_tokens,
            outcome.compressed_tokens,
        );
        // Compaction replaced the history the cached tool array was built
        // against: start a new lazy-load cache epoch (spec `metatoolspec`
        // FR-016).
        self.reset_epoch(session_id, crate::tool::lazy_load::EpochReason::Compaction);
        Ok(outcome)
    }

    /// Measure the system prompt and the tool definitions of a session that has
    /// sent no request since the program started, so that the kept tail fits
    /// beside them. They are those of the default agent with all tools: the
    /// session does not store its agent, and its next request corrects the size.
    async fn measure_fixed_tokens(&self, session_id: &str, model_ref: &ModelRef) {
        let state = self.session_manager.session_state_cache(session_id);
        let known = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .fixed_tokens();
        if known > 0 {
            return;
        }
        let Ok(Some(session)) = self.session_manager.get_session(session_id) else {
            return;
        };
        let config = self.load_config_for(&session.directory);
        let agents = crate::agent::builtin_agents();
        let agent = agents.iter().find(|a| a.name == config.default_agent);
        let Some(agent) = agent.or(agents.first()) else {
            return;
        };
        let aliases = AliasTable::default();
        let registry = self.session_tool_registry(session_id);
        let prompt = self
            .collect_turn_prompt(
                session_id,
                agent,
                model_ref,
                &config,
                &session.directory,
                None,
                &aliases,
                &registry,
            )
            .await;
        let prompt = match prompt {
            Ok(prompt) => prompt.render(&std::collections::HashSet::new()),
            Err(e) => {
                tracing::debug!(session_id, error = %e, "system prompt not measured");
                return;
            }
        };
        let tools = registry.definitions();
        let fixed = estimate_text_tokens(&prompt) + estimate_tool_tokens(&tools);
        state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .assume_fixed_tokens(fixed);
    }

    /// Replace a session's stored history with `messages`, a compaction's
    /// result, in one transaction (`Storage::replace_messages`): the old
    /// history and its search-index rows go and the new rows are written, or
    /// nothing changes. The next turn then loads history from the compaction
    /// point forward (FR-005 / FR-007).
    ///
    /// # Arguments
    ///
    /// * `session_id` - the compacted session.
    /// * `messages` - the history to store, oldest first, the compaction
    ///   message dated so it loads first.
    ///
    /// # Errors
    ///
    /// Returns the storage error; the stored history is then unchanged.
    pub(crate) async fn persist_compacted_history(
        &self,
        session_id: &str,
        messages: Vec<crate::message::Message>,
    ) -> Result<()> {
        let sid = session_id.to_string();
        self.storage_op(move |s| s.replace_messages(&sid, &messages))
            .await
    }
}
