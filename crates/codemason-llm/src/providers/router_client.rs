//! Model-router client: a provider that forwards each request to a downstream
//! model selected by the router, while presenting the standard `Provider`
//! surface to the rest of the application.
//!
//! Routing decisions (classification, modifiers, and per-request model choice)
//! live in the sibling `router_classifier` and `router_modifiers` modules; this
//! module owns the transport, connection, and provider plumbing.

use std::collections::{HashMap, HashSet};
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail};
use futures::Stream;

use super::router_classifier::{AttachmentInfo, ClassificationResult, PromptClassifier};
use super::router_config::{RouterConfig, Tier, TierConfig, TierEntry};
use super::router_modifiers;
use crate::llm::{ChatRequest, LlmClient, StreamEvent};
use crate::provider::ProviderRegistry;
use crate::providers::http_client::AnswerTimeout;
use codemason_types::provider_auth::ProviderAuthSource;

/// Routing decision reused by continuation calls: the selected tier entry and
/// the request timeout resolved for the tier it came from.
#[derive(Clone)]
struct CachedDecision {
    entry: TierEntry,
    timeout_ms: u64,
}

/// LLM client that routes requests based on prompt classification.
///
/// Created by [`RouterProvider::create_client`](super::router::RouterProvider).
/// Holds a snapshot of the router configuration at creation time.
pub struct RouterClient {
    /// Router configuration snapshot.
    config: RouterConfig,
    /// Provider registry used to create downstream clients. `None` only during
    /// tests or before the registry is attached.
    registry: Option<Arc<ProviderRegistry>>,
    /// Optional storage handle used to resolve database-backed provider API keys.
    /// When `Some`, keys stored via `codemason auth` take precedence over
    /// environment variables.
    storage: Option<Arc<dyn ProviderAuthSource>>,
    /// Optional event bus for publishing router lifecycle events (e.g.
    /// classification results) to the TUI log panel.
    event_bus: Option<Arc<codemason_types::event::EventBus>>,
    /// Cached routing decision from the most recent fresh-prompt classification.
    /// Reused for continuation calls (tool-result messages) so the router does
    /// not re-classify or re-log after every tool execution.
    cached_entry: Mutex<Option<CachedDecision>>,
    /// Cache of downstream `(provider, model)` -> client so a delegated call
    /// reuses a warm client (and its connection pool) instead of rebuilding
    /// one - and re-establishing TLS/keep-alive - on every loop step (H2).
    /// Each client is stored with a fingerprint of the API key and base URL
    /// it was built from, so a rotated key or changed base URL rebuilds it.
    downstream_clients: Mutex<HashMap<String, (u64, Arc<dyn LlmClient>)>>,
}

impl RouterClient {
    /// Create a new `RouterClient` with the given configuration and optional
    /// provider registry and storage.
    pub fn new(
        config: RouterConfig,
        registry: Option<Arc<ProviderRegistry>>,
        storage: Option<Arc<dyn ProviderAuthSource>>,
    ) -> Self {
        Self {
            config,
            registry,
            storage,
            event_bus: None,
            cached_entry: Mutex::new(None),
            downstream_clients: Mutex::new(HashMap::new()),
        }
    }

    /// Attach an event bus so the router can publish classification events
    /// visible in the TUI log panel.
    #[must_use]
    pub fn with_event_bus(
        mut self,
        event_bus: Option<Arc<codemason_types::event::EventBus>>,
    ) -> Self {
        self.event_bus = event_bus;
        self
    }

    /// Classify a prompt, returning the classification result.
    ///
    /// First checks for prompt modifiers (explicit tier overrides). If a
    /// modifier is found, uses that tier directly. Otherwise, scores the
    /// prompt across all 15 dimensions and selects a tier.
    ///
    /// When `attachments` indicates media is present, the result's
    /// `requires_vision` flag is set and the router should only consider
    /// models with `Capabilities::vision == true`.
    ///
    /// On classification error, falls back to `Tier::Medium` (FR-039).
    pub fn classify_prompt(
        &self,
        prompt: &str,
        history_text: Option<&str>,
        attachments: &AttachmentInfo,
    ) -> ClassificationResult {
        // Check for prompt modifiers first (FR-016, FR-017, FR-018).
        if let Some(mod_result) = router_modifiers::detect_modifier(prompt) {
            let scores = PromptClassifier::score_all_dimensions(
                &mod_result.remaining_prompt,
                history_text,
                attachments,
            );
            let composite = PromptClassifier::compute_composite(&scores, &self.config.weights);
            return ClassificationResult {
                dimension_scores: scores,
                composite_score: composite,
                tier: mod_result.tier,
                requires_vision: attachments.has_media(),
                modifier_tier: Some(mod_result.tier),
            };
        }

        // Normal classification path with error fallback to MEDIUM (FR-039).
        PromptClassifier::classify_safe(
            prompt,
            history_text,
            &self.config.weights,
            &self.config.boundaries,
            attachments,
        )
    }

    /// Returns the router configuration reference.
    pub fn config(&self) -> &RouterConfig {
        &self.config
    }
}

/// Extract attachment information from the most recent user message in a
/// [`ChatRequest`].
///
/// Scans only the last `user`-role message for `ContentPart::ImageUrl`
/// variants and counts image and video attachments. This information feeds
/// into dimension 15 (`image_attachment`) of the classifier. Historical images
/// from earlier turns should not force vision-model selection for text-only
/// follow-ups, but a current user message that still refers to a previous image
/// should be classified based on its own content.
pub fn extract_attachments(request: &ChatRequest) -> AttachmentInfo {
    let mut image_count = 0usize;
    let mut video_count = 0usize;

    // Only consider attachments attached to the current user prompt. Earlier
    // turns are context, not new media that requires vision routing.
    if let Some(last_user) = request.messages.iter().rev().find(|m| m.role == "user")
        && let crate::llm::ChatContent::Parts(parts) = &last_user.content
    {
        for part in parts {
            if let crate::llm::ContentPart::ImageUrl { url } = part {
                // Distinguish video URLs from image URLs by MIME type
                // in data URIs or known video extensions.
                let lower = url.to_lowercase();
                #[allow(clippy::case_sensitive_file_extension_comparisons)]
                let is_video = lower.starts_with("data:video/")
                    || lower.ends_with(".mp4")
                    || lower.ends_with(".webm")
                    || lower.ends_with(".mov")
                    || lower.ends_with(".avi")
                    || lower.ends_with(".mkv");
                if is_video {
                    video_count += 1;
                } else {
                    image_count += 1;
                }
            }
        }
    }

    AttachmentInfo {
        image_count,
        video_count,
    }
}

#[async_trait::async_trait]
impl LlmClient for RouterClient {
    /// Route a chat request based on prompt classification.
    ///
    /// Classifies the prompt (or uses an explicit tier modifier), selects the
    /// first model in the resolved tier's fallback chain, and delegates the
    /// request to that provider's client. When `requires_vision` is true, only
    /// vision-capable models from the tier are considered.
    async fn chat(
        &self,
        request: ChatRequest,
    ) -> Result<Pin<Box<dyn Stream<Item = StreamEvent> + Send>>> {
        // Extract attachment info from the request for dimension 15.
        let mut attachments = extract_attachments(&request);

        // Detect whether this is a continuation call (the last user message
        // contains tool results) or a fresh user prompt. The agent loop
        // appends tool results as a "user"-role message after every tool
        // execution, so without this guard the router would re-classify tool
        // output and re-log the classification on every loop iteration.
        let is_continuation = last_user_message_is_tool_results(&request.messages);
        let needs_tools = !request.tools.is_empty();

        // A tool gave a picture in the middle of the turn. Unlike a picture that
        // the user attached, it must not end the turn where no model sees.
        if is_continuation && attachments.has_media() {
            self.warm_capabilities().await;
            if !self.has_model_with_vision(needs_tools) {
                attachments = AttachmentInfo::new(0, 0);
            }
        }

        // On a continuation, reuse the cached routing decision so the router
        // only classifies + logs when a real user prompt is presented.
        if is_continuation
            && let Some(cached) = self.cached_entry.lock().ok().and_then(|g| g.clone())
            && !(attachments.has_media() && self.is_blind(&cached.entry))
        {
            return self
                .delegate_downstream(cached.entry, request, cached.timeout_ms)
                .await;
        }

        // FR-026: a disabled router passes the request straight to the MEDIUM
        // tier without classifying it.
        if !self.config.enabled {
            let medium = self.config.tier_config(Tier::Medium);
            let entry = select_tier_entry(
                &medium,
                attachments.has_media(),
                needs_tools,
                self.registry.as_deref(),
            )
            .cloned()
            .or_else(|| {
                select_tier_entry_with_fallback(
                    &self.config,
                    Tier::Medium,
                    attachments.has_media(),
                    needs_tools,
                    self.registry.as_deref(),
                )
                .map(|(entry, _)| entry)
            })
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Router is disabled and no suitable model is configured for the MEDIUM tier."
                )
            })?;
            let timeout_ms = self.timeout_ms_for_tier(Tier::Medium);
            return self.delegate_downstream(entry, request, timeout_ms).await;
        }

        // The prompt is the most recent real user message. A continuation
        // whose cached decision was lost (client eviction, credential
        // rotation or a resumed session) ends on a tool-results message, which
        // carries no text: classifying it would score every dimension to zero
        // and cache the SIMPLE tier for the rest of the loop, so use the last
        // real user message instead.
        let prompt_idx = request
            .messages
            .iter()
            .rposition(|m| m.role == "user" && !m.has_tool_result())
            .unwrap_or(request.messages.len());
        let prompt = request
            .messages
            .get(prompt_idx)
            .map(message_text)
            .unwrap_or_default();

        // Build history text from the messages before the current user prompt,
        // limited to the configured number of recent messages (`context_messages`).
        // The prompt itself is classified separately, so including it would
        // make every request look like it has prior context.
        let history_start = prompt_idx.saturating_sub(self.config.context_messages);
        let history_text = request.messages[history_start..prompt_idx]
            .iter()
            .map(message_text)
            .collect::<Vec<_>>()
            .join(" ");

        // A continuation with no real user text anywhere in the request has
        // nothing to classify: use the FR-039 MEDIUM fallback and do not cache
        // it, so the next real prompt is still classified.
        let classify = !(is_continuation && prompt.is_empty());
        let result = if classify {
            self.classify_prompt(&prompt, Some(&history_text), &attachments)
        } else {
            ClassificationResult {
                dimension_scores: [0.0; 15],
                composite_score: self.config.boundaries.simple_medium,
                tier: Tier::Medium,
                requires_vision: attachments.has_media(),
                modifier_tier: None,
            }
        };
        let tier_config = self.config.tier_config(result.tier);

        // For image/video requests, make sure the registry knows about each
        // candidate model's capabilities before selecting. Dynamic providers
        // (Ollama, Ollama Cloud, OpenAI, Anthropic, ...) discover models at
        // runtime and only expose vision support through the discovered
        // metadata.
        //
        // Warm *every* configured tier entry, not just the resolved tier, so
        // that vision-capable fallback models can be found when the resolved
        // tier has no usable entries.
        if result.requires_vision || needs_tools {
            self.warm_capabilities().await;
        }

        // F7: tool-bearing requests prefer tool-capable models so tool
        // definitions are not sent to a model that can only narrate the
        // invocation as text (`needs_tools` is computed above, before the
        // warm-up, so capability resolution also runs for this case).
        // Pick the first suitable model from the tier. Vision requests require
        // a model whose registry entry advertises `capabilities.vision == true`.
        let (entry, selected_tier) = match select_tier_entry(
            &tier_config,
            result.requires_vision,
            needs_tools,
            self.registry.as_deref(),
        ) {
            Some(e) => (e.clone(), result.tier),
            None => {
                // If the resolved tier has no usable entries, try higher tiers
                // first, then lower tiers. This keeps partially configured
                // router clusters working.
                select_tier_entry_with_fallback(
                    &self.config,
                    result.tier,
                    result.requires_vision,
                    needs_tools,
                    self.registry.as_deref(),
                )
                .ok_or_else(|| {
                    let active_dimensions = format_active_dimensions(&result.dimension_scores);
                    anyhow::anyhow!(
                        "Router classified prompt into {} tier (composite {:.4}, \
                         requires_vision={}, dimensions=[{}]) - no suitable model is configured.",
                        result.tier,
                        result.composite_score,
                        result.requires_vision,
                        active_dimensions,
                    )
                })?
            }
        };

        let selected_model = format!("{}:{}", entry.provider_id, entry.model);
        let classification_summary = format_classification_summary(&result, &selected_model);
        tracing::info!(
            message = %classification_summary,
            tier = %selected_tier,
            requested_tier = %result.tier,
            composite_score = format!("{:.4}", result.composite_score),
            selected_model = %selected_model,
            requires_vision = result.requires_vision,
            prompt_len = prompt.chars().count(),
            "router classified prompt"
        );
        if !is_continuation
            && let Some(ref bus) = self.event_bus
            && let Some(ref session_id) = request.session_id
        {
            // Only publish dimensions above the reporting threshold so the TUI
            // log panel matches the tracing log (which already filters in
            // `format_classification_summary`).  This avoids cluttering the panel
            // with zeroed-out dimensions for every classification.
            const REPORT_THRESHOLD: f64 = 0.05;
            let dimensions: Vec<(String, f64)> = result
                .dimension_scores
                .iter()
                .enumerate()
                .filter(|&(_, score)| *score > REPORT_THRESHOLD)
                .map(|(i, &score)| {
                    (
                        super::router_classifier::dimension_name(i).to_string(),
                        score,
                    )
                })
                .collect();
            // SEC: the raw prompt is user-supplied and may carry secrets, so the
            // event carries only its length (as the tracing log records
            // `prompt_len`) - never the prompt text.
            let prompt_summary = format!("<{} chars>", prompt.chars().count());
            let _ = bus.publish(codemason_types::event::Event::RouterClassification {
                session_id: session_id.clone(),
                tier: selected_tier.to_string(),
                requested_tier: Some(result.tier.to_string()),
                model: selected_model.clone(),
                composite_score: result.composite_score,
                prompt: prompt_summary,
                dimensions,
            });
        }

        // Resolve the timeout for the tier actually chosen (a fallback tier's
        // `timeout_ms` overrides `default_timeout_ms`).
        let timeout_ms = self.timeout_ms_for_tier(selected_tier);

        // Cache the selected entry so continuation calls (tool-result messages)
        // reuse it instead of re-classifying and re-logging. A fallback with no
        // real user text is not cached, so the next real prompt is classified.
        if classify && let Ok(mut guard) = self.cached_entry.lock() {
            *guard = Some(CachedDecision {
                entry: entry.clone(),
                timeout_ms,
            });
        }

        self.delegate_downstream(entry, request, timeout_ms).await
    }
}

impl RouterClient {
    /// Has the registry look up the capabilities of every configured model.
    async fn warm_capabilities(&self) {
        let Some(registry) = self.registry.as_deref() else {
            return;
        };
        let mut seen = HashSet::new();
        for tier in Tier::all() {
            for entry in &self.config.tier_config(*tier).models {
                if seen.insert((entry.provider_id.clone(), entry.model.clone())) {
                    let _ = registry
                        .resolve_model_async(&entry.provider_id, &entry.model)
                        .await;
                }
            }
        }
    }

    /// Whether a configured model takes pictures, and tools where `needs_tools`.
    fn has_model_with_vision(&self, needs_tools: bool) -> bool {
        Tier::all().iter().any(|tier| {
            let tier = self.config.tier_config(*tier);
            select_tier_entry(&tier, true, needs_tools, self.registry.as_deref()).is_some()
        })
    }

    /// Whether the model of `entry` is known to take no pictures.
    fn is_blind(&self, entry: &TierEntry) -> bool {
        self.registry
            .as_deref()
            .and_then(|registry| registry.resolve_model(&entry.provider_id, &entry.model))
            .is_some_and(|model| model.is_known_blind())
    }

    /// Request timeout in milliseconds for `tier`: the tier's own `timeout_ms`
    /// when set, otherwise the router-wide `default_timeout_ms`.
    fn timeout_ms_for_tier(&self, tier: Tier) -> u64 {
        self.config
            .tier_config(tier)
            .timeout_ms
            .unwrap_or(self.config.default_timeout_ms)
    }

    /// Delegate the chat request to the downstream provider/model identified by
    /// `entry`, stripping tier modifiers from the user messages (FR-020),
    /// rewriting `request.model` and creating a fresh downstream client for
    /// each call. The downstream call is bounded by `timeout_ms` (0 disables
    /// the bound).
    async fn delegate_downstream(
        &self,
        entry: TierEntry,
        mut request: ChatRequest,
        timeout_ms: u64,
    ) -> Result<Pin<Box<dyn Stream<Item = StreamEvent> + Send>>> {
        // FR-020: the tier modifier routed this request; the model must not
        // see it. Done here so cached continuations are stripped too.
        router_modifiers::strip_modifiers_from_messages(&mut request.messages);
        // Only here is it known which model gets the pictures of earlier tools.
        if self.is_blind(&entry)
            && let Some(messages) = crate::llm::without_tool_images(&request.messages)
        {
            request.messages = Arc::new(messages);
        }
        let selected_model = format!("{}:{}", entry.provider_id, entry.model);

        let registry = match &self.registry {
            Some(r) => r,
            None => {
                bail!(
                    "Router selected model {} - \
                     but no provider registry is attached. Enable a concrete provider to use chat.",
                    selected_model,
                );
            }
        };

        let provider = match registry.get(&entry.provider_id) {
            Some(p) => p,
            None => {
                bail!(
                    "Router selected model {} but provider '{}' is not registered.",
                    selected_model,
                    entry.provider_id,
                );
            }
        };

        let api_key = self.resolve_api_key(&entry.provider_id).await;
        let base_url = resolve_env_base_url(&entry.provider_id);
        let mut options: HashMap<String, serde_json::Value> = HashMap::new();
        options.insert(
            "model_id".to_string(),
            serde_json::Value::String(entry.model.clone()),
        );

        // H2: reuse a warm downstream client keyed by (provider, model) so the
        // connection pool (TLS, keep-alive) is amortised across loop steps
        // instead of being torn down and rebuilt on every delegated call.
        let cache_key = format!("{}:{}", entry.provider_id, entry.model);
        // The credentials and base URL are re-resolved on every call (the
        // user may rotate a key mid-session), so a cached client is only
        // valid while both are unchanged. The credential part covers the AWS
        // credentials Bedrock resolves inside `create_client`. A hash avoids
        // keeping another copy of any secret. Resolving Bedrock credentials
        // reads `~/.aws/credentials`, so it runs on the blocking pool rather
        // than on the runtime worker this async request is scheduled on.
        let credential_fingerprint = {
            use std::hash::{Hash, Hasher};
            let provider_id = entry.provider_id.clone();
            let key_for_hash = api_key.clone();
            let options_for_hash = options.clone();
            let base_for_hash = base_url.clone();
            tokio::task::spawn_blocking(move || {
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                super::bedrock_credentials::client_credential_fingerprint(
                    &provider_id,
                    &key_for_hash,
                    &options_for_hash,
                )
                .hash(&mut hasher);
                base_for_hash.hash(&mut hasher);
                hasher.finish()
            })
            .await
            .map_err(|e| anyhow::anyhow!("credential fingerprint task failed: {e}"))?
        };
        let downstream = match self.downstream_clients.lock().ok().and_then(|g| {
            g.get(&cache_key)
                .filter(|(fingerprint, _)| *fingerprint == credential_fingerprint)
                .map(|(_, client)| Arc::clone(client))
        }) {
            Some(client) => client,
            None => {
                let created = provider
                    .create_client(&api_key, base_url.as_deref(), &options)
                    .await
                    .with_context(|| {
                        format!(
                            "Router failed to create client for selected model {}",
                            selected_model
                        )
                    })?;
                let arc: Arc<dyn LlmClient> = Arc::from(created);
                if let Ok(mut guard) = self.downstream_clients.lock() {
                    guard.insert(cache_key, (credential_fingerprint, arc.clone()));
                }
                arc
            }
        };

        // Route the request to the downstream model.
        request.model = entry.model.clone();
        let downstream_model = entry.model.clone();
        let downstream_stream = if timeout_ms == 0 {
            downstream.chat(request).await?
        } else {
            tokio::time::timeout(
                std::time::Duration::from_millis(timeout_ms),
                downstream.chat(request),
            )
            .await
            .map_err(|_| {
                AnswerTimeout(format!(
                    "Router request to {} timed out after {}ms",
                    selected_model, timeout_ms
                ))
            })??
        };

        // Guarantee terminal-signal delivery: if the downstream provider's
        // stream ends without yielding `StreamEvent::Finish` (provider bug,
        // protocol drift, or malformed terminal frame), synthesise a
        // `Finish { reason: Stop }` so the session loop always observes a
        // terminal event per call.
        let finished = futures::stream::unfold(
            (downstream_stream, false),
            |(mut stream, mut saw_finish)| async move {
                match futures::StreamExt::next(&mut stream).await {
                    Some(event) => {
                        if matches!(event, StreamEvent::Finish { .. }) {
                            saw_finish = true;
                        }
                        Some((event, (stream, saw_finish)))
                    }
                    None if !saw_finish => Some((
                        StreamEvent::Finish {
                            reason: crate::llm::LlmFinishReason::Stop,
                        },
                        (stream, true),
                    )),
                    None => None,
                }
            },
        );
        // Name the model that answers right before its first event, and not
        // earlier: the agent loop has a timeout for the first event, and one
        // that is sent before the model answers would satisfy it.
        let mut served_by = Some(StreamEvent::ServedBy {
            provider_id: entry.provider_id,
            model_id: entry.model,
        });
        let stream = futures::StreamExt::flat_map(finished, move |event| {
            futures::stream::iter(served_by.take().into_iter().chain([event]))
        });
        tracing::debug!(model = %downstream_model, "router delegated stream");
        Ok(Box::pin(stream))
    }
}
/// Returns `true` when the last user-role message has tool results
/// (i.e. the agent loop appended tool output, not a fresh user prompt).
///
/// The agent loop sends tool results back to the model as a `"user"`-role
/// message, with the pictures of the tools and the guidance of hooks beside
/// them. When this is the case, the router should reuse its prior
/// classification rather than re-classifying the tool output as if it were a
/// new prompt.
fn last_user_message_is_tool_results(messages: &[crate::llm::ChatMessage]) -> bool {
    let Some(last_user) = messages.iter().rev().find(|m| m.role == "user") else {
        return false;
    };
    last_user.has_tool_result()
}

/// The text of a message: its text body, or the text parts of a multimodal
/// message (empty for a tool-results message).
fn message_text(message: &crate::llm::ChatMessage) -> String {
    match &message.content {
        crate::llm::ChatContent::Text(t) => t.clone(),
        crate::llm::ChatContent::Parts(parts) => parts
            .iter()
            .find_map(|p| match p {
                crate::llm::ContentPart::Text { text } => Some(text.clone()),
                _ => None,
            })
            .unwrap_or_default(),
    }
}

/// Build a concise, TUI-log-friendly summary of a router classification.
///
/// SEC: the raw prompt is deliberately NOT accepted here - it is user-supplied
/// and may carry secrets; only the derived classification is logged.
fn format_classification_summary(
    result: &super::router_classifier::ClassificationResult,
    selected_model: &str,
) -> String {
    const THRESHOLD: f64 = 0.05;
    let active_dimensions: Vec<String> = result
        .dimension_scores
        .iter()
        .enumerate()
        .filter(|(_, s)| **s > THRESHOLD)
        .map(|(i, s)| format!("{}={:.2}", super::router_classifier::dimension_name(i), s))
        .collect();

    let mut parts = vec![
        format!("bucket={}", result.tier),
        format!("model={}", selected_model),
        format!("composite={:.4}", result.composite_score),
    ];

    if let Some(modifier) = result.modifier_tier {
        parts.push(format!("modifier={}", modifier));
    }

    if result.requires_vision {
        parts.push("requires_vision=true".to_string());
    }

    if !active_dimensions.is_empty() {
        parts.push(format!("dimensions=[{}]", active_dimensions.join(", ")));
    }

    format!("Router classification - {}", parts.join(" | "))
}

/// Format a comma-separated list of active classification dimensions for error
/// messages. Always includes `image_attachment` when it is active so that
/// vision requests are explicit in the log.
fn format_active_dimensions(dimension_scores: &[f64; 15]) -> String {
    const THRESHOLD: f64 = 0.05;
    let parts: Vec<String> = dimension_scores
        .iter()
        .enumerate()
        .filter(|(_, s)| **s > THRESHOLD)
        .map(|(i, s)| format!("{}={:.2}", super::router_classifier::dimension_name(i), s))
        .collect();
    if parts.is_empty() {
        "none".to_string()
    } else {
        parts.join(", ")
    }
}

/// Resolve an API key for a downstream provider.
///
/// Environment variables take precedence. If no env key is set and a storage
/// handle is attached, the stored provider auth (set via `codemason auth`) is
/// used as a fallback. This mirrors the resolution path used when the
/// provider is selected directly.
fn resolve_env_api_key(provider_id: &str) -> String {
    super::env_key::provider_env_key(provider_id).unwrap_or_default()
}

impl RouterClient {
    /// Resolve the API key for a downstream provider, using storage-backed keys
    /// when available.
    async fn resolve_api_key(&self, provider_id: &str) -> String {
        // 1. Prefer environment variables.
        let key = resolve_env_api_key(provider_id);
        if !key.is_empty() {
            return key;
        }

        // 2. Fall back to stored provider auth.
        if let Some(storage) = self.storage.as_ref() {
            let provider_id = provider_id.to_string();
            let storage = Arc::clone(storage);
            if let Ok(Some(key)) = tokio::task::spawn_blocking(move || {
                storage
                    .get_provider_auth(&provider_id)
                    .ok()
                    .flatten()
                    .filter(|k| !k.is_empty())
            })
            .await
            {
                return key;
            }
        }

        String::new()
    }
}

/// Resolve a custom base URL from environment variables for a downstream provider.
///
/// The value comes from the ambient environment, so it is validated by
/// [`super::base_url::validate_base_url`] before use: a non-`http(s)` scheme or
/// a hostless value is rejected (logged and treated as unset) rather than
/// dialled, so a poisoned environment cannot redirect the request.
fn resolve_env_base_url(provider_id: &str) -> Option<String> {
    let raw = super::env_key::provider_env_base_url(provider_id)?;
    match super::base_url::validate_base_url(provider_id, &raw) {
        Ok(valid) => Some(valid),
        Err(e) => {
            tracing::warn!(provider = %provider_id, error = %e, "ignoring invalid base URL from environment");
            None
        }
    }
}

/// Select the first usable entry from the resolved tier.
///
/// If `requires_vision` is false, the first entry is returned. Otherwise the
/// first model whose registry [`ModelInfo`] advertises `capabilities.vision`
/// is returned. For dynamically-discovered providers, the caller must warm the
/// registry's model cache (via [`ProviderRegistry::resolve_model_async`]) so
/// that vision capability is known.
///
/// F7: when the request carries tools (`needs_tools`), a model known to lack
/// tool-use capability is skipped so the tool definitions are not sent to a
/// model that can only narrate the invocation as text. Unknown-capability
/// models (not in the registry) remain eligible - the first entry is used
/// rather than rejecting the tier outright.
fn select_tier_entry<'a>(
    tier_config: &'a TierConfig,
    requires_vision: bool,
    needs_tools: bool,
    registry: Option<&'a ProviderRegistry>,
) -> Option<&'a super::router_config::TierEntry> {
    if !requires_vision && !needs_tools {
        return tier_config.models.first();
    }

    // Unknown-capability handling: a missing registry means capabilities are
    // unknown, which per the F7 contract keeps models eligible. Vision is the
    // exception - it was a hard requirement before F7 and stays one.
    let Some(registry) = registry else {
        if requires_vision {
            return None;
        }
        return tier_config.models.first();
    };
    tier_config
        .models
        .iter()
        .find(|entry| {
            let capabilities = registry
                .resolve_model(&entry.provider_id, &entry.model)
                .map(|m| m.capabilities);
            let vision_ok = !requires_vision || capabilities.as_ref().is_some_and(|c| c.vision);
            let tools_ok = !needs_tools || capabilities.as_ref().is_none_or(|c| c.tool_use);
            vision_ok && tools_ok
        })
        .or_else(|| {
            if requires_vision {
                return None;
            }
            // F7: when every known model lacks tool capability, fall back to
            // the first entry rather than failing the request entirely - the
            // downstream provider's own gating plus the agent loop's text
            // recovery pass handle the mismatch.
            tracing::warn!(
                "router: no tool-capable model found in tier; \
                 falling back to the first configured entry"
            );
            tier_config.models.first()
        })
}

/// Select the first usable entry from the resolved tier, with fallback to higher
/// and lower tiers when the resolved tier has no suitable model.
///
/// If `requires_vision` is false, the first entry is returned. Otherwise the
/// first model whose registry [`ModelInfo`] advertises `capabilities.vision` is
/// returned. If the resolved tier has no candidates (or none satisfy the vision
/// requirement), the search falls back to higher tiers first, then lower tiers,
/// until a non-empty tier is found.
fn select_tier_entry_with_fallback(
    config: &super::router_config::RouterConfig,
    tier: super::router_config::Tier,
    requires_vision: bool,
    needs_tools: bool,
    registry: Option<&ProviderRegistry>,
) -> Option<(super::router_config::TierEntry, super::router_config::Tier)> {
    let tiers = super::router_config::Tier::all();
    let requested_idx = tiers.iter().position(|t| *t == tier)?;

    // Build candidate tier order: every higher tier first (nearest upward),
    // then lower tiers (nearest downward), skipping the requested tier itself
    // (already checked by the caller). A capable model is preferred over a
    // weaker one when the requested tier is unconfigured.
    let higher = tiers.iter().skip(requested_idx + 1);
    let lower = tiers.iter().take(requested_idx).rev();

    higher.chain(lower).copied().find_map(|fallback_tier| {
        let tier_config = config.tier_config(fallback_tier);
        select_tier_entry(&tier_config, requires_vision, needs_tools, registry)
            .cloned()
            .map(|entry| (entry, fallback_tier))
    })
}
