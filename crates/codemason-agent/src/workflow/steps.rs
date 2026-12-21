//! Running one workflow step: an agent, a role check or a shell command.
//!
//! Agents run as synchronous sub-agents of the run session. Commands run
//! through the agent's own `Bash` tool and permission checks, so a workflow
//! file cannot do what an agent of the same user could not. Dependencies:
//! [`crate::task`] (sub-agents), [`crate::session`] (tool dispatch and
//! permissions), `codemason-workflow` (exits and roles).

use std::path::PathBuf;
use std::sync::Arc;

use codemason_types::sanitize::redact_secrets;
use codemason_workflow::{Exit, Role};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent::ModelRef;
use crate::event::Event;
use crate::hooks::PreToolUseResult;
use crate::permission::PermissionAction;
use crate::session::finish_reason_label;
use crate::session::history::PendingToolCall;
use crate::session::permissions::without_permission_prompts;
use crate::session::processor::{SessionProcessor, dispatch_tool_with_permissions};
use crate::task::{ReportStatus, TaskEntry, TaskStatus};
use crate::tool::{ToolContext, ToolOutput};

/// Seconds an agent may run when its step sets no `timeout_secs`.
const AGENT_TIMEOUT_SECS: u64 = 3600;

/// Seconds a command may run when its step sets no `timeout_secs`.
const COMMAND_TIMEOUT_SECS: u64 = 120;

/// Added to the prompt of a role check; [`parse_verdict`] reads the answer.
const VERDICT_INSTRUCTIONS: &str = r#"Reply with only this JSON object and nothing else:
{"verdict": "confirmed" | "contradicted" | "uncertain", "reason": "<one or two sentences>"}
Use "uncertain" if you could not check it."#;

/// What happens when a command step needs permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptMode {
    /// Ask and wait for the answer (the app).
    Ask,
    /// Refuse at once, because nobody can answer (the command line).
    Never,
}

/// How an agent step or a role check ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepResult {
    /// The exit to follow.
    pub exit: Exit,
    /// What a later step reads: an agent's full reply, or a check's reason.
    pub output: String,
    /// Why a step failed, or the reason of a check.
    pub reason: Option<String>,
}

/// What every step of one run shares.
#[derive(Clone)]
pub struct StepEnv {
    /// Runs the agents and commands.
    pub processor: Arc<SessionProcessor>,
    /// The folder the run started in.
    pub working_dir: PathBuf,
    /// The session of the run, parent of every step session.
    pub run_session_id: String,
    /// Whether a command step may ask for permission.
    pub prompts: PromptMode,
}

/// How a command ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandEnd {
    /// It ran to its end.
    Exited {
        /// The exit code; -1 when a signal ended it.
        code: i64,
        /// The output, as the `Bash` tool returns it.
        output: String,
    },
    /// It was refused, could not start or ran out of time.
    NotRun {
        /// Names the command and what stopped it.
        reason: String,
    },
}

/// Run `prompt` as a sub-agent of the run session.
///
/// Do not drop the future to stop the agent: its task would stay registered
/// as running. Cancel the run session's tasks and await the result.
///
/// # Arguments
///
/// * `env` - the run's shared parts.
/// * `role` - the agent and optional model.
/// * `prompt` - the rendered prompt.
/// * `timeout_secs` - the time limit; one hour when `None`.
/// * `on_session` - receives the agent's session id before it runs. Not
///   called when the session could not be created.
///
/// # Returns
///
/// `done` with the full reply, or `failed` with the reason: an error, the
/// timeout, a cancelled agent or a reply the provider cut off.
pub async fn run_agent(
    env: &StepEnv,
    role: &Role,
    prompt: &str,
    timeout_secs: Option<u64>,
    on_session: impl FnOnce(String) + Send,
) -> StepResult {
    let failed = |output: String, reason: String| StepResult {
        exit: Exit::Failed,
        output,
        reason: Some(reason),
    };
    let Some(manager) = env.processor.agent_manager.get() else {
        return failed(String::new(), "sub-agents are not available".to_string());
    };
    let ended = manager
        .spawn_sync_with_allowed_tools(
            &env.run_session_id,
            &role.agent,
            prompt,
            role.model.as_deref(),
            &env.working_dir,
            Some(timeout_secs.unwrap_or(AGENT_TIMEOUT_SECS)),
            None,
            |session| on_session(session.to_string()),
        )
        .await;
    // No agent loop runs in the run session, so nothing else removes its
    // finished tasks. This can remove a sibling's entry as well; that is safe
    // because every step uses only the copy its own spawn returned.
    manager.drain_completed(&env.run_session_id).await;
    match ended {
        Ok(result) => match incomplete(&env.processor, &result.entry) {
            Some(reason) => failed(result.response, reason),
            None => StepResult {
                exit: Exit::Done,
                output: result.response,
                reason: None,
            },
        },
        Err(e) => failed(String::new(), format!("{e:#}")),
    }
}

/// Why the reply of a finished agent cannot be used, or `None` when it can:
/// a sub-agent also returns `Ok` when it was cancelled or cut off.
fn incomplete(processor: &SessionProcessor, entry: &TaskEntry) -> Option<String> {
    if entry.status != TaskStatus::Completed {
        return Some(format!("the agent was {}", entry.status));
    }
    let Some(reason) = processor.last_message_end_reason(&entry.child_session_id) else {
        return Some("the agent stopped without finishing its reply".to_string());
    };
    let label = finish_reason_label(&reason);
    match ReportStatus::from_finish_reason_label(label) {
        ReportStatus::Complete => None,
        ReportStatus::Continued | ReportStatus::Truncated => {
            Some(format!("the agent's reply was cut off ({label})"))
        }
    }
}

/// Run a check by an agent: [`run_agent`] with the verdict instructions
/// added to `prompt`. The arguments are those of [`run_agent`].
///
/// # Returns
///
/// The verdict and its reason. `uncertain` when the agent failed or its reply
/// is not a verdict.
pub async fn run_role_check(
    env: &StepEnv,
    role: &Role,
    prompt: &str,
    timeout_secs: Option<u64>,
    on_session: impl FnOnce(String) + Send,
) -> StepResult {
    let prompt = format!("{prompt}\n\n{VERDICT_INSTRUCTIONS}");
    let reply = run_agent(env, role, &prompt, timeout_secs, on_session).await;
    let (exit, reason) = match reply.reason {
        Some(reason) => (Exit::Uncertain, reason),
        None => parse_verdict(&reply.output).unwrap_or_else(|| {
            let reason = "the agent did not reply with a verdict";
            (Exit::Uncertain, reason.to_string())
        }),
    };
    StepResult {
        exit,
        output: reason.clone(),
        reason: Some(reason),
    }
}

/// Read the verdict of a role check.
///
/// Strict on purpose: a reply that has to be interpreted is not a clear pass.
///
/// # Arguments
///
/// * `reply` - the agent's whole reply. It must be the requested JSON object
///   alone, optionally in one code fence.
///
/// # Returns
///
/// The exit and the reason, or `None` when the reply is anything else.
pub fn parse_verdict(reply: &str) -> Option<(Exit, String)> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Verdict {
        verdict: String,
        reason: String,
    }

    let reply = reply.trim();
    let object = match reply.strip_prefix("```") {
        Some(fenced) => {
            let body = fenced.strip_suffix("```")?;
            body.strip_prefix("json").unwrap_or(body).trim()
        }
        None => reply,
    };
    // serde also reads a struct from an array.
    if !object.starts_with('{') {
        return None;
    }
    let Verdict { verdict, reason } = serde_json::from_str(object).ok()?;
    let exit = match verdict.as_str() {
        "confirmed" => Exit::Confirmed,
        "contradicted" => Exit::Contradicted,
        "uncertain" => Exit::Uncertain,
        _ => return None,
    };
    Some((exit, reason))
}

/// Run `command` with the `Bash` tool, under the permission checks of an
/// agent's `Bash` call. Dropping the future stops the command.
///
/// # Arguments
///
/// * `env` - the run's shared parts.
/// * `session_id` - the step's own session. `Bash` keeps the folder and
///   exported variables per session, so steps must not share one.
/// * `command` - the shell command.
/// * `timeout_secs` - the time limit; 120 seconds when `None`.
///
/// # Returns
///
/// The exit code and output, or why there is none.
pub async fn run_command(
    env: &StepEnv,
    session_id: &str,
    command: &str,
    timeout_secs: Option<u64>,
) -> CommandEnd {
    let dispatch = dispatch_command(env, session_id, command, timeout_secs);
    let result = match env.prompts {
        PromptMode::Ask => dispatch.await,
        PromptMode::Never => without_permission_prompts(dispatch).await,
    };
    let reason = match result {
        Ok(ToolOutput { content, metadata }) => {
            if let Some(code) = metadata.and_then(|m| m["exit_code"].as_i64()) {
                return CommandEnd::Exited {
                    code,
                    output: content,
                };
            }
            "it ended without an exit code".to_string()
        }
        Err(e) => format!("{e:#}"),
    };
    CommandEnd::NotRun {
        reason: format!("`{}`: {reason}", redact_secrets(command)),
    }
}

/// Dispatch `command` as a `Bash` call of session `session_id`.
///
/// # Errors
///
/// Returns an error when the command is refused, cannot start or times out.
async fn dispatch_command(
    env: &StepEnv,
    session_id: &str,
    command: &str,
    timeout_secs: Option<u64>,
) -> anyhow::Result<ToolOutput> {
    let processor = &env.processor;
    let tool_registry = processor.tool_registry_for(&env.working_dir);
    let bash = tool_registry
        .get("Bash")
        .ok_or_else(|| anyhow::anyhow!("the Bash tool is not available"))?;
    // Applies the container backend of the session's project, if it has one.
    let config = processor
        .session_config_for(&processor.load_config_cached(), session_id)
        .await;
    let input = json!({
        "command": command,
        "timeout": timeout_secs.unwrap_or(COMMAND_TIMEOUT_SECS),
    });
    let mut call = PendingToolCall {
        id: format!("workflow-{session_id}"),
        name: "Bash".to_string(),
        args_json: input.to_string(),
    };
    let input = guard_command(env, &config, session_id, &call, input).await?;
    call.args_json = input.to_string();
    let tool_ctx = ToolContext {
        session_id: session_id.to_string(),
        working_dir: env.working_dir.clone(),
        event_bus: processor.event_bus.clone(),
        storage: Some(processor.session_manager.storage().clone()),
        agent_manager: processor.agent_manager.get().cloned(),
        active_model: None,
        provider_registry: Some(processor.provider_registry.clone()),
        team_context: None,
        team_manager: None,
        code_index: processor.code_index_for(&env.working_dir),
        bg_service: processor.bg_service.get().cloned(),
        spec_manager: processor.spec_manager.get().cloned(),
        active_spec_id: None,
        allowed_roots: config
            .dirs
            .allowed_roots
            .iter()
            .map(PathBuf::from)
            .collect(),
        config: Some(config),
        cached_team_dir: Arc::default(),
        agent_role: crate::agent::AgentRole::Standard,
        user_input_pending: None,
        permission_checker: Some(processor.permission_checker.clone()),
        read_timestamps: processor.read_timestamps.clone(),
        canonical_cache: Arc::new(codemason_tools_core::CanonicalPathCache::new()),
        tool_registry,
    };
    dispatch_tool_with_permissions(
        &bash,
        input,
        &call,
        &tool_ctx,
        &processor.permission_checker,
        &processor.event_bus,
        session_id,
        Some(processor.auto_approve),
        // No loop runs here, so there is no checkpoint to force; the timeout
        // belongs to that checkpoint. Only a rule or `--yes` may stand in for
        // the person, so the hook, analyzer and sub-agent approvals are off.
        false,
        codemason_types::event::DEFAULT_PERMISSION_TIMEOUT_SECS,
        false,
        false,
        false,
    )
    .await
}

/// Apply the two checks an agent's call passes before the permission rules:
/// `pre_tool_use` hooks and the security analyzer. Both may refuse the
/// command; an approval by either is ignored.
///
/// # Returns
///
/// The input to run, which a hook may have replaced.
///
/// # Errors
///
/// Returns the reason when the command is refused.
async fn guard_command(
    env: &StepEnv,
    config: &Arc<codemason_config::Config>,
    session_id: &str,
    call: &PendingToolCall,
    input: Value,
) -> anyhow::Result<Value> {
    let processor = &env.processor;
    // Hooks are child processes, so they run off the async worker threads.
    let decision = {
        let config = Arc::clone(config);
        let working_dir = env.working_dir.clone();
        let session_id = session_id.to_string();
        let event_bus = Arc::clone(&processor.event_bus);
        let (name, args) = (call.name.clone(), call.args_json.clone());
        tokio::task::spawn_blocking(move || {
            crate::hooks::run_pre_tool_use_hooks(
                &crate::hooks::session_hook_configs(&config, &working_dir),
                &working_dir,
                &name,
                &args,
                &session_id,
                Some(&event_bus),
            )
        })
        .await?
    };
    let input = match decision {
        PreToolUseResult::Deny { reason } => anyhow::bail!("Permission denied by hook: {reason}"),
        PreToolUseResult::Blocked { reason } => anyhow::bail!("Blocked by hook: {reason}"),
        PreToolUseResult::ModifiedInput { input } => input,
        PreToolUseResult::Allow { .. } | PreToolUseResult::NoDecision => input,
    };

    if !config.security_analyzer.as_ref().is_some_and(|s| s.enabled) {
        return Ok(input);
    }
    // A command has no model of its own: without one set for the analyzer,
    // use the one a `general` agent would get.
    let model = processor
        .agent_manager
        .get()
        .and_then(|m| m.resolve_subagent_model("general", None, &env.working_dir, "workflow"))
        .and_then(|model| ModelRef::split_slash_or_colon(&model))
        .unwrap_or_else(|| ModelRef {
            provider_id: String::new(),
            model_id: String::new(),
        });
    // `None` when its provider is missing; an agent's call goes on without
    // the analyzer then too.
    if let Some((client, model, timeout)) = processor.security_analyzer_client(&model).await {
        let args = input.to_string();
        let verdict =
            crate::security::analyze_tool_action(&client, &model, &call.name, &args, timeout).await;
        processor.event_bus.publish(Event::SecurityVerdict {
            session_id: session_id.to_string(),
            tool: call.name.clone(),
            verdict: verdict.label().to_string(),
            rationale: verdict.rationale.clone(),
        });
        if verdict.decision == PermissionAction::Deny {
            anyhow::bail!("Action denied by security analyzer: {}", verdict.rationale);
        }
    }
    Ok(input)
}
