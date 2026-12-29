//! Compaction command handling for the TUI and GUI.
//!
//! `/compact` runs the dedicated compaction runner
//! ([`codemason_agent::session::processor::SessionProcessor::compact_session`])
//!   a single no-tools LLM summarisation call - and replaces the in-memory
//! message list with the returned `[compaction, ...recent]` history (FR-009).
//! The legacy `/compress` slash command is a deprecated alias that forwards to
//! the same path.
//!
//! The spawned task delivers its outcome through the `compact_result` mutex;
//! [`App::poll_compaction_result`] drains it on the UI thread and applies the
//! state transitions (history replacement, status, queued-send dispatch). The
//! old implementation spawned a full `process_message` agent turn instead,
//! which re-sent the entire history plus all tool definitions, ran the
//! AGENTS.md init acknowledgement, and could trigger double summarisation.
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use futures::FutureExt;

use codemason_agent::workflow::desk::drop_notes;
use codemason_agent::{
    agent::ModelRef,
    compaction::CompactionOutcome,
    message::{Message, Role},
};

// State types from app/state.rs
use crate::app::state::{App, LogLevel};

// Helpers
use crate::app::session_ops::recover_poisoned;

impl App {
    /// Poll the pending compaction result and, if ready, apply the compacted
    /// history to the in-memory session (or surface the failure), then dispatch
    /// any user message queued behind an auto-compaction-before-send. When the
    /// compaction failed, that message goes back into the input instead.
    pub fn poll_compaction_result(&mut self) {
        let outcome = {
            let mut guard = recover_poisoned(self.session.compact_result.lock(), "compact_result");
            guard.take()
        };
        let Some(outcome) = outcome else {
            return;
        };
        self.session.compact_in_progress = false;
        let mut given_back = false;
        let was_auto_compaction = self.session.auto_compact_in_progress;
        match outcome {
            Ok(new_messages) => {
                self.apply_compaction_messages(new_messages);
                // T-010/FR-013: schedule the Context panel snapshot refresh
                // AFTER the in-memory history has been replaced, so the
                // captured conversation token count reflects the compacted
                // history rather than the old, larger one.
                self.schedule_context_snapshot_refresh();
                if was_auto_compaction {
                    self.session.auto_compact_in_progress = false;
                    self.push_log_no_agent(LogLevel::Info, "Auto-compaction completed".to_string());
                }
                self.status = crate::status_text::READY.to_string();
                self.status_set_at = None;
            }
            Err(err) => {
                if was_auto_compaction {
                    self.session.auto_compact_in_progress = false;
                    self.session.auto_compact_failed = true;
                    self.push_log_no_agent(
                        LogLevel::Warn,
                        "Auto-compaction failed; send blocked for this turn".to_string(),
                    );
                }
                given_back = self.give_waiting_prompt_back();
                if given_back {
                    let note = self.returned_prompt_note();
                    self.refuse_in_session(crate::status_text::compact_failed_prompt_returned(
                        note, &err,
                    ));
                } else {
                    self.status = crate::status_text::compact_failed(&err);
                }
                self.push_log_no_agent(LogLevel::Error, format!("compaction error: {err}"));
            }
        }

        // FR-012-style chaining: once compaction fully completed, send the
        // message the user typed before auto-compaction was triggered.
        let dispatched = if let Some((queued_text, queued_images)) =
            self.session.pending_send_after_compact.take()
        {
            self.dispatch_user_message(queued_text, queued_images);
            true
        } else {
            false
        };
        // A `/compact` that was itself queued starts compaction from the queue
        // drain and leaves the boundary busy, and compaction emits no
        // `MessageEnd`, so no turn boundary comes back for the entry behind it.
        // Raise the drain marker unless a turn was just dispatched above, and
        // the next housekeeping pass runs the queue (`resume_queue_after_compaction`).
        // Not when the prompt went back into the input: the entries were
        // written after it and must not go out without it.
        if !dispatched && !given_back && !self.session.input_queue.is_empty() {
            self.session.queue_awaits_drain = true;
        }
    }

    /// Put the prompt that waited for a failed automatic compaction back into
    /// the input of its session, with its attachments, in front of what was
    /// typed meanwhile. It is not sent again: that could start the same
    /// compaction over and over.
    ///
    /// The queue and autopilot then wait until it is sent or erased
    /// ([`SessionView::returned_prompt_waits`](crate::app::SessionView::returned_prompt_waits)),
    /// whatever other turn ends in the session.
    ///
    /// # Returns
    ///
    /// Whether a prompt was waiting.
    fn give_waiting_prompt_back(&mut self) -> bool {
        let Some((text, mut attachments)) = self.session.pending_send_after_compact.take() else {
            return false;
        };
        let mut parts = vec![text];
        // While the history is looked through, what was typed is kept aside.
        if self.session.history_index.take().is_some() {
            parts.push(std::mem::take(&mut self.session.history_draft));
        }
        parts.push(std::mem::take(&mut self.session.input));
        parts.retain(|part| !part.trim().is_empty());
        self.session.input = parts.join("\n\n");
        self.session.input_cursor = self.input_len_chars();
        self.session.kb_select_anchor = None;
        self.slash_menu = None;
        self.file_menu = None;
        attachments.append(&mut self.session.pending_attachments);
        self.session.pending_attachments = attachments;
        self.session.queue_awaits_drain = false;
        self.session.queue_awaits_focus = false;
        self.session.queue_awaits_prompt = true;
        true
    }

    /// Where the prompt of a failed compaction is, for the status line.
    pub(super) fn returned_prompt_note(&self) -> &'static str {
        if self.session.input_queue.is_empty() {
            crate::status_text::PROMPT_RETURNED
        } else {
            "your prompt is back in the input and the queue waits for it"
        }
    }

    pub(crate) fn start_provider_compaction_for_session(
        &mut self,
        session_id: &str,
        auto_triggered: bool,
    ) -> bool {
        let resolved_model = self
            .session
            .selected_model
            .as_deref()
            .and_then(ModelRef::split_slash)
            .or_else(|| self.session.agent_info.model.clone());
        let Some(model_ref) = resolved_model else {
            self.status = crate::status_text::NO_MODEL_SELECTED.to_string();
            return false;
        };

        self.session.auto_compact_in_progress = auto_triggered;
        self.session.compact_in_progress = true;
        if auto_triggered {
            self.session.auto_compact_failed = false;
            self.status = crate::status_text::COMPACTING_BEFORE_SEND.to_string();
            self.push_log_no_agent(LogLevel::Warn, "Auto-compaction triggered".to_string());
        } else {
            self.status = crate::status_text::COMPACTING.to_string();
            self.push_log_no_agent(LogLevel::Info, "Compaction started".to_string());
        }

        let processor = self.session_processor.clone();
        let compact_result = Arc::clone(&self.session.compact_result);
        let sid = session_id.to_string();
        let reason = if auto_triggered { "auto" } else { "manual" };
        let cancel = Arc::new(AtomicBool::new(false));
        // The numbers that `should_auto_compact_before_send` goes by.
        let request_tokens = self.session.last_input_tokens as usize;
        let context_window = self.selected_model_context_window();
        tokio::spawn(async move {
            // Only the result ends the compaction, so there must be one: without
            // it the prompt that waits for it would be held for good.
            let run = processor.compact_session(&sid, &model_ref, reason, cancel.as_ref());
            let outcome = AssertUnwindSafe(run).catch_unwind().await;
            if auto_triggered
                && let Some(context_window) = context_window
                && let Ok(Err(e)) = &outcome
                && e.is::<codemason_agent::compaction::SummaryCutOff>()
            {
                recover_poisoned(
                    processor.session_manager.session_state_cache(&sid).lock(),
                    "session_state",
                )
                .note_cut_off_compaction(context_window, request_tokens);
            }
            let outcome = match outcome {
                Ok(result) => result
                    .map(|o: CompactionOutcome| o.new_messages)
                    .map_err(|e| e.to_string()),
                Err(_) => Err(crate::status_text::COMPACTION_NO_RESULT.to_string()),
            };
            *recover_poisoned(compact_result.lock(), "compact_result") = Some(outcome);
        });
        true
    }

    /// Replace the in-memory session history with the compacted form
    /// (`[compaction_message, ...recent]`). Storage was already replaced by
    /// [`SessionProcessor::compact_session`]; this only mirrors it into the UI.
    pub(crate) fn apply_compaction_messages(&mut self, mut new_messages: Vec<Message>) {
        if new_messages.is_empty() {
            return;
        }
        let summary_present = new_messages
            .iter()
            .any(|m| m.role == Role::Compaction || m.role == Role::Assistant);
        new_messages.iter_mut().for_each(drop_notes);
        self.session.messages = new_messages;
        // Structural change: the cache must be rebuilt from scratch because
        // the whole timeline was replaced by the summary message.  Resetting
        // the cache also clears the staleness watermark so the next render
        // starts scanning from index 0.
        self.reset_message_cache();
        if summary_present {
            self.push_log_no_agent(
                LogLevel::Info,
                "Compaction: session history replaced with summary".to_string(),
            );
        }
    }
}
