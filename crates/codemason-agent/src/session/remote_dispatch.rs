//! Remote-backend turn dispatch (spec `openhands` T-003; FR-001, FR-004, FR-009,
//! FR-021, FR-031, FR-034).
//!
//! When the active execution backend is `remote`, the whole turn is relayed to
//! that backend's codemason server over its REST+SSE API instead of being run
//! locally: the session processor opens a turn against the remote server and
//! mirrors the server's event stream back onto the **local** event bus (FR-021)
//! so the TUI renders a remote turn exactly like a local one. No tool from the
//! turn is executed on this host, and a failed relay never re-runs it locally
//! (FR-031, FR-034).
//!
//! The transport and stream decoder live in [`crate::backend::remote`];
//! this module owns detection and the bridge from a
//! [`RemoteUpdate`] onto the local bus.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use codemason_config::BackendConfig;

use crate::backend::BackendError;
use crate::backend::remote::{self, RemoteError, RemoteUpdate};
use crate::event::{Event, EventBus, FinishReason};
use crate::message::{Message, MessagePart, Role};
use crate::permission::PermissionDecision;
use crate::session::processor::SessionProcessor;

/// Resolve the remote backend descriptor the active session is configured for.
///
/// Returns `Some` only when the effective execution backend is `remote` (FR-001);
/// a bare `remote` label with no registered entry yields a default descriptor (no
/// URL), which the relay fails at provisioning rather than falling back to host
/// execution (FR-031).
#[must_use]
pub fn remote_backend_for_config(config: &codemason_config::Config) -> Option<BackendConfig> {
    remote::remote_backend_config(config)
}

/// Translate one streamed remote update into a local event-bus publication.
///
/// Every event is re-published under the **local** session id, because the TUI
/// filters on it; the remote session id is an implementation detail of the
/// transport. `MessageEnd` is handled by the caller, which knows the assistant
/// placeholder id, so it is a no-op here, and so are `TurnFailed`, which the
/// caller publishes with that id, and `TurnCutOff`.
fn publish_update(bus: &EventBus, session_id: &str, update: RemoteUpdate) {
    match update {
        RemoteUpdate::SessionCreated => {}
        RemoteUpdate::MessageStart { message_id } => {
            bus.publish(Event::MessageStart {
                session_id: session_id.to_string(),
                message_id,
            });
        }
        RemoteUpdate::TextDelta { text } => {
            bus.publish(Event::TextDelta {
                session_id: session_id.to_string(),
                text,
            });
        }
        RemoteUpdate::ReasoningDelta { text } => {
            bus.publish(Event::ReasoningDelta {
                session_id: session_id.to_string(),
                text,
            });
        }
        RemoteUpdate::ToolCallStart { call_id, tool } => {
            bus.publish(Event::ToolCallStart {
                session_id: session_id.to_string(),
                call_id,
                tool,
            });
        }
        RemoteUpdate::ToolCallEnd {
            call_id,
            tool,
            error,
            duration_ms,
        } => {
            bus.publish(Event::ToolCallEnd {
                session_id: session_id.to_string(),
                call_id,
                tool,
                error,
                duration_ms,
            });
        }
        RemoteUpdate::ToolResult {
            call_id,
            tool,
            content,
            content_line_count,
            metadata,
            success,
        } => {
            bus.publish(Event::ToolResult {
                session_id: session_id.to_string(),
                call_id,
                tool,
                content,
                content_line_count,
                metadata,
                success,
            });
        }
        RemoteUpdate::AgentNotice { message } => {
            bus.publish(Event::AgentNotice {
                session_id: session_id.to_string(),
                message,
            });
        }
        RemoteUpdate::AgentError { error } => {
            bus.publish(Event::AgentError {
                session_id: session_id.to_string(),
                error,
            });
        }
        RemoteUpdate::PermissionRequested {
            request_id,
            permission,
            description,
            options,
        } => {
            bus.publish(Event::PermissionRequested {
                session_id: session_id.to_string(),
                request_id,
                permission,
                description,
                options,
                tool_call: None,
                // The remote side owns the deadline and does not report it.
                timeout_secs: None,
            });
        }
        RemoteUpdate::QuestionRequested {
            request_id,
            question,
            ..
        } => {
            // The remote server exposes no route for answering a question, so
            // mirroring it as a local `QuestionRequested` would show a prompt
            // whose answer can never reach the server. Report it instead.
            tracing::warn!(
                request_id = %request_id,
                "remote question cannot be answered: no remote question route"
            );
            bus.publish(Event::AgentNotice {
                session_id: session_id.to_string(),
                message: format!(
                    "The remote server asked a question ({}); this remote backend cannot \
                     answer questions, so it was not shown.",
                    question.trim()
                ),
            });
        }
        RemoteUpdate::TurnFailed
        | RemoteUpdate::TurnCutOff { .. }
        | RemoteUpdate::MessageEnd { .. } => {}
        RemoteUpdate::Other { .. } => {}
    }
}

/// Map a remote terminal reason label onto a [`FinishReason`].
fn finish_reason_for(label: &str) -> FinishReason {
    FinishReason::from_label(label)
}

impl SessionProcessor {
    /// Whether the active session should be driven against a remote backend.
    ///
    /// `config` is the one the session runs under without its backend. The
    /// session's execution-backend override is applied first (FR-033), so a
    /// run of a config job confined to a `remote` backend relays its turn even
    /// when the global configuration does not select `remote`.
    ///
    /// # Errors
    ///
    /// As [`Self::session_config_for`].
    pub(crate) async fn remote_backend_for_active(
        &self,
        config: &std::sync::Arc<codemason_config::Config>,
        session_id: &str,
    ) -> anyhow::Result<Option<BackendConfig>> {
        let config = self.session_config_for(config, session_id).await?;
        Ok(remote_backend_for_config(&config))
    }

    /// Relay one turn to the configured remote backend and mirror its event
    /// stream into the local TUI (FR-021).
    ///
    /// The user message has already been persisted and announced by the caller.
    /// This stores an assistant placeholder, opens the remote turn, publishes each
    /// mirrored event, then persists the final assistant text and publishes
    /// `MessageEnd`. A relay failure (unreachable server, dropped stream, malformed
    /// frame, timeout) is surfaced as an `AgentError` and returned as an `Err`,
    /// failing the turn with no local re-execution (FR-031, FR-034).
    ///
    /// # Errors
    ///
    /// Returns the underlying [`RemoteError`](crate::backend::RemoteError) wrapped
    /// in an [`anyhow::Error`] when the relay fails, or a storage error when the
    /// turn cannot be persisted.
    pub(crate) async fn process_remote_turn(
        &self,
        session_id: &str,
        descriptor: &BackendConfig,
        user_msg: &Message,
        cancel_flag: Arc<AtomicBool>,
        run_id: &codemason_types::id::RunId,
    ) -> anyhow::Result<Message> {
        // 1. Persist an assistant placeholder so the turn is visible/resumable
        //    while the remote server streams.
        let placeholder = Message::new(session_id, Role::Assistant, Vec::new());
        let assistant_msg_id = placeholder.id.clone();
        {
            let stored = placeholder.clone();
            self.storage_op(move |s| s.create_message(&stored)).await?;
        }

        let display_name = descriptor.display_name().to_string();
        self.event_bus.publish(Event::AgentNotice {
            session_id: session_id.to_string(),
            message: format!("relaying turn to remote backend '{display_name}'"),
        });

        // 2. Resolve the session working directory advertised to the remote server.
        let working_dir = self
            .session_manager
            .get_session(session_id)?
            .map_or_else(|| PathBuf::from("."), |session| session.directory);

        // A message carrying an image or any other non-text part cannot be
        // relayed: the remote API carries text only, so dropping the part
        // silently would answer as if nothing had been attached.
        if user_msg
            .parts
            .iter()
            .any(|part| !matches!(part, MessagePart::Text { .. }))
        {
            let error = RemoteError::new(
                remote::RemoteErrorKind::Protocol,
                "the remote execution backend relays text only; this message carries an \
                 image or other attachment that cannot be sent",
            );
            return Err(self
                .fail_turn(
                    session_id,
                    &assistant_msg_id,
                    error,
                    &display_name,
                    FinishReason::Stop,
                    run_id,
                )
                .await);
        }

        // A goal loop's read-only, scope and tool-set restrictions are enforced
        // by the local loop engine, which does not run on a remote turn: refuse
        // such a turn rather than letting the remote server run tools the loop
        // forbids, and end the local tracker either way so it is not left armed.
        // Bind the clone before the `if let`: a temporary read guard in the
        // scrutinee lives for the whole block, and `terminate_loop` below takes
        // the write lock on the same map.
        let active_spec = self.active_loop_specs.read().await.get(session_id).cloned();
        if let Some(spec) = active_spec {
            if !spec.read_only.is_empty() || spec.has_scope() || spec.has_tool_set() {
                let message = format!(
                    "the active goal loop's restrictions (read_only {:?}, scope {:?}, \
                     tool_set {:?}) cannot be enforced on the remote execution backend",
                    spec.read_only, spec.scope, spec.tool_set
                );
                self.terminate_loop(
                    session_id,
                    crate::session::loop_state::StopCondition::UnrecoverableError,
                    None,
                    Some(message.clone()),
                )
                .await;
                let error = RemoteError::new(remote::RemoteErrorKind::Protocol, message);
                return Err(self
                    .fail_turn(
                        session_id,
                        &assistant_msg_id,
                        error,
                        &display_name,
                        FinishReason::Stop,
                        run_id,
                    )
                    .await);
            }
            self.terminate_loop(
                session_id,
                crate::session::loop_state::StopCondition::UnrecoverableError,
                None,
                Some(
                    "goal loop relayed to the remote execution backend; the local loop \
                     engine cannot drive it"
                        .to_string(),
                ),
            )
            .await;
        }

        // 3. Relay the turn, mirroring each streamed update through the bus. The
        //    bearer key is resolved from the session's encrypted credential store
        //    at spawn time (FR-010) rather than read from the descriptor; a named
        //    credential the store does not hold fails the turn rather than relaying
        //    it unauthenticated (FR-010, FR-031).
        let resolver =
            crate::backend::StorageSecretResolver::new(self.session_manager.storage().clone());
        let backend = Arc::new(
            match remote::RemoteBackend::resolve_credentials(descriptor, &resolver) {
                Ok(backend) => backend,
                Err(error) => {
                    return Err(self
                        .fail_turn(
                            session_id,
                            &assistant_msg_id,
                            error,
                            &display_name,
                            FinishReason::Stop,
                            run_id,
                        )
                        .await);
                }
            },
        );
        let remote_session = match backend.create_session(session_id, &working_dir).await {
            Ok(id) => id,
            Err(error) => {
                return Err(self
                    .fail_turn(
                        session_id,
                        &assistant_msg_id,
                        error,
                        &display_name,
                        FinishReason::Stop,
                        run_id,
                    )
                    .await);
            }
        };

        // Remote permission requests are mirrored locally, so a local reply must
        // be forwarded back to the remote server. The listener only forwards
        // answers for the request ids this stream announced.
        let pending_permissions: Arc<std::sync::Mutex<std::collections::HashSet<String>>> =
            Arc::new(std::sync::Mutex::new(std::collections::HashSet::new()));
        let pending_for_update = Arc::clone(&pending_permissions);
        let prompt = user_msg.text_content();
        let bus = self.event_bus.clone();
        let sid = session_id.to_string();
        // Said as soon as the server says it: its error can follow at once, and a
        // session has to know by then that the end is still to come.
        let failed_there = AtomicBool::new(false);
        let mut on_update = |update: RemoteUpdate| {
            if matches!(update, RemoteUpdate::TurnFailed)
                && !failed_there.swap(true, Ordering::Relaxed)
            {
                self.publish_turn_failed(session_id, &assistant_msg_id);
            }
            if let RemoteUpdate::PermissionRequested { request_id, .. } = &update {
                pending_for_update
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(request_id.clone());
            }
            publish_update(&bus, &sid, update);
        };
        let forwarder = {
            let bus = self.event_bus.clone();
            let backend = Arc::clone(&backend);
            let remote_session = remote_session.clone();
            let local_session = session_id.to_string();
            let pending = Arc::clone(&pending_permissions);
            tokio::spawn(async move {
                let mut rx = bus.subscribe();
                loop {
                    match rx.recv().await {
                        Ok(Event::PermissionReplied {
                            session_id,
                            request_id,
                            allowed,
                            decision,
                        }) if session_id == local_session => {
                            // `allowed` is what a local request goes by.
                            let decision = if allowed {
                                decision
                            } else {
                                PermissionDecision::Deny
                            };
                            let known = pending
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .remove(&request_id);
                            if known
                                && let Err(error) = backend
                                    .reply_permission(&remote_session, &request_id, decision)
                                    .await
                            {
                                tracing::warn!(
                                    request_id = %request_id,
                                    error = %error,
                                    "failed to forward the permission reply to the remote server"
                                );
                            }
                        }
                        Ok(_) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            })
        };
        let _forwarder_guard = crate::session::AbortOnDrop(forwarder);

        let outcome = remote::relay_turn(
            backend.as_ref(),
            session_id,
            &working_dir,
            &prompt,
            cancel_flag.as_ref(),
            &mut on_update,
        )
        .await;

        // 4. Persist the final assistant message (the mirrored text).
        let failed_there = failed_there.into_inner();
        let mut cut_off = None;
        let (text, reason, failure): (String, FinishReason, Option<RemoteError>) = match outcome {
            Ok(outcome) => {
                cut_off = outcome.cut_off;
                (outcome.text, finish_reason_for(&outcome.stop_reason), None)
            }
            Err(error) => (String::new(), FinishReason::Stop, Some(error)),
        };
        let mut assistant_msg = Message::new(
            session_id,
            Role::Assistant,
            vec![MessagePart::Text { text }],
        );
        assistant_msg.id = assistant_msg_id.clone();
        let stored = assistant_msg.clone();
        if let Err(error) = self.storage_op(move |s| s.update_message(&stored)).await {
            // A session that was told of the failure waits for this end.
            if failed_there {
                self.publish_dispatch_turn_end(
                    session_id,
                    assistant_msg_id,
                    reason,
                    None,
                    run_id,
                    codemason_types::activity::TerminationReason::Interrupted,
                )
                .await;
            }
            return Err(error);
        }

        // 5. Publish the terminal event and, on failure, the error.
        match failure {
            None => {
                let termination = if failed_there || matches!(reason, FinishReason::Cancelled) {
                    codemason_types::activity::TerminationReason::Interrupted
                } else {
                    codemason_types::activity::TerminationReason::Completed
                };
                self.publish_dispatch_turn_end(
                    session_id,
                    assistant_msg_id,
                    reason,
                    cut_off,
                    run_id,
                    termination,
                )
                .await;
                // Return the persisted reply, as the local loop does: a
                // sub-agent task or forked skill reads its result from this
                // message's text, so an empty message would lose the mirrored
                // answer.
                Ok(assistant_msg)
            }
            Some(error) => {
                // The turn is cancelled, not failed: the user asked to stop, so
                // report it as a cancellation (the same shape as the local
                // cancel path) and do not shout an error.
                if error.kind() == remote::RemoteErrorKind::Cancelled {
                    self.publish_dispatch_turn_end(
                        session_id,
                        assistant_msg_id,
                        FinishReason::Cancelled,
                        None,
                        run_id,
                        codemason_types::activity::TerminationReason::Interrupted,
                    )
                    .await;
                    return Ok(assistant_msg);
                }
                if !failed_there {
                    self.publish_turn_failed(session_id, &assistant_msg_id);
                }
                Err(self
                    .end_failed_turn(
                        session_id,
                        &assistant_msg_id,
                        error,
                        &display_name,
                        FinishReason::Stop,
                        run_id,
                    )
                    .await)
            }
        }
    }

    /// Publish the `TurnFailed`, the `AgentError` and the terminal `MessageEnd` of
    /// a failed remote relay, then return the backend error (FR-034).
    async fn fail_turn(
        &self,
        session_id: &str,
        assistant_msg_id: &str,
        error: RemoteError,
        display_name: &str,
        reason: FinishReason,
        run_id: &codemason_types::id::RunId,
    ) -> anyhow::Error {
        self.publish_turn_failed(session_id, assistant_msg_id);
        self.end_failed_turn(
            session_id,
            assistant_msg_id,
            error,
            display_name,
            reason,
            run_id,
        )
        .await
    }

    /// [`Self::fail_turn`] for a turn whose `TurnFailed` has been published.
    async fn end_failed_turn(
        &self,
        session_id: &str,
        assistant_msg_id: &str,
        error: RemoteError,
        display_name: &str,
        reason: FinishReason,
        run_id: &codemason_types::id::RunId,
    ) -> anyhow::Error {
        let backend_error = BackendError::from(error);
        self.event_bus.publish(Event::AgentError {
            session_id: session_id.to_string(),
            error: describe(&backend_error, display_name),
        });
        self.publish_dispatch_turn_end(
            session_id,
            assistant_msg_id.to_string(),
            reason,
            None,
            run_id,
            codemason_types::activity::TerminationReason::Interrupted,
        )
        .await;
        backend_error.into()
    }
}

/// Render a remote relay failure with the backend display name, for the TUI.
fn describe(error: &BackendError, display_name: &str) -> String {
    format!("remote backend '{display_name}': {error}")
}
