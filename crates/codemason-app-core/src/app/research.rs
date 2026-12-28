//! Research/skill command handling for the TUI and GUI.
//!
//! Extracted from `app.rs` in REMPLAN.md M5 / T5.3.

use codemason_agent::event::Event;
use codemason_agent::storage::Storage;
use codemason_agent::{agent::ModelRef, event::EventBus, provider::ProviderRegistry};
use std::sync::Arc;

use crate::research_adapter::TuiResearchObserver;

use crate::app::research_documents::read_in_its_folder;
use crate::app::research_menu::ResearchCreate;
use crate::app::session_ops::QUESTION_DISMISSED_MARKER;
use crate::app::state::{App, LogLevel};

/// Resolve a provider API key for the deck's enrichment model.
///
/// Environment variables win (through the single resolver in
/// [`codemason_llm::provider::env_key`]), then the encrypted credential store. A
/// `None` result leaves the client keyless, which is valid for a local provider
/// such as Ollama and fatal only for a provider that then rejects the request -
/// in which case the deck falls back to its deterministic enrichment.
fn resolve_provider_api_key(provider_id: &str, storage: &Storage) -> Option<String> {
    if let Some(key) = codemason_llm::provider::env_key::provider_env_key(provider_id) {
        return Some(key);
    }
    match storage.get_provider_auth(provider_id) {
        Ok(key) => key,
        Err(error) => {
            tracing::debug!(
                provider = provider_id,
                %error,
                "credential store lookup failed; deck enrichment runs keyless"
            );
            None
        }
    }
}

/// Resolve a provider-specific base URL for the deck's enrichment model.
///
/// Only the providers whose endpoint is configurable by the user resolve to a
/// value here (Copilot, a generic OpenAI-compatible endpoint, Azure AI Foundry);
/// every other provider builds its client from its own default endpoint, so
/// `None` is the correct answer for it.
fn resolve_provider_base_url(
    provider_id: &str,
    storage: &Storage,
    config: Option<&codemason_agent::Config>,
) -> Option<String> {
    let setting_key = match provider_id {
        "copilot" => "copilot_api_base",
        "generic_openai" => "generic_openai_api_base",
        "azure_foundry" => "azure_foundry_api_base",
        "openai_account" => "openai_account_api_base",
        _ => return None,
    };
    storage
        .get_setting(setting_key)
        .ok()
        .flatten()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            config
                .and_then(|c| c.provider.get(provider_id))
                .and_then(|p| p.api.as_ref())
                .and_then(|api| api.base_url.clone())
        })
        .or_else(|| codemason_llm::provider::env_key::provider_env_base_url(provider_id))
}

/// Ask the user a single clarifying question through the app's question
/// surface (the inline card in the asking session's transcript, spec
/// `userquestion`) and wait for the answer.
///
/// Mirrors the `AskUserQuestion` tool: publishes [`Event::QuestionRequested`] on the
/// app event bus and awaits the matching [`Event::QuestionAnswered`] reply.
/// Returns `None` when the event bus closes before the user answers.
async fn ask_user_clarification(
    event_bus: &Arc<EventBus>,
    session_id: &str,
    question: &str,
    cancel: Option<&codemason_research::RunCancel>,
) -> Option<String> {
    let request_id = uuid::Uuid::new_v4().to_string();
    // Subscribe before publishing so the reply cannot be missed.
    let mut rx = event_bus.subscribe();
    event_bus.publish(Event::QuestionRequested {
        session_id: session_id.to_string(),
        request_id: request_id.clone(),
        question: question.to_string(),
        options: Vec::new(),
        // Free-text clarification: no options, so no default to fall back to.
        default_index: None,
        // A clarification answer is ordinary prose, not a credential.
        secret: false,
    });
    let cancelled = async {
        match cancel {
            Some(cancel) => cancel.cancelled().await,
            None => std::future::pending().await,
        }
    };
    tokio::pin!(cancelled);
    loop {
        let received = tokio::select! {
            received = rx.recv() => received,
            () = &mut cancelled => {
                // The run was stopped while the question waited (R-20):
                // settle the question with no answer so its card closes.
                event_bus.publish(Event::QuestionAnswered {
                    session_id: session_id.to_string(),
                    request_id,
                    response: String::new(),
                    secret: false,
                });
                return None;
            }
        };
        match received {
            Ok(Event::QuestionAnswered {
                session_id: ref answered_session,
                request_id: ref answered_request,
                response: ref answer,
                ..
            }) if answered_session == session_id && answered_request == &request_id => {
                return Some(answer.clone());
            }
            Ok(_) => {
                // Unrelated event; keep waiting.
            }
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                // Dropped events; keep waiting.
            }
            Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
        }
    }
}

/// Returns `true` when the user supplied a usable clarification answer.
fn clarification_answered(answer: &str) -> bool {
    !answer.trim().is_empty() && answer.trim() != QUESTION_DISMISSED_MARKER
}

/// Publish the terminal failure report for research run `name`.
///
/// The TUI's progress handler treats a finalize-phase error as the end of the
/// run: it marks the run's tracker failed and records the failure on the run's
/// progress card. Without this, a failed run (including a cancelled
/// clarification) leaves its card reading `running` indefinitely.
fn publish_run_failed(event_bus: &EventBus, session_id: &str, name: &str, error: &str) {
    use crate::research_progress::{SessionPhase, encode_cluster_progress_event};
    event_bus.publish(Event::AgentNotice {
        session_id: session_id.to_string(),
        message: encode_cluster_progress_event(
            name,
            name,
            SessionPhase::Finalize,
            "error",
            &format!("{name} failed: {error}"),
        ),
    });
}

/// Close research run `name`'s card as cancelled rather than failed (R-20).
///
/// A finalize-phase skip is the cancel marker the progress handler ends the
/// run on; the sources the run gathered stay on disk.
fn publish_run_cancelled(event_bus: &EventBus, session_id: &str, name: &str) {
    use crate::research_progress::{SessionPhase, encode_cluster_progress_event};
    event_bus.publish(Event::AgentNotice {
        session_id: session_id.to_string(),
        message: encode_cluster_progress_event(
            name,
            name,
            SessionPhase::Finalize,
            "skipped",
            &format!("{name} cancelled; sources gathered so far are kept"),
        ),
    });
}

/// Record the result of research run `name` in the run's own progress card.
///
/// A run reports everything in its card, so its result is one more
/// finalize-phase step there rather than a separate message in the transcript.
fn publish_run_result(event_bus: &EventBus, session_id: &str, name: &str, detail: &str) {
    use crate::research_progress::{SessionPhase, encode_cluster_progress_event};
    event_bus.publish(Event::AgentNotice {
        session_id: session_id.to_string(),
        message: encode_cluster_progress_event(name, name, SessionPhase::Finalize, "done", detail),
    });
}

/// Record in research run `name`'s card the setup step `detail` and the type
/// `kind` of what it runs.
fn publish_run_step(
    event_bus: &EventBus,
    session_id: &str,
    name: &str,
    detail: &str,
    kind: codemason_research::ResearchKind,
) {
    event_bus.publish(Event::AgentNotice {
        session_id: session_id.to_string(),
        message: crate::research_progress::encode_run_kind(name, detail, kind),
    });
}

/// The topic line of a `/research update` run's card.
const UPDATE_TOPIC: &str = "update (replay recorded invocation)";

/// The topic line of a `/research cluster` run's card.
const CLUSTER_TOPIC: &str = "concept extraction";

/// Maximum number of hits `/research search` returns, matching
/// `codemason research search`.
const SEARCH_RESULT_LIMIT: usize = 25;

/// Wrap `body` in a fenced code block tagged `lang` (empty for none).
fn code_block(lang: &str, body: &str) -> String {
    format!("```{lang}\n{}\n```", body.trim_end())
}

/// Holds a `/research` run's name in [`App::research_live_runs`] for as long
/// as the run's task lives, and frees it on drop - on success, failure or
/// panic alike.
struct LiveRunGuard {
    runs: Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
    cancels: ResearchCancels,
    name: String,
    cancel: codemason_research::RunCancel,
    /// The process-wide claim on the item, which also keeps a scheduled
    /// update or a Run now out while this run holds it. Released after
    /// [`Drop::drop`] below, as fields drop.
    _item: codemason_research::run_claim::ItemRunClaim,
}

/// The cancel handle of each live `/research` run, by name (R-20).
type ResearchCancels =
    Arc<std::sync::Mutex<std::collections::HashMap<String, codemason_research::RunCancel>>>;

impl LiveRunGuard {
    /// The handle that stops this run.
    fn cancel(&self) -> codemason_research::RunCancel {
        self.cancel.clone()
    }
}

impl Drop for LiveRunGuard {
    fn drop(&mut self) {
        // The cancel handle goes first: while the name is still claimed no
        // new run can register its own handle, which this removal would
        // otherwise delete, leaving that run uncancellable.
        crate::app::session_ops::recover_poisoned(self.cancels.lock(), "research_cancels")
            .remove(&self.name);
        crate::app::session_ops::recover_poisoned(self.runs.lock(), "research_live_runs")
            .remove(&self.name);
    }
}

/// Run `work` unless `cancel` fires first, in which case the run's card is
/// closed as cancelled (R-20). For runs with no item status to restore
/// (cluster, deck); a research session handles its own cancel.
async fn run_unless_cancelled(
    cancel: codemason_research::RunCancel,
    event_bus: &EventBus,
    session_id: &str,
    name: &str,
    work: impl std::future::Future<Output = ()>,
) {
    tokio::select! {
        () = work => {}
        () = cancel.cancelled() => publish_run_cancelled(event_bus, session_id, name),
    }
}

/// Everything a spawned `/research` run needs from the [`App`], captured
/// before the spawn so the task never borrows `self`.
///
/// Shared by `create`, `update` and `continue` so the session wiring lives in
/// one place.
#[derive(Clone)]
struct ResearchRunContext {
    tool_registry: Arc<codemason_agent::tool::ToolRegistry>,
    manager: codemason_research::ResearchManager,
    session_id: String,
    cwd: std::path::PathBuf,
    event_bus: Arc<EventBus>,
    storage: Arc<Storage>,
    config: Option<Arc<codemason_agent::Config>>,
    provider_registry: Arc<ProviderRegistry>,
    active_model: Option<ModelRef>,
    /// Stops the run's session (R-20); `None` when the run was not claimed.
    cancel: Option<codemason_research::RunCancel>,
    /// Where a `--review-plan` run waits for its decision (gap G5).
    plan_gates: crate::app::research_plan::PlanGates,
    /// Where a comparison or tracker waits for its list to be checked.
    recipe_gate: crate::app::research_review::AppRecipeGate,
}

impl ResearchRunContext {
    /// Build the research session for run `name` with `config`.
    fn build_session(
        &self,
        name: &str,
        config: &codemason_research::SessionConfig,
    ) -> codemason_research::ResearchSession {
        let session = crate::research_adapter::build_research_session(
            &self.tool_registry,
            self.manager.clone(),
            self.session_id.clone(),
            self.cwd.clone(),
            self.event_bus.clone(),
            Some(self.storage.clone()),
            self.config.clone(),
            Some(self.provider_registry.clone()),
            self.active_model.clone(),
            Some(name),
            config.web.max_queries,
        );
        let session = session.with_plan_gate(Arc::new(crate::app::research_plan::AppPlanGate {
            gates: self.plan_gates.clone(),
            event_bus: self.event_bus.clone(),
            project: self.cwd.clone(),
        }));
        let session = session.with_recipe_gate(Arc::new(self.recipe_gate.clone()));
        match &self.cancel {
            Some(cancel) => session.with_cancel(cancel.clone()),
            None => session,
        }
    }

    /// Tell run `name`'s card that the run made its item, at `created`.
    fn publish_made_item(&self, name: &str, created: chrono::DateTime<chrono::Utc>) {
        self.event_bus.publish(Event::AgentNotice {
            session_id: self.session_id.clone(),
            message: crate::research_progress::encode_made_item(name, created),
        });
    }

    /// Close run `name`'s card with its outcome: the result line, a
    /// cancellation, or the failure.
    fn publish_outcome(
        &self,
        verb: &str,
        name: &str,
        outcome: Result<codemason_research::RunOutcome, String>,
    ) {
        match outcome {
            Ok(o) => self.publish_result(verb, name, &o),
            Err(_) if self.cancel.as_ref().is_some_and(|c| c.is_cancelled()) => {
                publish_run_cancelled(&self.event_bus, &self.session_id, name);
            }
            Err(e) => publish_run_failed(&self.event_bus, &self.session_id, name, &e),
        }
    }

    /// Record a finished run's result (`verb` is `Created`, `Continued` or
    /// `Updated`) in run `name`'s card.
    fn publish_result(&self, verb: &str, name: &str, outcome: &codemason_research::RunOutcome) {
        publish_run_result(
            &self.event_bus,
            &self.session_id,
            name,
            &format!(
                "{verb} `research/{}` with {} sources{}{}",
                outcome.research_name,
                outcome.sources.len(),
                format_provider_calls(&outcome.provider_tool_calls),
                outcome.recipe_suffix(),
            ),
        );
    }

    /// The progress observer for run `name` researching `topic`.
    fn observer(&self, name: &str, topic: &str) -> Arc<dyn codemason_research::SessionObserver> {
        Arc::new(TuiResearchObserver {
            app_event_bus: self.event_bus.clone(),
            session_id: self.session_id.clone(),
            name: name.to_string(),
            topic: topic.to_string(),
        })
    }
}

/// Format a `provider_tool_calls` list as a human-readable suffix like
/// `", 12 search request(s) (web_search: 8, mf_search: 4)"`.
///
/// Delegates to [`codemason_research::provider_calls_suffix`] so the CLI and TUI
/// surfaces render the summary identically (see `ANTIPAT.md` M3.10).
fn format_provider_calls(calls: &[(String, usize)]) -> String {
    codemason_research::provider_calls_suffix(calls)
}

/// Why `create` does not run for a `name` that has an item, and what does.
fn name_taken(name: &str) -> String {
    format!(
        "{}. `/research update {name}` runs it again, `/research continue {name}` resumes it \
         and `/research delete {name}` removes it.",
        codemason_research::ResearchError::AlreadyExists(name.to_string())
    )
}

/// Run a research session, routing a `NeedsClarification` result through the
/// TUI question dialog and re-running once with the clarified topic.
///
/// Shared by the `/research create` and `/research update` spawns so the
/// clarification retry policy lives in one place.
async fn run_with_clarification(
    session: &codemason_research::ResearchSession,
    name: &str,
    title: &str,
    config: &codemason_research::SessionConfig,
    observer: Arc<dyn codemason_research::SessionObserver>,
    event_bus: &Arc<EventBus>,
    session_id: &str,
    cancel: Option<&codemason_research::RunCancel>,
) -> Result<codemason_research::RunOutcome, String> {
    match session.run(name, title, config, observer.clone()).await {
        Ok(outcome) => Ok(outcome),
        Err(codemason_research::ResearchError::NeedsClarification { question }) => {
            let answer = ask_user_clarification(event_bus, session_id, &question, cancel).await;
            let Some(answer) = answer.filter(|a| clarification_answered(a)) else {
                return Err("clarification cancelled".to_string());
            };
            let mut clarified = config.clone();
            clarified.input.topic = format!("{} (clarification: {answer})", clarified.input.topic);
            session
                .run(name, title, &clarified, observer)
                .await
                .map_err(|e| e.to_string())
        }
        Err(e) => Err(e.to_string()),
    }
}

/// Run concept-extraction for a `/research cluster` command end-to-end.
///
/// All progress and result events are published directly to `event_bus`; the
/// caller only has to spawn this future. Returns the written CONCEPTS.md path
/// on success, or an error string suitable for a final status line.
async fn run_cluster_extraction(
    root: &std::path::Path,
    valid_name: &codemason_research::ResearchName,
    name: &str,
    model_ref: ModelRef,
    model_label: &str,
    context_window: usize,
    provider_registry: Arc<ProviderRegistry>,
    storage: Option<Arc<Storage>>,
    event_bus: Arc<EventBus>,
    session_id: String,
) -> Result<std::path::PathBuf, String> {
    use crate::research_progress::{SessionPhase, encode_cluster_progress_event};

    let session_id_for_notice = session_id.clone();
    let publish_progress = |phase: SessionPhase, status: &str, detail: String| {
        event_bus.publish(Event::AgentNotice {
            session_id: session_id_for_notice.clone(),
            message: encode_cluster_progress_event(name, name, phase, status, &detail),
        });
    };

    publish_progress(
        SessionPhase::Setup,
        "started",
        "reading sources...".to_string(),
    );

    let payload = codemason_research::build_cluster_payload(root, valid_name, Some(context_window))
        .await
        .map_err(|e| format!("failed to read sources: {e}"))?;

    let file_list = payload.files.join(", ");
    publish_progress(
        SessionPhase::Setup,
        "done",
        format!(
            "read {} source file(s): {file_list}. payload: {} / {} bytes (truncated: {})",
            payload.files.len(),
            payload.total_bytes,
            payload.max_bytes,
            payload.truncated,
        ),
    );
    publish_progress(
        SessionPhase::Synthesize,
        "started",
        format!("sending concept-extraction prompt to {model_label}..."),
    );

    let prompt = codemason_research::build_concept_extraction_prompt(&payload);
    let reply = codemason_agent::send_one_shot_reply(
        provider_registry,
        storage,
        model_ref,
        None,
        prompt,
        Some(4_096),
    )
    .await
    .map_err(|e| format!("LLM call failed: {e}"))?;
    if reply.is_cut_off() {
        return Err(codemason_research::keep_partial_concepts(root, valid_name, &reply.text).await);
    }
    let text = reply.text;

    publish_progress(
        SessionPhase::Synthesize,
        "done",
        format!("LLM returned {} bytes", text.len()),
    );
    publish_progress(
        SessionPhase::Finalize,
        "started",
        "writing CONCEPTS.md...".to_string(),
    );

    let path = codemason_research::write_concepts_md(root, valid_name, &text)
        .await
        .map_err(|e| format!("failed to write CONCEPTS.md: {e}"))?;

    // The run's card is its only output: the result is the path written, and
    // the concepts themselves are read from that file.
    publish_progress(
        SessionPhase::Finalize,
        "done",
        format!(
            "concept extraction finished: wrote `{}` ({} bytes)",
            path.display(),
            text.len()
        ),
    );

    Ok(path)
}

/// Render the `[ok]` line a successful `/research deck` run records as its
/// closing stage's detail in the run's card. One line, because a deck stage
/// row is drawn as one line.
///
/// The per-status counts come from the written deck's own diff (FR-010), so this
/// line can never disagree with the file on disk. FR-013's no-change case says
/// so explicitly instead of reporting a deck full of zeroes.
#[must_use]
fn format_deck_success_line(
    name: &str,
    path: &std::path::Path,
    pair: &codemason_research::deck::ReportPair,
    outcome: &codemason_research::deck::DeckOutcome,
) -> String {
    if outcome.no_changes {
        return format!(
            "[ok] Wrote `{path}` for `{name}` \
             ({} to {}): no changes detected between the two reports.{pptx}",
            pair.older_label(),
            pair.newer_label(),
            path = path.display(),
            pptx = format_deck_pptx_line(outcome),
        );
    }
    format!(
        "[ok] Wrote `{path}` for `{name}` ({} to {}): \
         NEW {}, ADDED {}, UPDATE {}, OLD {} - {} change(s) across {} element slide(s).{pptx}",
        pair.older_label(),
        pair.newer_label(),
        outcome.new_count,
        outcome.added_count,
        outcome.update_count,
        outcome.old_count,
        outcome.change_count(),
        outcome.document.elements.len(),
        path = path.display(),
        pptx = format_deck_pptx_line(outcome),
    )
}

/// The FR-030 second-artifact line appended to a deck success message.
///
/// A written presentation is reported by path; an absent capability adds
/// nothing, so a session with no PowerPoint server reads exactly as it did
/// before the export existed. A failure is reported because the user asked for a
/// deck and should know one of its two artifacts is missing, but it is phrased as
/// a warning: the markdown deck is on disk and complete.
#[must_use]
fn format_deck_pptx_line(outcome: &codemason_research::deck::DeckOutcome) -> String {
    use codemason_research::deck_pptx::DeckPptxOutcome;
    match &outcome.pptx {
        DeckPptxOutcome::Unavailable => String::new(),
        DeckPptxOutcome::Written { path, slides, .. } => {
            format!(" Also wrote `{}` ({slides} slides).", path.display())
        }
        DeckPptxOutcome::Failed { reason } => {
            format!(
                " [warn] PowerPoint export skipped: {reason} (the markdown deck is unaffected)."
            )
        }
    }
}

/// What the file at `path` of an item is, in words, by its name.
fn document_word(path: &std::path::Path) -> &'static str {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let words = [
        ("UPDATE-", "newsletter"),
        ("RESEARCH", "report"),
        ("REPORT-", "report"),
        ("CHANGES-", "list of changes"),
    ];
    let word = words.iter().find(|(start, _)| name.starts_with(start));
    word.map_or("deck", |(_, word)| word)
}

impl App {
    /// Render `/research` help and update the status message. Used by both the
    /// Help early-return and the defensive fallback in the dispatch match.
    fn show_research_help(&mut self) {
        self.append_assistant_text(
            &codemason_research::cli::ResearchCliCommand::build_help_message_for("/research"),
        );
        self.status = crate::status_text::RESEARCH_HELP.to_string();
    }

    pub(crate) fn handle_research_command(&mut self, args: &str) {
        use codemason_research::cli::ResearchCliCommand;

        let cmd = ResearchCliCommand::parse(args);
        // The card and the frontmatter get the form that replays to the same
        // values. A line that means nothing stays as typed.
        let line = match cmd {
            ResearchCliCommand::Invalid(_) => format!("/research {args}"),
            _ => codemason_research::cli::recorded_slash_invocation(args),
        };
        self.dispatch_research_command(cmd, line);
    }

    /// Run an already-parsed `/research` command.
    ///
    /// The typed command parses its arguments and calls this; the Research
    /// menu's Create dialog builds the command from the values it collected
    /// and calls it with the invocation its options spell, so both reach the
    /// same arms, report in the same words and record the same frontmatter.
    ///
    /// # Arguments
    ///
    /// * `cmd` - the parsed command.
    /// * `invocation` - the `/research` line, in the form
    ///   [`recorded_slash_invocation`] writes: the run's card shows it, Retry
    ///   runs it again, and the item's frontmatter records it.
    ///
    /// [`recorded_slash_invocation`]:
    /// codemason_research::cli::recorded_slash_invocation
    pub(crate) fn dispatch_research_command(
        &mut self,
        cmd: codemason_research::cli::ResearchCliCommand,
        invocation: String,
    ) {
        self.dispatch_research_run(cmd, invocation, None);
    }

    /// [`Self::dispatch_research_command`], for a `create` that may run an item
    /// which is there already.
    ///
    /// # Arguments
    ///
    /// * `cmd`, `invocation` - as there.
    /// * `made` - when the item was created, if an earlier run of the same
    ///   command made it: `create` then runs that item again, and no other of
    ///   its name.
    fn dispatch_research_run(
        &mut self,
        cmd: codemason_research::cli::ResearchCliCommand,
        invocation: String,
        made: Option<chrono::DateTime<chrono::Utc>>,
    ) {
        use codemason_research::cli::ResearchCliCommand;
        use codemason_research::{ResearchIo, ResearchManager, ResearchName};

        if matches!(cmd, ResearchCliCommand::Help) {
            self.show_research_help();
            return;
        }
        // `self.cwd` is a `~`-collapsed DISPLAY string (see `App::new`), so it
        // must never be used to build filesystem paths: joining "research"
        // onto "~/Projects/codemason" yields a relative path that tokio fs
        // resolves against the process cwd, creating a literal `~/` directory
        // tree inside the project. `cwd_path` carries the real absolute path.
        let research_root = self.cwd_path.join("research");
        let manager = match &self.research_manager {
            Some(manager) if manager.root() == research_root.as_path() => manager.clone(),
            _ => {
                let manager = ResearchManager::new(research_root);
                self.research_manager = Some(manager.clone());
                manager
            }
        };
        if tokio::runtime::Handle::try_current().is_err() {
            self.append_assistant_text(
                "From: /research\n\n**Error:** async runtime not available in this context.",
            );
            return;
        }

        if !self.ensure_session() {
            return;
        }
        // Session id: ensure_session() guarantees this is Some.
        let session_id = self.session.session_id.clone().unwrap_or_default();

        // Checked here too: the Create dialog builds its command without the
        // parser that refuses a flag the type does not take.
        let recipe = cmd.recipe_options();

        match cmd {
            // FUNC-043: `Help` is handled above; a no-op here avoids the
            // `unreachable!()` panic if the early-return ever changes. Reuse
            // the shared helper so help rendering lives in exactly one place.
            ResearchCliCommand::Help => {
                self.show_research_help();
            }
            ResearchCliCommand::Create {
                name,
                topic,
                from_urls,
                from_files,
                iterations,
                depth,
                tier,
                chapter_count,
                mode,
                summarization_model,
                research_model,
                compression_model,
                final_report_model,
                max_concurrent_research_units,
                clarify,
                format,
                sources_dir,
                template,
                fetch_concurrency,
                use_local,
                use_specs,
                use_low_relevance,
                papers,
                use_pdf,
                oa_recovery,
                fetch_timeout_secs,
                local_concurrency,
                web_phase_timeout_secs,
                local_phase_timeout_secs,
                search_max_retries,
                search_retry_base_delay_ms,
                max_web_results,
                max_search_calls,
                max_queries,
                max_local_sources,
                max_synthesis_sources,
                max_concepts,
                max_findings,
                brief,
                evaluate,
                review_plan,
                collection,
                tags,
                url_cloak,
                ignore_site_rules,
                max_age,
                domain_filter,
                research_type: _,
                alternatives: _,
                properties: _,
                no_review: _,
            } => {
                let recipe = match recipe {
                    Ok(recipe) => recipe,
                    Err(refusal) => {
                        self.status = "research: create invalid option".to_string();
                        self.refuse_research_run(&name, &topic, Some(&invocation), &refusal);
                        return;
                    }
                };
                // Reject an unusable name before announcing the run or seeding
                // its progress tracker.
                let research_name = match ResearchName::try_new(&name) {
                    Ok(research_name) => research_name,
                    Err(e) => {
                        self.status = "research: create invalid name".to_string();
                        self.refuse_research_run(
                            &name,
                            &topic,
                            Some(&invocation),
                            &format!("invalid research name `{name}`: {e}"),
                        );
                        return;
                    }
                };
                // A name already on disk is refused here (R-49), before the
                // run is claimed, logged and spawned. A name whose run is
                // live also has its directory, so that case is left to
                // `claim_research_run`, which says the run is in progress.
                let live = crate::app::session_ops::recover_poisoned(
                    self.research_live_runs.lock(),
                    "research_live_runs",
                )
                .contains(&name);
                let is_there = ResearchIo::item_dir(manager.root(), &research_name).is_dir();
                if !live && made.is_none() && is_there {
                    self.status = crate::status_text::RESEARCH_NAME_EXISTS.to_string();
                    self.refuse_research_run(&name, &topic, Some(&invocation), &name_taken(&name));
                    return;
                }
                // A run in a collection takes its instructions, pinned sources
                // and defaults (gap G6); a collection that does not exist
                // refuses the run rather than starting it without them.
                let collection_spec = match &collection {
                    Some(c) => match codemason_research::collection::load(manager.root(), c) {
                        Ok(spec) => Some(spec),
                        Err(e) => {
                            self.status =
                                crate::status_text::RESEARCH_UNKNOWN_COLLECTION.to_string();
                            self.refuse_research_run(
                                &name,
                                &topic,
                                Some(&invocation),
                                &e.to_string(),
                            );
                            return;
                        }
                    },
                    None => None,
                };
                if topic.trim().is_empty() && from_urls.is_empty() && from_files.is_empty() {
                    self.status = "research: create needs a topic".to_string();
                    self.refuse_research_run(
                        &name,
                        &topic,
                        Some(&invocation),
                        "`/research create` needs a topic to research: give one after the \
                         name, or seed the run with `--from-url` or `--from-file`",
                    );
                    return;
                }
                // A run reports in its own progress card in the message
                // window, so it writes nothing to the status line: the card
                // carries the name, topic, phases and counts, and a status
                // line repeating them was a second, coarser copy of the same
                // run. Only a command that refuses before starting (an invalid
                // name, a name already running) still leaves a status behind.
                let Some(live) = self.claim_research_run("create", &name) else {
                    return;
                };
                self.push_log_no_agent(
                    LogLevel::Info,
                    if !from_urls.is_empty() {
                        format!(
                            "research: create '{name}' from URL(s): {}",
                            from_urls.join(", ")
                        )
                    } else {
                        format!("research: create '{name}' for topic: {topic}")
                    },
                );
                // Seed the live progress tracker so the message window shows
                // the run's card. Each `/research create` gets its own tracker
                // so older runs stay visible. The card carries the command
                // that ran, in the form that Retry reads back, along with
                // everything else the run reports, so nothing about the run is
                // written outside it.
                self.begin_research_progress(
                    crate::research_progress::ResearchProgress::new(&name, &topic)
                        .with_kind(recipe.kind)
                        .with_invocation(invocation.clone()),
                );
                // Use the shared `derive_title` so the TUI produces the same
                // full-topic title as the CLI and HTTP server (not just the
                // first word). The session derives the real topic from the
                // fetched page when `--from-url` is used without a topic, or
                // from the extracted document when `--from-file` is used.
                let title = codemason_research::derive_title_files(
                    &topic,
                    from_urls.first().map(String::as_str),
                    &from_files,
                );
                let mut req = codemason_research::ResearchRunRequest {
                    name: name.clone(),
                    topic: topic.clone(),
                    title: Some(title.clone()),
                    from_urls: from_urls.clone(),
                    from_files: from_files.clone(),
                    sources_dir,
                    template,
                    depth,
                    tier,
                    chapter_count,
                    mode,
                    iterations,
                    output_format: format.clone(),
                    use_local,
                    use_specs,
                    use_low_relevance,
                    papers,
                    use_pdf,
                    open_access_recovery: oa_recovery,
                    fetch_concurrency,
                    local_concurrency,
                    fetch_timeout_secs,
                    web_phase_timeout_secs,
                    local_phase_timeout_secs,
                    search_max_retries,
                    search_retry_base_delay_ms,
                    max_web_results,
                    max_search_calls,
                    max_queries,
                    max_local_sources,
                    max_synthesis_sources,
                    max_concepts,
                    max_findings,
                    summarization_model,
                    clarify,
                    brief,
                    research_model,
                    compression_model,
                    final_report_model,
                    max_concurrent_research_units,
                    // Omitted -> None, so `research.evaluate.enabled` applies.
                    evaluate: evaluate.then_some(true),
                    review_plan,
                    collection,
                    tags,
                    url_cloak,
                    ignore_site_rules,
                    max_age,
                    domain_filter,
                    invocation: Some(invocation),
                    recipe,
                    ignored_settings: Vec::new(),
                    dropped_options: Vec::new(),
                };
                if let Some(spec) = &collection_spec {
                    codemason_research::collection::apply_to_request(spec, &mut req);
                }
                let ctx = self.research_run_context(&manager, &session_id, &name);
                let config = codemason_research::build_session_config(&req, ctx.config.as_deref());
                let session = ctx.build_session(&name, &config);
                let observer = ctx.observer(&name, &topic);
                let name_for_spawn = name.clone();
                tokio::spawn(async move {
                    let _live = live;
                    let name = name_for_spawn;
                    // The item can have been replaced since the card's run made it.
                    if let Some(made) = made
                        && let Ok(item) = manager.show(&name).await
                        && item.created_at != made
                    {
                        ctx.publish_outcome("Created", &name, Err(name_taken(&name)));
                        return;
                    }
                    let outcome = run_with_clarification(
                        &session,
                        &name,
                        &title,
                        &config,
                        observer,
                        &ctx.event_bus,
                        &ctx.session_id,
                        ctx.cancel.as_ref(),
                    )
                    .await;
                    // There was no item, or this card's own: the one that is
                    // there now can be run again.
                    if outcome.is_err()
                        && let Ok(item) = manager.show(&name).await
                    {
                        ctx.publish_made_item(&name, item.created_at);
                    }
                    ctx.publish_outcome("Created", &name, outcome);
                });
            }
            ResearchCliCommand::List { all, json } => {
                self.status = crate::status_text::research_listing(all);
                let mgr = manager.clone();
                self.spawn_research_query(&session_id, "list", async move {
                    // Read-only: `list` scans the directories itself, so it is
                    // current without rewriting the index (`reindex` does that).
                    let items = mgr.list(all).await.map_err(|e| e.to_string())?;
                    let rows: Vec<(String, String, String, String, String, String)> = items
                        .into_iter()
                        .map(|i| {
                            (
                                i.name.to_string(),
                                i.title,
                                i.topic,
                                i.status.as_str().to_string(),
                                i.created_at.to_rfc3339(),
                                i.modified_at.to_rfc3339(),
                            )
                        })
                        .collect();
                    Ok(Some(if json {
                        code_block("json", &codemason_research::render_list_output_json(&rows))
                    } else {
                        code_block("", &codemason_research::render_list_output(&rows))
                    }))
                });
            }
            ResearchCliCommand::Open { name } => {
                self.status = crate::status_text::research_opening(&name);
                let mgr = manager.clone();
                let event_bus = self.event_bus.clone();
                let askers = self.session_windows.research_askers.clone();
                let asker = session_id.clone();
                self.spawn_research_opening(&session_id, async move {
                    let item = mgr.show(&name).await.map_err(|e| e.to_string())?;
                    // The report may be dated (`RESEARCH-YYYY-MM-DD.md`) or the
                    // legacy undated `RESEARCH.md`; resolve the one that exists.
                    let path = codemason_research::ResearchIo::resolve_research_md(
                        mgr.root(),
                        &item.name,
                        item.created_at,
                    )
                    .await
                    .map_err(|e| format!("failed to locate the research report: {e}"))?;
                    let content = codemason_research::ResearchIo::read_file(&path)
                        .await
                        .map_err(|e| format!("failed to read the research report: {e}"))?;
                    let (_frontmatter, body) =
                        codemason_research::ResearchIo::split_frontmatter(&content);
                    askers.note(&path, &asker);
                    event_bus.publish(Event::OpenResearchView {
                        name: item.name.to_string(),
                        path,
                        markdown: body,
                    });
                    Ok(None)
                });
            }
            ResearchCliCommand::Search { query, json } => {
                self.status = crate::status_text::research_searching(&query);
                let mgr = manager.clone();
                self.spawn_research_query(&session_id, "search", async move {
                    let hits = mgr
                        .search(&query, SEARCH_RESULT_LIMIT)
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok(Some(if json {
                        let rows: Vec<(String, String, String, String)> = hits
                            .into_iter()
                            .map(|h| (h.name, h.title, h.snippet, h.path.display().to_string()))
                            .collect();
                        code_block(
                            "json",
                            &codemason_research::render_search_output_json(&rows),
                        )
                    } else {
                        let rows: Vec<(String, String, String)> = hits
                            .into_iter()
                            .map(|h| (h.name, h.title, h.snippet))
                            .collect();
                        code_block("", &codemason_research::render_search_output(&rows))
                    }))
                });
            }
            ResearchCliCommand::Show { name, json } => {
                self.status = crate::status_text::research_showing(&name);
                let mgr = manager.clone();
                self.spawn_research_query(&session_id, "show", async move {
                    let item = mgr.show(&name).await.map_err(|e| e.to_string())?;
                    let sources = codemason_research::show_source_rows(&item.sources);
                    let render = if json {
                        codemason_research::render_show_output_json
                    } else {
                        codemason_research::render_show_output
                    };
                    let body = render(
                        item.name.as_ref(),
                        &item.title,
                        &item.topic,
                        item.status.as_str(),
                        &item.created_at.to_rfc3339(),
                        &item.modified_at.to_rfc3339(),
                        &sources,
                    );
                    Ok(Some(code_block(if json { "json" } else { "" }, &body)))
                });
            }
            ResearchCliCommand::Delete { name, yes } => {
                if !yes {
                    // This command opens no confirm dialog, so the `--yes`
                    // flag is the confirmation.
                    self.append_assistant_text(&format!(
                        "From: /research delete\n\nNot deleted. Deleting `research/{name}` \
                         cannot be undone; confirm with `/research delete {name} --yes`."
                    ));
                    return;
                }
                // Deleting the directory of a live run would pull it out
                // from under the run's writes, so refuse until it finishes.
                // The check claims the name in the same lock: the guard moves
                // into the delete task, so an `update` or `continue` cannot
                // claim the name while the background delete is pending.
                let Some(item) = self.claim_research_item(&name) else {
                    self.status = crate::status_text::research_not_deleted(&name);
                    self.append_assistant_text(&format!(
                        "From: /research delete\n\nNot deleted. A research run for `{name}` is \
                         still in progress; delete it after the run finishes."
                    ));
                    return;
                };
                // A delete cannot be stopped part-way, so its guard registers
                // no cancel handle and `/research cancel` reports it as not
                // running.
                let guard = self.live_run_guard_without_cancel(&name, item);
                self.status = crate::status_text::research_deleting(&name);
                let mgr = manager.clone();
                self.spawn_research_query(&session_id, "delete", async move {
                    let _guard = guard;
                    mgr.delete(&name).await.map_err(|e| e.to_string())?;
                    Ok(Some(format!("[ok] Deleted research/{name}.")))
                });
            }
            ResearchCliCommand::Archive { name } => {
                self.status = crate::status_text::research_archiving(&name);
                let mgr = manager.clone();
                self.spawn_research_query(&session_id, "archive", async move {
                    mgr.archive(&name).await.map_err(|e| e.to_string())?;
                    Ok(Some(format!("[ok] Archived research/{name}.")))
                });
            }
            ResearchCliCommand::Export {
                name,
                format,
                update,
            } => {
                let which = codemason_research::ExportWhich::newest(update);
                self.spawn_research_export(manager, &name, format, which);
            }
            ResearchCliCommand::Schedule {
                name,
                schedule,
                notify_always,
            } => {
                let body = match self.research_schedule(&name, &schedule, notify_always) {
                    Ok(line) => match self.research_span_warning(&name, &schedule) {
                        Some(warning) => format!("[ok] {line}\n\n**Warning:** {warning}"),
                        None => format!("[ok] {line}"),
                    },
                    Err(e) => format!("**Error:** {e}"),
                };
                self.append_assistant_text(&format!("From: {invocation}\n\n{body}"));
            }
            ResearchCliCommand::Ask { name, question } => {
                self.research_ask_load(&name);
                self.spawn_research_ask(&name, &question, Some(session_id.clone()));
            }
            ResearchCliCommand::Extract { name, columns, .. } => {
                let parsed: Vec<_> = columns
                    .iter()
                    .filter_map(|c| codemason_research::extract::ExtractColumn::parse(c))
                    .collect();
                self.research_extract_load(&name);
                self.spawn_research_extract(&name, parsed, Some(session_id.clone()));
            }
            ResearchCliCommand::Collection(action) => {
                let body = self.run_collection_action(action);
                self.append_assistant_text(&format!("From: {invocation}\n\n{body}"));
            }
            ResearchCliCommand::Move { name, collection } => {
                let target = collection.clone().unwrap_or_else(|| "none".to_string());
                self.status = format!("research: moving '{name}' to {target}...");
                // A collection that does not exist is refused, so a typo does
                // not file the item under a name no collection has.
                if let Some(c) = &collection
                    && let Err(e) = codemason_research::collection::load(manager.root(), c)
                {
                    self.append_assistant_text(&format!("From: {invocation}\n\n**Error:** {e}"));
                    return;
                }
                // A run's last write would undo the move (or the move would
                // overwrite the run's metadata), so the item is claimed as a
                // delete claims it and held until the frontmatter is written.
                let Some(item) = self.claim_research_item(&name) else {
                    self.status = crate::status_text::research_not_moved(&name);
                    self.append_assistant_text(&format!(
                        "From: {invocation}\n\nNot moved. A research run for `{name}` is still \
                         in progress; move it after the run finishes."
                    ));
                    return;
                };
                let guard = self.live_run_guard_without_cancel(&name, item);
                let mgr = manager.clone();
                self.spawn_research_query(&session_id, "move", async move {
                    let _guard = guard;
                    mgr.set_collection(&name, collection.as_deref())
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok(Some(match collection {
                        Some(c) => format!("[ok] Moved research/{name} to collection '{c}'."),
                        None => format!("[ok] Took research/{name} out of its collection."),
                    }))
                });
            }
            ResearchCliCommand::Plan { name, approve } => {
                let decision = if approve {
                    codemason_research::PlanDecision::Approve(Vec::new())
                } else {
                    codemason_research::PlanDecision::Cancel
                };
                let body = match self.research_plan_decide(&name, decision) {
                    Ok(line) => format!("[ok] {line}"),
                    Err(e) => format!("**Error:** {e}"),
                };
                self.append_assistant_text(&format!("From: {invocation}\n\n{body}"));
            }
            ResearchCliCommand::Unschedule { name } => {
                let body = match self.research_unschedule(&name) {
                    Ok(line) => format!("[ok] {line}"),
                    Err(e) => format!("**Error:** {e}"),
                };
                self.append_assistant_text(&format!("From: {invocation}\n\n{body}"));
            }
            ResearchCliCommand::Unarchive { name } => {
                self.status = format!("research: unarchiving '{name}'...");
                let mgr = manager.clone();
                self.spawn_research_query(&session_id, "unarchive", async move {
                    mgr.unarchive(&name).await.map_err(|e| e.to_string())?;
                    Ok(Some(format!("[ok] Unarchived research/{name}.")))
                });
            }
            ResearchCliCommand::Continue { name, message } => {
                // Add the follow-up to the item's plan (marking it in
                // progress), then re-run the session on the plan's topic -
                // the same flow as `codemason research continue`.
                let Some(live) = self.claim_research_run("continue", &name) else {
                    return;
                };
                self.push_log_no_agent(LogLevel::Info, format!("research: continue '{name}'"));
                // The card's topic line says what is being resumed, so the run
                // writes nothing to the transcript outside its card.
                self.begin_research_progress(
                    crate::research_progress::ResearchProgress::new(
                        &name,
                        format!(
                            "continue{}",
                            message
                                .as_ref()
                                .map(|m| format!(" with follow-up: {m}"))
                                .unwrap_or_default()
                        ),
                    )
                    .with_invocation(invocation.clone()),
                );
                let ctx = self.research_run_context(&manager, &session_id, &name);
                tokio::spawn(async move {
                    let _live = live;
                    let run_result: Result<_, String> = async {
                        let state = ctx
                            .manager
                            .continue_item(&name, message.as_deref())
                            .await
                            .map_err(|e| e.to_string())?;
                        let topic = state.plan.topic.clone();
                        let (title, recorded) = match ctx.manager.show(&name).await {
                            Ok(item) => (item.title, item.invocation),
                            Err(_) => (name.clone(), None),
                        };
                        // The run keeps its recorded options (mode, depth, ...).
                        let req = codemason_research::ResearchRunRequest::for_continue(
                            &name,
                            &title,
                            &topic,
                            recorded.as_deref(),
                        );
                        let mut config =
                            codemason_research::build_session_config(&req, ctx.config.as_deref());
                        // A run stopped after gathering picks up from its
                        // checkpoint instead of fetching again (R-21).
                        config.resume = true;
                        let session = ctx.build_session(&name, &config);
                        run_with_clarification(
                            &session,
                            &name,
                            &title,
                            &config,
                            ctx.observer(&name, &topic),
                            &ctx.event_bus,
                            &ctx.session_id,
                            ctx.cancel.as_ref(),
                        )
                        .await
                    }
                    .await;
                    ctx.publish_outcome("Continued", &name, run_result);
                });
            }
            ResearchCliCommand::Update { name, track } => {
                // Replay the invocation recorded in the item's frontmatter and
                // overwrite RESEARCH.md (and its supporting files) with a
                // fresh run, or turn a report into a tracker. The lookup is async, so all item work happens in
                // the spawned task - mirroring the `create` spawn pattern.
                let Some(live) = self.claim_research_run("update", &name) else {
                    return;
                };
                self.push_log_no_agent(LogLevel::Info, format!("research: update '{name}'"));
                // The type of a plain update is known once its item is read,
                // which the task below does and reports.
                let kind = match track {
                    Some(_) => codemason_research::ResearchKind::Track,
                    None => codemason_research::ResearchKind::Report,
                };
                self.begin_research_progress(
                    crate::research_progress::ResearchProgress::new(&name, UPDATE_TOPIC)
                        .with_kind(kind)
                        .with_invocation(invocation.clone()),
                );
                let ctx = self.research_run_context(&manager, &session_id, &name);
                tokio::spawn(async move {
                    let _live = live;
                    let run_result: Result<_, String> = async {
                        let item = ctx
                            .manager
                            .show(&name)
                            .await
                            .map_err(|e| format!("research item `{name}` not found: {e}"))?;
                        let req = codemason_research::ResearchRunRequest::for_update(
                            ctx.manager.root(),
                            &item,
                            track.as_ref(),
                        )?;
                        // Echo the replayed command line in the run's card so
                        // it shows what was executed.
                        let command = req.invocation.as_deref().unwrap_or_default();
                        publish_run_step(
                            &ctx.event_bus,
                            &ctx.session_id,
                            &name,
                            &format!("replaying `{command}`"),
                            req.recipe.kind,
                        );
                        let config =
                            codemason_research::build_session_config(&req, ctx.config.as_deref());
                        let session = ctx.build_session(&name, &config);
                        run_with_clarification(
                            &session,
                            &name,
                            &item.title,
                            &config,
                            ctx.observer(&name, &req.topic),
                            &ctx.event_bus,
                            &ctx.session_id,
                            ctx.cancel.as_ref(),
                        )
                        .await
                    }
                    .await;
                    ctx.publish_outcome("Updated", &name, run_result);
                });
            }
            ResearchCliCommand::Cluster { name, force, .. } => match ResearchName::try_new(&name) {
                Ok(valid_name) => {
                    let root = manager.root().to_path_buf();
                    let item_dir = ResearchIo::item_dir(&root, &valid_name);
                    let sources_dir = ResearchIo::sources_dir(&root, &valid_name);
                    if !item_dir.exists() {
                        self.status =
                            crate::status_text::research_cluster_refused(&name, "folder missing");
                        self.refuse_cluster(
                            &name,
                            &invocation,
                            &format!("research folder `research/{name}` does not exist."),
                        );
                    } else if !sources_dir.exists() || !sources_dir.is_dir() {
                        self.status =
                            crate::status_text::research_cluster_refused(&name, "no sources");
                        self.refuse_cluster(
                            &name,
                            &invocation,
                            &format!("`research/{name}/sources/` folder not found."),
                        );
                    } else {
                        // Only the first entry is read: emptiness is all that
                        // matters, and a large sources folder must not stall
                        // the UI thread while it is counted.
                        let is_empty = match std::fs::read_dir(&sources_dir) {
                            Ok(mut entries) => entries.next().is_none(),
                            Err(e) => {
                                self.status = crate::status_text::research_cluster_refused(
                                    &name,
                                    "unreadable",
                                );
                                self.refuse_cluster(
                                    &name,
                                    &invocation,
                                    &format!("cannot read `research/{name}/sources/`: {e}"),
                                );
                                return;
                            }
                        };
                        if is_empty {
                            self.status = crate::status_text::research_cluster_refused(
                                &name,
                                "empty sources",
                            );
                            self.refuse_cluster(
                                &name,
                                &invocation,
                                &format!("`research/{name}/sources/` is empty."),
                            );
                            return;
                        }
                        let concepts_path = ResearchIo::concepts_md_path(&root, &valid_name);
                        if concepts_path.exists() && !force {
                            self.status = crate::status_text::research_cluster_refused(
                                &name,
                                "already clustered",
                            );
                            self.refuse_cluster(
                                &name,
                                &invocation,
                                &format!(
                                    "`research/{name}/CONCEPTS.md` already exists. \
                                     Re-run with `--force` to overwrite it."
                                ),
                            );
                            return;
                        }
                        let model_ref = self
                            .session
                            .selected_model
                            .as_deref()
                            .and_then(codemason_agent::agent::ModelRef::split_slash);
                        let Some(model_ref) = model_ref else {
                            self.status = crate::status_text::research_cluster_refused(
                                &name,
                                "no model selected",
                            );
                            self.refuse_cluster(
                                &name,
                                &invocation,
                                "no model selected. \
                                 Choose a provider/model with /provider or /model first.",
                            );
                            return;
                        };
                        let context_window = self
                            .selected_model_context_window()
                            .unwrap_or(codemason_research::DEFAULT_CONTEXT_WINDOW_TOKENS);
                        let model_label = self.session.selected_model.clone().unwrap_or_default();

                        let Some(live) = self.claim_research_run("cluster", &name) else {
                            return;
                        };
                        // The card's topic line says what the run does, so
                        // it writes nothing to the transcript outside its card.
                        self.begin_research_progress(
                            crate::research_progress::ResearchProgress::new(
                                &name,
                                if force {
                                    format!("{CLUSTER_TOPIC} (overwriting CONCEPTS.md)")
                                } else {
                                    CLUSTER_TOPIC.to_string()
                                },
                            )
                            .with_invocation(invocation.clone())
                            .completing_at_finalize(),
                        );

                        let provider_registry = self.provider_registry.clone();
                        let storage = Some(self.storage.clone());
                        let event_bus = self.event_bus.clone();
                        let session_id = session_id.clone();

                        tokio::spawn(async move {
                            let cancel = live.cancel();
                            let _live = live;
                            let work = async {
                                match run_cluster_extraction(
                                    &root,
                                    &valid_name,
                                    &name,
                                    model_ref,
                                    &model_label,
                                    context_window,
                                    provider_registry,
                                    storage,
                                    event_bus.clone(),
                                    session_id.clone(),
                                )
                                .await
                                {
                                    // Success already published its final
                                    // progress step, which carries the result.
                                    Ok(_) => {}
                                    Err(e) => {
                                        publish_run_failed(&event_bus, &session_id, &name, &e);
                                    }
                                }
                            };
                            run_unless_cancelled(cancel, &event_bus, &session_id, &name, work)
                                .await;
                        });
                    }
                }
                Err(e) => {
                    self.status = crate::status_text::RESEARCH_CLUSTER_INVALID_NAME.to_string();
                    self.refuse_cluster(
                        &name,
                        &invocation,
                        &format!("invalid research name `{name}`: {e}"),
                    );
                }
            },
            ResearchCliCommand::Cancel { name } => {
                if !self.request_research_cancel(&name) {
                    self.append_assistant_text(&format!(
                        "From: /research cancel\n\nNo research run for `{name}` is in progress."
                    ));
                }
            }
            ResearchCliCommand::Reindex => {
                self.status = "research: rebuilding the index...".to_string();
                let mgr = manager.clone();
                self.spawn_research_query(&session_id, "reindex", async move {
                    mgr.refresh_index().await.map_err(|e| e.to_string())?;
                    Ok(Some(
                        "Rebuilt `research/INDEX.md` and `research/.index.json` from disk."
                            .to_string(),
                    ))
                });
            }
            ResearchCliCommand::Config => {
                // A config that fails to load is reported by
                // `load_research_config`; the built-in defaults are shown then.
                let config = self.load_research_config(None).unwrap_or_default();
                let research = codemason_research::effective_research_settings(&config);
                let body = serde_json::to_string_pretty(&research)
                    .unwrap_or_else(|e| format!("failed to render the research settings: {e}"));
                self.append_assistant_text(&format!(
                    "From: /research config\n\nEffective `research` settings \
                     (`codemason.json` over built-in defaults; per-run flags override these):\n\n{}",
                    code_block("json", &body)
                ));
            }
            ResearchCliCommand::Deck {
                name,
                from,
                to,
                elements,
                include_old,
                out,
                force,
            } => self.handle_research_deck(
                &manager,
                &name,
                codemason_research::deck::DeckRunOptions {
                    from,
                    to,
                    elements,
                    include_old,
                    out,
                    force,
                },
                invocation,
            ),
            ResearchCliCommand::Invalid(arg) => {
                // A run command that names its item is refused on that run's
                // card, as a refusal after parsing is; only a command with no
                // run target keeps a block of its own.
                let target = invocation
                    .strip_prefix("/research")
                    .and_then(codemason_research::cli::run_target);
                match target {
                    Some((verb, name)) => {
                        self.status = format!("research: {verb} invalid option");
                        self.refuse_research_run(
                            &name,
                            &format!("/research {verb}"),
                            Some(&invocation),
                            &format!("{arg}. Try `/research help`."),
                        );
                    }
                    None => self.append_assistant_text(&format!(
                        "From: /research\n\n**Error:** {arg}. Try `/research help`."
                    )),
                }
            }
            ResearchCliCommand::Unknown(sub) => {
                self.append_assistant_text(&format!(
                    "From: /research\n\n**Error:** unknown subcommand `{sub}`. Try `/research help`."
                ));
            }
        }
    }

    /// Start a run from the Research menu's Create dialog.
    ///
    /// The same path `/research create <name> [topic] [flags]` takes: the
    /// gather, analysis and synthesis phases run in the background and report
    /// into the message window as they always do, but every option arrives as
    /// a value rather than as command text, so a topic or a brief carrying
    /// quotes or a leading `--` is exactly the text it names.
    ///
    /// # Arguments
    ///
    /// * `create` - the option values the dialog collected.
    pub fn research_create_from_menu(&mut self, create: &ResearchCreate) {
        // Each menu action is a command of its own, so it opens its own report
        // block - what `execute_slash_command_inner` does for a typed command -
        // instead of continuing whatever report came before it.
        self.session.force_new_message = true;
        let invocation = create.invocation();
        if self.research_menu_refuse_while_busy(
            "/research create",
            &create.name,
            &create.topic,
            &invocation,
        ) {
            return;
        }
        match create.to_command() {
            Ok(cmd) => self.dispatch_research_command(cmd, invocation),
            Err(reason) => {
                // The dialog gates Create on the same rule, so this is the
                // report of a caller that skipped it rather than a refusal a
                // person can produce.
                self.status = "research: create invalid option".to_string();
                self.refuse_research_run(&create.name, &create.topic, Some(&invocation), &reason);
            }
        }
    }

    /// What the Research menu's Create dialog needs beside its fields: the
    /// loaded `research` configuration, from which it states what a run costs.
    ///
    /// Read when the dialog opens, so a configuration changed since shows.
    /// A configuration that fails to load gives the built-in defaults, as a
    /// run would use them.
    #[must_use]
    pub fn research_create_context(&self) -> crate::app::research_menu::CreateContext {
        crate::app::research_menu::CreateContext {
            research: codemason_agent::Config::load_for(&self.cwd_path)
                .unwrap_or_default()
                .research,
        }
    }

    /// The research items the Research menu's List dialog shows, under the
    /// focused session's `research/` root.
    ///
    /// `None` while [`Self::open_research_list`]'s scan is running, so the
    /// dialog draws its loading state rather than the rows of the project the
    /// reader left. A scan reads one row per item from the report frontmatter
    /// (the same source `/research list` reads), so the dialog never shows an
    /// item that has since been removed and never misses one that has since
    /// been written.
    ///
    /// # Returns
    ///
    /// The rows, newest first; `Some(&[])` when the project has no items; `None`
    /// while the scan is still running.
    #[must_use]
    pub fn research_list_rows(&self) -> Option<&[crate::app::research_menu::ResearchRow]> {
        let scan = self.research_list_rows.as_ref()?;
        Some(&scan.rows)
    }

    /// The `research/` folder that [`Self::research_list_rows`] were read from.
    #[must_use]
    pub fn research_list_root(&self) -> Option<&std::path::Path> {
        let scan = self.research_list_rows.as_ref()?;
        Some(&scan.root)
    }

    /// Open the Research menu's List dialog: read the project's research items
    /// in the background, so the frame that opens the dialog does not wait for
    /// them.
    ///
    /// Reading the index opens every item's report, and a collection can be
    /// large on slow storage: on the UI thread that would block the window's
    /// input and drawing for as long as the scan takes. The scan therefore runs
    /// on the blocking pool and deposits its rows, which
    /// [`Self::poll_research_list`] applies in the housekeeping pass; the
    /// dialog draws at once with [`Self::research_list_rows`] `None`.
    ///
    /// The rows are read on every call, so a dialog opened after an item was
    /// created, updated or removed shows what is on disk.
    pub fn open_research_list(&mut self) {
        // Cleared first: the dialog shows its loading state until the scan
        // lands, never the previous project's rows.
        self.research_list_rows = None;
        self.scan_research_list();
    }

    /// The live research runs started in this project, for the List to merge
    /// into the rows it read from disk.
    ///
    /// # Returns
    ///
    /// Every running tracker whose research root is this project's; a run
    /// in another project's session is left out even when it shares a name.
    pub fn research_runs_in_project(
        &self,
    ) -> impl Iterator<Item = &crate::research_progress::ResearchProgress> {
        let root = self.cwd_path.join("research");
        self.research_progress
            .iter()
            .filter(move |run| run.is_running() && run.research_root.as_deref() == Some(&root))
    }

    /// The items of this project that a run or another change holds, a scheduled
    /// update included, which has no card. As of the last housekeeping pass, and
    /// only once the List has its rows.
    #[must_use]
    pub fn research_claimed(&self) -> &[String] {
        &self.research_list_claimed
    }

    /// Forget what the Research menu's List shows, because it is closed. Until it is
    /// opened again nothing is looked up for it.
    pub fn close_research_list(&mut self) {
        self.research_list_rows = None;
        self.research_list_claimed.clear();
    }

    /// Read the List's rows again when one of this project's runs has finished
    /// since the last pass, keeping the rows shown until the new scan lands.
    ///
    /// Without it a run finishing while the dialog stays open loses its
    /// running row and is not shown with the status it wrote until the dialog
    /// is opened again.
    pub fn rescan_research_list_after_runs(&mut self) {
        // Only the List shows them, so nothing is looked up while it is closed.
        let claimed = match &self.research_list_rows {
            Some(scan) => codemason_research::run_claim::claimed_items(&scan.root),
            None => Vec::new(),
        };
        let cards = self.research_runs_in_project().map(|run| run.name.clone());
        let live: std::collections::BTreeSet<String> = cards.chain(claimed.clone()).collect();
        self.research_list_claimed = claimed;
        // By name: another run can have started in the place of one that ended.
        let finished = !self.research_list_live.is_subset(&live);
        self.research_list_live = live;
        if finished && self.research_list_rows.is_some() {
            self.scan_research_list();
        }
    }

    /// Start reading this project's research items on the blocking pool, for
    /// [`Self::poll_research_list`] to apply.
    fn scan_research_list(&self) {
        let root = self.cwd_path.join("research");
        let scanned = root.clone();
        let slot = Arc::clone(&self.research_list_scan);
        tokio::spawn(async move {
            let rows = tokio::task::spawn_blocking(move || {
                crate::app::research_menu::research_index(&scanned)
            })
            .await
            // A scan that panicked or was cancelled reads as "no items": the
            // dialog says so rather than waiting for a result that never comes.
            .unwrap_or_default();
            let mut guard =
                crate::app::session_ops::recover_poisoned(slot.lock(), "research_list_scan");
            *guard = Some(crate::app::research_menu::ResearchListScan { root, rows });
        });
    }

    /// Apply a finished research-list scan that [`Self::open_research_list`]
    /// left on the blocking pool.
    ///
    /// A scan describes the project it read: if the reader moved to another
    /// session before it landed, its rows are not this project's list, so a
    /// scan of the current root is started instead of showing them.
    ///
    /// # Returns
    ///
    /// `true` when a finished scan was taken off the slot, so a caller can tell
    /// "applied (or replaced)" from "still running".
    pub fn poll_research_list(&mut self) -> bool {
        let scan = {
            let mut guard = crate::app::session_ops::recover_poisoned(
                self.research_list_scan.lock(),
                "research_list_scan",
            );
            guard.take()
        };
        let Some(scan) = scan else {
            return false;
        };
        if scan.root != self.cwd_path.join("research") {
            tracing::debug!(
                root = %scan.root.display(),
                "research list: the scan landed after the session changed; reading this project"
            );
            self.open_research_list();
            return true;
        }
        self.research_list_rows = Some(scan);
        true
    }

    /// Whether a research-list scan is still running, so the window keeps
    /// waking for the pass that applies it.
    ///
    /// The worker holds a clone of the slot from the moment
    /// [`Self::open_research_list`] spawns it until it has deposited, so
    /// `Arc::strong_count > 1` is exactly "rows will still arrive here".
    #[must_use]
    pub(crate) fn research_list_scan_outstanding(&self) -> bool {
        Arc::strong_count(&self.research_list_scan) > 1
            || crate::app::session_ops::recover_poisoned(
                self.research_list_scan.lock(),
                "research_list_scan",
            )
            .is_some()
    }

    /// Re-run the research item `name`, as `/research update <name>` does:
    /// replay the invocation its frontmatter recorded and overwrite
    /// `RESEARCH.md` with a fresh run.
    ///
    /// # Arguments
    ///
    /// * `name` - the item's name, as the List dialog's row carries it.
    pub fn research_update_from_menu(&mut self, name: &str) {
        self.research_update_as(name, None);
    }

    /// Run `/research update <name>`, with `--type track` when `track` is given.
    fn research_update_as(&mut self, name: &str, track: Option<codemason_research::TrackFrom>) {
        // Each menu action is a command of its own, so it opens its own report
        // block, exactly as `research_create_from_menu` does.
        self.session.force_new_message = true;
        let kind = if track.is_some() { " --type track" } else { "" };
        let invocation = format!("/research update {name}{kind}");
        if self.research_menu_refuse_while_busy("/research update", name, UPDATE_TOPIC, &invocation)
        {
            return;
        }
        self.dispatch_research_command(
            codemason_research::cli::ResearchCliCommand::Update {
                name: name.to_string(),
                track,
            },
            invocation,
        );
    }

    /// Turn the finished report `name` into a tracker, as `/research update <name>
    /// --type track` does: what to watch is reviewed first, and the item stays a
    /// report until the first newsletter is written.
    ///
    /// # Arguments
    ///
    /// * `name` - the item's name, as the List dialog's row carries it.
    pub fn research_track_from_menu(&mut self, name: &str) {
        self.research_update_as(name, Some(codemason_research::TrackFrom::default()));
    }

    /// Continue the research item `name`, as `/research continue <name>
    /// [follow-up]` does (R-55): a run stopped after gathering resumes from
    /// its checkpoint, and a follow-up becomes one more question to research.
    ///
    /// # Arguments
    ///
    /// * `name` - the item's name, as the List dialog's row carries it.
    /// * `follow_up` - the optional follow-up question.
    pub fn research_continue_from_menu(&mut self, name: &str, follow_up: Option<&str>) {
        // A command of its own, so it opens its own report block, as
        // `research_update_from_menu` does.
        self.session.force_new_message = true;
        let invocation = match follow_up {
            Some(message) => format!("/research continue {name} {message}"),
            None => format!("/research continue {name}"),
        };
        if self.research_menu_refuse_while_busy("/research continue", name, "continue", &invocation)
        {
            return;
        }
        self.dispatch_research_command(
            codemason_research::cli::ResearchCliCommand::Continue {
                name: name.to_string(),
                message: follow_up.map(str::to_string),
            },
            invocation,
        );
    }

    /// Open the research item `name` in the markdown viewer, as
    /// `/research open <name>` does.
    ///
    /// # Arguments
    ///
    /// * `name` - the item's name, as the List dialog's row carries it.
    pub fn research_open_from_menu(&mut self, name: &str) {
        self.research_opening = std::sync::Arc::default();
        self.dispatch_research_command(
            codemason_research::cli::ResearchCliCommand::Open {
                name: name.to_string(),
            },
            format!("/research open {name}"),
        );
    }

    /// Export the research item `name` from the View dialog's or the List
    /// dialog's **Export** menu, as `/research export <name> --format <fmt>`
    /// does. The result line names the written file.
    ///
    /// # Arguments
    ///
    /// * `name` - the item's name.
    /// * `format` - the export format the menu entry names.
    pub fn research_export_from_menu(
        &mut self,
        name: &str,
        format: codemason_research::ExportFormat,
    ) {
        self.session.force_new_message = true;
        self.dispatch_research_command(
            codemason_research::cli::ResearchCliCommand::Export {
                name: name.to_string(),
                format,
                update: false,
            },
            format!("/research export {name} --format {format}"),
        );
    }

    /// Archive, unarchive or delete the research item `name` from the List
    /// dialog's row menu (R-32), as `/research archive`, `/research
    /// unarchive` and `/research delete <name> --yes` do.
    ///
    /// The dialog has already asked the reader to confirm a delete, so the
    /// command carries `--yes`.
    ///
    /// # Arguments
    ///
    /// * `name` - the item's name, as the List dialog's row carries it.
    /// * `action` - what to do with it.
    pub fn research_manage_from_menu(
        &mut self,
        name: &str,
        action: crate::app::research_menu::ResearchManage,
    ) {
        use crate::app::research_menu::ResearchManage;
        use codemason_research::cli::ResearchCliCommand;
        self.session.force_new_message = true;
        let name = name.to_string();
        let (cmd, invocation) = match action {
            ResearchManage::Archive => (
                ResearchCliCommand::Archive { name: name.clone() },
                format!("/research archive {name}"),
            ),
            ResearchManage::Unarchive => (
                ResearchCliCommand::Unarchive { name: name.clone() },
                format!("/research unarchive {name}"),
            ),
            ResearchManage::Delete => (
                ResearchCliCommand::Delete {
                    name: name.clone(),
                    yes: true,
                },
                format!("/research delete {name} --yes"),
            ),
        };
        self.dispatch_research_command(cmd, invocation);
    }

    /// Open the deck at `path`, item `name`'s newest `DECK-*.md`, in the
    /// markdown viewer, as `/research open` opens a report (R-32). The change
    /// alert, a run's card and a link in a newsletter open their file the same way.
    ///
    /// The file is read off the UI thread; a read that fails (the deck was
    /// removed or became unreadable after the List found it) is reported in
    /// the session's transcript, as a report that cannot be opened is.
    ///
    /// # Arguments
    ///
    /// * `name` - the item's name, the viewer's title.
    /// * `path` - the deck file the List row found.
    pub fn research_open_deck_from_menu(&mut self, name: &str, path: &std::path::Path) {
        let event_bus = self.event_bus.clone();
        let name = name.to_string();
        let path = path.to_path_buf();
        self.status = crate::status_text::research_opening(&name);
        let session_id = self.session.session_id.clone().unwrap_or_default();
        let askers = self.session_windows.research_askers.clone();
        let asker = session_id.clone();
        self.spawn_research_opening(&session_id, async move {
            let what = document_word(&path);
            let read = if matches!(what, "newsletter" | "report") {
                // A link in a document can have named it.
                let path = path.clone();
                tokio::task::spawn_blocking(move || read_in_its_folder(&path))
                    .await
                    .unwrap_or_else(|e| Err(std::io::Error::other(e)))
            } else {
                tokio::fs::read_to_string(&path).await
            };
            let markdown = read.map_err(|error| {
                format!("failed to read the {what} {}: {error}", path.display())
            })?;
            // A tracker's newsletter has one, which is not for reading.
            let (_, markdown) = codemason_research::ResearchIo::split_frontmatter(&markdown);
            askers.note(&path, &asker);
            event_bus.publish(Event::OpenResearchView {
                name,
                path,
                markdown,
            });
            Ok(None)
        });
    }

    /// Run a `/research` command from a run card's button (R-31): Retry
    /// replays the card's recorded invocation, Build deck runs
    /// `/research deck <name>`.
    ///
    /// The command is parsed in the form a card records and refused, like a menu
    /// action, while a turn is executing. A line that is not a `/research`
    /// command is refused with a status message rather than run: only the
    /// research commands a card recorded are replayed here.
    ///
    /// A `create` whose run failed after it had made its item runs that item
    /// again. The name of any other item is refused, as when it is typed.
    ///
    /// # Arguments
    ///
    /// * `name` - the run's item name, for the refusal card.
    /// * `topic` - the run's topic, for the refusal card.
    /// * `invocation` - the command line to run, starting `/research `.
    pub fn research_run_from_card(&mut self, name: &str, topic: &str, invocation: &str) {
        let Some(args) = invocation.trim().strip_prefix("/research ") else {
            self.status = crate::status_text::RESEARCH_CARD_NO_COMMAND.to_string();
            return;
        };
        self.session.force_new_message = true;
        let owner = self.session.session_id.clone();
        let root = self.cwd_path.join("research");
        let card = |card: &&mut crate::research_progress::ResearchProgress| {
            card.name == name && card.session_id == owner && !card.is_running()
        };
        let made = self
            .research_progress
            .iter_mut()
            .find(card)
            .filter(|card| card.research_root.as_ref() == Some(&root))
            .and_then(|card| card.made_item);
        if !self.research_menu_refuse_while_busy(invocation, name, topic, invocation) {
            let cmd = codemason_research::cli::ResearchCliCommand::parse_escaped(args);
            self.dispatch_research_run(cmd, invocation.trim().to_string(), made);
        }
        // Refused before it started: the item is still the card's own.
        if let Some(card) = self.research_progress.iter_mut().find(card) {
            card.made_item = made;
        }
    }

    /// Refuse to start or write something for the item `name` whose folder is
    /// `folder`, when that is not in this window's project. There the name is a
    /// different item or none. The status line says why.
    ///
    /// # Arguments
    ///
    /// * `name` - the item's name.
    /// * `folder` - the item's own folder.
    ///
    /// # Returns
    ///
    /// `true` when the action was refused, so the caller must not run it.
    pub fn research_refuse_elsewhere(&mut self, name: &str, folder: &std::path::Path) -> bool {
        if folder == self.cwd_path.join("research").join(name) {
            return false;
        }
        self.status = crate::status_text::research_elsewhere(name);
        true
    }

    /// Refuse a Research menu action that would start work while a turn is
    /// executing, reporting why.
    ///
    /// The menu's backends are called directly, so they bypass
    /// [`Self::run_or_queue_slash_command`], which queues an ordinary command
    /// for the next turn boundary (FR-017/FR-005). A create run started
    /// alongside a turn would gather into the same session's message window
    /// while the turn is still writing to it.
    ///
    /// # Arguments
    ///
    /// * `action` - the command the menu entry stands for, as the report and
    ///   the status line name it.
    ///
    /// # Returns
    ///
    /// `true` when the action was refused, so the caller must not run it.
    fn research_menu_refuse_while_busy(
        &mut self,
        action: &str,
        name: &str,
        topic: &str,
        invocation: &str,
    ) -> bool {
        if !self.is_input_blocked() {
            return false;
        }
        // The refusal is the run's card, so it is a message of its own and the
        // running turn's next delta starts after it
        // (`refresh_research_progress_message` sets the break).
        self.refuse_research_run(
            name,
            topic,
            Some(invocation),
            &format!(
                "the agent is still executing - nothing was started. Run it again once \
                 the turn has finished, or type `{action}`, which queues for the next \
                 turn boundary."
            ),
        );
        self.status = format!("research: {action} deferred");
        true
    }

    /// Report that research run `name` was refused before it started, inside
    /// a research card, so a refusal is drawn where the run would have been
    /// rather than as a separate message in the transcript.
    ///
    /// A run for `name` that is still going keeps its card and gets the
    /// refusal as one more line (a second command for the same run must not
    /// retire the card of the first). Otherwise the refusal is a card of its
    /// own, ended as failed with `reason`.
    ///
    /// # Arguments
    ///
    /// * `name` - the run's name, as the command gave it.
    /// * `topic` - the card's topic line.
    /// * `invocation` - the command line, when the caller has it.
    /// * `reason` - why nothing was started.
    fn refuse_research_run(
        &mut self,
        name: &str,
        topic: &str,
        invocation: Option<&str>,
        reason: &str,
    ) {
        use crate::research_progress::{ResearchProgress, SessionPhase, StepStatus};
        // Only this session's run of the name is touched: another session's live
        // run under the same name keeps its card, and this refusal gets its own.
        let owner = self.session.session_id.clone();
        if let Some(live) = self.research_progress.iter_mut().find(|progress| {
            progress.name == name && progress.session_id == owner && progress.is_running()
        }) {
            live.note(StepStatus::Skipped, format!("refused: {reason}"));
        } else {
            let mut card = ResearchProgress::new(name, topic);
            if let Some(invocation) = invocation {
                card = card.with_invocation(invocation);
            }
            card.apply(SessionPhase::Finalize, StepStatus::Error, reason);
            card.fail();
            self.begin_research_progress(card);
        }
        self.refresh_research_progress_message(name);
    }

    /// Report, on the card of the run already live under `name`, that a second
    /// command for it was refused.
    ///
    /// The live run owns `name`, so this never ends or replaces a card: a
    /// failed card under that name would also catch the live run's own
    /// progress. When no card for the run is held yet (its first report has
    /// not arrived), one is opened for it with the refusal as its first line,
    /// and the run's reports fill it in.
    ///
    /// # Arguments
    ///
    /// * `name` - the live run's name.
    /// * `reason` - why the second command was refused.
    /// * `topic` - the topic line, should a card have to be opened.
    fn note_refused_second_run(&mut self, name: &str, reason: &str, topic: &str) {
        use crate::research_progress::{ResearchProgress, StepStatus};
        let detail = format!("refused: {reason}");
        let owner = self.session.session_id.clone();
        match self
            .research_progress
            .iter_mut()
            .rev()
            .find(|progress| progress.name == name && progress.session_id == owner)
        {
            Some(card) => card.note(StepStatus::Skipped, detail),
            None => {
                let mut card = ResearchProgress::new(name, topic);
                card.note(StepStatus::Skipped, detail);
                self.begin_research_progress(card);
            }
        }
        self.refresh_research_progress_message(name);
    }

    /// Report a refused `/research cluster` for `name` in a card
    /// ([`Self::refuse_research_run`]).
    fn refuse_cluster(&mut self, name: &str, invocation: &str, reason: &str) {
        self.refuse_research_run(name, CLUSTER_TOPIC, Some(invocation), reason);
    }

    /// Claim `name` for a new `/research <verb>` run.
    ///
    /// Returns the guard the run's task must hold, or `None` - after telling
    /// the user - when a run for `name` is already live in this session, or
    /// a scheduled update of it is running.
    fn claim_research_run(&mut self, verb: &str, name: &str) -> Option<LiveRunGuard> {
        let Some(item) = self.claim_research_item(name) else {
            self.status = crate::status_text::research_already_running(&name);
            self.note_refused_second_run(
                name,
                &format!(
                    "a second `/research {verb}`: a research run for `{name}` is already \
                     in progress. Wait for it to finish, then run the command again."
                ),
                &format!("/research {verb}"),
            );
            return None;
        };
        // A run started, so record the launch. The count only ever grows:
        // completion does not decrement it, which is what lets
        // [`App::execute_slash_command`](crate::app::App::execute_slash_command)
        // tell a launch of its own from another run's completion.
        self.research_runs_launched
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Some(self.live_run_guard(name, item))
    }

    /// Claim item `name` both in this session's [`App::research_live_runs`]
    /// and process-wide, so a scheduled update or a Run now of the same
    /// item cannot start while it is held (and this cannot start during
    /// one).
    ///
    /// # Returns
    /// The process-wide claim, or `None` when either is already held; the
    /// session set is left as it was then.
    fn claim_research_item(
        &self,
        name: &str,
    ) -> Option<codemason_research::run_claim::ItemRunClaim> {
        let item = codemason_research::run_claim::ItemRunClaim::try_claim(
            &self.cwd_path.join("research"),
            name,
        )?;
        crate::app::session_ops::recover_poisoned(
            self.research_live_runs.lock(),
            "research_live_runs",
        )
        .insert(name.to_string())
        .then_some(item)
    }

    /// The guard for run `name`, whose name is already in
    /// [`App::research_live_runs`]; registers its cancel handle (R-20).
    fn live_run_guard(
        &self,
        name: &str,
        item: codemason_research::run_claim::ItemRunClaim,
    ) -> LiveRunGuard {
        let cancel = codemason_research::RunCancel::new();
        crate::app::session_ops::recover_poisoned(self.research_cancels.lock(), "research_cancels")
            .insert(name.to_string(), cancel.clone());
        LiveRunGuard {
            runs: self.research_live_runs.clone(),
            cancels: self.research_cancels.clone(),
            name: name.to_string(),
            cancel,
            _item: item,
        }
    }

    /// Stop this session's newest research run in progress: the ribbon's
    /// Research > Cancel, which names no run (R-20). Returns `false`, with a
    /// status line saying so, when the session has none.
    pub fn cancel_latest_research_run(&mut self) -> bool {
        let owner = self.session.session_id.clone();
        let latest = self
            .research_progress
            .iter()
            .rev()
            .find(|p| p.is_running() && p.session_id == owner)
            .map(|p| p.name.clone());
        match latest {
            Some(name) => self.request_research_cancel(&name),
            None => {
                self.status = "research: no run in progress".to_string();
                false
            }
        }
    }

    /// Ask the live `/research` run `name` to stop and say so on the status
    /// line: the `/research cancel` command and a card's Stop button (R-20).
    /// Returns `false` when no run of that name is in progress.
    pub fn request_research_cancel(&mut self, name: &str) -> bool {
        let cancelled = self.cancel_research_run(name);
        // After the cancel, so that the run ends as stopped.
        self.close_research_review(name);
        self.status = if cancelled {
            format!("research: cancelling '{name}'...")
        } else {
            format!("research: '{name}' is not running")
        };
        cancelled
    }

    /// The guard for a task holding `name` that cannot be cancelled.
    fn live_run_guard_without_cancel(
        &self,
        name: &str,
        item: codemason_research::run_claim::ItemRunClaim,
    ) -> LiveRunGuard {
        LiveRunGuard {
            runs: self.research_live_runs.clone(),
            cancels: self.research_cancels.clone(),
            name: name.to_string(),
            cancel: codemason_research::RunCancel::new(),
            _item: item,
        }
    }

    /// Stop the live `/research` run `name` (R-20). Returns `false` when no
    /// run of that name is in progress.
    pub fn cancel_research_run(&self, name: &str) -> bool {
        let cancel = crate::app::session_ops::recover_poisoned(
            self.research_cancels.lock(),
            "research_cancels",
        )
        .get(name)
        .cloned();
        let Some(cancel) = cancel else {
            return false;
        };
        cancel.cancel();
        true
    }

    /// How many `/research` runs this app has ever launched.
    ///
    /// A run reports in its own progress card rather than the status line, so
    /// its `[wait]` prefix no longer tells
    /// [`App::execute_slash_command`](crate::app::App::execute_slash_command)
    /// that the command handed its completion to a background task. The caller
    /// compares this count before and after a command instead: it is monotonic,
    /// so a run finishing elsewhere cannot look like a launch and a run that
    /// begins and ends within the command is still counted.
    pub fn research_runs_launched(&self) -> u64 {
        self.research_runs_launched
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Run `work` in the background and publish its result as one
    /// `From: /research <verb>` block: the returned body on success (nothing
    /// for `Ok(None)`), or an `**Error:**` line on failure.
    ///
    /// The block is delivered as [`Event::ReportBlock`], so it is drawn as a
    /// message of its own with a break on either side - the result is complete
    /// when it is published, and the answer must not be merged into text that
    /// happened to be streaming while the query ran.
    ///
    /// Every short `/research` query (list, show, search, open, delete,
    /// archive) reports through this, so they all present results and errors
    /// the same way.
    fn spawn_research_query<F>(&self, session_id: &str, verb: &'static str, work: F)
    where
        F: std::future::Future<Output = Result<Option<String>, String>> + Send + 'static,
    {
        let event_bus = self.event_bus.clone();
        let session_id = session_id.to_string();
        tokio::spawn(async move {
            let text = match work.await {
                Ok(Some(body)) => format!("From: /research {verb}\n\n{body}"),
                Ok(None) => return,
                Err(e) => format!("From: /research {verb}\n\n**Error:** {e}"),
            };
            // One `Event::ReportBlock` per finished query, never a plain
            // `TextDelta`: the result is complete by the time it is published,
            // so it must open and close its own message. A delta would join
            // whichever message is current - a turn's streamed text, or the
            // previous query's table when two were activated in quick
            // succession - and the table would be merged into it.
            event_bus.publish(Event::ReportBlock { session_id, text });
        });
    }

    /// [`Self::spawn_research_query`], for `work` that opens a file in the viewer.
    /// [`Self::research_opening`] becomes this request's.
    fn spawn_research_opening<F>(&mut self, session_id: &str, work: F)
    where
        F: std::future::Future<Output = Result<Option<String>, String>> + Send + 'static,
    {
        let opening = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        self.research_opening = std::sync::Arc::clone(&opening);
        self.spawn_research_query(session_id, "open", async move {
            let done = work.await;
            opening.store(done.is_ok(), std::sync::atomic::Ordering::Release);
            done
        });
    }

    /// Export the document `which` of the item `name` of `manager`, and report where
    /// it is in the session's transcript.
    pub(crate) fn spawn_research_export(
        &mut self,
        manager: codemason_research::ResearchManager,
        name: &str,
        format: codemason_research::ExportFormat,
        which: codemason_research::ExportWhich,
    ) {
        self.status = format!("research: exporting '{name}' as {format}...");
        let session_id = self.session.session_id.clone().unwrap_or_default();
        let name = name.to_string();
        self.spawn_research_query(&session_id, "export", async move {
            let path = codemason_research::export_item(&manager, &name, format, which)
                .await
                .map_err(|e| e.to_string())?;
            Ok(Some(format!(
                "[ok] Exported research/{name} as {}: {}",
                format.label(),
                path.display()
            )))
        });
    }

    /// Load `codemason.json` for a research run, reporting a load failure.
    ///
    /// A broken config is not fatal - the run falls back to the built-in
    /// defaults - but the user is told, so research settings that silently
    /// stopped applying do not go unnoticed.
    ///
    /// # Arguments
    ///
    /// * `run` - the research run the config is loaded for, whose card carries
    ///   the warning; `None` for a command that is not a run (`/research
    ///   config`), which reports it in its own block.
    fn load_research_config(&mut self, run: Option<&str>) -> Option<codemason_agent::Config> {
        match codemason_agent::Config::load_for(&self.cwd_path) {
            Ok(config) => Some(config),
            Err(error) => {
                self.push_log_no_agent(
                    LogLevel::Warn,
                    format!("research: failed to load codemason.json: {error}"),
                );
                let warning = format!(
                    "[warn] Could not load `codemason.json` ({error}); \
                     using built-in research defaults."
                );
                let owner = self.session.session_id.clone();
                let card = run.and_then(|name| {
                    self.research_progress
                        .iter_mut()
                        .find(|progress| progress.name == name && progress.session_id == owner)
                });
                match card {
                    Some(card) => {
                        card.note(crate::research_progress::StepStatus::Done, warning);
                        let name = card.name.clone();
                        self.refresh_research_progress_message(&name);
                    }
                    None => self.append_assistant_text(&format!("From: /research\n\n{warning}")),
                }
                None
            }
        }
    }

    /// Capture the state a spawned research run needs.
    fn research_run_context(
        &mut self,
        manager: &codemason_research::ResearchManager,
        session_id: &str,
        name: &str,
    ) -> ResearchRunContext {
        ResearchRunContext {
            tool_registry: self.session_processor.tool_registry.clone(),
            manager: manager.clone(),
            session_id: session_id.to_string(),
            cwd: self.cwd_path.clone(),
            event_bus: self.event_bus.clone(),
            storage: self.storage.clone(),
            config: self.load_research_config(Some(name)).map(Arc::new),
            provider_registry: self.provider_registry.clone(),
            active_model: self.session.agent_info.model.clone(),
            cancel: crate::app::session_ops::recover_poisoned(
                self.research_cancels.lock(),
                "research_cancels",
            )
            .get(name)
            .cloned(),
            plan_gates: self.research_plan_gates.clone(),
            recipe_gate: self.research_recipe_gate(session_id),
        }
    }

    /// The model the deck enrichment stage may consult, if one is selected.
    ///
    /// It reuses the session's provider/model wiring exactly as the research
    /// session's own analysis engine does, so a `/provider` choice applies to
    /// the deck without a second configuration surface. `None` means "no model
    /// selected" and is not an error: the deck then falls back to the
    /// deterministic enrichment.
    fn deck_model(
        &mut self,
        name: &str,
    ) -> Option<Arc<dyn codemason_research::deck_enrich::DeckModel>> {
        let (provider_id, model_id) = self.session.selected_model.as_deref()?.split_once('/')?;
        let registry = self.provider_registry.clone();
        let provider_id = provider_id.to_string();
        let model_id = model_id.to_string();
        let storage = self.storage.clone();
        let config = self.load_research_config(Some(name));
        let api_key = resolve_provider_api_key(&provider_id, &storage);
        let base_url = resolve_provider_base_url(&provider_id, &storage, config.as_ref());
        Some(Arc::new(codemason_research::deck_enrich::LlmDeckModel::new(
            Arc::new(
                codemason_research::analysis::LlmAnalysisEngine::new(
                    registry,
                    provider_id,
                    model_id,
                )
                .with_api_key(api_key)
                .with_base_url(base_url),
            ),
        ))
            as Arc<dyn codemason_research::deck_enrich::DeckModel>)
    }

    /// Drive a `/research deck <name>` run (spec `diffdeck`, FR-001).
    ///
    /// The whole seven-step orchestration lives in [`ResearchManager::deck`], so
    /// this arm only resolves the session, spawns the future on the tokio
    /// runtime, and reports the outcome in the run's own card: the closing
    /// stage's detail carries the written path and the deck's own per-status
    /// counts on success (FR-010), and a refusal publishes the terminal failure
    /// report that ends the run's progress tracker. Nothing is written to the
    /// transcript outside the card.
    ///
    /// A refusal is never silent: every branch of [`ResearchError`] - a missing
    /// item (FR-018), an unusable report pair (FR-011/FR-012/FR-020), an
    /// unparseable report (FR-019), a bad `--out` or an existing deck without
    /// `--force` (FR-016/FR-017) - surfaces as an `[err]` line naming the reason.
    pub(crate) fn handle_research_deck(
        &mut self,
        manager: &codemason_research::ResearchManager,
        name: &str,
        options: codemason_research::deck::DeckRunOptions,
        invocation: String,
    ) {
        let Some(session_id) = self.session.session_id.clone() else {
            self.status = "research: no active session".to_string();
            return;
        };
        let manager = manager.clone();
        let name = name.to_string();
        let event_bus = self.event_bus.clone();
        // FR-030: a connected MCP server that can write presentation files is
        // offered the deck as a second artifact. The sink is built from the
        // session's own shared `McpClient`, so it reuses a server the user has
        // already connected and spawns nothing. `None` when no client is wired
        // or no server qualifies, which the manager records as `Unavailable`.
        let deck_sink: Option<Arc<dyn codemason_research::deck_pptx::DeckSlideSink>> =
            self.session_processor.mcp_client.get().map(|client| {
                Arc::new(codemason_agent::mcp::deck_sink::McpDeckSink::new(
                    client.clone(),
                )) as Arc<dyn codemason_research::deck_pptx::DeckSlideSink>
            });
        // The run is short on the deterministic path and long whenever it does
        // real work - one model call per finding in the enrichment stage, one
        // server round trip per slide in the export - so it reports each stage
        // (FR-031). The adapter publishes sentinel notices that the TUI folds into
        // one in-place `Research Progress` message for this run, the same
        // presentation `/research create` uses, so the window shows a run that is
        // working rather than one that went quiet.
        let Some(live) = self.claim_research_run("deck", &name) else {
            return;
        };
        let progress = crate::deck_progress::DeckProgressAdapter::new(
            self.event_bus.clone(),
            session_id.clone(),
            name.clone(),
        );
        // Seed the run's tracker and render it immediately, so the message window
        // acknowledges the command before the first stage report arrives rather
        // than staying silent until the lookup completes.
        let mut tracker = crate::deck_progress::DeckTracker::new();
        tracker.apply(&codemason_research::deck_progress::DeckEvent::started(
            codemason_research::deck_progress::DeckStage::Select,
            format!("starting a deck run for '{name}'"),
        ));
        let mut seeded =
            crate::research_progress::ResearchProgress::new(name.clone(), name.clone())
                .with_invocation(invocation);
        seeded.deck = Some(tracker);
        self.begin_research_progress(seeded);
        // FR-023, FR-024: the finding paragraphs and the implication-to-finding
        // ranking are written by the session's own provider/model when one is
        // selected; with none the manager's deterministic enrichment still
        // produces both. Resolved after the card is seeded so a config warning
        // lands in it.
        let model = self.deck_model(&name);

        tokio::spawn(async move {
            let cancel = live.cancel();
            let _live = live;
            let work = async {
                // The model is borrowed for the run rather than cloned into it:
                // the trait object is behind an `Arc`, so the call keeps it alive
                // across the await without duplicating provider state.
                let model_ref = model.as_deref();
                let sink_ref = deck_sink.as_deref();
                match manager
                    .deck_with_progress(&name, &options, model_ref, sink_ref, Some(&progress))
                    .await
                {
                    Ok(outcome) => {
                        // Close the run's stage list in the message window before the
                        // outcome lands, so the tracker never shows an export stage
                        // still in flight beside a finished deck.
                        // The result is that closing stage's detail, so the run's
                        // card is its only output.
                        codemason_research::deck_progress::DeckProgress::report(
                            &progress,
                            &codemason_research::deck_progress::DeckEvent::done(
                                codemason_research::deck_progress::DeckStage::Export,
                                format_deck_success_line(
                                    &name,
                                    &outcome.path,
                                    &outcome.pair,
                                    &outcome,
                                ),
                            ),
                        );
                    }
                    Err(e) => publish_run_failed(&event_bus, &session_id, &name, &e.to_string()),
                }
            };
            run_unless_cancelled(cancel, &event_bus, &session_id, &name, work).await;
        });
    }
}
