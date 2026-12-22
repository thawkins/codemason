//! Running one workflow step: an agent, a role check or a shell command.
//!
//! Agents run as synchronous sub-agents of the run session, under the rules
//! of any sub-agent.
//!
//! A command has no agent of its own, so it is judged as a `Bash` call of the
//! default agent. In the order of [`crate::session::dispatch`], it passes the
//! `pre_tool_use` hooks, that agent's deny rules, the security analyzer, the
//! permission rules and the tool's own checks; then `post_tool_use` and
//! `on_permission_denied` hooks run. Two things are stricter than for an
//! agent: an approval by a hook or the analyzer is ignored, and a panic while
//! running the `pre_tool_use` hooks refuses the command.
//!
//! What an agent's call has and a command does not: the repeat guard, the
//! tool-call events with their activity-log entry (a permission decision is
//! logged), the guidance hooks return for the model, and memory extraction.
//!
//! Dependencies: [`crate::task`] (sub-agents), [`crate::session`] (tool
//! dispatch and permissions), [`crate::hooks`], [`crate::security`],
//! `codemason-workflow` (exits and roles).

use std::path::PathBuf;
use std::sync::Arc;

use codemason_types::sanitize::redact_secrets;
use codemason_workflow::{Exit, Role};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent::ModelRef;
use crate::event::Event;
use crate::hooks::{HookConfig, HookTrigger, PostToolUseResult, PreToolUseResult};
use crate::permission::PermissionAction;
use crate::session::dispatch::is_permission_denial;
use crate::session::finish_reason_label;
use crate::session::history::PendingToolCall;
use crate::session::permissions::{
    agent_deny_checker, agent_rules_deny, with_permission_log, without_permission_prompts,
};
use crate::session::processor::{
    DEFAULT_MAX_STEPS, SessionProcessor, dispatch_tool_with_permissions,
};
use crate::task::{ReportStatus, TaskEntry, TaskResult, TaskStatus};
use crate::tool::{ToolContext, ToolOutput};

/// Seconds an agent may run when its step sets no `timeout_secs`.
const AGENT_TIMEOUT_SECS: u64 = 3600;

/// Seconds a command may run when its step sets no `timeout_secs`.
const COMMAND_TIMEOUT_SECS: u64 = 120;

/// Why an agent step fails in a process that runs no agents.
pub(super) const NO_AGENTS: &str = "sub-agents are not available";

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
        /// The exit code.
        code: i64,
        /// The output, as the `Bash` tool returns it.
        output: String,
    },
    /// It was refused, could not start, ran out of time or was killed.
    NotRun {
        /// Names the command, as a hook left it, and what stopped it.
        reason: String,
    },
}

/// Run `prompt` as a sub-agent of the run session.
///
/// Dropping the future stops the agent and records its task as cancelled, but
/// not the background agents it started. To stop those too, cancel the run
/// session's tasks and await the result.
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
/// timeout, the agent's step limit, a cancelled agent or a reply the provider
/// cut off.
pub async fn run_agent(
    env: &StepEnv,
    role: &Role,
    prompt: &str,
    timeout_secs: Option<u64>,
    on_session: impl FnOnce(String) + Send,
) -> StepResult {
    match run_to_end(env, role, prompt, timeout_secs, on_session).await {
        Ok(result) => StepResult {
            exit: Exit::Done,
            output: result.response,
            reason: None,
        },
        Err(failure) => StepResult {
            exit: Exit::Failed,
            output: failure.output,
            reason: Some(failure.reason),
        },
    }
}

/// An agent that gave no usable reply.
struct AgentFailure {
    /// What it wrote before it stopped.
    output: String,
    /// Why the reply cannot be used.
    reason: String,
}

/// Run an agent for [`run_agent`] or [`run_role_check`], which describe the
/// arguments. A cancelled, cut-off or step-limited agent is a failure.
async fn run_to_end(
    env: &StepEnv,
    role: &Role,
    prompt: &str,
    timeout_secs: Option<u64>,
    on_session: impl FnOnce(String) + Send,
) -> Result<TaskResult, AgentFailure> {
    let failed = |output: String, reason: String| Err(AgentFailure { output, reason });
    let Some(manager) = env.processor.agent_manager.get() else {
        return failed(String::new(), NO_AGENTS.to_string());
    };
    let max_steps = max_steps(env, role);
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
        Ok(result) => match incomplete(&env.processor, &result.entry, max_steps) {
            Some(reason) => failed(result.response, reason),
            None => Ok(result),
        },
        Err(e) => failed(String::new(), format!("{e:#}")),
    }
}

/// The steps an agent run for `role` may take, resolved as the run does it.
fn max_steps(env: &StepEnv, role: &Role) -> u32 {
    crate::agent::resolve_agent_with_customs_and_model(
        &role.agent,
        &env.processor.load_config_cached(),
        &env.working_dir,
        &env.processor.provider_registry,
    )
    // INTENTIONAL: the run itself resolves the agent next and reports the error.
    .ok()
    .and_then(|agent| agent.max_steps)
    .unwrap_or(DEFAULT_MAX_STEPS)
}

/// Why the reply of a finished agent cannot be used, or `None` when it can:
/// a sub-agent also returns `Ok` when it was cancelled, cut off or stopped by
/// its limit of `max_steps`.
fn incomplete(processor: &SessionProcessor, entry: &TaskEntry, max_steps: u32) -> Option<String> {
    if entry.status != TaskStatus::Completed {
        return Some(format!("the agent was {}", entry.status));
    }
    // The finish reason does not show the limit: it stays that of the last
    // step taken. The loop counts a step before it checks the limit, so only
    // a run stopped there has counted more steps than it may take. The shared
    // loop can drop a plain-text reply given on the last allowed step, which
    // then reads as failed here: the safe direction.
    if processor.event_bus.current_step(&entry.child_session_id) > u64::from(max_steps) {
        return Some(format!("the agent reached its limit of {max_steps} steps"));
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

/// Run a check by an agent, with the verdict instructions added to `prompt`.
/// The arguments are those of [`run_agent`].
///
/// Only what the agent said last is read. Its narration between tool calls
/// would spoil a clean verdict, and a verdict given before the last tool call
/// was given without that call's result.
///
/// # Returns
///
/// The verdict and its reason. `uncertain` when the agent failed or its final
/// text is not a verdict.
pub async fn run_role_check(
    env: &StepEnv,
    role: &Role,
    prompt: &str,
    timeout_secs: Option<u64>,
    on_session: impl FnOnce(String) + Send,
) -> StepResult {
    let prompt = format!("{prompt}\n\n{VERDICT_INSTRUCTIONS}");
    let (exit, reason) = match run_to_end(env, role, &prompt, timeout_secs, on_session).await {
        Err(failure) => (Exit::Uncertain, failure.reason),
        Ok(result) => parse_verdict(&result.final_text).unwrap_or_else(|| {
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
/// * `reply` - the agent's final text. It must be the requested JSON object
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
    let mut attempted = command.to_string();
    let dispatch = dispatch_command(env, session_id, &mut attempted, timeout_secs);
    let result = match env.prompts {
        PromptMode::Ask => dispatch.await,
        PromptMode::Never => without_permission_prompts(dispatch).await,
    };
    let reason = match result {
        Ok(ToolOutput { content, metadata }) => {
            match metadata.and_then(|m| m["exit_code"].as_i64()) {
                // `Bash` reports -1 for a process that has no exit code.
                None | Some(-1) => "it was stopped before it could exit".to_string(),
                Some(code) => {
                    return CommandEnd::Exited {
                        code,
                        output: content,
                    };
                }
            }
        }
        Err(e) => format!("{e:#}"),
    };
    CommandEnd::NotRun {
        reason: format!("`{}`: {reason}", redact_secrets(&attempted)),
    }
}

/// Dispatch `command` as a `Bash` call of session `session_id`, with the
/// hooks and checks in the module docs. A hook can replace `command`.
///
/// # Errors
///
/// Returns an error when the command is refused, cannot start or times out.
async fn dispatch_command(
    env: &StepEnv,
    session_id: &str,
    command: &mut String,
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
        "command": command.as_str(),
        "timeout": timeout_secs.unwrap_or(COMMAND_TIMEOUT_SECS),
    });
    let mut call = PendingToolCall {
        id: format!("workflow-{session_id}"),
        name: "Bash".to_string(),
        args_json: input.to_string(),
    };
    // Reads plugin folders, so it runs off the async worker threads.
    let hooks = {
        let (config, working_dir) = (Arc::clone(&config), env.working_dir.clone());
        tokio::task::spawn_blocking(move || {
            crate::hooks::session_hook_configs(&config, &working_dir)
        })
        .await?
    };
    let input = pre_tool_use(env, &hooks, session_id, &call, input).await?;
    if let Some(replaced) = input["command"].as_str() {
        *command = replaced.to_string();
    }
    call.args_json = input.to_string();
    if let Some(rules) = agent_deny_checker(&config, &config.default_agent)
        && agent_rules_deny(&rules, bash.permission_category(), &call.name, &input)
    {
        anyhow::bail!(
            "Permission denied by the default agent's permission rules (agent.{}.permission)",
            config.default_agent
        );
    }
    analyze(env, &config, session_id, &call).await?;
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
    // A command is one unit of work, as a turn is, so it logs as its own run.
    let log = processor
        .permission_log_sink(&codemason_types::id::RunId::new())
        .await;
    let dispatch = dispatch_tool_with_permissions(
        &bash,
        input.clone(),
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
    );
    let result = with_permission_log(log, dispatch).await;
    if let Err(e) = &result {
        let error = format!("{e:#}");
        if is_permission_denial(&error) {
            crate::hooks::fire_hooks(
                &hooks,
                HookTrigger::OnPermissionDenied,
                &env.working_dir,
                &[("CODEMASON_ERROR", error.as_str())],
            );
        }
    }
    let replacement = post_tool_use(env, &hooks, session_id, &call, &input, &result).await;
    match (result, replacement) {
        (result, None) => result,
        // Only the text is replaced: the exit code decides what runs next.
        (Ok(output), Some(content)) => Ok(ToolOutput { content, ..output }),
        // The error can quote output too, for example after a timeout.
        (Err(_), Some(content)) => Err(anyhow::anyhow!(content)),
    }
}

/// Run the `pre_tool_use` hooks. They may refuse the command or replace its
/// input; an approval is ignored.
///
/// # Returns
///
/// The input to run.
///
/// # Errors
///
/// Returns the reason when a hook refuses the command.
async fn pre_tool_use(
    env: &StepEnv,
    hooks: &[HookConfig],
    session_id: &str,
    call: &PendingToolCall,
    input: Value,
) -> anyhow::Result<Value> {
    // Hooks are child processes, so they run off the async worker threads.
    let decision = {
        let hooks = hooks.to_vec();
        let working_dir = env.working_dir.clone();
        let session_id = session_id.to_string();
        let event_bus = Arc::clone(&env.processor.event_bus);
        let (name, args) = (call.name.clone(), call.args_json.clone());
        tokio::task::spawn_blocking(move || {
            crate::hooks::run_pre_tool_use_hooks(
                &hooks,
                &working_dir,
                &name,
                &args,
                &session_id,
                Some(&event_bus),
            )
        })
        .await?
    };
    match decision {
        PreToolUseResult::Deny { reason } => anyhow::bail!("Permission denied by hook: {reason}"),
        PreToolUseResult::Blocked { reason } => anyhow::bail!("Blocked by hook: {reason}"),
        PreToolUseResult::ModifiedInput { input } => Ok(input),
        PreToolUseResult::Allow { .. } | PreToolUseResult::NoDecision => Ok(input),
    }
}

/// Run the `post_tool_use` hooks on the end of a command.
///
/// # Returns
///
/// The text a hook wants in place of the output, or `None` to keep it.
async fn post_tool_use(
    env: &StepEnv,
    hooks: &[HookConfig],
    session_id: &str,
    call: &PendingToolCall,
    input: &Value,
    result: &anyhow::Result<ToolOutput>,
) -> Option<String> {
    let output = result.as_ref().ok();
    // What an agent's call hands to the hooks: the metadata when there is any.
    let shown = output.and_then(|o| o.metadata.clone()).unwrap_or_else(
        || json!({ "content": output.map(|o| o.content.as_str()).unwrap_or_default() }),
    );
    let ended = crate::hooks::run_post_tool_use_hooks_decoded(
        hooks,
        &env.working_dir,
        &call.name,
        &call.args_json,
        Some(input),
        &shown.to_string(),
        output.is_some(),
        session_id,
        Some(&env.processor.event_bus),
    )
    .await;
    let (PostToolUseResult::Ok {
        modified_output, ..
    }
    | PostToolUseResult::Flagged {
        modified_output, ..
    }
    | PostToolUseResult::Warn {
        modified_output, ..
    }) = ended;
    modified_output?["content"].as_str().map(str::to_string)
}

/// Ask the security analyzer about a command, when it is turned on. It may
/// refuse the command; its approval is ignored.
///
/// # Errors
///
/// Returns the reason when the command is refused.
async fn analyze(
    env: &StepEnv,
    config: &codemason_config::Config,
    session_id: &str,
    call: &PendingToolCall,
) -> anyhow::Result<()> {
    let processor = &env.processor;
    let Some(section) = config.security_analyzer.as_ref().filter(|s| s.enabled) else {
        return Ok(());
    };
    // Without a model of its own the analyzer uses the session's. A command
    // has none, so it is the one the default agent would run with.
    let model = match &section.model {
        Some(model) => Some(ModelRef {
            provider_id: model.provider_id.clone(),
            model_id: model.model_id.clone(),
        }),
        None => processor
            .agent_manager
            .get()
            .and_then(|m| {
                m.resolve_subagent_model(&config.default_agent, None, &env.working_dir, "command")
            })
            .and_then(|model| ModelRef::split_slash_or_colon(&model)),
    };
    let Some(model) = model else {
        anyhow::bail!("the security analyzer is on but has no model to use");
    };
    // `None` when its provider is missing; an agent's call goes on without
    // the analyzer then too.
    let Some((client, model, timeout)) = processor.security_analyzer_client(&model).await else {
        return Ok(());
    };
    let verdict =
        crate::security::analyze_tool_action(&client, &model, &call.name, &call.args_json, timeout)
            .await;
    processor.event_bus.publish(Event::SecurityVerdict {
        session_id: session_id.to_string(),
        tool: call.name.clone(),
        verdict: verdict.label().to_string(),
        rationale: verdict.rationale.clone(),
    });
    match verdict.decision {
        PermissionAction::Deny => {
            anyhow::bail!("Action denied by security analyzer: {}", verdict.rationale)
        }
        // Tells the person why the prompt that may follow is there.
        PermissionAction::Ask => processor.event_bus.publish(Event::AgentNotice {
            session_id: session_id.to_string(),
            message: format!(
                "security analyzer: {} - {}",
                verdict.label(),
                verdict.rationale
            ),
        }),
        PermissionAction::Allow => {}
    }
    Ok(())
}
