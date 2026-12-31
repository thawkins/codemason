//! Event bus event handling for the TUI and GUI.
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use codemason_agent::team::{self, Mailbox, MailboxMessage, MessageType, TeamMember, TeamStore};
use codemason_agent::{
    agent::ModelRef,
    event::{CutOff, Event, FinishReason},
    message::{Message, MessagePart, Role},
    permission::PermissionRequest,
    provider::ModelInfo,
};

// State types from app/state.rs
use crate::app::state::{
    App, BgTaskView, DeviceFlowKind, LlmRequestStat, LogLevel, ModelDownloadState,
    ModelLoadingState, OutputViewLineCache, OutputViewState, OutputViewTarget, PendingQuestion,
    PlanApprovalState, ProviderSetupStep, QuestionRequest, ResearchViewState, RollbackOfferState,
    SpecOutcome, TeamSection,
};

// Helpers
use crate::app::helpers::{hard_break_lines, short_id, short_session_id, summarise_error};
use crate::app::session_ops::recover_poisoned;
use crate::app::session_view::{RecentTurn, SpecPause, TurnError};
use crate::cost_report::turn_cost;
// The header the transcript recognises a progress message by lives beside its
// detector, so the writer and the reader of the line cannot drift apart.
use crate::message_blocks::RESEARCH_PROGRESS_HEADER;
use crate::session_map::{Outcome, spec_is_paused};
use crate::text_utils::truncate_str;
use codemason_research::RecipeEvent;
use codemason_types::cost::{CostDetail, CostPart, RequestCost};

/// Maximum number of characters of an error string shown in the log/status
/// before it is truncated, so a multi-kilobyte provider error cannot flood the
/// message window (used by the `TeammateFailed` event handler).
const ERROR_PREVIEW_CHARS: usize = 200;

/// Seconds a question waits for a user answer before it settles itself.
///
/// **Every** question that reaches a frontend is given this deadline by
/// [`App::on_question_requested`], whatever it can be answered with: an option
/// question then answers its resolved default (FR-014) and a free-text or
/// askpass one has no default to fall back on, so it publishes the dismissal
/// marker instead and its waiting call returns (FR-028). The rule is stated
/// once, here and on
/// [`QuestionRequest::expire_at_ms`](crate::app::QuestionRequest::expire_at_ms).
///
/// [`codemason_types::question::ANSWER_TIMEOUT`] (100 minutes) leaves a reader
/// as long as they need to think about an answer; before this the card settled
/// itself after two minutes and the waiting tool call got a default the reader
/// never chose.
pub(super) const QUESTION_TIMEOUT_SECS: u64 = codemason_types::question::ANSWER_TIMEOUT.as_secs();

/// Finished research trackers kept for their cards (R-23); older finished
/// runs draw their card from the message text instead.
pub(super) const MAX_FINISHED_RESEARCH_TRACKERS: usize = 16;

/// The least time between two rewrites of a run's message within one phase
/// (R-24).
const RESEARCH_REFRESH_INTERVAL: std::time::Duration = std::time::Duration::from_millis(250);

/// Turns whose requests a view keeps for `/cost` until they are stored: the
/// running one and the one before it.
const RECENT_TURNS: usize = 2;

/// The exact first line of the progress message for run `name`.
fn research_progress_header_line(name: &str) -> String {
    format!("{RESEARCH_PROGRESS_HEADER} - `{name}`")
}

impl App {
    /// Render a swarm failure uniformly: status line, chat panel message,
    /// and a warn-level log entry.
    fn report_swarm_failure(&mut self, title: &str, msg: &str) {
        self.status = format!("[warn] swarm failed: {msg}");
        self.append_assistant_text(&format!("From: /swarm\n## [err] {title}\n\n{msg}\n"));
        self.push_log_no_agent(LogLevel::Warn, format!("Swarm error: {msg}"));
    }

    /// Poll the pending swarm decomposition result and, if ready, render the
    /// team summary (or surface an error) into the chat log.
    #[doc(hidden)]
    pub async fn poll_pending_swarm(&mut self) {
        let outcome = {
            let mut guard = recover_poisoned(self.session.swarm_result.lock(), "swarm_result");
            guard.take()
        };
        let Some(outcome) = outcome else { return };
        match outcome {
            Ok(raw_json) => {
                let default_agent_type = self
                    .session
                    .swarm_state
                    .as_ref()
                    .and_then(|s| s.default_agent_type.as_deref());
                match team::parse_decomposition_with_default(&raw_json, default_agent_type) {
                    Ok(decomposition) => {
                        self.execute_swarm_decomposition(decomposition).await;
                    }
                    Err(msg) => {
                        self.report_swarm_failure("Decomposition Failed", &msg);
                    }
                }
            }
            Err(msg) => {
                self.report_swarm_failure("Swarm Error", &msg);
            }
        }
    }

    /// Open plan-delegation mode for `session_id` with the task text and context.
    pub fn execute_plan_delegation(&mut self, session_id: &str, task: String, context: String) {
        // Push current agent to stack so ExitPlanMode can restore it. After a
        // rejected plan that is still the plan agent, which must not be the one
        // that carries out the next plan: it can only read.
        let stacked = self.session.agent_info.name != "plan";
        if stacked {
            self.session
                .agent_stack
                .push(self.session.agent_info.clone());
        }

        // Find and switch to the plan agent
        let plan_agent = self
            .cycleable_agents
            .iter()
            .find(|a| a.name == "plan")
            .cloned();

        if let Some(mut plan) = plan_agent {
            let prev_name = self.session.agent_name.clone();

            // Apply current model override to plan agent
            if let Some(ref model_str) = self.session.selected_model {
                if let Some(model) = ModelRef::split_slash(model_str) {
                    plan.model = Some(model);
                }
            }

            self.session.agent_info = plan.clone();
            self.session.agent_name = "plan".to_string();
            self.push_log_no_agent(
                LogLevel::Info,
                format!("plan delegation: {} -> plan", prev_name),
            );

            // Publish the switch event
            self.event_bus.publish(Event::AgentSwitched {
                session_id: session_id.to_string(),
                from: prev_name,
                to: "plan".to_string(),
            });

            // Build the task message
            let full_task = if context.is_empty() {
                task
            } else {
                format!("{}\n\nContext:\n{}", task, context)
            };

            // Add user message to UI
            let sid = session_id.to_string();
            let msg = Message::user_text(&sid, &full_task);
            self.session.messages.push(msg);
            self.trim_messages_if_needed();

            // Spawn async processing
            let processor = self.session_processor.clone();
            let agent = self.session.agent_info.clone();
            let flag = Arc::new(AtomicBool::new(false));
            self.session.cancel_flag = Some(flag.clone());
            tokio::spawn(crate::app::command_turn::run_command_turn(
                processor,
                self.event_bus.clone(),
                sid,
                full_task,
                agent,
                flag,
                "plan",
            ));
        } else {
            self.push_log_no_agent(LogLevel::Error, "plan agent not found".to_string());
            // Pop the agent we just pushed since we can't delegate
            if stacked {
                self.session.agent_stack.pop();
            }
        }
    }

    /// Dispatch a single [`Event`] for the focused session (`self.session`)
    /// to the appropriate UI handler.
    ///
    /// [`App::handle_event`] routes here; for a background session it first
    /// swaps that session into `self.session` (see `app/sessions.rs`).
    pub(crate) async fn handle_focused_event(&mut self, event: Event) {
        // After the previous event, re-apply any buffered tool args to parts
        // that may have been created out-of-order since (safety net for the
        // rare pending_args-leak path; see `drain_pending_tool_args`). It runs
        // before every event, not only tool events (owner decision D-04), so a
        // leaked buffer is applied on the next event of any kind; with an empty
        // buffer it returns at once.
        self.drain_pending_tool_args();
        match event {
            Event::SessionCreated { ref session_id } if self.session.session_id.is_none() => {
                self.on_session_created(session_id);
            }
            // Deliberately unguarded: the reset is applied to whichever view holds
            // the session (focused or background) and is a no-op when none does,
            // and the session need not be this window's - a job session's history
            // is cleared on the scheduler's thread, which is why it arrives as an
            // event at all. It is published before the run's own events, so the
            // turn draws into the emptied transcript.
            Event::SessionHistoryReset { ref session_id } => {
                self.reset_open_view_history(session_id);
            }
            Event::TextDelta {
                ref session_id,
                ref text,
            } if self.is_current_session(session_id) => {
                self.session.stream_in_bytes += text.len() as u64;
                if self.session.pending_reverse_create.is_some() {
                    self.session.pending_reverse_answer.push_str(text);
                }
                self.append_assistant_text(text);
            }
            Event::ReportBlock {
                ref session_id,
                ref text,
            } if self.is_current_session(session_id) => {
                self.on_report_block(text);
            }
            // Its session was closed while the report was being made.
            Event::ReportBlock {
                ref session_id,
                ref text,
            } => {
                self.report_to_session(session_id, text);
            }
            // Not guarded: which session a run belongs to is kept also while
            // that session is closed.
            Event::WorkflowRunUpdated {
                ref session_id,
                ref run_id,
                ref run_session_id,
                ref workflow,
                ref step_id,
                ref step_session_id,
                ref status,
                ref message,
            } => {
                self.on_workflow_run_updated(
                    session_id,
                    run_id,
                    run_session_id,
                    workflow,
                    step_id.as_deref(),
                    step_session_id.as_deref(),
                    status,
                    message.as_deref(),
                );
            }
            Event::OpenResearchView {
                ref name,
                ref path,
                ref markdown,
            } => {
                self.show_research_file(name, path, markdown);
            }
            Event::ReasoningDelta {
                ref session_id,
                ref text,
            } if self.is_current_session(session_id) => {
                self.session.stream_in_bytes += text.len() as u64;
                self.append_reasoning_text(text);
            }
            Event::CompressionStarted { ref session_id, .. }
                if self.is_current_session(session_id) =>
            {
                self.on_compression_started();
            }
            Event::CompressionFinished {
                ref session_id,
                original_tokens,
                compressed_tokens,
                compression_ratio,
                did_compress,
                ..
            } if self.is_current_session(session_id) => {
                self.on_compression_finished(
                    original_tokens,
                    compressed_tokens,
                    compression_ratio,
                    did_compress,
                );
            }
            Event::RequestStarted {
                ref session_id,
                outbound_bytes,
            } if self.is_current_session(session_id) => {
                self.on_request_started(outbound_bytes);
            }
            Event::ToolCallStart {
                ref session_id,
                ref call_id,
                ref tool,
            } if self.is_current_session(session_id)
                || self.is_tracked_agent_session(session_id) =>
            {
                self.on_tool_call_start(session_id, call_id, tool);
            }
            Event::ToolCallEnd {
                ref session_id,
                ref call_id,
                ref tool,
                ref error,
                duration_ms,
            } if self.is_current_session(session_id)
                || self.is_tracked_agent_session(session_id) =>
            {
                self.on_tool_call_end(session_id, call_id, tool, error, duration_ms);
            }
            Event::ToolCallBatch {
                ref session_id,
                ref calls,
                ..
            } if self.is_current_session(session_id)
                || self.is_tracked_agent_session(session_id) =>
            {
                self.on_tool_call_batch(session_id, calls);
            }
            Event::MessageStart {
                ref session_id,
                ref message_id,
            } if self.is_current_session(session_id) => {
                self.on_message_start(message_id);
            }
            Event::MessageEnd {
                ref session_id,
                ref message_id,
                ref reason,
            } if self.is_current_session(session_id) => {
                self.on_message_end(session_id, message_id, reason).await;
            }
            Event::PermissionRequested {
                ref session_id,
                ref request_id,
                ref permission,
                ref description,
                ref options,
                ref tool_call,
                timeout_secs,
            } => {
                self.on_permission_requested(
                    session_id,
                    request_id,
                    permission,
                    description,
                    options,
                    tool_call.as_ref(),
                    timeout_secs,
                );
            }
            Event::QuestionRequested {
                ref session_id,
                ref request_id,
                ref question,
                ref options,
                default_index,
                secret,
            } => {
                self.on_question_requested(
                    session_id,
                    request_id,
                    question,
                    options,
                    default_index,
                    secret,
                );
            }
            // A sub-agent's request is queued in its parent's dialog under the
            // child's id (D-01), so a reply from another surface carries the
            // child's id too; it settles the queued request it names.
            Event::PermissionReplied {
                ref session_id,
                ref request_id,
                allowed,
                ..
            } if self.is_current_session(session_id)
                || self
                    .session
                    .permission_queue
                    .iter()
                    .any(|r| r.id == *request_id && r.session_id == *session_id) =>
            {
                self.on_permission_replied(request_id, allowed);
            }
            // Not gated on the session: a question is accepted from any
            // session (a sub-agent's included), so its answer from another
            // surface must settle it too, or it waits for the timeout sweep,
            // which then sends a second answer (audit AC2-03). Settling looks
            // the question up by id, so an answer to nothing pending is a no-op.
            Event::QuestionAnswered {
                ref request_id,
                ref response,
                ..
            } => {
                self.on_question_answered(request_id, response);
            }
            Event::AgentSwitched {
                ref session_id,
                ref from,
                ref to,
            } if self.is_current_session(session_id) => {
                self.on_agent_switched(from, to);
            }
            Event::AgentSwitchRequested {
                ref session_id,
                ref to,
                ref task,
                ref context,
            } if self.is_current_session(session_id) => {
                self.on_agent_switch_requested(to, task, context);
            }
            Event::AgentRestoreRequested {
                ref session_id,
                ref summary,
            } if self.is_current_session(session_id) => {
                self.on_agent_restore_requested(summary);
            }
            Event::TaskCompleted {
                ref session_id,
                ref summary,
            } if self.is_current_session(session_id) => {
                self.on_task_completed(summary);
            }
            Event::TaskCompleted {
                ref session_id,
                ref summary,
            } if self.is_current_or_descendant_session(session_id) => {
                self.on_descendant_task_completed(session_id, summary);
            }
            // A scheduled research update belongs to no session: its alert
            // is shown whichever session is focused.
            Event::AgentNotice { ref message, .. }
                if message.starts_with(crate::app::research_schedule::RESEARCH_ALERT_PREFIX) =>
            {
                self.on_research_alert(message);
            }
            // The run of a job belongs to no session.
            Event::JobApprovalWaiting { .. } => self.read_job_approvals(),
            // An extraction's progress and table belong to a research item.
            Event::AgentNotice { ref message, .. }
                if message.starts_with(crate::app::research_extract::RESEARCH_EXTRACT_PREFIX) =>
            {
                self.on_research_extract_notice(message);
            }
            // An Ask answer belongs to a research item, not a session.
            Event::AgentNotice { ref message, .. }
                if message.starts_with(crate::app::research_ask::RESEARCH_ASK_PREFIX) =>
            {
                self.on_research_ask_notice(message);
            }
            // A plan review belongs to a research run, not a session.
            Event::AgentNotice { ref message, .. }
                if message.starts_with(crate::app::research_plan::RESEARCH_PLAN_PREFIX) =>
            {
                self.on_research_plan_notice(message);
            }
            // Nor does the check of a comparison's or tracker's list.
            Event::AgentNotice { ref message, .. }
                if message == crate::app::research_review::RESEARCH_REVIEW_NOTICE =>
            {
                self.sync_research_reviews();
            }
            Event::AgentNotice {
                ref session_id,
                ref message,
            } if self.is_current_session(session_id) => {
                self.on_agent_notice(message);
            }
            // A run goes on after its session was closed. Its card is kept up to
            // date, or it would look alive for good.
            Event::AgentNotice {
                ref session_id,
                ref message,
            } if message.starts_with(crate::research_progress::PROGRESS_SENTINEL) => {
                self.on_closed_session_research_notice(session_id, message);
            }
            // A notice a session that is not on screen must not lose is kept
            // until that session is opened (`load_session` shows it): a review's
            // outcome for a background session or one the reader moved away from
            // (spec `prreview` FR-014), and a trigger that fired. Other notices
            // (turn progress, compaction) are stale by the time the session is
            // opened, so they go to the log only.
            Event::AgentNotice {
                ref session_id,
                ref message,
            } if message.starts_with(crate::app::trigger_poller::TRIGGER_NOTICE_PREFIX)
                || codemason_agent::pr_review::is_review_notice(message) =>
            {
                if let Err(e) = self.storage.add_session_notice(session_id, message) {
                    tracing::warn!(%session_id, error = %e, "could not keep a notice");
                }
            }
            Event::AgentNotice {
                ref session_id,
                ref message,
            } => self.log_closed_session_notice(session_id, message),
            Event::AgentError {
                ref session_id,
                ref error,
            } if self.is_current_session(session_id) => {
                self.on_agent_error(error).await;
            }
            Event::AgentError {
                ref session_id,
                ref error,
            } => self.report_closed_session_error(session_id, error),
            Event::TurnFailed {
                ref session_id,
                ref message_id,
            } if self.is_current_session(session_id) => {
                self.session.failed_message = Some(message_id.clone());
            }
            Event::TurnCutOff {
                ref session_id,
                ref message_id,
                cause,
            } if self.is_current_session(session_id) => {
                self.session.cut_off_message = Some((message_id.clone(), cause));
            }
            Event::TokenUsage {
                ref session_id,
                input_tokens,
                output_tokens,
            } if self.is_current_session(session_id) => {
                self.on_token_usage(input_tokens, output_tokens);
            }
            Event::LoopTerminated {
                ref session_id,
                ref status,
                iterations,
                ref verification,
                ref reason,
            } if self.is_current_session(session_id) => {
                self.on_loop_terminated(status, iterations, verification, reason);
            }
            Event::LoopPaused {
                ref session_id,
                ref reason,
                iterations,
            } if self.is_current_session(session_id) => {
                self.on_loop_paused(reason, iterations);
            }
            Event::LoopResumed { ref session_id, .. } if self.is_current_session(session_id) => {
                self.on_loop_resumed();
            }
            Event::LoopChangeSummary {
                ref session_id,
                ref status,
                iterations,
                files_modified,
                files_created,
                files_deleted,
                ref diffstat,
                ref files,
                ref note,
                ref changed_while_paused,
            } if self.is_current_session(session_id) => {
                self.on_loop_change_summary(
                    session_id,
                    status,
                    iterations,
                    files_modified,
                    files_created,
                    files_deleted,
                    diffstat,
                    files,
                    note.as_deref(),
                    changed_while_paused,
                );
            }
            Event::RunCostSummary {
                ref session_id,
                ref model_id,
                input_tokens,
                output_tokens,
                total_cost_usd,
                duration_ms,
                ref detail,
            } if self.is_current_session(session_id) => {
                self.on_run_cost_summary(
                    session_id,
                    model_id,
                    (input_tokens, output_tokens),
                    total_cost_usd,
                    duration_ms,
                    detail,
                );
            }
            Event::RequestCosted {
                ref session_id,
                ref run_id,
                ref cost,
            } if self.is_current_session(session_id) => {
                self.on_request_costed(session_id, run_id, cost);
            }
            Event::HookWarning {
                ref session_id,
                ref hook_command,
                ref tool,
                ref stderr,
            } if self.is_current_session(session_id) => {
                self.on_hook_warning(hook_command, tool, stderr);
            }
            Event::ToolResultFlagged {
                ref session_id,
                ref tool,
                ref hook_command,
                ref reason,
            } if self.is_current_session(session_id) => {
                self.on_tool_result_flagged(tool, hook_command, reason);
            }
            Event::SecurityVerdict {
                ref session_id,
                ref tool,
                ref verdict,
                ref rationale,
            } if self.is_current_session(session_id) => {
                self.on_security_verdict(tool, verdict, rationale);
            }
            Event::QuotaUpdate {
                ref session_id,
                percent,
            } if self.is_current_session(session_id) => {
                self.on_quota_update(percent);
            }
            Event::ToolsSent {
                ref session_id,
                ref tools,
            } if self.is_current_session(session_id)
                && self.event_bus.current_step(session_id) <= 1 =>
            {
                self.on_tools_sent(tools);
            }
            Event::ModelResponse {
                ref session_id,
                ref text,
                elapsed_ms,
                input_tokens,
                output_tokens,
            } if self.is_current_session(session_id) => {
                self.on_model_response(text, elapsed_ms, input_tokens, output_tokens);
            }
            Event::ToolCallArgs {
                ref session_id,
                ref call_id,
                ref tool,
                ref args,
            } if self.is_current_session(session_id) => {
                self.on_tool_call_args(call_id, tool, args);
            }
            Event::ToolResult {
                ref session_id,
                ref call_id,
                ref tool,
                ref content,
                content_line_count,
                ref metadata,
                success,
                ..
            } if self.is_current_session(session_id) => {
                self.on_tool_result(
                    call_id,
                    tool,
                    content,
                    content_line_count,
                    metadata,
                    success,
                );
            }
            Event::SubagentStart {
                ref session_id,
                ref task_id,
                ref child_session_id,
                ref agent,
                ref task,
                background,
                detached,
                ..
            } if self.is_current_or_descendant_session(session_id) => {
                self.on_subagent_start(
                    session_id,
                    task_id,
                    child_session_id,
                    agent,
                    task,
                    background,
                    detached,
                );
            }
            Event::SubagentComplete {
                ref session_id,
                ref task_id,
                ref child_session_id,
                ref summary,
                ref finish_reason,
                success,
                ref status,
                ref output_file,
                ..
            } if self.is_current_or_descendant_session(session_id) => {
                self.on_subagent_complete(
                    task_id,
                    child_session_id,
                    summary,
                    finish_reason,
                    success,
                    status,
                    output_file,
                );
            }
            Event::SubagentCancelled {
                ref session_id,
                ref task_id,
            } if self.is_current_or_descendant_session(session_id) => {
                self.on_subagent_cancelled(task_id);
            }
            Event::SubagentSuspended {
                ref session_id,
                ref task_id,
                ref child_session_id,
            } if self.is_current_or_descendant_session(session_id) => {
                self.on_subagent_suspended(task_id, child_session_id);
            }
            Event::SubagentResumed {
                ref session_id,
                ref task_id,
                ref child_session_id,
            } if self.is_current_or_descendant_session(session_id) => {
                self.on_subagent_resumed(task_id, child_session_id);
            }
            Event::SubagentKilled {
                ref session_id,
                ref task_id,
                ref child_session_id,
                force,
            } if self.is_current_or_descendant_session(session_id) => {
                self.on_subagent_killed(task_id, child_session_id, force);
            }
            Event::BackgroundTaskSpawned {
                ref session_id,
                ref task_id,
                ref command,
            } if self.is_current_session(session_id) => {
                self.on_background_task_spawned(session_id, task_id, command);
            }
            Event::BackgroundTaskUpdated {
                ref session_id,
                ref task_id,
                ref status,
                ..
            } if self.is_current_session(session_id) => {
                self.on_background_task_updated(task_id, status);
            }
            Event::BackgroundTaskCompleted {
                ref session_id,
                ref task_id,
                ref status,
                exit_code,
            } if self.is_current_session(session_id) => {
                self.on_background_task_completed(task_id, status, exit_code);
            }
            Event::TeammateSpawned {
                ref session_id,
                ref team_name,
                ref teammate_name,
                ref agent_id,
            } if self.tracks_team_event(session_id, team_name) => {
                self.on_teammate_spawned(team_name, teammate_name, agent_id);
            }
            Event::TeammateMessage {
                ref session_id,
                ref team_name,
                ref from,
                ref to,
                ref message_type,
                ref preview,
            } if self.tracks_team_event(session_id, team_name) => {
                self.session.apply_team_event(&event);
                self.on_teammate_message(team_name, from, to, message_type, preview);
            }
            Event::TeammateP2PMessage {
                ref session_id,
                ref team_name,
                ref from,
                ref to,
                ref message_type,
                ref preview,
            } if self.tracks_team_event(session_id, team_name) => {
                self.session.apply_team_event(&event);
                self.on_teammate_p2p_message(team_name, from, to, message_type, preview);
            }
            Event::TeammateIdle {
                ref session_id,
                ref team_name,
                ref agent_id,
            } if self.tracks_team_event(session_id, team_name) => {
                self.session.apply_team_event(&event);
                self.on_teammate_idle(team_name, agent_id);
            }
            Event::TeammateFailed {
                ref session_id,
                ref team_name,
                ref agent_id,
                ref error,
            } if self.tracks_team_event(session_id, team_name) => {
                self.session.apply_team_event(&event);
                self.on_teammate_failed(team_name, agent_id, error);
            }
            Event::TeammateStopped {
                ref session_id,
                ref team_name,
                ref agent_id,
                ref cause,
            } if self.tracks_team_event(session_id, team_name) => {
                self.session.apply_team_event(&event);
                self.on_teammate_stopped(team_name, agent_id, cause);
            }
            Event::TeammateSuspended {
                ref session_id,
                ref team_name,
                ref agent_id,
            } if self.tracks_team_event(session_id, team_name) => {
                self.session.apply_team_event(&event);
                self.on_teammate_suspended(team_name, agent_id);
            }
            Event::TeammateResumed {
                ref session_id,
                ref team_name,
                ref agent_id,
            } if self.tracks_team_event(session_id, team_name) => {
                self.session.apply_team_event(&event);
                self.on_teammate_resumed(team_name, agent_id);
            }
            Event::TeamTaskClaimed {
                ref session_id,
                ref team_name,
                ref agent_id,
                ref task_id,
            } if self.tracks_team_event(session_id, team_name) => {
                self.session.apply_team_event(&event);
                self.on_team_task_claimed(team_name, agent_id, task_id);
            }
            Event::TeamTaskCompleted {
                ref session_id,
                ref team_name,
                ref agent_id,
                ref task_id,
            } if self.tracks_team_event(session_id, team_name) => {
                self.session.apply_team_event(&event);
                self.on_team_task_completed(team_name, agent_id, task_id);
            }
            // FR-044: a completion the FR-001 ownership rule refused. The
            // previous release silently re-assigned the task to whoever
            // completed it, so this refusal is a deliberate tightening - show
            // it in the log rather than letting it look like a lost turn.
            Event::TeamTaskCompletionRejected {
                ref session_id,
                ref team_name,
                ref agent_id,
                ref task_id,
                ref owner,
                ref reason,
                ref message,
            } if self.tracks_team_event(session_id, team_name) => {
                self.on_team_task_completion_rejected(
                    team_name, agent_id, task_id, owner, reason, message,
                );
            }
            Event::TeamCleanedUp {
                ref session_id,
                ref team_name,
            } if self.tracks_team_event(session_id, team_name) => {
                self.session.apply_team_event(&event);
                self.on_team_cleaned_up(session_id, team_name).await;
            }
            Event::ShellCwdChanged {
                ref session_id,
                ref cwd,
            } if self.is_current_session(session_id) => {
                self.session.shell_cwd = Some(cwd.clone());
            }
            Event::UserInput { ref session_id, .. } if self.is_current_session(session_id) => {
                self.set_status_working(crate::status_text::PROCESSING);
            }
            // -- Structured-memory cache invalidation -----------------------
            // Memory tools modify the SQLite store directly, so the memory
            // cache must be marked stale when these events arrive.  The next
            // `refresh_memory_cache` call will then refresh from disk.
            Event::MemoryStored { ref session_id, .. }
            | Event::MemoryRecalled { ref session_id, .. }
            | Event::MemoryForgotten { ref session_id, .. }
            | Event::MemorySearched { ref session_id, .. }
                if self.is_current_session(session_id) =>
            {
                self.memory_cache_dirty = true;
            }
            // -- Provider model-list loading (spinner popup) ------------------
            Event::ProviderLoadingStarted {
                ref provider_id,
                ref provider_name,
            } => {
                self.on_provider_loading_started(provider_id, provider_name);
            }
            Event::ProviderLoadingFinished {
                ref provider_id,
                ref provider_name,
                ref models,
                ref error,
            } => {
                self.on_provider_loading_finished(provider_id, provider_name, models, error);
            }
            Event::RouterClassification {
                ref session_id,
                ref tier,
                ref requested_tier,
                ref model,
                composite_score,
                ref prompt,
                ref dimensions,
            } if self.is_current_session(session_id) => {
                self.on_router_classification(
                    tier,
                    requested_tier,
                    model,
                    composite_score,
                    prompt,
                    dimensions,
                );
            } // -- Model download progress (progress bar popup) ---------------
            Event::ModelDownloadStarted {
                ref provider_id,
                ref model_id,
                ..
            } => {
                self.on_model_download_started(provider_id, model_id);
            }
            Event::ModelDownloadProgress {
                ref provider_id,
                ref model_id,
                percent,
                ..
            } => {
                self.on_model_download_progress(provider_id, model_id, percent);
            }
            Event::ModelDownloadFinished {
                ref provider_id,
                ref model_id,
                ref session_id,
                ref error,
            } => {
                self.on_model_download_finished(provider_id, model_id, session_id, error);
            } // -- Service start errors (local runtime failed to start) --
            Event::ServiceStartError {
                ref session_id,
                ref service,
                ref command_path,
                ref stdout,
                ref stderr,
                ref error,
            } => {
                self.on_service_start_error(
                    session_id,
                    service,
                    command_path,
                    stdout,
                    stderr,
                    error,
                );
            }
            Event::McpStatusChanged {
                ref server_id,
                ref status,
            } => {
                self.on_mcp_status_changed(server_id, status).await;
            }
            Event::McpServerEnabledChanged {
                ref server_id,
                enabled,
            } => {
                self.on_mcp_server_enabled_changed(server_id, enabled).await;
            }
            _ => {}
        }

        // Handle device flow completion outside the match to avoid
        // borrow issues (we need &mut self for storage + UI updates).
        if let Event::CopilotDeviceFlowComplete {
            ref token,
            ref api_base,
        } = event
        {
            self.on_copilot_device_flow_complete(token, api_base);
        }

        // -- GitHub device-flow complete ----------------------------------
        if let Event::GithubDeviceFlowComplete { success, ref error } = event {
            self.on_github_device_flow_complete(success, error);
        }

        // -- GitLab setup complete ----------------------------------------
        if let Event::GitLabSetupComplete { success, ref error } = event {
            self.on_gitlab_setup_complete(success, error);
        }

        // -- OpenAI account device-authorization flow ---------------------
        if let Event::OpenAiDeviceFlowStartResult {
            flow_id,
            ref user_code,
            ref verification_uri,
            ref error,
            ..
        } = event
        {
            self.on_openai_device_flow_start_result(
                flow_id,
                user_code.as_deref(),
                verification_uri.as_deref(),
                error.as_deref(),
            );
        }
        if let Event::OpenAiDeviceFlowComplete {
            flow_id,
            ref credential,
            ref error,
        } = event
        {
            self.on_openai_device_flow_complete(flow_id, credential.as_deref(), error.as_deref());
        }
    }

    /// Handle [`Event::OpenResearchView`]: show the research item in the viewer.
    ///
    /// # Arguments
    /// * `name` - research item name shown in the title and status line.
    /// * `path` - absolute path to the item's `RESEARCH.md`.
    /// * `markdown` - markdown body to display.
    pub(super) fn on_open_research_view(
        &mut self,
        name: &str,
        path: &std::path::Path,
        markdown: &str,
    ) {
        let md = markdown.to_string();
        let p = path.to_path_buf();
        let n = name.to_string();
        self.status = crate::status_text::research_viewing(&n);
        self.open_research_view(n, p, md);
    }

    /// Handle [`Event::CompressionStarted`]: mark compression in progress and
    /// log it.
    fn on_compression_started(&mut self) {
        self.session.compress_in_progress = true;
        self.status = crate::status_text::COMPRESSING_CONTEXT.to_string();
        self.push_log_no_agent(LogLevel::Info, "Context compression started".to_string());
    }

    /// Handle [`Event::RequestStarted`]: count outbound bytes and the request.
    ///
    /// # Arguments
    /// * `outbound_bytes` - approximate serialized request payload size.
    fn on_request_started(&mut self, outbound_bytes: u64) {
        // Accumulate across the whole turn (reset happens at turn
        // start in dispatch_user_message / dispatch_bang_command /
        // start_goal_loop), not per LLM request - each tool-call
        // round-trip within a turn also fires RequestStarted.
        self.session.stream_out_bytes += outbound_bytes;
    }

    /// Handle [`Event::AgentSwitchRequested`]: log it and queue the plan task.
    ///
    /// # Arguments
    /// * `to` - name of the target agent.
    /// * `task` - task description for the target agent.
    /// * `context` - additional context for the task.
    fn on_agent_switch_requested(&mut self, to: &str, task: &str, context: &str) {
        self.push_log_no_agent(
            LogLevel::Info,
            format!("agent switch requested -> {} ({})", to, task),
        );
        self.session.pending_plan_task = Some((task.to_string(), context.to_string()));
    }

    /// Handle [`Event::QuotaUpdate`]: record and log the quota percentage.
    ///
    /// # Arguments
    /// * `percent` - quota consumed, 0.0 to 100.0.
    fn on_quota_update(&mut self, percent: f32) {
        self.quota_percent = Some(percent);
        self.push_log_no_agent(LogLevel::Info, format!("quota: {:.1}% used", percent));
    }

    /// Handle [`Event::ToolsSent`] on the first step: log the tool list.
    ///
    /// # Arguments
    /// * `tools` - names of the tools included in the request.
    fn on_tools_sent(&mut self, tools: &[String]) {
        // Only log the list of tools during system initialisation (first step).
        // The SessionProcessor increments the EventBus step at the start of
        // each loop iteration; the first LLM request corresponds to step 1.
        self.push_log_no_agent(
            LogLevel::Info,
            format!("tools sent: [{}]", tools.join(", ")),
        );
    }

    /// Handle [`Event::SubagentSuspended`]: note the pause and log it.
    ///
    /// # Arguments
    /// * `task_id` - the suspended task.
    /// * `child_session_id` - the sub-agent's session, used to attribute the log.
    fn on_subagent_suspended(&mut self, task_id: &str, child_session_id: &str) {
        self.note_subagent_suspended(task_id);
        self.push_log_for(
            LogLevel::Info,
            format!("[pause] Task suspended ({})", short_id(task_id)),
            None,
            Some(child_session_id.to_string()),
        );
    }

    /// Handle [`Event::SubagentResumed`]: note the resume and log it.
    ///
    /// # Arguments
    /// * `task_id` - the resumed task.
    /// * `child_session_id` - the sub-agent's session, used to attribute the log.
    fn on_subagent_resumed(&mut self, task_id: &str, child_session_id: &str) {
        self.note_subagent_resumed(task_id);
        self.push_log_for(
            LogLevel::Info,
            format!("> Task resumed ({})", short_id(task_id)),
            None,
            Some(child_session_id.to_string()),
        );
    }

    /// Handle [`Event::BackgroundTaskUpdated`]: update the task's status and,
    /// on a terminal status, its completion time.
    ///
    /// # Arguments
    /// * `task_id` - the background task.
    /// * `status` - the new status string.
    fn on_background_task_updated(&mut self, task_id: &str, status: &str) {
        if let Some(task) = self.bg_tasks.iter_mut().find(|t| t.id == task_id) {
            task.status = status.to_string();
            if matches!(status, "completed" | "failed" | "cancelled") {
                task.completed_at = Some(chrono::Utc::now());
            }
        }
    }

    /// Handle [`Event::ProviderLoadingStarted`]: open the model-list spinner.
    ///
    /// # Arguments
    /// * `provider_id` - provider identifier.
    /// * `provider_name` - human-readable provider name.
    fn on_provider_loading_started(&mut self, provider_id: &str, provider_name: &str) {
        self.model_loading_state = Some(ModelLoadingState {
            provider_id: provider_id.to_string(),
            provider_name: provider_name.to_string(),
            started_at: std::time::Instant::now(),
        });
    }

    /// Handle [`Event::CopilotDeviceFlowComplete`] after the main dispatch.
    fn on_copilot_device_flow_complete(&mut self, token: &str, api_base: &str) {
        // Fire-and-forget persistence, but a silent failure here would
        // lose the token on next restart, so log the outcome.
        if let Err(e) = self.storage.set_provider_auth("copilot", token) {
            tracing::warn!(error = %e, "failed to persist copilot auth token");
        }
        if let Err(e) = self.storage.set_setting("copilot_api_base", api_base) {
            tracing::warn!(error = %e, "failed to persist copilot api base");
        }
        if let Err(e) = self.storage.delete_setting("provider_copilot_disabled") {
            tracing::warn!(error = %e, "failed to clear copilot disabled flag");
        }
        self.push_log_no_agent(
            LogLevel::Info,
            format!("Copilot authorised (api: {api_base})"),
        );
        self.refresh_provider();
        let models = self.models_for_provider("copilot");
        self.provider_setup = Some(ProviderSetupStep::SelectModel {
            provider_id: "copilot".to_string(),
            provider_name: "GitHub Copilot".to_string(),
            models,
            selected: 0,
        });
    }

    /// Handle [`Event::OpenAiDeviceFlowStartResult`] (spec `codexauth` FR-002).
    fn on_openai_device_flow_start_result(
        &mut self,
        flow_id: u64,
        user_code: Option<&str>,
        verification_uri: Option<&str>,
        error: Option<&str>,
    ) {
        if self
            .openai_account_device_flow_id
            .is_some_and(|active| active != flow_id)
        {
            tracing::debug!(
                provider = "openai_account",
                flow_id,
                "ignoring stale OpenAI account device-flow start result"
            );
            return;
        }
        if self
            .model_loading_state
            .as_ref()
            .is_some_and(|state| state.provider_id == "openai_account")
        {
            self.model_loading_state = None;
        }
        if self
            .openai_account_device_flow
            .as_ref()
            .is_some_and(|cancel| cancel.is_cancelled())
        {
            // The reader cancelled while the start request was in flight.
            return;
        }
        let dialog_waiting = self.provider_setup.is_none()
            || matches!(
                self.provider_setup,
                Some(ProviderSetupStep::LoadingModels { ref provider_id, .. })
                    if provider_id == "openai_account"
            );
        if !dialog_waiting {
            return;
        }
        if let Some(error) = error {
            self.openai_account_device_flow = None;
            self.openai_account_device_flow_id = None;
            let message = format!("OpenAI account sign-in failed: {error}");
            self.status = format!("[warn] {message}");
            self.push_log_no_agent(LogLevel::Warn, message);
            tracing::warn!(
                provider = "openai_account",
                outcome = "start_failed",
                "OpenAI account device-authorization start failed"
            );
            self.provider_setup = Some(ProviderSetupStep::DeviceFlowPending {
                flow: DeviceFlowKind::OpenAiAccount,
                user_code: String::new(),
                verification_uri: String::new(),
                error: Some(error.to_string()),
            });
            return;
        }
        let code = user_code.unwrap_or_default().to_string();
        let uri = verification_uri.map(str::to_string).unwrap_or_else(|| {
            codemason_agent::provider::openai_account::OPENAI_ACCOUNT_DEVICE_APPROVAL_URL
                .to_string()
        });
        self.provider_setup = Some(ProviderSetupStep::DeviceFlowPending {
            flow: DeviceFlowKind::OpenAiAccount,
            user_code: code,
            verification_uri: uri,
            error: None,
        });
        self.push_log_no_agent(LogLevel::Info, "OpenAI account sign-in started".to_string());
        tracing::info!(
            provider = "openai_account",
            outcome = "start",
            "OpenAI account device authorization started"
        );
    }

    /// Handle [`Event::OpenAiDeviceFlowComplete`] (spec `codexauth` FR-004,
    /// FR-006, FR-011, FR-017).
    fn on_openai_device_flow_complete(
        &mut self,
        flow_id: u64,
        credential: Option<&str>,
        error: Option<&str>,
    ) {
        if self
            .openai_account_device_flow_id
            .is_some_and(|active| active != flow_id)
        {
            tracing::debug!(
                provider = "openai_account",
                flow_id,
                "ignoring stale OpenAI account device-flow completion"
            );
            return;
        }
        self.openai_account_device_flow = None;
        self.openai_account_device_flow_id = None;
        if self
            .model_loading_state
            .as_ref()
            .is_some_and(|state| state.provider_id == "openai_account")
        {
            self.model_loading_state = None;
        }
        let dialog_open = matches!(
            self.provider_setup,
            Some(ProviderSetupStep::DeviceFlowPending {
                flow: DeviceFlowKind::OpenAiAccount,
                ..
            })
        );
        let Some(document) = credential.filter(|document| !document.trim().is_empty()) else {
            let message = error.unwrap_or("OpenAI account sign-in failed.");
            if message.to_ascii_lowercase().contains("cancel") {
                self.status = "OpenAI account sign-in cancelled".to_string();
                self.push_log_no_agent(
                    LogLevel::Info,
                    "OpenAI account sign-in cancelled".to_string(),
                );
                tracing::debug!(
                    provider = "openai_account",
                    outcome = "cancelled",
                    "OpenAI account device-authorization flow cancelled"
                );
                return;
            }
            self.status = format!("[warn] {message}");
            self.push_log_no_agent(
                LogLevel::Warn,
                format!("OpenAI account sign-in failed: {message}"),
            );
            tracing::warn!(
                provider = "openai_account",
                outcome = "failed",
                "OpenAI account device-authorization flow failed"
            );
            if dialog_open {
                self.provider_setup = Some(ProviderSetupStep::DeviceFlowPending {
                    flow: DeviceFlowKind::OpenAiAccount,
                    user_code: String::new(),
                    verification_uri: String::new(),
                    error: Some(message.to_string()),
                });
            }
            return;
        };
        if let Err(error) = self.storage.set_provider_auth("openai_account", document) {
            let message = format!("Failed to save OpenAI account credential: {error}");
            self.status = format!("[warn] {message}");
            self.push_log_no_agent(LogLevel::Warn, message.clone());
            tracing::warn!(
                provider = "openai_account",
                outcome = "storage_failed",
                error = %error,
                "OpenAI account credential storage failed"
            );
            if dialog_open {
                self.provider_setup = Some(ProviderSetupStep::DeviceFlowPending {
                    flow: DeviceFlowKind::OpenAiAccount,
                    user_code: String::new(),
                    verification_uri: String::new(),
                    error: Some(message),
                });
            }
            return;
        }
        if let Err(error) = self
            .storage
            .delete_setting("provider_openai_account_disabled")
        {
            tracing::warn!(
                provider = "openai_account",
                error = %error,
                "failed to clear the openai_account disabled flag"
            );
        }
        self.refresh_provider();
        self.attach_provider_storage();
        self.push_log_no_agent(
            LogLevel::Info,
            "OpenAI account authorised; credential stored".to_string(),
        );
        tracing::info!(
            provider = "openai_account",
            outcome = "credential_stored",
            "OpenAI account credential stored"
        );
        self.provider_setup = Some(ProviderSetupStep::LoadingModels {
            provider_id: "openai_account".to_string(),
            provider_name: "OpenAI Account (ChatGPT)".to_string(),
        });
        self.start_model_discovery(
            "openai_account".to_string(),
            "OpenAI Account (ChatGPT)".to_string(),
        );
    }

    /// Handle [`Event::GithubDeviceFlowComplete`] after the main dispatch.
    fn on_github_device_flow_complete(&mut self, success: bool, error: &Option<String>) {
        // Esc closes the login's dialog but not the login, so the person can
        // have opened another setup dialog since.
        if matches!(
            self.provider_setup,
            Some(ProviderSetupStep::DeviceFlowPending {
                flow: DeviceFlowKind::GitHub,
                ..
            })
        ) {
            self.provider_setup = None;
        }
        let origin = self
            .github_login
            .take()
            .and_then(|login| login.origin_session);
        let status = if success {
            self.report_outcome(
                    origin.as_deref(),
                    LogLevel::Info,
                    "GitHub authentication successful".to_string(),
                    "From: /github login\n[ok] GitHub authentication successful! Token saved to ~/.codemason/github_token.",
                );
            crate::status_text::GITHUB_AUTHENTICATED
        } else {
            let msg = error
                .clone()
                .unwrap_or_else(|| "GitHub login failed.".to_string());
            self.report_outcome(
                origin.as_deref(),
                LogLevel::Warn,
                format!("GitHub login failed: {msg}"),
                &format!("From: /github login\n[err] {msg}"),
            );
            crate::status_text::GITHUB_LOGIN_FAILED
        };
        self.show_job_status(origin.as_deref(), "github", |app| {
            app.status = status.to_string();
        });
    }

    /// Handle [`Event::GitLabSetupComplete`] after the main dispatch.
    ///
    /// Esc leaves the check's dialog but does not stop the check, so another
    /// setup dialog can be open by now. That one stays as it is.
    fn on_gitlab_setup_complete(&mut self, success: bool, error: &Option<String>) {
        let checked = match &self.provider_setup {
            Some(ProviderSetupStep::GitLabValidating {
                instance_url,
                token,
            }) => Some((instance_url.clone(), token.clone())),
            None => Some((String::new(), String::new())),
            Some(_) => None,
        };
        if success {
            if checked.is_some() {
                self.provider_setup = None;
            }
            self.push_log_no_agent(LogLevel::Info, "GitLab configured successfully".to_string());
            return;
        }
        let error = error
            .clone()
            .unwrap_or_else(|| "Validation failed.".to_string());
        if let Some((url, token)) = checked {
            // Back to the form, with the error.
            self.provider_setup = Some(ProviderSetupStep::gitlab_setup(url, token, Some(error)));
        } else {
            let line = format!("GitLab setup failed: {error}");
            self.push_log_no_agent(LogLevel::Warn, line.clone());
            self.status = line;
        }
    }

    /// Handle [`Event::SessionCreated`] for the focused session.
    fn on_session_created(&mut self, session_id: &str) {
        self.session.session_id = Some(session_id.to_string());
        // Map the primary session's short_sid to the current agent name
        let short_sid = short_session_id(session_id);
        self.sid_to_display_name
            .insert(short_sid, self.session.agent_name.clone());
        self.push_log_no_agent(
            LogLevel::Info,
            format!("session created: {}", short_id(session_id)),
        );
    }

    /// Handle [`Event::CompressionFinished`] for the focused session.
    fn on_compression_finished(
        &mut self,
        original_tokens: usize,
        compressed_tokens: usize,
        compression_ratio: f64,
        did_compress: bool,
    ) {
        self.session.compress_in_progress = false;
        self.session.last_input_tokens = compressed_tokens as u64;
        if did_compress {
            let saved = original_tokens.saturating_sub(compressed_tokens);
            self.status =
                crate::status_text::compress_saved(saved, (1.0 - 1.0 / compression_ratio) * 100.0);
            self.push_log_no_agent(
                LogLevel::Info,
                format!(
                    "Context compression finished: {} -> {} tokens ({:.2}x ratio, saved {})",
                    original_tokens, compressed_tokens, compression_ratio, saved
                ),
            );
        } else {
            self.status = crate::status_text::compress_unchanged(original_tokens);
            self.push_log_no_agent(
                LogLevel::Info,
                format!(
                    "Context compression finished: no change ({} tokens)",
                    original_tokens
                ),
            );
        }
    }

    /// Tags tool call `call_id` of `session_id` with its `[step.substep]`
    /// number and records it in `tool_step_map`.
    ///
    /// The step is the event bus's (the single source of truth); the substep
    /// counts tool calls within that step and restarts at 1 when it changes.
    fn next_tool_step(&mut self, session_id: &str, call_id: &str) -> (u32, u32) {
        let step = self.event_bus.current_step(session_id) as u32;
        let last_step = self
            .last_step_per_session
            .get(session_id)
            .copied()
            .unwrap_or(0);
        if step != last_step {
            self.substep_counter_per_session
                .insert(session_id.to_string(), 0);
            self.last_step_per_session
                .insert(session_id.to_string(), step);
        }
        let substep = self
            .substep_counter_per_session
            .entry(session_id.to_string())
            .or_insert(0);
        *substep += 1;
        let current_substep = *substep;
        self.tool_step_map.insert(
            call_id.to_string(),
            (short_session_id(session_id), step, current_substep),
        );
        (step, current_substep)
    }

    /// Handle [`Event::ToolCallStart`] for the focused session.
    fn on_tool_call_start(&mut self, session_id: &str, call_id: &str, tool: &str) {
        let is_primary = self.is_current_session(session_id);
        if is_primary {
            self.session.stream_in_bytes += (call_id.len() + tool.len()) as u64;
        }
        let (step, current_substep) = self.next_tool_step(session_id, call_id);
        if is_primary {
            self.add_tool_call_part(tool, call_id);

            // If args were received before the start event, apply them now.
            if let Some(args_json) = self.pending_tool_args.remove(call_id) {
                let _ = self.update_tool_call_input(call_id, &args_json); // INTENTIONAL: returns whether the pending call matched; no error
            }
            self.status = format!("running: {}", tool);
        }
        // Log the step for the primary session AND for every tracked
        // sub-agent/teammate session so the Agents/Teams panels' step
        // count (one per ToolCallStart) is visible in the log.
        let (agent_tag, agent_prefix, log_session_id) =
            self.tracked_log_context(session_id, is_primary);
        self.push_log_for(
            LogLevel::Tool,
            format!("{agent_prefix}[{step}.{current_substep}] tool call: {tool}"),
            agent_tag,
            log_session_id,
        );
    }

    /// Handle [`Event::ToolCallEnd`] for the focused session.
    fn on_tool_call_end(
        &mut self,
        session_id: &str,
        call_id: &str,
        tool: &str,
        error: &Option<String>,
        duration_ms: u64,
    ) {
        let is_primary = self.is_current_session(session_id);
        if is_primary {
            self.update_tool_call_status(call_id, error.is_none(), error.as_deref(), duration_ms);
            self.set_status_working(crate::status_text::PROCESSING);
        }
        let step_tag = self
            .tool_step_map
            .get(call_id)
            .map(|(_sid, step, substep)| format!("[{step}.{substep}] "))
            .unwrap_or_default();
        let (agent_tag, agent_prefix, log_session_id) =
            self.tracked_log_context(session_id, is_primary);
        if let Some(err) = error {
            self.push_log_for(
                LogLevel::Error,
                format!("{agent_prefix}{step_tag}tool {tool} failed: {err} ({duration_ms}ms)"),
                agent_tag,
                log_session_id,
            );
        } else {
            let message =
                format!("{agent_prefix}{step_tag}tool {tool} completed ({duration_ms}ms)");
            self.push_log_for(LogLevel::Tool, message, agent_tag, log_session_id);
        }
        if is_primary {
            // T-010/FR-013: the tool-call state changed, so refresh the
            // Context panel snapshot off the UI thread (no-op when the
            // panel is closed or a refresh is already in flight).
            self.schedule_context_snapshot_refresh();
        }
    }

    /// Handle [`Event::ToolCallBatch`] for the focused session.
    fn on_tool_call_batch(
        &mut self,
        session_id: &str,
        calls: &[codemason_types::event::ToolCallBatchEntry],
    ) {
        let is_primary = self.is_current_session(session_id);
        // Atomic fallback: if per-call ToolCallStart/End events were
        // dropped by the broadcast bridge during a burst, the batch
        // still carries the final status/duration for every call.
        for entry in calls {
            // If the ToolCallStart event was dropped we never tagged
            // the call with a step/substep, so the log would show one
            // fewer "tool call" line than the Agents/Teams panels'
            // step count (which counts every ToolCallStart). Rebuild
            // the tag and log the missing line now.
            if !self.tool_step_map.contains_key(&entry.call_id) {
                let (step, current_substep) = self.next_tool_step(session_id, &entry.call_id);
                let (agent_tag, agent_prefix, log_session_id) =
                    self.tracked_log_context(session_id, is_primary);
                let message = format!(
                    "{agent_prefix}[{step}.{current_substep}] tool call: {}",
                    entry.tool
                );
                self.push_log_for(LogLevel::Tool, message, agent_tag, log_session_id);
            }
            if is_primary {
                if !self.find_tool_call_part(&entry.call_id) {
                    self.add_tool_call_part(&entry.tool, &entry.call_id);
                }
                // If the start event was dropped we never consumed the
                // pending ToolCallArgs, so the newly-created part would
                // render with a missing input summary. Apply any pending
                // args now so the header shows the path/command/etc.
                if let Some(args_json) = self.pending_tool_args.remove(&entry.call_id) {
                    let _ = self.update_tool_call_input(&entry.call_id, &args_json); // INTENTIONAL: returns whether the pending call matched; no error
                }
                // The batch entry now carries the call's raw JSON args, so
                // apply them as a fallback when the per-call ToolCallArgs
                // event never arrived (e.g. the broadcast->mpsc bridge task
                // aborted after a Lagged error racing a permission prompt).
                // Pending args already applied above take precedence.
                let _ = self.update_tool_call_input(&entry.call_id, &entry.args); // INTENTIONAL: returns whether the pending call matched; no error
                self.update_tool_call_status(
                    &entry.call_id,
                    entry.success,
                    entry.error.as_deref(),
                    entry.duration_ms,
                );
            }
        }
        if is_primary {
            // T-010/FR-013: atomic batch finalized multiple tool calls,
            // so refresh the Context panel snapshot off the UI thread.
            self.schedule_context_snapshot_refresh();
        }
    }

    /// Handle [`Event::MessageStart`] for the focused session.
    fn on_message_start(&mut self, message_id: &str) {
        self.session.is_processing = true;
        // Every turn reports its start here, whoever sent it.
        self.session.turn_failed = false;
        self.session.turn_error = TurnError::None;
        self.session.turn_has_started = true;
        // Of an older turn: this one says that it failed after its start.
        self.session.failed_message = None;
        self.session.spec_pause_line = None;
        if self.session.spec_pause == SpecPause::ByError {
            self.session.spec_pause = SpecPause::Paused;
        }
        // Only a turn that autopilot is still driving may clear the
        // completion latch. `agent_complete` switches autopilot off and
        // sets the latch from inside the tool phase, but the loop keeps
        // publishing lifecycle events afterwards, so a `MessageStart`
        // can arrive *after* the completion (a continuation dispatched by
        // the same drain's `MessageEnd`, or a queued message). Clearing
        // the latch there would let `poll_autopilot_continue` dispatch
        // another turn on the next wake and autopilot would never exit.
        if self.session.autopilot_enabled {
            self.session.last_task_completed_at = None;
        }
        self.session.agent_halted = false;
        self.set_status_working(crate::status_text::PROCESSING);
        self.push_log_no_agent(
            LogLevel::Info,
            format!("response started ({})", short_id(message_id)),
        );
    }

    /// Say that `/spec create` does not follow `/spec reverse --create`,
    /// because the model gave no prompt for it.
    fn report_reverse_without_answer(&mut self, spec_name: &str) {
        self.on_report_block(&format!(
            "From: /reverse\n\n[warn] The model gave no creation prompt, so \
             `/spec create {spec_name}` was not run."
        ));
    }

    /// Say that the second turn of `/spec add` does not follow the first one,
    /// because that one `ended` without doing all of its work.
    fn report_spec_add_without_update(&mut self, spec_id: &str, ended: &str) {
        self.on_report_block(&format!(
            "From: /spec add\n\n[warn] The turn {ended}, so the plan was not \
             written anew. `/spec update {spec_id}` does that."
        ));
    }

    /// Handle [`Event::MessageEnd`] for the focused session.
    async fn on_message_end(&mut self, session_id: &str, message_id: &str, reason: &FinishReason) {
        // The "init" message_id is used exclusively by the AGENTS.md
        // acknowledgment exchange that runs before the main agent loop.
        // It must NOT reset processing state - the main loop hasn't
        // started yet.  Only set force_new_message so the real response
        // starts in a fresh message block.
        if message_id == "init" {
            self.session.force_new_message = true;
            self.session.pending_reverse_answer.clear();
            return;
        }
        // Published after the error of a compaction whose client could not be
        // prepared. It ends no turn; the result of the compaction, which
        // `poll_compaction_result` takes, says what happens next.
        if message_id == "compaction" {
            let failed = &mut self.session.failed_message;
            failed.take_if(|id| id == message_id);
            self.session.force_new_message = true;
            return;
        }
        let failed = self.session.failed_message.take().as_deref() == Some(message_id);
        // The error of this turn has let the queue go on already. What is in
        // flight is the next turn, so nothing here may end it or start another.
        let next_in_flight = self.session.end_is_of_an_old_turn()
            || (failed
                && self.session.turn_error == TurnError::EndedWithoutFlag
                && self.session.turn_in_flight());
        // Its error has let go of the flag of a stopped turn, and keeps this.
        let had_error = failed || self.session.turn_error != TurnError::None;
        let was_halted = had_error && self.session.agent_halted;
        self.session.turn_error = TurnError::None;
        let mut stopped = *reason == FinishReason::Cancelled;
        if !next_in_flight {
            self.session.is_processing = false;
            self.session.turn_has_started = false;
            let flag = self.session.cancel_flag.take();
            // The Stop can come when the reply is done: the reason is then that
            // of a normal end, but nothing may start after it all the same.
            stopped |= flag.is_some_and(|flag| flag.load(Ordering::Relaxed));
            stopped |= was_halted;
        }
        if failed {
            self.session.turn_failed = !stopped;
        }
        let reported = self.session.cut_off_message.take();
        let cut_off = if stopped {
            None
        } else {
            let reported = reported.filter(|(id, _)| id == message_id);
            reason.cut_off().or(reported.map(|(_, cause)| cause))
        };
        self.session.cut_off = cut_off.is_some();
        if !next_in_flight {
            if stopped || failed || cut_off.is_some() {
                self.session.spec_pause = SpecPause::Paused;
            } else {
                // The turn has survived the error that it reported.
                if self.session.spec_pause == SpecPause::ByError {
                    self.session.spec_pause = SpecPause::None;
                }
                if self.session.spec_pause_line.is_some() {
                    self.write_spec_pause_line(crate::status_text::SPEC_RUN_SURVIVED);
                }
            }
        }
        if stopped {
            self.session.agent_halted = true;
            self.status = crate::status_text::HALTED.to_string();
            self.push_log_no_agent(LogLevel::Warn, "Agent halted by user".to_string());
        } else {
            self.session.agent_halted = false;
            self.status = crate::status_text::READY.to_string();
            self.status_set_at = None;
        }
        self.session.force_new_message = true;
        self.push_log_no_agent(LogLevel::Info, format!("response finished ({reason:?})"));
        // T-010/FR-013: the conversation changed, so refresh the
        // Context panel snapshot off the UI thread (no-op when the
        // panel is closed or a refresh is already in flight).
        self.schedule_context_snapshot_refresh();

        // Handle pending plan delegation: switch agent and auto-send task
        if !next_in_flight
            && let Some((task, context)) = self.session.pending_plan_task.take()
            && !stopped
        {
            self.execute_plan_delegation(session_id, task, context);
        }

        // Each step from here on can start a turn, and so can the plan above.
        // One that finds a turn in flight leaves its work to the end of that.
        if !self.session.turn_in_flight()
            && let Some(update) = self.session.pending_spec_add_update.take()
            && !stopped
        {
            if failed {
                self.report_spec_add_without_update(&update.spec_id, "reported an error");
            } else if cut_off.is_some() {
                self.report_spec_add_without_update(&update.spec_id, "was cut off");
            } else {
                self.start_spec_add_update(session_id, update).await;
            }
        }

        // FR-012: /spec reverse --create <name> chaining - after the LLM
        // finishes generating the synthetic prompt, invoke
        // `/spec create <name> <generated-prompt>` using what the model
        // answered in this turn as the prompt text.
        if !self.session.turn_in_flight()
            && let Some(spec_name) = self.session.pending_reverse_create.take()
        {
            let scaffold_folder = self.session.pending_reverse_create_folder.take();
            if !stopped {
                let answer = std::mem::take(&mut self.session.pending_reverse_answer);
                let prompt = crate::app::helpers::sanitize_for_display(&answer);
                if prompt.trim().is_empty() {
                    self.report_reverse_without_answer(&spec_name);
                } else if cut_off.is_some() {
                    self.on_report_block(&format!(
                        "From: /reverse\n\n[warn] The creation prompt was cut off, so \
                         `/spec create {spec_name}` was not run."
                    ));
                } else {
                    // FR-027: a `--folder` run already scaffolded the
                    // project, so its `specs/` root must receive the
                    // generated spec rather than the invoking
                    // directory. The folder is quoted so a path with
                    // whitespace re-parses as one argument.
                    let cmd = match scaffold_folder {
                        Some(folder) => {
                            format!("/spec create {spec_name} --folder \"{folder}\" {prompt}")
                        }
                        None => format!("/spec create {spec_name} {prompt}"),
                    };
                    self.execute_slash_command(&cmd).await;
                }
            }
        }

        // /spec impl sequential driver: after each agent turn ends,
        // check the just-run task's status and dispatch the next task
        // (or finish the run). Skip when the turn was stopped so the
        // user can resume manually with `/spec impl`, and when it failed:
        // its task is not done, and the next one would fail the same way.
        // The task of a turn that was cut off is not known to be done either.
        // The first good turn after any of these sends the task again.
        if self.session.spec_impl_state.is_some() && !stopped {
            use crate::status_text::{SPEC_RUN_TURN_FAILED, spec_run_cut_off};
            match cut_off {
                _ if was_halted => {}
                _ if failed => self.report_paused_spec_impl(SPEC_RUN_TURN_FAILED).await,
                Some(cause) => self.report_paused_spec_impl(spec_run_cut_off(cause)).await,
                // The end of the turn in flight takes the run on.
                None if self.session.turn_in_flight() => {}
                None => self.advance_spec_impl(),
            }
        }
        self.session.spec_pause_line = None;

        // Autopilot auto-continue: after agent completes a turn without calling
        // agent_complete, automatically send a continuation prompt so the agent
        // keeps working towards its goal.
        // If TaskCompleted was consumed before us, autopilot_enabled will already
        // be false and this block is unreachable - this is just a defensive fallback.
        if self.session.autopilot_enabled
            && !stopped
            && self.session.last_task_completed_at.is_none()
        {
            // Check time limit
            let time_exceeded = self
                .session
                .autopilot_time_limit_secs
                .and_then(|limit| {
                    self.session
                        .autopilot_started_at
                        .map(|s| s.elapsed().as_secs() >= limit)
                })
                .unwrap_or(false);
            if time_exceeded {
                self.session.autopilot_enabled = false;
                self.session.autopilot_started_at = None;
                self.session.autopilot_pending_continue = None;
                self.status = crate::status_text::AUTOPILOT_TIME_LIMIT.to_string();
                self.append_assistant_text(" **Autopilot stopped** - time limit reached.");
                self.push_log_no_agent(LogLevel::Warn, "autopilot stopped: time limit".to_string());
            } else if cut_off == Some(CutOff::ContextWindow) {
                // The next turn could end the same way, and so on without end.
                self.session.autopilot_enabled = false;
                self.session.autopilot_started_at = None;
                self.session.autopilot_pending_continue = None;
                self.status = crate::status_text::AUTOPILOT_WINDOW_FULL.to_string();
                self.append_assistant_text(
                    " **Autopilot stopped** - the model's context window is full. Make room \
                     with `/compact`.",
                );
                self.push_log_no_agent(
                    LogLevel::Warn,
                    "autopilot stopped: context window is full".to_string(),
                );
            } else if !spec_is_paused(&self.session) {
                // Schedule a continuation on the next render tick. A paused
                // `/spec impl` run waits for the user, and the turn that takes
                // it up again schedules the next continuation.
                self.session.autopilot_pending_continue = Some(
                                "Continue working on the task. When fully done, call agent_complete with a summary.".to_string()
                            );
                self.status = crate::status_text::AUTOPILOT.to_string();
            }
        }

        // FR-006/FR-019: after a turn that was not stopped the oldest queued
        // message becomes the next user turn (FIFO). A stopped turn
        // retains the queue (FR-018), so the drain is skipped then; it
        // is also a no-op while compaction or a run still owns the turn
        // (FR-016), deferring to the next boundary.
        //
        // A queue-control `Next` selection (FR-024) cancels the turn
        // precisely so the oldest entry can run, so it forces the drain at
        // the very boundary its own cancel opened - otherwise the deferred
        // run would never fire on the cancelled path.
        if !self.session.turn_in_flight() && (!stopped || self.session.queue_next_pending) {
            self.advance_input_queue().await;
        }
    }

    /// Handle [`Event::PermissionRequested`] for the focused session.
    fn on_permission_requested(
        &mut self,
        session_id: &str,
        request_id: &str,
        permission: &str,
        description: &str,
        options: &[String],
        tool_call: Option<&codemason_types::event::PermissionToolCall>,
        timeout_secs: Option<u64>,
    ) {
        // A sub-agent asks from its own child session; its prompt is queued in
        // the open session that spawned it (owner decision D-01), labelled with
        // the sub-agent's name. The request keeps the child's id, so the reply
        // is bound to the sub-agent that is waiting for it.
        // A step of a workflow run asks in the session that shows the run,
        // labelled with the workflow and the step.
        let is_descendant = !self.is_current_session(session_id)
            && self
                .subagent_open_ancestor(session_id)
                .is_some_and(|ancestor| self.is_current_session(&ancestor));
        let (step_session, workflow_step) = self
            .session_ancestry(session_id)
            .find_map(|id| Some((id.to_string(), self.workflow_steps.get(id)?.1.clone())))
            .filter(|_| is_descendant)
            .unzip();
        let workflow_run = self
            .session_ancestry(session_id)
            .find(|id| self.workflow_runs.contains_key(*id))
            .map(str::to_string);
        // The step names its own agent well enough.
        let subagent = self
            .active_subagent_task(session_id)
            .filter(|_| is_descendant && step_session.as_deref() != Some(session_id))
            .map(|task| task.agent_name.clone());
        if self.is_current_session(session_id) || subagent.is_some() || workflow_step.is_some() {
            let description = match (&workflow_step, &subagent) {
                (Some(step), Some(agent)) => {
                    format!("[workflow {step}, sub-agent {agent}] {description}")
                }
                (Some(step), None) => format!("[workflow {step}] {description}"),
                (None, Some(agent)) => format!("[sub-agent {agent}] {description}"),
                (None, None) => description.to_string(),
            };
            let description = description.as_str();
            // Deduplicate: skip if this request_id is already queued.
            if self
                .session
                .permission_queue
                .iter()
                .any(|r| r.id == *request_id)
            {
                tracing::warn!(
                    request_id = %request_id,
                    "Duplicate PermissionRequested ignored"
                );
            } else {
                tracing::info!(
                    session_id = %session_id,
                    request_id = %request_id,
                    permission = %permission,
                    "TUI received PermissionRequested, showing dialog"
                );
                let created_at = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                self.session.permission_queue.push_back(PermissionRequest {
                    id: request_id.to_string(),
                    session_id: session_id.to_string(),
                    permission: permission.to_string(),
                    patterns: vec![description.to_string()],
                    metadata: serde_json::json!({
                        "created_at": created_at,
                        // The sub-agent asking, when it is not this session
                        // itself; a frontend names it next to any preview.
                        "subagent": subagent,
                        // The same for a workflow step: `workflow / step`
                        // and the run.
                        "workflow_step": workflow_step,
                        // The request is withdrawn when one of these ends.
                        "workflow_step_session": step_session,
                        "workflow_run_session": workflow_run,
                        // The requester's real wait (D-06); a request
                        // that does not say gets the ordinary prompt's.
                        "timeout_secs": timeout_secs.unwrap_or(
                            codemason_types::event::DEFAULT_PERMISSION_TIMEOUT_SECS
                        ),
                        "options": options,
                        // The call the request is about, with the input it
                        // will run with, for the dialog's preview.
                        "tool_call": tool_call,
                    }),
                    tool_call_id: tool_call.map(|call| call.id.clone()),
                });
                self.status = crate::status_text::AWAITING_PERMISSION.to_string();
                self.push_log_no_agent(
                    LogLevel::Warn,
                    format!("permission requested: {} - {}", permission, description),
                );
            }
        } else {
            tracing::warn!(
                expected_session = %self.session.session_id.as_deref().unwrap_or("none"),
                received_session = %session_id,
                permission = %permission,
                "Ignoring PermissionRequested for different session"
            );
        }
    }

    /// Handle [`Event::QuestionRequested`] for the focused session.
    fn on_question_requested(
        &mut self,
        session_id: &str,
        request_id: &str,
        question: &str,
        options: &[String],
        default_index: Option<usize>,
        secret: bool,
    ) {
        // Allow questions from any session (including sub-agents) to be displayed
        // since they require user interaction to proceed.
        if self.session.questions.iter().any(|q| q.id() == request_id) {
            tracing::warn!(
                request_id = %request_id,
                "Duplicate QuestionRequested ignored"
            );
        } else {
            tracing::info!(
                session_id = %session_id,
                request_id = %request_id,
                "TUI received QuestionRequested, showing dialog"
            );
            // Every arriving question is timed, whatever it can be answered
            // with (spec `userquestion` FR-019, FR-031): the sweep then gives an
            // option question its default and a free-text or askpass one the
            // dismissal marker, so no waiting tool call can block forever
            // (FR-014, FR-028).
            let expire_at_ms = crate::text_utils::now_unix_ms() + QUESTION_TIMEOUT_SECS * 1000;
            // Anchor the widget where it was asked (FR-013): the last message
            // of this session's transcript is the assistant message carrying
            // the `AskUserQuestion` call, so the widget is drawn directly after
            // it rather than after everything the reply says once the answer
            // returns. A background session's event is handled while its view
            // is swapped in (`handle_background_event`), so `self.session` is
            // always the asking session's own transcript here.
            let anchor = self.session.messages.last().map(|m| m.id.clone());
            self.session.questions.push(
                PendingQuestion::new(QuestionRequest {
                    id: request_id.to_string(),
                    session_id: session_id.to_string(),
                    question: question.to_string(),
                    options: options.to_vec(),
                    default_index,
                    expire_at_ms: Some(expire_at_ms),
                    secret,
                })
                .anchored(anchor),
            );
            // Close the asking message at the call. The anchor above is only
            // the point of the call if the message ends there: a turn that
            // carries on after it (the reply the model writes once the answer
            // returns) would otherwise append into that same message, growing
            // it past the widget and drawing the settled record below
            // continuation text that was actually said after the answer. With
            // the break set, the reply starts its own message and the anchor
            // keeps meaning "here is where the question was asked".
            self.session.force_new_message = true;
            // Each question owns its draft, selection and answer-delay stamp,
            // so nothing has to be reset when another arrives. The answer delay
            // starts when a frontend first draws the widget
            // (`App::note_question_shown`), not on arrival: a question that sat
            // behind another must stay unanswerable for its own first delay.
            //
            // The status line is deliberately left alone (spec `userquestion`
            // FR-016, NFR-003): a question is not an input lock and does not
            // own the window, so it must not replace the working status. The
            // signal that the user owes an answer is the sidebar row's
            // `Attention::Waiting`, which `SessionView::attention` derives
            // from the pending list.
            self.push_log_no_agent(LogLevel::Warn, format!("question requested: {}", question));
        }
    }

    /// Handle [`Event::PermissionReplied`] for the focused session.
    fn on_permission_replied(&mut self, request_id: &str, allowed: bool) {
        // Remove the specific answered request from the queue. A
        // reply typed in this App already removed its request
        // (`answer_front_permission`), so its echo removes nothing
        // and changes nothing else (it never removes the next one).
        let queue = &mut self.session.permission_queue;
        let answered = queue.iter().find(|r| r.id == *request_id);
        if let Some(asker) = answered.map(|r| r.session_id.clone()) {
            queue.retain(|r| r.id != *request_id);
            if self.session.permission_queue.is_empty() {
                self.status_after_permissions(self.is_current_session(&asker));
            }
        }
        self.push_log_no_agent(
            LogLevel::Info,
            format!("permission {}", if allowed { "granted" } else { "denied" }),
        );
    }

    /// Handle [`Event::QuestionAnswered`] for the focused session.
    ///
    /// An answer this window sent already removed the question and published
    /// the event, so its echo finds nothing pending and changes nothing (it
    /// never clears the draft being typed to the next question). An answer that
    /// arrived from another surface settles the question here without
    /// publishing a second one, and keeps a settled record (FR-012).
    ///
    /// # Arguments
    ///
    /// * `request_id` - the question the event names.
    /// * `response` - the answer that was published for it.
    fn on_question_answered(&mut self, request_id: &str, response: &str) {
        self.settle_externally_answered_question(request_id, response.to_string());
    }

    /// Handle [`Event::AgentSwitched`] for the focused session.
    fn on_agent_switched(&mut self, from: &str, to: &str) {
        self.session.agent_name = to.to_string();
        // Update the display name mapping for the current session
        if let Some(ref sid) = self.session.session_id {
            let short_sid = short_session_id(sid);
            self.sid_to_display_name.insert(short_sid, to.to_string());
        }
        self.push_log_no_agent(
            LogLevel::Info,
            format!("agent switched: {} -> {}", from, to),
        );
    }

    /// Handle [`Event::AgentRestoreRequested`] for the focused session.
    fn on_agent_restore_requested(&mut self, summary: &str) {
        self.push_log_no_agent(
            LogLevel::Info,
            format!("agent restore requested ({} chars)", summary.len()),
        );
        // The plan is drawn as a widget in the transcript of the session that
        // produced it (spec `agentui`), not shown in a window modal: the modal
        // hid the transcript the plan belongs to and swallowed every key while
        // it was open.
        //
        // Anchor it where it was written - the last message of this session's
        // transcript is the assistant message carrying the plan - so the widget
        // is drawn directly after it. A background session's event is handled
        // while its view is swapped in, so `self.session` is its transcript.
        let anchor = self.session.messages.last().map(|m| m.id.clone());
        self.session.plan_approval_pending = Some(PlanApprovalState {
            plan_text: summary.to_string(),
            anchor,
        });
        // Close the planning message at the plan. The anchor above is only the
        // point of the plan if the message ends there: a turn that carries on
        // afterwards would otherwise append into that same message, growing it
        // past the widget and drawing the settled record below continuation
        // text said after the decision.
        self.session.force_new_message = true;
    }

    /// Handle [`Event::TaskCompleted`] for the focused session.
    fn on_task_completed(&mut self, summary: &str) {
        // Only the PRIMARY agent's `agent_complete` ends the run: it
        // clears the autopilot continuation and renders the terminal
        // summary. The guard above is `is_current_session`, not
        // `is_current_or_descendant_session`, and that is load-bearing -
        // `agent_complete` publishes `TaskCompleted` with the CALLING
        // session's id, and every sub-agent / teammate is instructed to
        // end each run with `agent_complete`. Matching a descendant here
        // would let whichever child finished first cancel the primary's
        // autopilot run. The descendant arm below only logs.
        self.push_log_no_agent(LogLevel::Info, "agent_complete signalled".to_string());
        self.session.last_task_completed_at = Some(std::time::Instant::now());
        // Exit autopilot mode on task completion
        if self.session.autopilot_enabled {
            self.session.autopilot_enabled = false;
            self.session.autopilot_started_at = None;
            self.session.autopilot_pending_continue = None;
            self.status = "task complete".to_string();
            self.push_log_no_agent(
                LogLevel::Info,
                "autopilot stopped: task complete".to_string(),
            );
        }
        // Render the summary as markdown so headers, bullet points,
        // and bold text create visual structure instead of a wall of
        // plain text.  Normal LLM streaming text bypasses markdown
        // rendering (it arrives in fragments), but the agent_complete
        // summary is a complete, self-contained message.
        //
        // `hard_break_lines` is required because the pipeline's
        // html2text step collapses newlines inside a paragraph into
        // spaces: without it, a plain multi-line summary renders as
        // one continuous paragraph with its line ends stripped.
        let rendered = self.render_markdown_unconditionally(&format!(
            "[ok] **Task Complete**\n\n{}",
            hard_break_lines(summary)
        ));
        self.session.force_new_message = true;
        self.append_assistant_text(&rendered);
    }

    /// Handle [`Event::TaskCompleted`] for the focused session.
    fn on_descendant_task_completed(&mut self, session_id: &str, summary: &str) {
        // A sub-agent or teammate ended its own run with
        // `agent_complete`. That is mandatory for every child run, so it
        // is routine, not a task-level completion: it must NOT stop the
        // primary's autopilot, clear `last_task_completed_at`, or render
        // a "Task Complete" banner into the primary's transcript. The
        // child's own report already reaches the UI through
        // `SubagentComplete` (which carries the durable output path), so
        // this arm only records a log line.
        self.push_log_for(
            LogLevel::Info,
            format!("{} completed: {}", short_id(session_id), summary),
            self.agent_log_tag(session_id),
            Some(session_id.to_string()),
        );
    }

    /// Record a scheduled research update's change alert and log it.
    fn on_research_alert(&mut self, message: &str) {
        let Some(alert) = crate::app::research_schedule::ResearchAlert::from_notice(message) else {
            tracing::warn!("undecodable research alert notice");
            return;
        };
        let line = alert.message(&self.cwd_path);
        self.push_log_no_agent(LogLevel::Info, line.clone());
        self.status = line;
        self.research_alert = Some(alert);
    }

    /// Handle [`Event::AgentNotice`] for the focused session.
    pub(crate) fn on_agent_notice(&mut self, message: &str) {
        // Deck stage reports (FR-031) are sentinel-prefixed and carry a
        // fixed stage list, so they are folded into one in-place
        // `Research Progress` message rather than appended as per-stage
        // notice bubbles.
        if let Some(decoded) = crate::deck_progress::decode_deck_progress_event(message) {
            self.apply_deck_progress(decoded);
            return;
        }
        // Research progress events are sentinel-prefixed; route them
        // to the dedicated progress log list instead of the generic
        // agent-notice chat bubble.
        if message.starts_with(crate::research_progress::PROGRESS_SENTINEL) {
            self.on_research_notice(message);
            return;
        }
        self.push_log_no_agent(LogLevel::Info, format!("agent notice: {}", message));
        // Agent notices are displayed in the message window only.
        // They are intentionally not mirrored to the status bar so
        // multi-line summaries do not overflow or duplicate there.
        // Each notice gets its own chat bubble: force a new message
        // before appending so consecutive notices never run onto each
        // other, and again afterwards so streamed text does not merge
        // into the notice bubble (the renderer adds a trailing blank
        // line after every notice for separation).
        self.session.force_new_message = true;
        self.append_assistant_text(&format!("{}\n{}", "Agent Notice", message));
        self.session.force_new_message = true;
    }

    /// Fold a research progress notice of the focused session into its run's
    /// card. One that cannot be decoded is dropped: its raw text means nothing
    /// to a reader.
    fn on_research_notice(&mut self, message: &str) {
        let Some(decoded) = crate::research_progress::decode_progress_event(message) else {
            tracing::warn!("undecodable research progress notice");
            return;
        };
        // A change of the stages, rows or totals is no step: it writes no line
        // to the log panel or the transcript.
        if decoded.recipe.is_none() && decoded.made_item.is_none() {
            let level = if decoded.status == crate::research_progress::StepStatus::Error {
                LogLevel::Warn
            } else {
                LogLevel::Info
            };
            // Per-URL web capture/failure/exclusion events are
            // aggregated into counts by `ResearchProgress::apply`;
            // keep them out of the log panel so it stays a phase
            // overview rather than a per-source listing.
            let is_per_url_event = decoded.phase == crate::research_progress::SessionPhase::Web
                && (decoded.detail.starts_with("captured ")
                    || decoded.detail.starts_with("fetch failed for ")
                    || decoded.detail.starts_with("excluded "));
            if !is_per_url_event {
                self.push_log_no_agent(
                    level,
                    format!(
                        "research: {} - {}",
                        decoded.phase.as_str(),
                        crate::app::helpers::sanitize_for_display(&decoded.detail)
                    ),
                );
            }
        }
        // The run's own progress card reports every phase, so nothing
        // here touches the status line: a second, coarser copy of the same
        // run in the window's corner said nothing the card did not.
        // The notice belongs to the focused session, so it extends that
        // session's run of this name and never another session's.
        let owner = self.session.session_id.clone();
        let known = self
            .research_progress
            .iter()
            .any(|p| p.name == decoded.name && p.session_id == owner);
        if !known {
            // The tracker of an ended run can be gone (R-23) when its last
            // stage changes arrive; only a new run names its stages.
            if decoded.made_item.is_some()
                || decoded
                    .recipe
                    .as_ref()
                    .is_some_and(|change| !matches!(change, RecipeEvent::Stages { .. }))
            {
                return;
            }
            // First event for this run arrived before the
            // `/research create` handler seeded the tracker (or
            // the run was started through a non-TUI path). Create
            // it on demand so progress is never lost.
            let mut created = crate::research_progress::ResearchProgress::new(
                decoded.name.clone(),
                decoded.topic.clone(),
            );
            self.own_research_progress(&mut created);
            self.research_progress.push(created);
        }
        let name = decoded.name.clone();
        self.update_research_tracker(&owner, decoded);
        self.refresh_research_progress_throttled(&name);
        // A run may have just ended; its final card is saved by now.
        self.prune_finished_research_progress();
    }

    /// Fold a research progress notice of a session that is not open into the
    /// tracker its run left behind, if there is one. There is no transcript to
    /// write to.
    fn on_closed_session_research_notice(&mut self, session_id: &str, message: &str) {
        let Some(decoded) = crate::research_progress::decode_progress_event(message) else {
            tracing::warn!("undecodable research progress notice");
            return;
        };
        self.update_research_tracker(&Some(session_id.to_string()), decoded);
        self.prune_finished_research_progress();
    }

    /// Apply `decoded` to `owner`'s run of its name, if that is tracked.
    fn update_research_tracker(
        &mut self,
        owner: &Option<String>,
        decoded: crate::research_progress::DecodedProgress,
    ) {
        let Some(progress) = self
            .research_progress
            .iter_mut()
            .find(|p| p.name == decoded.name && p.session_id == *owner)
        else {
            return;
        };
        if let Some(kind) = decoded.kind {
            progress.kind = kind;
        }
        if let Some(change) = decoded.recipe {
            progress.apply_recipe(change);
            return;
        }
        if let Some(created) = decoded.made_item {
            progress.made_item = Some(created);
            return;
        }
        progress.apply(decoded.phase, decoded.status, decoded.detail.clone());
        // A finalize-phase error is the terminal failure report a
        // `/research` spawn publishes when its run fails, so end
        // the run rather than leaving it "running".
        // A finalize-phase skip closes a cancelled run (R-20): it ends
        // the run as an error does, without a failure.
        if decoded.phase == crate::research_progress::SessionPhase::Finalize
            && decoded.status == crate::research_progress::StepStatus::Skipped
        {
            progress.fail();
            if let Some(deck) = progress.deck.as_mut() {
                deck.cancel();
            }
        }
        if decoded.phase == crate::research_progress::SessionPhase::Finalize
            && decoded.status == crate::research_progress::StepStatus::Error
        {
            progress.fail();
            if let Some(deck) = progress.deck.as_mut() {
                deck.fail(decoded.detail.clone());
            }
        }
        if let Some(total) = decoded.total_sources {
            progress.finish(
                total,
                decoded.pdf_count,
                decoded.youtube_count,
                decoded.excluded_count,
            ); // The final progress event marks the run complete.
        }
    }

    /// Handle [`Event::AgentError`] for the focused session.
    async fn on_agent_error(&mut self, error: &str) {
        // Without a turn in flight this reports something else (`/update`), or
        // the same failure again.
        let of_an_old_turn = self.session.end_is_of_an_old_turn();
        // Before the queue goes on below: an offer to roll back is open again.
        let was_refused = self.undo_refused_resume();
        // A turn that has started and holds its flag goes on after this, and one
        // that has said that it failed still has its end to come.
        let goes_on = self.session.is_processing
            && (!self.session.turn_task_is_over() || self.session.failed_message.is_some());
        if self.session.turn_in_flight() && !of_an_old_turn {
            let cancel = self.session.cancel_flag.as_ref();
            let stopped = cancel.is_some_and(|flag| flag.load(Ordering::Relaxed));
            self.session.turn_failed = !stopped && !was_refused;
            // A `/spec impl` run is paused by either, so that the queue below
            // sends no wake-up of Auto-fix.
            self.session.agent_halted = stopped;
            if goes_on {
                self.session.turn_error = TurnError::Running;
            }
        }
        // A compaction that runs goes on: this can be the report of anything
        // else in the session (`/update`), and only its own result ends it.
        // Full details go to the log panel only
        self.push_log_no_agent(LogLevel::Error, format!("agent error: {}", error)); // Clean summary for the status bar and chat panel
        let summary = summarise_error(error);
        self.status = if self.session.returned_prompt_waits() {
            // The events of a failed compaction can come after its result: they
            // must not hide where the prompt is.
            format!(
                "{} - {}",
                crate::status_text::agent_error(&summary),
                self.returned_prompt_note()
            )
        } else {
            crate::status_text::agent_error(&summary)
        };
        self.append_assistant_text(&format!("[warn] {}", summary));
        // `/reverse` reports its failure with this prefix, and no `MessageEnd`
        // need follow. Left pending, the chain would take the answer of a
        // later, unrelated turn.
        if error.starts_with("reverse: ")
            && let Some(spec_name) = self.session.pending_reverse_create.take()
        {
            self.session.pending_reverse_create_folder = None;
            self.report_reverse_without_answer(&spec_name);
        }
        // FR-007/FR-018: an errored turn must not strand the queue. A turn
        // that is over is ended here, which clears the processing guard that
        // the drain checks. So unless a compaction runs or a prompt that it
        // gave back waits in the input, the oldest entry becomes the next user
        // turn via the shared asynchronous dispatch path; a failed turn
        // never discards the remaining entries.
        if !of_an_old_turn && !goes_on {
            self.end_turn_after_error().await;
        }
    }

    /// End the turn that an `AgentError` came in, and let the queue go on.
    pub(super) async fn end_turn_after_error(&mut self) {
        let in_flight = self.session.turn_in_flight();
        if in_flight && self.session.spec_pause == SpecPause::None {
            self.session.spec_pause = SpecPause::ByError;
        }
        let flag = self.session.cancel_flag.as_ref();
        // An error of something else says nothing of a turn that was stopped before.
        let stopped = in_flight
            && (self.session.agent_halted || flag.is_some_and(|f| f.load(Ordering::Relaxed)));
        // Not for a turn that was sent and has yet to start: it can still start.
        let is_over = in_flight && self.session.turn_task_is_over();
        if is_over && !stopped {
            use crate::status_text::SPEC_RUN_TURN_FAILED;
            self.report_paused_spec_impl(SPEC_RUN_TURN_FAILED).await;
        }
        let has_started = std::mem::take(&mut self.session.turn_has_started);
        if self.session.cancel_flag.is_none() && self.session.is_processing {
            // Nothing works for the session by now, so all events of a turn that
            // has reported its start are out.
            self.session.turn_error = if has_started {
                TurnError::Ended
            } else {
                TurnError::EndedWithoutFlag
            };
        } else if let Some(flag) = self.session.cancel_flag.as_ref()
            && self.session.turn_task_is_over()
        {
            let stopped = flag.load(Ordering::Relaxed);
            self.session.turn_error = TurnError::Ended;
            // Left pending, a chain would be taken for that of the next turn.
            if let Some(update) = self.session.pending_spec_add_update.take()
                && !stopped
            {
                self.report_spec_add_without_update(&update.spec_id, "reported an error");
            }
            if let Some(spec_name) = self.session.pending_reverse_create.take() {
                self.session.pending_reverse_create_folder = None;
                self.report_reverse_without_answer(&spec_name);
            }
        }
        self.session.is_processing = false;
        self.session.cancel_flag = None;
        if stopped {
            // The Stop can have come after the error was handled.
            self.session.agent_halted = true;
            self.session.turn_failed = false;
        }
        // As at a `MessageEnd`: the queue stays after a stop, unless `Next` was
        // what stopped the turn.
        if !stopped || self.session.queue_next_pending {
            self.advance_input_queue().await;
        }
    }

    /// Handle [`Event::TokenUsage`] for the focused session.
    fn on_token_usage(&mut self, input_tokens: u64, output_tokens: u64) {
        // An output-only usage event (Anthropic/Bedrock
        // `message_delta`) carries `input_tokens: 0`; keep the last
        // real context-usage figure instead of resetting it to zero.
        if input_tokens > 0 {
            self.session.last_input_tokens = input_tokens;
        }
        self.session.token_usage.0 += input_tokens;
        self.session.token_usage.1 += output_tokens;
        self.push_log_no_agent(
            LogLevel::Info,
            format!(
                "tokens: +{}in +{}out (total {}in {}out)",
                input_tokens, output_tokens, self.session.token_usage.0, self.session.token_usage.1
            ),
        );
        // T-010/FR-013: the reported input tokens are the actual
        // context size sent to the model this turn ("Sent to model"
        // row), so refresh the Context panel snapshot immediately.
        self.schedule_context_snapshot_refresh();
    }

    /// Handle [`Event::LoopTerminated`] for the focused session.
    fn on_loop_terminated(
        &mut self,
        status: &str,
        iterations: u64,
        verification: &Option<String>,
        reason: &Option<String>,
    ) {
        // T-025 (FR-019): the termination renders as a status-aware
        // banner in the message window - icon + phrase + iteration
        // count - with verification outcome and failure reason
        // appended when present. The log panel carries the same
        // detail on a single line.
        let mut banner = crate::app::helpers::loop_termination_banner(status, iterations);
        let mut line = format!(
            "loop terminated * {status} * {}",
            crate::app::helpers::plural(iterations, "iteration"),
        );
        if let Some(outcome) = verification {
            banner.push_str(&format!("\nVerification: {outcome}"));
            line.push_str(&format!(" * verification: {outcome}"));
        }
        if let Some(why) = reason {
            banner.push_str(&format!("\nReason: {why}"));
            line.push_str(&format!(" * {why}"));
        }
        self.session.force_new_message = true;
        self.append_assistant_text(&banner);
        self.push_log_no_agent(LogLevel::Info, line);
    }

    /// Handle [`Event::LoopChangeSummary`] for the focused session.
    fn on_loop_change_summary(
        &mut self,
        session_id: &str,
        status: &str,
        iterations: u64,
        files_modified: u64,
        files_created: u64,
        files_deleted: u64,
        diffstat: &str,
        files: &[String],
        note: Option<&str>,
        changed_while_paused: &[String],
    ) {
        // T-012 (FR-019): the change summary is surfaced as a log
        // line (diffstat + counts + affected files). T-025 renders
        // the same summary as a diffstat line in the message window
        // and arms the interactive rollback offer.
        let mut line = format!(
            "loop changes * {status} * {} * \
                     {modified} modified, {created} created, {deleted} deleted * \
                     {diffstat}",
            crate::app::helpers::plural(iterations, "iteration"),
            modified = files_modified,
            created = files_created,
            deleted = files_deleted,
        );
        line.push_str(&crate::app::helpers::files_preview(files, 8));
        // Diffstat line in the message window: counts + diffstat +
        // affected paths, mirroring the log line.
        let mut summary_line = format!(
            "* Loop changes ({status}, {}): \
                     {modified} modified, {created} created, {deleted} deleted - {diffstat}",
            crate::app::helpers::plural(iterations, "iteration"),
            modified = files_modified,
            created = files_created,
            deleted = files_deleted,
        );
        summary_line.push_str(&crate::app::helpers::files_preview(files, 8));
        if let Some(note) = note {
            summary_line.push('\n');
            summary_line.push_str(note);
        }
        if !changed_while_paused.is_empty() {
            summary_line.push_str("\nChanged while the loop was paused: ");
            summary_line.push_str(&changed_while_paused.join(", "));
        }
        summary_line
            .push_str("\nRoll back to the pre-loop snapshot? Enter: roll back, Esc: keep changes");
        self.session.force_new_message = true;
        self.append_assistant_text(&summary_line);
        self.push_log_no_agent(LogLevel::Info, line);
        // T-013 (FR-020): offer a one-key rollback to the pre-loop
        // snapshot. Enter accepts (restores the snapshot), Esc
        // declines (changes are kept). The offer arms only when the
        // loop made workspace changes; a no-write loop never
        // publishes a change summary in the first place.
        self.session.pending_rollback = Some(RollbackOfferState {
            session_id: session_id.to_string(),
            status: status.to_string(),
            iterations,
            diffstat: diffstat.to_string(),
            files: files.to_vec(),
            changed_while_paused: changed_while_paused.to_vec(),
            overwrite: None,
        });
        self.status = crate::status_text::LOOP_ROLLBACK_OFFER.to_string();
    }

    /// Handle [`Event::RequestCosted`] for the focused session: keep the request
    /// for `/cost` until its turn is stored.
    fn on_request_costed(&mut self, session_id: &str, run_id: &str, cost: &RequestCost) {
        let turns = &mut self.session.recent_turns;
        if let Some(turn) = turns.iter_mut().find(|turn| turn.run_id == run_id) {
            turn.requests.push(cost.clone());
            return;
        }
        if turns.len() == RECENT_TURNS {
            turns.remove(0);
        }
        turns.push(RecentTurn {
            session_id: session_id.to_string(),
            run_id: run_id.to_string(),
            requests: vec![cost.clone()],
        });
    }

    /// Handle [`Event::RunCostSummary`] for the focused session.
    fn on_run_cost_summary(
        &mut self,
        session_id: &str,
        model_id: &str,
        (input_tokens, output_tokens): (u64, u64),
        total_cost_usd: f64,
        duration_ms: u64,
        detail: &CostDetail,
    ) {
        let duration_secs = (duration_ms as f64) / 1000.0;
        let subagents = self.subagent_costs_of_turn(session_id, duration_ms);
        // Followed by the separator, or nothing at all where nothing is billed.
        let cost = |decimals| {
            turn_cost(detail.state, total_cost_usd, &subagents, decimals)
                .map(|cost| format!("{cost} * "))
                .unwrap_or_default()
        };
        // Compact one-line banner shown transiently (dismissed on keypress).
        let banner = format!(
            "* run complete * {in}+{out} tokens * {cost}{dur:.1}s",
            in = input_tokens,
            out = output_tokens,
            cost = cost(4),
            dur = duration_secs,
        );
        self.session.run_cost_banner = Some(banner);
        self.session.run_cost_banner_at = Some(std::time::Instant::now());
        let cached = match detail.cache_read_tokens {
            0 => String::new(),
            cached => format!(" ({cached} cached)"),
        };
        // Full details always go to the log panel (model + ms precision).
        self.push_log_no_agent(
                    LogLevel::Info,
                    format!(
                        "* run complete * {in}in / {out}out tokens{cached} * model {model} * {cost}{ms}ms ({dur:.2}s)",
                        in = input_tokens,
                        out = output_tokens,
                        model = model_id,
                        cost = cost(6),
                        ms = duration_ms,
                        dur = duration_secs,
                    ),
                );
    }

    /// What the sub-agents of `session_id` cost that ended during its turn, which
    /// took `duration_ms` and has just ended.
    fn subagent_costs_of_turn(&self, session_id: &str, duration_ms: u64) -> Vec<CostPart> {
        let took = i64::try_from(duration_ms).ok(); // no-error-ok: checked below
        let began = took
            .and_then(chrono::TimeDelta::try_milliseconds)
            .and_then(|took| chrono::Utc::now().checked_sub_signed(took));
        let Some(began) = began else {
            return Vec::new();
        };
        match self
            .storage
            .subagent_cost_parts(session_id, Some(&began.to_rfc3339()))
        {
            Ok(stored) => stored.into_iter().map(|stored| stored.part).collect(),
            Err(error) => {
                tracing::warn!(%error, "the costs of the sub-agents could not be read");
                Vec::new()
            }
        }
    }

    /// Handle [`Event::HookWarning`] for the focused session.
    fn on_hook_warning(&mut self, hook_command: &str, tool: &str, stderr: &str) {
        // Show a short transient toast in the status bar.  We deliberately
        // omit the "[warn]" prefix so that `arm_status_expiry()` will
        // auto-clear the toast after the standard grace period.
        let short_reason = codemason_types::strutil::truncate_bytes(stderr, 80);
        self.status = crate::status_text::hook_warning(tool, &short_reason);
        self.arm_status_expiry();
        self.push_log_no_agent(
            LogLevel::Warn,
            format!("hook warning on {} ({}): {}", tool, hook_command, stderr),
        );
    }

    /// Handle [`Event::ToolResultFlagged`] for the focused session.
    fn on_tool_result_flagged(&mut self, tool: &str, hook_command: &str, reason: &str) {
        self.status = crate::status_text::tool_flagged(tool);
        self.push_log_no_agent(
            LogLevel::Error,
            format!(
                "[flag] tool {} flagged by {}: {}",
                tool, hook_command, reason
            ),
        );
    }

    /// Handle [`Event::SecurityVerdict`] for the focused session.
    fn on_security_verdict(&mut self, tool: &str, verdict: &str, rationale: &str) {
        // FR-006 / FR-017: surface the LLM security analyzer's verdict
        // and rationale so the user sees *why* a proposed action was
        // allowed, denied, or escalated to a prompt.
        self.session.security_verdicts = self.session.security_verdicts.saturating_add(1);
        let level = if verdict == "allow" {
            LogLevel::Info
        } else {
            LogLevel::Warn
        };
        self.status = crate::status_text::security_verdict(verdict, tool);
        self.push_log_no_agent(
            level,
            format!("security analyzer: {verdict} {tool} - {rationale}"),
        );
    }

    /// Handle [`Event::ModelResponse`] for the focused session.
    fn on_model_response(
        &mut self,
        text: &str,
        elapsed_ms: u64,
        input_tokens: u64,
        output_tokens: u64,
    ) {
        if let Some(model_ref) = self.active_model_ref_string() {
            self.session.llm_request_stats.push(LlmRequestStat {
                model_ref,
                elapsed_ms,
                input_tokens,
                output_tokens,
            });
            // R-22: Cap the stats vec to a rolling window so it does
            // not grow without bound over a long session.
            const MAX_LLM_REQUEST_STATS: usize = 1000;
            if self.session.llm_request_stats.len() > MAX_LLM_REQUEST_STATS {
                let drop_count = self.session.llm_request_stats.len() - MAX_LLM_REQUEST_STATS;
                self.session.llm_request_stats.drain(0..drop_count);
            }
        }
        self.push_log_no_agent(
            LogLevel::Info,
            format!("model response ({elapsed_ms}ms): {text}"),
        );
    }

    /// Handle [`Event::ToolCallArgs`] for the focused session.
    fn on_tool_call_args(&mut self, call_id: &str, tool: &str, args: &str) {
        self.session.stream_in_bytes += (call_id.len() + tool.len() + args.len()) as u64;
        // Try to apply args to an existing ToolCall part; if not found,
        // store them pending until the ToolCallStart event arrives.
        let applied = self.update_tool_call_input(call_id, args);
        if !applied {
            self.pending_tool_args
                .insert(call_id.to_string(), args.to_string());
        }
        let step_tag = self
            .tool_step_map
            .get(call_id)
            .map(|(_sid, step, substep)| format!("[{step}.{substep}] "))
            .unwrap_or_default();
        // Pretty-print JSON args as a single truncated log entry
        // (H-009) rather than one entry per line, which both avoided
        // dozens of `format!` allocations for a large payload and
        // (previously) bumped the global log version per line. Compact
        // serialization is used because newlines render poorly in the
        // single-line log panel and only the first 200 chars survive
        // the preview cap anyway.
        //
        // FR-007: the preview decodes through the shared helper, so a
        // double-encoded or whitespace payload is shown the way the
        // tool will receive it instead of the TUI inventing a second
        // JSON rule.
        let pretty = codemason_types::tool_args::decode_tool_arguments(args)
            .ok()
            .and_then(|v| serde_json::to_string(&v).ok())
            .unwrap_or_else(|| args.to_string());
        // Cap at ~200 chars so a single tool call cannot flood the log.
        let preview = crate::app::helpers::truncate_chars(pretty.trim(), 200);
        self.push_log_no_agent(
            LogLevel::Tool,
            format!("{}-> {}({})", step_tag, tool, preview),
        );
    }

    /// Handle [`Event::ToolResult`] for the focused session.
    fn on_tool_result(
        &mut self,
        call_id: &str,
        tool: &str,
        content: &str,
        content_line_count: usize,
        metadata: &Option<serde_json::Value>,
        success: bool,
    ) {
        self.update_tool_call_output(call_id, content_line_count, metadata.as_ref());
        if tool == "team_create"
            && success
            && let Some(meta) = metadata
            && let Some(team_name) = meta.get("team_name").and_then(|v| v.as_str())
        {
            let working_dir = self.cwd_path.clone();
            if let Ok(store) = TeamStore::load_by_name(team_name, &working_dir) {
                let name = store.config.name.clone();
                let team_dir = store.dir.clone();
                self.session.team_members = store.config.members.clone();
                self.session.active_team = Some(store.config);
                self.show_teams = true;
                // Reconcile is needed here: team was created via LLM tool path,
                // so the TeamManager didn't exist during blueprint seeding and
                // members may have been queued in Spawning state.
                self.ensure_team_manager_for_team_inner(&name, Some(team_dir), true);
            }
        }
        let step_tag = self
            .tool_step_map
            .get(call_id)
            .map(|(_sid, step, substep)| format!("[{step}.{substep}] "))
            .unwrap_or_default();
        let icon = if success { "[ok]" } else { "[x]" };
        let display_content = truncate_str(content, 2516);
        let log_line = if display_content.is_empty() {
            format!("{}<- {} {}", step_tag, tool, icon)
        } else {
            format!("{}<- {} {} {}", step_tag, tool, icon, display_content)
        };
        self.push_log_no_agent(LogLevel::Tool, log_line);
        // Mark the Tasks side-panel cache stale when task data
        // mutates, so the next panel render reflects the change.
        // spec_task_update mirrors its change into the session
        // task tracker, so it must invalidate the cache too.
        if matches!(tool, "TaskCreate" | "TaskUpdate" | "spec_task_update") {
            self.session.tasks_cache_dirty = true;
        }
        // T-010/FR-013: the tool result changed the conversation
        // history/tool-call payload, so refresh the Context panel.
        self.schedule_context_snapshot_refresh();
    }

    /// Handle [`Event::SubagentStart`] for the focused session.
    fn on_subagent_start(
        &mut self,
        session_id: &str,
        task_id: &str,
        child_session_id: &str,
        agent: &str,
        task: &str,
        background: bool,
        detached: bool,
    ) {
        // Map the child session's short_sid to the task id for display.
        // The task id already encodes the agent type plus a unique suffix
        // (e.g. "explore-a1b2c3d4") so tools and panels can distinguish
        // multiple subagents of the same type.
        let short_sid = short_session_id(child_session_id);
        self.sid_to_display_name
            .insert(short_sid, task_id.to_string());

        // Add to active_tasks so the agent panel shows it immediately
        // (FR-047); a replayed spawn refreshes the painted row instead
        // of appending a second one (FR-072). The model is read from the
        // task registry, which recorded it when the run was spawned.
        let model = self.task_model_from_registry(task_id);
        let appended = self.note_subagent_started(
            session_id,
            task_id,
            child_session_id,
            agent,
            task,
            background,
            detached,
            model,
        );
        if appended {
            // FR-020: the log line names the same three contracts the
            // painted type column derives from the registry entry.
            let (icon, kind) = if detached {
                ("[dt]", "Detached")
            } else if background {
                ("[bg]", "Background")
            } else {
                ("[fg]", "Foreground")
            };
            self.push_log_for(
                LogLevel::Info,
                format!("{} {} task started: {} ({})", icon, kind, task_id, agent),
                None,
                Some(child_session_id.to_string()),
            );
        }
    }

    /// The provider/model the task registry recorded for `task_id`, as
    /// `provider/model`.
    ///
    /// Reads the live task map and the records of tasks the registry has
    /// already reaped, so a start or completion event handled after the entry
    /// was reaped still finds the model the run was spawned with.
    fn task_model_from_registry(&self, task_id: &str) -> Option<String> {
        let manager = self.session_processor.agent_manager.get()?;
        manager
            .tasks_now()
            .into_iter()
            .chain(manager.recently_finished())
            .find(|t| t.id == task_id)
            .and_then(|t| t.model)
    }

    /// Handle [`Event::SubagentComplete`] for the focused session.
    fn on_subagent_complete(
        &mut self,
        task_id: &str,
        child_session_id: &str,
        summary: &str,
        finish_reason: &str,
        success: bool,
        status: &str,
        output_file: &Option<std::path::PathBuf>,
    ) {
        // Record the report status derived from the finish reason and
        // drop the row (FR-048). Both the painted status and the log
        // marker come from that one derived value, so the panel can
        // never disagree with the row written by the task registry
        // (`list_agents` / `wait_agents`).
        // The event carries the registry's terminal status and the
        // durable `output_file`: the registry entry itself may already
        // have been reaped by the time this event is handled.
        let recorded = self.note_subagent_completed(
            task_id,
            finish_reason,
            success,
            status,
            output_file.as_deref(),
            self.task_model_from_registry(task_id),
        );
        let report_status = recorded.unwrap_or_else(|| {
            codemason_agent::task::ReportStatus::from_finish_reason_label(finish_reason)
        });
        let (icon, verb) = if success {
            ("[ok]", "completed")
        } else {
            ("[err]", "failed")
        };
        let suffix = match report_status {
            codemason_agent::task::ReportStatus::Continued => {
                " (truncated; continuation retry recovered the tail)"
            }
            codemason_agent::task::ReportStatus::Truncated => {
                " (TRUNCATED by provider; report is incomplete)"
            }
            codemason_agent::task::ReportStatus::Complete => "",
        };
        self.push_log_for(
            LogLevel::Info,
            format!(
                "{} Task {}{} ({}): {}",
                icon,
                verb,
                suffix,
                short_id(task_id),
                summary
            ),
            None,
            Some(child_session_id.to_string()),
        );
    }

    /// Handle [`Event::SubagentCancelled`] for the focused session.
    fn on_subagent_cancelled(&mut self, task_id: &str) {
        // Remove the row (FR-049). The cancel log line is attributed to
        // the cancelled agent's own output view when the row was still
        // tracked; a cancel for an untracked task is log-only.
        match self.note_subagent_cancelled(task_id) {
            Some(child_session_id) => {
                self.push_log_for(
                    LogLevel::Info,
                    format!("[cancel] Task cancelled ({})", short_id(task_id)),
                    None,
                    Some(child_session_id),
                );
            }
            None => {
                self.push_log_no_agent(
                    LogLevel::Info,
                    format!("[cancel] Task cancelled ({})", short_id(task_id)),
                );
            }
        }
    }

    /// Handle [`Event::SubagentKilled`] for the focused session.
    fn on_subagent_killed(&mut self, task_id: &str, child_session_id: &str, force: bool) {
        self.note_subagent_killed(task_id, force);
        let label = if force { "Force-killed" } else { "Terminating" };
        self.push_log_for(
            LogLevel::Info,
            format!("[kill] {} task ({})", label, short_id(task_id)),
            None,
            Some(child_session_id.to_string()),
        );
    }

    /// Handle [`Event::BackgroundTaskSpawned`] for the focused session.
    fn on_background_task_spawned(&mut self, session_id: &str, task_id: &str, command: &str) {
        self.bg_tasks.push(BgTaskView {
            id: task_id.to_string(),
            session_id: session_id.to_string(),
            command: command.to_string(),
            status: "running".to_string(),
            created_at: chrono::Utc::now(),
            completed_at: None,
            exit_code: None,
        });
        self.push_log_no_agent(
            LogLevel::Info,
            format!(
                "[bg]  Background task started: {} ({})",
                short_id(task_id),
                command
            ),
        );
    }

    /// Handle [`Event::BackgroundTaskCompleted`] for the focused session.
    fn on_background_task_completed(
        &mut self,
        task_id: &str,
        status: &str,
        exit_code: Option<i32>,
    ) {
        if let Some(task) = self.bg_tasks.iter_mut().find(|t| t.id == *task_id) {
            task.status = status.to_string();
            task.completed_at = Some(chrono::Utc::now());
            task.exit_code = exit_code;
        }
        let icon = if status == "completed" {
            "[ok]"
        } else {
            "[err]"
        };
        self.push_log_no_agent(
            LogLevel::Info,
            format!(
                "{} Background task completed ({}): {}",
                icon,
                short_id(task_id),
                status
            ),
        );
        // A finished task stays listed in the Sessions pane (greyed, with
        // its exit code) until it is deleted there; only the newest
        // `agents_history_cap` finished ones are kept.
        let cap = self.agents_history_cap;
        let finished = self
            .bg_tasks
            .iter()
            .filter(|t| t.status != "running")
            .count();
        let mut excess = finished.saturating_sub(cap);
        // Oldest first: drop the oldest finished tasks over the cap.
        self.bg_tasks.retain(|t| {
            if t.status == "running" || excess == 0 {
                return true;
            }
            excess -= 1;
            false
        });
    }

    /// Handle [`Event::TeammateSpawned`] for the focused session.
    fn on_teammate_spawned(&mut self, team_name: &str, teammate_name: &str, agent_id: &str) {
        // The session's member list mirrors one team (the active one); a
        // spawn in another team is read from that team's store when painted.
        let for_active = self.is_active_or_unset_team(team_name);
        // Add new member to team_members if not already present.
        if for_active
            && !self
                .session
                .team_members
                .iter()
                .any(|m| m.agent_id == *agent_id)
        {
            let member = TeamMember::new(teammate_name, agent_id, "teammate");
            self.session.team_members.push(member);
            self.session
                .team_message_counts
                .entry((team_name.to_string(), agent_id.to_string()))
                .or_insert((0, 0));
        }
        // Always refresh the stored values (session id, status, current task)
        // from disk so races between UI hydration and spawn events don't
        // leave the UI showing an outdated state.
        let mut known_team_dir: Option<std::path::PathBuf> = None;
        let teammate_session_id = if !for_active {
            None
        } else if let Some(m) = self
            .session
            .team_members
            .iter_mut()
            .find(|m| m.agent_id == *agent_id)
        {
            let working_dir = self.cwd_path.clone();
            if let Ok(store) = TeamStore::load_by_name(team_name, &working_dir) {
                known_team_dir = Some(store.dir.clone());
                // FR-050: the spawned teammate implies its team is the
                // active one, even when the `team_create` tool result
                // never reached this session (e.g. a server-driven
                // run that skipped the lead's own tool path). Without
                // this the strip can never become visible because its
                // visibility rule requires an active team.
                if self.session.active_team.is_none() {
                    self.session.active_team = Some(store.config.clone());
                }
                if let Some(stored) = store
                    .config
                    .members
                    .iter()
                    .find(|x| x.agent_id == *agent_id)
                {
                    m.session_id = stored.session_id.clone();
                    m.status = stored.status.clone();
                    m.current_task_id = stored.current_task_id.clone();
                    // Map this teammate's session short_sid -> a unique display
                    // label (name + agent id) so tool step tags and panels can
                    // distinguish teammates with the same name.
                    if let Some(ref sid) = stored.session_id {
                        let short_sid = short_session_id(sid);
                        let display_name = format!("{}-{}", teammate_name, agent_id);
                        self.sid_to_display_name.insert(short_sid, display_name);
                    }
                }
            }
            m.session_id.clone()
        } else {
            None
        };
        // FR-051: bind the runtime tracker (watchdog, suspend/resume
        // dispatches, `record_progress`) when this session never
        // created a `TeamManager`, so the progress recording in the
        // status handlers below is not a silent no-op for the whole
        // run. `reconcile = false`: the spawning owner manages its own
        // members; this only attaches observation. Each team has its own
        // manager, so observing one team never displaces another's.
        self.ensure_team_manager_for_team_inner(team_name, known_team_dir, false);
        self.show_teams = true;
        self.push_log_for(
            LogLevel::Info,
            format!("[team] [{team_name}] Spawned teammate '{teammate_name}' ({agent_id})"),
            None,
            teammate_session_id,
        );
    }

    /// Handle [`Event::TeammateMessage`] for the focused session.
    fn on_teammate_message(
        &mut self,
        team_name: &str,
        from: &str,
        to: &str,
        message_type: &str,
        preview: &str,
    ) {
        self.push_log_for(
            LogLevel::Info,
            format!("[msg] [{team_name}] {from} -> {to} ({message_type}): {preview}"),
            None,
            self.team_member_session_id(team_name, from),
        );
    }

    /// Handle [`Event::TeammateP2PMessage`] for the focused session.
    fn on_teammate_p2p_message(
        &mut self,
        team_name: &str,
        from: &str,
        to: &str,
        message_type: &str,
        preview: &str,
    ) {
        self.push_log_for(
            LogLevel::Info,
            format!("[shuffle] [{team_name}] P2P {from} -> {to} ({message_type}): {preview}"),
            None,
            self.team_member_session_id(team_name, from),
        );
    }

    /// Handle [`Event::TeammateIdle`] for the focused session.
    fn on_teammate_idle(&mut self, team_name: &str, agent_id: &str) {
        // M6-T1: record progress so the watchdog does not flag this
        // teammate as hung.
        if let Some(tm) = self.session_processor.team_managers.get(team_name) {
            tm.record_progress(agent_id);
        }
        self.push_log_for(
            LogLevel::Info,
            format!("[sleep] [{team_name}] Teammate {agent_id} is idle"),
            None,
            self.team_member_session_id(team_name, agent_id),
        );
    }

    /// Handle [`Event::TeammateFailed`] for the focused session.
    fn on_teammate_failed(&mut self, team_name: &str, agent_id: &str, error: &str) {
        // M6-T1: record progress so the watchdog stops tracking
        // this agent.
        if let Some(tm) = self.session_processor.team_managers.get(team_name) {
            tm.record_progress(agent_id);
        }
        // Truncate on a char boundary so the appended ellipsis cannot
        // split a multi-byte UTF-8 sequence.
        let short_err = truncate_str(error, ERROR_PREVIEW_CHARS);
        self.push_log_for(
            LogLevel::Error,
            format!("[err] [{team_name}] Teammate {agent_id} failed: {short_err}"),
            None,
            self.team_member_session_id(team_name, agent_id),
        );
    }

    /// Handle [`Event::TeammateStopped`] for the focused session.
    fn on_teammate_stopped(&mut self, team_name: &str, agent_id: &str, cause: &str) {
        // FR-017: the stop is published by the runtime's status writer,
        // so the row (updated by `SessionView::apply_team_event`) follows a
        // shutdown acked by the teammate, one forced by the lead, and a team
        // cleanup.
        // M6-T1: record progress so the watchdog stops tracking this
        // agent (a stopped member has no session left to fail).
        if let Some(tm) = self.session_processor.team_managers.get(team_name) {
            tm.record_progress(agent_id);
        }
        self.push_log_for(
            LogLevel::Info,
            format!("[stop] [{team_name}] Teammate {agent_id} stopped ({cause})"),
            None,
            self.team_member_session_id(team_name, agent_id),
        );
    }

    /// Handle [`Event::TeammateSuspended`] for the focused session.
    fn on_teammate_suspended(&mut self, team_name: &str, agent_id: &str) {
        // FR-040 plumbing: the `[stop]` click (or `/team suspend`)
        // suspends the teammate on disk and publishes this event; the
        // row must follow immediately instead of waiting for the next
        // render-time store hydration (`SessionView::apply_team_event`).
        // M6-T1: record progress so the watchdog does not flag this
        // teammate as hung.
        if let Some(tm) = self.session_processor.team_managers.get(team_name) {
            tm.record_progress(agent_id);
        }
        self.push_log_for(
            LogLevel::Info,
            format!("[pause] [{team_name}] Teammate {agent_id} suspended"),
            None,
            self.team_member_session_id(team_name, agent_id),
        );
    }

    /// Handle [`Event::TeammateResumed`] for the focused session.
    fn on_teammate_resumed(&mut self, team_name: &str, agent_id: &str) {
        // The resume direction of the same control restores the row;
        // the runtime marks the member idle again on disk.
        // M6-T1: record progress so the watchdog does not flag this
        // teammate as hung.
        if let Some(tm) = self.session_processor.team_managers.get(team_name) {
            tm.record_progress(agent_id);
        }
        self.push_log_for(
            LogLevel::Info,
            format!("[play] [{team_name}] Teammate {agent_id} resumed (idle)"),
            None,
            self.team_member_session_id(team_name, agent_id),
        );
    }

    /// Handle [`Event::TeamTaskClaimed`] for the focused session.
    fn on_team_task_claimed(&mut self, team_name: &str, agent_id: &str, task_id: &str) {
        // M6-T1: record progress.
        if let Some(tm) = self.session_processor.team_managers.get(team_name) {
            tm.record_progress(agent_id);
        }
        self.push_log_for(
            LogLevel::Info,
            format!("[notice] [{team_name}] {agent_id} claimed task {task_id}"),
            None,
            self.team_member_session_id(team_name, agent_id),
        );
    }

    /// Handle [`Event::TeamTaskCompleted`] for the focused session.
    fn on_team_task_completed(&mut self, team_name: &str, agent_id: &str, task_id: &str) {
        // M6-T1: record progress.
        if let Some(tm) = self.session_processor.team_managers.get(team_name) {
            tm.record_progress(agent_id);
        }
        self.push_log_for(
            LogLevel::Info,
            format!("[ok] [{team_name}] {agent_id} completed task {task_id}"),
            None,
            self.team_member_session_id(team_name, agent_id),
        );
    }

    /// Handle [`Event::TeamTaskCompletionRejected`] for the focused session.
    fn on_team_task_completion_rejected(
        &mut self,
        team_name: &str,
        agent_id: &str,
        task_id: &str,
        owner: &str,
        reason: &str,
        message: &str,
    ) {
        self.push_log_for(
            LogLevel::Warn,
            format!(
                "[rej] [{team_name}] {agent_id} could not complete task {task_id} \
                         (owner: {owner}, {reason}): {message}"
            ),
            None,
            self.team_member_session_id(team_name, agent_id),
        );
    }

    /// Handle [`Event::TeamCleanedUp`] for the focused session.
    async fn on_team_cleaned_up(&mut self, lead: &str, team_name: &str) {
        // The `team_cleanup` tool has already removed the directory;
        // stop a finalising swarm's job so it runs no further hooks
        // for the removed team (best effort: it may have raced the
        // removal already).
        self.stop_swarm_autocomplete(team_name).await;
        // The view state (active team, members, counters, focused
        // teammate, swarm) was cleared by `SessionView::apply_team_event`.
        self.drop_team_from_pane_if(team_name, |manager| manager.lead_session_id == lead);
        self.push_log_no_agent(
            LogLevel::Info,
            format!("[clr] Team '{team_name}' cleaned up"),
        );
    }

    /// Handle [`Event::ProviderLoadingFinished`] for the focused session.
    fn on_provider_loading_finished(
        &mut self,
        provider_id: &str,
        provider_name: &str,
        models: &[serde_json::Value],
        error: &Option<String>,
    ) {
        // UI-04: only this provider's result ends its spinner; another
        // provider's discovery finishing must not hide one still loading.
        if self
            .model_loading_state
            .as_ref()
            .is_some_and(|state| state.provider_id == provider_id)
        {
            self.model_loading_state = None;
        }
        let parsed_models: Vec<ModelInfo> = models
            .iter()
            .filter_map(|v| serde_json::from_value(v.clone()).ok())
            .collect();

        // Only persist successful non-empty discovery results; an empty
        // result from a failed discovery should not wipe a previously
        // useful cache or prevent fallback to static defaults.
        if !parsed_models.is_empty() {
            self.cache_discovered_models(provider_id, &parsed_models);
        }

        if let Some(err) = error {
            self.push_log_no_agent(
                LogLevel::Error,
                format!("{} model discovery failed: {}", provider_name, err),
            );
            self.status = crate::status_text::discovery_failed(provider_name);
        } else {
            self.push_log_no_agent(
                LogLevel::Info,
                format!(
                    "{} model discovery finished ({} models)",
                    provider_name,
                    parsed_models.len()
                ),
            );
        }

        // Advance the provider-setup dialog if it is waiting on this provider.
        if let Some(ProviderSetupStep::LoadingModels {
            provider_id: ref pid,
            ..
        }) = self.provider_setup
        {
            if pid == provider_id {
                let entries = if parsed_models.is_empty() {
                    // Fall back to static defaults so the user still sees
                    // models even when dynamic discovery fails.
                    self.picker_entries_from_models(
                        self.provider_registry
                            .get(provider_id)
                            .map(|p| p.default_models())
                            .unwrap_or_default(),
                    )
                } else {
                    self.picker_entries_from_models(parsed_models)
                };
                self.provider_setup = Some(ProviderSetupStep::SelectModel {
                    provider_id: provider_id.to_string(),
                    provider_name: provider_name.to_string(),
                    models: entries,
                    selected: 0,
                });
            }
        }
    }

    /// Handle [`Event::RouterClassification`] for the focused session.
    fn on_router_classification(
        &mut self,
        tier: &str,
        requested_tier: &Option<String>,
        model: &str,
        composite_score: f64,
        prompt: &str,
        dimensions: &[(String, f64)],
    ) {
        self.session.router_current_tier = Some(tier.to_string());
        self.session.router_current_model = Some(model.to_string());
        let dims = dimensions
            .iter()
            .map(|(name, score)| format!("{}={:.2}", name, score))
            .collect::<Vec<_>>()
            .join(", ");
        let prompt_display = codemason_types::strutil::truncate_bytes(prompt, 80);
        let fallback_note = requested_tier
            .as_ref()
            .filter(|rt| rt.as_str() != tier)
            .map(|rt| format!(" (requested {})", rt))
            .unwrap_or_default();
        self.push_log_no_agent(
            LogLevel::Info,
            format!(
                "Router: bucket={} model={} composite={:.4} prompt=\"{}\" dimensions=[{}]{}",
                tier, model, composite_score, prompt_display, dims, fallback_note
            ),
        );
    }

    /// Handle [`Event::ModelDownloadStarted`] for the focused session.
    fn on_model_download_started(&mut self, provider_id: &str, model_id: &str) {
        let _provider_name = self
            .provider_registry
            .get(provider_id)
            .map(|p| p.name().to_string())
            .unwrap_or_else(|| provider_id.to_string());
        self.model_download_state = Some(ModelDownloadState {
            provider_id: provider_id.to_string(),
            model_id: model_id.to_string(),
            percent: 0.0,
            started_at: std::time::Instant::now(),
        });
    }

    /// Handle [`Event::ModelDownloadProgress`] for the focused session.
    fn on_model_download_progress(&mut self, provider_id: &str, model_id: &str, percent: f32) {
        if let Some(ref mut state) = self.model_download_state {
            if state.provider_id == *provider_id && state.model_id == *model_id {
                state.percent = percent;
                // Progress proves the latch is alive: restart the
                // staleness clock so slow-but-moving downloads are
                // not reaped by the watchdog purely on start time.
                state.started_at = std::time::Instant::now();
            }
        }
    }

    /// Handle [`Event::ModelDownloadFinished`] for the focused session.
    fn on_model_download_finished(
        &mut self,
        provider_id: &str,
        model_id: &str,
        session_id: &str,
        error: &Option<String>,
    ) {
        self.model_download_state = None;
        if let Some(err) = error {
            let display_name = self
                .provider_registry
                .get(provider_id)
                .map(|p| p.name().to_string())
                .unwrap_or_else(|| provider_id.to_string());
            self.push_log_no_agent(
                LogLevel::Error,
                format!("Download failed for {}/{}: {}", provider_id, model_id, err),
            );
            if self.is_current_session(session_id) {
                self.status = crate::status_text::download_failed(model_id);
                self.append_assistant_text(&format!(
                    "[warn] **Model download failed**\n\nProvider: `{}`\nModel: `{}`\nError: {}",
                    display_name, model_id, err
                ));
            }
        } else {
            self.push_log_no_agent(
                LogLevel::Info,
                format!("Download finished for {}/{}", provider_id, model_id),
            );
        }
    }

    /// Handle [`Event::ServiceStartError`] for the focused session.
    fn on_service_start_error(
        &mut self,
        session_id: &str,
        service: &str,
        command_path: &str,
        stdout: &str,
        stderr: &str,
        error: &str,
    ) {
        let summary = format!(
            "[warn] **{} failed to start**\n\nCommand: `{}`\nError: {}\n\nstdout:\n```\n{}\n```\n\nstderr:\n```\n{}\n```",
            service, command_path, error, stdout, stderr
        );
        self.push_log_no_agent(LogLevel::Error, summary.clone());
        if self.is_current_session(session_id) {
            self.append_assistant_text(&summary);
            self.status = crate::status_text::service_not_started(service);
        }
    }

    /// Handle [`Event::McpStatusChanged`] for the focused session.
    async fn on_mcp_status_changed(&mut self, server_id: &str, status: &str) {
        // The startup connect loop's completion sentinel: it carries an
        // empty server id and the status `initialized`. The report and
        // the tool-registry reconciliation must NOT run per-server here
        // (each would block the event loop behind the loop's write lock,
        // which it holds across a multi-second connect). Do them once,
        // now that every server has settled; `report_mcp_startup` latches
        // its own one-shot.
        if server_id.is_empty() && status == "initialized" {
            self.session_processor.try_register_mcp_tools();
            self.report_mcp_startup().await;
            return;
        }
        // Track the live status per server id. The background startup
        // connect loop publishes this; without it the `/mcp` display
        // list has no way to learn a fresh server's real state and
        // shows it as `disabled` (BUG-001).
        let mapped = super::slash::mcp_status_from_event(status);
        self.mcp_status_map
            .insert(server_id.to_string(), mapped.clone());
        if let Some(server) = self.mcp_servers.iter_mut().find(|s| s.id == *server_id) {
            server.status = mapped;
        }
        // The connect loop has usually registered the tools by now. The registry
        // is keyed by name, so doing it again is idempotent.
        if status == "connected" {
            self.session_processor.try_register_mcp_tools();
        }
    }

    /// Handle [`Event::McpServerEnabledChanged`] for the focused session.
    async fn on_mcp_server_enabled_changed(&mut self, server_id: &str, enabled: bool) {
        self.mcp_enabled_map.insert(server_id.to_string(), enabled);
        if let Some(server) = self.mcp_servers.iter_mut().find(|s| s.id == *server_id) {
            server.status = if enabled {
                super::slash::mcp_status_from_event("connected")
            } else {
                codemason_agent::mcp::McpStatus::Disabled
            };
        }
        self.session_processor.try_register_mcp_tools();
    }

    /// Dispatch a background-shell cancellation through the background task
    /// service on the async runtime, never blocking the render loop
    /// (FR-037, FR-068).
    ///
    /// The request itself is logged immediately as an attributed panel line
    /// (the background task's row session id when the row is still tracked),
    /// so the log panel and the row agree on ownership (NFR-008); a failure
    /// later logs a warn-level trace naming the task id and error, and the
    /// row converges on the next completion event or reconciliation pass.
    pub fn cancel_bg_task(&mut self, task_id: &str) {
        // Attribute the panel-triggered request to the row's own session
        // while the row is still tracked (NFR-008).
        let row_session = self
            .bg_tasks
            .iter()
            .find(|t| t.id == task_id)
            .map(|t| t.session_id.clone());
        self.push_log_for(
            LogLevel::Info,
            format!(
                "[cancel] Cancel requested for background task {}",
                short_id(task_id)
            ),
            None,
            row_session,
        );
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let bg = self.session_processor.bg_service.get().cloned();
            let id = task_id.to_string();
            handle.spawn(async move {
                if let Some(bg) = bg {
                    if let Err(e) = bg.cancel(&id).await {
                        // The identifiers are embedded in the message (not
                        // tracing fields) so the TUI tracing layer - which
                        // forwards only the message field - shows them
                        // (NFR-008).
                        tracing::warn!("failed to cancel background task {id}: {e}");
                    }
                }
            });
        }
    }

    /// Request cancellation of sub-agent `task_id` through the task registry
    /// (`AgentManager::cancel_agent`), the `/cancel` command's only path
    /// (FR-023, FR-041).
    ///
    /// The row is deliberately **not** removed here: `cancel_agent` only sets
    /// the task's cooperative cancel flag (`AgentManager::cancel_agent`), the
    /// entry stays `running` until the agent loop observes the flag at its
    /// next step boundary, and the Agents window repaints from the
    /// `SubagentCancelled` event (or the registry reconciliation) when the
    /// transition actually happens. Removing the row up front would be a
    /// UI-local lie that the next reconcile pass undoes.
    ///
    /// The status line reports the *request*, not the outcome, for the same
    /// reason. A delivery failure - the cancel flag no longer exists because
    /// the task finished between the panel snapshot and this dispatch - is
    /// reported in the log against the child session (NFR-008) and leaves the
    /// row untouched for the reconcile pass to retire. Because the request is
    /// fired on the async runtime the failure cannot rewrite the status line;
    /// the message window and log carry it instead.
    pub fn request_agent_cancel(&mut self, task_id: &str, agent: &str, child_session: String) {
        let short = short_id(task_id);
        self.status = crate::status_text::cancel_requested(&short, agent);
        self.push_log_for(
            LogLevel::Info,
            format!("[stop] Cancel requested for task {short} ({agent})"),
            None,
            Some(child_session),
        );
        self.append_assistant_text(&format!(
            "From: /cancel {short}\n[wait] **Cancellation requested for `{short}` ({agent}).**\n\n\
             The task keeps running until its agent loop reaches the next step boundary; the \
             Sessions pane updates when it settles."
        ));
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let tm = self.session_processor.agent_manager.get().cloned();
            let id = task_id.to_string();
            handle.spawn(async move {
                match tm {
                    Some(tm) => {
                        if let Err(e) = tm.cancel_agent(&id).await {
                            // The identifiers are embedded in the message (not
                            // tracing fields) so the TUI tracing layer - which
                            // forwards only the message field - shows them
                            // (NFR-008).
                            tracing::warn!(
                                "failed to cancel agent task {id} ({}): {e}",
                                short_id(&id)
                            );
                        }
                    }
                    None => tracing::warn!(
                        "cancel requested for agent task {id} but no task registry is live"
                    ),
                }
            });
        }
    }

    /// Dispatch a sub-agent suspend request on the async runtime (FR-035,
    /// FR-068). The request is logged attributed to the child session
    /// (NFR-008); a failure logs a warn-level trace with the task id and
    /// error, and the row reconciles on the next registry poll (FR-054).
    pub fn suspend_agent_task(&mut self, task_id: &str) {
        let child_session = self
            .active_tasks
            .iter()
            .find(|t| t.id == task_id)
            .map(|t| t.child_session_id.clone());
        self.push_log_for(
            LogLevel::Info,
            format!("[pause] Suspend requested for task {}", short_id(task_id)),
            None,
            child_session,
        );
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let tm = self.session_processor.agent_manager.get().cloned();
            let id = task_id.to_string();
            handle.spawn(async move {
                if let Some(tm) = tm {
                    if let Err(e) = tm.suspend_task(&id).await {
                        tracing::warn!("failed to suspend agent task {id}: {e}");
                    }
                }
            });
        }
    }

    /// Dispatch a sub-agent resume request on the async runtime (FR-035,
    /// FR-068). Attribution and failure logging match
    /// [`App::suspend_agent_task`].
    pub fn resume_agent_task(&mut self, task_id: &str) {
        let child_session = self
            .active_tasks
            .iter()
            .find(|t| t.id == task_id)
            .map(|t| t.child_session_id.clone());
        self.push_log_for(
            LogLevel::Info,
            format!("> Resume requested for task {}", short_id(task_id)),
            None,
            child_session,
        );
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let tm = self.session_processor.agent_manager.get().cloned();
            let id = task_id.to_string();
            handle.spawn(async move {
                if let Some(tm) = tm {
                    if let Err(e) = tm.resume_task(&id).await {
                        tracing::warn!("failed to resume agent task {id}: {e}");
                    }
                }
            });
        }
    }

    /// Dispatch a sub-agent termination request on the async runtime (FR-036,
    /// FR-068). The request is logged attributed to the child session
    /// (NFR-008); a failure logs a warn-level trace naming the task id.
    pub fn kill_agent_task(&mut self, task_id: &str) {
        let child_session = self
            .active_tasks
            .iter()
            .find(|t| t.id == task_id)
            .map(|t| t.child_session_id.clone());
        self.push_log_for(
            LogLevel::Info,
            format!("[kill] Kill requested for task {}", short_id(task_id)),
            None,
            child_session,
        );
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let tm = self.session_processor.agent_manager.get().cloned();
            let id = task_id.to_string();
            handle.spawn(async move {
                if let Some(tm) = tm {
                    if let Err(e) = tm.kill_task(&id).await {
                        tracing::warn!("failed to kill agent task {id}: {e}");
                    }
                }
            });
        }
    }

    /// Dispatch a suspend request for team member `agent_id` on the async
    /// runtime, never blocking the render loop (FR-040, FR-068).
    ///
    /// The request is logged immediately as an attributed panel line (the
    /// member session id when known, NFR-008); a failure logs a warn-level
    /// trace naming the teammate id and error and shows it on the status
    /// line as `[error] <reason>`; the row keeps its current status until
    /// the next event (spec error table).
    pub fn dispatch_suspend_teammate(&mut self, team_name: &str, agent_id: &str) {
        self.dispatch_suspend_teammate_scoped(team_name, None, agent_id);
    }

    /// Like [`Self::dispatch_suspend_teammate`], scoped to the team led by
    /// `leader_session_id`: a same-named team in another project has its own
    /// manager and is not touched.
    pub fn dispatch_suspend_teammate_in(
        &mut self,
        team_name: &str,
        leader_session_id: &str,
        agent_id: &str,
    ) {
        self.dispatch_suspend_teammate_scoped(team_name, Some(leader_session_id), agent_id);
    }

    /// [`Self::dispatch_suspend_teammate`] with an optional leader-session
    /// filter on the bound manager.
    fn dispatch_suspend_teammate_scoped(
        &mut self,
        team_name: &str,
        leader_session_id: Option<&str>,
        agent_id: &str,
    ) {
        self.log_teammate_action(team_name, agent_id, "[pause]", "suspend");
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let tm = self
                .session_processor
                .team_managers
                .get(team_name)
                .filter(|m| leader_session_id.is_none_or(|lead| m.lead_session_id == lead));
            let id = agent_id.to_string();
            let errors = Arc::clone(&self.row_action_errors);
            handle.spawn(async move {
                if let Some(tm) = tm {
                    if let Err(e) = tm.suspend_teammate(&id).await {
                        crate::agent_rows::report_error(
                            &errors,
                            format!("teammate {id} not paused: {e}"),
                        );
                    }
                }
            });
        }
    }

    /// Shut team member `agent_id` down at once and remove it from its
    /// team's roster, on the async runtime (the Sessions pane's Delete on a
    /// teammate row). The tasks it had claimed go back to `Pending` and
    /// unassigned so another member can take them. The request is logged
    /// like the other teammate dispatchers; a failure is shown on the status
    /// line as `[error] <reason>`.
    ///
    /// # Arguments
    ///
    /// * `team_name` - the member's team.
    /// * `agent_id` - the member.
    /// * `team_dir` - the team's directory, used when no manager is bound
    ///   for the team (after a restart): the roster is then edited on disk
    ///   directly, as nothing is running for the member.
    pub fn dispatch_remove_teammate(
        &mut self,
        team_name: &str,
        agent_id: &str,
        team_dir: Option<std::path::PathBuf>,
    ) {
        self.log_teammate_action(team_name, agent_id, "[del]", "removal");
        let active = self
            .session
            .active_team
            .as_ref()
            .is_some_and(|t| t.name == team_name);
        if active {
            self.session.team_members.retain(|m| m.agent_id != agent_id);
        }
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            // Use the bound manager only when its team directory is the one
            // this teammate's own team resolved to: a same-named team in
            // another project has a different manager and directory.
            let tm = self
                .session_processor
                .team_managers
                .get(team_name)
                .filter(|m| {
                    team_dir.as_deref().is_some_and(|dir| {
                        let a = std::fs::canonicalize(&m.team_dir)
                            .unwrap_or_else(|_| m.team_dir.clone());
                        let b = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
                        a == b
                    })
                });
            let id = agent_id.to_string();
            let errors = Arc::clone(&self.row_action_errors);
            handle.spawn(async move {
                let dir = match (&tm, team_dir) {
                    (Some(tm), _) => {
                        if let Err(e) = tm.shutdown_teammate(&id, false).await {
                            tracing::warn!("failed to shut down teammate {id}: {e}");
                        }
                        tm.team_dir.clone()
                    }
                    (None, Some(dir)) => dir,
                    (None, None) => {
                        crate::agent_rows::report_error(
                            &errors,
                            format!("teammate {id} not removed: its team was not found"),
                        );
                        return;
                    }
                };
                let removed = codemason_agent::team::TeamStore::update(&dir, |config| {
                    config.members.retain(|m| m.agent_id != id);
                    Ok(())
                });
                if let Err(e) = removed {
                    crate::agent_rows::report_error(
                        &errors,
                        format!("teammate {id} not removed from its team: {e}"),
                    );
                }
                let release = |list: &mut codemason_agent::team::TaskList| {
                    release_tasks_of(list, &id);
                };
                let released = match &tm {
                    Some(tm) => tm.apply_to_task_list(release).map(drop),
                    None => codemason_agent::team::TaskStore::open(&dir)
                        .and_then(|store| store.write_through(release))
                        .map(drop),
                };
                if let Err(e) = released {
                    crate::agent_rows::report_error(
                        &errors,
                        format!("tasks of teammate {id} not released: {e}"),
                    );
                }
            });
        }
    }

    /// Dispatch a resume request for team member `agent_id` on the async
    /// runtime, never blocking the render loop (FR-040, FR-068). The resume
    /// direction of the teammate `[stop]` control opens no confirmation
    /// dialog - it restores a subject the user already suspended - so this
    /// is the only entry the control needs for that direction. Attribution
    /// and failure logging match [`App::dispatch_suspend_teammate`].
    pub fn dispatch_resume_teammate(&mut self, team_name: &str, agent_id: &str) {
        self.dispatch_resume_teammate_scoped(team_name, None, agent_id);
    }

    /// Like [`Self::dispatch_resume_teammate`], scoped to the team led by
    /// `leader_session_id`: a same-named team in another project has its own
    /// manager and is not touched.
    pub fn dispatch_resume_teammate_in(
        &mut self,
        team_name: &str,
        leader_session_id: &str,
        agent_id: &str,
    ) {
        self.dispatch_resume_teammate_scoped(team_name, Some(leader_session_id), agent_id);
    }

    /// [`Self::dispatch_resume_teammate`] with an optional leader-session
    /// filter on the bound manager.
    fn dispatch_resume_teammate_scoped(
        &mut self,
        team_name: &str,
        leader_session_id: Option<&str>,
        agent_id: &str,
    ) {
        self.log_teammate_action(team_name, agent_id, "[play]", "resume");
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let tm = self
                .session_processor
                .team_managers
                .get(team_name)
                .filter(|m| leader_session_id.is_none_or(|lead| m.lead_session_id == lead));
            let id = agent_id.to_string();
            let errors = Arc::clone(&self.row_action_errors);
            handle.spawn(async move {
                if let Some(tm) = tm {
                    if let Err(e) = tm.resume_teammate(&id).await {
                        crate::agent_rows::report_error(
                            &errors,
                            format!("teammate {id} not resumed: {e}"),
                        );
                    }
                }
            });
        }
    }

    /// Emit the attributed request line shared by the teammate
    /// dispatchers (NFR-008): the line names the teammate id and the action,
    /// and is stamped with the member's session id when known so the log
    /// panel and the teammate's output view agree on ownership. The team name
    /// prefixes the message in the same `[<team>]` shape the lifecycle events
    /// use.
    fn log_teammate_action(&mut self, team_name: &str, agent_id: &str, icon: &str, verb: &str) {
        let session_id = self.team_member_session_id(team_name, agent_id);
        let team_prefix = format!("[{team_name}] ");
        self.push_log_for(
            LogLevel::Info,
            format!("{icon} {team_prefix}Teammate {agent_id} {verb} requested"),
            None,
            session_id,
        );
    }

    /// Open the output view for one team member, identified by team and agent.
    pub fn open_output_view_team_member(
        &mut self,
        team_name: String,
        agent_id: String,
        teammate_name: String,
        session_id: Option<String>,
    ) {
        self.session.selected_agent_session_id = session_id.clone();
        self.output_view = Some(OutputViewState {
            target: OutputViewTarget::TeamMember {
                team_name,
                agent_id,
                teammate_name,
                session_id,
            },
            scroll_offset: 0,
            max_scroll: 0,
            line_cache: OutputViewLineCache {
                wrapped_lines: Vec::new(),
                content_lines: Vec::new(),
                wrapped_count: 0,
                cache_width: 0,
                source_generation: 0,
            },
        });
    }

    /// Scroll the open output view by `delta` lines, clamped to its length.
    pub fn scroll_output_view_by(&mut self, delta: i16) {
        if let Some(ref mut view) = self.output_view {
            view.scroll_by(delta);
        }
    }

    /// Jump the output view to its first line.
    pub fn jump_output_view_start(&mut self) {
        if let Some(ref mut view) = self.output_view {
            view.jump_start();
        }
    }

    /// Jump the output view to its last line.
    pub fn jump_output_view_end(&mut self) {
        if let Some(ref mut view) = self.output_view {
            view.jump_end();
        }
    }

    /// Jump the research view to its first line.
    pub fn jump_research_view_start(&mut self) {
        if let Some(ref mut view) = self.research_view {
            view.jump_start();
        }
    }

    /// Jump the research view to its last line.
    pub fn jump_research_view_end(&mut self) {
        if let Some(ref mut view) = self.research_view {
            view.jump_end();
        }
    }

    /// Scroll the research view by `delta` lines, clamped to its length.
    pub fn scroll_research_view_by(&mut self, delta: i16) {
        if let Some(ref mut view) = self.research_view {
            view.scroll_by(delta);
        }
    }

    /// Scroll the memory view by `delta` lines, clamped to its length.
    pub fn scroll_memory_view_by(&mut self, delta: i16) {
        if let Some(ref mut view) = self.memory_view {
            view.scroll_by(delta);
        }
    }

    /// Jump the memory view to its first line.
    pub fn jump_memory_view_start(&mut self) {
        if let Some(ref mut view) = self.memory_view {
            view.jump_start();
        }
    }

    /// Jump the memory view to its last line.
    pub fn jump_memory_view_end(&mut self) {
        if let Some(ref mut view) = self.memory_view {
            view.jump_end();
        }
    }

    /// Open the research view for a topic, loading its markdown from `path`.
    pub fn open_research_view(&mut self, name: String, path: std::path::PathBuf, markdown: String) {
        let base_dir = path
            .parent()
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        self.research_view = Some(ResearchViewState {
            name,
            path,
            base_dir,
            markdown,
            scroll_offset: 0,
            max_scroll: 0,
            line_cache: crate::app::OutputViewLineCache {
                wrapped_lines: Vec::new(),
                content_lines: Vec::new(),
                wrapped_count: 0,
                cache_width: 0,
                source_generation: 0,
            },
            find: crate::app::ResearchViewFind::default(),
        });
    }

    /// Cycle teammate focus forward or backward (FR-046) across every team in
    /// pane order: `forward` moves to the next teammate (from no focus to the
    /// first), backward to the previous (from no focus to the last). Each
    /// landed focus opens that teammate's output view; moving past either end
    /// clears focus together with the output view. Exposed `pub` for the
    /// consolidated test target; not part of the crate's public API surface.
    #[doc(hidden)]
    pub fn cycle_focused_teammate(&mut self, forward: bool) {
        let ids: Vec<(String, String)> = self
            .team_sections()
            .into_iter()
            .flat_map(|section| {
                let team = section.name;
                section
                    .members
                    .into_iter()
                    .map(move |m| (team.clone(), m.agent_id))
            })
            .collect();
        if ids.is_empty() {
            self.session.focused_teammate = None;
            return;
        }
        let current_idx = self
            .session
            .focused_teammate
            .as_ref()
            .and_then(|f| ids.iter().position(|id| id == f));
        let next = match (current_idx, forward) {
            (None, true) => Some(0),
            (None, false) => Some(ids.len() - 1),
            (Some(i), true) => {
                if i + 1 >= ids.len() {
                    None
                } else {
                    Some(i + 1)
                }
            }
            (Some(i), false) => {
                if i == 0 {
                    None
                } else {
                    Some(i - 1)
                }
            }
        };
        match next {
            Some(idx) => {
                let (team_name, agent_id) = ids[idx].clone();
                self.focus_teammate_in(&team_name, &agent_id);
            }
            None => {
                self.session.focused_teammate = None;
                self.output_view = None;
                self.status = crate::status_text::TEAM_FOCUS_CLEARED.to_string();
            }
        }
    }

    /// Set teammate focus by agent id in the active team, opening the newly
    /// focused teammate's output view (FR-046). Exposed `pub` for the
    /// consolidated test target; not part of the crate's public API surface.
    #[doc(hidden)]
    pub fn focus_teammate_by_id(&mut self, agent_id: &str) {
        let team_name = self
            .session
            .active_team
            .as_ref()
            .map(|t| t.name.clone())
            .unwrap_or_default();
        self.focus_teammate_in(&team_name, agent_id);
    }

    /// Set teammate focus to `agent_id` of team `team_name`, opening that
    /// teammate's output view. An unknown teammate leaves focus unchanged.
    pub fn focus_teammate_in(&mut self, team_name: &str, agent_id: &str) {
        let Some(m) = self.team_member(team_name, agent_id) else {
            return;
        };
        self.session.focused_teammate = Some((team_name.to_string(), m.agent_id.clone()));
        self.open_output_view_team_member(
            team_name.to_string(),
            m.agent_id.clone(),
            m.name.clone(),
            m.session_id.clone(),
        );
        self.status = crate::status_text::team_focused(&m.name);
    }

    /// Drop the manager of `team_name` after it was closed, deleted or
    /// cleaned up: its manager is unbound, any other stale manager is pruned,
    /// and the pane stays shown while another team is still listed. With none
    /// left the Teams popup hides too (FR-053), so a removed team cannot keep
    /// a window open showing a lead row with no team.
    pub(crate) fn drop_team_from_pane(&mut self, team_name: &str) {
        self.drop_team_from_pane_in(team_name, None);
    }

    /// [`Self::drop_team_from_pane`] for a team that lived in `team_dir`.
    ///
    /// Managers are registered by team name, and a name is unique per project
    /// rather than per machine, so two projects can each have an `alpha`.
    /// Removing one of them must not unbind - and so stop - the other's
    /// manager: with `team_dir` given, only a manager whose own `team_dir` is
    /// that folder is dropped. `None` keeps the by-name behaviour, for a caller
    /// acting on its own session's team (which has no folder to name).
    ///
    /// # Arguments
    ///
    /// * `team_name` - the team whose manager is dropped.
    /// * `team_dir` - the team's folder, when it has one.
    pub(crate) fn drop_team_from_pane_in(&mut self, team_name: &str, team_dir: Option<&Path>) {
        self.drop_team_from_pane_if(team_name, |manager| {
            team_dir.is_none_or(|dir| {
                codemason_agent::project::worktree::comparable_path(&manager.team_dir)
                    == codemason_agent::project::worktree::comparable_path(dir)
            })
        });
    }

    /// [`Self::drop_team_from_pane`] if the manager bound for `team_name` is the
    /// one that is meant.
    fn drop_team_from_pane_if(
        &mut self,
        team_name: &str,
        meant: impl Fn(&codemason_agent::team::TeamManager) -> bool,
    ) {
        let managers = &self.session_processor.team_managers;
        if let Some(manager) = managers.get(team_name)
            && meant(&manager)
        {
            managers.remove_if(&manager);
        }
        managers.prune_stale();
        let teams_remain = self.session.active_team.is_some() || !managers.all().is_empty();
        self.show_teams = teams_remain;
    }

    /// Whether `team_name` is the team the session's member list mirrors, or
    /// no team is active yet (so the first team observed becomes the view).
    pub(crate) fn is_active_or_unset_team(&self, team_name: &str) -> bool {
        self.session
            .active_team
            .as_ref()
            .is_none_or(|t| t.name == team_name)
    }

    /// Every team the app tracks, sorted by name: one section per
    /// bound `TeamManager`, plus the session's active team when it has none
    /// yet. The active team's members come from the session's live list,
    /// every other team's from its store.
    pub fn team_sections(&self) -> Vec<TeamSection> {
        let active = self.session.active_team.as_ref().map(|t| t.name.as_str());
        let mut sections: Vec<TeamSection> = self
            .session_processor
            .team_managers
            .all()
            .into_iter()
            .map(|manager| {
                let members = if active == Some(manager.team_name.as_str()) {
                    self.session.team_members.clone()
                } else {
                    TeamStore::load(&manager.team_dir)
                        .map(|store| store.config.members)
                        .unwrap_or_default()
                };
                TeamSection {
                    name: manager.team_name.clone(),
                    lead_session_id: manager.lead_session_id.clone(),
                    members,
                }
            })
            .collect();
        if let Some(team) = self.session.active_team.as_ref()
            && !sections.iter().any(|s| s.name == team.name)
        {
            sections.push(TeamSection {
                name: team.name.clone(),
                lead_session_id: self.session.session_id.clone().unwrap_or_default(),
                members: self.session.team_members.clone(),
            });
            sections.sort_by(|a, b| a.name.cmp(&b.name));
        } else if self.session.active_team.is_none() && !self.session.team_members.is_empty() {
            // Members hydrated before any team became active still show,
            // under a nameless section (the pane titles it `team`).
            sections.insert(
                0,
                TeamSection {
                    name: String::new(),
                    lead_session_id: self.session.session_id.clone().unwrap_or_default(),
                    members: self.session.team_members.clone(),
                },
            );
        }
        sections
    }

    /// The member `agent_id` of team `team_name`, if the team lists it.
    pub fn team_member(&self, team_name: &str, agent_id: &str) -> Option<TeamMember> {
        self.team_sections()
            .into_iter()
            .find(|s| s.name == team_name)
            .and_then(|s| s.members.into_iter().find(|m| m.agent_id == agent_id))
    }

    /// The session id of member `agent_id` of team `team_name`, if known.
    pub fn team_member_session_id(&self, team_name: &str, agent_id: &str) -> Option<String> {
        self.team_member(team_name, agent_id)
            .and_then(|m| m.session_id)
    }

    /// Move the teammate focus to the member named `name`.
    pub fn focus_teammate_by_name(&mut self, name: &str) -> Result<(), String> {
        let lower = name.to_lowercase();
        let matches: Vec<_> = self
            .session
            .team_members
            .iter()
            .filter(|m| {
                m.name.to_lowercase().contains(&lower) || m.agent_id.to_lowercase().contains(&lower)
            })
            .cloned()
            .collect();
        match matches.len() {
            0 => Err(crate::status_text::no_teammate_matching(name)),
            1 => {
                let agent_id = matches[0].agent_id.clone();
                self.focus_teammate_by_id(&agent_id);
                Ok(())
            }
            _ => {
                let names: Vec<_> = matches.iter().map(|m| m.name.as_str()).collect();
                Err(crate::status_text::ambiguous_teammate(&names))
            }
        }
    }

    /// Route a message into a teammate's mailbox (FR-058) - the arm behind
    /// the focused-teammate Enter path. Exposed `pub` for the consolidated
    /// test target; not part of the crate's public API surface.
    #[doc(hidden)]
    pub fn send_teammate_message(&mut self, team_name: &str, teammate_name: &str, text: &str) {
        let member = self
            .session
            .team_members
            .iter()
            .find(|m| m.name == teammate_name)
            .cloned();
        let working_dir = self.cwd_path.clone();
        match (self.session.active_team.as_ref(), member) {
            (Some(_team), Some(member)) => match TeamStore::load_by_name(team_name, &working_dir) {
                Ok(store) => match Mailbox::open(&store.dir, &member.agent_id) {
                    Ok(mb) => {
                        let msg = MailboxMessage::new(
                            "lead",
                            &member.agent_id,
                            MessageType::Message,
                            text,
                        )
                        // SEC-codemason-team-003: a lead-origin message must
                        // carry the lead session id to pass Mailbox::push
                        // validation (the TUI is the authenticated lead).
                        .with_sender_session(&self.session.session_id.clone().unwrap_or_default());
                        match mb.push(msg) {
                            Ok(_) => {
                                self.push_log_no_agent(
                                    LogLevel::Info,
                                    format!("[msg] lead -> {teammate_name}: {text}"),
                                );
                                self.status = crate::status_text::message_sent(teammate_name);
                            }
                            Err(e) => {
                                self.status = crate::status_text::message_send_failed(&e);
                            }
                        }
                    }
                    Err(e) => {
                        self.status = format!("Failed to open mailbox: {e}");
                    }
                },
                Err(e) => {
                    self.status = crate::status_text::team_load_failed(e);
                }
            },
            (None, _) => {
                self.status = crate::status_text::NO_ACTIVE_TEAM.to_string();
            }
            (Some(_), None) => {
                self.status = crate::status_text::teammate_not_found(teammate_name);
            }
        }
    }

    /// Report whether `session_id` is the session this app is currently driving.
    pub fn is_current_session(&self, session_id: &str) -> bool {
        self.session.session_id.as_deref() == Some(session_id)
    }

    /// Returns `true` when the session belongs to a tracked sub-agent task or
    /// team member rendered in the Agents / Teams panels.
    ///
    /// Used to mirror tool-call activity for those sessions into the shared
    /// log so the panels' step count (one per `ToolCallStart`) is auditable.
    pub fn is_tracked_agent_session(&self, session_id: &str) -> bool {
        self.active_tasks
            .iter()
            .any(|t| t.child_session_id == session_id)
            || self
                .session
                .team_members
                .iter()
                .any(|m| m.session_id.as_deref() == Some(session_id))
    }

    /// Returns the display tag used to attribute log lines to a tracked
    /// sub-agent task or team member, if any.
    ///
    /// Team members take precedence over sub-agent tasks when a session is
    /// registered in both (teammates also appear as sub-agent tasks).
    pub fn agent_log_tag(&self, session_id: &str) -> Option<String> {
        if let Some(member) = self
            .session
            .team_members
            .iter()
            .find(|m| m.session_id.as_deref() == Some(session_id))
        {
            return Some(member.name.clone());
        }
        self.active_tasks
            .iter()
            .find(|t| t.child_session_id == session_id)
            .map(|t| t.id.clone())
    }

    /// Build the `(agent_tag, agent_prefix, log_session_id)` triple used by
    /// every per-session log line that needs to attribute activity to a
    /// tracked sub-agent/teammate. Primary-session events get `agent_tag =
    /// None` and an empty prefix; tracked events get a `[name] ` prefix
    /// and the child session id so the per-agent output view picks them up.
    fn tracked_log_context(
        &self,
        session_id: &str,
        is_primary: bool,
    ) -> (Option<String>, String, Option<String>) {
        let agent_tag = if is_primary {
            None
        } else {
            self.agent_log_tag(session_id)
        };
        let agent_prefix = agent_tag
            .as_ref()
            .map(|tag| format!("[{tag}] "))
            .unwrap_or_default();
        let log_session_id = if is_primary {
            None
        } else {
            Some(session_id.to_string())
        };
        (agent_tag, agent_prefix, log_session_id)
    }

    /// Returns `true` for the primary session or any session that is a
    /// known descendant (sub-agent spawned by this TUI's agent tree).
    /// This lets nested sub-agents show up in the Agents panel even when
    /// the intermediate parent has already completed and been removed from
    /// `active_tasks`. A workflow run belongs to the session that shows it, so
    /// the agents of its steps are listed there.
    pub fn is_current_or_descendant_session(&self, session_id: &str) -> bool {
        if self.session.session_id.as_deref() == Some(session_id) {
            return true;
        }
        let run = self.workflow_runs.get(session_id);
        if run.is_some_and(|run| {
            self.is_current_session(self.workflow_viewer(session_id, &run.starter))
        }) {
            return true;
        }
        self.active_tasks
            .iter()
            .any(|t| t.child_session_id == session_id || t.parent_session_id == session_id)
    }

    /// Fold one `/research deck` stage report into the run's progress message
    /// (spec `diffdeck` FR-031).
    ///
    /// The tracker is found (or created) by research item name, so a report that
    /// arrives before the handler seeded the tracker - a run started from another
    /// surface in the same session - still lands on the right message. The run's
    /// card names the stage in flight and its unit count, so a slow enrichment or
    /// export is visible there, and the status line is left alone as it is for
    /// every research run.
    pub fn apply_deck_progress(&mut self, decoded: crate::deck_progress::DecodedDeckProgress) {
        use codemason_research::deck_progress::DeckStepStatus;

        let owner = self.session.session_id.clone();
        let mut tracker = self
            .research_progress
            .iter_mut()
            .find(|p| p.name == decoded.name && p.deck.is_some() && p.session_id == owner)
            .and_then(|p| p.deck.take())
            .unwrap_or_else(crate::deck_progress::DeckTracker::new);
        tracker.apply(&decoded.event());
        if decoded.stage == codemason_research::deck_progress::DeckStage::Export
            && decoded.status == DeckStepStatus::Done
        {
            tracker.finish();
        }

        let name = decoded.name.clone();
        self.push_log_no_agent(
            LogLevel::Info,
            format!(
                "research: deck {} - {} {}",
                decoded.stage.label(),
                decoded.status.as_str(),
                crate::app::helpers::sanitize_for_display(&decoded.detail)
            ),
        );

        // Store the tracker back on the run so the next report extends the same
        // stage list instead of starting over, creating the run's entry on
        // demand when the report arrived before the slash handler seeded one.
        match self
            .research_progress
            .iter_mut()
            .find(|p| p.name == name && p.session_id == owner)
        {
            Some(progress) => progress.deck = Some(tracker),
            None => {
                let mut progress =
                    crate::research_progress::ResearchProgress::new(name.clone(), name.clone());
                progress.deck = Some(tracker);
                self.own_research_progress(&mut progress);
                self.research_progress.push(progress);
            }
        }
        self.refresh_research_progress_message(&name);
        // After the refresh, so a run that just ended has its final card saved.
        self.prune_finished_research_progress();
    }

    /// Start tracking a new research run and render its progress message.
    ///
    /// Progress events and message refreshes look a run up by name, so a
    /// second run under a name already tracked (`/research update` after a
    /// `create`, a `deck` after either) would otherwise extend the earlier
    /// run's tracker and overwrite its message. The earlier tracker is
    /// dropped and its message is retired - its header is marked as an
    /// earlier run so it stays visible but is never matched again - before
    /// the new tracker is added.
    pub fn begin_research_progress(
        &mut self,
        mut progress: crate::research_progress::ResearchProgress,
    ) {
        let name = progress.name.clone();
        self.own_research_progress(&mut progress);
        // Only this session's run of the name is retired: another session's
        // run under the same name keeps its card.
        let owner = progress.session_id.clone();
        if self
            .research_progress
            .iter()
            .any(|p| p.name == name && p.session_id == owner)
        {
            self.research_progress
                .retain(|p| !(p.name == name && p.session_id == owner));
            let header_line = research_progress_header_line(&name);
            let retired = format!("{header_line} (earlier run)");
            let mut dirty: Vec<usize> = Vec::new();
            for (i, msg) in self.session.messages.iter_mut().enumerate() {
                if msg.role != Role::Assistant {
                    continue;
                }
                if let Some(MessagePart::Text { text }) = msg.parts.first_mut()
                    && text.lines().next() == Some(header_line.as_str())
                {
                    text.replace_range(..header_line.len(), &retired);
                    msg.touch();
                    dirty.push(i);
                }
            }
            for i in dirty {
                self.mark_message_dirty(i);
            }
        }
        self.research_progress.push(progress);
        self.prune_finished_research_progress();
        self.refresh_research_progress_message(&name);
    }

    /// Drop the oldest finished trackers beyond
    /// [`MAX_FINISHED_RESEARCH_TRACKERS`] (R-23).
    ///
    /// Trackers were only ever replaced by a run of the same name, so a long
    /// session kept one for every run it made. A finished run's message keeps
    /// its log, which its card falls back to once the tracker is gone; running
    /// trackers are never dropped. The list is in start order, so the first
    /// finished entries are the oldest. Called when a run starts and after
    /// every progress update, so runs that end together are pruned too.
    fn prune_finished_research_progress(&mut self) {
        // `is_running` and not `done`: a deck run that completes only sets its
        // deck tracker's `finished`.
        let finished = self
            .research_progress
            .iter()
            .filter(|p| !p.is_running())
            .count();
        let mut excess = finished.saturating_sub(MAX_FINISHED_RESEARCH_TRACKERS);
        self.research_progress.retain(|p| {
            if excess > 0 && !p.is_running() {
                excess -= 1;
                return false;
            }
            true
        });
    }

    /// Stamp `progress` with the session that owns it.
    ///
    /// The tracker list is app-wide while a progress message belongs to one
    /// session's transcript, so the session a run belongs to is recorded on the
    /// tracker: a transcript then resolves its message against the tracker by
    /// name *and* session, and a same-named run in another session leaves the
    /// message's own log to draw.
    fn own_research_progress(&self, progress: &mut crate::research_progress::ResearchProgress) {
        progress.session_id = self.session.session_id.clone();
        progress.research_root = Some(self.cwd_path.join("research"));
    }

    /// Refresh the run's message unless the update only moved a counter and
    /// the message was rewritten under 250 ms ago (R-24).
    ///
    /// A gather reports every page and file; rewriting the whole message for
    /// each one re-rendered it hundreds of times a second. A new or changed
    /// log line and the run's end always refresh, so the message never
    /// stops short of where the run is.
    fn refresh_research_progress_throttled(&mut self, name: &str) {
        let owner = self.session.session_id.clone();
        let mut due = true;
        if let Some(p) = self
            .research_progress
            .iter_mut()
            .find(|p| p.name == name && p.session_id == owner)
        {
            due = !p.is_running()
                || p.last_refresh_log != Some(p.log_shape())
                || p.last_refresh
                    .is_none_or(|at| at.elapsed() >= RESEARCH_REFRESH_INTERVAL);
            // A held-back update is written by the next event or, if none
            // comes in time, by housekeeping (`flush_research_progress`).
            p.refresh_pending = !due;
        }
        if due {
            self.refresh_research_progress_message(name);
        }
    }

    /// Write every run's held-back progress update whose throttle interval
    /// has passed (R-24).
    ///
    /// Called from housekeeping, so an update that arrived just after a
    /// rewrite reaches the transcript even when the run's next event is
    /// seconds away.
    pub fn flush_research_progress(&mut self) {
        let owner = self.session.session_id.clone();
        let due: Vec<String> = self
            .research_progress
            .iter()
            .filter(|p| {
                p.refresh_pending
                    && p.session_id == owner
                    && p.last_refresh
                        .is_none_or(|at| at.elapsed() >= RESEARCH_REFRESH_INTERVAL)
            })
            .map(|p| p.name.clone())
            .collect();
        for name in due {
            self.refresh_research_progress_message(&name);
        }
    }

    /// Refresh the research progress message shown for topic `name`.
    pub fn refresh_research_progress_message(&mut self, name: &str) {
        // The message is written into the focused session's transcript, so
        // only that session's run of the name is rendered there.
        let owner = self.session.session_id.clone();
        let Some(tracker) = self
            .research_progress
            .iter_mut()
            .find(|p| p.name == name && p.session_id == owner)
        else {
            return;
        };
        tracker.last_refresh = Some(std::time::Instant::now());
        tracker.refresh_pending = false;
        tracker.last_refresh_log = Some(tracker.log_shape());
        tracker.message_refreshes += 1;
        let cached_index = tracker.message_index;
        // Rendered from a borrow: the tracker is not cloned per update.
        let card = tracker.render_card();
        let rendered = self.prepare_transcript_text(&card);
        // Must match the first line emitted by `ResearchProgress::render`
        // ("[research] Research Progress - `{name}`") so the existing
        // message is replaced in place instead of duplicating per event.
        const HEADER: &str = RESEARCH_PROGRESS_HEADER;
        // Each research run gets its own message in the window, tagged with
        // the run name so older runs stay visible alongside the latest one.
        // We look for an existing assistant message whose first text part
        // starts with the header AND carries this run's name on its first
        // line, replacing it in place; otherwise we insert a new message.
        let header_line = research_progress_header_line(name);
        let is_run_message = |msg: &Message| {
            msg.role == Role::Assistant
                && matches!(
                    msg.parts.first(),
                    Some(MessagePart::Text { text })
                        if text.starts_with(HEADER)
                            && text.lines().next() == Some(header_line.as_str())
                )
        };
        // The cached position is checked before use: trimming and inserts
        // move messages, and a scan finds the message again.
        let index = cached_index
            .filter(|&i| self.session.messages.get(i).is_some_and(is_run_message))
            .or_else(|| self.session.messages.iter().position(&is_run_message));

        if let Some(i) = index {
            if let Some(msg) = self.session.messages.get_mut(i)
                && let Some(MessagePart::Text { text }) = msg.parts.first_mut()
            {
                *text = rendered;
                msg.touch();
            }
            self.mark_message_dirty(i);
            self.cache_research_message_index(name, &owner, Some(i));
            // Text arriving next (a result block, another run's output,
            // streamed agent text) must not be appended into this
            // message: the next refresh replaces its text wholesale and
            // would erase it.
            if i + 1 == self.session.messages.len() {
                self.session.force_new_message = true;
            }
            return;
        }

        if let Some(ref sid) = self.session.session_id {
            self.session.messages.push(Message::new(
                sid.clone(),
                Role::Assistant,
                vec![MessagePart::Text { text: rendered }],
            ));
            // See above: keep later text out of the progress message.
            self.session.force_new_message = true;
            self.trim_messages_if_needed();
        }
    }

    /// Remember where run `name`'s message is, for the next refresh.
    fn cache_research_message_index(
        &mut self,
        name: &str,
        owner: &Option<String>,
        index: Option<usize>,
    ) {
        if let Some(tracker) = self
            .research_progress
            .iter_mut()
            .find(|p| p.name == name && &p.session_id == owner)
        {
            tracker.message_index = index;
        }
    }

    /// Append assistant streaming text to the chat log, reusing the last
    /// assistant message when possible (and starting a new Text part after a
    /// tool call so ordering is preserved).
    pub fn append_assistant_text(&mut self, text: &str) {
        let rendered = self.prepare_transcript_text(text);
        if !self.session.force_new_message {
            if let Some(last) = self.session.messages.last_mut()
                && last.role == Role::Assistant
            {
                // Only append to the last part if it is a Text part;
                // otherwise start a new Text part so text after tool calls
                // appears in the correct position.
                if let Some(MessagePart::Text { text: t }) = last.parts.last_mut() {
                    t.push_str(&rendered);
                } else {
                    last.parts.push(MessagePart::Text {
                        text: rendered.clone(),
                    });
                }
                last.touch();
                // PERF-043: only this (last) group's cache is stale.
                let idx = self.session.messages.len() - 1;
                self.mark_message_dirty(idx);
                return;
            }
        }
        self.session.force_new_message = false;
        // Create new assistant message
        if let Some(ref sid) = self.session.session_id {
            let msg = Message::new(
                sid,
                Role::Assistant,
                vec![MessagePart::Text { text: rendered }],
            );
            self.session.messages.push(msg);
            // T-010/FR-013: message count changed; refresh the Context panel.
            self.schedule_context_snapshot_refresh();
        }
    }

    /// Append one finished report as a message of its own, with a break on
    /// both sides of it.
    ///
    /// This is the presentation contract [`Event::ReportBlock`] carries, the
    /// same one [`Self::on_agent_notice`] gives a notice: text that arrives
    /// while the report was being built is closed off before it, so it cannot
    /// run into the report, and the report is closed off after it, so later
    /// text - a running turn's next delta, or a second report - starts a
    /// message of its own instead of continuing the table.
    ///
    /// # Arguments
    ///
    /// * `text` - the report's rendered text.
    pub(super) fn on_report_block(&mut self, text: &str) {
        self.session.force_new_message = true;
        self.append_assistant_text(text);
        self.session.force_new_message = true;
    }

    /// Append streamed reasoning text to the current assistant message.
    pub fn append_reasoning_text(&mut self, text: &str) {
        if let Some(last) = self.session.messages.last_mut()
            && last.role == Role::Assistant
        {
            if let Some(MessagePart::Reasoning { text: t, .. }) = last.parts.last_mut() {
                t.push_str(text);
            } else {
                last.parts.push(MessagePart::Reasoning {
                    text: text.to_string(),
                    signature: None,
                });
            }
            last.touch();
            let idx = self.session.messages.len() - 1;
            self.mark_message_dirty(idx);
            return;
        }
        if let Some(ref sid) = self.session.session_id {
            let msg = Message::new(
                sid,
                Role::Assistant,
                vec![MessagePart::Reasoning {
                    text: text.to_string(),
                    signature: None,
                }],
            );
            self.session.messages.push(msg);
            self.trim_messages_if_needed();
            // T-010/FR-013: message count changed; refresh the Context panel.
            self.schedule_context_snapshot_refresh();
        }
    }

    /// Record a tool call, identified by `call_id`, in the transcript.
    pub fn add_tool_call_part(&mut self, tool: &str, call_id: &str) {
        use codemason_agent::message::{ToolCallState, ToolCallStatus};

        if let Some(last) = self.session.messages.last_mut()
            && last.role == Role::Assistant
        {
            last.parts.push(MessagePart::ToolCall {
                tool: tool.to_string(),
                call_id: call_id.to_string(),
                state: Box::new(ToolCallState {
                    status: ToolCallStatus::Running,
                    input: serde_json::Value::Null,
                    output: None,
                    error: None,
                    duration_ms: None,
                }),
            });
            last.touch();
            let idx = self.session.messages.len() - 1;
            self.mark_message_dirty(idx);
            return;
        }
        if let Some(ref sid) = self.session.session_id {
            let msg = Message::new(
                sid,
                Role::Assistant,
                vec![MessagePart::ToolCall {
                    tool: tool.to_string(),
                    call_id: call_id.to_string(),
                    state: Box::new(ToolCallState {
                        status: ToolCallStatus::Running,
                        input: serde_json::Value::Null,
                        output: None,
                        error: None,
                        duration_ms: None,
                    }),
                }],
            );
            self.session.messages.push(msg);
            self.trim_messages_if_needed();
            // T-010/FR-013: message count changed; refresh the Context panel.
            self.schedule_context_snapshot_refresh();
        }
    }

    /// Update the status of the tool call identified by `call_id`.
    pub fn update_tool_call_status(
        &mut self,
        call_id: &str,
        success: bool,
        error: Option<&str>,
        duration_ms: u64,
    ) {
        use codemason_agent::message::ToolCallStatus;

        for idx in (0..self.session.messages.len()).rev() {
            let found = {
                let msg = &mut self.session.messages[idx];
                let mut found = false;
                for part in msg.parts.iter_mut() {
                    if let MessagePart::ToolCall {
                        call_id: cid,
                        state,
                        ..
                    } = part
                        && cid == call_id
                    {
                        state.status = if success {
                            ToolCallStatus::Completed
                        } else {
                            ToolCallStatus::Error
                        };
                        if let Some(err) = error {
                            state.error = Some(err.to_string());
                        }
                        state.duration_ms = Some(duration_ms);
                        found = true;
                        break;
                    }
                }
                found
            };
            if found {
                self.session.messages[idx].touch();
                self.mark_message_dirty(idx);
                return;
            }
        }
    }

    /// Replace or set the arguments of the tool call identified by `call_id`.
    pub fn update_tool_call_input(&mut self, call_id: &str, args_json: &str) -> bool {
        // FR-007: the shared decoder, so the part shows the argument object the
        // tool will receive - the double-encoded string form included - and an
        // empty/whitespace payload is `{}` rather than "no input".
        if let Ok(input) = codemason_types::tool_args::decode_tool_arguments(args_json) {
            for idx in (0..self.session.messages.len()).rev() {
                // `applied` tracks whether the input was actually written
                // (the part may already carry populated args).
                let (found, applied) = {
                    let msg = &mut self.session.messages[idx];
                    let mut found = false;
                    let mut applied = false;
                    for part in msg.parts.iter_mut() {
                        if let MessagePart::ToolCall {
                            call_id: cid,
                            state,
                            ..
                        } = part
                            && cid == call_id
                        {
                            // Never overwrite an input that was already populated
                            // (e.g. by the per-call ToolCallArgs event). A later
                            // ToolCallBatch fallback carrying the same args would
                            // otherwise clobber it - and batch entries built by
                            // older code paths may carry a placeholder `{}`.
                            if state.input.is_null() {
                                state.input = input.clone();
                                applied = true;
                            }
                            found = true;
                            break;
                        }
                    }
                    (found, applied)
                };
                if found {
                    if applied {
                        self.session.messages[idx].touch();
                        self.mark_message_dirty(idx);
                    }
                    return true;
                }
            }
        }
        false
    }

    /// Report whether a tool call with `call_id` is present in the transcript.
    pub fn find_tool_call_part(&self, call_id: &str) -> bool {
        for msg in self.session.messages.iter().rev() {
            for part in &msg.parts {
                if let MessagePart::ToolCall { call_id: cid, .. } = part
                    && cid == call_id
                {
                    return true;
                }
            }
        }
        false
    }

    /// Applies tool-call args held in `pending_tool_args` to an existing
    /// ToolCall part whose `state.input` has not been populated yet.
    ///
    /// This is the safety net for the case where the Args event was processed
    /// *before* the Start event but neither the Start-end pending application
    /// nor the `ToolCallBatch` fallback fired (e.g. `handle_event` calls with
    /// the event variant extracted, or the batch itself was lost). Without
    /// this drain, the part would render with an empty input summary even
    /// though the args were received and logged correctly.
    pub fn drain_pending_tool_args(&mut self) {
        if self.pending_tool_args.is_empty() {
            return;
        }
        let call_ids: Vec<String> = self.pending_tool_args.keys().cloned().collect();
        for call_id in call_ids {
            let mut applied = false;
            for idx in (0..self.session.messages.len()).rev() {
                let did_apply = {
                    let msg = &mut self.session.messages[idx];
                    let mut did_apply = false;
                    for part in msg.parts.iter_mut() {
                        if let MessagePart::ToolCall {
                            call_id: cid,
                            state,
                            ..
                        } = part
                            && cid == &call_id
                        {
                            if state.input.is_null() {
                                let Some(args_json) = self.pending_tool_args.get(&call_id).cloned()
                                else {
                                    break;
                                };
                                // FR-007: one decode rule for the buffer too.
                                if let Ok(input) =
                                    codemason_types::tool_args::decode_tool_arguments(&args_json)
                                {
                                    state.input = input;
                                    did_apply = true;
                                }
                            }
                            applied = true;
                            break;
                        }
                    }
                    did_apply
                };
                if did_apply {
                    self.session.messages[idx].touch();
                    self.mark_message_dirty(idx);
                }
                if applied {
                    self.pending_tool_args.remove(&call_id);
                    break;
                }
            }
        }
    }

    /// Set the output of the tool call identified by `call_id`.
    pub fn update_tool_call_output(
        &mut self,
        call_id: &str,
        content_line_count: usize,
        metadata: Option<&serde_json::Value>,
    ) {
        let mut value = serde_json::json!({ "line_count": content_line_count });
        // Merge tool metadata fields into the output for the TUI
        if let Some(meta) = metadata {
            if let Some(obj) = meta.as_object() {
                for (k, v) in obj {
                    value[k] = v.clone();
                }
            }
        }
        for idx in (0..self.session.messages.len()).rev() {
            let found = {
                let msg = &mut self.session.messages[idx];
                let mut found = false;
                for part in msg.parts.iter_mut() {
                    if let MessagePart::ToolCall {
                        call_id: cid,
                        state,
                        ..
                    } = part
                        && cid == call_id
                    {
                        state.output = Some(value.clone());
                        found = true;
                        break;
                    }
                }
                found
            };
            if found {
                self.session.messages[idx].touch();
                self.mark_message_dirty(idx);
                return;
            }
        }
    }

    /// If autopilot is enabled and a continue message is pending, dispatch it
    /// as the next user turn. Clears the pending continue when the agent is
    /// busy, when autopilot is disabled, or when the task was already marked
    /// as completed by the agent (TaskCompleted consumed before or after us).
    /// It waits while the prompt that a failed compaction gave back is in the
    /// input, and leaves what is in the input there. A message that was pending
    /// when the `/spec impl` run of the session paused is dropped: only a
    /// prompt of the user takes that run up again.
    pub fn poll_autopilot_continue(&mut self) {
        if self.session.autopilot_continued_this_wake {
            return;
        }
        if self.session.last_task_completed_at.is_some() {
            self.session.autopilot_pending_continue = None;
            self.session.autopilot_enabled = false;
            self.session.autopilot_started_at = None;
            self.status = "task complete".to_string();
            self.push_log_no_agent(
                LogLevel::Info,
                "autopilot stopped: task complete (suppressed continuation)".to_string(),
            );
            return;
        }
        // A turn that was dispatched has set `cancel_flag` before it starts.
        if !self.session.autopilot_enabled
            || self.session.is_processing
            || self.session.cancel_flag.is_some()
            || spec_is_paused(&self.session)
        {
            self.session.autopilot_pending_continue = None;
            return;
        }
        if self.session.returned_prompt_waits() {
            return;
        }
        if let Some(text) = self.session.autopilot_pending_continue.take() {
            self.session.autopilot_continued_this_wake = true;
            // The input can still hold the prompt that a failed compaction gave
            // back, when the person let the queue go first.
            let input = std::mem::take(&mut self.session.input);
            let cursor = self.session.input_cursor;
            let anchor = self.session.kb_select_anchor;
            self.without_workflow_decisions(|app| app.dispatch_user_message(text, vec![]));
            self.session.input = input;
            self.session.input_cursor = cursor;
            self.session.kb_select_anchor = anchor;
        }
    }

    /// Dispatch a spec implementation task for the spec named by the arguments.
    pub fn dispatch_spec_impl_task(
        &mut self,
        prompt: String,
        spec_id: &str,
        rank: usize,
        last: usize,
        total: usize,
    ) {
        let session_id = self.session.session_id.clone().unwrap_or_default();
        self.session.spec_pause = SpecPause::None;

        // Use the coder agent for implementation.
        let mut agent = self.session.agent_info.clone();
        self.apply_selected_model_and_thinking(&mut agent);

        let msg = Message::user_text(&session_id, &prompt);
        self.session.messages.push(msg);
        self.trim_messages_if_needed();

        let processor = self.session_processor.clone();
        let flag = Arc::new(AtomicBool::new(false));
        self.session.cancel_flag = Some(flag.clone());
        self.session.is_processing = true;
        self.status = if last > rank {
            crate::status_text::spec_implementing_parallel(&spec_id, rank, last, total)
        } else {
            crate::status_text::spec_implementing(&spec_id, rank, total)
        };

        // Exactly one error: a second one would end the turn that the queue has
        // started after the first.
        tokio::spawn(crate::app::command_turn::run_command_turn(
            processor,
            self.event_bus.clone(),
            session_id,
            prompt,
            agent,
            flag,
            "spec implementation",
        ));
    }

    /// Say in the transcript that the spec run waits at its task, and `why`: the
    /// turn failed or was cut off. The line names the tasks of the group that the
    /// agent has not marked as completed. It takes the place of the one that the
    /// error of the same turn has left, if any.
    async fn report_paused_spec_impl(&mut self, why: &str) {
        use codemason_specs::spec::{SpecId, TaskStatus};

        let Some(state) = self.session.spec_impl_state.as_ref() else {
            return;
        };
        let first = state.current_rank.saturating_sub(1);
        let group = state.runner.group_len(state.current_rank).max(1);
        let mgr = codemason_specs::SpecManager::new(&state.specs_root);
        // A spec that cannot be read says nothing about its tasks: they count as
        // open here, and the next good turn reports the failure and ends the run.
        let tasks = match SpecId::new(&state.spec_id) {
            Some(id) => mgr
                .read_spec(&id)
                .await
                .map_or_else(|_| vec![], |s| s.tasks),
            None => vec![],
        };
        let is = |id: &str, status| tasks.iter().any(|t| t.id == id && t.status == status);
        let ids = state.task_ids.iter().skip(first).take(group);
        let open: Vec<&str> = ids
            .map(String::as_str)
            .filter(|id| !is(id, TaskStatus::Completed))
            .collect();
        let paused = crate::status_text::spec_run_paused(&open);
        // The driver ends the run at a blocked task.
        let next = match open.iter().find(|id| is(id, TaskStatus::Blocked)) {
            Some(id) => crate::status_text::spec_run_stops_at(id),
            None => crate::status_text::SPEC_RUN_GOES_ON.to_string(),
        };
        self.write_spec_pause_line(&format!("{paused}{why}. {next}"));
    }

    /// Writes `text` as the line of the paused spec run: over the one that the
    /// error of this turn has left, where that still is in the transcript, or else
    /// as a message of its own. The end of the turn can follow its error, and only
    /// that end says for sure how the turn went.
    fn write_spec_pause_line(&mut self, text: &str) {
        let text = format!("From: /spec impl\n\n{text}");
        let id = self.session.spec_pause_line.as_ref();
        let old = id.and_then(|id| self.session.messages.iter().rposition(|m| m.id == *id));
        if let Some(at) = old {
            let text = self.prepare_transcript_text(&text);
            let line = &mut self.session.messages[at];
            line.parts = vec![MessagePart::Text { text }];
            line.touch();
            self.mark_message_dirty(at);
        } else {
            self.on_report_block(&text);
            self.session.spec_pause_line = self.session.messages.last().map(|m| m.id.clone());
        }
    }

    /// Advance the running spec implementation to its next task, or send the
    /// open one again if the run was paused since it was sent.
    pub fn advance_spec_impl(&mut self) {
        use codemason_specs::SpecManager;

        let Some(mut state) = self.session.spec_impl_state.clone() else {
            return;
        };
        let rt = tokio::runtime::Handle::current();
        let mgr = SpecManager::new(&state.specs_root);
        let sid = match codemason_specs::spec::SpecId::new(&state.spec_id) {
            Some(id) => id,
            None => {
                let why = format!("invalid spec ID `{}`", state.spec_id);
                self.end_spec_impl(&state, SpecOutcome::Stopped(why));
                self.append_assistant_text(&format!(
                    "From: /spec impl\n\n[warn] Invalid spec ID `{}` - run stopped.",
                    state.spec_id,
                ));
                return;
            }
        };

        // Read the spec to check the just-run task's status.
        // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
        let spec = tokio::task::block_in_place(|| rt.block_on(async { mgr.read_spec(&sid).await }));
        let spec = match spec {
            Ok(s) => s,
            Err(e) => {
                let why = format!("the spec could not be read: {e}");
                self.end_spec_impl(&state, SpecOutcome::Stopped(why));
                self.append_assistant_text(&format!(
                    "From: /spec impl\n\n[warn] Failed to read spec `{}` after task {}: {}",
                    state.spec_id, state.current_rank, e,
                ));
                return;
            }
        };

        // With `--parallel` the turn that just ended ran a group of `[P]`
        // tasks (ranks `current_rank..=last_rank`); otherwise the group is the
        // one task. The runner is a snapshot, so this is the group dispatched.
        let last_rank = state.current_rank + state.runner.group_len(state.current_rank).max(1) - 1;
        let status_of = |task_id: &str| {
            spec.tasks
                .iter()
                .find(|t| t.id == task_id)
                .map(|t| t.status)
                .unwrap_or(codemason_specs::spec::TaskStatus::Pending)
        };
        let group_ids: Vec<String> = (state.current_rank..=last_rank)
            .filter_map(|rank| state.task_ids.get(rank.saturating_sub(1)).cloned())
            .collect();
        let blocked = group_ids
            .iter()
            .find(|id| status_of(id) == codemason_specs::spec::TaskStatus::Blocked)
            .cloned();
        let unfinished: Vec<String> = group_ids
            .iter()
            .filter(|id| status_of(id) != codemason_specs::spec::TaskStatus::Completed)
            .cloned()
            .collect();
        let current_task_id = group_ids.last().cloned().unwrap_or_default();

        // Only `Blocked` stops the run - the agent explicitly signalled it
        // cannot proceed. For `Pending` or `InProgress` (the agent finished
        // its turn but forgot to call `spec_task_update`), auto-mark the task
        // as `Completed` and continue to the next task. This is the common
        // case: agents implement the task, end their turn (often via
        // `agent_complete`), but don't update the spec task status.
        if let Some(current_task_id) = blocked {
            let anchor = self.session.spec_anchor.take();
            let outcome = SpecOutcome::Stopped(format!(
                "task `{}` is blocked; re-run `/spec impl {}` to resume",
                current_task_id, state.spec_id,
            ));
            self.end_spec_impl(&state, outcome.clone());
            self.session.spec_settled = Some(crate::app::SettledSpec {
                spec_id: state.spec_id.clone(),
                done: state.current_rank.saturating_sub(1),
                total: state.total,
                outcome,
                anchor,
            });
            self.push_log_no_agent(
                LogLevel::Warn,
                format!("spec impl: task {} blocked - run stopped", current_task_id),
            );
            return;
        }

        // The turn that ended after a pause was not that of the task.
        if self.session.spec_pause == SpecPause::Paused && !unfinished.is_empty() {
            self.push_log_no_agent(
                LogLevel::Info,
                format!("spec impl: sending {} again", group_ids.join(", ")),
            );
            self.send_spec_group(&state);
            return;
        }

        // If the agent didn't mark the task as completed itself, do it now
        // so the PLAN.md reflects reality and the run can continue.
        let mut spec = spec;
        for task_id in &unfinished {
            if !self.auto_complete_spec_task(&state, &mgr, &rt, &mut spec, task_id) {
                return;
            }
        }

        // Task completed - advance to the next task or finish the run.
        if let Some(id) = self.session.session_id.clone() {
            let tasks = group_ids.join(", ");
            let text = format!("{tasks} done ({last_rank} of {})", state.total);
            self.note_event(&id, None, "spec", text, Outcome::Notice);
        }
        let next_rank = last_rank + 1;
        // How a run that ends from here on stands: this group is done.
        state.current_rank = next_rank;
        if next_rank > state.total {
            self.finish_spec_impl(&state, &mgr, &rt, spec);
            return;
        }

        let next_task_id = state
            .task_ids
            .get(next_rank.saturating_sub(1))
            .cloned()
            .unwrap_or_default();
        // The run's progress card in the transcript already reports this, so
        // the advance is a log line rather than a message: one card whose bar
        // moves says more than a line of chatter per task.
        self.push_log_no_agent(
            LogLevel::Info,
            format!(
                "spec impl: task {} completed ({}/{}), next {}",
                current_task_id, last_rank, state.total, next_task_id,
            ),
        );
        self.send_spec_group(&state);
    }

    /// Sends the prompt of the task or group at the rank of `run`, and stores
    /// that rank. Ends the run if there is no such task.
    ///
    /// The prompt is made with the original runner so the rank/total reflect the
    /// original execution plan, even as tasks are completed and filtered out of
    /// a rebuilt runner.
    fn send_spec_group(&mut self, run: &crate::app::state::SpecImplState) {
        let rank = run.current_rank;
        let Some(prompt) = run.runner.task_prompt(rank) else {
            let why = format!("no task at rank {rank}");
            self.end_spec_impl(run, SpecOutcome::Stopped(why));
            self.append_assistant_text(&format!(
                "From: /spec impl\n\n[warn] No task at rank {rank} - run stopped.",
            ));
            return;
        };
        if let Some(live) = self.session.spec_impl_state.as_mut() {
            live.current_rank = rank;
        }
        let last = rank + run.runner.group_len(rank).max(1) - 1;
        self.dispatch_spec_impl_task(prompt, &run.spec_id, rank, last, run.total);
    }

    /// Marks `current_task_id` `Completed` in `spec` for an agent that ended
    /// its turn without calling `spec_task_update`.
    ///
    /// # Returns
    ///
    /// `false` when the write failed: the run is stopped and the failure is
    /// shown.
    fn auto_complete_spec_task(
        &mut self,
        state: &crate::app::state::SpecImplState,
        mgr: &codemason_specs::SpecManager,
        rt: &tokio::runtime::Handle,
        spec: &mut codemason_specs::spec::Spec,
        current_task_id: &str,
    ) -> bool {
        // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
        if let Err(e) = tokio::task::block_in_place(|| {
            rt.block_on(async {
                mgr.update_task_status(
                    spec,
                    current_task_id,
                    codemason_specs::spec::TaskStatus::Completed,
                )
                .await
            })
        }) {
            let why = format!("task `{current_task_id}` could not be marked as completed: {e}");
            self.end_spec_impl(state, SpecOutcome::Stopped(why));
            self.append_assistant_text(&format!(
                "From: /spec impl\n\n[warn] Failed to auto-complete task **{}**: {e}",
                current_task_id,
            ));
            return false;
        }
        self.push_log_no_agent(
            LogLevel::Info,
            format!(
                "spec impl: auto-marked task {} as completed (agent did not call spec_task_update)",
                current_task_id,
            ),
        );
        true
    }

    /// Ends a run whose last task is done: moves an `in_progress` spec to
    /// `implemented` and reports the outcome.
    fn finish_spec_impl(
        &mut self,
        state: &crate::app::state::SpecImplState,
        mgr: &codemason_specs::SpecManager,
        rt: &tokio::runtime::Handle,
        mut spec: codemason_specs::spec::Spec,
    ) {
        use codemason_specs::spec::SpecStatus;

        // All tasks done - transition the spec to `implemented`.
        // Capture the status before transitioning: `transition` mutates
        // the in-memory spec before its disk write, so a failed write
        // must not be read back as success.
        let prior_status = spec.status;
        let transition_result = if prior_status == SpecStatus::InProgress {
            // reason: FUNC-015 nested-runtime bridge; converting to async is tracked in ANTIPAT M6.1
            Some(tokio::task::block_in_place(|| {
                rt.block_on(async {
                    mgr.transition(&mut spec, SpecStatus::Implemented, "spec-impl")
                        .await
                })
            }))
        } else {
            None
        };
        let (outcome, status_line) = match transition_result {
            Some(Ok(())) => (
                SpecOutcome::Implemented,
                crate::status_text::spec_implemented(&state.spec_id),
            ),
            Some(Err(e)) => {
                self.push_log_no_agent(
                    LogLevel::Warn,
                    format!("spec impl: failed to transition to implemented: {e}"),
                );
                (
                    SpecOutcome::Stopped(format!(
                        "every task completed, but the spec status could not be set to \
                         `implemented`: {e} (SPEC.md still says `{}`)",
                        prior_status.as_str()
                    )),
                    crate::status_text::spec_status_update_failed(&state.spec_id),
                )
            }
            None => (
                SpecOutcome::LeftAs(format!(
                    "every task completed; the spec status is left as `{}` (only an \
                     `in_progress` spec moves to `implemented`)",
                    prior_status.as_str()
                )),
                format!("spec: {} tasks complete", state.spec_id),
            ),
        };
        self.end_spec_impl(state, outcome.clone());
        // One settled card in place of the progress card and the per-task
        // chatter, rather than another message restating the run.
        let anchor = self.session.spec_anchor.take();
        self.session.spec_settled = Some(crate::app::SettledSpec {
            spec_id: state.spec_id.clone(),
            done: state.total,
            total: state.total,
            outcome,
            anchor,
        });
        self.push_log_no_agent(
            LogLevel::Info,
            format!("spec impl: {} tasks completed", state.total),
        );
        self.status = status_line;
    }
}

/// Hands the tasks member `agent_id` held back to the team: an `InProgress`
/// one returns to `Pending`, and any it was assigned is unassigned, so a
/// removed member's work does not stall the tasks that depend on it.
fn release_tasks_of(list: &mut codemason_agent::team::TaskList, agent_id: &str) {
    use codemason_agent::team::TaskStatus;
    for task in list
        .tasks
        .iter_mut()
        .filter(|t| t.assigned_to.as_deref() == Some(agent_id))
    {
        match task.status {
            TaskStatus::InProgress => {
                task.status = TaskStatus::Pending;
                task.assigned_to = None;
                task.claimed_at = None;
            }
            TaskStatus::Pending => task.assigned_to = None,
            TaskStatus::Completed | TaskStatus::Cancelled => {}
        }
    }
}
