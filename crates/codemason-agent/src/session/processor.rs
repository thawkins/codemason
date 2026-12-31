//! Message processing pipeline for agent sessions.
//!
//! [`SessionProcessor`] orchestrates the agentic loop: it accepts a user message,
//! streams an LLM response, executes any requested tool calls, and iterates
//! until the model signals completion or the step limit is reached.
//!
//! The free-standing helpers that support the loop live in sibling modules:
//! - [`crate::session::stream_buffer`] - stream buffering and stall detection,
//! - [`crate::session::prompt_builders`] - system-prompt / tool-reference builders,
//! - [`crate::session::permissions`] - bash splitting and permission prompting,
//! - [`crate::session::history`] - history<->chat conversion, token-overflow and
//!   stream-error classification.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::LazyLock;
use std::sync::Mutex;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use serde_json::Value;
use tracing::{debug, warn};
use uuid::Uuid;

use crate::agent::AgentInfo;
use crate::cost::{UsageRecord, compute_run_cost, merged_prices};
use crate::error::classify_message;
use crate::event::{CutOff, Event, EventBus, FinishReason};
use crate::llm::{ChatContent, ChatMessage, ContentPart, ToolDefinition};
use crate::message::{Message, MessagePart, Role, ToolCallState, ToolCallStatus};
use crate::permission::PermissionChecker;
use crate::provider::ProviderRegistry;
use crate::session::SessionManager;
use crate::session::cache::SystemPromptCache;
use crate::session::dispatch::{
    ToolDispatchContext, ToolDispatchPipeline, canonical_dispatch_name, resolve_tool_call,
};
use crate::session::history::PendingToolCall;
use crate::session::loop_resume::{LoopProgress, NewLoop};
use crate::session::loop_state::LoopSpec;
use crate::session::permissions::{
    extract_command_name, extract_resource_from_input, split_bash_command,
};
use crate::tool::alias_table::AliasTable;
use crate::tool::{ToolContext, ToolRegistry};

// Re-export the public helpers that external callers (tests, benches) import
// from `session::processor::...` so the extraction does not break those paths.
pub use crate::session::history::{
    estimate_request_bytes, estimate_tool_definition_bytes, history_to_chat_messages,
    is_permanent_llm_api_error, is_token_overflow_error_message, should_retry_stream_error,
    stream_has_meaningful_partial_output, tool_result_content_for_llm,
};
pub use crate::session::permissions::check_permission_with_prompt;
pub use crate::session::prompt_builders::build_detailed_tool_reference_section;

/// Maximum wall-clock time a single tool call may run before the watchdog
/// aborts it and terminates the agent run, unless it is waiting on the user
/// (see [`TOOL_QUESTION_WINDOW`]).
#[doc(hidden)]
pub const TOOL_WATCHDOG_TIMEOUT: Duration = Duration::from_secs(5000); // ~= 83m 20s

/// How long the watchdog keeps a call alive after it asks the user something:
/// the answer deadline ([`codemason_types::question::ANSWER_TIMEOUT`]) plus
/// five minutes. A call that puts up a question (`AskUserQuestion`, or a sudo
/// prompt in Bash, possibly long after the call started) has no deadline of its
/// own while it waits; the question settles itself at `ANSWER_TIMEOUT`. A
/// watchdog that ignored it killed the run while the card still promised a
/// default answer (audit AG3-01).
#[doc(hidden)]
pub const TOOL_QUESTION_WINDOW: Duration =
    Duration::from_secs(codemason_types::question::ANSWER_TIMEOUT.as_secs() + 300);

/// Await a tool call under the watchdog.
///
/// The call gets `base` from now. Every [`Event::QuestionRequested`] for
/// `session_id` seen on `events` moves the deadline to at least
/// `question_window` past that request, so a question raised at any point in
/// the call - not only at its start - always settles before the watchdog
/// fires. `events` must be subscribed before the call is spawned, or a
/// question it asks at once could be missed. A lagged or closed bus only loses
/// extensions; the base deadline still holds.
///
/// # Returns
///
/// The call's output, or `None` when the watchdog fired.
#[doc(hidden)]
pub async fn run_under_tool_watchdog<F: std::future::Future>(
    fut: F,
    mut events: Option<tokio::sync::broadcast::Receiver<Event>>,
    session_id: &str,
    base: Duration,
    question_window: Duration,
) -> Option<F::Output> {
    let fut = std::pin::pin!(fut);
    let mut fut = fut;
    let mut deadline = tokio::time::Instant::now() + base;
    loop {
        let event = async {
            match events.as_mut() {
                Some(rx) => Some(rx.recv().await),
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            out = &mut fut => return Some(out),
            () = tokio::time::sleep_until(deadline) => return None,
            received = event => match received {
                Some(Ok(Event::QuestionRequested { session_id: asker, .. }))
                    if asker == session_id =>
                {
                    deadline = deadline.max(tokio::time::Instant::now() + question_window);
                }
                Some(Err(tokio::sync::broadcast::error::RecvError::Closed)) => events = None,
                // Another session's event, any other event, or a lagged
                // receiver (it resumes at the oldest kept event).
                _ => {}
            },
        }
    }
}

/// Nudge injected when a sub-agent's loop terminates with a short text-only
/// response after prior tool-use steps. The model often produces narration
/// ("Now let me check ...") as a text-only message without a tool call, causing
/// the loop to treat it as the final answer - even though no findings report
/// was ever produced. This nudge asks the model to emit its complete findings
/// immediately and then end the run with `agent_complete` (the mandatory
/// sub-agent completion signal) so the deliverable is not lost.
const SUBAGENT_SUMMARY_NUDGE: &str = "System note: you stopped calling tools \
     and produced a short message instead of your complete deliverable. \
     Do NOT call any other tools. Produce your complete deliverable NOW in the \
     exact format the task prompt requires (for a code review, the required JSON \
     object). Put that exact deliverable into \
     agent_complete(summary: \"<complete deliverable>\") and call it as your final action.";

/// Steps a turn may take when its agent sets no `max_steps`.
pub(crate) const DEFAULT_MAX_STEPS: u32 = 1024;

/// Sub-agent responses shorter than this many bytes after tool-use steps
/// are treated as narration, not findings, and trigger a summary nudge.
const SUBAGENT_NARRATION_BYTE_LIMIT: usize = 2000;

/// Whether `text` is already a structured deliverable (a JSON object or array,
/// optionally inside a code fence). A short JSON answer after tool use is a
/// final answer, not narration, so the sub-agent summary nudge must not discard
/// it and replace it with a prose findings report.
fn looks_like_structured_deliverable(text: &str) -> bool {
    let trimmed = text.trim();
    let body = if let Some(rest) = trimmed.strip_prefix("```json") {
        rest.trim_end().strip_suffix("```").unwrap_or(rest).trim()
    } else if let Some(rest) = trimmed.strip_prefix("```") {
        rest.trim_end().strip_suffix("```").unwrap_or(rest).trim()
    } else {
        trimmed
    };
    body.starts_with('{') || body.starts_with('[')
}

/// Build the watchdog-timeout error message for a tool that stalled past
/// [`TOOL_WATCHDOG_TIMEOUT`].
fn watchdog_timeout_msg(tool_name: &str, call_id: &str) -> String {
    format!(
        "Tool call '{tool_name}' ({call_id}) stalled for over {}s \
         (watchdog timeout); aborting the run.",
        TOOL_WATCHDOG_TIMEOUT.as_secs()
    )
}

/// Error type for a spawned tool-execution task in the agent loop.
///
/// Distinguishes a tokio join failure (panic or external abort) from a
/// watchdog-forced abort after [`TOOL_WATCHDOG_TIMEOUT`]. The loop must tell
/// these apart because a watchdog abort terminates the whole run while a
/// join failure is logged and skipped.
#[derive(Debug, thiserror::Error)]
enum ToolTaskError {
    /// The spawned tool task failed to join (panic or external abort).
    #[error("tool task join error: {0}")]
    Join(#[from] tokio::task::JoinError),
    /// The tool task exceeded the watchdog timeout and was aborted.
    #[error("tool execution aborted: exceeded the watchdog timeout")]
    WatchdogAbort,
}

/// Structured identity of a tool call whose watchdog fired, captured BEFORE
/// the per-call future moves `tc` so the drain loop can publish `ToolCallEnd`
/// with the real call id without re-parsing a display string.
type WatchdogIdentity = (String, String);

/// Whether a dispatched call's result may be appended to history (FR-013 of
/// spec `uniformtools`).
///
/// The one reading of the unresolved-approval tracker
/// ([`crate::session::pending::PendingVerdicts`]) on the tool phase's append
/// path: a result is appended only for a call whose permission verdict has
/// resolved. It is a free function rather than a closure capture because the
/// tool phase's result handler already borrows three step-local buffers
/// mutably, and a handler that owned the tracker would have to take those
/// buffers with it.
///
/// `session_id` and `call_id` together name the call, so a verdict recorded for
/// one session can never unblock another session's call.
#[must_use]
fn result_is_appendable(
    pending: &crate::session::pending::PendingVerdicts,
    session_id: &str,
    call_id: &str,
) -> bool {
    !pending.is_unresolved(session_id, call_id)
}

/// Test-only handle on [`result_is_appendable`] (FR-013).
///
/// Integration tests live in a separate crate and cannot reach a private free
/// function, and the FR-013 guard is only worth having if its decision can be
/// exercised: the call is made by the tool phase's result handler, which no
/// integration test can invoke directly.
#[doc(hidden)]
#[must_use]
pub fn result_is_appendable_for_test(
    pending: &crate::session::pending::PendingVerdicts,
    session_id: &str,
    call_id: &str,
) -> bool {
    result_is_appendable(pending, session_id, call_id)
}

/// Dispatch a tool invocation through the active execution backend
/// (spec `openhands` FR-001, FR-019, FR-020, FR-026, FR-031).
///
/// The backend is resolved from the session config on each dispatch: an absent
/// or unknown `execution_backend` key resolves to `local`, the host adapter that
/// runs the tool exactly as before. A configured `docker`/`podman` entry resolves
/// to a real [`ContainerBackend`](crate::backend::ContainerBackend) that runs the
/// invocation inside a sandbox (FR-020); any other non-local kind without an
/// adapter fails the call instead of running it on the host (FR-031). A tool that
/// only asks the user something runs in codemason itself on every backend
/// ([`Tool::only_asks_user`](crate::tool::Tool::only_asks_user)). The 7-layer
/// bash validation and permission checks have already run in the caller
/// ([`dispatch_tool_with_permissions`]) and are unaffected by this choice
/// (FR-002, FR-037).
///
/// The session's encrypted credential store is passed through so a container or
/// remote sandbox resolves its credentials at spawn time (FR-010); the values are
/// never read from the config.
///
/// The backend prepares itself before the call takes a tool permit, so a sandbox
/// that needs minutes to start does not hold up the tools of other sessions. A
/// failure to prepare is the result of the call.
async fn dispatch_tool_leaf(
    tool: &std::sync::Arc<dyn crate::tool::Tool>,
    tool_input: Value,
    tool_ctx: &ToolContext,
) -> anyhow::Result<crate::tool::ToolOutput> {
    // A tool can also run without a turn, as a step of a workflow does.
    let _working = super::working::Working::begin(&tool_ctx.session_id);
    // A question is shown in codemason's own window: no sandbox has a part in it.
    let backend = if tool.only_asks_user() {
        crate::backend::resolve_backend(codemason_config::ExecutionBackendKind::Local)
    } else {
        backend_for_call(tool_ctx).await?
    };
    // `Bash` checks its command against lists of the process otherwise.
    let bash_lists = tool_ctx
        .permission_checker
        .as_ref()
        .and_then(|checker| checker.read().own_lists())
        .map(|lists| Arc::clone(&lists.commands));
    // Kept for the shell-created request check below; only `Bash` needs it.
    let command = (tool.name() == "Bash")
        .then(|| tool_input["command"].as_str().map(str::to_string))
        .flatten();
    let call = crate::backend::BackendToolCall {
        tool: tool.as_ref(),
        input: tool_input,
        ctx: tool_ctx,
    };
    // Starting a sandbox on another system can take minutes, and uses nothing
    // of this computer that the permit protects. It checks the command first, so
    // that is by the same lists.
    let prepare = backend.prepare(&call);
    codemason_tools_core::bash::with_bash_lists(bash_lists.clone(), prepare).await?;
    // The process-wide tool concurrency permit covers only the tool's
    // execution: never the security-analyzer request or the interactive
    // permission prompt, which can wait minutes for a human answer and
    // would otherwise stall every other session's tool calls.
    let _permit = crate::resource::acquire_tool_permit()
        .await
        .map_err(|e| anyhow::anyhow!("tool permit acquisition failed: {e}"))?;
    let execute = backend.execute_tool(call);
    let output = codemason_tools_core::bash::with_bash_lists(bash_lists, execute).await;
    // A pull/merge request opened with `gh pr create` / `glab mr create` is
    // bound to the session like one opened by `github_create_pr`. `Bash`
    // returns `Ok` for a nonzero exit too, so only a successful run counts.
    if let (Some(command), Ok(output)) = (command.as_deref(), output.as_ref())
        && output
            .metadata
            .as_ref()
            .and_then(|m| m["exit_code"].as_i64())
            == Some(0)
    {
        crate::tool::bind_shell_created_request(tool_ctx, command, &output.content);
    }
    output
}

/// The backend the call in `tool_ctx` runs on.
///
/// # Errors
///
/// Returns an error when resolving it panicked. The tool must not run then.
async fn backend_for_call(
    tool_ctx: &ToolContext,
) -> anyhow::Result<Arc<dyn crate::backend::ExecutionBackend>> {
    use codemason_config::ExecutionBackendKind;

    let Some(config) = tool_ctx.config.clone() else {
        return Ok(crate::backend::resolve_backend(ExecutionBackendKind::Local));
    };
    let storage = tool_ctx.storage.clone();
    if config.effective_execution_backend() != ExecutionBackendKind::Kubernetes {
        let dir = &tool_ctx.working_dir;
        return Ok(crate::backend::resolve_backend_with_secrets(
            &config, dir, storage,
        ));
    }
    // This one reads the session database.
    let dir = tool_ctx.working_dir.clone();
    tokio::task::spawn_blocking(move || {
        crate::backend::resolve_backend_with_secrets(&config, &dir, storage)
    })
    .await
    .map_err(|e| anyhow::anyhow!("the execution backend could not be resolved: {e}"))
}

/// B3: dispatches a validated tool call through the permission layer.
///
/// Extracted from the inline task body so the schema-validation gate and the
/// permission checks live in one readable place. The behaviour is unchanged
/// from the previous inline implementation.
#[allow(clippy::too_many_arguments, clippy::fn_params_excessive_bools)]
pub(crate) async fn dispatch_tool_with_permissions(
    tool: &std::sync::Arc<dyn crate::tool::Tool>,
    tool_input: Value,
    tc: &crate::session::history::PendingToolCall,
    tool_ctx: &ToolContext,
    permission_checker: &Arc<parking_lot::RwLock<crate::permission::PermissionChecker>>,
    event_bus: &Arc<EventBus>,
    session_id_for_perm: &str,
    auto_approve: Option<bool>,
    checkpoint_forced: bool,
    checkpoint_timeout_secs: u64,
    // SEC-codemason-agent-001 (SECTASKS T-007): `true` when a `pre_tool_use` hook
    // explicitly approved this call. Checked against the policy verdict below
    // so a hook can satisfy an `Ask` but never override an explicit `Deny`.
    hook_approved: bool,
    // T-015 (FR-006, FR-017): `true` when the LLM security analyzer returned an
    // `allow` verdict for this call. Merged with the hook approval into
    // `prompt_approved` below and applied with it: it can satisfy a bare `Ask`
    // but never override an explicit policy `Deny` or a forced
    // destructive-action checkpoint.
    security_approved: bool,
    // `true` when this call is a write-capable tool in an unattended sub-agent
    // run: the automatic sub-agent YOLO scope
    // ([`subagent_yolo_bypasses_prompt`]). Threaded to every
    // `check_permission_with_prompt` call below, including the per-sub-command
    // ones a `Bash` call raises.
    subagent_yolo: bool,
) -> anyhow::Result<crate::tool::ToolOutput> {
    let perm_category = tool.permission_category();
    if perm_category.is_empty() || perm_category == "none" {
        return dispatch_tool_leaf(tool, tool_input, tool_ctx).await;
    }
    let resource = extract_resource_from_input(&tool_input, &tc.name);
    // SEC-codemason-agent-001 (SECTASKS T-007): a `pre_tool_use` hook approval,
    // like the security analyzer's, may satisfy a bare `Ask` in place of the
    // prompt. The permission layer applies it only after the directory
    // denylist and the policy rules, so it never overrides an explicit `Deny`
    // or a forced destructive-action checkpoint, and it is decided before the
    // prompt, so a refusal at the prompt stands.
    let prompt_approved = hook_approved || security_approved;
    // Every prompt raised below carries the call and the input it will run
    // with (after any hook), so the frontend previews exactly what is asked.
    let call = codemason_types::event::PermissionToolCall {
        id: tc.id.clone(),
        name: tc.name.clone(),
        input: tool_input.clone(),
        note: crate::session::permissions::question_note(),
    };
    if tc.name == "Bash" {
        let sub_commands = split_bash_command(&resource);
        use codemason_tools_core::bash::is_safe_command;
        // SEC-011: judge the *full* sub-command, not its first token. Passing
        // only `extract_command_name(cmd)` let `ls & rm -rf docs/` through on the
        // `ls` prefix; `is_safe_command` inspects the whole string for a
        // separator, so the compound statement is correctly held for a prompt.
        let all_safe = sub_commands.iter().all(|cmd| is_safe_command(cmd));
        if all_safe {
            return dispatch_tool_leaf(tool, tool_input, tool_ctx).await;
        }
        let mut all_approved = true;
        for sub_cmd in &sub_commands {
            let cmd_name = extract_command_name(sub_cmd);
            let permission_action = crate::session::permissions::check_permission_for_call(
                call.clone(),
                check_permission_with_prompt(
                    permission_checker,
                    event_bus,
                    session_id_for_perm,
                    perm_category,
                    &cmd_name,
                    &tc.name,
                    auto_approve,
                    Some(&tool_ctx.canonical_cache),
                    checkpoint_forced,
                    checkpoint_timeout_secs,
                    prompt_approved,
                    subagent_yolo,
                    &tool_ctx.working_dir,
                ),
            )
            .await;
            match permission_action {
                Ok(crate::permission::PermissionAction::Allow) => continue,
                Ok(
                    crate::permission::PermissionAction::Deny
                    | crate::permission::PermissionAction::Ask,
                )
                | Err(_) => {
                    all_approved = false;
                    break;
                }
            }
        }
        if all_approved {
            return dispatch_tool_leaf(tool, tool_input, tool_ctx).await;
        }
        return Err(anyhow::anyhow!(
            "Permission denied for one or more sub-commands"
        ));
    }
    // A call is checked once per file it touches, like a `Bash` call per
    // sub-command, so a rule or grant for one file never covers another.
    for resource in
        crate::session::permissions::call_resources(perm_category, tool.name(), &tool_input)
    {
        permit_resource(
            &call,
            permission_checker,
            event_bus,
            session_id_for_perm,
            &resource,
            &tc.name,
            auto_approve,
            tool_ctx,
            checkpoint_forced,
            checkpoint_timeout_secs,
            prompt_approved,
            subagent_yolo,
        )
        .await?;
    }
    dispatch_tool_leaf(tool, tool_input, tool_ctx).await
}

/// Ask the permission layer for one resource of a non-`Bash` call; `Ok(())`
/// only when it is allowed.
///
/// The arguments are those of [`dispatch_tool_with_permissions`], whose
/// comments describe them, plus the `call` attached to any prompt and the
/// `resource` being checked.
///
/// # Errors
///
/// Returns the denial reason (the checkpoint explanation for a forced
/// destructive-action checkpoint) when the resource is refused, and an error
/// when the verdict never resolved.
#[allow(clippy::too_many_arguments, clippy::fn_params_excessive_bools)]
async fn permit_resource(
    call: &codemason_types::event::PermissionToolCall,
    permission_checker: &Arc<parking_lot::RwLock<crate::permission::PermissionChecker>>,
    event_bus: &Arc<EventBus>,
    session_id_for_perm: &str,
    resource: &crate::session::permissions::CallResource,
    tool_name: &str,
    auto_approve: Option<bool>,
    tool_ctx: &ToolContext,
    checkpoint_forced: bool,
    checkpoint_timeout_secs: u64,
    prompt_approved: bool,
    subagent_yolo: bool,
) -> anyhow::Result<()> {
    let permission_action = crate::session::permissions::check_permission_for_call(
        call.clone(),
        crate::session::permissions::check_resource_with_prompt(
            permission_checker,
            event_bus,
            session_id_for_perm,
            resource,
            tool_name,
            auto_approve,
            Some(&tool_ctx.canonical_cache),
            checkpoint_forced,
            checkpoint_timeout_secs,
            prompt_approved,
            subagent_yolo,
            &tool_ctx.working_dir,
        ),
    )
    .await;
    match permission_action {
        Ok(crate::permission::PermissionAction::Allow) => Ok(()),
        Ok(crate::permission::PermissionAction::Deny) => {
            // T-010 (FR-015): when the denial comes from a forced
            // destructive-action checkpoint (timeout or refusal), surface
            // the checkpoint explanation so the model understands the
            // safe-default intervention.
            if checkpoint_forced {
                Err(anyhow::anyhow!(
                    crate::session::permissions::checkpoint_reason(tool_name, &resource.text)
                ))
            } else {
                Err(anyhow::anyhow!("Permission denied by user or policy"))
            }
        }
        // FR-013 (T-016): an `Ask` that survived the permission layer is one
        // whose verdict never resolved - the layer either prompts and returns a
        // decision or turns a timeout into a `Deny`. It is refused here as an
        // error, never reported as a success, so the tool phase can only append
        // a denial observation and never an unapproved call's output. (The tool
        // phase separately refuses an append for a call the tracker still names
        // unresolved; see `result_is_appendable`.)
        Ok(crate::permission::PermissionAction::Ask) => Err(anyhow::anyhow!(
            "Permission check returned Ask (internal error)"
        )),
        Err(e) => Err(e),
    }
}

/// The cache key for [`SessionProcessor::cached_tool_definitions`] (FR-015).
///
/// The tool-registry version alone does not describe the outbound list: the
/// `tools.expose_alias_names` switch and the turn's alias table both change which
/// names the list carries while the registry is untouched, so all three are part
/// of the key and a config change takes effect on the next call.
///
/// The fourth element is the adopted-set fingerprint (spec `metatoolspec`
/// FR-003, FR-008): in lazy mode the outbound list is the adopted set's order,
/// and a `load_tools` call appends a block and bumps the fingerprint, so a
/// cached array built before the load can never be served after it.
type ToolDefinitionCacheKey = (u64, bool, AliasTable, AdoptedFingerprint);

/// The adopted-set fingerprint that is part of `ToolDefinitionCacheKey`
/// (spec `metatoolspec` FR-003, FR-008).
///
/// `epoch` identifies the cache epoch (FR-016) and `order` hashes the adopted
/// names in outbound order (the base set then each loaded block), so a load -
/// which appends to that order inside the same epoch - changes the fingerprint
/// too. The default is `epoch: 0, order: 0`: no adopted set (lazy mode `off`),
/// which a real set can never collide with because its epoch starts at 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AdoptedFingerprint {
    /// The adopted set's epoch (0 when the session has no set).
    epoch: u64,
    /// Hash of the adopted names in outbound order (0 when there is no set).
    order: u64,
}

impl AdoptedFingerprint {
    /// The fingerprint of `set`, or the default when the session has no set.
    fn of(set: Option<&crate::tool::lazy_load::AdoptedSet>) -> Self {
        let Some(set) = set else {
            return Self::default();
        };
        use std::hash::{Hash as _, Hasher as _};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for name in set.names() {
            name.hash(&mut hasher);
        }
        Self {
            epoch: set.epoch(),
            order: hasher.finish(),
        }
    }
}

/// A project's own MCP client and the tool registry its sessions use
/// (spec MULTISESSION M8).
///
/// The registry is the processor's base registry without the launch
/// project's MCP tools, plus the tools of this project's servers. It is
/// rebuilt whenever the base registry changes (a plugin, skill or connector
/// registered a tool at runtime).
pub struct ProjectToolRegistry {
    /// The project's MCP client (its configured servers only).
    pub client: Arc<tokio::sync::RwLock<crate::mcp::McpClient>>,
    /// The bridged tools of the project's connected servers.
    pub wrappers: Vec<Arc<dyn crate::tool::Tool>>,
    /// The registry the project's turns read.
    pub registry: Arc<ToolRegistry>,
    /// The base registry version `registry` was built from.
    pub base_version: u64,
}

impl std::fmt::Debug for ProjectToolRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProjectToolRegistry")
            .field("wrappers", &self.wrappers.len())
            .field("base_version", &self.base_version)
            .finish_non_exhaustive()
    }
}

/// Builds a project registry: every base tool that is not an MCP wrapper,
/// plus `wrappers`.
fn build_project_registry(
    base: &ToolRegistry,
    wrappers: &[Arc<dyn crate::tool::Tool>],
) -> Arc<ToolRegistry> {
    let registry = ToolRegistry::new_sharing_lazy_state(base);
    for tool in base.all_tools() {
        if tool.mcp_wrapper_info().is_none() {
            registry.register(tool);
        }
    }
    for wrapper in wrappers {
        registry.register(Arc::clone(wrapper));
    }
    Arc::new(registry)
}

/// `base` without the tools of MCP servers that `own` does not have switched on
/// and defined as they run; `base` itself when there are none.
///
/// The servers of plugins and connectors go too: no config defines them.
fn own_servers_only(
    base: Arc<ToolRegistry>,
    own: &HashMap<String, codemason_config::McpServerConfig>,
) -> Arc<ToolRegistry> {
    let tools = base.all_tools();
    if tools.iter().all(|tool| tool.mcp_wrapper_info().is_none()) {
        return base;
    }
    let ledger = crate::mcp::McpEnableLedger::load();
    let registry = ToolRegistry::new_sharing_lazy_state(&base);
    for tool in tools {
        let is_own = tool.mcp_wrapper_info().is_none_or(|(server, _)| {
            tool.mcp_server_config()
                .zip(own.get(server))
                .is_some_and(|(running, own)| {
                    crate::mcp::is_server_enabled(own, &ledger, server) && running.same_server(own)
                })
        });
        if is_own {
            registry.register(tool);
        }
    }
    Arc::new(registry)
}

/// Drives the agentic conversation loop for a single session.
///
/// Holds shared references to the session manager, LLM provider registry,
/// tool registry, permission checker, and event bus.
pub struct SessionProcessor {
    /// Manages session persistence and lifecycle.
    pub session_manager: Arc<SessionManager>,
    /// Registry of available LLM providers.
    pub provider_registry: Arc<ProviderRegistry>,
    /// Registry of available tools the agent may invoke.
    pub tool_registry: Arc<ToolRegistry>,
    /// Checks whether a tool invocation is permitted.
    pub permission_checker: Arc<parking_lot::RwLock<PermissionChecker>>,
    /// Bus for broadcasting session and processing events.
    pub event_bus: Arc<EventBus>,
    /// Optional agent manager for sub-agent spawning (F13/F14).
    /// Uses `OnceLock` to break the circular dependency with `AgentManager`.
    pub agent_manager: std::sync::OnceLock<Arc<crate::task::AgentManager>>,
    /// The team runtimes this session processor drives, one per team name,
    /// so several teams can run at once.
    pub team_managers: crate::team::TeamManagers,
    /// M8-T1: cache for `resolve_team_context_for_session`. Maps session id
    /// -> `(TeamContext, Instant)` with a 5-second TTL. Invalidated on team
    /// create/join/leave. Avoids scanning every team directory on every
    /// message (O(teams) -> O(1) amortised).
    pub team_context_cache: std::sync::Arc<
        parking_lot::RwLock<
            std::collections::HashMap<String, (crate::tool::TeamContext, std::time::Instant)>,
        >,
    >,
    /// Tool-repeat guard (FR-044): per-session trackers for consecutive
    /// identical tool calls. After [`TOOL_REPEAT_LIMIT`] identical calls the
    /// guard prompts the user (primary runs) or denies the call with a
    /// corrective observation (subagent / auto-approve runs).
    ///
    /// [`TOOL_REPEAT_LIMIT`]: crate::session::permissions::TOOL_REPEAT_LIMIT
    pub tool_repeat_guard: std::sync::Arc<
        parking_lot::Mutex<HashMap<String, crate::session::permissions::RepeatTracker>>,
    >,
    /// Optional MCP client for dynamic MCP tool registration.
    /// Set once after startup via [`SessionProcessor::set_mcp_client`].
    pub mcp_client: std::sync::OnceLock<Arc<tokio::sync::RwLock<crate::mcp::McpClient>>>,
    /// Whether the launch servers of [`Self::mcp_client`] are still connecting.
    pub mcp_launch: crate::mcp::launch::McpLaunch,
    /// The connector lifecycle session, owned here so a `/connectors
    /// enable|connect` invocation drives the same tracked connectors
    /// session-start loaded (spec `connectors` T-008; FR-008, FR-012, FR-013,
    /// FR-018, FR-019).
    ///
    /// `codemason-agent` must not depend on `codemason-connectors`, so the session is
    /// type-erased: the owner stores an `Arc<dyn Any + Send + Sync>` and callers
    /// downcast through [`connector_session`](Self::connector_session).
    pub connector_session: tokio::sync::RwLock<Option<Arc<dyn std::any::Any + Send + Sync>>>,
    /// The live connector lifecycle snapshot (`connected` / `errored` and the
    /// per-server tool lists) behind `/connectors list` (FR-009).
    ///
    /// Also type-erased as an `Arc<dyn Any + Send + Sync>` holding a
    /// `Vec<ConnectorStatus>`; `None` means no session has loaded the connectors
    /// yet, so a list render falls back to the persisted store state.
    pub connector_statuses: tokio::sync::RwLock<Option<Arc<dyn std::any::Any + Send + Sync>>>,
    /// Optional code index for codebase search and symbol lookup.
    /// Uses `OnceLock` so it can be set after the processor is constructed.
    /// This is the launch project's index; see [`Self::code_index_for`].
    pub code_index: std::sync::OnceLock<Arc<codemason_codeindex::CodeIndex>>,
    /// Code indexes of other open projects, keyed by project root
    /// (`codemason_storage::project_root`). Registered and released by the
    /// surface that owns the sessions (spec MULTISESSION M8).
    ///
    /// `Some(index)` is a project's open index. `None` records that the
    /// project's index was explicitly disabled (see
    /// [`Self::disable_project_code_index`]), which keeps a disabled launch
    /// project from being served the immutable [`Self::code_index`] fallback.
    pub project_code_indexes: parking_lot::Mutex<
        std::collections::HashMap<PathBuf, Option<Arc<codemason_codeindex::CodeIndex>>>,
    >,
    /// MCP server notifications (piegap FR-003): every MCP client this
    /// processor owns or is given forwards into it, and the app drains it.
    pub mcp_notifications: crate::mcp::notify::McpNotificationQueue,
    /// MCP clients and tool registries of other open projects that have
    /// their own MCP configuration, keyed by project root
    /// (spec MULTISESSION M8).
    pub project_tool_registries:
        parking_lot::Mutex<std::collections::HashMap<PathBuf, ProjectToolRegistry>>,
    /// The plugin hosts of the open projects (spec `plugins` FR-008).
    pub plugin_hosts: crate::plugin_host::PluginHosts,
    /// Optional background task service for the `bg` tool (M3).
    /// Uses `OnceLock` so it can be set after storage is created.
    pub bg_service: std::sync::OnceLock<Arc<crate::background::BackgroundTaskService>>,
    /// Active spec ID for context injection into agent prompts.
    /// Set via `/spec activate` in the TUI or via programmatic API.
    pub active_spec: tokio::sync::RwLock<Option<String>>,
    /// Optional spec manager for reading and updating specifications.
    /// Uses `OnceLock` so it can be set after the processor is constructed.
    pub spec_manager: std::sync::OnceLock<Arc<codemason_specs::SpecManager>>,
    /// Cached tool definitions for the agent loop. Populated after MCP client
    /// registration via [`set_mcp_client`](Self::set_mcp_client) and invalidated when tools change.
    ///
    /// FR-015: the entry is keyed by `(tool-registry version,
    /// expose_alias_names, the alias table)`, because the advertising switch and
    /// the alias table change the outbound list without a tool being registered.
    pub cached_tool_definitions:
        parking_lot::RwLock<Option<(ToolDefinitionCacheKey, Arc<Vec<ToolDefinition>>)>>,
    /// Cached tool *names* for the `ToolsSent` event (PERF-003).
    ///
    /// Mirrors [`cached_tool_definitions`]: the comma-joined name list is built
    /// once when the definitions cache is populated and reused on every loop
    /// step, avoiding the 111-String-per-step allocation on the hot path.
    /// Invalidated together with `cached_tool_definitions` by
    /// [`invalidate_tool_cache`](codemason_llm::providers::tool_cache::invalidate_tool_cache).
    ///
    /// [`cached_tool_definitions`]: Self::cached_tool_definitions
    pub cached_tool_names: parking_lot::RwLock<Option<Arc<[String]>>>,
    /// Cached total serialised byte size of the cached tool definitions
    /// (P-7 / PERF-014). Populated alongside `cached_tool_definitions` so
    /// the per-step request-size estimate can reuse the sum instead of
    /// re-serialising ~111 `ToolDefinition::parameters` JSON schemas on every
    /// step. Invalidated together with `cached_tool_definitions` by
    /// [`invalidate_tool_cache`](codemason_llm::providers::tool_cache::invalidate_tool_cache).
    pub cached_tool_definition_bytes: parking_lot::RwLock<Option<u64>>,
    /// H2: cache of warm LLM clients keyed by `provider/model`. Providers
    /// rebuild their `reqwest::Client` (and thus their connection pool / TLS /
    /// keep-alive state) inside `create_client`, which `prepare_client` used
    /// to call on every turn. Caching the resulting `Arc<dyn LlmClient>` here
    /// lets a session reuse one warm client across all its turns and loop
    /// steps instead of re-establishing connections each time.
    ///
    /// Each entry carries a fingerprint of the credentials it was built with
    /// ([`CachedLlmClient`]), so a rotated API key or a changed base URL
    /// rebuilds the client instead of reusing the old one.
    pub llm_client_cache: parking_lot::RwLock<std::collections::HashMap<String, CachedLlmClient>>,
    /// LLM stream configuration (timeouts, retries, backoff).
    pub stream_config: crate::StreamConfig,
    /// Memory extraction engine for automatic memory candidate generation.
    pub extraction_engine: std::sync::OnceLock<Arc<crate::memory::ExtractionEngine>>,
    /// Auto-approve all permissions without prompting (set by --yes / --no-prompt CLI flag).
    pub auto_approve: bool,
    /// Cached per-component system-prompt builders (FR-008, FR-009).
    ///
    /// Sharing a single cache across all turns of a session lets the tool
    /// definitions and the code-index guidance be computed at most once per
    /// process-user-message, instead of once per step.  Treated as a best-effort cache: a miss is always
    /// acceptable, the cache exists only to skip the work when inputs are
    /// unchanged.
    pub system_prompt_cache: parking_lot::RwLock<Option<Arc<SystemPromptCache>>>,
    /// Read timestamps (mtime in milliseconds since UNIX epoch) for files
    /// that have been read by this session. Shared with edit tools via
    /// [`crate::tool::ToolContext`] so they can detect stale-file edits
    /// (editrenewal FR-003).
    pub read_timestamps: Arc<RwLock<HashMap<PathBuf, u64>>>,
    /// P-2: cache of the resolved [`codemason_config::Config`] keyed by the
    /// modification times of every config file that contributed to it. The
    /// config is immutable for the lifetime of a session, so re-reading
    /// `codemason.json` from disk on every `process_user_message` call is pure
    /// I/O. This cache reloads only when one of the contributing files
    /// changes on disk (or when an environment-variable override
    /// (`CODEMASON_CONFIG` / `CODEMASON_CONFIG_CONTENT`) is present, which
    /// disables the cache because env vars have no mtime to track).
    pub cached_config: parking_lot::Mutex<Option<CachedConfig>>,
    /// Per-session cache of invoked skill bodies (FR-008).
    ///
    /// Maps skill name -> processed body text. Populated on demand when a skill
    /// is invoked, so repeated invocations of the same skill within a session
    /// avoid re-reading the `SKILL.md` body from disk. The cache is a
    /// best-effort optimisation: a miss simply triggers a fresh load.
    pub skill_body_cache: Arc<RwLock<HashMap<String, String>>>,
    /// Optional activity-log store for agent execution events.
    ///
    /// Set once after construction via [`SessionProcessor::set_activity_log`],
    /// matching the `OnceLock` pattern used by `code_index`, `bg_service`,
    /// etc. Recording is gated at call sites by
    /// [`codemason_config::activity_log::is_enabled`] so that `/alog off`
    /// suppresses all writes without unwiring the handle.
    ///
    /// PERF-040: when a store is wired, a single background writer task
    /// ([`SessionProcessor::start_activity_writer`]) owns it and serialises
    /// `ActivityLog::append` calls from all sessions over one
    /// `std::sync::Mutex<Connection>`, draining them with `recv_many` so N
    /// per-event `spawn_blocking`s collapse into one blocking thread. When no
    /// store is wired the writer is absent; `record_activity_event` is then a
    /// no-op and never spawns a task.
    pub activity_log: std::sync::OnceLock<Arc<codemason_storage::ActivityLog>>,
    /// PERF-040: the per-process activity-log writer task handle plus the
    /// channel every `record_activity_event` clone sends its append closure
    /// over. `start_activity_writer` initialises it once with the wired store;
    /// the `Option` is `None` until then (and forever when logging is off).
    pub activity_log_tx: tokio::sync::Mutex<
        Option<
            tokio::sync::mpsc::UnboundedSender<
                Box<dyn FnOnce(&codemason_storage::ActivityLog) + Send + 'static>,
            >,
        >,
    >,
    /// C-001: cached skill registry keyed by the mtimes of the scanned
    /// skill directories plus the `extra_dirs` list. `SkillRegistry::load`
    /// scans the ordered roots from `skill::loader::discovery_roots` - including
    /// the AgentSkills `.agents/skills/` project and `~/.agents/skills/` user
    /// directories (FR-005) - and does synchronous `std::fs` walks +
    /// `serde_norway` parses across up to 8 directories on every turn; caching it
    /// here (invalidated when any contributing directory's mtime changes)
    /// eliminates that per-turn disk I/O.
    pub skill_registry_cache: parking_lot::Mutex<Option<CachedSkillRegistry>>,
    /// Active goal-driven loop runs (spec `agentloop`), keyed by session id.
    ///
    /// Set via [`SessionProcessor::start_loop`] when a loop is launched with
    /// `/loop`, and removed when it ends or pauses. Plain chat
    /// turns have no entry and behave exactly as before; loop runs enforce
    /// the loop stop conditions (FR-010, FR-013, FR-014) in the agent loop.
    pub active_loops: tokio::sync::RwLock<HashMap<String, crate::session::loop_state::LoopTracker>>,
    /// The [`LoopSpec`] of each active goal-driven loop run, keyed by session
    /// id (spec `agentloop` T-009).
    ///
    /// Maintained alongside [`SessionProcessor::active_loops`]: inserted by
    /// [`SessionProcessor::start_loop`], removed on termination and by
    /// [`SessionProcessor::clear_loop`]. The permission layer consults the
    /// spec before every tool execution to enforce the loop's tool-set
    /// restriction (FR-008/FR-009), read-only constraints (FR-021), and
    /// scope boundaries (FR-022) - denials return observations to the model.
    /// T-003: the stored spec carries the resolved budgets (spec value or
    /// the `loop` config default) so consumers see effective limits.
    pub active_loop_specs:
        tokio::sync::RwLock<HashMap<String, Arc<crate::session::loop_state::LoopSpec>>>,
    /// FR-016 (T-011): the human-interrupt flag for each active goal-driven
    /// loop run, keyed by session id. Raised by
    /// [`SessionProcessor::request_loop_interrupt`] (the TUI `Esc` path) and
    /// consulted at every inter-stage safe point in the agent loop; a set
    /// flag stops the run with [`StopCondition::HumanIntervention`]
    /// (termination status `interrupted`). Created by
    /// [`SessionProcessor::start_loop`], removed on termination and by
    /// [`SessionProcessor::clear_loop`].
    ///
    /// [`StopCondition::HumanIntervention`]:
    /// crate::session::loop_state::StopCondition::HumanIntervention
    pub active_loop_interrupts: parking_lot::RwLock<HashMap<String, Arc<AtomicBool>>>,
    /// FR-018 (T-012): the pre-loop workspace capture of each goal-driven
    /// loop run, keyed by session id. Armed lazily by
    /// [`SessionProcessor::ensure_pre_loop_capture`] immediately before the
    /// loop's first write action, consulted on termination to compute the
    /// change summary ([`Event::LoopChangeSummary`], FR-019), and consumed
    /// by the rollback flow ([`SessionProcessor::rollback_loop`], FR-020).
    /// Survives termination until rollback or an explicit
    /// [`SessionProcessor::clear_loop`] so the post-loop rollback offer can
    /// still restore it.
    pub active_loop_captures:
        tokio::sync::RwLock<HashMap<String, crate::session::loop_capture::LoopCapture>>,
    /// Terminal [`FinishReason`] of the most recently ended `MessageEnd` on
    /// each session, recorded right before the event is published so parent
    /// contexts (the task registry's `SubagentComplete` publisher, team
    /// telemetry) can report the real loop outcome instead of a hard-coded
    /// `"stop"`. Inserted at every turn finalise; cleared at run entry.
    pub last_message_end_reason:
        std::sync::RwLock<HashMap<String, codemason_types::event::FinishReason>>,
    /// The tool calls whose permission verdict has not resolved, per session
    /// (FR-013 of spec `uniformtools`).
    ///
    /// The dispatch pipeline's permission stage marks a call unresolved
    /// immediately before a prompt is published and settles it when the verdict
    /// resolves, so [`SessionProcessor`] never appends a tool result for a call
    /// that is still awaiting approval. Holding the tracker here - rather than
    /// inside one call's dispatch - is what makes it a *state* the tool phase can
    /// read rather than a property of one call's local flow; see
    /// [`crate::session::pending`].
    pub pending_verdicts: crate::session::pending::PendingVerdicts,
    /// That the running loops are in the database, and the requests to pause
    /// them.
    pub loop_store: Arc<crate::session::loop_store::LoopStore>,
}

/// C-001: a cached [`crate::skill::SkillRegistry`] plus the inputs used to
/// build it. `working_dir`, `extra_dirs`, and the mtimes of every skill
/// directory are recorded so the cache reloads only when a skill directory
/// changes on disk (a new `SKILL.md` or subdirectory updates its parent's
/// mtime).
#[derive(Clone)]
pub struct CachedSkillRegistry {
    /// The loaded registry.
    pub registry: crate::skill::SkillRegistry,
    /// `(directory, mtime)` pairs for every scanned skill directory; `None`
    /// records that the directory did not exist, so its later appearance
    /// invalidates the cache.
    pub dir_mtimes: Vec<(PathBuf, Option<std::time::SystemTime>)>,
    /// The `extra_dirs` config list used to build the registry.
    pub extra_dirs: Vec<String>,
    /// The working directory the registry was built for.
    pub working_dir: PathBuf,
}

/// P-2: the cached resolved config plus the inputs used to build it.
///
/// `file_mtines` records `(path, mtime)` for every entry in
/// [`Config::config_paths`]. The cache is valid while none of those mtimes
/// change. `env_overrides_present` records whether either
/// `CODEMASON_CONFIG` or `CODEMASON_CONFIG_CONTENT` was set at load time - when
/// set, the cache is bypassed on the next load because env vars have no
/// mtime to track.
///
/// [`Config::config_paths`]: codemason_config::config::Config::config_paths
#[derive(Clone)]
pub struct CachedConfig {
    /// The resolved configuration wrapped in `Arc` for cheap cloning.
    pub config: Arc<codemason_config::Config>,
    /// `(path, mtime)` pairs for each config file that could contribute,
    /// including the ones that did not exist when loaded (`None`), so a newly
    /// created config file invalidates the cache.
    pub file_mtimes: Vec<(PathBuf, Option<std::time::SystemTime>)>,
    /// Whether env-var overrides were present when this entry was built.
    pub env_overrides_present: bool,
    /// Why loading failed; [`Self::config`] is then only the user-global config.
    pub load_error: Option<String>,
}

/// Serializes the loop-state map transitions.
///
/// `active_loops`, `active_loop_specs`, `active_loop_interrupts` and
/// `active_loop_captures` are four maps that must describe the same run. A
/// start and a termination that interleave across separate locks can remove a
/// new run's spec while its tracker stays, which would silently disable the
/// loop's permission restrictions. Every transition that inserts or removes a
/// run's entries holds this one async mutex.
async fn loop_state_guard() -> tokio::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await
}

/// The user-global config alone, used when the layered load fails.
///
/// Falling back to `Config::default()` on a malformed project config would
/// drop the user's global permission deny rules and hooks: repository content
/// could then weaken the policy merely by shipping broken JSON. Instead load
/// the user-global file (which is trusted) without the project overlay.
fn fallback_global_config() -> codemason_config::Config {
    let Some(path) = codemason_config::Config::global_config_path() else {
        return codemason_config::Config::default();
    };
    if !path.exists() {
        return codemason_config::Config::default();
    }
    match codemason_config::Config::load_file(&path) {
        Ok(overlay) => {
            config_loaded(&path);
            let base = codemason_config::Config::default();
            codemason_config::Config::merge(base, overlay)
        }
        Err(e) => {
            let message = "user-global config failed to load; using built-in defaults";
            config_broken(&path, &e, message);
            codemason_config::Config::default()
        }
    }
}

/// `config` with the `dirs` section of the `--config` file, if the process was
/// started with one: the folders it permits, and not those of the user config.
/// A file that cannot be read permits none.
fn with_dirs_in_force(mut config: codemason_config::Config) -> codemason_config::Config {
    let Some(file) = codemason_config::Config::config_write_target() else {
        return config;
    };
    config.dirs = match codemason_config::Config::load_file(&file) {
        Ok(explicit) => {
            config_loaded(&file);
            explicit.dirs
        }
        Err(e) => {
            config_broken(&file, &e, "the --config file cannot be loaded");
            codemason_config::Config::default().dirs
        }
    };
    config
}

/// The end to record of a turn that ended with `reason`, where `cut_off` cut it
/// off and `reason` may not say so.
fn recorded_end(reason: &FinishReason, cut_off: Option<CutOff>) -> FinishReason {
    match cut_off {
        None => reason.clone(),
        Some(_) if *reason == FinishReason::Cancelled => reason.clone(),
        Some(CutOff::StepLimit | CutOff::ReplyLength) => FinishReason::Truncation,
        Some(CutOff::ContextWindow) => FinishReason::ContextWindow,
        Some(CutOff::Blocked) => FinishReason::ContentFilter,
    }
}

/// Names the config of the folder the process was launched in, in the log.
const LAUNCH_CONFIG: &str = "launch folder";

const CONFIG_LOAD_FAILED: &str = "config load failed; using user-global config only";

/// The configs whose last load failed, by their file or folder, each with its
/// error. One for the process, as its log is.
static BROKEN_CONFIGS: LazyLock<parking_lot::Mutex<HashMap<PathBuf, String>>> =
    LazyLock::new(parking_lot::Mutex::default);

/// Logs that the config of `place` cannot be loaded, as `message`. A config is
/// read again and again, for some views and the scheduled jobs twice a minute,
/// so the same `error` is a warning only the first time.
fn config_broken(place: &Path, error: &anyhow::Error, message: &str) {
    let text = format!("{error:#}");
    let known = BROKEN_CONFIGS
        .lock()
        .insert(place.to_path_buf(), text.clone());
    if known.as_ref() == Some(&text) {
        tracing::debug!(%error, place = %place.display(), "{message}");
    } else {
        tracing::warn!(%error, place = %place.display(), "{message}");
    }
}

/// Notes that the config of `place` was loaded: if it breaks again, that is news.
fn config_loaded(place: &Path) {
    BROKEN_CONFIGS.lock().remove(place);
}

impl SessionProcessor {
    /// Bind a [`TeamManager`](crate::team::TeamManager) for the team this
    /// session leads, if no manager is bound yet.
    ///
    /// The TUI binds one when it sees a team created; the other entry points
    /// (`run`, `serve`, ACP) had nothing that did, so `team_spawn` there could
    /// never start a teammate. This runs before tool dispatch. A manager whose
    /// team is gone is unbound; a live manager of another team is kept, so
    /// concurrent sessions leading different teams do not fight over the slot.
    /// It is a no-op when the manager already drives this session's team, when
    /// the session leads no team, or when
    /// no [`AgentManager`](crate::task::AgentManager) is wired (it supplies the
    /// owning `Arc` of this processor that a `TeamManager` needs). Members left
    /// in `Spawning` (queued by blueprint seeding before the runtime existed)
    /// are reconciled, and the watchdog is started.
    ///
    /// # Arguments
    /// * `team_context` - the session's resolved team identity, if any.
    /// * `working_dir` - the session's working directory (team discovery root).
    /// * `model` - the lead's active model, inherited by reconciled teammates.
    pub fn ensure_team_manager(
        &self,
        team_context: Option<&crate::tool::TeamContext>,
        working_dir: &std::path::Path,
        model: &crate::agent::ModelRef,
    ) {
        let Some(tc) = team_context.filter(|tc| tc.is_lead) else {
            return;
        };
        // Drop managers whose team was closed, deleted or cleaned up. Live
        // managers of other teams are never touched.
        for gone in self.team_managers.prune_stale() {
            tracing::info!(team = %gone.team_name, "unbinding the TeamManager of a team that is gone");
        }
        // Team context resolves only `Active` teams, so a manager already
        // bound for this session's team is live: nothing to do. One of another
        // team with that name stays bound too; see `team_manager_in`.
        if self.team_managers.get(&tc.team_name).is_some() {
            return;
        }
        let Some(agent_manager) = self.agent_manager.get() else {
            return;
        };
        let Ok(store) = crate::team::TeamStore::load_by_name(&tc.team_name, working_dir) else {
            return;
        };
        // A team a teardown has disbanded must not get a runtime: binding one
        // here would start its watchdog and reconciler over a directory the
        // teardown is about to remove. The teardown writes `Disbanded` under
        // the config lock before `remove_dir_all`, so this read either sees the
        // disbanded status or the spawn gate in `spawn_teammate_internal` does.
        if !store.config.status.accepts_new_work() {
            tracing::info!(
                team = %tc.team_name,
                status = store.config.status.as_str(),
                "not binding a TeamManager for a team that cannot take on work"
            );
            return;
        }
        // An error means that the team was replaced since it was loaded.
        let Ok(mut manager) = crate::team::TeamManager::try_new(
            tc.team_name.clone(),
            store.config.lead_session_id.clone(),
            store.dir.clone(),
            Arc::clone(agent_manager.processor()),
            self.event_bus.clone(),
            crate::team::manager::AdoptTeam::Refuse,
        ) else {
            return;
        };
        manager.active_model = Some(model.clone());
        let manager = manager.into_arc();
        // `bind` refuses a live manager for the same team, so one another
        // session bound in the meantime wins and this one is dropped unused.
        if self.team_managers.bind(Arc::clone(&manager)).is_ok() {
            tracing::info!(team = %tc.team_name, "TeamManager bound for the lead session");
            Arc::clone(&manager).reconcile_spawning_members();
            manager.start_watchdog();
        }
    }

    /// The bound manager of the team `team_name` that a session in `working_dir`
    /// means.
    ///
    /// Managers are bound by team name, and two folders can each have a team of
    /// one name. The manager of the other folder's team would start teammates
    /// below that team's lead, under the rules that hold there.
    fn team_manager_in(
        &self,
        team_name: &str,
        working_dir: &std::path::Path,
    ) -> Option<Arc<crate::team::TeamManager>> {
        use crate::tool::TeamManagerInterface as _;
        let manager = self.team_managers.get(team_name)?;
        crate::team::find_team_dir(working_dir, team_name)
            .is_none_or(|dir| manager.manages(&dir))
            .then_some(manager)
    }

    /// The team context a tool step runs with.
    ///
    /// The turn resolves the session's team context once, at its start. A
    /// background team-leader runs its whole job in one turn, so after its own
    /// `team_create` that snapshot stays `None` and the new team's runtime is
    /// never bound: every later `team_spawn` failed. A step that calls any
    /// `team_*` tool therefore re-reads the team context from disk; other
    /// steps keep the turn's snapshot and do no disk read.
    ///
    /// # Arguments
    /// * `turn_context` - the team context resolved at turn start.
    /// * `session_id` - the session running the step.
    /// * `working_dir` - the session's working directory (team discovery root).
    /// * `tool_names` - the names of the tools the step calls.
    ///
    /// # Returns
    /// The freshly resolved context when the step calls a team tool, else
    /// `turn_context`.
    pub fn step_team_context<I, S>(
        &self,
        turn_context: Option<&Arc<crate::tool::TeamContext>>,
        session_id: &str,
        working_dir: &std::path::Path,
        tool_names: I,
    ) -> Option<Arc<crate::tool::TeamContext>>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        if tool_names
            .into_iter()
            .any(|name| name.as_ref().starts_with("team_"))
        {
            crate::session::history::resolve_team_context_for_session(session_id, working_dir)
        } else {
            turn_context.cloned()
        }
    }

    /// Set the activity-log store.
    ///
    /// Called once after construction (matching the `OnceLock` pattern for
    /// `code_index`, `bg_service`, etc.). Recording is gated at each call
    /// site by [`codemason_config::activity_log::is_enabled`], so the handle
    /// can be wired unconditionally and `/alog off` simply suppresses writes.
    pub fn set_activity_log(&self, log: Arc<codemason_storage::ActivityLog>) {
        let _ = self.activity_log.set(log);
    }

    /// PERF-040: start the background activity-log writer for the wired store.
    ///
    /// Spawns one task that owns the `ActivityLog` and drains every queued
    /// append closure, batching with `recv_many` so many events collapse into a
    /// single blocking-thread hop. Called once by the binary right after
    /// [`Self::set_activity_log`]; a no-op when no store is wired.
    pub async fn start_activity_writer(&self) {
        let Some(log) = self.activity_log.get().cloned() else {
            return;
        };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        *self.activity_log_tx.lock().await = Some(tx);
        tokio::spawn(async move {
            let mut batch: Vec<Box<dyn FnOnce(&codemason_storage::ActivityLog) + Send + 'static>> =
                Vec::with_capacity(64);
            loop {
                // Block for the first event, then opportunistically drain any
                // others that are already queued so a burst becomes one batch.
                match rx.recv_many(&mut batch, 64).await {
                    0 => break, // all senders dropped
                    _ => {}
                }
                if let Err(e) = tokio::task::spawn_blocking({
                    let log = log.clone();
                    let batch = std::mem::take(&mut batch);
                    move || {
                        for record in batch {
                            record(&log);
                        }
                    }
                })
                .await
                {
                    tracing::warn!(error = %e, "activity_log: writer task join failed");
                }
                batch.clear();
            }
        });
    }

    /// Fills in what `spec` leaves unset from the `loop` section of the config:
    /// a `None` budget means "the config default applies" (T-002 semantics).
    ///
    /// # Arguments
    ///
    /// * `spec` - what a loop is to be started with.
    ///
    /// # Returns
    ///
    /// The spec with the budgets the loop runs under.
    #[must_use]
    pub fn with_loop_defaults(&self, mut spec: LoopSpec) -> LoopSpec {
        let loop_defaults = self.load_config_cached().r#loop.clone();
        if spec.max_steps.is_none() {
            spec.max_steps = Some(loop_defaults.max_steps);
        }
        if spec.cost_limit.is_none() {
            spec.cost_limit = loop_defaults.cost_limit;
        }
        // Checkpoint-prompt timeout: a `None` spec value resolves to the
        // config default so `active_loop_specs` always holds the effective
        // value (the permission layer reads it from the spec).
        if spec.checkpoint_timeout_secs.is_none() {
            spec.checkpoint_timeout_secs = Some(loop_defaults.checkpoint_timeout_secs);
        }
        if spec.judge.is_none() {
            spec.judge = Some(loop_defaults.judge);
        }
        spec
    }

    /// Start a goal-driven loop run for `session_id` (spec `agentloop`).
    ///
    ///
    /// Registers a [`LoopTracker`] initialised from `spec` so the agent
    /// loop enforces the loop stop conditions (FR-010, FR-013, FR-014).
    /// T-003: budget fallbacks are resolved here - when the spec leaves a
    /// budget unset, the loop config defaults (`codemason-config` T-002:
    /// `loop.max_steps`, `loop.cost_limit`) apply, so the pre-request
    /// budget gates in the agent loop always have limits to enforce. An
    /// explicitly configured spec value wins over the config default.
    /// Starting a loop for a session that already has one replaces the
    /// previous tracker. The tracker is removed when the loop terminates
    /// (any stop condition) - plain chat turns have no entry and behave
    /// exactly as before.
    ///
    /// # Returns
    ///
    /// `false`, changing nothing, when the session has a loop that belongs to
    /// another process or is paused: it was stored at almost the same moment. Two
    /// loops would write to the same files and share one set of stored ones.
    ///
    /// [`LoopTracker`]: crate::session::loop_state::LoopTracker
    pub async fn start_loop(&self, session_id: &str, spec: LoopSpec) -> bool {
        // T-003 (FR-013, FR-014): resolved here so the tracker's
        // budget_breach gates are always armed.
        let spec = self.with_loop_defaults(spec);
        let tracker = crate::session::loop_state::LoopTracker::new(&spec);
        // T-012 (FR-018): record the workspace's git state when the session
        // directory sits inside a repository; when it does not, warn that
        // rollback will be snapshot-only so the user can confirm before the
        // loop writes anything. The capture itself is deferred to
        // `ensure_pre_loop_capture` (the first-write safe point). Resolved
        // before taking the loop-state lock so the git probe does not hold it.
        let working_dir = self.loop_working_dir(session_id);
        let git = crate::session::loop_capture::git_state(&working_dir).await;
        let progress = LoopProgress {
            spec,
            steps: 0,
            tokens: 0,
            last_check: None,
        };
        let is_stored = match self.store_new_loop(session_id, &progress).await {
            NewLoop::Stored => true,
            NewLoop::NotStored => false,
            NewLoop::Refused => return false,
        };
        let capture = crate::session::loop_capture::LoopCapture {
            snapshot: None,
            git: git.clone(),
        };
        if is_stored {
            // Also without files yet: a missing one means that they were lost.
            self.loop_store
                .save_capture(session_id, capture.clone())
                .await;
        }
        self.loop_store.set_note(session_id, None);
        self.arm_loop(session_id, progress.spec, tracker, capture, is_stored)
            .await;
        match &git {
            Some(state) => tracing::info!(
                session_id = %session_id,
                git = %state.describe(),
                "loop workspace git state recorded (FR-018)"
            ),
            None => {
                tracing::warn!(
                    session_id = %session_id,
                    "loop workspace is not inside a git repository (FR-018); \
                     rollback will be snapshot-only"
                );
                self.event_bus.publish(Event::AgentNotice {
                    session_id: session_id.to_string(),
                    message: "loop: workspace is not inside a git repository \
                              - rollback will be snapshot-only. Confirm to \
                              continue."
                        .to_string(),
                });
            }
        }
        true
    }

    /// Where the loop of `session_id` works.
    pub(crate) fn loop_working_dir(&self, session_id: &str) -> std::path::PathBuf {
        let session = self.session_manager.get_session(session_id);
        session
            .ok()
            .flatten()
            .map(|session| session.directory)
            .unwrap_or_default()
    }

    /// Register a loop, so that the next turn of `session_id` runs it.
    ///
    /// # Arguments
    ///
    /// * `session_id` - its session; a loop that it has is replaced.
    /// * `spec` - the loop, with the budgets that apply.
    /// * `tracker` - its counts.
    /// * `capture` - the files from before it.
    /// * `is_stored` - whether it is in the database, as this process's.
    pub(crate) async fn arm_loop(
        &self,
        session_id: &str,
        spec: LoopSpec,
        tracker: crate::session::loop_state::LoopTracker,
        capture: crate::session::loop_capture::LoopCapture,
        is_stored: bool,
    ) {
        let stop = Arc::new(AtomicBool::new(false));
        {
            let _state = loop_state_guard().await;
            self.active_loops
                .write()
                .await
                .insert(session_id.to_string(), tracker);
            // T-009: record the spec so the permission layer can enforce the
            // loop's tool-set/scope/constraint restrictions on every tool call.
            self.active_loop_specs
                .write()
                .await
                .insert(session_id.to_string(), Arc::new(spec));
            // T-011 (FR-016): arm a fresh human-interrupt flag for this run.
            self.active_loop_interrupts
                .write()
                .insert(session_id.to_string(), Arc::clone(&stop));
            self.active_loop_captures
                .write()
                .await
                .insert(session_id.to_string(), capture);
        }
        if is_stored {
            let storage = self.session_manager.storage();
            self.loop_store.beat(storage, session_id, stop);
        }
    }

    /// Put a loop that starts into the database, so that it survives a restart.
    /// It also runs when that fails, and the user is told what is missing.
    ///
    /// # Returns
    ///
    /// Whether it is stored. Of [`NewLoop::Refused`] the user is not told here.
    pub(crate) async fn store_new_loop(&self, session_id: &str, from: &LoopProgress) -> NewLoop {
        let storage = self.session_manager.storage();
        let now = chrono::Utc::now().timestamp();
        let stored = match serde_json::to_string(&from.spec) {
            Ok(spec) => {
                let run = crate::storage::SavedLoop {
                    session_id: session_id.to_string(),
                    spec,
                    state: crate::storage::LoopRunState::Running,
                    steps: from.steps,
                    tokens: from.tokens,
                    goal_checks: 0,
                    pause_reason: None,
                    last_check: from.last_check.clone(),
                    started_at: now,
                    changed_at: now,
                };
                self.loop_store.begin(storage, run).await
            }
            Err(e) => Err(e.into()),
        };
        let problem = match stored {
            Ok(true) => return NewLoop::Stored,
            Ok(false) => return NewLoop::Refused,
            Err(e) => format!("{e:#}"),
        };
        self.tell_loop_not_stored(session_id, &problem);
        NewLoop::NotStored
    }

    /// Tell the user that the loop of `session_id` runs without being stored.
    fn tell_loop_not_stored(&self, session_id: &str, problem: &str) {
        warn!(session_id = %session_id, problem, "the loop could not be stored");
        self.event_bus.publish(Event::AgentNotice {
            session_id: session_id.to_string(),
            message: format!(
                "loop: it could not be stored, so it will not survive a restart: {problem}"
            ),
        });
    }

    /// Whether a goal-driven loop is active for `session_id`.
    pub async fn loop_active(&self, session_id: &str) -> bool {
        self.active_loops.read().await.contains_key(session_id)
    }

    /// Why the last goal check of the running loop of `session_id` found the goal
    /// not met, also one from before the loop was resumed.
    pub fn loop_last_check(&self, session_id: &str) -> Option<String> {
        self.loop_store.last_check(session_id)
    }

    /// Drop the pre-loop capture of `session_id` (FR-020, T-013), also the
    /// stored one.
    ///
    /// Called when the user declines a rollback offer: no later rollback can
    /// resurrect it. A no-op without a capture. Those of other sessions stay.
    pub async fn clear_loop_capture(&self, session_id: &str) {
        let state = loop_state_guard().await;
        let capture = self.active_loop_captures.write().await.remove(session_id);
        drop(state);
        let storage = self.session_manager.storage();
        self.loop_store.answer(storage, session_id, capture).await;
    }

    /// Remove the active loop tracker for `session_id`, if any.
    ///
    /// Called after termination so subsequent plain chat turns do not
    /// consult loop budgets (FR-017: no iteration after a stop condition).
    pub async fn clear_loop(&self, session_id: &str) {
        let state = loop_state_guard().await;
        self.active_loops.write().await.remove(session_id);
        self.active_loop_specs.write().await.remove(session_id);
        self.active_loop_interrupts.write().remove(session_id);
        // T-012: an explicit clear discards the pre-loop capture as well -
        // there is no pending rollback offer to honour.
        let capture = self.active_loop_captures.write().await.remove(session_id);
        drop(state);
        let storage = self.session_manager.storage();
        self.loop_store.answer(storage, session_id, capture).await;
        if self.loop_store.has(session_id) {
            self.loop_store.forget(session_id);
            self.loop_store.end(storage, session_id).await;
        }
    }

    /// Raise the human-interrupt flag for `session_id`'s active goal-driven
    /// loop (FR-016, T-011).
    ///
    /// Called when the user presses `Esc` while a loop is running: the agent
    /// loop aborts at the next inter-stage safe point and terminates with
    /// termination status `interrupted`, leaving the session persisted and
    /// resumable. A no-op returning `false` when no loop is active for the
    /// session (plain turns cancel through the cancel flag alone, exactly as
    /// before).
    ///
    /// Returns `true` when an active loop's interrupt flag was raised.
    pub fn request_loop_interrupt(&self, session_id: &str) -> bool {
        let flag = self.active_loop_interrupts.read().get(session_id).cloned();
        match flag {
            Some(flag) => {
                // Stopping goes before pausing.
                self.loop_store.take_pause(session_id);
                flag.store(true, Ordering::Relaxed);
                true
            }
            None => false,
        }
    }

    /// Ask the running loop of `session_id` to pause. It does so where an
    /// interrupt would end it: at its next safe point.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session of the loop.
    /// * `reason` - why, for the user.
    ///
    /// # Returns
    ///
    /// `false` when no loop runs there.
    pub fn request_loop_pause(&self, session_id: &str, reason: &str) -> bool {
        let flag = self.active_loop_interrupts.read().get(session_id).cloned();
        let Some(flag) = flag else {
            return false;
        };
        self.loop_store.request_pause(session_id, reason);
        flag.store(true, Ordering::Relaxed);
        true
    }

    /// Pause the running loop of `session_id` now: its session is a normal one
    /// afterwards, and the loop waits in the database. One that is not stored
    /// could not be resumed from there, so it ends as `interrupted` instead.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session of the loop.
    /// * `reason` - why, for the user.
    /// * `working_dir` - where the loop works, for its change summary.
    async fn pause_active_loop(
        &self,
        session_id: &str,
        reason: String,
        working_dir: &std::path::Path,
    ) {
        if !self.loop_store.has(session_id) {
            self.terminate_loop_inner(
                session_id,
                crate::session::loop_state::StopCondition::HumanIntervention,
                None,
                None,
                Some(reason),
                Some(working_dir),
            )
            .await;
            return;
        }
        let storage = self.session_manager.storage();
        if self.loop_store.has_left_on_quit(session_id) {
            // The loop was paused at once, and the command that ran then has
            // written since.
            self.leave_loop_files_again(session_id).await;
        } else if !self.loop_store.is_lost(storage, session_id).await {
            // Before the pause: then another process can go on with the loop.
            self.leave_loop_files(session_id).await;
        }
        let Some(tracker) = self.take_active_loop(session_id).await else {
            return;
        };
        self.loop_store.forget(session_id);
        if self.loop_store.pause(storage, session_id, &reason).await {
            self.publish_loop_paused(session_id, reason, &tracker);
        } else {
            self.publish_loop_lost(session_id, &tracker);
        }
    }

    /// Record the files once more, for a loop that wrote while the app closed.
    async fn leave_loop_files_again(&self, session_id: &str) {
        let captures = self.active_loop_captures.read().await;
        let snapshot = captures.get(session_id).and_then(|c| c.snapshot.clone());
        drop(captures);
        let Some(snapshot) = snapshot else {
            return;
        };
        let id = session_id.to_string();
        let store = Arc::clone(&self.loop_store);
        let leave = move |storage: &crate::storage::Storage| {
            store.leave_files_again(storage, &id, &snapshot);
            Ok(())
        };
        if let Err(e) = self.storage_op(leave).await {
            tracing::warn!(session_id, error = %e, "the files of the loop were not recorded");
        }
    }

    /// Record the files as the loop of `session_id` leaves them.
    ///
    /// # Returns
    ///
    /// Those that something else changed while it was paused.
    async fn leave_loop_files(&self, session_id: &str) -> BTreeSet<PathBuf> {
        let captures = self.active_loop_captures.read().await;
        let snapshot = captures.get(session_id).and_then(|c| c.snapshot.clone());
        drop(captures);
        let Some(snapshot) = snapshot else {
            return BTreeSet::new();
        };
        let id = session_id.to_string();
        let store = Arc::clone(&self.loop_store);
        let leave = move |storage: &crate::storage::Storage| {
            let known = store.known_files(storage, &id);
            let files =
                crate::session::loop_store::LoopStore::leave_files(storage, &id, &snapshot, known);
            store.keep_files(&id, files.clone());
            Ok(files.by_others)
        };
        self.storage_op(leave).await.unwrap_or_else(|e| {
            tracing::warn!(session_id, error = %e, "the files of the loop were not recorded");
            BTreeSet::new()
        })
    }

    /// Take the state of the running loop of `session_id` out of the maps, so
    /// that no further stage runs; its capture stays.
    async fn take_active_loop(
        &self,
        session_id: &str,
    ) -> Option<crate::session::loop_state::LoopTracker> {
        let _state = loop_state_guard().await;
        let tracker = self.active_loops.write().await.remove(session_id)?;
        self.active_loop_specs.write().await.remove(session_id);
        // T-011 (FR-016): the run is over - drop its interrupt flag.
        self.active_loop_interrupts.write().remove(session_id);
        Some(tracker)
    }

    /// Announce that a loop is paused.
    fn publish_loop_paused(
        &self,
        session_id: &str,
        reason: String,
        tracker: &crate::session::loop_state::LoopTracker,
    ) {
        tracing::info!(session_id = %session_id, reason, "goal-driven loop paused");
        self.event_bus.publish(Event::LoopPaused {
            session_id: session_id.to_string(),
            reason,
            iterations: u64::from(tracker.steps()),
        });
    }

    /// Announce that a loop stopped here because it has another owner. It has
    /// not ended, and how it goes on is known in the database only.
    fn publish_loop_lost(
        &self,
        session_id: &str,
        tracker: &crate::session::loop_state::LoopTracker,
    ) {
        let reason = self.loop_store.why_lost().to_string();
        self.publish_loop_paused(session_id, reason, tracker);
    }

    /// Arm the pre-loop workspace capture for `session_id`'s loop run
    /// (FR-018, T-012), unless it is already armed.
    ///
    /// Called at the first-write safe point - immediately before the loop's
    /// first write action executes - so the snapshot records the workspace
    /// exactly as the loop found it. A no-op when no loop run exists for the
    /// session or when the capture already holds a snapshot.
    ///
    /// # Errors
    ///
    /// Returns an error when the storage-backed snapshot write fails; the
    /// caller surfaces the failure as a tool error observation.
    pub async fn ensure_pre_loop_capture(
        &self,
        session_id: &str,
        working_dir: &std::path::Path,
        message_id: &str,
    ) -> Result<(), anyhow::Error> {
        let Some(capture) = self
            .active_loop_captures
            .read()
            .await
            .get(session_id)
            .cloned()
        else {
            return Ok(()); // No loop run: plain chat turn, nothing to capture.
        };
        if capture.snapshot.is_some() {
            return Ok(()); // Already captured before an earlier write action.
        }
        let snapshot = crate::session::loop_capture::capture_pre_loop_snapshot(
            session_id,
            message_id,
            working_dir,
        )
        .await?;
        tracing::info!(
            session_id = %session_id,
            files = snapshot.as_ref().map_or(0, |s| s.files.len()),
            "pre-loop workspace snapshot captured (FR-018)"
        );
        // Only the snapshot slot is updated; the recorded git state stays.
        let mut updated = capture;
        updated.snapshot = snapshot;
        self.loop_store
            .save_capture(session_id, updated.clone())
            .await;
        self.active_loop_captures
            .write()
            .await
            .insert(session_id.to_string(), updated);
        Ok(())
    }

    /// Restore the workspace from `session_id`'s pre-loop capture (FR-020,
    /// T-013) and drop the capture.
    ///
    /// Returns `true` when a capture existed and was restored; `false` when
    /// no capture is pending (nothing was written, rollback already ran, or the
    /// offer was answered in another process).
    ///
    /// The capture is removed only *after* the restore has fully completed:
    /// the TUI's spawned rollback task deposits its outcome into the
    /// `rollback_result` mailbox when this call returns, and the UI then reads
    /// the workspace files - a caller that observes the capture map becoming
    /// empty must already see the pre-loop contents on disk (CI regression:
    /// `test_rollback_accept_restores_snapshot`; cover:
    /// `test_rollback_loop_file_is_restored_when_the_call_returns`). On a
    /// failed restore the entry was never removed, so the caller can retry.
    ///
    /// # Errors
    ///
    /// Returns an error when the snapshot restore fails; the capture is
    /// kept so the caller can retry.
    pub async fn rollback_loop(&self, session_id: &str) -> Result<bool, anyhow::Error> {
        let Some(capture) = self
            .active_loop_captures
            .read()
            .await
            .get(session_id)
            .cloned()
        else {
            return Ok(false);
        };
        let storage = self.session_manager.storage();
        if self
            .loop_store
            .is_answered(storage, session_id, &capture)
            .await
        {
            self.active_loop_captures.write().await.remove(session_id);
            return Ok(false);
        }
        if let Err(e) = crate::session::loop_capture::rollback_to_capture(capture).await {
            tracing::warn!(
                session_id = %session_id,
                error = %e,
                "loop rollback failed; the capture is kept for retry (FR-020)"
            );
            return Err(e);
        }
        let capture = self.active_loop_captures.write().await.remove(session_id);
        self.loop_store.answer(storage, session_id, capture).await;
        tracing::info!(
            session_id = %session_id,
            "workspace rolled back to the pre-loop snapshot (FR-020)"
        );
        Ok(true)
    }

    /// The files that something else than the loop changed since its end, or while
    /// it was paused, and that [`Self::rollback_loop`] would undo.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session of the loop, whose offer is open.
    ///
    /// # Returns
    ///
    /// Their paths, sorted, relative to the folder of the session.
    ///
    /// # Errors
    ///
    /// Returns an error when the comparison did not finish.
    pub async fn changed_since_loop_end(
        &self,
        session_id: &str,
    ) -> Result<Vec<String>, anyhow::Error> {
        let captures = self.active_loop_captures.read().await;
        let snapshot = captures.get(session_id).and_then(|c| c.snapshot.clone());
        drop(captures);
        let Some(snapshot) = snapshot else {
            return Ok(Vec::new());
        };
        let id = session_id.to_string();
        let store = Arc::clone(&self.loop_store);
        let find = move |storage: &crate::storage::Storage| {
            // There is one, unless no loop of this process has made the offer.
            let known = store.known_files(storage, &id);
            Ok(known.map(|known| {
                crate::session::loop_files::LoopFiles::found(&snapshot, Some(known)).by_others
            }))
        };
        let found = self.storage_op(find).await?.unwrap_or_default();
        let working_dir = self.loop_working_dir(session_id);
        let relative =
            |path: &PathBuf| crate::session::loop_capture::relative_path(&working_dir, path);
        Ok(found.iter().map(relative).collect())
    }

    /// Publish [`Event::LoopChangeSummary`] for a terminated loop run
    /// (FR-019), comparing the live workspace against the pre-loop capture.
    ///
    /// A no-op when the session has no capture (the capture is armed lazily
    /// before the first write action, so read-only loops never publish a
    /// summary).
    async fn publish_loop_change_summary(
        &self,
        session_id: &str,
        status: &str,
        iterations: u64,
        working_dir: &std::path::Path,
    ) {
        let Some(capture) = self
            .active_loop_captures
            .read()
            .await
            .get(session_id)
            .cloned()
        else {
            return;
        };
        let dir_owned = working_dir.to_path_buf();
        // A panicked or aborted change-summary computation must not be
        // published as an all-zero summary (misleading UI data); warn and
        // skip the event instead.
        let summary = match tokio::task::spawn_blocking(move || {
            crate::session::loop_capture::compute_change_summary(&capture, &dir_owned)
        })
        .await
        {
            Ok(summary) => summary,
            Err(e) => {
                tracing::warn!(
                    session_id = %session_id,
                    error = %e,
                    "loop change summary computation failed; summary not published",
                );
                return;
            }
        };
        if summary.files.is_empty() {
            // Nothing to roll back.
            self.loop_store.remove_capture(session_id).await;
        }
        let by_others = self.leave_loop_files(session_id).await;
        let mut changed_while_paused: Vec<String> = by_others
            .iter()
            .map(|path| crate::session::loop_capture::relative_path(working_dir, path))
            .collect();
        // The files of the summary are sorted.
        changed_while_paused.retain(|path| summary.files.binary_search(path).is_ok());
        tracing::info!(
            session_id = %session_id,
            status,
            modified = summary.modified,
            created = summary.created,
            deleted = summary.deleted,
            diffstat = %summary.diffstat(),
            "loop change summary published (FR-019)"
        );
        self.event_bus.publish(Event::LoopChangeSummary {
            session_id: session_id.to_string(),
            status: status.to_string(),
            iterations,
            files_modified: summary.modified,
            files_created: summary.created,
            files_deleted: summary.deleted,
            diffstat: summary.diffstat(),
            files: summary.files,
            note: self.loop_store.note(session_id).map(str::to_string),
            changed_while_paused,
        });
    }

    /// Terminate the loop for `session_id` with `condition` (FR-010-FR-013):
    /// stop the tracker, publish [`Event::LoopTerminated`], and remove the
    /// tracker so no further stage can run (FR-017). The published `status`
    /// is the stable termination label (`completed`, `error`,
    /// `budget_exhausted`, `interrupted`).
    ///
    /// Returns the effective stop condition, or `None` when no loop is
    /// active for the session.
    pub async fn terminate_loop(
        &self,
        session_id: &str,
        condition: crate::session::loop_state::StopCondition,
        verification: Option<String>,
        reason: Option<String>,
    ) -> Option<crate::session::loop_state::StopCondition> {
        self.terminate_loop_inner(session_id, condition, None, verification, reason, None)
            .await
    }

    /// Shared termination path: take the tracker out of the active map,
    /// optionally tally the final exchange's tokens, apply the stop
    /// condition (first stop wins, FR-017), publish
    /// [`Event::LoopTerminated`] exactly once.
    ///
    /// T-012 (FR-019): when the run captured a pre-loop workspace snapshot,
    /// a [`Event::LoopChangeSummary`] is published after the termination
    /// event with the modified/created/deleted counts and the diffstat. The
    /// capture survives termination so the rollback offer (T-013) can still
    /// restore it; `clear_loop` discards it.
    pub(crate) async fn terminate_loop_inner(
        &self,
        session_id: &str,
        condition: crate::session::loop_state::StopCondition,
        final_tokens: Option<(u64, u64)>,
        verification: Option<String>,
        reason: Option<String>,
        working_dir: Option<&std::path::Path>,
    ) -> Option<crate::session::loop_state::StopCondition> {
        let mut tracker = self.take_active_loop(session_id).await?;
        let is_stored = self.loop_store.has(session_id);
        self.loop_store.forget(session_id);
        let storage = self.session_manager.storage();
        if is_stored && !self.loop_store.end(storage, session_id).await {
            self.publish_loop_lost(session_id, &tracker);
            return None;
        }
        if let Some((input_tokens, output_tokens)) = final_tokens {
            tracker.record_tokens(input_tokens, output_tokens);
        }
        // First stop condition wins (FR-017); a tracker that already
        // stopped keeps its original condition.
        let effective = tracker.stop(condition);
        let iterations = tracker.steps();
        let tokens = tracker.tokens();
        let status = effective.as_str();
        self.event_bus.publish(Event::LoopTerminated {
            session_id: session_id.to_string(),
            status: status.to_string(),
            iterations: u64::from(iterations),
            verification,
            reason,
        });
        tracing::info!(
            session_id = %session_id,
            status,
            iterations,
            tokens,
            "goal-driven loop terminated"
        );
        // T-012 (FR-019): a run that captured the workspace publishes the
        // change summary alongside the termination event. `working_dir` is
        // supplied only by in-run termination paths; the public external
        // path (`terminate_loop`) has no directory and skips the summary.
        if let Some(dir) = working_dir {
            self.publish_loop_change_summary(session_id, status, u64::from(iterations), dir)
                .await;
        }
        Some(effective)
    }

    /// Shared implementation behind the two loop-termination entry points:
    /// checks activity, logs, and forwards to [`Self::terminate_loop_inner`].
    async fn terminate_loop_with(
        &self,
        session_id: &str,
        condition: crate::session::loop_state::StopCondition,
        reason: String,
        log_line: String,
        working_dir: Option<&std::path::Path>,
    ) {
        let active = self.active_loops.read().await.contains_key(session_id);
        if !active {
            return;
        }
        tracing::info!(session_id = %session_id, "{log_line}");
        self.terminate_loop_inner(session_id, condition, None, None, Some(reason), working_dir)
            .await;
    }

    /// Persist the provider-reported input-token figure together with the local
    /// estimate of the request it describes.
    ///
    /// The pair is what lets the next turn measure growth since that request
    /// ([`crate::compaction::anchored_request_tokens`]) rather than comparing
    /// the raw local estimate - which charges every tool definition - against
    /// the compaction threshold.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session the report belongs to.
    /// * `tokens` - provider-reported `input_tokens`.
    /// * `anchor_estimate` - local estimate of that same request, or `None`
    ///   when unknown.
    pub(crate) fn persist_reported_input_tokens(
        &self,
        session_id: &str,
        tokens: u64,
        anchor_estimate: Option<usize>,
    ) {
        let session_state_lock = self
            .session_manager
            .as_ref()
            .session_state_cache(session_id);
        if let Ok(mut guard) = session_state_lock.lock() {
            guard.set_reported_input_tokens(tokens, anchor_estimate);
        } else {
            warn!(
                session_id = %session_id,
                "session state cache lock poisoned; input-token figure not persisted"
            );
        }
    }

    /// Record that a compaction replaced the history of `session_id`
    /// ([`crate::session::cache::SessionState::note_compaction`]).
    ///
    /// # Arguments
    ///
    /// * `session_id` - the compacted session.
    /// * `history_tokens` - estimate of the compacted conversation.
    pub(crate) fn note_compaction(&self, session_id: &str, history_tokens: usize) {
        self.session_manager
            .session_state_cache(session_id)
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .note_compaction(history_tokens);
    }

    /// Write a mutated loop tracker back to `active_loops` so budget gates
    /// and interrupt handling observe the latest tallies. Shared by the
    /// post-LLM and stage-completion call sites. The counts also go to the
    /// database, with `last_check` when a goal check has just run.
    async fn persist_loop_tracker(
        &self,
        session_id: &str,
        tracker: &crate::session::loop_state::LoopTracker,
        last_check: Option<&str>,
    ) {
        if let Some(reason) = last_check {
            self.loop_store.set_last_check(session_id, reason);
        }
        let state = loop_state_guard().await;
        // Update only a run that is still active: re-inserting a removed
        // tracker would resurrect a loop whose spec and interrupt flag are
        // already gone.
        match self.active_loops.write().await.get_mut(session_id) {
            Some(slot) => *slot = tracker.clone(),
            None => return,
        }
        drop(state);
        if !self.loop_store.has(session_id) {
            return;
        }
        let counts = crate::storage::LoopCounts {
            steps: tracker.steps(),
            tokens: tracker.tokens(),
            goal_checks: tracker.goal_checks(),
        };
        let storage = self.session_manager.storage();
        let store = &self.loop_store;
        if !store.save(storage, session_id, counts, last_check).await
            && let Some(stop) = self.active_loop_interrupts.read().get(session_id)
        {
            // It has another owner: the next safe point finds that out.
            stop.store(true, Ordering::Relaxed);
        }
    }

    /// Terminate an active goal-driven loop after a run stage failed
    /// unrecoverably (FR-011: provider transport failure, permission
    /// hard-deny, tool panic, context overflow, watchdog abort).
    ///
    /// Publishes the loop-termination event with termination status `error`
    /// and the surfaced failure reason; the failed stage is not retried -
    /// the caller propagates the error so the turn ends. A no-op when no
    /// loop is active for `session_id` (plain chat turns are unaffected).
    async fn terminate_loop_on_fatal_error(
        &self,
        session_id: &str,
        err: &anyhow::Error,
        working_dir: Option<&std::path::Path>,
    ) {
        // The single log site is `terminate_loop_with`: it emits the reason as
        // part of its own info line, so logging it again here would report one
        // failure twice at two levels.
        let reason = format!("unrecoverable error: {err:#}");
        self.terminate_loop_with(
            session_id,
            crate::session::loop_state::StopCondition::UnrecoverableError,
            reason,
            "loop terminated by unrecoverable error (FR-011); no retry".to_string(),
            working_dir,
        )
        .await;
    }

    /// Terminate an active goal-driven loop because the user interrupted it
    /// (FR-016, T-011: `Esc` during a loop aborts at the next inter-stage
    /// safe point). Publishes [`Event::LoopTerminated`] with termination
    /// status `interrupted`; the caller persists the partial assistant
    /// message and ends the turn normally so the session stays persisted and
    /// resumable. A no-op when no loop is active for `session_id`.
    ///
    /// Token tallies are already persisted by the loop before the safe
    /// point, so no final-token adjustment is passed here.
    async fn terminate_loop_on_interrupt(
        &self,
        session_id: &str,
        working_dir: Option<&std::path::Path>,
    ) {
        self.terminate_loop_with(
            session_id,
            crate::session::loop_state::StopCondition::HumanIntervention,
            "interrupted by user (Esc)".to_string(),
            "loop interrupted by user (FR-016); stopping at the safe point".to_string(),
            working_dir,
        )
        .await;
    }

    /// End a turn that stopped early - a cancel request, a human interrupt, or
    /// the tool watchdog - with the one shared epilogue.
    ///
    /// Persists the partial assistant message, records
    /// [`FinishReason::Cancelled`] as the session's terminal reason (so the
    /// task registry reports the sub-agent as cancelled rather than a healthy
    /// `stop`), publishes `MessageEnd`, and logs the interruption to the
    /// activity log. A storage failure is logged and does not skip the
    /// `MessageEnd`: an early return there would leave the UI with an open
    /// message.
    ///
    /// # Arguments
    ///
    /// * `session_id` - Session whose turn is ending.
    /// * `assistant_parts` - Parts accumulated so far for the assistant message.
    /// * `assistant_msg_id` - Id of the placeholder assistant message.
    /// * `run_id` - Activity-log run the termination is recorded against.
    async fn finish_cancelled_turn(
        &self,
        session_id: &str,
        assistant_parts: Arc<Vec<MessagePart>>,
        assistant_msg_id: String,
        run_id: &codemason_types::id::RunId,
    ) {
        let parts_owned = Arc::try_unwrap(assistant_parts).unwrap_or_else(|arc| (*arc).clone());
        let mut assistant_msg = Message::new(session_id, Role::Assistant, parts_owned);
        assistant_msg.id = assistant_msg_id;
        let message_id = assistant_msg.id.clone();
        if let Err(e) = self
            .storage_op(move |s| s.update_message(&assistant_msg))
            .await
        {
            tracing::warn!(error = %e, "cancelled-turn message persistence failed");
        }
        self.last_message_end_reason
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(session_id.to_string(), FinishReason::Cancelled);
        self.event_bus.publish(Event::MessageEnd {
            session_id: session_id.to_string(),
            message_id,
            reason: FinishReason::Cancelled,
        });
        let run_id = run_id.clone();
        self.record_activity_event(move |log| {
            log.record_termination(
                &run_id,
                codemason_types::activity::TerminationReason::Interrupted,
            )
            .map(Some)
        })
        .await;
    }

    /// Record an activity-log event if logging is enabled.
    ///
    /// This is a no-op when [`codemason_config::activity_log::is_enabled`]
    /// returns `false` or when no [`ActivityLog`] handle has been wired.
    /// Errors are logged at `warn` level and never propagated - activity
    /// logging is best-effort and must never break the agent loop.
    ///
    /// PERF-040: the append is queued onto the background writer task
    /// ([`Self::start_activity_writer`]) rather than spawning its own
    /// `spawn_blocking`. The writer drains the queue in batches, so a turn's
    /// many events collapse into a small number of blocking-thread hops and no
    /// per-event task is created. When the writer is not running (no store
    /// wired), the append is dropped - matching the previous no-op behaviour.
    ///
    /// The closure returns `Option<ActivityEvent>` so a batch closure that
    /// appends several events can yield just the last one (or `None`).
    ///
    /// Exposed (rather than private) so integration tests can drive the
    /// writer; not part of the supported public surface.
    #[doc(hidden)]
    pub async fn record_activity_event<F>(&self, f: F)
    where
        F: FnOnce(
                &codemason_storage::ActivityLog,
            ) -> std::result::Result<
                Option<codemason_types::activity::ActivityEvent>,
                codemason_storage::AppendError,
            > + Send
            + 'static,
    {
        if !codemason_config::activity_log::is_enabled() {
            return;
        }
        let tx = self.activity_log_tx.lock().await;
        if let Some(tx) = tx.as_ref() {
            let _ = tx.send(Box::new(move |log: &codemason_storage::ActivityLog| {
                if let Err(e) = f(log) {
                    tracing::warn!(error = %e, "activity_log: recording failed");
                }
            }));
        }
    }

    /// The sink a dispatch's permission checks report their decisions to
    /// (FR-005), appending each to the activity log under `run_id`. `None`
    /// when activity logging is off or its writer has not started.
    pub(crate) async fn permission_log_sink(
        &self,
        run_id: &codemason_types::id::RunId,
    ) -> Option<crate::session::permissions::PermissionDecisionSink> {
        if !codemason_config::activity_log::is_enabled() {
            return None;
        }
        let tx = self.activity_log_tx.lock().await.clone()?;
        let run_id = run_id.clone();
        Some(Arc::new(
            move |record: crate::session::permissions::PermissionDecisionRecord| {
                let run_id = run_id.clone();
                // A closed channel means the writer has stopped (shutdown);
                // there is nowhere left to record to.
                if tx
                    .send(Box::new(move |log: &codemason_storage::ActivityLog| {
                        if let Err(e) = log.record_permission_decision(
                            &run_id,
                            record.tool,
                            record.principal,
                            record.boundary,
                            record.granted,
                        ) {
                            tracing::warn!(error = %e, "activity_log: recording failed");
                        }
                    }))
                    .is_err()
                {
                    tracing::debug!("activity_log: writer stopped; permission decision dropped");
                }
            },
        ))
    }

    /// A sink for an MCP client built outside the processor (the launch
    /// project's shared client), so its servers' notifications join the queue.
    #[must_use]
    pub fn mcp_notification_sink(&self) -> crate::mcp::notify::McpNotificationSink {
        self.mcp_notifications.sink()
    }

    /// The MCP notification receiver, for the first caller (the app) only.
    #[must_use]
    pub fn take_mcp_notification_receiver(
        &self,
    ) -> Option<tokio::sync::mpsc::Receiver<crate::trigger::McpNotification>> {
        self.mcp_notifications.take_receiver()
    }

    /// Set the MCP client and register all tools from connected servers into the tool registry.
    ///
    /// This should be called once after the MCP client has connected to all configured servers.
    /// Tools are registered with names in the format `mcp_{server_id}_{tool_name}`, through
    /// [`bridge_server_tools`](crate::tool::mcp_tool::bridge_server_tools) so FR-032's
    /// namespacing rule is applied here and in the TUI by one implementation.
    pub async fn set_mcp_client(&self, client: Arc<tokio::sync::RwLock<crate::mcp::McpClient>>) {
        let registered = {
            let guard = client.read().await;
            self.register_connected_tools(&client, &guard)
        };
        if registered > 0 {
            tracing::info!(
                count = registered,
                "Registered MCP tools into tool registry"
            );
        } else {
            tracing::debug!("No connected MCP tools to register");
        }

        self.invalidate_tool_cache();
        if self.mcp_client.set(client).is_err() {
            // `set` only fails when the handle was already published (a second
            // startup step, or a test that seeded the processor), so the tools
            // were just registered against the live client and the earlier
            // handle's tools are registered on their own connect path.
            tracing::debug!("MCP client already published; retained the existing handle");
        }
    }

    /// Registers the tools of every connected server of `client`, which `guard`
    /// locks, and returns their number. A tool that is already registered is
    /// replaced, since the registry is keyed by name.
    fn register_connected_tools(
        &self,
        client: &Arc<tokio::sync::RwLock<crate::mcp::McpClient>>,
        guard: &crate::mcp::McpClient,
    ) -> usize {
        let mut registered = 0usize;
        for server in guard.servers() {
            if server.status != crate::mcp::McpStatus::Connected {
                continue;
            }
            // The one MCP bridge, so FR-032's namespacing rule is applied by one
            // implementation; a refused tool is reported once and simply does
            // not appear in `wrappers`.
            let bridged = crate::tool::mcp_tool::bridge_server(server, client);
            if !bridged.refusals.is_empty() {
                tracing::debug!(
                    server_id = %server.id,
                    refused = bridged.refusals.len(),
                    "Refused MCP tools that break FR-032 (each reported once per source and name)"
                );
            }
            registered += bridged.wrappers.len();
            for wrapper in bridged.wrappers {
                self.tool_registry.register(Arc::new(wrapper));
            }
        }
        registered
    }

    /// Reconcile the tool registry with the live state of the published MCP
    /// client.
    ///
    /// The launch connect loop calls this after each server. Startup
    /// [`Self::set_mcp_client`] runs before any server is Connected, so without
    /// this the registry would stay empty of MCP tools and `/tools` (and the
    /// model's own tool surface) would never list them.
    pub async fn register_mcp_tools(&self) {
        if let Some(client) = self.mcp_client.get() {
            let guard = client.read().await;
            self.reconcile_mcp_tools(client, &guard);
        }
    }

    /// [`Self::register_mcp_tools`] for the app's event loop, which must not
    /// stall behind the connect loop's write lock: when the client is locked,
    /// this does nothing. The connect loop then registers the tools itself, and
    /// any other change repairs the registry at its next trigger.
    pub fn try_register_mcp_tools(&self) {
        if let Some(client) = self.mcp_client.get()
            && let Ok(guard) = client.try_read()
        {
            self.reconcile_mcp_tools(client, &guard);
        }
    }

    /// The body of [`Self::register_mcp_tools`]. It takes the locked client so
    /// that the servers cannot change before the registry is up to date; an
    /// older view could otherwise bring back the tools of a disabled server.
    ///
    /// Disconnect works by removal, not just re-registration: dropping the
    /// connection without dropping the tools would leave dead
    /// `mcp_<server>_*` wrappers in the registry that can only fail when the
    /// model calls them, so every registered MCP tool whose server is no
    /// longer Connected is removed first.
    fn reconcile_mcp_tools(
        &self,
        client: &Arc<tokio::sync::RwLock<crate::mcp::McpClient>>,
        guard: &crate::mcp::McpClient,
    ) {
        // The registered-name prefix of each Connected server
        // (`mcp_<sanitized-server>_`). Comparing prefixes (not the first
        // `_`-segment) is what keeps multi-segment ids like `mongodb.mongodb`
        // (`mcp_mongodb_mongodb_*`) alive.
        let live: Vec<String> = guard
            .servers()
            .iter()
            .filter(|server| server.status == crate::mcp::McpStatus::Connected)
            .map(|server| crate::tool::McpToolWrapper::codemason_prefix_for(&server.id))
            .collect();
        let stale: Vec<String> = self
            .tool_registry
            .list()
            .into_iter()
            .filter(|name| name.starts_with("mcp_"))
            .filter(|name| !live.iter().any(|prefix| name.starts_with(prefix)))
            .collect();
        self.tool_registry.remove_all(&stale);
        self.register_connected_tools(client, guard);
        self.invalidate_tool_cache();
    }

    /// Publish the connector lifecycle session for this processor (spec
    /// `connectors` T-008; FR-008, FR-012, FR-019).
    ///
    /// `codemason-agent` cannot name the connector type, so the session is stored
    /// type-erased: `session` is an `Arc<ConnectorSession>` the caller passes as
    /// an `Arc<dyn Any + Send + Sync>`. A later [`Self::set_connector_session`]
    /// replaces the previous owner, which is safe because the connector store
    /// `_state.json` ledger is the durable record and the MCP client holds the
    /// live connections.
    ///
    /// A previous owner is replaced (logged at `debug`); the handle never
    /// panics, because connector tracking is best-effort and must never take
    /// the session down.
    pub async fn set_connector_session(&self, session: Arc<dyn std::any::Any + Send + Sync>) {
        let mut guard = self.connector_session.write().await;
        if guard.is_some() {
            tracing::debug!("connector session already published; replacing the previous owner");
        }
        *guard = Some(session);
    }

    /// The published connector lifecycle session, downcast to `T`, or `None`
    /// when no session has been published (FR-008).
    ///
    /// The caller names the concrete connector type and receives `None` on a
    /// downcast miss rather than a panic.
    pub async fn connector_session<T: std::any::Any + Send + Sync>(&self) -> Option<Arc<T>> {
        let guard = self.connector_session.read().await;
        guard
            .as_ref()
            .and_then(|session| Arc::clone(session).downcast::<T>().ok())
    }

    /// Publish the live connector status snapshot behind `/connectors list`
    /// (spec `connectors` T-008; FR-009).
    ///
    /// The snapshot is an `Arc<Vec<ConnectorStatus>>` passed type-erased as an
    /// `Arc<dyn Any + Send + Sync>`; `None` clears it, so a list render falls
    /// back to the persisted store state.
    pub async fn set_connector_statuses(
        &self,
        statuses: Option<Arc<dyn std::any::Any + Send + Sync>>,
    ) {
        let mut guard = self.connector_statuses.write().await;
        *guard = statuses;
    }

    /// The published connector status snapshot, downcast to `T`, or `None` when
    /// no session has loaded the connectors (FR-009).
    pub async fn connector_statuses<T: std::any::Any + Send + Sync>(&self) -> Option<Arc<T>> {
        let guard = self.connector_statuses.read().await;
        guard
            .as_ref()
            .and_then(|statuses| Arc::clone(statuses).downcast::<T>().ok())
    }

    /// Terminate every MCP server connection this session owns, and close the
    /// plugin hosts.
    ///
    /// The shutdown path (TUI exit, headless run end, signal handler) calls this
    /// so the stdio server children codemason spawned are killed before the process
    /// exits. A no-op when no MCP client was ever published. Idempotent and
    /// best-effort: teardown must never fail on a wedged server.
    pub async fn shutdown_mcp(&self) {
        self.plugin_hosts.close_all();
        // Other projects' servers (spec MULTISESSION M8) first.
        let projects: Vec<ProjectToolRegistry> = self
            .project_tool_registries
            .lock()
            .drain()
            .map(|(_, project)| project)
            .collect();
        for project in projects {
            project.client.write().await.shutdown().await;
        }
        let Some(client) = self.mcp_client.get() else {
            return;
        };
        client.write().await.shutdown().await;
    }

    /// The per-session adopted tool sets for lazy tool loading (spec
    /// `metatoolspec` FR-003, FR-004): the ordered base set (core tools,
    /// meta-tools, pinned bundles) plus one block per bundle loaded this cache
    /// epoch.
    ///
    /// The store lives on the tool registry so a running tool reaches it through
    /// [`ToolContext::tool_registry`]; this accessor is the processor-side view of
    /// the same store, for the epoch resets and the `/tools` surfaces.
    #[must_use]
    pub fn adopted_sets(&self) -> &crate::tool::lazy_load::AdoptedSetStore {
        self.tool_registry.adopted_sets()
    }

    /// Start a new lazy-load cache epoch for `session_id` (spec `metatoolspec`
    /// FR-016).
    ///
    /// Rebuilds the bundle catalogue from the registry, the base set (core
    /// tools, the meta-tools and the `tools.lazy_load.always_load` pinned
    /// bundles) and an empty loaded list, installs the result as the session's
    /// adopted set under the next epoch number, and logs one debug line naming
    /// `reason`. This is the only operation permitted to change an entry's
    /// position in the advertised array (FR-021).
    ///
    /// Entry points: the session's first turn ([`EpochReason::SessionStart`]),
    /// a completed compaction ([`EpochReason::Compaction`]), and the `/tools
    /// lazy` mode change and refresh (which call this with
    /// [`EpochReason::ModeChanged`] / [`EpochReason::Refresh`]).
    ///
    /// While lazy mode is `off` the session's set is dropped instead and one
    /// debug line is logged: nothing is deferred, so there is no set to keep
    /// (FR-012).
    ///
    /// [`EpochReason::ModeChanged`]: crate::tool::lazy_load::EpochReason::ModeChanged
    /// [`EpochReason::Refresh`]: crate::tool::lazy_load::EpochReason::Refresh
    /// [`EpochReason::Compaction`]: crate::tool::lazy_load::EpochReason::Compaction
    /// [`EpochReason::SessionStart`]: crate::tool::lazy_load::EpochReason::SessionStart
    pub fn reset_epoch(&self, session_id: &str, reason: crate::tool::lazy_load::EpochReason) {
        let registry = self.session_tool_registry(session_id);
        let definitions = self.get_cached_tool_definitions(
            &registry,
            &AliasTable::default(),
            AdoptedFingerprint::default(),
        );
        // The other callers of `start_epoch` pass what the turn's filters left.
        let definitions = if registry.adopted_sets().editor_tools_withheld(session_id) {
            crate::tool::without_editor_definitions(definitions, &AliasTable::default())
        } else {
            definitions
        };
        let definitions = crate::tool::filter_desk_tool(
            definitions,
            !registry.adopted_sets().offers_desk_tool(session_id),
            &AliasTable::default(),
        );
        let limit = registry.adopted_sets().tool_limit(session_id);
        let definitions = if limit == crate::agent::ToolLimit::None {
            definitions
        } else {
            let allowed = definitions.iter().filter(|def| limit.allows(&def.name));
            Arc::new(allowed.cloned().collect())
        };
        drop(self.start_epoch(session_id, reason, &registry, definitions));
    }

    /// Whether lazy loading is active for `session_id` right now (spec
    /// `metatoolspec` FR-012, FR-013).
    ///
    /// `off` never defers, `on` always does, and `auto` follows the session's
    /// first-request decision, which is taken here when it has not been yet.
    pub(crate) fn session_defers(
        &self,
        session_id: &str,
        registry: &ToolRegistry,
        context_window: usize,
        definitions: &[ToolDefinition],
    ) -> bool {
        match codemason_config::tools_lazy_load::mode() {
            codemason_config::LazyLoadMode::Off => false,
            codemason_config::LazyLoadMode::On => true,
            codemason_config::LazyLoadMode::Auto => {
                self.auto_defers(session_id, registry, context_window, definitions)
            }
        }
    }

    /// The session's `auto` decision (FR-013), taken once and then frozen.
    ///
    /// The deferred definitions - everything in `definitions` that is not in
    /// the base set (core tools, meta-tools and pinned bundles) - are measured
    /// with the request-size byte estimate and converted to tokens as
    /// `bytes / 4`, the Context panel's convention. Deferral is chosen when that
    /// estimate exceeds `auto_threshold_percent` of the model's context window;
    /// with no usable window it defers (the mode's purpose) and logs one debug
    /// line. The answer is recorded on the adopted-set store: a recorded answer
    /// is returned as-is on every later call, so the session cannot flip
    /// between deferring and eager.
    fn auto_defers(
        &self,
        session_id: &str,
        registry: &ToolRegistry,
        context_window: usize,
        definitions: &[ToolDefinition],
    ) -> bool {
        let store = registry.adopted_sets();
        if let Some(recorded) = store.auto_decision(session_id) {
            return recorded;
        }
        let config = self.load_config_cached();
        let threshold_percent = u64::from(config.tools.lazy_load.auto_threshold_percent);
        let defer = if context_window == 0 {
            debug!(
                session_id,
                "auto lazy-load: no context window resolved; deferring"
            );
            true
        } else {
            let catalogue = Arc::new(crate::tool::lazy_load::ToolCatalogue::build(registry));
            let pinned = config.tools.lazy_load.always_load.clone();
            let built_in = crate::tool::lazy_load::built_in_base_bundles(&config);
            // The base-plus-deferred split comes from `AdoptedSet::new`, so the
            // measurement uses the same base set the epoch would advertise.
            let base_set = crate::tool::lazy_load::AdoptedSet::new(
                0,
                crate::tool::lazy_load::EpochReason::SessionStart,
                Arc::new(definitions.to_vec()),
                catalogue,
                &pinned,
                &built_in,
            );
            let base: std::collections::HashSet<&str> =
                base_set.base().iter().map(String::as_str).collect();
            let deferred: Vec<ToolDefinition> = definitions
                .iter()
                .filter(|definition| !base.contains(definition.name.as_str()))
                .cloned()
                .collect();
            let deferred_tokens = estimate_tool_definition_bytes(&deferred) / 4;
            let threshold_tokens = (context_window as u64) * threshold_percent / 100;
            let defer = deferred_tokens > threshold_tokens;
            debug!(
                session_id,
                deferred_tokens,
                threshold_tokens,
                context_window,
                threshold_percent,
                defer,
                "auto lazy-load decision"
            );
            defer
        };
        store.set_auto_decision(session_id, defer);
        defer
    }

    /// Publish the FR-014 fallback notice once per session per epoch.
    ///
    /// The lazy machinery could not resolve the session's tool set, so the turn
    /// falls back to the eager array; the one notice names the failure and the
    /// fallback. A later failure in the same epoch is silent.
    pub(crate) fn warn_lazy_fallback(&self, session_id: &str, error: &str) {
        if !self.adopted_sets().mark_failure_warned(session_id) {
            return;
        }
        warn!(
            session_id,
            error, "lazy-load resolution failed; falling back to the eager tool set (FR-014)"
        );
        self.event_bus.publish(crate::event::Event::AgentNotice {
            session_id: session_id.to_string(),
            message: format!(
                "Lazy tool loading could not resolve this session's tool set ({error}); \
                 falling back to the eager tool set for this turn."
            ),
        });
    }

    /// Start a new lazy-load cache epoch for `session_id` on `registry`, built
    /// from `definitions` (spec `metatoolspec` FR-016).
    ///
    /// `definitions` is the session's advertisable array, so a caller that has
    /// applied the turn's filters ([`Self::turn_tool_definitions`]) starts an
    /// epoch whose set can never adopt a withheld tool (FR-010). While lazy
    /// loading is not active for the session (mode `off`, or `auto` with no
    /// defer decision) the session's set is dropped instead and `None` is
    /// returned: nothing is deferred, so there is no set to keep (FR-012).
    ///
    /// # Returns
    ///
    /// The new set, or `None` when the session is not deferring.
    pub(crate) fn start_epoch(
        &self,
        session_id: &str,
        reason: crate::tool::lazy_load::EpochReason,
        registry: &ToolRegistry,
        definitions: Arc<Vec<ToolDefinition>>,
    ) -> Option<crate::tool::lazy_load::AdoptedSet> {
        let store = registry.adopted_sets();
        let mode = codemason_config::tools_lazy_load::mode();
        let lazy_active = match mode {
            codemason_config::LazyLoadMode::Off => false,
            codemason_config::LazyLoadMode::On => true,
            // `auto` defers only once the session's first request has decided
            // so; before that (or on an eager decision) there is no set to keep.
            codemason_config::LazyLoadMode::Auto => {
                store.auto_decision(session_id).unwrap_or(false)
            }
        };
        if !lazy_active {
            if mode == codemason_config::LazyLoadMode::Off {
                store.end_epoch(session_id);
            } else {
                // Keep the `auto` decision: the session must not re-decide.
                store.remove_set(session_id);
            }
            debug!(
                session_id,
                reason = reason.label(),
                "lazy-load cache epoch reset while lazy loading is not active for this session; no adopted set kept"
            );
            return None;
        }
        let (catalogue, pinned, unknown_pins, built_in) = self.epoch_inputs(registry);
        for name in &unknown_pins {
            // FR-011: an unknown bundle name in `always_load` is ignored, never
            // a session failure - one warning per unknown name at epoch reset.
            warn!(
                session_id,
                bundle = %name,
                "tools.lazy_load.always_load names a bundle the catalogue does not have; ignoring it"
            );
        }
        let set = store.reset(
            session_id,
            reason,
            definitions,
            catalogue,
            &pinned,
            &built_in,
        );
        debug!(
            session_id,
            epoch = set.epoch(),
            reason = reason.label(),
            base = set.base().len(),
            "lazy-load cache epoch reset"
        );
        Some(set)
    }

    /// Note for the session's lazy-load sets whether `turn` goes without the
    /// tools that hand a workflow to the editor.
    ///
    /// # Returns
    ///
    /// `true` when that changed, so an existing set must be rebuilt. Without
    /// these tools in the registry nothing ever changes.
    fn note_editor_tools(
        &self,
        session_id: &str,
        turn: &crate::session::loop_steps::TurnClient,
        agent: &AgentInfo,
    ) -> bool {
        let registered = crate::session::permissions::EDITOR_TOOLS
            .iter()
            .any(|name| turn.tool_registry.get(name).is_some());
        let withheld = agent.mode == crate::agent::AgentMode::Subagent
            || crate::session::permissions::editor_tools_withheld(
                turn.session_config.effective_execution_backend(),
            );
        let sets = turn.tool_registry.adopted_sets();
        sets.withhold_editor_tools(session_id, registered && withheld)
    }

    /// The bundle catalogue, pinned bundles, unknown pin names and built-in
    /// base bundles a new epoch for `registry` is built from (FR-011, FR-015).
    ///
    /// Shared by [`Self::start_epoch`] and [`Self::display_adopted_set`] so the
    /// set the lazy surfaces report and the set the first turn installs are
    /// built from the same inputs.
    fn epoch_inputs(
        &self,
        registry: &ToolRegistry,
    ) -> (
        Arc<crate::tool::lazy_load::ToolCatalogue>,
        Vec<String>,
        Vec<String>,
        Vec<String>,
    ) {
        let catalogue = Arc::new(crate::tool::lazy_load::ToolCatalogue::build(registry));
        let config = self.load_config_cached();
        let requested_pins = config.tools.lazy_load.always_load.clone();
        let built_in = crate::tool::lazy_load::built_in_base_bundles(&config);
        let (pinned, unknown_pins) =
            crate::tool::lazy_load::resolve_pinned_bundles(&catalogue, &requested_pins);
        (catalogue, pinned, unknown_pins, built_in)
    }

    /// The adopted set the session's lazy surfaces report (spec `metatoolspec`
    /// FR-017, FR-018): the session's stored set, or - when no epoch has started
    /// yet, as before a session's first request - the `SessionStart` base set
    /// lazy mode would install, built from its project registry's definitions.
    ///
    /// The prospective set is returned, never installed: only an epoch reset
    /// installs one (FR-016), and the first turn starts its epoch from the
    /// array the turn's filters allow (FR-010).
    ///
    /// # Returns
    ///
    /// `None` when lazy loading is not active for `session_id` - mode `off`, or
    /// `auto` with no defer decision yet - where the eager array is the whole
    /// registry and every tool is sent.
    #[must_use]
    pub fn display_adopted_set(
        &self,
        session_id: &str,
    ) -> Option<crate::tool::lazy_load::AdoptedSet> {
        let store = self.tool_registry.adopted_sets();
        if let Some(set) = store.get(session_id) {
            return Some(set);
        }
        let lazy_active = match codemason_config::tools_lazy_load::mode() {
            codemason_config::LazyLoadMode::Off => false,
            codemason_config::LazyLoadMode::On => true,
            codemason_config::LazyLoadMode::Auto => {
                store.auto_decision(session_id).unwrap_or(false)
            }
        };
        if !lazy_active {
            return None;
        }
        let registry = self.session_tool_registry(session_id);
        let (catalogue, pinned, _unknown_pins, built_in) = self.epoch_inputs(&registry);
        Some(crate::tool::lazy_load::AdoptedSet::new(
            0,
            crate::tool::lazy_load::EpochReason::SessionStart,
            registry.definitions(),
            catalogue,
            &pinned,
            &built_in,
        ))
    }

    /// Invalidate the cached tool definitions so they are rebuilt on the next loop step.
    pub fn invalidate_tool_cache(&self) {
        {
            let mut guard = self.cached_tool_definitions.write();
            *guard = None;
        }
        {
            let mut names = self.cached_tool_names.write();
            *names = None;
        }
        {
            let mut bytes = self.cached_tool_definition_bytes.write();
            *bytes = None;
        }
        // H2: the tool-JSON byte cache in codemason-llm is keyed by tool content
        // fingerprint + provider format; invalidate it whenever the session's
        // tool definitions change so stale serialised tool lists are never
        // sent after a registry update.
        codemason_llm::provider::tool_cache::invalidate_tool_cache();
    }

    /// Return cached tool definitions, populating the cache if necessary.
    ///
    /// FR-015: the outbound list is passed through the turn's alias table, so
    /// `tools.expose_alias_names` advertises each alias spelling alongside its
    /// canonical name. A build with advertising off sends the registry's own
    /// names, unchanged.
    ///
    /// P-7 / PERF-014: also populates [`cached_tool_definition_bytes`] with
    /// the total serialised byte size of the definitions (computed once via
    /// [`estimate_tool_definition_bytes`]) so the per-step request-size
    /// estimate can reuse the sum instead of re-serialising ~111 tool
    /// schemas on every step.
    fn get_cached_tool_definitions(
        &self,
        tool_registry: &ToolRegistry,
        alias_table: &AliasTable,
        adopted: AdoptedFingerprint,
    ) -> Arc<Vec<ToolDefinition>> {
        let expose = self.tool_names_exposed(alias_table);
        {
            let guard = self.cached_tool_definitions.read();
            if let Some((ref key, ref defs)) = *guard
                && key.0 == tool_registry.version()
                && key.1 == expose
                && key.2 == *alias_table
                && key.3 == adopted
            {
                return defs.clone();
            }
        }
        let defs = alias_table.outbound_definitions(&tool_registry.definitions(), expose);
        // PERF-003: also cache the tool-name list used by the `ToolsSent`
        // event so we don't allocate ~111 Strings on every loop step.
        let names: Arc<[String]> = defs.iter().map(|t| t.name.clone()).collect();
        // P-7: pre-compute the total serialised byte size of the tool
        // definitions so `estimate_request_bytes`-style estimators can
        // reuse the sum without re-serialising every schema per step.
        let tool_bytes = estimate_tool_definition_bytes(&defs);
        {
            let mut guard = self.cached_tool_definitions.write();
            *guard = Some((
                (
                    tool_registry.version(),
                    expose,
                    alias_table.clone(),
                    adopted,
                ),
                defs.clone(),
            ));
        }
        {
            let mut names_guard = self.cached_tool_names.write();
            *names_guard = Some(names);
        }
        {
            let mut bytes_guard = self.cached_tool_definition_bytes.write();
            *bytes_guard = Some(tool_bytes);
        }
        defs
    }

    /// Returns `true` when this session's `tools.expose_alias_names` asks for
    /// the alias spellings in the outbound tool list (FR-015).
    ///
    /// Read through [`Self::load_config_cached`] so the helper needs no config
    /// argument and the same mtime-cached config every other per-turn read uses
    /// is what decides. An empty table already means "advertising has nothing to
    /// add", and the default is off, which is the behaviour every build had
    /// before this switch existed.
    fn tool_names_exposed(&self, alias_table: &AliasTable) -> bool {
        !alias_table.is_empty() && self.load_config_cached().tools.expose_alias_names
    }

    /// Return the cached total serialised byte size of the tool definitions
    /// (P-7). Populated alongside [`get_cached_tool_definitions`]; returns
    /// `None` when the cache is empty or invalidated.
    pub(crate) fn get_cached_tool_definition_bytes(&self) -> Option<u64> {
        self.cached_tool_definition_bytes.read().as_ref().copied()
    }

    /// The names in this turn's model-facing tool surface that can mutate the
    /// workspace - the membership test of the automatic sub-agent YOLO scope.
    ///
    /// The category question is answered from the registry, not from the name:
    /// every exposed name is resolved back to its [`crate::tool::Tool`] and its
    /// `permission_category()` is classified by
    /// [`crate::session::permissions::is_write_capable_permission_category`].
    /// A name the registry no longer holds (a registry rebuilt since the
    /// definitions were cached) is treated as write-capable, so a stale cache
    /// can only widen caution, never widen the bypass.
    fn write_capable_tools(
        &self,
        tool_registry: &ToolRegistry,
        definitions: &[ToolDefinition],
    ) -> Arc<std::collections::HashSet<String>> {
        let set = definitions
            .iter()
            .filter(|def| {
                tool_registry.get(&def.name).is_none_or(|tool| {
                    crate::session::permissions::is_write_capable_permission_category(
                        tool.permission_category(),
                    )
                })
            })
            .map(|def| def.name.clone())
            .collect();
        Arc::new(set)
    }

    /// Return the per-session system-prompt component cache, creating it
    /// on first use (FR-008, FR-009).
    ///
    /// Sharing a single `SystemPromptCache` across all turns of a session
    /// lets the tool definitions and the code-index guidance be computed at
    /// most once per process-user-message instead of once per step.  The cache is advisory: a miss is always
    /// acceptable, it exists only to skip the work when inputs are
    /// unchanged.
    pub fn system_prompt_cache(&self) -> Arc<SystemPromptCache> {
        {
            let guard = self.system_prompt_cache.read();
            if let Some(ref cache) = *guard {
                return cache.clone();
            }
        }
        let cache = Arc::new(SystemPromptCache::new());
        let mut guard = self.system_prompt_cache.write();
        *guard = Some(cache.clone());
        cache
    }

    /// Terminal [`FinishReason`] of the last `MessageEnd` on `session_id`,
    /// if the run reached the normal finalise path. Read by
    /// `AgentManager::spawn_background_mode` when composing the
    /// `SubagentComplete` event so the published `finish_reason` reflects
    /// the real loop outcome (e.g. `"truncation"` for a silently-cut run)
    /// instead of a hard-coded `"stop"`.
    pub fn last_message_end_reason(
        &self,
        session_id: &str,
    ) -> Option<codemason_types::event::FinishReason> {
        self.last_message_end_reason
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session_id)
            .cloned()
    }

    /// Invalidate the P-2 config cache (force the next `prepare_client`
    /// call to re-read `codemason.json` from disk). Call this when the config
    /// is known to have changed externally (e.g. after a `/config save`
    /// slash command) so the next turn picks up the new values.
    pub fn invalidate_config_cache(&self) {
        let mut guard = self.cached_config.lock();
        *guard = None;
    }

    /// Resolve the per-turn [`codemason_config::Config`], using the P-2 mtime
    /// cache to skip the disk read when none of the contributing config
    /// files have changed since the last load.
    ///
    /// Returns the config wrapped in `Arc` so it can be cloned cheaply into
    /// the per-turn `TurnClient` and per-tool-call [`ToolContext`]s.
    pub fn load_config_cached(&self) -> Arc<codemason_config::Config> {
        self.read_config().0
    }

    /// [`Self::load_config_cached`] without its fallback: the config that is in
    /// force, for a caller that must not act on another one.
    ///
    /// # Errors
    ///
    /// Returns an error while a config file cannot be loaded, and while the file
    /// that `CODEMASON_CONFIG` names is missing.
    pub fn load_config_in_force(&self) -> anyhow::Result<Arc<codemason_config::Config>> {
        let (config, load_error) = self.read_config();
        if let Some(error) = load_error {
            anyhow::bail!(error);
        }
        // Loading skips a file that is not there, for example while it is being
        // replaced.
        if let Some(named) = std::env::var_os("CODEMASON_CONFIG")
            && !named.to_string_lossy().trim().is_empty()
            && !config.config_paths.contains(&PathBuf::from(&named))
        {
            anyhow::bail!(
                "`{}`, which CODEMASON_CONFIG names, was not found",
                PathBuf::from(named).display()
            );
        }
        Ok(config)
    }

    /// The config from the cache or the disk, and why it is only the fallback if
    /// it is.
    pub(crate) fn read_config(&self) -> (Arc<codemason_config::Config>, Option<String>) {
        use std::time::SystemTime;
        let env_overrides_present = std::env::var_os("CODEMASON_CONFIG").is_some()
            || std::env::var_os("CODEMASON_CONFIG_CONTENT").is_some();
        // Try the cache: valid only when the entry was built without env-var
        // overrides and every recorded file's mtime is unchanged. Reading the
        // recorded flag rather than recomputing it lets a caller pin a config
        // in the cache (the test fixture does) even when the ambient process
        // sets an override variable.
        {
            let guard = self.cached_config.lock();
            if let Some(cached) = guard.as_ref()
                && !cached.env_overrides_present
                && cached.file_mtimes.iter().all(|(path, mtime)| {
                    std::fs::metadata(path).and_then(|m| m.modified()).ok() == *mtime
                })
            {
                return (Arc::clone(&cached.config), cached.load_error.clone());
            }
        }
        // Cache miss (or invalid): reload from disk. A broken project
        // codemason.json must not drop the user's global deny rules and hooks,
        // so the fallback is the user-global config alone rather than defaults.
        let (cfg, load_error) = match codemason_config::Config::load() {
            Ok(cfg) => {
                config_loaded(Path::new(LAUNCH_CONFIG));
                (cfg, None)
            }
            Err(e) => {
                config_broken(Path::new(LAUNCH_CONFIG), &e, CONFIG_LOAD_FAILED);
                (fallback_global_config(), Some(format!("{e:#}")))
            }
        };
        let cfg = with_dirs_in_force(cfg);
        // Record every candidate config path, including the ones that did not
        // exist: `cfg.config_paths` only lists files that were loaded, so a file
        // created later (by another process or an editor) would otherwise never
        // invalidate the cache.
        let mut watched_paths: Vec<PathBuf> = cfg.config_paths.clone();
        if let Some(global) = codemason_config::Config::global_config_path()
            && !watched_paths.contains(&global)
        {
            watched_paths.push(global);
        }
        watched_paths.extend(codemason_config::Config::config_write_target());
        if let Ok(cwd) = std::env::current_dir() {
            let project = cwd.join(".codemason").join("codemason.json");
            let project = std::path::absolute(&project).unwrap_or(project);
            if !watched_paths.contains(&project) {
                watched_paths.push(project);
            }
        }
        let file_mtimes: Vec<(PathBuf, Option<SystemTime>)> = watched_paths
            .into_iter()
            .map(|path| {
                let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
                (path, mtime)
            })
            .collect();
        let arc = Arc::new(cfg);
        let mut guard = self.cached_config.lock();
        *guard = Some(CachedConfig {
            config: Arc::clone(&arc),
            file_mtimes,
            env_overrides_present,
            load_error: load_error.clone(),
        });
        (arc, load_error)
    }

    /// The code index for the project that contains `working_dir`
    /// (spec MULTISESSION M8): the launch project's index for a directory in
    /// the launch project, otherwise that project's registered index.
    ///
    /// A project whose index was explicitly disabled
    /// ([`Self::disable_project_code_index`]) has none, launch project
    /// included: the disabled state is recorded in `project_code_indexes`, so
    /// it also masks the launch fallback.
    ///
    /// # Arguments
    ///
    /// * `working_dir` - a session's working directory.
    ///
    /// # Returns
    ///
    /// The index, or `None` when that project has no open index.
    pub fn code_index_for(
        &self,
        working_dir: &std::path::Path,
    ) -> Option<Arc<codemason_codeindex::CodeIndex>> {
        let root = PathBuf::from(codemason_storage::project_root(
            &working_dir.display().to_string(),
        ));
        match self.project_code_indexes.lock().get(&root) {
            Some(Some(index)) => return Some(Arc::clone(index)),
            Some(None) => return None,
            None => {}
        }
        let launch_root = std::env::current_dir()
            .map(|cwd| PathBuf::from(codemason_storage::project_root(&cwd.display().to_string())));
        match launch_root {
            Ok(launch) if launch == root => self.code_index.get().cloned(),
            // A working directory that is not in the launch project has no
            // index until one is registered for its project.
            Ok(_) => None,
            Err(e) => {
                tracing::warn!(error = %e, "cannot resolve launch directory; using launch index");
                self.code_index.get().cloned()
            }
        }
    }

    /// The tool registry a session working in `working_dir` uses
    /// (spec MULTISESSION M8): its project's own registry when that project
    /// has opened its MCP servers, otherwise the base registry - in both cases
    /// plus the tools of the project's plugins, when its host is open.
    ///
    /// # Arguments
    ///
    /// * `working_dir` - a session's working directory.
    pub fn tool_registry_for(&self, working_dir: &std::path::Path) -> Arc<ToolRegistry> {
        let registry = self.registry_without_plugins(working_dir);
        self.plugin_hosts.layer(working_dir, registry, None)
    }

    /// [`Self::tool_registry_for`] a session that goes by `rules`. Below a job's
    /// run it has no tool that the process brought in: an MCP server counts when
    /// the job's config has it switched on and defined as it runs, and the
    /// plugins of the folder when they run with that config's settings.
    pub(crate) fn tool_registry_under(
        &self,
        working_dir: &std::path::Path,
        rules: Option<&super::job_rules::JobRules>,
    ) -> Arc<ToolRegistry> {
        let Some(rules) = rules else {
            return self.tool_registry_for(working_dir);
        };
        let registry = own_servers_only(
            self.registry_without_plugins(working_dir),
            &rules.config.mcp,
        );
        let plugins = rules.config.plugins.clone().unwrap_or_default();
        self.plugin_hosts
            .layer(working_dir, registry, Some(&plugins))
    }

    /// The registry of `working_dir`'s project before its plugins' tools.
    fn registry_without_plugins(&self, working_dir: &std::path::Path) -> Arc<ToolRegistry> {
        let root = PathBuf::from(codemason_storage::project_root(
            &working_dir.display().to_string(),
        ));
        let mut projects = self.project_tool_registries.lock();
        match projects.get_mut(&root) {
            Some(project) => {
                let base_version = self.tool_registry.version();
                if project.base_version != base_version {
                    project.registry =
                        build_project_registry(&self.tool_registry, &project.wrappers);
                    project.base_version = base_version;
                }
                Arc::clone(&project.registry)
            }
            None => Arc::clone(&self.tool_registry),
        }
    }

    /// The tool registry of a stored session's project, below a job's run that of
    /// its rules; the base registry for a session that is not stored. Without the
    /// tools of any MCP server when that cannot be looked up.
    pub(crate) fn session_tool_registry(&self, session_id: &str) -> Arc<ToolRegistry> {
        let found = self
            .session_manager
            .get_session(session_id)
            .and_then(|session| {
                let Some(session) = session else {
                    return Ok(None);
                };
                let rules = super::job_rules::load(self.session_manager.storage(), session_id)?;
                Ok(Some((session, rules)))
            });
        match found {
            Ok(Some((session, rules))) => {
                self.tool_registry_under(&session.directory, rules.as_ref())
            }
            Ok(None) => Arc::clone(&self.tool_registry),
            Err(e) => {
                tracing::warn!(error = %e, session_id, "session not read; using the built-in tools");
                own_servers_only(Arc::clone(&self.tool_registry), &HashMap::new())
            }
        }
    }

    /// Starts loading the enabled plugins of the project `working_dir` is in,
    /// unless its host is open already (spec `plugins` FR-008). Changed plugin
    /// settings restart it. Returns at once; a turn waits for the result through
    /// [`Self::plugins_ready`].
    ///
    /// # Returns
    ///
    /// A lease that keeps the project open for as long as it is held.
    pub fn open_plugin_host(
        &self,
        working_dir: &std::path::Path,
    ) -> crate::plugin_host::PluginLease {
        self.open_plugin_host_under(working_dir, None)
    }

    /// [`Self::open_plugin_host`] for a session that goes by `rules`. Below a
    /// job's run they are the settings, and a host that is open already stays as
    /// it is: other sessions use it.
    fn open_plugin_host_under(
        &self,
        working_dir: &std::path::Path,
        rules: Option<&super::job_rules::JobRules>,
    ) -> crate::plugin_host::PluginLease {
        let root = PathBuf::from(codemason_storage::project_root(
            &working_dir.display().to_string(),
        ));
        let config = match rules {
            Some(rules) => Arc::clone(&rules.config),
            None => self.load_config_for(&root),
        };
        let plugins = config.plugins.clone().unwrap_or_default();
        self.plugin_hosts
            .open(working_dir, &plugins, &self.tool_registry, rules.is_none())
    }

    /// Opens the plugin host of `working_dir`'s project when needed and waits
    /// until its plugins have loaded. Each plugin's load is bounded by
    /// `plugins.max_entry_ms`.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session that is shown what the plugins report.
    /// * `working_dir` - that session's working directory.
    ///
    /// # Returns
    ///
    /// A lease that keeps the project open for as long as it is held.
    pub async fn plugins_ready(
        &self,
        session_id: &str,
        working_dir: &std::path::Path,
    ) -> crate::plugin_host::PluginLease {
        self.plugins_ready_under(session_id, working_dir, None)
            .await
    }

    /// [`Self::plugins_ready`] for a session that goes by `rules`.
    pub(crate) async fn plugins_ready_under(
        &self,
        session_id: &str,
        working_dir: &std::path::Path,
        rules: Option<&super::job_rules::JobRules>,
    ) -> crate::plugin_host::PluginLease {
        let lease = self.open_plugin_host_under(working_dir, rules);
        self.plugin_hosts
            .loaded(working_dir, session_id, &self.event_bus)
            .await;
        // A lazy-load epoch keeps the definitions it started with, so a plugin
        // tool that appeared or changed its parameters since would stay
        // unreachable or outdated until a compaction.
        let adopted = self.adopted_sets();
        let outdated = adopted.get(session_id).is_some_and(|set| {
            self.tool_registry_under(working_dir, rules)
                .definitions()
                .iter()
                .filter(|tool| tool.name.starts_with("plugin_"))
                .any(|tool| {
                    set.catalogue().bundle_of(&tool.name).is_none()
                        || set
                            .definition(&tool.name)
                            .is_some_and(|held| held.parameters != tool.parameters)
                })
        });
        if outdated {
            adopted.remove_set(session_id);
        }
        lease
    }

    /// Whether `working_dir`'s project runs any plugin JavaScript. Opens the
    /// project's host when needed, without waiting for the plugins to load.
    #[must_use]
    pub fn has_plugin_host(&self, working_dir: &std::path::Path) -> bool {
        let _lease = self.open_plugin_host(working_dir);
        self.plugin_hosts.has_host(working_dir)
    }

    /// The slash commands the plugins of `working_dir`'s project handle in
    /// JavaScript, each with its plugin's id (spec `plugins` FR-031). Empty until
    /// the plugins have loaded.
    #[must_use]
    pub fn running_plugin_commands(
        &self,
        working_dir: &std::path::Path,
    ) -> Vec<(String, codemason_plugins::PluginCommandDef)> {
        self.plugin_hosts.commands(working_dir)
    }

    /// Runs a plugin's JavaScript slash command and waits for its text, loading
    /// the project's plugins first when needed (spec `plugins` FR-031). The time
    /// limit is `plugins.max_execution_ms`.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session that is shown what the plugin reports.
    /// * `working_dir` - that session's working directory.
    /// * `plugin_id` - the plugin that contributes the command.
    /// * `name` - the command's own name, without a namespace.
    /// * `args` - the text typed after the command.
    ///
    /// # Returns
    ///
    /// The text the command returned, which may be empty.
    ///
    /// # Errors
    ///
    /// Returns an error when the plugin is not loaded or the command fails.
    pub async fn run_plugin_command(
        &self,
        session_id: &str,
        working_dir: &std::path::Path,
        plugin_id: &str,
        name: &str,
        args: &str,
    ) -> anyhow::Result<String> {
        // Not `plugins_ready`: a turn of this session may be running, and it
        // keeps the tool definitions it started with.
        let _lease = self.open_plugin_host(working_dir);
        self.plugin_hosts
            .loaded(working_dir, session_id, &self.event_bus)
            .await;
        self.plugin_hosts
            .run_command(
                working_dir,
                plugin_id,
                name,
                args,
                session_id,
                &self.event_bus,
            )
            .await
    }

    /// Makes every open project adopt a change to the installed or enabled
    /// plugins (spec `plugins` FR-011, FR-012). Returns at once; the next turn
    /// waits for the change.
    pub fn sync_plugin_hosts(&self) {
        for root in self.plugin_hosts.sync() {
            self.open_plugin_host(&root);
        }
    }

    /// Closes the plugin host of every project that no session uses any more. A
    /// project with a running turn stays open.
    ///
    /// # Arguments
    ///
    /// * `open_dirs` - the working directories of the open sessions.
    pub fn close_unused_plugin_hosts(&self, open_dirs: &[PathBuf]) {
        self.plugin_hosts.close_unused(open_dirs);
    }

    /// Connects a project's own MCP servers and gives its sessions a tool
    /// registry with those servers' tools instead of the launch project's
    /// (spec MULTISESSION M8). Servers switched off in the enable ledger are
    /// registered as disabled, as at startup.
    ///
    /// # Arguments
    ///
    /// * `project_root` - the project's root.
    /// * `servers` - the project's merged server list (configured plus
    ///   plugin-contributed).
    ///
    /// # Returns
    ///
    /// The number of servers that connected.
    pub async fn open_project_mcp(
        &self,
        project_root: PathBuf,
        servers: Vec<(String, codemason_config::McpServerConfig)>,
    ) -> usize {
        let mut project_client = crate::mcp::McpClient::with_working_dir(project_root.clone());
        project_client.set_notification_sink(self.mcp_notification_sink());
        let client = Arc::new(tokio::sync::RwLock::new(project_client));
        // Register first (no MCP tools yet) so a release that arrives while
        // the servers connect can find and stop this client.
        let previous = self.project_tool_registries.lock().insert(
            project_root.clone(),
            ProjectToolRegistry {
                client: Arc::clone(&client),
                wrappers: Vec::new(),
                registry: build_project_registry(&self.tool_registry, &[]),
                base_version: self.tool_registry.version(),
            },
        );
        if let Some(previous) = previous {
            previous.client.write().await.shutdown().await;
        }
        self.invalidate_tool_cache();

        let still_wanted = |this: &Self| {
            this.project_tool_registries
                .lock()
                .get(&project_root)
                .is_some_and(|project| Arc::ptr_eq(&project.client, &client))
        };
        let ledger = crate::mcp::McpEnableLedger::load();
        let mut connected = 0;
        for (id, cfg) in servers {
            if !still_wanted(self) {
                client.write().await.shutdown().await;
                return 0;
            }
            if !crate::mcp::is_server_enabled(&cfg, &ledger, &id) {
                client.write().await.register_disabled(&id, cfg);
                continue;
            }
            match client.write().await.connect(&id, cfg).await {
                Ok(()) => connected += 1,
                Err(e) => tracing::warn!(
                    error = %e,
                    server_id = %id,
                    project = %project_root.display(),
                    "project MCP server failed to connect"
                ),
            }
        }
        let per_server = {
            let c = client.read().await;
            c.servers()
                .iter()
                .filter(|server| server.status == crate::mcp::McpStatus::Connected)
                .cloned()
                .collect::<Vec<_>>()
        };
        let mut wrappers: Vec<Arc<dyn crate::tool::Tool>> = Vec::new();
        for server in per_server {
            let bridged = crate::tool::mcp_tool::bridge_server(&server, &client);
            wrappers.extend(
                bridged
                    .wrappers
                    .into_iter()
                    .map(|w| Arc::new(w) as Arc<dyn crate::tool::Tool>),
            );
        }
        let published = {
            let mut projects = self.project_tool_registries.lock();
            match projects.get_mut(&project_root) {
                Some(project) if Arc::ptr_eq(&project.client, &client) => {
                    project.registry = build_project_registry(&self.tool_registry, &wrappers);
                    project.wrappers = wrappers;
                    project.base_version = self.tool_registry.version();
                    true
                }
                _ => false,
            }
        };
        if !published {
            // Released while connecting: stop what was started.
            client.write().await.shutdown().await;
            return 0;
        }
        self.invalidate_tool_cache();
        connected
    }

    /// Shuts down a project's MCP servers once no open session uses the
    /// project (spec MULTISESSION M8). Its sessions fall back to the base
    /// registry.
    pub async fn release_project_mcp(&self, project_root: &std::path::Path) {
        let removed = self.project_tool_registries.lock().remove(project_root);
        if let Some(project) = removed {
            project.client.write().await.shutdown().await;
            self.invalidate_tool_cache();
        }
    }

    /// The MCP client of a project that opened its own servers.
    pub fn project_mcp_client(
        &self,
        project_root: &std::path::Path,
    ) -> Option<Arc<tokio::sync::RwLock<crate::mcp::McpClient>>> {
        self.project_tool_registries
            .lock()
            .get(project_root)
            .map(|project| Arc::clone(&project.client))
    }

    /// Registers the code index of a project other than the launch project
    /// (spec MULTISESSION M8), replacing any earlier one for that root.
    pub fn register_project_code_index(
        &self,
        project_root: PathBuf,
        index: Arc<codemason_codeindex::CodeIndex>,
    ) {
        self.project_code_indexes
            .lock()
            .insert(project_root, Some(index));
        self.invalidate_tool_cache();
    }

    /// Releases a project's code index once no open session uses it
    /// (spec MULTISESSION M8).
    pub fn release_project_code_index(&self, project_root: &std::path::Path) {
        if self
            .project_code_indexes
            .lock()
            .remove(project_root)
            .is_some()
        {
            self.invalidate_tool_cache();
        }
    }

    /// Records that a project's code index was explicitly disabled
    /// (`/codeindex off`), so [`Self::code_index_for`] reports it unavailable
    /// to that project's sessions (spec MULTISESSION M8).
    ///
    /// Releasing the registry entry alone is not enough for the launch
    /// project: its sessions would fall through to the immutable
    /// [`Self::code_index`] set at startup and keep their tools. Registering
    /// an index for the project ([`Self::register_project_code_index`], which
    /// `/codeindex on` does) clears the record again.
    pub fn disable_project_code_index(&self, project_root: &std::path::Path) {
        self.project_code_indexes
            .lock()
            .insert(project_root.to_path_buf(), None);
        self.invalidate_tool_cache();
    }

    /// Resolve the per-turn config for a session working in `directory`
    /// (spec MULTISESSION M6).
    ///
    /// A session whose directory has its own `.codemason/codemason.json` (and is
    /// not the process cwd) gets that project's config through
    /// [`codemason_config::Config::load_for`], which keeps its own mtime cache
    /// per directory. Every other session - the process cwd, or a directory
    /// with no project config - gets the launch config from
    /// [`Self::load_config_cached`], exactly as before multi-session. A
    /// broken config falls back to defaults and is logged.
    ///
    /// # Arguments
    ///
    /// * `directory` - the session's working directory.
    pub fn load_config_for(&self, directory: &std::path::Path) -> Arc<codemason_config::Config> {
        if Self::has_launch_config(directory) {
            return self.load_config_cached();
        }
        match codemason_config::Config::load_for(directory) {
            Ok(cfg) => {
                config_loaded(directory);
                Arc::new(with_dirs_in_force(cfg))
            }
            Err(e) => {
                config_broken(directory, &e, CONFIG_LOAD_FAILED);
                Arc::new(with_dirs_in_force(fallback_global_config()))
            }
        }
    }

    /// Whether a session in `directory` works with the launch config, as
    /// [`Self::load_config_for`] describes.
    pub(crate) fn has_launch_config(directory: &std::path::Path) -> bool {
        let canonical = |p: &std::path::Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        let in_cwd =
            std::env::current_dir().is_ok_and(|cwd| canonical(&cwd) == canonical(directory));
        let own_config = directory
            .join(".codemason")
            .join("codemason.json")
            .is_file();
        in_cwd || !own_config
    }

    /// C-001: load (and cache) the skill registry for a working directory,
    /// invalidating when any scanned skill directory's mtime changes.
    ///
    /// Returns `None` when no skill directories exist and no skills would be
    /// discovered, so callers can cheaply skip the system-prompt skill section.
    pub fn skill_registry(
        &self,
        working_dir: &std::path::Path,
        extra_dirs: &[String],
    ) -> Option<crate::skill::SkillRegistry> {
        // FR-029 skills bridge: enabled plugins contribute skill directories,
        // appended to the config `extra_dirs`. Compute the effective list once
        // so the cache key and the load call can never disagree.
        let effective_extra_dirs = crate::skill::effective_skill_dirs(working_dir, extra_dirs);
        let extra_dirs: &[String] = &effective_extra_dirs;
        // Collect the candidate skill directories from the same helper the
        // loader scans with, so the cache is invalidated precisely when the scan
        // inputs change (including the AgentSkills `.agents/skills/` roots).

        // Fast path: cached registry still valid (checked before collecting
        // fresh mtimes so a cache hit does no directory stat sweep).
        {
            let guard = self.skill_registry_cache.lock();
            if let Some(cached) = guard.as_ref()
                && cached.working_dir == working_dir
                && cached.extra_dirs == extra_dirs
                && cached
                    .dir_mtimes
                    .iter()
                    .all(|(d, mt)| std::fs::metadata(d).and_then(|m| m.modified()).ok() == *mt)
            {
                return Some(cached.registry.clone());
            }
        }

        // Record every discovery root, including the ones that do not exist yet
        // (`None`), so a skill directory created after this load invalidates the
        // cache instead of leaving the empty registry cached forever.
        let dir_mtimes: Vec<(PathBuf, Option<std::time::SystemTime>)> =
            crate::skill::loader::discovery_roots(working_dir, extra_dirs)
                .into_iter()
                .map(|root| {
                    let mtime = std::fs::metadata(&root.dir).and_then(|m| m.modified()).ok();
                    (root.dir, mtime)
                })
                .collect();

        // Cache miss or invalid: reload from disk.
        let registry = crate::skill::SkillRegistry::load(working_dir, extra_dirs);
        let mut guard = self.skill_registry_cache.lock();
        *guard = Some(CachedSkillRegistry {
            registry: registry.clone(),
            dir_mtimes,
            extra_dirs: extra_dirs.to_vec(),
            working_dir: working_dir.to_path_buf(),
        });
        Some(registry)
    }
    /// [`session_config`] for the async turn path, off the runtime's threads.
    ///
    /// # Errors
    ///
    /// As [`session_config`].
    ///
    /// [`session_config`]: crate::scheduled::backend::session_config
    pub(crate) async fn session_config_for(
        &self,
        cfg: &Arc<codemason_config::Config>,
        session_id: &str,
    ) -> Result<Arc<codemason_config::Config>> {
        let cfg = Arc::clone(cfg);
        let id = session_id.to_string();
        self.storage_op(move |s| crate::scheduled::backend::session_config(&cfg, s, &id))
            .await
    }

    /// Run a blocking storage operation on a dedicated thread to avoid
    /// stalling the Tokio runtime.
    ///
    /// (AgentPerf T-012 / FR-010 / FR-011.)  This is the canonical
    /// way for the agent action loop to talk to the underlying SQLite
    /// store.  All callers MUST go through this helper rather than
    /// calling `Storage` methods directly from the async path, so the
    /// executor is never blocked on synchronous I/O.
    pub async fn storage_op<F, T>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&crate::storage::Storage) -> Result<T> + Send + 'static,
        T: Send + 'static,
    {
        let storage = self.session_manager.storage().clone();
        tokio::task::spawn_blocking(move || f(&storage))
            .await
            .map_err(|e| anyhow::anyhow!("storage task panicked: {e}"))?
    }

    /// Ends a turn that must not start, because of `error`.
    async fn refuse_turn(
        &self,
        session_id: &str,
        user_msg_id: &str,
        error: anyhow::Error,
    ) -> Result<Message> {
        self.publish_turn_error(session_id, user_msg_id, &format!("{error:#}"));
        self.terminate_loop_on_fatal_error(session_id, &error, None)
            .await;
        Err(error)
    }

    /// Processes a user message within an agent session.
    ///
    /// Persists the user message, then enters an agentic loop that streams
    /// LLM responses, executes tool calls, and feeds results back to the model
    /// until completion or the agent's max-step limit is reached.
    ///
    /// # Errors
    ///
    /// Returns an error if the configured model or provider is missing, if the
    /// API key cannot be resolved, or if an LLM call fails.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # async fn example() -> anyhow::Result<()> {
    /// use std::sync::Arc;
    /// use std::sync::atomic::AtomicBool;
    /// use codemason_agent::session::processor::SessionProcessor;
    /// use codemason_agent::agent::AgentInfo;
    ///
    /// // Assumes `processor` is a fully configured SessionProcessor.
    /// # let processor: SessionProcessor = todo!();
    /// let agent = AgentInfo::new("coder", "A coding assistant");
    /// let cancel = Arc::new(AtomicBool::new(false));
    /// let reply = processor.process_message("session-1", "Hello!", &agent, cancel).await?;
    /// println!("Assistant replied: {}", reply.text_content());
    /// # Ok(())
    /// # }
    /// ```
    pub async fn process_message(
        &self,
        session_id: &str,
        user_text: &str,
        agent: &AgentInfo,
        cancel_flag: Arc<AtomicBool>,
    ) -> Result<Message> {
        let user_msg = Message::user_text(session_id, user_text);
        self.process_user_message(session_id, user_msg, agent, cancel_flag)
            .await
    }

    /// Process a pre-built user [`Message`] (e.g. one containing image attachments).
    ///
    /// Unlike [`process_message`] which always creates a plain-text user message,
    /// this method accepts any `Message` so the TUI can pass multipart messages
    /// that include [`MessagePart::Image`] parts alongside the text.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - The user message cannot be stored in the database
    /// - The configured model or provider is missing
    /// - The API key for the provider cannot be resolved
    /// - An LLM API call fails
    /// - Tool execution fails and no tool-result recovery is possible
    /// - The processing is cancelled via the cancel flag
    ///
    /// [`process_message`]: Self::process_message
    pub async fn process_user_message(
        &self,
        session_id: &str,
        user_msg: Message,
        agent: &AgentInfo,
        cancel_flag: Arc<AtomicBool>,
    ) -> Result<Message> {
        let session_id_arc: std::sync::Arc<str> = std::sync::Arc::from(session_id);
        #[allow(clippy::needless_borrow)]
        let session_id: &str = &session_id_arc;
        let _working = super::working::Working::begin(session_id);
        crate::desk::desk().begin_turn(session_id);

        // 1. Store user message, then start the turn's activity-log run.
        let run_id = self.store_turn_user_message(session_id, &user_msg).await?;
        let turn_user_msg_id = user_msg.id.clone();

        // Looked up once, so that the whole turn goes by the same rules.
        let rules = match self.job_rules(session_id).await {
            Ok(rules) => rules,
            Err(e) => return self.refuse_turn(session_id, &user_msg.id, e).await,
        };
        let config = self.config_under(rules.as_ref());

        // Every real turn carries a resolved thinking config. A sub-agent, a
        // background agent, a team member and a `cdmn turn` from `cdmn serve`
        // all arrive here with an agent that has none - only an interactive turn
        // is resolved through `App::apply_selected_model_and_thinking` - and
        // leaving it to the provider default would give such a turn something
        // the user did not ask for (on a reasoning model, "thinking on", even
        // under `/thinking off`).
        let turn_agent = {
            let mut turn_agent = agent.clone();
            crate::agent::apply_turn_thinking(
                &mut turn_agent,
                &config,
                &self.provider_registry,
                crate::agent::persisted_thinking_level(self.session_manager.storage()),
            );
            turn_agent
        };
        let agent = &turn_agent;

        // ACP agents (spec `openhands` FR-022): when the active agent is bound to
        // an external ACP agent, relay the turn to it over JSON-RPC on stdio
        // instead of routing it to a local codemason LLM provider. A relay failure
        // fails the turn and never falls back to a local provider (FR-036).
        let acp_agent = super::acp_dispatch::acp_agent_for(&config, agent).cloned();
        if let Some(acp_agent) = acp_agent {
            if let Err(e) = self.refuse_acp_in_confined_job(session_id, agent).await {
                return self.refuse_turn(session_id, &user_msg.id, e).await;
            }
            return self
                .process_acp_turn(session_id, acp_agent, &user_msg, cancel_flag, &run_id)
                .await;
        }

        // Remote backend (spec `openhands` FR-021): when the active execution
        // backend is `remote`, drive the turn against that server's REST+SSE API
        // and mirror its event stream into the local bus. The turn's tools run on
        // the remote host; a relay failure surfaces in the TUI and never re-runs
        // the turn locally (FR-031, FR-034).
        let remote = match self.remote_backend_for_active(&config, session_id).await {
            Ok(remote) => remote,
            Err(e) => return self.refuse_turn(session_id, &user_msg.id, e).await,
        };
        if let Some(descriptor) = remote {
            return self
                .process_remote_turn(session_id, &descriptor, &user_msg, cancel_flag, &run_id)
                .await;
        }

        // 2. Prepare LLM client, config, working dir, team context
        // T-007 (FR-011): a stage failure before the loop body (missing
        // model/provider, unusable key, client construction failure) is an
        // unrecoverable provider-stage error - terminate an active loop with
        // status `error` and surface the reason; no retry of the stage.
        let turn = match self
            .prepare_client(session_id, &user_msg.id, agent, rules, &cancel_flag)
            .await
        {
            Ok(turn) => turn,
            Err(e) => {
                self.terminate_loop_on_fatal_error(session_id, &e, None)
                    .await;
                return Err(e);
            }
        };

        // A session's first turn starts its lazy-load cache epoch (spec
        // `metatoolspec` FR-016): the adopted set is built once per session so
        // later loads append to one stable array, and an epoch reset is what
        // rebuilds it. A session that already has a set keeps it, unless it
        // has since got or lost the tools of the workflow editor, for example
        // by moving to a sandbox.
        let editor_tools_changed = self.note_editor_tools(session_id, &turn, agent);
        // Likewise when the person turns `DESK` on or off.
        let desk_changed = {
            let offered = turn.tool_registry.get(crate::desk::TOOL).is_some()
                && !crate::desk::is_withheld(session_id, self.session_manager.storage());
            let sets = turn.tool_registry.adopted_sets();
            sets.offer_desk_tool(session_id, offered)
        };
        // Likewise a chat that is switched to `/plan`, and back.
        let limit_changed = turn
            .tool_registry
            .adopted_sets()
            .limit_tools(session_id, agent.tool_limit);
        if codemason_config::tools_lazy_load::mode() != codemason_config::LazyLoadMode::Off
            && crate::tool::lazy_load::resolve_failure().is_none()
            && (editor_tools_changed
                || desk_changed
                || limit_changed
                || self.adopted_sets().get(session_id).is_none())
        {
            let previous = self.adopted_sets().get(session_id);
            self.reset_epoch(
                session_id,
                crate::tool::lazy_load::EpochReason::SessionStart,
            );
            // What the session had loaded stays loaded. The new set drops the
            // names it does not have.
            for block in previous.iter().flat_map(|set| set.loaded()) {
                self.adopted_sets()
                    .append(session_id, &block.bundle, block.tools.clone());
            }
        }

        // T-012: per-run cost tracking. Set up a listener for `Event::TokenUsage`
        // so we can accumulate usage across all loop iterations, then publish a single `Event::RunCostSummary` when the
        // run ends. The listener is aborted on return so it never leaks.
        let usage_accum = Arc::new(Mutex::new((0u64, 0u64)));
        let usage_listener = self.spawn_usage_listener(session_id, usage_accum.clone());
        use crate::session::AbortOnDrop;
        let _usage_guard = AbortOnDrop(usage_listener);

        // The checks of a loop's goal are requests too, but not of the agent, and
        // can be of another model: as `Event::TokenUsage` they would count for the
        // size of the context.
        let check_usage = Arc::new(Mutex::new(Vec::new()));
        let turn_cost = self.turn_cost(
            session_id,
            &turn,
            usage_accum.clone(),
            Arc::clone(&check_usage),
        );
        let publish_run_cost_summary = |duration_ms| turn_cost.publish(duration_ms);

        // 3-5. System prompt, chat history, and the agent-loop setup.
        let setup_msg_id = turn_user_msg_id.clone();
        let (env, mut state) = match self
            .prepare_turn_loop(TurnScope {
                session_id,
                session_id_arc: &session_id_arc,
                agent,
                turn: &turn,
                cancel_flag: &cancel_flag,
                run_id,
                turn_user_msg_id,
                publish_run_cost_summary: &publish_run_cost_summary,
                check_usage: &check_usage,
            })
            .await
        {
            Ok(prepared) => prepared,
            Err(e) => {
                self.publish_turn_error(session_id, &setup_msg_id, &e.to_string());
                self.terminate_loop_on_fatal_error(session_id, &e, Some(&turn.working_dir))
                    .await;
                return Err(e);
            }
        };

        // 6. Agent loop
        loop {
            if let std::ops::ControlFlow::Break(exit) = self.run_loop_step(&env, &mut state).await {
                match exit {
                    StepExit::Continue => continue,
                    StepExit::Break => break,
                    StepExit::Return(result) => return result,
                }
            }
        }

        // 7. Finalize
        self.finish_turn(env, state).await
    }

    /// Persist the turn's user message, announce it on the bus, and record it
    /// in the activity log under a fresh run id.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session the turn belongs to.
    /// * `user_msg` - the user message that opens the turn.
    ///
    /// # Returns
    ///
    /// The [`codemason_types::id::RunId`] that links every activity-log event
    /// of this turn, or the storage error that prevented the message from
    /// being stored.
    async fn store_turn_user_message(
        &self,
        session_id: &str,
        user_msg: &Message,
    ) -> Result<codemason_types::id::RunId> {
        {
            let msg = user_msg.clone();
            self.storage_op(move |s| s.create_message(&msg)).await?;
        }
        self.event_bus.publish(Event::MessageStart {
            session_id: session_id.to_string(),
            message_id: user_msg.id.clone(),
        });

        // Activity log: generate a RunId for this turn and record the user
        // message. The run_id is threaded through the loop to link all
        // events (model messages, tool calls, tool results, termination)
        // for this turn.
        let run_id = codemason_types::id::RunId::new();
        let user_content = user_msg.text_content();
        let user_msg_id = user_msg.id.clone();
        let run_id_for_user = run_id.clone();
        self.record_activity_event(move |log| {
            log.record_model_message(&run_id_for_user, "user", &user_content, Some(user_msg_id))
                .map(Some)
        })
        .await;
        Ok(run_id)
    }

    /// Build the system prompt, the chat history and the agent-loop state for
    /// a turn whose client has already been prepared (steps 3-5 of
    /// [`Self::process_user_message`]).
    ///
    /// # Arguments
    ///
    /// * `scope` - the turn's borrowed inputs (session, agent, client,
    ///   cancel flag, run id, cost-summary publisher).
    ///
    /// # Returns
    ///
    /// The read-only [`TurnEnv`] every loop phase consults and the mutable
    /// [`TurnState`] the loop threads through its steps, or the error from
    /// building the prompt, loading the history, or storing the assistant
    /// placeholder.
    async fn prepare_turn_loop<'a>(
        &self,
        scope: TurnScope<'a>,
    ) -> Result<(TurnEnv<'a>, TurnState)> {
        let TurnScope {
            session_id,
            session_id_arc,
            agent,
            turn,
            cancel_flag,
            run_id,
            turn_user_msg_id,
            publish_run_cost_summary,
            check_usage,
        } = scope;

        // 3. Build system prompt
        let turn_prompt = self
            .collect_turn_prompt(
                session_id,
                agent,
                &turn.model_ref,
                &turn.session_config,
                &turn.working_dir,
                turn.team_context.as_ref(),
                &turn.alias_table,
                &turn.tool_registry,
            )
            .await?;
        // The prompt with every advertised tool: what each step's tool-budget
        // fit renders from (and the estimate the pre-send compaction uses before
        // the first fit has run).
        let system_prompt = turn_prompt.render(&std::collections::HashSet::new());

        // 4. Build chat messages from history
        // P-3: `build_turn_chat_messages` also returns the resolved
        // `context_window` so the orchestrator does not re-resolve it below.
        // PERF-032: the returned history is already an `Arc`, shared with the
        // session-state cache by refcount (no per-turn transcript clone).
        let (chat_messages, last_reported_input_tokens, context_window, reported_anchor_estimate) =
            self.build_turn_chat_messages(session_id, agent, &turn.model_ref, &turn.session_config)
                .await?;

        // 5. Agent loop setup
        let max_steps = agent.max_steps.unwrap_or(DEFAULT_MAX_STEPS) as usize;
        // Interactive-tool block (subagent): sub-agent runs have no attached
        // user, so interactive tools are filtered from the wire surface and
        // denied at dispatch (fail closed).
        let agent_is_subagent = agent.mode == crate::agent::AgentMode::Subagent;
        self.event_bus.set_step(session_id, 0);
        let (tool_definitions, tool_filters): (
            std::sync::Arc<Vec<ToolDefinition>>,
            TurnToolFilters,
        ) = self
            .turn_tool_definitions(
                session_id,
                turn,
                max_steps,
                agent_is_subagent,
                agent.offered_tools().as_deref(),
            )
            .await;
        // The tool-budget fit runs per step (see `fit_tools_for_step`), after
        // the pre-send compaction has settled the history the step sends.
        // P-7: prime the tool-definition byte cache alongside the definitions
        // cache so the per-step request-size estimator can reuse the sum.
        let _ = self.get_cached_tool_definition_bytes();
        // The write-capable subset of the surface the turn starts from; the fit
        // narrows it per step. A read-only run (an `explore` sub-agent, a plan
        // reviewer, a loop restricted to reads) yields an empty set and
        // therefore no automatic YOLO scope; any run that *can* write carries
        // the whole set, so a tool the model was never offered cannot be waved
        // through by a name it never had.
        let write_capable_tools = self.write_capable_tools(&turn.tool_registry, &tool_definitions);
        let total_start = Instant::now();
        // Clear any stale entry from a previous turn on this session so the
        // `last_message_end_reason()` getter only ever observes THIS run's
        // terminal `MessageEnd` reason.
        self.last_message_end_reason
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(session_id);

        let assistant_msg_id = {
            let placeholder = Message::new(session_id, Role::Assistant, vec![]);
            let id = placeholder.id.clone();
            self.storage_op(move |s| s.create_message(&placeholder))
                .await?;
            id
        };

        // P-3: reuse the `context_window` returned by
        // `build_turn_chat_messages` instead of re-resolving it from the
        // provider registry a second time.

        // T-008: take a working copy of the loop tracker (when a goal-driven
        // loop is active) so the FR-017 guard below can consult and update it
        // without holding the `active_loops` lock across an await point.
        // Plain chat turns have no tracker entry and skip the guard entirely.
        let loop_tracker: Option<crate::session::loop_state::LoopTracker> =
            self.active_loops.read().await.get(session_id).copied();
        // T-011 (FR-016): the human-interrupt flag for this session's loop,
        // raised by the TUI `Esc` path
        // ([`SessionProcessor::request_loop_interrupt`]). Plain chat turns
        // have no flag and keep cancelling through `cancel_flag` alone.
        let loop_interrupt_flag = self.active_loop_interrupts.read().get(session_id).cloned();
        // A sub-agent running here can now take messages from the user.
        if let Some(manager) = self.agent_manager.get() {
            manager.open_inbox(session_id);
        }

        let env = TurnEnv {
            session_id,
            session_id_arc,
            agent,
            turn,
            cancel_flag,
            loop_interrupt_flag,
            run_id,
            turn_user_msg_id,
            publish_run_cost_summary,
            check_usage,
            system_prompt: std::sync::Arc::clone(&system_prompt),
            turn_prompt,
            context_window,
            max_steps,
            tool_definitions: std::sync::Arc::clone(&tool_definitions),
            tool_filters,
            assistant_msg_id,
            total_start,
        };
        let state = TurnState {
            // P-6: hold the per-turn chat history as `Arc<Vec<ChatMessage>>`
            // so the per-retry `ChatRequest` can share it by refcount bump
            // instead of cloning the entire `Vec` on every attempt.
            chat_messages,
            last_reported_input_tokens,
            // The step's effective request surface starts at the full one; the
            // per-step fit replaces it when MCP definitions have to be dropped.
            system_prompt,
            tool_definitions,
            write_capable_tools,
            dropped_tools: std::collections::HashSet::new(),
            unfittable_notified: false,
            // Compression hysteresis for this turn starts false; the LLM stage
            // sets it through `LoopState` when compaction actually runs.
            compressed_this_turn: false,
            assistant_parts: std::sync::Arc::new(Vec::new()),
            agent_switch_requested: false,
            agent_complete_requested: false,
            watchdog_timed_out: false,
            subagent_summary_nudged: false,
            stall_nudges: 0,
            consecutive_stall_nudges: 0,
            drift_steps: 0,
            last_interim_parts_count: None,
            turn_snapshot_taken: false,
            cumulative_model_wait_ms: 0,
            compaction_attempted_this_turn: false,
            full_window_compacted: false,
            last_finish_reason: None,
            step_limit_reached: false,
            // P-17: reuse the per-step ContentPart buffers across loop iterations
            // to avoid reallocating two `Vec<ContentPart>`s on every step. They
            // are emptied via `std::mem::take` when pushed into `chat_messages`,
            // so the next iteration starts with an empty (but allocated) Vec.
            assistant_content_parts: Vec::new(),
            tool_result_parts: Vec::new(),
            bg_parts: Vec::new(),
            loop_tracker,
            loop_interrupted: false,
            stop_continuations: 0,
            // PERF-036: memoise the per-step request-token estimate so a step that
            // appends one message does not re-sum the whole history + tool schemas.
            token_tracker: crate::compaction::estimator::RequestTokenTracker::new(),
            reported_anchor_estimate,
            rearm_below_threshold: None,
        };
        Ok((env, state))
    }

    /// Run one iteration of the agent loop: the stop/interrupt gates, the step
    /// counter, the pre-send compaction check, the LLM exchange, and then
    /// either the text-only finish or the tool phase followed by background
    /// injection and the interim save.
    ///
    /// # Arguments
    ///
    /// * `env` - the turn's read-only context.
    /// * `state` - the turn's mutable loop state.
    ///
    /// # Returns
    ///
    /// `ControlFlow::Continue(())` when the step ran to its end, or
    /// `ControlFlow::Break` with the [`StepExit`] the loop must apply
    /// (`continue`, `break`, or return from the turn).
    async fn run_loop_step(
        &self,
        env: &TurnEnv<'_>,
        state: &mut TurnState,
    ) -> std::ops::ControlFlow<StepExit> {
        self.run_step_gates(env, state).await?;
        let step = self.advance_step(env, state).await?;
        crate::hooks::fire_turn_start_hooks(
            &env.turn.parsed_hook_configs,
            &env.turn.working_dir,
            step,
        );
        // Maybe compact (per-iteration pre-send check) - T-008, FR-003,
        // FR-006, FR-008. When `compaction.auto` is enabled and compaction
        // has not already run this turn, estimate the request token load
        // and - if it exceeds `context_window - max(output, buffer)` -
        // invoke the OpenCode-derived summarisation runner before sending
        // the user prompt to the LLM.
        let llm_request_start = std::time::Instant::now();
        self.maybe_compact_before_send(env, state).await;

        // Fit the tool surface to the request budget AFTER compaction settled
        // the history this step sends, so tools are dropped only when the
        // request really is over the window and the tools survive on a turn
        // compaction brings back under it.
        self.fit_tools_for_step(env, state).await;
        self.note_request(env, state);
        // After the fit, so `ToolsSent` advertises the surface this step sends.
        self.publish_tools_sent(env, state, step);

        let mut llm_result = self.run_llm_exchange(env, state).await?;
        self.collect_response_parts(env, state, step, &llm_result, llm_request_start)
            .await;

        // No tool calls - the loop ends here. The agent's text response
        // is the final answer for this turn.
        if llm_result.tool_calls.is_empty() {
            let exit = self
                .finish_text_only_step(env, state, step, &mut llm_result)
                .await;
            crate::hooks::fire_turn_end_hooks(
                &env.turn.parsed_hook_configs,
                &env.turn.working_dir,
                step,
            );
            return std::ops::ControlFlow::Break(exit);
        }

        // T-011 (FR-016): safe point between the LLM response and the
        // tool phase - an interrupt raised while the model was responding
        // aborts the run before any tool executes.
        self.interrupt_safe_point(env, state).await?;

        // Tool dispatch phase. A phase that ends the loop because the agent
        // completed or switched still finished its step, so it fires
        // `on_turn_end`; a watchdog abort, a loop-failure stop, an error or
        // a cancel (which can cut the phase short yet still continue) does
        // not.
        let phase = self.run_tool_phase(env, state, step, &mut llm_result).await;
        let step_completed = !env.interrupt_requested()
            && !state.watchdog_timed_out
            && match &phase {
                std::ops::ControlFlow::Continue(()) => true,
                std::ops::ControlFlow::Break(StepExit::Break) => {
                    state.agent_switch_requested || state.agent_complete_requested
                }
                std::ops::ControlFlow::Break(StepExit::Continue | StepExit::Return(_)) => false,
            };
        if step_completed && phase.is_break() {
            crate::hooks::fire_turn_end_hooks(
                &env.turn.parsed_hook_configs,
                &env.turn.working_dir,
                step,
            );
        }
        phase?;

        // Real work ends a stall streak: only a model that narrates
        // repeatedly WITHOUT acting is bounded. Without this reset one
        // per-turn budget was spent by the first two stalls of a long
        // turn, so every later stall ended the turn silently.
        state.consecutive_stall_nudges = 0;
        crate::drift::after_tool_step(
            env.turn.session_config.drift_watch.as_ref(),
            &mut state.drift_steps,
            &state.assistant_parts,
            env.session_id,
            step,
            &env.turn.working_dir,
            self.session_manager.storage(),
            &self.event_bus,
        );

        self.inject_background_and_save(env, state).await;
        if step_completed {
            crate::hooks::fire_turn_end_hooks(
                &env.turn.parsed_hook_configs,
                &env.turn.working_dir,
                step,
            );
        }
        // The next request holds this reply and the results of its tools, so
        // it does not fit into a window that this reply has filled.
        if !self.has_room_to_continue(env, state).await {
            // The tokens of this step are in the loop's tally already.
            self.end_loop_cut_off(env, CutOff::ContextWindow, (0, 0))
                .await;
            return std::ops::ControlFlow::Break(StepExit::Break);
        }
        std::ops::ControlFlow::Continue(())
    }

    /// The gates that run before a step does any work: the loop's stop flag,
    /// the inter-stage interrupt safe point, the sub-agent suspension wait,
    /// user-inbox delivery, and the loop tracker's budget gate.
    ///
    /// # Arguments
    ///
    /// * `env` - the turn's read-only context.
    /// * `state` - the turn's mutable loop state.
    ///
    /// # Returns
    ///
    /// `ControlFlow::Break(StepExit::Break)` when the loop must stop before
    /// this step, `ControlFlow::Continue(())` otherwise.
    async fn run_step_gates(
        &self,
        env: &TurnEnv<'_>,
        state: &mut TurnState,
    ) -> std::ops::ControlFlow<StepExit> {
        let session_id = env.session_id;
        // T-008 (FR-010, FR-013, FR-014, FR-017): the stop-flag guard.
        // No stage of this iteration may run once the loop's stop flag is
        // set; a budget breach stops the run BEFORE the LLM request, and
        // the per-iteration step counter is persisted back so the gate is
        // visible to the next iteration and to external terminations.
        if let Some(tracker) = state.loop_tracker.as_ref() {
            if tracker.is_stopped() {
                debug!("Loop already stopped; no further stage will run");
                return std::ops::ControlFlow::Break(StepExit::Break);
            }
        }
        // T-011 (FR-016): inter-stage safe point - an interrupt raised
        // since the last stage boundary aborts the loop before any
        // further stage runs, ahead even of the budget gate (first stop
        // wins; the user's intervention takes precedence).
        self.interrupt_safe_point(env, state).await?;
        // Sub-agent suspension gate (spec `agentui` FR-035): when this
        // child session was parked by `AgentManager::suspend_task`, wait
        // here - no further stage runs - until `resume_task` clears the
        // flag or the user cancels the turn (a set cancel flag falls
        // through to the cancel branch below). The check is a DashMap
        // lookup; sessions not spawned by the agent manager (plain chat
        // turns, ACP and remote dispatch) have no entry and skip the
        // gate entirely. Suspension takes effect between steps: the LLM
        // call or tool execution in progress when the request lands
        // finishes first.
        self.wait_while_suspended(session_id, env.cancel_flag).await;
        // Messages the user typed into this running sub-agent's session
        // join the conversation here, between steps, where the tool
        // results of the previous step are already in place.
        self.deliver_user_inbox(session_id, &mut state.chat_messages)
            .await;
        if let Some(tracker) = state.loop_tracker.as_mut() {
            if self
                .begin_loop_step(session_id, env.turn, tracker)
                .await
                .is_break()
            {
                return std::ops::ControlFlow::Break(StepExit::Break);
            }
        }
        std::ops::ControlFlow::Continue(())
    }

    /// A loop safe point: when a goal-driven loop is active and the user has
    /// interrupted (cancel flag or loop interrupt flag), terminate the loop as
    /// `interrupted` and mark the turn so the post-loop handler persists the
    /// partial turn.
    ///
    /// # Arguments
    ///
    /// * `env` - the turn's read-only context.
    /// * `state` - the turn's mutable loop state.
    ///
    /// # Returns
    ///
    /// `ControlFlow::Break(StepExit::Break)` when the interrupt fired,
    /// `ControlFlow::Continue(())` otherwise.
    async fn interrupt_safe_point(
        &self,
        env: &TurnEnv<'_>,
        state: &mut TurnState,
    ) -> std::ops::ControlFlow<StepExit> {
        if state.loop_tracker.is_some() && env.interrupt_requested() {
            let working_dir = &env.turn.working_dir;
            match self.loop_store.take_pause(env.session_id) {
                Some(reason) => {
                    self.pause_active_loop(env.session_id, reason, working_dir)
                        .await;
                }
                None => {
                    self.terminate_loop_on_interrupt(env.session_id, Some(working_dir))
                        .await;
                }
            }
            state.loop_interrupted = true;
            return std::ops::ControlFlow::Break(StepExit::Break);
        }
        std::ops::ControlFlow::Continue(())
    }

    /// Advance the step counter, enforce the agent's step limit, and honour
    /// the user's cancel flag.
    ///
    /// # Arguments
    ///
    /// * `env` - the turn's read-only context.
    /// * `state` - the turn's mutable loop state.
    ///
    /// # Returns
    ///
    /// `ControlFlow::Continue(step)` with the 1-based number of this step;
    /// `ControlFlow::Break(StepExit::Break)` when the step limit was reached;
    /// `ControlFlow::Break(StepExit::Return(..))` with the empty assistant
    /// message when the turn was cancelled.
    async fn advance_step(
        &self,
        env: &TurnEnv<'_>,
        state: &mut TurnState,
    ) -> std::ops::ControlFlow<StepExit, usize> {
        let session_id = env.session_id;
        let max_steps = env.max_steps;
        let step = {
            // P-13: compute the new step once, set it, and reuse the
            // value. The previous form called `current_step` twice
            // (once to read, once to re-read after `set_step`); the
            // second read is redundant because we already know the
            // value we just stored.
            let new_step = self.event_bus.current_step(session_id) + 1;
            self.event_bus.set_step(session_id, new_step);
            new_step as usize
        };
        if step > max_steps {
            warn!("Reached max steps ({}), stopping agent loop", max_steps);
            self.event_bus.publish(Event::AgentError {
                session_id: session_id.to_string(),
                error: format!("Reached maximum steps ({max_steps})"),
            });
            self.publish_turn_cut_off(session_id, &env.assistant_msg_id, CutOff::StepLimit);
            state.step_limit_reached = true;
            return std::ops::ControlFlow::Break(StepExit::Break);
        }

        if env.cancel_flag.load(Ordering::Relaxed) {
            let cumulative_model_wait_ms = state.cumulative_model_wait_ms;
            // One cancellation is one event: the warn carries the step and
            // the timing breakdown rather than emitting a second info line
            // for the same cancellation.
            let total_elapsed_ms = env.total_start.elapsed().as_millis() as u64;
            let other_ms = total_elapsed_ms.saturating_sub(cumulative_model_wait_ms);
            warn!(
                session_id = %session_id,
                step,
                total_ms = total_elapsed_ms,
                model_wait_ms = cumulative_model_wait_ms,
                other_ms = other_ms,
                "Agent loop cancelled by user - timing breakdown: total={}ms, model_wait={}ms, other={}ms",
                total_elapsed_ms,
                cumulative_model_wait_ms,
                other_ms
            );
            self.finish_cancelled_turn(
                session_id,
                std::mem::take(&mut state.assistant_parts),
                env.assistant_msg_id.clone(),
                &env.run_id,
            )
            .await;
            tokio::task::yield_now().await;
            (env.publish_run_cost_summary)(total_elapsed_ms);
            return std::ops::ControlFlow::Break(StepExit::Return(Ok(Message::new(
                session_id,
                Role::Assistant,
                vec![],
            ))));
        }
        debug!("Agent loop step {}/{}", step, max_steps);
        std::ops::ControlFlow::Continue(step)
    }

    /// Publish the turn's tool list (`Event::ToolsSent`) on its first step.
    ///
    /// # Arguments
    ///
    /// * `env` - the turn's read-only context.
    /// * `state` - the turn's mutable loop state; `tool_definitions` is the
    ///   surface this step's fit settled on.
    /// * `step` - the 1-based number of the current step.
    fn publish_tools_sent(&self, env: &TurnEnv<'_>, state: &TurnState, step: usize) {
        // P-4: only publish `ToolsSent` on the first step of the turn - the TUI
        // only renders the tool list once.
        if step == 1 && !state.tool_definitions.is_empty() {
            let tool_names: Vec<String> = state
                .tool_definitions
                .iter()
                .map(|t| t.name.clone())
                .collect();
            self.event_bus.publish(Event::ToolsSent {
                session_id: env.session_id_arc.to_string(),
                tools: tool_names,
            });
        }
    }

    /// The per-iteration pre-send compaction check: estimate the request's
    /// token load and, when the trigger fires, summarise the stored history
    /// and continue from the compacted form.
    ///
    /// # Arguments
    ///
    /// * `env` - the turn's read-only context.
    /// * `state` - the turn's mutable loop state (history, token anchors and
    ///   compaction flags are updated in place).
    async fn maybe_compact_before_send(&self, env: &TurnEnv<'_>, state: &mut TurnState) {
        let session_id = env.session_id;
        let turn = env.turn;
        let context_window = env.context_window;
        if turn.session_config.compaction.auto && !state.compaction_attempted_this_turn {
            // PERF-036: incremental estimate - only changed messages are
            // re-costed; the tool term reuses the caller's cached byte
            // hint so ~111 schemas are not re-serialised each step. The
            // estimate is always needed: the provider count describes the
            // previous request and misses the reply and tool results
            // appended since, which only the local estimate can measure.
            let estimate = state.token_tracker.estimate(
                Some(state.system_prompt.as_ref()),
                &state.chat_messages,
                &state.tool_definitions[..],
                self.get_cached_tool_definition_bytes(),
            );
            let current_tokens = crate::compaction::anchored_request_tokens(
                state.last_reported_input_tokens,
                state.reported_anchor_estimate,
                estimate,
            );
            let decision = crate::compaction::evaluate_trigger(
                &turn.session_config.compaction,
                estimate,
                current_tokens,
                context_window,
                0,
            );
            // One condensed line per turn: `should_compact` plus the
            // numbers that explain it. The full decision struct was
            // logged here on every step, which is noise at `debug` level.
            if decision.should_compact {
                tracing::debug!(
                    session_id,
                    effective_tokens = decision.effective_tokens,
                    threshold = decision.threshold,
                    context_window,
                    "pre-send compaction trigger fired"
                );
            }
            let session_state = self.session_manager.session_state_cache(session_id);
            let held = {
                let mut session_state = session_state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                session_state.assume_fixed_tokens(
                    state
                        .token_tracker
                        .fixed_tokens(Some(state.system_prompt.as_ref())),
                );
                session_state.holds_compaction(
                    &turn.session_config.compaction,
                    context_window,
                    current_tokens,
                )
            };
            if decision.should_compact && !held {
                // Summarise the stored history, replace it in storage
                // with the compaction message plus the verbatim recent
                // tail, and send that from this step on.
                if let Err(e) = self.compact_history(env, state, decision.threshold).await
                    && e.is::<crate::compaction::SummaryCutOff>()
                {
                    session_state
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .note_cut_off_compaction(context_window, current_tokens as usize);
                }
            }
        }
    }

    /// Summarise the stored history and continue the turn from the compacted
    /// form.
    ///
    /// # Arguments
    ///
    /// * `env` - the turn's read-only context.
    /// * `state` - the turn's mutable loop state (history, token anchors and
    ///   compaction flags are updated in place).
    /// * `threshold` - the token count that triggers a compaction; the next
    ///   provider report must be under it for another one in this turn.
    ///
    /// # Returns
    ///
    /// `true` when the history is shorter than it was.
    ///
    /// # Errors
    ///
    /// Returns the error of a compaction that failed, which has been reported.
    async fn compact_history(
        &self,
        env: &TurnEnv<'_>,
        state: &mut TurnState,
        threshold: usize,
    ) -> Result<bool> {
        let session_id = env.session_id;
        let turn = env.turn;
        state.compaction_attempted_this_turn = true;
        let outcome = self
            .run_pre_send_compaction(
                session_id,
                turn,
                &state.chat_messages,
                env.context_window,
                &env.assistant_msg_id,
            )
            .await?;
        let new_chat = crate::compaction::convert::messages_to_chat_messages(&outcome.new_messages);
        state.chat_messages = Arc::new(new_chat);
        state.compressed_this_turn = true;
        // Fired only now that the compacted history is stored and is what
        // this turn sends, so a hook never observes the old history.
        crate::hooks::fire_compaction_hooks(
            &turn.parsed_hook_configs,
            &turn.working_dir,
            "auto",
            outcome.original_tokens,
            outcome.compressed_tokens,
        );
        // The history was replaced: no provider count describes it yet, so
        // drop the anchor *and* the count. The outcome's `compressed_tokens`
        // is a local estimate of the new history, not a provider report;
        // storing it as the reported count would pin the effective size at
        // that figure (with no anchor `anchored_request_tokens` returns the
        // count verbatim), so the history could grow back to the threshold
        // without ever compacting again.
        state.reported_anchor_estimate = None;
        // Re-arm candidate: the trigger stays disarmed until the provider's
        // next report confirms the request is back under the threshold (the
        // local estimate can undercount system/tool overhead). A summary that
        // did not shrink the history never re-arms.
        // Up to the buffer limit the session state holds back a compaction
        // that cannot help (`holds_compaction`); above it the window is full.
        let shrunk = outcome.compressed_tokens < outcome.original_tokens;
        if shrunk {
            let full = crate::compaction::request_input_budget(
                env.context_window,
                &turn.session_config.compaction,
            );
            state.rearm_below_threshold = Some(threshold.max(full));
        }
        state.last_reported_input_tokens = 0;
        self.note_compaction(session_id, outcome.compressed_tokens);
        tracing::info!(
            original_tokens = outcome.original_tokens,
            compressed_tokens = outcome.compressed_tokens,
            kept_messages = outcome.kept_message_count,
            "pre-send compaction applied"
        );
        Ok(shrunk)
    }

    /// Tell the session state about the request that this step sends, with the
    /// tools that were fitted to it
    /// ([`crate::session::cache::SessionState::note_request`]).
    ///
    /// # Arguments
    ///
    /// * `env` - the turn's read-only context.
    /// * `state` - the turn's loop state.
    fn note_request(&self, env: &TurnEnv<'_>, state: &mut TurnState) {
        // The tracker counts the tools as part of an estimate.
        state.token_tracker.estimate(
            Some(state.system_prompt.as_ref()),
            &state.chat_messages,
            &state.tool_definitions[..],
            self.get_cached_tool_definition_bytes(),
        );
        let fixed = state
            .token_tracker
            .fixed_tokens(Some(state.system_prompt.as_ref()));
        self.session_manager
            .session_state_cache(env.session_id)
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .note_request(env.context_window, fixed);
    }

    /// The compaction settings for `session_id`, with the verbatim tail made to
    /// fit under the limit ([`crate::compaction::fit_keep_to_limit`]).
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session to compact.
    /// * `config` - the configured settings.
    /// * `context_window` - the model's context window in tokens.
    pub(crate) fn fitted_compaction(
        &self,
        session_id: &str,
        config: &codemason_config::CompactionConfig,
        context_window: usize,
    ) -> codemason_config::CompactionConfig {
        let fixed = self
            .session_manager
            .session_state_cache(session_id)
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .fixed_tokens();
        crate::compaction::fit_keep_to_limit(config, context_window, fixed)
    }

    /// Whether the turn may send another request after the last reply.
    ///
    /// Always `true` unless that reply ended because the context window is
    /// full. A further request would only end the same way, so the history is
    /// compacted first, also when automatic compaction is off, as after a
    /// request that the provider refused as too long. That happens once in a
    /// turn: a window that is full again right after it cannot be helped, and
    /// the turn must come to an end.
    ///
    /// # Arguments
    ///
    /// * `env` - the turn's read-only context.
    /// * `state` - the turn's mutable loop state.
    async fn has_room_to_continue(&self, env: &TurnEnv<'_>, state: &mut TurnState) -> bool {
        // A turn that the user stopped ends before its next request.
        if state.last_finish_reason != Some(FinishReason::ContextWindow)
            || env.interrupt_requested()
        {
            return true;
        }
        if state.full_window_compacted || state.compaction_attempted_this_turn {
            return false;
        }
        state.full_window_compacted = true;
        let config = &env.turn.session_config.compaction;
        let threshold = crate::compaction::estimator::compaction_threshold(
            env.context_window,
            0,
            config.buffer,
            config.threshold,
        );
        // A failure has been reported; without room the turn ends.
        self.compact_history(env, state, threshold)
            .await
            .unwrap_or(false)
    }

    /// Fit this step's tool surface to the model's request budget.
    ///
    /// The system prompt, the built-in tool schemas and the connected MCP
    /// servers' schemas are a standing cost paid on every request. When that
    /// cost plus the conversation is over the model's context window, the
    /// provider cuts the reply (`response.incomplete`, `max_output_tokens`)
    /// with no output at all, whatever the reasoning effort. MCP tool
    /// definitions are the optional part of that cost: the largest schemas are
    /// dropped until the request fits, and the prompt is rendered without them
    /// so the advertised tool list and the wire list agree. Runs once per step
    /// after the pre-send compaction settled the history the step sends, so the
    /// drop set follows the request that is actually sent: a turn compaction
    /// brings back under the window keeps every tool, and a turn that grows past
    /// it loses them.
    ///
    /// # Arguments
    ///
    /// * `env` - the turn's read-only context.
    /// * `state` - the turn's mutable loop state; `system_prompt`,
    ///   `tool_definitions`, `write_capable_tools`, `dropped_tools` and
    ///   `unfittable_notified` are updated in place.
    async fn fit_tools_for_step(&self, env: &TurnEnv<'_>, state: &mut TurnState) {
        let session_id = env.session_id;
        let context_window = env.context_window;
        let budget = crate::compaction::request_input_budget(
            context_window,
            &env.turn.session_config.compaction,
        );
        // The 2.4 chars/token ratio and the 380-definition cap were measured
        // against the Codex backend; other providers use their own limits.
        let provider_id = env.turn.model_ref.provider_id.as_str();
        let chars_per_token = crate::compaction::request_fit_chars_per_token(provider_id);
        // Lazy tool loading (spec `metatoolspec` FR-007): re-resolve the
        // session's adopted set so a tool `load_tools` appended during an
        // earlier step of this turn reaches this step's request. Off, or with no
        // adopted set, this is the turn-start array.
        let surface = self.step_tool_definitions(env);
        let fit = crate::compaction::fit_mcp_tools_to_budget(
            env.system_prompt.as_ref(),
            state.chat_messages.as_slice(),
            &surface,
            budget,
            crate::compaction::request_fit_max_tools(provider_id),
            &env.turn.alias_table,
            chars_per_token,
        );
        // Whether the request fits the full surface, read before the kept
        // definitions are moved out of the fit.
        let fits_full_surface = fit.fits();
        // The surface a step sends is a function of the drop set alone, so the
        // prompt is rendered and the write-capable set resolved only when that
        // set changes (step 1 starts from the full surface).
        let dropped: std::collections::HashSet<String> = fit.dropped.iter().cloned().collect();
        let drop_set_changed = dropped != state.dropped_tools;
        // spec `metatoolspec` FR-007: the lazy surface grew since the previous
        // step (a `load_tools` call appended a block), so this step sends the
        // new array under the same prompt.
        let lazy_surface_changed =
            dropped.is_empty() && !std::sync::Arc::ptr_eq(&state.tool_definitions, &surface);
        if drop_set_changed || lazy_surface_changed {
            let (prompt, definitions) = if dropped.is_empty() {
                (
                    std::sync::Arc::clone(&env.system_prompt),
                    std::sync::Arc::clone(&surface),
                )
            } else {
                (
                    env.turn_prompt.render(&dropped),
                    match fit.definitions {
                        Some(definitions) => std::sync::Arc::new(definitions),
                        // `dropped` is non-empty, so the fit carries the kept
                        // list; keep the full list rather than send none if it
                        // ever does not.
                        None => std::sync::Arc::clone(&surface),
                    },
                )
            };
            self.set_step_surface(env, state, prompt, definitions);
            state.dropped_tools = dropped.clone();
        }
        // The fit measured the base prompt, which still names the dropped
        // tools; a step that dropped any measures the request it actually
        // sends.
        let fits = if state.dropped_tools.is_empty() {
            fits_full_surface
        } else {
            crate::compaction::estimate_request_fit_tokens_with(
                state.system_prompt.as_ref(),
                state.chat_messages.as_slice(),
                &state.tool_definitions,
                chars_per_token,
            ) <= budget
        };
        if fits {
            state.unfittable_notified = false;
            if drop_set_changed && !dropped.is_empty() {
                tracing::warn!(
                    session_id,
                    dropped = dropped.len(),
                    kept = state.tool_definitions.len(),
                    context_window,
                    "dropped MCP tool definitions to fit the model's request limits"
                );
                self.event_bus.publish(Event::AgentNotice {
                    session_id: session_id.to_string(),
                    message: format!(
                        "Dropped {} tool definition(s) ({} of {} kept) to fit what the \
                         provider accepts in one request. Disable unused MCP servers to keep \
                         more tools.",
                        dropped.len(),
                        state.tool_definitions.len(),
                        surface.len(),
                    ),
                });
            }
            return;
        }
        // Nothing this step can drop makes the request fit: built-in schemas,
        // system prompt and history alone are over the budget. Keep every tool
        // and say the request does not fit rather than stripping MCP tools for
        // a request that is refused anyway.
        if !state.dropped_tools.is_empty() {
            self.set_step_surface(
                env,
                state,
                std::sync::Arc::clone(&env.system_prompt),
                std::sync::Arc::clone(&surface),
            );
            state.dropped_tools.clear();
        }
        if !state.unfittable_notified {
            state.unfittable_notified = true;
            tracing::warn!(
                session_id,
                estimated_tokens = fit.estimated_tokens,
                budget,
                droppable = fit.dropped.len(),
                context_window,
                "request exceeds the model's input budget even with every MCP tool dropped"
            );
            self.event_bus.publish(Event::AgentNotice {
                session_id: session_id.to_string(),
                message: format!(
                    "This request needs about {} tokens even after dropping all {} optional tool \
                     definition(s), but the model's input budget is {}. Start a new session \
                     or disable unused MCP servers.",
                    fit.estimated_tokens,
                    fit.dropped.len(),
                    budget,
                ),
            });
        }
    }

    /// The tool definitions this step advertises (spec `metatoolspec` FR-007).
    ///
    /// While lazy mode is active the session's adopted set is re-resolved
    /// against the live registry (so a tool unregistered mid-epoch drops out,
    /// FR-021) and filtered with the turn's own filters, so a tool `load_tools`
    /// appended during an earlier step of this turn is in this step's request.
    /// With lazy mode `off`, a session with no adopted set, or a single-step
    /// turn, the turn-start array is returned unchanged (the same `Arc`).
    fn step_tool_definitions(&self, env: &TurnEnv<'_>) -> Arc<Vec<ToolDefinition>> {
        let registry = &env.turn.tool_registry;
        let lazy_active = match codemason_config::tools_lazy_load::mode() {
            codemason_config::LazyLoadMode::Off => false,
            codemason_config::LazyLoadMode::On => true,
            codemason_config::LazyLoadMode::Auto => {
                registry.adopted_sets().auto_decision(env.session_id) == Some(true)
            }
        };
        // FR-014: while the lazy resolution is failing the step keeps the eager
        // turn-start array rather than re-resolving the adopted set.
        if !lazy_active || env.max_steps <= 1 || crate::tool::lazy_load::resolve_failure().is_some()
        {
            return std::sync::Arc::clone(&env.tool_definitions);
        }
        let Some(set) = registry.adopted_sets().get(env.session_id) else {
            return std::sync::Arc::clone(&env.tool_definitions);
        };
        let filtered = env
            .tool_filters
            .apply(set.resolved_live(registry), &env.turn.alias_table);
        let unchanged = filtered.len() == env.tool_definitions.len()
            && filtered
                .iter()
                .zip(env.tool_definitions.iter())
                .all(|(next, previous)| {
                    next.name == previous.name
                        && next.description == previous.description
                        && next.parameters == previous.parameters
                });
        if unchanged {
            return std::sync::Arc::clone(&env.tool_definitions);
        }
        filtered
    }

    /// Store the system prompt and tool definitions one step sends, with the
    /// write-capable subset resolved from that surface.
    ///
    /// # Arguments
    ///
    /// * `env` - the turn's read-only context (the tool registry resolves
    ///   write-capable permission categories).
    /// * `state` - the turn's mutable loop state.
    /// * `system_prompt` - the rendered prompt for this surface.
    /// * `tool_definitions` - the definitions this step sends.
    fn set_step_surface(
        &self,
        env: &TurnEnv<'_>,
        state: &mut TurnState,
        system_prompt: Arc<str>,
        tool_definitions: Arc<Vec<ToolDefinition>>,
    ) {
        state.write_capable_tools =
            self.write_capable_tools(&env.turn.tool_registry, &tool_definitions);
        state.system_prompt = system_prompt;
        state.tool_definitions = tool_definitions;
    }

    /// Call the LLM for this step (with its internal retry) and fold the
    /// exchange's bookkeeping back into the turn state: the loop-state fields
    /// the stage updated, the provider-reported input tokens, the compaction
    /// re-arm, the token anchor, and the loop tracker's token tally.
    ///
    /// # Arguments
    ///
    /// * `env` - the turn's read-only context.
    /// * `state` - the turn's mutable loop state.
    ///
    /// # Returns
    ///
    /// `ControlFlow::Continue(result)` with the step's LLM result, or
    /// `ControlFlow::Break(StepExit::Return(Err(..)))` after an exhausted
    /// LLM-stage failure terminated the loop.
    async fn run_llm_exchange(
        &self,
        env: &TurnEnv<'_>,
        state: &mut TurnState,
    ) -> std::ops::ControlFlow<StepExit, crate::session::loop_steps::LlmStepResult> {
        let session_id = env.session_id;
        let turn = env.turn;
        // Call LLM with retry + handle stream events
        let mut loop_state = crate::session::loop_steps::LoopState {
            chat_messages: std::mem::take(&mut state.chat_messages),
            compressed_this_turn: state.compressed_this_turn,
            compaction_attempted_this_turn: state.compaction_attempted_this_turn,
            last_reported_input_tokens: state.last_reported_input_tokens,
            last_finish_reason: None,
            token_tracker: std::mem::take(&mut state.token_tracker),
        };
        // The surface this step's fit settled on: the prompt and tool
        // definitions the request carries (see `fit_tools_for_step`).
        let system_prompt = std::sync::Arc::clone(&state.system_prompt);
        let tool_definitions = std::sync::Arc::clone(&state.tool_definitions);
        // T-007 (FR-011): an exhausted LLM-stage failure (transport error
        // after the internal retry budget, permanent API error, context
        // overflow that no compaction path could recover) is unrecoverable
        // - terminate an active loop with status `error`, surface the
        // reason, and stop without another request.
        let step = self
            .call_llm_step(
                session_id,
                env.agent,
                turn,
                &mut loop_state,
                &tool_definitions,
                &system_prompt,
                env.context_window,
            )
            .await;
        state.token_tracker = std::mem::take(&mut loop_state.token_tracker);
        let llm_result = match step {
            Ok(result) => result,
            Err(e) => {
                self.terminate_loop_on_fatal_error(session_id, &e, Some(&turn.working_dir))
                    .await;
                return std::ops::ControlFlow::Break(StepExit::Return(Err(e)));
            }
        };
        state.chat_messages = loop_state.chat_messages;
        state.compressed_this_turn = loop_state.compressed_this_turn;
        state.compaction_attempted_this_turn = loop_state.compaction_attempted_this_turn;
        state.last_reported_input_tokens = loop_state.last_reported_input_tokens;
        // Also when this reply gave none: the reason of the one before it must
        // not end the turn.
        state.last_finish_reason = loop_state.last_finish_reason;

        if llm_result.last_input_tokens > 0 {
            state.last_reported_input_tokens = llm_result.last_input_tokens;
            // Anchor the provider count to the local estimate of the
            // request it describes (`chat_messages` is still exactly what
            // was sent; this step's reply is appended below), then persist
            // the pair so the next turn measures growth against this
            // request instead of comparing the raw estimate - which charges
            // every tool definition - against the threshold.
            //
            // The stream's own write already persisted a pair for the failed
            // case; this is the successful exchange's, from the same request.
            // With `compaction.auto` off the anchor is not recomputed, and
            // it must be dropped rather than carried over: the stored pair
            // is a matched set, so keeping the previous request's anchor
            // beside this request's larger count would make the next
            // decision add growth this count already includes, once `auto`
            // is turned back on.
            let anchor = if turn.session_config.compaction.auto {
                Some(state.token_tracker.estimate(
                    Some(system_prompt.as_ref()),
                    &state.chat_messages,
                    &tool_definitions[..],
                    self.get_cached_tool_definition_bytes(),
                ))
            } else {
                None
            };
            state.reported_anchor_estimate = anchor;
            self.persist_reported_input_tokens(session_id, llm_result.last_input_tokens, anchor);
            // First provider report after a reducing compaction: re-arm
            // auto-compaction only when it confirms usage recovered below
            // the threshold; otherwise stay disarmed for the turn.
            if let Some(threshold) = state.rearm_below_threshold.take()
                && llm_result.last_input_tokens <= threshold as u64
            {
                state.compaction_attempted_this_turn = false;
            }
        }
        // T-008 (FR-014): tally this exchange's tokens into the loop
        // tracker so the next iteration's budget gate sees the updated
        // cost (the gate fires BEFORE the next request).
        if let Some(tracker) = state.loop_tracker.as_mut() {
            tracker.record_tokens(llm_result.last_input_tokens, llm_result.last_output_tokens);
            self.persist_loop_tracker(session_id, tracker, None).await;
        }
        std::ops::ControlFlow::Continue(llm_result)
    }

    /// Record this step's response: push the reasoning and text parts onto the
    /// assistant message, publish `Event::ModelResponse` with the model
    /// timing, and log the assistant text and the model step in the activity
    /// log.
    ///
    /// # Arguments
    ///
    /// * `env` - the turn's read-only context.
    /// * `state` - the turn's mutable loop state.
    /// * `step` - the 1-based number of the current step.
    /// * `llm_result` - the step's LLM result.
    /// * `llm_request_start` - when this step's request started.
    async fn collect_response_parts(
        &self,
        env: &TurnEnv<'_>,
        state: &mut TurnState,
        step: usize,
        llm_result: &crate::session::loop_steps::LlmStepResult,
        llm_request_start: Instant,
    ) {
        let session_id = env.session_id;
        let turn = env.turn;
        // Collect parts from this turn
        {
            if !llm_result.reasoning_buffer.is_empty() {
                // FR-011: the provider's signature is recorded beside the
                // reasoning text, so a profile that declares
                // `echo_reasoning` can replay the signed block verbatim.
                std::sync::Arc::make_mut(&mut state.assistant_parts).push(MessagePart::Reasoning {
                    text: llm_result.reasoning_buffer.clone(),
                    signature: llm_result.reasoning_signature.clone(),
                });
            }
            if !llm_result.text_buffer.is_empty() {
                let response_preview =
                    codemason_types::truncate_bytes(&llm_result.text_buffer, 200);
                let model_elapsed_ms = llm_request_start.elapsed().as_millis() as u64;
                state.cumulative_model_wait_ms += model_elapsed_ms;
                self.event_bus.publish(Event::ModelResponse {
                    session_id: session_id.to_string(),
                    text: response_preview,
                    elapsed_ms: model_elapsed_ms,
                    input_tokens: llm_result.last_input_tokens,
                    output_tokens: llm_result.last_output_tokens,
                });
                std::sync::Arc::make_mut(&mut state.assistant_parts).push(MessagePart::Text {
                    text: llm_result.text_buffer.clone(),
                });
                // Activity log: record the assistant's text response.
                let assistant_text = llm_result.text_buffer.clone();
                let assistant_msg_id_for_log = env.assistant_msg_id.clone();
                let run_id_for_msg = env.run_id.clone();
                self.record_activity_event(move |log| {
                    log.record_model_message(
                        &run_id_for_msg,
                        "assistant",
                        &assistant_text,
                        Some(assistant_msg_id_for_log),
                    )
                    .map(Some)
                })
                .await;
            }
        }

        // Activity log: how this model response ended, so a step that
        // ended a turn can be compared with normal tool-calling steps.
        {
            let model_step = codemason_types::activity::ModelStep {
                step: step as u64,
                model: format!("{}/{}", turn.model_ref.provider_id, turn.model_ref.model_id),
                finish_reason: state
                    .last_finish_reason
                    .as_ref()
                    .map_or("none", crate::session::finish_reason_label)
                    .to_string(),
                input_tokens: llm_result.last_input_tokens,
                output_tokens: llm_result.last_output_tokens,
                text_bytes: llm_result.text_buffer.len() as u64,
                reasoning_bytes: llm_result.reasoning_buffer.len() as u64,
                tool_calls: llm_result.tool_calls.len() as u64,
                elapsed_ms: llm_request_start.elapsed().as_millis() as u64,
            };
            let run_id_for_step = env.run_id.clone();
            self.record_activity_event(move |log| {
                log.record_model_step(&run_id_for_step, model_step)
                    .map(Some)
            })
            .await;
        }
    }

    /// Decide how a step whose response carried no tool calls ends: keep going
    /// for a pending user-inbox message, the one-shot sub-agent summary
    /// nudge, a bounded stall nudge, a failed verification gate, or a blocking
    /// Stop hook; otherwise terminate the loop as goal-achieved and stop.
    ///
    /// # Arguments
    ///
    /// * `env` - the turn's read-only context.
    /// * `state` - the turn's mutable loop state.
    /// * `step` - the 1-based number of the current step.
    /// * `llm_result` - the step's LLM result (the narration nudge takes its
    ///   text buffer).
    ///
    /// # Returns
    ///
    /// `StepExit::Continue` to run another step, `StepExit::Break` to end the
    /// loop.
    async fn finish_text_only_step(
        &self,
        env: &TurnEnv<'_>,
        state: &mut TurnState,
        step: usize,
        llm_result: &mut crate::session::loop_steps::LlmStepResult,
    ) -> StepExit {
        // FR-033: how many times a blocking Stop hook has already been fed back
        // to the model this turn. Bounded so a hook that always blocks cannot
        // spin the loop forever.
        const MAX_STOP_CONTINUATIONS: u32 = 3;
        let session_id = env.session_id;
        let agent = env.agent;
        let turn = env.turn;
        // The user wrote to this sub-agent while it was answering:
        // keep the answer, then continue so the next step reads the
        // message instead of ending the run without it.
        if self
            .agent_manager
            .get()
            .is_some_and(|m| m.has_inbox(session_id))
        {
            // The message is answered even when no room can be made: the
            // provider then refuses the request, and the user sees why.
            self.has_room_to_continue(env, state).await;
            if !llm_result.text_buffer.is_empty() {
                Arc::make_mut(&mut state.chat_messages).push(ChatMessage {
                    role: "assistant".to_string(),
                    content: ChatContent::Text(llm_result.text_buffer.clone()),
                });
            }
            return StepExit::Continue;
        }
        // Sub-agent premature-termination guard: when a sub-agent that
        // was actively calling tools (step > 1 implies prior tool-use
        // steps, otherwise the loop would have broken earlier) produces
        // a SHORT text-only response, it is almost always narration
        // ("Now let me check ...") rather than the findings report. The
        // model forgot to call a tool or emit findings, and the loop
        // would silently accept the narration as the deliverable.
        //
        // Inject a one-shot nudge asking the model to produce its
        // complete findings report now, then continue the loop. The
        // next text-only response (the actual findings) terminates the
        // loop normally.
        if agent.mode == crate::agent::AgentMode::Subagent
            && step > 1
            && !state.subagent_summary_nudged
            && llm_result.text_buffer.len() < SUBAGENT_NARRATION_BYTE_LIMIT
            && !looks_like_structured_deliverable(&llm_result.text_buffer)
            && self.has_room_to_continue(env, state).await
        {
            state.subagent_summary_nudged = true;
            let narration = std::mem::take(&mut llm_result.text_buffer);
            self.inject_subagent_summary_nudge(
                session_id,
                step,
                narration,
                &mut state.assistant_parts,
                &mut state.chat_messages,
            );
            return StepExit::Continue;
        }
        // Primary-agent stall guard: a turn that ran tools and then
        // ended on a progress note announcing its next step ("Now the
        // full test suite."), on a provider-truncated reply, or on an
        // empty reply (no text, no tool call), did not finish.
        let stalled = agent.mode != crate::agent::AgentMode::Subagent
            && crate::session::stall_guard::is_stalled_turn(
                state.last_finish_reason.as_ref(),
                step > 1,
                &llm_result.text_buffer,
            );
        // Diagnostic for turns that end without a tool call after tool
        // work. Every such end is logged; only a detected stall is
        // also shown in the transcript, so a normal finish does not
        // read as a stall. The values sit in the message text because
        // the GUI log window drops structured fields. A large
        // output-token count against little visible text means tokens
        // the provider never delivered (a lost tool call); a matching
        // count with `finish=stop` means the model chose to end the
        // turn. The `/alog` `model_step` event records every step.
        if step > 1 {
            let diagnostic = format!(
                "Turn ended without a tool call after tool work: step={step} \
                 finish={} output_tokens={} text_bytes={} reasoning_bytes={}",
                state
                    .last_finish_reason
                    .as_ref()
                    .map_or("none", crate::session::finish_reason_label),
                llm_result.last_output_tokens,
                llm_result.text_buffer.len(),
                llm_result.reasoning_buffer.len(),
            );
            tracing::warn!(session_id = %session_id, "{diagnostic}");
            if stalled {
                self.event_bus.publish(Event::AgentNotice {
                    session_id: session_id.to_string(),
                    message: format!("Stall detected. {diagnostic}"),
                });
            }
        }
        // Feed back the "continue" the user would otherwise have to
        // type. The budget is a streak, not one per-turn allowance: a
        // long turn stalls more than twice, and spending the whole
        // budget on its first two stalls left every later stall
        // unanswered - the user then had to type "continue" themselves.
        // A step whose tools ran resets the streak (see
        // `run_tool_phase`), so the bounds only stop a model that
        // narrates repeatedly without acting.
        if stalled
            && state.consecutive_stall_nudges
                < crate::session::stall_guard::MAX_CONSECUTIVE_STALL_NUDGES
            && state.stall_nudges < crate::session::stall_guard::MAX_STALL_NUDGES_PER_TURN
            && self.has_room_to_continue(env, state).await
        {
            state.stall_nudges += 1;
            state.consecutive_stall_nudges += 1;
            self.inject_stall_nudge(
                session_id,
                step,
                &llm_result.text_buffer,
                &mut state.chat_messages,
            );
            return StepExit::Continue;
        }
        // The stall was detected but the budget refused the nudge. Say
        // so, instead of ending the turn in silence right after the
        // "Stall detected" notice above. A turn that a full context window
        // ends says so at its end, and "continue" would not help there.
        if stalled && state.last_finish_reason != Some(FinishReason::ContextWindow) {
            self.event_bus.publish(Event::AgentNotice {
                session_id: session_id.to_string(),
                message: format!(
                    "Stall not auto-continued: {} consecutive nudge(s) with no \
                     tool call, {} in this turn. Type \"continue\" to resume.",
                    state.consecutive_stall_nudges, state.stall_nudges
                ),
            });
        }
        // T-005 (FR-007, FR-010): the verification gate. A
        // no-tool-call response from a loop with a verification
        // command does not complete the run directly - the command's
        // exit status decides. Success terminates with `completed`;
        // failure with steps remaining appends the failure output as
        // an observation and continues; failure with the budget
        // breached ends the run as `budget_exhausted`.
        let tokens = (llm_result.last_input_tokens, llm_result.last_output_tokens);
        match self
            .run_verification_gate(session_id, turn, tokens, state.loop_tracker.as_ref())
            .await
        {
            Some(std::ops::ControlFlow::Break(())) => return StepExit::Break,
            Some(std::ops::ControlFlow::Continue((notice, observation))) => {
                if !self.has_room_to_continue(env, state).await {
                    self.end_loop_cut_off(env, CutOff::ContextWindow, tokens)
                        .await;
                    return StepExit::Break;
                }
                self.event_bus.publish(Event::AgentNotice {
                    session_id: session_id.to_string(),
                    message: notice,
                });
                Arc::make_mut(&mut state.chat_messages).push(ChatMessage {
                    role: "user".to_string(),
                    content: ChatContent::Text(observation),
                });
                // The verification observation is a successful
                // observation append: reset the consecutive-failure
                // counter so unrelated recoverable failures do not
                // accumulate against the retry allowance (FR-012).
                if let Some(tracker) = state.loop_tracker.as_mut() {
                    tracker.record_success();
                    self.persist_loop_tracker(session_id, &tracker, None).await;
                }
                return StepExit::Continue;
            }
            None => {}
        }
        // Goal-driven loop stop condition 1 (FR-010): a no-tool-call
        // response with no verification command means that the agent takes
        // the goal as reached. Once a goal check agrees, terminate with
        // `GoalAchieved`, publish `Event::LoopTerminated`, and stop. A reply
        // that was cut off is no answer, so it is not even checked.
        let cut_off = state
            .last_finish_reason
            .as_ref()
            .and_then(FinishReason::cut_off);
        if let Some(cause) = cut_off {
            self.end_loop_cut_off(env, cause, tokens).await;
        } else {
            let verification = match self
                .run_goal_check(env, state, &llm_result.text_buffer)
                .await
            {
                GoalGate::Reached(verification) => verification,
                GoalGate::Exit(exit) => return exit,
            };
            self.terminate_loop_inner(
                session_id,
                crate::session::loop_state::StopCondition::GoalAchieved,
                Some(tokens),
                verification,
                None,
                Some(&turn.working_dir),
            )
            .await;
        }
        // The loop is over. Drop the turn's working copy of the tracker so a
        // Stop-hook continuation below runs as a plain step: otherwise the
        // next `begin_loop_step` would persist the unstopped copy back into
        // `active_loops` and resurrect the run without its spec.
        state.loop_tracker = None;

        // FR-033: a Stop (`on_session_end`) hook may block the turn and
        // return findings (the Claude `asyncRewake` shape). Fold them
        // into a synthetic user turn and keep going, so a plugin
        // security review can feed corrections back before the turn is
        // accepted. Bounded so a hook that always blocks cannot loop.
        let stop_guidance =
            crate::hooks::run_stop_hooks(&turn.parsed_hook_configs, &turn.working_dir, session_id)
                .await;
        let stop_guidance: Vec<String> = stop_guidance
            .into_iter()
            .filter(|text| !text.trim().is_empty())
            .collect();
        if !stop_guidance.is_empty()
            && state.stop_continuations < MAX_STOP_CONTINUATIONS
            && self.has_room_to_continue(env, state).await
        {
            state.stop_continuations += 1;
            self.event_bus.publish(Event::AgentNotice {
                session_id: session_id.to_string(),
                message: "A Stop hook returned findings; feeding them \
                          back to the model before ending the turn."
                    .to_string(),
            });
            Arc::make_mut(&mut state.chat_messages).push(ChatMessage {
                role: "user".to_string(),
                content: ChatContent::Text(stop_guidance.join("\n\n")),
            });
            return StepExit::Continue;
        }
        StepExit::Break
    }

    /// Decide whether a loop without a verification command has reached its
    /// goal: a separate model call judges by what the turn did, because an
    /// agent that says it is done can be wrong.
    ///
    /// # Arguments
    ///
    /// * `env` - the turn's read-only context.
    /// * `state` - the turn's mutable loop state.
    /// * `answer` - the reply without a tool call that asks for the check.
    ///
    /// # Returns
    ///
    /// [`GoalGate::Reached`] when the goal is met, or when nothing is to be
    /// checked: no loop is active, or `loop.judge` is off. Else
    /// [`GoalGate::Exit`], after telling the agent what is missing or ending
    /// the loop.
    async fn run_goal_check(
        &self,
        env: &TurnEnv<'_>,
        state: &mut TurnState,
        answer: &str,
    ) -> GoalGate {
        let session_id = env.session_id;
        let spec = self.active_loop_specs.read().await.get(session_id).cloned();
        let spec = spec.filter(|spec| spec.judge == Some(true) && state.loop_tracker.is_some());
        let Some(spec) = spec else {
            return GoalGate::Reached(None);
        };
        let evidence =
            crate::goal::goal_evidence(&state.assistant_parts, crate::goal::MAX_EVIDENCE_BYTES);
        let mut verdict = Err(String::new());
        // A model that answers badly once can do better the second time.
        for _ in 0..2 {
            let mut tokens = (0, 0);
            let checked = tokio::select! {
                // The user goes before an answer that is there already.
                biased;
                () = env.interrupted() => None,
                checked = self.check_goal_once(env, &spec.goal, &evidence, &mut tokens) => {
                    Some(checked)
                }
            };
            env.record_check_usage(tokens);
            if let Some(tracker) = state.loop_tracker.as_mut() {
                tracker.record_tokens(tokens.0, tokens.1);
                self.persist_loop_tracker(session_id, tracker, None).await;
            }
            // The gates of the next step end the loop.
            let Some(checked) = checked else {
                return GoalGate::Exit(StepExit::Continue);
            };
            verdict = checked;
            if verdict.is_ok() {
                break;
            }
        }
        let reason = match verdict {
            Ok(verdict) if verdict.met => {
                return GoalGate::Reached(Some(format!("goal check: {}", verdict.reason)));
            }
            Ok(verdict) => verdict.reason,
            Err(e) => {
                let reason = format!("the goal could not be checked: {e}");
                return self.stop_unmet_loop(env, reason).await;
            }
        };

        let limit = env.turn.session_config.r#loop.max_goal_checks.max(1);
        let mut checks = 0;
        let mut has_budget = true;
        if let Some(tracker) = state.loop_tracker.as_mut() {
            checks = tracker.record_goal_check();
            has_budget = tracker.budget_breach().is_none();
            self.persist_loop_tracker(session_id, tracker, Some(&reason))
                .await;
        }
        // Without a budget the gates of the next step end the loop for that.
        if checks >= limit && has_budget {
            let times = if checks == 1 { "check" } else { "checks" };
            let reason =
                format!("the goal was not met in {checks} {times}; the last one said: {reason}");
            return self.stop_unmet_loop(env, reason).await;
        }
        let next = if has_budget { " Continuing." } else { "" };
        self.event_bus.publish(Event::AgentNotice {
            session_id: session_id.to_string(),
            message: format!("Goal not met (check {checks} of {limit}): {reason}{next}"),
        });
        let messages = Arc::make_mut(&mut state.chat_messages);
        if !answer.is_empty() {
            messages.push(ChatMessage {
                role: "assistant".to_string(),
                content: ChatContent::Text(answer.to_string()),
            });
        }
        messages.push(ChatMessage {
            role: "user".to_string(),
            content: ChatContent::Text(format!(
                "{}\n\nThe goal: {}\n\n\
                 Go on until it is met, and show the proof, such as the output of the tests.",
                crate::goal::check_as_data(&format!(
                    "A check found that the goal is not met yet: {reason}"
                )),
                spec.goal
            )),
        });
        GoalGate::Exit(StepExit::Continue)
    }

    /// Ask the model of the goal check once, for at most
    /// [`GOAL_CHECK_TIMEOUT`].
    ///
    /// # Arguments
    ///
    /// * `env` - the turn's read-only context.
    /// * `goal` - the goal of the loop.
    /// * `evidence` - what the turn did.
    /// * `tokens` - gets what the check used, also when it is given up.
    async fn check_goal_once(
        &self,
        env: &TurnEnv<'_>,
        goal: &str,
        evidence: &str,
        tokens: &mut (u64, u64),
    ) -> Result<crate::goal::GoalVerdict, String> {
        let config = &env.turn.session_config;
        let check = async {
            let (model, client) = match &config.r#loop.judge_model {
                None => (env.turn.model_ref.clone(), Arc::clone(&env.turn.client)),
                Some(model) => {
                    let model = crate::agent::ModelRef {
                        provider_id: model.provider_id.clone(),
                        model_id: model.model_id.clone(),
                    };
                    let client = self
                        .client_for_model("goal check", &model, config)
                        .await
                        .map_err(|e| format!("{e:#}"))?;
                    (model, client)
                }
            };
            let checker = crate::goal::GoalChecker::new(model, client);
            checker.check(goal, evidence, tokens).await
        };
        let check = tokio::time::timeout(GOAL_CHECK_TIMEOUT, check).await;
        let secs = GOAL_CHECK_TIMEOUT.as_secs();
        check.unwrap_or_else(|_| Err(format!("no answer within {secs} seconds")))
    }

    /// Pause a loop whose goal is not met, or not known to be, and that is not to
    /// go on by itself.
    ///
    /// # Arguments
    ///
    /// * `env` - the turn's read-only context.
    /// * `reason` - why it does not go on.
    async fn stop_unmet_loop(&self, env: &TurnEnv<'_>, reason: String) -> GoalGate {
        self.pause_active_loop(env.session_id, reason, &env.turn.working_dir)
            .await;
        GoalGate::Exit(StepExit::Break)
    }

    /// A client for a model that need not be the session's, such as the one a
    /// setting names for a job of its own. The API key is found as for an agent.
    ///
    /// # Arguments
    ///
    /// * `purpose` - what it is for, named in an error.
    /// * `model` - the model.
    /// * `config` - the settings with the options of its provider.
    ///
    /// # Errors
    ///
    /// Returns an error when the provider is not registered, has no API key or
    /// refuses to create the client.
    pub(crate) async fn client_for_model(
        &self,
        purpose: &str,
        model: &crate::agent::ModelRef,
        config: &codemason_config::Config,
    ) -> Result<Arc<dyn crate::llm::LlmClient>> {
        let provider = self
            .provider_registry
            .get(&model.provider_id)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "{purpose} model provider '{}' is not registered",
                    model.provider_id
                )
            })?;
        let api_key = self.resolve_api_key(&model.provider_id).await?;
        let options = config.provider_client_options(&model.provider_id, &model.model_id);
        let client = provider.create_client(&api_key, None, &options).await;
        let client = client.map_err(|e| {
            anyhow::anyhow!(
                "failed to create {purpose} client for '{}': {e}",
                model.model_id
            )
        })?;
        Ok(Arc::from(client))
    }

    /// End an active loop whose last reply was cut off, with the status
    /// `error` and the cause.
    ///
    /// # Arguments
    ///
    /// * `env` - the turn's read-only context.
    /// * `cause` - what cut the reply off.
    /// * `tokens` - the input and output tokens of the last exchange.
    async fn end_loop_cut_off(&self, env: &TurnEnv<'_>, cause: CutOff, tokens: (u64, u64)) {
        let reason = match cause {
            CutOff::StepLimit => "the turn reached its limit of steps",
            CutOff::ReplyLength => "the reply was cut off before it was complete",
            CutOff::ContextWindow => "the reply was cut off: the model's context window is full",
            CutOff::Blocked => "the reply was blocked or refused",
        };
        self.terminate_loop_inner(
            env.session_id,
            crate::session::loop_state::StopCondition::UnrecoverableError,
            Some(tokens),
            None,
            Some(reason.to_string()),
            Some(&env.turn.working_dir),
        )
        .await;
    }

    /// End-of-step bookkeeping: inject finished background sub-agent and
    /// background shell results into the history, then save the interim
    /// assistant message.
    ///
    /// # Arguments
    ///
    /// * `env` - the turn's read-only context.
    /// * `state` - the turn's mutable loop state.
    async fn inject_background_and_save(&self, env: &TurnEnv<'_>, state: &mut TurnState) {
        let session_id = env.session_id;
        // Background task injection (sub-agents)
        {
            self.inject_background_task_results(
                session_id,
                &mut state.chat_messages,
                &mut state.bg_parts,
            )
            .await;
        }

        // Background shell task injection (M3 / T-023)
        {
            self.inject_background_shell_results(
                session_id,
                &mut state.chat_messages,
                &mut state.bg_parts,
            )
            .await;
        }
        // Interim save
        {
            self.save_interim_assistant(
                session_id,
                &state.assistant_parts,
                &env.assistant_msg_id,
                &mut state.last_interim_parts_count,
            )
            .await;
        }
    }

    /// Finish the turn after the agent loop ended: persist a partial turn on a
    /// human interrupt, fail the run on a watchdog abort, or save the final
    /// assistant message, publish the cost summary
    /// and end the turn.
    ///
    /// # Arguments
    ///
    /// * `env` - the turn's read-only context (consumed).
    /// * `state` - the turn's loop state (consumed).
    ///
    /// # Returns
    ///
    /// The saved assistant message (an empty one for an interrupted turn), or
    /// the watchdog error / storage error that failed the turn.
    async fn finish_turn(&self, env: TurnEnv<'_>, state: TurnState) -> Result<Message> {
        let session_id = env.session_id;
        let total_start = env.total_start;
        let run_id = &env.run_id;
        let assistant_parts = state.assistant_parts;
        let assistant_msg_id = env.assistant_msg_id.clone();
        let cumulative_model_wait_ms = state.cumulative_model_wait_ms;
        let publish_run_cost_summary = env.publish_run_cost_summary;

        // T-011 (FR-016): a human interrupt stops the loop with `interrupted`
        // (terminated at the safe point above); persist the partial assistant
        // message and end the turn normally so the session stays persisted
        // and resumable.
        if state.loop_interrupted {
            let total_elapsed_ms = total_start.elapsed().as_millis() as u64;
            self.finish_cancelled_turn(session_id, assistant_parts, assistant_msg_id, run_id)
                .await;
            tokio::task::yield_now().await;
            publish_run_cost_summary(total_elapsed_ms);
            return Ok(Message::new(session_id, Role::Assistant, vec![]));
        }

        // Watchdog termination: persist the accumulated assistant parts, end the
        // message with the cancelled reason (the closest existing variant to a
        // watchdog-forced stop), and return a fatal error for the run.
        if state.watchdog_timed_out {
            let total_elapsed_ms = total_start.elapsed().as_millis() as u64;
            self.finish_cancelled_turn(session_id, assistant_parts, assistant_msg_id, run_id)
                .await;
            tokio::task::yield_now().await;
            publish_run_cost_summary(total_elapsed_ms);
            // T-007 (FR-011): a watchdog abort is an unrecoverable tool-stage
            // failure - terminate an active loop with status `error`.
            let watchdog_err = anyhow::anyhow!(
                "agent run terminated: tool call stalled beyond the {}s watchdog timeout",
                TOOL_WATCHDOG_TIMEOUT.as_secs()
            );
            self.terminate_loop_on_fatal_error(
                session_id,
                &watchdog_err,
                Some(&env.turn.working_dir),
            )
            .await;
            return Err(watchdog_err);
        }

        let parts_owned =
            std::sync::Arc::try_unwrap(assistant_parts).unwrap_or_else(|arc| (*arc).clone());
        let mut assistant_msg = Message::new(session_id, Role::Assistant, parts_owned);
        assistant_msg.id = assistant_msg_id;
        // P-20: move the message into the `storage_op` closure and have the
        // closure return it, so we avoid cloning the full `Message` (which
        // includes the parts `Vec`) on the final save. The closure owns the
        // message, persists it, and hands it back to us via the `storage_op`
        // return value. The id is cloned only for the `MessageEnd` event.
        // (`Message` has no `Default`, so we use `std::mem::replace` with a
        // cheap placeholder rather than `std::mem::take`.)
        let msg_id_for_end = assistant_msg.id.clone();
        let moved_msg = std::mem::replace(
            &mut assistant_msg,
            Message::new(session_id, Role::Assistant, Vec::new()),
        );
        let save_result = self
            .storage_op(move |s| {
                s.update_message(&moved_msg)?;
                Ok(moved_msg)
            })
            .await;
        let total_elapsed_ms = total_start.elapsed().as_millis() as u64;
        let other_ms = total_elapsed_ms.saturating_sub(cumulative_model_wait_ms);
        tracing::info!(
            session_id = %session_id, total_ms = total_elapsed_ms, model_wait_ms = cumulative_model_wait_ms, other_ms = other_ms,
            "Agent loop finished - timing breakdown: total={}ms, model_wait={}ms, other={}ms",
            total_elapsed_ms, cumulative_model_wait_ms, other_ms
        );
        // Yield once before publishing the cost summary: the accumulator task
        // is driven by `Event::TokenUsage` events on the bus, so on a fully
        // mocked (fast) provider the loop can reach this point having been the
        // only task polled since the final usage event. The yield lets the
        // accumulator drain those events so the summary reports real tokens
        // instead of zero. A single yield keeps the summary synchronous with
        // the rest of the teardown (which the callers rely on) and cannot
        // deadlock.
        tokio::task::yield_now().await;
        publish_run_cost_summary(total_elapsed_ms);
        let end_reason = state.last_finish_reason.unwrap_or(FinishReason::Stop);
        let cut_off = state.step_limit_reached.then_some(CutOff::StepLimit);
        // Publish `MessageEnd` even when the final save failed: an early return
        // here would leave the UI waiting on an open message for good.
        self.publish_turn_end(
            session_id,
            env.agent,
            end_reason,
            cut_off,
            msg_id_for_end,
            run_id,
        )
        .await;
        // FR-033: the Stop (`on_session_end`) hooks have already run inside the
        // loop, where a blocking hook can feed findings back to the model, so no
        // second dispatch happens here.
        match save_result {
            Ok(saved_msg) => Ok(saved_msg),
            Err(e) => {
                tracing::warn!(error = %e, "final assistant message save failed");
                Err(e)
            }
        }
    }

    /// Sub-agent suspension gate (spec `agentui` FR-035): block between steps
    /// while this child session is parked, until it is resumed or the user
    /// cancels the turn.
    async fn wait_while_suspended(&self, session_id: &str, cancel_flag: &AtomicBool) {
        if let Some(suspend_flag) = self
            .agent_manager
            .get()
            .and_then(|m| m.suspend_flag_for_session(session_id))
        {
            while suspend_flag.load(Ordering::Relaxed) {
                if cancel_flag.load(Ordering::Relaxed) {
                    break;
                }
                tokio::time::sleep(tokio::time::Duration::from_millis(200)).await;
            }
        }
    }

    /// T-008 (FR-013, FR-014): count a new loop step. When the step or
    /// token budget is reached, terminate the loop with `budget_exhausted`
    /// and return `Break`; otherwise persist the incremented counter.
    async fn begin_loop_step(
        &self,
        session_id: &str,
        turn: &crate::session::loop_steps::TurnClient,
        tracker: &mut crate::session::loop_state::LoopTracker,
    ) -> std::ops::ControlFlow<()> {
        if !tracker.begin_step() {
            // FR-013/FR-014: the step or token budget was reached -
            // terminate with `budget_exhausted` before sending
            // another LLM request.
            let breach = tracker
                .budget_breach()
                .unwrap_or(crate::session::loop_state::StopCondition::BudgetExhausted);
            let reason = if tracker
                .cost_limit()
                .is_some_and(|limit| tracker.tokens() >= limit)
            {
                format!(
                    "token cost budget exhausted ({} tokens accumulated)",
                    tracker.tokens()
                )
            } else {
                format!(
                    "step budget exhausted ({}/{} iterations)",
                    tracker.steps(),
                    tracker.max_steps().unwrap_or(0)
                )
            };
            self.terminate_loop_inner(
                session_id,
                breach,
                None,
                None,
                Some(reason),
                Some(&turn.working_dir),
            )
            .await;
            return std::ops::ControlFlow::Break(());
        }
        // Persist the incremented step counter so the next iteration
        // (and any external termination) sees it.
        self.persist_loop_tracker(session_id, &tracker, None).await;
        std::ops::ControlFlow::Continue(())
    }

    /// Subscribe to `Event::TokenUsage` for one session and accumulate its
    /// input/output token totals into `accum` until the session's
    /// `Event::MessageEnd` (T-012). The caller aborts the task on return.
    fn spawn_usage_listener(
        &self,
        session_id: &str,
        accum: Arc<Mutex<(u64, u64)>>,
    ) -> tokio::task::JoinHandle<()> {
        let bus = self.event_bus.clone();
        let sid = session_id.to_string();
        // Subscribe synchronously BEFORE spawning the task. `tokio::spawn`
        // only queues the future; the task may not be polled until after a
        // fast LLM exchange has already published its `TokenUsage` events.
        // Subscribing here closes that window so no usage is missed.
        let mut rx = bus.subscribe();
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(Event::TokenUsage {
                        session_id,
                        input_tokens,
                        output_tokens,
                    }) if session_id == sid => {
                        let mut locked = accum
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        locked.0 += input_tokens;
                        locked.1 += output_tokens;
                    }
                    Ok(Event::MessageEnd { session_id, .. }) if session_id == sid => break,
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(dropped)) => {
                        tracing::debug!(
                            dropped,
                            session_id = %sid,
                            "usage listener lagged; continuing to accumulate token usage"
                        );
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        })
    }

    /// The cost of this turn, from the accumulated token usage (T-012).
    fn turn_cost(
        &self,
        session_id: &str,
        turn: &crate::session::loop_steps::TurnClient,
        accum: Arc<Mutex<(u64, u64)>>,
        check_usage: Arc<Mutex<Vec<UsageRecord>>>,
    ) -> TurnCost {
        TurnCost {
            prices: merged_prices(&turn.session_config.prices),
            bus: self.event_bus.clone(),
            sessions: Arc::clone(&self.session_manager),
            session_id: session_id.to_string(),
            model_id: turn.model_ref.model_id.clone(),
            is_free: crate::cost::is_free_provider(&turn.model_ref.provider_id),
            accum,
            check_usage,
            start: std::time::Instant::now(),
            is_stored: AtomicBool::new(false),
        }
    }

    /// Resolve the wire tool surface for this turn: empty for a single-step
    /// agent, the loop's configured set and agent allowlist (plus the safety
    /// tools) for a restricted run, and the interactive-filtered set for a
    /// sub-agent.
    async fn turn_tool_definitions(
        &self,
        session_id: &str,
        turn: &crate::session::loop_steps::TurnClient,
        max_steps: usize,
        agent_is_subagent: bool,
        allowed_tools: Option<&[String]>,
    ) -> (std::sync::Arc<Vec<ToolDefinition>>, TurnToolFilters) {
        let allowed_set = crate::tool::build_allowed_tool_set(allowed_tools);
        // T-009 (FR-008): when a goal-driven loop with a configured tool set
        // is active, the loop's tool surface is exactly that set plus the
        // mandatory safety tools - other tools stay visible to the rest of
        // the application but are not offered to this loop's requests.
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
        // PERF-034: the wire tool surface is resolved once per turn, but a
        // sub-agent turn otherwise rebuilds the interactive-filtered vector over
        // ~111 definitions every turn. When neither the agent allowlist nor a
        // loop restricts the set, take the version-keyed cache entry instead;
        // restricted turns keep the fused filter (they are rare and depend on
        // the agent/loop spec).
        //
        // The adopted-set fingerprint is part of the cache key (spec
        // `metatoolspec` FR-008): a `load_tools` call appends to the adopted
        // order, and a cached array built before the load must never be served
        // after it.
        let adopted =
            AdoptedFingerprint::of(turn.tool_registry.adopted_sets().get(session_id).as_ref());
        let defs = if max_steps <= 1 {
            std::sync::Arc::new(Vec::new())
        } else if !allowed_set.is_empty() || loop_tool_set.is_some() {
            let all =
                self.get_cached_tool_definitions(&turn.tool_registry, &turn.alias_table, adopted);
            std::sync::Arc::new(
                all.iter()
                    .filter(|def| {
                        crate::tool::session_may_advertise(
                            &def.name,
                            &allowed_set,
                            loop_tool_set.as_ref(),
                            agent_is_subagent,
                        )
                    })
                    .cloned()
                    .collect(),
            )
        } else if agent_is_subagent {
            // Interactive-tool block (subagent): remove interactive tools from
            // the wire surface so a sub-agent is never offered a tool it cannot
            // use. The dispatch gate below still denies a hallucinated call
            // (fail closed). Cached by tool-registry version.
            self.system_prompt_cache()
                .get_subagent_tool_definitions(
                    &turn.tool_registry,
                    &turn.alias_table,
                    turn.session_config.tools.expose_alias_names,
                )
                .unwrap_or_else(|| {
                    self.get_cached_tool_definitions(
                        &turn.tool_registry,
                        &turn.alias_table,
                        adopted,
                    )
                })
        } else {
            self.get_cached_tool_definitions(&turn.tool_registry, &turn.alias_table, adopted)
        };
        // Only the forge family the checkout belongs to is offered to the
        // model: the GitHub tools for a GitHub remote, the GitLab tools for a
        // GitLab one, and neither for any other directory. The other family
        // could only answer with a remote-detection error, so offering it
        // wastes schema tokens and invites a call that cannot work.
        let forge = self
            .repo_forge_kind(&turn.working_dir, &turn.session_config)
            .await;
        let backend = turn.session_config.effective_execution_backend();
        let filters = TurnToolFilters {
            allowed_set,
            loop_tool_set,
            agent_is_subagent,
            forge,
            backend,
            desk_withheld: crate::desk::is_withheld(session_id, self.session_manager.storage()),
        };
        let eager = crate::tool::filter_forge_tools(defs, forge, &turn.alias_table);
        let eager = crate::tool::filter_editor_tools(eager, backend, &turn.alias_table);
        let eager = crate::tool::filter_desk_tool(eager, filters.desk_withheld, &turn.alias_table);

        // Lazy tool loading (spec `metatoolspec` FR-003, FR-008, FR-012,
        // FR-013, FR-014).
        //
        // FR-012: while the lazy decision is eager - mode `off`, or `auto` whose
        // first-request decision kept the full array - the eager array above is
        // returned unchanged (the same `Arc` when nothing was filtered out, so
        // the eager path allocates nothing).
        let lazy_active = match codemason_config::tools_lazy_load::mode() {
            codemason_config::LazyLoadMode::Off => false,
            codemason_config::LazyLoadMode::On => true,
            codemason_config::LazyLoadMode::Auto => {
                if let Some(recorded) = turn.tool_registry.adopted_sets().auto_decision(session_id)
                {
                    recorded
                } else {
                    let context_window = self.resolve_context_window(&turn.model_ref).await;
                    self.session_defers(
                        session_id,
                        &turn.tool_registry,
                        context_window,
                        eager.as_slice(),
                    )
                }
            }
        };
        if !lazy_active {
            return (eager, filters);
        }

        // FR-014: a lazy-resolution failure falls back to the eager array with
        // one warning line on the session, never a failed turn.
        if let Some(reason) = crate::tool::lazy_load::resolve_failure() {
            self.warn_lazy_fallback(session_id, &reason);
            return (eager, filters);
        }

        // FR-003, FR-004: while lazy mode is active the adopted set is the
        // single source of the outbound order - the base set in registry-name
        // order, then one contiguous block per load - resolved by the same
        // filters as the eager array. A session with no set yet starts its
        // epoch from the filtered eager array, so a tool the filters withhold is
        // not in the set's definitions either.
        let store = turn.tool_registry.adopted_sets();
        let set = match store.get(session_id) {
            Some(set) => set,
            None => match self.start_epoch(
                session_id,
                crate::tool::lazy_load::EpochReason::SessionStart,
                &turn.tool_registry,
                eager.clone(),
            ) {
                Some(set) => set,
                None => {
                    self.warn_lazy_fallback(
                        session_id,
                        "the session's adopted set could not be built",
                    );
                    return (eager, filters);
                }
            },
        };
        // A tool unregistered mid-epoch (an MCP server disconnecting) keeps its
        // position in the adopted set but is dropped from this request, warned
        // once per epoch (spec `metatoolspec` FR-021, T-014).
        let resolved = set.resolved_live(&turn.tool_registry);
        (filters.apply(resolved, &turn.alias_table), filters)
    }

    /// The hosting system of the checkout at `working_dir`, read from its
    /// `origin` remote, the configured GitHub Enterprise hosts and the
    /// configured GitLab instance.
    ///
    /// Returns `None` when the directory is not a git checkout, has no
    /// `origin` remote, or the remote is on a host that is neither GitHub nor
    /// GitLab. Read once per turn, off the async executor: both the GitLab
    /// instance lookup (a SQLite setting plus the config file) and the `git`
    /// call block, so they run inside the blocking task.
    pub async fn repo_forge_kind(
        &self,
        working_dir: &std::path::Path,
        config: &codemason_config::Config,
    ) -> Option<crate::project::RemoteKind> {
        let storage = std::sync::Arc::clone(self.session_manager.storage());
        let configured_gitlab_host = config.gitlab.instance_url.clone();
        let github_hosts = config.vcs.github.hosts.clone();
        let dir = working_dir.to_path_buf();
        let logged_dir = dir.clone();
        let detected = tokio::task::spawn_blocking(move || {
            let gitlab_host = codemason_tools_vcs::gitlab::auth::load_config(storage.as_ref())
                .map(|c| c.instance_url)
                .or(configured_gitlab_host);
            crate::project::detect_remote_kind_with_hosts(
                &dir,
                gitlab_host.as_deref(),
                &github_hosts,
            )
        })
        .await;
        match detected {
            Ok(kind) => {
                if kind.is_none() {
                    tracing::debug!(
                        working_dir = %logged_dir.display(),
                        "no forge host detected for the checkout; no forge tools offered"
                    );
                }
                kind
            }
            Err(error) => {
                tracing::warn!(
                    working_dir = %logged_dir.display(),
                    %error,
                    "forge host detection task failed; no forge tools offered"
                );
                None
            }
        }
    }

    /// Run the pre-send compaction of the turn's request and store its
    /// summary in place of the history it covers.
    ///
    /// The request is compacted from `chat_messages`, the in-memory request
    /// of this turn: it holds request-only messages (background reports,
    /// hook and verification observations) that are never stored, and not
    /// the turn's empty assistant placeholder. The caller sends the outcome's
    /// `new_messages` from this step on.
    ///
    /// The stored history is then replaced, in one transaction, by
    /// [`crate::compaction::runner::compacted_stored_history`]: the summary, a verbatim tail of the
    /// stored history from before this turn picked with the same keep
    /// budget, and every row from the turn's assistant placeholder
    /// (`assistant_msg_id`) on, so later turns load the compacted history
    /// instead of compacting the whole history again, and this turn's
    /// in-place updates of its assistant row still find it. A storage
    /// failure leaves the stored history unchanged and is reported as a
    /// notice; the turn still sends the compacted request.
    ///
    /// # Errors
    ///
    /// Returns the error when summarisation failed; the turn then continues
    /// with the uncompressed history.
    async fn run_pre_send_compaction(
        &self,
        session_id: &str,
        turn: &crate::session::loop_steps::TurnClient,
        chat_messages: &[ChatMessage],
        context_window: usize,
        assistant_msg_id: &str,
    ) -> Result<crate::compaction::CompactionOutcome> {
        let messages = crate::compaction::convert::chat_messages_to_messages(chat_messages);
        let previous_summary = messages
            .iter()
            .rev()
            .find(|m| m.role == Role::Compaction)
            .map(|m| m.text_content());
        if turn.session_config.compaction.model.is_some() {
            self.event_bus.publish(Event::AgentNotice {
                            session_id: session_id.to_string(),
                            message: "compact.model override currently applies only to /compact and                                       loop-steps compaction; the pre-send path uses the session model"
                                .to_string(),
                        });
        }
        let config =
            self.fitted_compaction(session_id, &turn.session_config.compaction, context_window);
        let compact_result = crate::compaction::compact(
            session_id,
            messages,
            &turn.model_ref.model_id,
            context_window,
            self.resolve_max_output(&turn.model_ref).await,
            &config,
            previous_summary.as_deref(),
            &turn.client,
            &self.event_bus,
            "auto",
            &self.stream_config,
            // In-loop compaction runs mid-turn with no caller
            // supplied cancel flag; a fresh never-set flag keeps
            // the cooperative-cancel API uniform without breaking
            // the turn-level cancellation semantics.
            &std::sync::atomic::AtomicBool::new(false),
        )
        .await;
        match compact_result {
            Ok(outcome) => {
                self.store_pre_send_compaction(
                    session_id,
                    &outcome.compaction_message,
                    &config,
                    context_window,
                    assistant_msg_id,
                )
                .await;
                // Compaction replaced the history the cached array was built
                // against: start a new lazy-load cache epoch (spec
                // `metatoolspec` FR-016).
                self.reset_epoch(session_id, crate::tool::lazy_load::EpochReason::Compaction);
                Ok(outcome)
            }
            Err(e) => {
                warn!(
                    error = %e,
                    "pre-send compaction failed; continuing with uncompressed history"
                );
                Err(e)
            }
        }
    }

    /// Replace the stored history of `session_id` with the compacted form a
    /// pre-send compaction produced ([`crate::compaction::runner::compacted_stored_history`]). A read or
    /// write failure leaves the stored history unchanged; it is logged and
    /// published as an [`Event::AgentNotice`], since the turn goes on.
    async fn store_pre_send_compaction(
        &self,
        session_id: &str,
        summary: &Message,
        config: &codemason_config::compaction::CompactionConfig,
        context_window: usize,
        assistant_msg_id: &str,
    ) {
        let sid = session_id.to_string();
        let result = match self.storage_op(move |s| s.get_messages(&sid)).await {
            Ok(stored) => {
                let replacement = crate::compaction::runner::compacted_stored_history(
                    stored,
                    summary,
                    config,
                    context_window,
                    assistant_msg_id,
                );
                self.persist_compacted_history(session_id, replacement)
                    .await
            }
            Err(e) => Err(e),
        };
        if let Err(e) = result {
            warn!(session_id, error = %e, "pre-send compaction not stored");
            self.event_bus.publish(Event::AgentNotice {
                session_id: session_id.to_string(),
                message: format!(
                    "Context was compacted for this request, but the compacted history \
                     could not be saved ({e}); the next turn compacts again."
                ),
            });
        }
    }

    /// Replace a sub-agent's short narration with a one-shot nudge asking
    /// for its findings report: drop the narration from `assistant_parts`,
    /// echo it into the history, and append the nudge as a user turn.
    /// Deliver the user messages queued for this sub-agent session
    /// ([`crate::task::AgentManager::send_to_session`]): each one is appended
    /// to the in-flight conversation and stored as a user message so the
    /// transcript keeps it. Sessions not run by the agent manager have no
    /// inbox and are a no-op.
    async fn deliver_user_inbox(
        &self,
        session_id: &str,
        chat_messages: &mut std::sync::Arc<Vec<ChatMessage>>,
    ) {
        let Some(manager) = self.agent_manager.get() else {
            return;
        };
        for text in manager.take_inbox(session_id) {
            Arc::make_mut(chat_messages).push(ChatMessage {
                role: "user".to_string(),
                content: ChatContent::Text(text.clone()),
            });
            let msg = Message::user_text(session_id, &text);
            if let Err(e) = self.storage_op(move |s| s.create_message(&msg)).await {
                tracing::warn!(session_id, error = %e, "sub-agent inbox message not stored");
            }
            tracing::info!(
                session_id,
                "delivered a user message to the running sub-agent"
            );
        }
    }

    fn inject_subagent_summary_nudge(
        &self,
        session_id: &str,
        step: usize,
        narration: String,
        assistant_parts: &mut std::sync::Arc<Vec<MessagePart>>,
        chat_messages: &mut std::sync::Arc<Vec<ChatMessage>>,
    ) {
        self.event_bus.publish(Event::AgentNotice {
            session_id: session_id.to_string(),
            message: "Sub-agent ended with a short text-only \
                                 response after tool work - nudging it to \
                                 produce its findings report."
                .to_string(),
        });
        tracing::info!(
            session_id = %session_id,
            step,
            text_len = narration.len(),
            "sub-agent premature termination detected; injecting \
             summary nudge"
        );
        // Remove the narration text that was prematurely
        // pushed into `assistant_parts` so the final saved
        // message contains only the actual findings.
        {
            let parts = std::sync::Arc::make_mut(assistant_parts);
            if matches!(parts.last(), Some(MessagePart::Text { .. })) {
                parts.pop();
            }
        }
        // Push the assistant's narration into chat history so the
        // model sees its own last message, then push the nudge as
        // a user message.
        if !narration.is_empty() {
            Arc::make_mut(chat_messages).push(ChatMessage {
                role: "assistant".to_string(),
                content: ChatContent::Text(narration),
            });
        }
        Arc::make_mut(chat_messages).push(ChatMessage {
            role: "user".to_string(),
            content: ChatContent::Text(SUBAGENT_SUMMARY_NUDGE.to_string()),
        });
    }

    /// Feed a stalled primary-agent turn the [`STALL_NUDGE`] so it continues.
    ///
    /// The model's progress note stays in the saved message (the user sees
    /// it) and is appended to the chat history so the model reads its own
    /// last words before the nudge.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session whose turn stalled.
    /// * `step` - the loop step that ended without a tool call.
    /// * `text` - the visible text of that step.
    /// * `chat_messages` - the history sent on the next step.
    ///
    /// [`STALL_NUDGE`]: crate::session::stall_guard::STALL_NUDGE
    fn inject_stall_nudge(
        &self,
        session_id: &str,
        step: usize,
        text: &str,
        chat_messages: &mut std::sync::Arc<Vec<ChatMessage>>,
    ) {
        self.event_bus.publish(Event::AgentNotice {
            session_id: session_id.to_string(),
            message: "The model stopped without acting on its next step - \
                      asking it to continue."
                .to_string(),
        });
        tracing::info!(
            session_id = %session_id,
            step,
            text_len = text.len(),
            "primary agent stalled mid-task; injecting continue nudge"
        );
        let messages = Arc::make_mut(chat_messages);
        if !text.is_empty() {
            messages.push(ChatMessage {
                role: "assistant".to_string(),
                content: ChatContent::Text(text.to_string()),
            });
        }
        messages.push(ChatMessage {
            role: "user".to_string(),
            content: ChatContent::Text(crate::session::stall_guard::STALL_NUDGE.to_string()),
        });
    }

    /// T-005 (FR-007, FR-010): run an active loop's verification gate after a
    /// no-tool-call response. Returns `None` when no gate is configured,
    /// `Break` once the loop was terminated (goal achieved or budget
    /// exhausted), and `Continue((notice, observation))` when the failure
    /// output must be appended and the loop continued; `notice` tells the user
    /// so.
    async fn run_verification_gate(
        &self,
        session_id: &str,
        turn: &crate::session::loop_steps::TurnClient,
        tokens: (u64, u64),
        loop_tracker: Option<&crate::session::loop_state::LoopTracker>,
    ) -> Option<std::ops::ControlFlow<(), (String, String)>> {
        // Bind the spec outside the `if let` scrutinee so the
        // `active_loop_specs` read guard drops immediately (clippy
        // significant_drop_in_scrutinee).
        let loop_spec = self.active_loop_specs.read().await.get(session_id).cloned();
        if let Some(spec) = loop_spec {
            if let Some(verify_cmd) = spec.verify_cmd.clone() {
                let outcome = crate::session::verification::run_verification_command(
                    &verify_cmd,
                    &turn.working_dir,
                )
                .await
                .unwrap_or_else(|e| {
                    crate::session::verification::VerificationOutcome::Failure {
                        reason: format!("gate error: {e}"),
                        output: String::new(),
                    }
                });
                let label = outcome.label();
                let output = outcome.output().to_string();
                tracing::info!(
                    session_id = %session_id,
                    passed = outcome.passed(),
                    "verification gate ran"
                );
                if outcome.passed() {
                    self.terminate_loop_inner(
                        session_id,
                        crate::session::loop_state::StopCondition::GoalAchieved,
                        Some(tokens),
                        Some(label),
                        None,
                        Some(&turn.working_dir),
                    )
                    .await;
                    return Some(std::ops::ControlFlow::Break(()));
                }
                // Failure: with no step remaining the loop cannot
                // retry the verification, so the run is a budget
                // exhaustion (FR-007); otherwise the failure output
                // becomes the next observation and the loop continues.
                let steps_remaining = loop_tracker
                    .as_ref()
                    .is_none_or(|tracker| tracker.budget_breach().is_none());
                if !steps_remaining {
                    // A silent failure still needs an informative
                    // verification field, so fall back to the label.
                    let verification_summary = if output.is_empty() {
                        label.clone()
                    } else {
                        output.clone()
                    };
                    let reason =
                        format!("verification command failed and no steps remain ({label})");
                    self.terminate_loop_inner(
                        session_id,
                        crate::session::loop_state::StopCondition::BudgetExhausted,
                        None,
                        Some(verification_summary),
                        Some(reason),
                        Some(&turn.working_dir),
                    )
                    .await;
                    return Some(std::ops::ControlFlow::Break(()));
                }
                let observation = crate::session::verification::verification_failure_observation(
                    &verify_cmd,
                    &outcome,
                );
                let notice = format!(
                    "Verification gate failed - {label}. Appending \
                                 the failure output as an observation and \
                                 continuing the loop."
                );
                return Some(std::ops::ControlFlow::Continue((notice, observation)));
            }
        }
        None
    }

    /// Activity log: record each tool result of a step's batch (PERF-040:
    /// queued onto the background writer task as one blocking hop).
    async fn record_step_tool_results(
        &self,
        run_id: &codemason_types::id::RunId,
        batch_entries: &[codemason_types::event::ToolCallBatchEntry],
    ) {
        let batch_log: Vec<_> = batch_entries
            .iter()
            .map(|e| {
                (
                    e.call_id.clone(),
                    e.tool.clone(),
                    e.success,
                    e.content.clone(),
                )
            })
            .collect();
        let run_id_for_results = run_id.clone();
        self.record_activity_event(move |log| {
            for (call_id, tool, success, content) in batch_log {
                log.record_tool_result(&run_id_for_results, call_id, tool, success, content)?;
            }
            // Each append already yielded its own event; the batch
            // closure reports none of its own.
            Ok(None)
        })
        .await;
    }

    /// T-007 (FR-011, FR-012): classify a step's tool results for an active
    /// loop. A panic or unrecoverable failure terminates the loop at once; a
    /// recoverable failure terminates it only past the retry allowance.
    /// Returns `Break` when the loop was terminated.
    async fn classify_step_failures(
        &self,
        session_id: &str,
        turn: &crate::session::loop_steps::TurnClient,
        tracker: &mut crate::session::loop_state::LoopTracker,
        batch_entries: &[codemason_types::event::ToolCallBatchEntry],
        tool_panic: Option<String>,
    ) -> std::ops::ControlFlow<()> {
        let step_errors: Vec<String> = batch_entries
            .iter()
            .filter(|entry| !entry.success)
            .filter_map(|entry| entry.error.clone())
            .collect();
        let hard_failure = tool_panic.or_else(|| {
            step_errors
                .iter()
                .find(|msg| classify_message(msg).is_unrecoverable())
                .cloned()
        });
        if let Some(failure) = hard_failure {
            let reason = format!("unrecoverable tool failure: {failure}");
            tracing::error!(
                session_id = %session_id,
                reason,
                "loop terminated by unrecoverable tool failure (FR-011); no retry"
            );
            self.terminate_loop_inner(
                session_id,
                crate::session::loop_state::StopCondition::UnrecoverableError,
                None,
                None,
                Some(reason),
                Some(&turn.working_dir),
            )
            .await;
            return std::ops::ControlFlow::Break(());
        }
        if step_errors.is_empty() {
            tracker.record_success();
        } else if tracker.record_failure() {
            let reason = format!(
                "retry allowance exceeded ({} consecutive recoverable \
                             tool failures: {})",
                tracker.consecutive_failures(),
                step_errors.join("; ")
            );
            tracing::error!(
                session_id = %session_id,
                reason,
                "loop terminated at the retry allowance (FR-012)"
            );
            self.terminate_loop_inner(
                session_id,
                crate::session::loop_state::StopCondition::UnrecoverableError,
                None,
                None,
                Some(reason),
                Some(&turn.working_dir),
            )
            .await;
            return std::ops::ControlFlow::Break(());
        }
        // Persist the updated failure counter so the next
        // iteration (and any external termination) sees it.
        self.persist_loop_tracker(session_id, &tracker, None).await;
        std::ops::ControlFlow::Continue(())
    }

    /// Background task injection (sub-agents): append each completed
    /// background sub-agent's report to the history as a user turn.
    async fn inject_background_task_results(
        &self,
        session_id: &str,
        chat_messages: &mut std::sync::Arc<Vec<ChatMessage>>,
        bg_parts: &mut Vec<ContentPart>,
    ) {
        if let Some(tm) = self.agent_manager.get() {
            // P-11: skip the lock+scan when no background tasks are
            // pending. The flag is set by `spawn_background` and
            // cleared by `drain_completed` when nothing remains.
            if tm.has_pending_background() {
                let completed = tm.drain_completed(session_id).await;
                if !completed.is_empty() {
                    // P-17: reuse the hoisted `bg_parts` buffer.
                    bg_parts.clear();
                    for task in &completed {
                        let status_label = match task.status {
                            crate::task::TaskStatus::Completed => "completed",
                            crate::task::TaskStatus::Failed => "failed",
                            crate::task::TaskStatus::Cancelled => "cancelled",
                            crate::task::TaskStatus::Suspended => "suspended",
                            crate::task::TaskStatus::Terminating => "terminating",
                            crate::task::TaskStatus::Running => "running",
                            crate::task::TaskStatus::TimedOut => "timed_out",
                        };
                        let body = task
                            .result
                            .as_deref()
                            .or(task.error.as_deref())
                            .unwrap_or("(no output)");
                        let mut text = format!(
                            "[Background Task {status_label}: {} - {}]\n\n{body}",
                            task.agent_name,
                            crate::task::display_task_id(&task.id)
                        );
                        if task.report_status == crate::task::ReportStatus::Truncated {
                            text.push_str("\n\n");
                            text.push_str(crate::task::TRUNCATED_REPORT_NOTE);
                        }
                        // The injected body may later be cut by the
                        // generic 12k tool-result truncation; point at
                        // the durable on-disk report so the model can
                        // recover any omitted content with the `read`
                        // tool instead of re-running the sub-agent.
                        if let Some(ref file) = task.output_file {
                            text.push_str(&format!(
                                "\n\n(Full untruncated report: {} - read this \
                                         file with the `read` tool if the output above \
                                         appears truncated.)",
                                file.display()
                            ));
                        }
                        bg_parts.push(ContentPart::Text { text });
                    }
                    Arc::make_mut(chat_messages).push(ChatMessage {
                        role: "user".to_string(),
                        content: ChatContent::Parts(std::mem::take(bg_parts)),
                    });
                }
            }
        }
    }

    /// Background shell task injection (M3 / T-023): append each completed
    /// background shell task's tail to the history as a user turn.
    async fn inject_background_shell_results(
        &self,
        session_id: &str,
        chat_messages: &mut std::sync::Arc<Vec<ChatMessage>>,
        bg_parts: &mut Vec<ContentPart>,
    ) {
        if let Some(bg) = self.bg_service.get() {
            if bg.has_pending_completions() {
                let completed = bg.drain_completed(session_id).await;
                if !completed.is_empty() {
                    bg_parts.clear();
                    for task in &completed {
                        let exit_str = task
                            .exit_code
                            .map(|c| format!("exit={c}"))
                            .unwrap_or_else(|| "exit=?".to_string());
                        let text = format!(
                            "[Background Shell Task {}: {} - {} ({})]\n\n{}",
                            task.status,
                            task.command,
                            codemason_types::strutil::short_prefix(&task.task_id, 8),
                            exit_str,
                            if task.tail.is_empty() {
                                "(no output)"
                            } else {
                                &task.tail
                            }
                        );
                        bg_parts.push(ContentPart::Text { text });
                    }
                    Arc::make_mut(chat_messages).push(ChatMessage {
                        role: "user".to_string(),
                        content: ChatContent::Parts(std::mem::take(bg_parts)),
                    });
                }
            }
        }
    }

    /// Interim save of the in-progress assistant message (M-008: skipped when
    /// no part was appended since the last save).
    async fn save_interim_assistant(
        &self,
        session_id: &str,
        assistant_parts: &[MessagePart],
        assistant_msg_id: &str,
        last_interim_parts_count: &mut Option<usize>,
    ) {
        // M-008: avoid rewriting the full SQLite row when nothing was
        // appended since the last save. Tool-call parts are carried in
        // the transcript (`chat_messages`) as well, and the row is
        // finalised on the final save, so an interim rewrite that only
        // re-serialises unchanged content is wasted work.
        //
        // Invariant: non-tool-call parts are only pushed (stream
        // deltas) or popped (sub-agent narration nudge) - never
        // mutated in place - and tool-call parts are appended once per
        // completed call, so the total count alone is a sufficient
        // save gate; hashing the serialised parts (the previous P-12
        // gate) re-serialised every tool-call input/output on every
        // step, which is exactly the cost this interim save exists to
        // avoid. Persisting tool-call appends keeps the row in step
        // with the run so the TUI output-view overlay renders live
        // steps instead of a frozen snapshot.
        let interim_parts_count = assistant_parts.len();
        if *last_interim_parts_count != Some(interim_parts_count) {
            let mut interim = Message::new(session_id, Role::Assistant, assistant_parts.to_vec());
            interim.id = assistant_msg_id.to_string();
            // H3: use the FTS-skip variant for the interim save. The
            // searchable text content of the interim message is either
            // unchanged (only a tool-call status transition) or the
            // message is still accumulating deltas and will be
            // re-synced wholesale on the final save. Rewriting the FTS
            // index on every stream event (DELETE + re-INSERT) was the
            // dominant cost of `storage.assistant_interim.update`.
            // Best-effort interim FTS write; the final save re-syncs
            // wholesale. Log a failure rather than swallowing it.
            if let Err(e) = self
                .storage_op(move |s| s.update_message_parts_skip_fts(&interim))
                .await
            {
                tracing::warn!(error = %e, "interim message-parts save failed");
            }
            *last_interim_parts_count = Some(interim_parts_count);
        }
    }

    /// Record the turn's terminal reason, warn an interactive session about a
    /// truncated reply, publish `Event::MessageEnd`, and log the completion.
    ///
    /// `cut_off` is what cut the turn off where `end_reason` does not say so. It
    /// has been published, and is recorded as for a dispatched turn
    /// ([`recorded_end`]).
    async fn publish_turn_end(
        &self,
        session_id: &str,
        agent: &AgentInfo,
        end_reason: FinishReason,
        cut_off: Option<CutOff>,
        message_id: String,
        run_id: &codemason_types::id::RunId,
    ) {
        // Record the terminal reason before publishing `MessageEnd` so a
        // parent context (the task registry's `SubagentComplete` publisher)
        // can report the real loop outcome instead of hard-coding `"stop"`.
        self.last_message_end_reason
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(session_id.to_string(), recorded_end(&end_reason, cut_off));
        // Interactive sessions get a visible hint when the provider
        // silently truncated the reply or stopped it at a content filter.
        if agent.mode != crate::agent::AgentMode::Subagent
            && let Some(cause) = end_reason.cut_off()
        {
            let message = if cause == CutOff::ContextWindow {
                "The reply was cut off: the model's context window is full. \
                 The saved reply may be incomplete. Make room with /compact \
                 before you continue."
                    .to_string()
            } else {
                format!(
                    "The provider ended the response without completing it ({}). \
                       The saved reply may be incomplete.",
                    crate::session::finish_reason_label(&end_reason)
                )
            };
            self.event_bus.publish(Event::AgentNotice {
                session_id: session_id.to_string(),
                message,
            });
        }
        self.event_bus.publish(Event::MessageEnd {
            session_id: session_id.to_string(),
            message_id,
            reason: end_reason,
        });
        // Activity log: record normal completion.
        let run_id_for_complete = run_id.clone();
        self.record_activity_event(move |log| {
            log.record_termination(
                &run_id_for_complete,
                codemason_types::activity::TerminationReason::Completed,
            )
            .map(Some)
        })
        .await;
    }

    /// Publish the terminal `MessageEnd` of a dispatched (ACP or remote) turn
    /// with the same bookkeeping the local loop's finalise path records: the
    /// session's last end reason and the activity-log termination.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session of the turn.
    /// * `message_id` - the id that the `MessageEnd` carries.
    /// * `reason` - the reason that the `MessageEnd` carries.
    /// * `cut_off` - what cut the turn off, where `reason` does not say so. It
    ///   is published first, and the recorded reason says it too, so that a
    ///   sub-agent, a workflow step or a job that runs such a turn sees it.
    /// * `run_id` - the run in the activity log.
    /// * `termination` - how the activity log records the end.
    pub(crate) async fn publish_dispatch_turn_end(
        &self,
        session_id: &str,
        message_id: String,
        reason: FinishReason,
        cut_off: Option<CutOff>,
        run_id: &codemason_types::id::RunId,
        termination: codemason_types::activity::TerminationReason,
    ) {
        let recorded = recorded_end(&reason, cut_off);
        if let Some(cause) = cut_off {
            self.publish_turn_cut_off(session_id, &message_id, cause);
        }
        self.last_message_end_reason
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(session_id.to_string(), recorded);
        self.event_bus.publish(Event::MessageEnd {
            session_id: session_id.to_string(),
            message_id,
            reason,
        });
        let run_id = run_id.clone();
        self.record_activity_event(move |log| {
            log.record_termination(&run_id, termination).map(Some)
        })
        .await;
    }

    /// Say that the turn whose `MessageEnd` is published next has failed.
    ///
    /// Before the `AgentError` of that turn, if it is published here: a session
    /// then knows at the error that the end is still to come.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session of the turn.
    /// * `message_id` - the id that the `MessageEnd` will carry.
    pub(crate) fn publish_turn_failed(&self, session_id: &str, message_id: &str) {
        self.event_bus.publish(Event::TurnFailed {
            session_id: session_id.to_string(),
            message_id: message_id.to_string(),
        });
    }

    /// Say that the turn that the `MessageEnd` of `message_id` will close was
    /// cut off, where the reason of that end does not say so.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session of the turn.
    /// * `message_id` - the id that the `MessageEnd` will carry.
    /// * `cause` - what cut the turn off.
    fn publish_turn_cut_off(&self, session_id: &str, message_id: &str, cause: CutOff) {
        self.event_bus.publish(Event::TurnCutOff {
            session_id: session_id.to_string(),
            message_id: message_id.to_string(),
            cause,
        });
    }

    /// Publish the `TurnFailed`, the `AgentError` and the terminal `MessageEnd`
    /// of a turn whose setup failed before the loop could run, so the UI leaves
    /// the processing state instead of waiting for a message end that never
    /// comes, and does not take that end for a success.
    pub(crate) fn publish_turn_error(&self, session_id: &str, message_id: &str, error: &str) {
        self.publish_turn_failed(session_id, message_id);
        self.event_bus.publish(Event::AgentError {
            session_id: session_id.to_string(),
            error: error.to_string(),
        });
        self.event_bus.publish(Event::MessageEnd {
            session_id: session_id.to_string(),
            message_id: message_id.to_string(),
            reason: FinishReason::Stop,
        });
    }

    /// Resolve the security-analyzer LLM client for a turn (FR-006).
    ///
    /// `cfg` is the config whose `security_analyzer` section applies.
    ///
    /// Returns `None` when the analyzer is disabled (or the section is absent),
    /// so the caller skips the analyzer entirely. When enabled, resolves the
    /// effective `(provider, model)` - the `security_analyzer.model` override
    /// wins over the session's primary model - and returns the warm client plus
    /// the model id and the configured timeout.
    ///
    /// A failure to resolve the provider, API key, or client is logged and
    /// degrades to `None`; the caller then falls back to the normal permission
    /// flow (the analyzer is tightening-only and never blocks on its own
    /// availability).
    pub(crate) async fn security_analyzer_client(
        &self,
        cfg: &codemason_config::Config,
        session_model_ref: &crate::agent::ModelRef,
    ) -> Option<(Arc<dyn crate::llm::LlmClient>, String, u64)> {
        let section = cfg.security_analyzer.as_ref()?;
        if !section.enabled {
            return None;
        }

        let (provider_id, model_id) = match section.model.as_ref() {
            Some(over) => (over.provider_id.clone(), over.model_id.clone()),
            None => (
                session_model_ref.provider_id.clone(),
                session_model_ref.model_id.clone(),
            ),
        };
        let timeout_secs = section.timeout_secs;

        let provider = match self.provider_registry.get(&provider_id) {
            Some(p) => p,
            None => {
                tracing::warn!(provider = %provider_id, "security analyzer provider not registered; analyzer disabled for this turn");
                return None;
            }
        };
        // FR-017: an enabled analyzer must publish a verdict for every proposed
        // tool action. A key-resolution failure therefore must not silently skip
        // the analyzer - proceed with an empty key so the call fails over to a
        // fail-safe `ask` verdict (published like any other) instead of leaving
        // the action with no verdict at all. Providers that need no key (local
        // endpoints) already resolve to an empty key above.
        let (api_key, key_resolved) = match self.resolve_api_key(&provider_id).await {
            Ok(k) => (k, true),
            Err(e) => {
                tracing::warn!(provider = %provider_id, error = %e, "security analyzer API key resolution failed; proceeding without a key (the call will fail safe)");
                (String::new(), false)
            }
        };

        // Reuse the main turn's warm client when one exists for this model: it
        // carries the resolved base_url and provider options. The analyzer's
        // own client is built without those, so it is cached under a separate
        // key; sharing the main key would let a later main turn on this model
        // pick up the analyzer's misconfigured client.
        let main_key = format!("{provider_id}/{model_id}");
        let cache_key = format!("security_analyzer:{main_key}");
        let mut options: HashMap<String, serde_json::Value> = HashMap::new();
        options.insert(
            "model_id".to_string(),
            serde_json::Value::String(model_id.clone()),
        );
        // Each entry is checked against the credentials its own options
        // resolve to: the main turn's client was built with the configured
        // provider options, the analyzer's own with `options` above. Resolving
        // Bedrock credentials reads `~/.aws/credentials`, so it runs off the
        // async worker thread.
        let main_options = cfg.provider_client_options(&provider_id, &model_id);
        let (main_fingerprint, own_fingerprint) = {
            let provider_id = provider_id.clone();
            let key_for_hash = api_key.clone();
            let own_options = options.clone();
            tokio::task::spawn_blocking(move || {
                (
                    codemason_llm::providers::bedrock_credentials::client_credential_fingerprint(
                        &provider_id,
                        &key_for_hash,
                        &main_options,
                    ),
                    codemason_llm::providers::bedrock_credentials::client_credential_fingerprint(
                        &provider_id,
                        &key_for_hash,
                        &own_options,
                    ),
                )
            })
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(error = %e, "bedrock credential fingerprint task failed");
                (0, 0)
            })
        };
        if let Some(cached) = {
            let cache = self.llm_client_cache.read();
            cache
                .get(&main_key)
                .and_then(|entry| entry.client_for_key(main_fingerprint))
                .or_else(|| {
                    cache
                        .get(&cache_key)
                        .and_then(|entry| entry.client_for(own_fingerprint, None))
                })
        } {
            return Some((cached, model_id, timeout_secs));
        }
        match provider.create_client(&api_key, None, &options).await {
            Ok(c) => {
                let arc: Arc<dyn crate::llm::LlmClient> = Arc::from(c);
                // A client built with the empty fallback key is not cached, so
                // the analyzer recovers once the key becomes resolvable.
                if !key_resolved {
                    return Some((arc, model_id, timeout_secs));
                }
                let mut cache = self.llm_client_cache.write();
                const MAX_LLM_CLIENTS: usize = 8;
                if cache.len() >= MAX_LLM_CLIENTS
                    && let Some(key) = cache.keys().next().cloned()
                {
                    cache.remove(&key);
                }
                cache.insert(
                    cache_key,
                    CachedLlmClient::new(Arc::clone(&arc), own_fingerprint, None),
                );
                Some((arc, model_id, timeout_secs))
            }
            Err(e) => {
                tracing::warn!(provider = %provider_id, model = %model_id, error = %e, "security analyzer client creation failed; analyzer disabled for this turn");
                None
            }
        }
    }

    pub(crate) async fn resolve_api_key(&self, provider_id: &str) -> Result<String> {
        // The router provider is virtual: it delegates to downstream providers
        // and does not need its own API key.
        if provider_id == "router" {
            return Ok(String::new());
        }

        // Ollama does not require an API key for local servers
        if provider_id == "ollama" {
            return Ok(
                codemason_config::credential_env::read_credential_env("OLLAMA_API_KEY")
                    .unwrap_or_default(),
            );
        }

        // OpenAI Account (ChatGPT): resolution returns the stored document whole
        // (FR-007) - or an importable Codex CLI sign-in - after refreshing it
        // when the access token is within the refresh margin (FR-009). A
        // missing credential fails naming `/provider` (FR-014).
        if provider_id == crate::provider::openai_account::OPENAI_ACCOUNT_PROVIDER_ID {
            let pid = provider_id.to_string();
            let stored = self.storage_op(move |s| s.get_provider_auth(&pid)).await?;
            let credential = crate::provider::openai_account::resolve_credential_for_request(
                stored.as_deref(),
                crate::provider::openai_account::now_unix_secs(),
            )
            .await?;
            let document = credential.to_json()?;
            // ANTIPAT 3.6: register the credential material for redaction.
            crate::sanitize::register_secret(&credential.access_token);
            crate::sanitize::register_secret(&credential.refresh_token);
            crate::sanitize::register_secret(&credential.id_token);
            crate::sanitize::register_secret(&document);
            return Ok(document);
        }

        // Copilot: prefer DB-stored device flow token (works for token
        // exchange), then fall back to env var -> IDE discovery.
        if provider_id == "copilot" {
            // DB first - device flow tokens stored here work for copilot_internal/v2/token
            if let Ok(Some(key)) = self.storage_op(|s| s.get_provider_auth("copilot")).await
                && !key.is_empty()
            {
                return Ok(key);
            }
            if let Some(token) = crate::provider::copilot::resolve_copilot_github_token(None) {
                crate::sanitize::register_secret(&token);
                return Ok(token);
            }
            bail!(
                "No GitHub token found for Copilot. Use /provider to configure, \
                 or set the GITHUB_COPILOT_TOKEN environment variable."
            );
        }

        // Azure Foundry: also check azure_resource_last_selection for key config
        if provider_id == "azure_foundry" || provider_id == "azure_resource" {
            if let Ok(Some(last)) = self
                .storage_op(|s| s.get_setting("azure_resource_last_selection"))
                .await
            {
                if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&last) {
                    // Direct api_key takes precedence
                    if let Some(key) = parsed.get("api_key").and_then(|v| v.as_str()) {
                        if !key.is_empty() {
                            return Ok(key.to_string());
                        }
                    }
                    // Fall back to api_key_env
                    if let Some(env_var) = parsed.get("api_key_env").and_then(|v| v.as_str()) {
                        if let Some(key) =
                            codemason_config::credential_env::read_credential_env(env_var)
                        {
                            return Ok(key);
                        }
                    }
                }
            }
        }
        // Environment resolution goes through the single provider->env-key
        // resolver (audit T-403) so the variable set, precedence, and
        // blank/trim policy live in one place across the agent, router, and
        // research paths.
        if let Some(key) = crate::provider::env_key::provider_env_key(provider_id) {
            return Ok(key);
        }

        // Check the database for a stored API key
        {
            let pid = provider_id.to_string();
            if let Ok(Some(key)) = self.storage_op(move |s| s.get_provider_auth(&pid)).await
                && !key.is_empty()
            {
                return Ok(key);
            }
        }

        bail!(
            "No API key found for provider '{provider_id}'. Set the appropriate environment variable \
             or run `codemason auth {provider_id} <key>` to store one."
        )
    }
}

/// A warm LLM client in [`SessionProcessor::llm_client_cache`], with
/// fingerprints of the credentials it was built with.
///
/// The cache is keyed by `provider/model`, so without these a client built
/// with an old API key or base URL was reused for the rest of the process
/// after the user changed either. The credential fingerprint comes from
/// [`codemason_llm::providers::bedrock_credentials::client_credential_fingerprint`],
/// which also covers the AWS credentials Bedrock resolves inside
/// `create_client`. Only hashes are kept, never a secret.
#[derive(Clone)]
pub struct CachedLlmClient {
    /// Fingerprint of the credentials the client was built with.
    key_hash: u64,
    /// Hash of the base URL the client was built with.
    base_url_hash: u64,
    /// The client.
    client: Arc<dyn crate::llm::LlmClient>,
}

impl CachedLlmClient {
    /// Wrap `client`, recording the credentials it was built with.
    ///
    /// # Arguments
    /// * `client` - the client `create_client` returned.
    /// * `credential_fingerprint` - `client_credential_fingerprint` of the
    ///   provider, API key and options it was built with.
    /// * `base_url` - the base URL it was built with, if any.
    #[must_use]
    pub fn new(
        client: Arc<dyn crate::llm::LlmClient>,
        credential_fingerprint: u64,
        base_url: Option<&str>,
    ) -> Self {
        Self {
            key_hash: credential_fingerprint,
            base_url_hash: credential_hash(&base_url),
            client,
        }
    }

    /// The client, when it was built with exactly these credentials and base
    /// URL.
    #[must_use]
    pub fn client_for(
        &self,
        credential_fingerprint: u64,
        base_url: Option<&str>,
    ) -> Option<Arc<dyn crate::llm::LlmClient>> {
        (self.client_for_key(credential_fingerprint).is_some()
            && self.base_url_hash == credential_hash(&base_url))
        .then(|| Arc::clone(&self.client))
    }

    /// The client, when it was built with these credentials (any base URL).
    /// For a caller that does not resolve the base URL itself, such as the
    /// security analyzer borrowing the main turn's warm client.
    #[must_use]
    pub fn client_for_key(
        &self,
        credential_fingerprint: u64,
    ) -> Option<Arc<dyn crate::llm::LlmClient>> {
        (self.key_hash == credential_fingerprint).then(|| Arc::clone(&self.client))
    }
}

impl std::fmt::Debug for CachedLlmClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The hashes are not printed: they would let a reader test guesses
        // against the key.
        f.debug_struct("CachedLlmClient").finish_non_exhaustive()
    }
}

/// In-process hash of one credential value for [`CachedLlmClient`].
fn credential_hash<T: std::hash::Hash + ?Sized>(value: &T) -> u64 {
    use std::hash::Hasher as _;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// M-007: shared tool-result display preview - trim, truncate to `max_chars`
/// characters on a char boundary, and append `...` when truncated.
///
/// Delegates to [`codemason_types::strutil::truncate_chars`] after trimming, so the
/// char-boundary logic lives in one place.
pub(crate) fn truncate_preview(s: &str, max_chars: usize) -> String {
    codemason_types::strutil::truncate_chars(s.trim(), max_chars)
}

/// The longest wait for one goal check of a loop.
const GOAL_CHECK_TIMEOUT: Duration = Duration::from_secs(120);

/// What the goal check of a loop decided.
enum GoalGate {
    /// The goal is reached, with what the check said if one ran.
    Reached(Option<String>),
    /// It is not; the step ends like this.
    Exit(StepExit),
}

/// How a phase of an agent-loop step tells
/// [`SessionProcessor::process_user_message`] to leave the step early.
///
/// Carried in `std::ops::ControlFlow::Break` by the step phases; a phase that
/// returns `ControlFlow::Continue` lets the step run on.
enum StepExit {
    /// Start the next iteration of the agent loop (`continue`).
    Continue,
    /// Leave the agent loop and finish the turn (`break`).
    Break,
    /// Return this result from the turn immediately (`return`).
    Return(Result<Message>),
}

/// What a turn costs. It is stored once: when the turn publishes it, or else when this
/// is dropped, as a turn that ran out of time or ended with an error was paid for too.
struct TurnCost {
    prices: crate::cost::PriceTable,
    bus: Arc<EventBus>,
    sessions: Arc<SessionManager>,
    session_id: String,
    model_id: String,
    is_free: bool,
    /// Input and output tokens of the agent's own requests.
    accum: Arc<Mutex<(u64, u64)>>,
    /// The requests of a loop's checks.
    check_usage: Arc<Mutex<Vec<UsageRecord>>>,
    start: std::time::Instant,
    is_stored: AtomicBool,
}

impl TurnCost {
    /// Every request of the turn so far.
    fn usage(&self) -> Vec<UsageRecord> {
        let (input_tokens, output_tokens) = *self
            .accum
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut usage = self
            .check_usage
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        usage.push(UsageRecord {
            model_id: self.model_id.clone(),
            input_tokens,
            output_tokens,
        });
        usage
    }

    /// Persists the summary so it can be attached to an explicit `--include-cost`
    /// session export (FR-018). Stored separately from the transcript so the default
    /// export never leaks cost.
    fn store(&self, duration_ms: u64) -> crate::cost::RunCostSummary {
        self.is_stored.store(true, Ordering::Relaxed);
        let summary = compute_run_cost(self.usage(), &self.prices);
        let row = crate::storage::RunCostSummaryRow {
            id: Uuid::new_v4().to_string(),
            session_id: self.session_id.clone(),
            model_id: self.model_id.clone(),
            input_tokens: summary.total_input_tokens,
            output_tokens: summary.total_output_tokens,
            total_cost_usd: summary.total_cost_usd,
            duration_ms,
            created_at: chrono::Utc::now().to_rfc3339(),
        };
        let unpriced = summary.unpriced.clone();
        let unpriced = unpriced.filter(|model| !(self.is_free && *model == self.model_id));
        self.sessions.write_cost(row, unpriced);
        summary
    }

    /// Stores the cost and publishes this run's `Event::RunCostSummary` (T-012).
    fn publish(&self, duration_ms: u64) {
        let summary = self.store(duration_ms);
        self.bus.publish(Event::RunCostSummary {
            session_id: self.session_id.clone(),
            model_id: self.model_id.clone(),
            input_tokens: summary.total_input_tokens,
            output_tokens: summary.total_output_tokens,
            total_cost_usd: summary.total_cost_usd,
            duration_ms,
        });
    }
}

impl Drop for TurnCost {
    fn drop(&mut self) {
        let is_unused = || {
            let usage = self.usage();
            usage
                .iter()
                .all(|it| it.input_tokens + it.output_tokens == 0)
        };
        // Storing needs the runtime, which is gone when the process ends.
        if self.is_stored.load(Ordering::Relaxed)
            || is_unused()
            || tokio::runtime::Handle::try_current().is_err()
        {
            return;
        }
        let duration_ms = u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.store(duration_ms);
    }
}

/// The borrowed inputs a turn hands to
/// [`SessionProcessor::prepare_turn_loop`] once its client is prepared.
struct TurnScope<'a> {
    /// The session the turn belongs to.
    session_id: &'a str,
    /// The same session id as a shared string, for events that take one.
    session_id_arc: &'a Arc<str>,
    /// The agent running the turn.
    agent: &'a AgentInfo,
    /// The turn's prepared client, config, working dir and team context.
    turn: &'a crate::session::loop_steps::TurnClient,
    /// The user's cancel flag for this turn.
    cancel_flag: &'a AtomicBool,
    /// The activity-log run id linking every event of this turn.
    run_id: codemason_types::id::RunId,
    /// The id of the user message that opened the turn.
    turn_user_msg_id: String,
    /// Publishes the turn's `Event::RunCostSummary` for a run duration.
    publish_run_cost_summary: &'a (dyn Fn(u64) + Sync),
    /// What the goal checks of the turn used, for that summary.
    check_usage: &'a Mutex<Vec<UsageRecord>>,
}

/// The read-only context every phase of the agent loop consults; built once
/// per turn by [`SessionProcessor::prepare_turn_loop`].
struct TurnEnv<'a> {
    /// The session the turn belongs to.
    session_id: &'a str,
    /// The same session id as a shared string, for events that take one.
    session_id_arc: &'a Arc<str>,
    /// The agent running the turn.
    agent: &'a AgentInfo,
    /// The turn's prepared client, config, working dir and team context.
    turn: &'a crate::session::loop_steps::TurnClient,
    /// The user's cancel flag for this turn.
    cancel_flag: &'a AtomicBool,
    /// T-011 (FR-016): the session loop's human-interrupt flag, when a loop
    /// is active.
    loop_interrupt_flag: Option<Arc<AtomicBool>>,
    /// The activity-log run id linking every event of this turn.
    run_id: codemason_types::id::RunId,
    /// The id of the user message that opened the turn.
    turn_user_msg_id: String,
    /// Publishes the turn's `Event::RunCostSummary` for a run duration.
    publish_run_cost_summary: &'a (dyn Fn(u64) + Sync),
    /// What the goal checks of the turn used, for that summary.
    check_usage: &'a Mutex<Vec<UsageRecord>>,
    /// The turn's system prompt with every advertised tool (the surface each
    /// step's fit renders from).
    system_prompt: Arc<str>,
    /// The collected prompt inputs, rendered per drop set without repeating
    /// the file-tree, skill, memory, initiative, spec or `git` reads.
    turn_prompt: crate::session::loop_steps::TurnPrompt,
    /// The model's context window, resolved with the chat history.
    context_window: usize,
    /// The agent's step limit for this turn.
    max_steps: usize,
    /// The tool definitions the turn started from (the wire list before the
    /// per-step fit narrows it).
    tool_definitions: Arc<Vec<ToolDefinition>>,
    /// The filters the turn applied to the outbound array, kept so a step can
    /// re-resolve the session's adopted set after a mid-turn `load_tools`
    /// append (spec `metatoolspec` FR-004, FR-007).
    tool_filters: TurnToolFilters,
    /// The id of the assistant placeholder message this turn fills in.
    assistant_msg_id: String,
    /// When the agent loop started.
    total_start: Instant,
}

impl TurnEnv<'_> {
    /// Counts the input and output `tokens` of a goal check for the cost summary,
    /// at the price of the model that was asked.
    fn record_check_usage(&self, tokens: (u64, u64)) {
        let judge = self.turn.session_config.r#loop.judge_model.as_ref();
        let turn_model = &self.turn.model_ref.model_id;
        let usage = UsageRecord {
            model_id: judge.map_or(turn_model, |model| &model.model_id).clone(),
            input_tokens: tokens.0,
            output_tokens: tokens.1,
        };
        let mut checks = self
            .check_usage
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        checks.push(usage);
    }

    /// Waits until the user has asked this turn to stop.
    async fn interrupted(&self) {
        while !self.interrupt_requested() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Whether the user has asked this turn to stop: the cancel flag, or the
    /// loop's human-interrupt flag when a loop is active.
    ///
    /// # Returns
    ///
    /// `true` when either flag is raised.
    fn interrupt_requested(&self) -> bool {
        self.cancel_flag.load(Ordering::Relaxed)
            || self
                .loop_interrupt_flag
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::Relaxed))
    }
}

/// The filters `turn_tool_definitions` applies to the outbound tool array
/// (spec `metatoolspec` FR-004, FR-007).
///
/// Kept on the turn so each step can re-resolve the session's adopted set with
/// the very same predicates after a mid-turn `load_tools` append, without
/// recomputing the agent allowlist, the loop tool set or the checkout's forge.
struct TurnToolFilters {
    /// The agent allowlist (`build_allowed_tool_set`; empty admits everything).
    allowed_set: std::collections::HashSet<String>,
    /// The active loop's tool set, when a restricted loop is running.
    loop_tool_set: Option<std::collections::HashSet<String>>,
    /// Whether this is a sub-agent run (interactive tools withheld).
    agent_is_subagent: bool,
    /// The hosting system of the session's checkout (the forge filter).
    forge: Option<crate::project::RemoteKind>,
    /// Where the session's tools run (the filter of the editor's tools).
    backend: codemason_config::ExecutionBackendKind,
    /// Whether the session may not look at the shared windows.
    desk_withheld: bool,
}

impl TurnToolFilters {
    /// Filter `definitions` with the turn's filters, in order: the agent
    /// allowlist, the active loop's tool set, the sub-agent interactive block,
    /// then the forge filter and those of the workflow editor's tools and `desk_look`.
    ///
    /// This is the one place the outbound array's filters are applied to an
    /// adopted-set resolution - the turn's first array and each step's
    /// refreshed array both go through it.
    fn apply(
        &self,
        definitions: Arc<Vec<ToolDefinition>>,
        alias_table: &AliasTable,
    ) -> Arc<Vec<ToolDefinition>> {
        let admitted: Vec<ToolDefinition> = definitions
            .iter()
            .filter(|definition| {
                crate::tool::session_may_advertise(
                    &definition.name,
                    &self.allowed_set,
                    self.loop_tool_set.as_ref(),
                    self.agent_is_subagent,
                )
            })
            .cloned()
            .collect();
        let admitted = crate::tool::filter_forge_tools(Arc::new(admitted), self.forge, alias_table);
        let admitted = crate::tool::filter_editor_tools(admitted, self.backend, alias_table);
        crate::tool::filter_desk_tool(admitted, self.desk_withheld, alias_table)
    }
}

/// The mutable state the agent loop threads through its steps.
struct TurnState {
    /// The per-turn chat history sent to the model.
    chat_messages: Arc<Vec<ChatMessage>>,
    /// The provider's most recent `input_tokens` report.
    last_reported_input_tokens: u64,
    /// The system prompt this step sends (the base prompt when the fit dropped
    /// no MCP definitions).
    system_prompt: Arc<str>,
    /// The tool definitions this step sends (the turn's wire list narrowed by
    /// the fit).
    tool_definitions: Arc<Vec<ToolDefinition>>,
    /// The write-capable subset of `tool_definitions`.
    write_capable_tools: Arc<std::collections::HashSet<String>>,
    /// The MCP definitions the fit dropped for the current step, so the prompt
    /// is re-rendered and the drop notice published only when this set changes.
    dropped_tools: std::collections::HashSet<String>,
    /// Whether the "request does not fit" notice has been published for the
    /// current over-budget run, so it is announced once and not every step.
    unfittable_notified: bool,
    /// Whether compaction ran this turn (compression hysteresis).
    compressed_this_turn: bool,
    /// The parts of the assistant message this turn builds.
    assistant_parts: Arc<Vec<MessagePart>>,
    /// Set when a tool result requested an agent switch or restore.
    agent_switch_requested: bool,
    /// Set when a tool result signalled the agent completed.
    agent_complete_requested: bool,
    /// Set when a tool call stalls past `TOOL_WATCHDOG_TIMEOUT`; the run is
    /// terminated after the tool phase.
    watchdog_timed_out: bool,
    /// Set to true after injecting the sub-agent summary nudge so we only
    /// nudge once per run. See [`SUBAGENT_SUMMARY_NUDGE`].
    subagent_summary_nudged: bool,
    /// Count of stall nudges fed to a primary agent this turn. See
    /// [`crate::session::stall_guard`].
    stall_nudges: u32,
    /// Count of stall nudges fed since the last step whose tools ran. Reset by
    /// real work, so a long turn gets a fresh streak instead of spending one
    /// per-turn budget on its first two stalls. See
    /// [`crate::session::stall_guard`].
    consecutive_stall_nudges: u32,
    /// Tool steps of this turn since the last drift check was started. See
    /// [`crate::drift`].
    drift_steps: u32,
    /// M-008 (amended): count of assistant parts at the last interim save.
    /// Parts are only ever pushed or popped (stream deltas, per-call
    /// tool-call appends, the sub-agent narration nudge) - never mutated in
    /// place - so the count alone is a sufficient save gate. Tool-call
    /// parts are included so the child session's SQLite row stays in step
    /// with the run and the TUI output-view overlay can render steps live.
    last_interim_parts_count: Option<usize>,
    /// `/undo`: the pre-turn workspace snapshot is taken once, before the
    /// turn's first tool call.
    turn_snapshot_taken: bool,
    /// Total time spent waiting on the model this turn.
    cumulative_model_wait_ms: u64,
    /// Whether auto-compaction already ran (and is disarmed) this turn.
    compaction_attempted_this_turn: bool,
    /// Whether the history was compacted this turn because a reply ended in a
    /// full context window.
    full_window_compacted: bool,
    /// Finish reason observed by the inner loop for the most recent
    /// assistant message this turn. Used at finalise time to publish
    /// a visible notice for interactive sessions when the provider
    /// silently truncated the reply.
    last_finish_reason: Option<FinishReason>,
    /// Whether the turn ended because it had taken all the steps it may take.
    step_limit_reached: bool,
    /// The assistant turn's content parts for the current step.
    assistant_content_parts: Vec<ContentPart>,
    /// The tool-result parts for the current step.
    tool_result_parts: Vec<ContentPart>,
    /// Scratch buffer for injected background results.
    bg_parts: Vec<ContentPart>,
    /// T-008: the working copy of the goal-driven loop's tracker, when one is
    /// active.
    loop_tracker: Option<crate::session::loop_state::LoopTracker>,
    /// T-011 (FR-016): set when a safe-point interrupt check fired - the
    /// post-loop handler persists the partial turn and ends it normally.
    loop_interrupted: bool,
    /// FR-033: Stop-hook continuations fed back to the model this turn.
    stop_continuations: u32,
    /// PERF-036: the memoised per-step request-token estimator.
    token_tracker: crate::compaction::estimator::RequestTokenTracker,
    /// Local estimate of the request whose `input_tokens` the provider last
    /// reported. The pre-send check adds the growth since then to the
    /// (otherwise one-request-stale) provider count. `None` at turn start
    /// and after compaction replaces the history.
    reported_anchor_estimate: Option<usize>,
    /// Threshold a successful, history-reducing pre-send compaction must be
    /// confirmed under (by the next provider report) before auto-compaction
    /// re-arms within this turn.
    rearm_below_threshold: Option<usize>,
}

/// The tool dispatch phase of one agent-loop step, and the types that
/// describe a step's per-call outcomes.
///
/// Kept in its own module so the step's outcome aliases stay private to the
/// phase that uses them.
mod tool_phase {
    use std::ops::ControlFlow;
    use std::sync::Arc;

    use serde_json::Value;
    use tracing::warn;

    use super::{
        ChatContent, ChatMessage, ContentPart, Event, MessagePart, PendingToolCall,
        SessionProcessor, StepExit, TOOL_QUESTION_WINDOW, TOOL_WATCHDOG_TIMEOUT, ToolCallState,
        ToolCallStatus, ToolContext, ToolDispatchContext, ToolDispatchPipeline, ToolTaskError,
        TurnEnv, TurnState, WatchdogIdentity, canonical_dispatch_name, resolve_tool_call,
        result_is_appendable, run_under_tool_watchdog, tool_result_content_for_llm,
        truncate_preview, watchdog_timeout_msg,
    };

    // FR-012: one dispatched call's outcome in the concurrent arm,
    // carrying the position the call had in the provider's step so
    // the batch is applied in that order whichever arm produced it.
    type ToolStepResult = (
        ToolExecutionResult,
        Option<WatchdogIdentity>,
        Option<String>,
        usize,
    );
    // A step's outcome as the concurrent arm holds it: either the
    // outcome a *run* will produce (a future) or an outcome the
    // prepare loop already decided and that is emitted in its own
    // position by the drain below (a refused call). Both are kept in
    // one list, so a refused call's record lands exactly where the
    // provider put the call instead of ahead of every sibling.
    type StepOutcomeSlot =
        std::pin::Pin<Box<dyn std::future::Future<Output = ToolStepResult> + Send>>;
    type PendingStepCall = Result<StepOutcomeSlot, Box<ToolStepResult>>;
    type ToolExecutionResult = Result<
        (
            PendingToolCall,
            Value,
            ToolCallStatus,
            Option<Value>,
            Option<String>,
            u64,
            String,
            Option<Value>,
            Vec<String>,
        ),
        ToolTaskError,
    >;

    impl SessionProcessor {
        /// Run the tool dispatch phase of one step: canonicalise the step's tool
        /// calls, apply the parallel gate, prepare and dispatch every call through
        /// the one pipeline (sequentially or concurrently), apply the outcomes in
        /// the provider's order, then publish the step's batch, classify its
        /// failures, update spec tasks and append the step to the chat history.
        ///
        /// # Arguments
        ///
        /// * `env` - the turn's read-only context.
        /// * `state` - the turn's mutable loop state.
        /// * `step` - the 1-based number of the current step.
        /// * `llm_result` - the step's LLM result; its buffers are moved into the
        ///   assistant message and its tool calls are canonicalised in place.
        ///
        /// # Returns
        ///
        /// `ControlFlow::Continue(())` when the loop proceeds to the background
        /// injection; `ControlFlow::Break(StepExit::Break)` when an agent switch,
        /// an agent completion, a watchdog abort or a step-failure classification
        /// ends the loop; `ControlFlow::Break(StepExit::Return(Err(..)))` when the
        /// loop's pre-write workspace capture failed.
        pub(super) async fn run_tool_phase(
            &self,
            env: &TurnEnv<'_>,
            state: &mut TurnState,
            step: usize,
            llm_result: &mut crate::session::loop_steps::LlmStepResult,
        ) -> ControlFlow<StepExit> {
            let session_id = env.session_id;
            let agent = env.agent;
            let turn = env.turn;
            // P-17: clear the reused per-step buffers (cheap - the
            // allocations from the previous step are retained).
            state.assistant_content_parts.clear();
            state.tool_result_parts.clear();
            // FR-011 (T-018): the signed reasoning block is pushed FIRST, so
            // it precedes both the text and the tool-use blocks of the
            // assistant turn that answers it. Anthropic requires the
            // thinking that decided a call to arrive before the call, which
            // is why this push is above the text push rather than beside the
            // tool-use push below.
            //
            // This is the *within-turn* half of the replay, and it is the
            // half a history converter cannot provide: the next request of
            // this turn is built from `chat_messages`, and this message is
            // what gets appended to it at the end of the phase. A block
            // recorded only in `assistant_parts` would reach the provider on
            // next turn's rebuilt history, i.e. after the echoing turn - too
            // late for the provider that requires it.
            //
            // The part is pushed unconditionally, with no profile check: the
            // omission for a profile declaring `echo_reasoning == false` is
            // the encoder's decision (FR-011, and
            // `tests/test_tool_input_error.rs` refuses a converter that
            // re-implements it here).
            if !llm_result.reasoning_buffer.is_empty() {
                let text = std::mem::take(&mut llm_result.reasoning_buffer);
                let signature = llm_result.reasoning_signature.take();
                state
                    .assistant_content_parts
                    .push(ContentPart::Reasoning { text, signature });
            }
            // P-18: move `text_buffer` into the `ContentPart::Text` rather
            // than cloning it. The buffer is not referenced after this
            // point (the response-preview and no-tool-nudge paths ran
            // earlier and already consumed whatever they needed).
            if !llm_result.text_buffer.is_empty() {
                let text = std::mem::take(&mut llm_result.text_buffer);
                state
                    .assistant_content_parts
                    .push(ContentPart::Text { text });
            }
            let parallel_tool_calls = turn.session_config.experimental.parallel_tool_calls;
            // FR-010 (T-015): a provider whose wire contract declares
            // `supports_parallel == false` cannot carry a parallel step, so
            // the user's `experimental.parallel_tool_calls` opt-in is
            // demoted here - once per step, before any call is prepared -
            // and every call below runs through the sequential arm. That
            // arm is the same ordered pipeline with the same recorded
            // order (FR-012), so forcing it changes the concurrency of a
            // step and never the history it produces.
            //
            // The gate is a demotion only: it never turns concurrency on,
            // and a provider that does support parallel calls is not
            // touched. It is read per step rather than cached per turn
            // because the lookup is a scan of fifteen rows, and a step
            // never spans two providers.
            //
            // The router is the one id whose contract is not settled here:
            // `RouterClient` forwards the canonical request to whichever
            // downstream provider its classification picked, so the row
            // `profile_for("router")` returns describes the canonical
            // encoding and not the effective contract. A downstream
            // provider that declares `supports_parallel == false` cannot be
            // honoured through this gate (the selection is made inside
            // `chat`, after this decision), which is a recorded gap in the
            // task doc rather than a silently wrong answer.
            let mut parallel_tool_calls = parallel_tool_calls;
            if parallel_tool_calls
                && crate::provider::wire::profile_table::profile_for(&turn.model_ref.provider_id)
                    .is_none_or(|profile| !profile.supports_parallel)
            {
                parallel_tool_calls = false;
                tracing::info!(
                    provider = %turn.model_ref.provider_id,
                    reason = "the provider's wire profile declares \
                              supports_parallel == false, so the step's tool \
                              calls run sequentially (FR-010)",
                    "parallel tool dispatch demoted to sequential"
                );
            }
            // One entry per call of this step, in the provider's order.
            let mut futures: Vec<PendingStepCall> = Vec::new();
            // P-8/P-9: build a single `ToolContext` for this step and clone
            // it per tool call. `active_spec` is read once here (P-9) so
            // the async lock is acquired at most once per step instead of
            // once per tool call.
            let active_spec_id = self.active_spec.read().await.clone();
            let allowed_roots = turn
                .session_config
                .dirs
                .allowed_roots
                .iter()
                .map(std::path::PathBuf::from)
                .collect();
            // FR-015: resolve a provider spelling onto the codemason tool BEFORE
            // the unknown-tool check, and rewrite the pending call so every
            // later stage - the loop restriction, `LOOP_WRITE_TOOLS`, the
            // destructive-action classifier, the hooks, the permission
            // layer, the repeat guard, the telemetry key and the history
            // record - sees one canonical name, and the provider spelling
            // never reaches the persisted form (FR-001).
            //
            // This sits at the top of the tool phase rather than above it so
            // the per-call decision below reads the name it dispatches: a
            // step with no tool calls never builds a table, and a call is
            // canonicalised exactly when it is about to be resolved (FR-012's
            // "before any guard").
            //
            // A registered name always wins (the resolver checks the
            // registry first), and a spelling the table cannot resolve - or
            // whose target this build does not register - is left untouched,
            // so it reaches the unknown-tool refusal naming the spelling the
            // client actually sent. With `tools.aliases` absent this loop is
            // a no-op over an empty table (FR-015's "behaviour shall be
            // unchanged").
            for tc in &mut llm_result.tool_calls {
                // Two spellings resolve onto a registered tool, in this
                // order: the declarative alias table (FR-015), then the
                // registry's own unique ASCII-case-insensitive match - so
                // `CALCULATOR` for `calculator`, or `bash` for `Bash`,
                // reaches the tool instead of being refused as unknown. The
                // exact spelling still wins both lookups, and a name neither
                // resolves is left untouched so it reaches the unknown-tool
                // refusal naming the spelling the client actually sent.
                let canonical = crate::tool::alias_table::resolve_inbound_tool_name(
                    &turn.tool_registry,
                    &turn.alias_table,
                    &tc.name,
                )
                .or_else(|| canonical_dispatch_name(&turn.tool_registry, &tc.name));
                let Some(canonical) = canonical else {
                    continue;
                };
                tracing::info!(
                    spelling = %tc.name,
                    tool = %canonical,
                    "alias spelling resolved to a codemason tool name (FR-015)"
                );
                tc.name = canonical;
            }
            // Teams outside the TUI (`run`, `serve`, ACP): bind the team
            // runtime for the team this session leads before any team
            // tool runs, so `team_spawn` has a manager to spawn with. The
            // context is re-read for a step that calls a team tool, so a team
            // created earlier in this same turn is seen.
            let step_team_context = self.step_team_context(
                turn.team_context.as_ref(),
                session_id,
                &turn.working_dir,
                llm_result.tool_calls.iter().map(|tc| tc.name.as_str()),
            );
            self.ensure_team_manager(
                step_team_context.as_deref(),
                &turn.working_dir,
                &turn.model_ref,
            );
            let base_tool_ctx = ToolContext {
                session_id: session_id.to_string(),
                working_dir: turn.working_dir.clone(),
                event_bus: self.event_bus.clone(),
                storage: Some(self.session_manager.storage().clone()),
                agent_manager: self.agent_manager.get().cloned(),
                active_model: Some(turn.model_ref.clone()),
                provider_registry: Some(Arc::clone(&self.provider_registry)),
                team_context: step_team_context.clone(),
                team_manager: step_team_context
                    .as_deref()
                    .and_then(|tc| self.team_manager_in(&tc.team_name, &turn.working_dir))
                    .map(|tm| tm as Arc<dyn crate::tool::TeamManagerInterface>),
                code_index: self.code_index_for(&turn.working_dir),
                bg_service: self.bg_service.get().cloned(),
                spec_manager: self.spec_manager.get().cloned(),
                active_spec_id: active_spec_id.clone(),
                config: Some(std::sync::Arc::clone(&turn.session_config)),
                allowed_roots,
                cached_team_dir: Arc::new(std::sync::Mutex::new(None)),
                agent_role: agent.role,
                user_input_pending: self
                    .agent_manager
                    .get()
                    .and_then(|m| m.inbox_notify(session_id)),
                // SEC-codemason-team-001: blueprint seed files must run through
                // the same permission decision as ordinary tool calls.
                permission_checker: Some(self.checker_under(turn.job_rules.as_ref())),
                read_timestamps: self.read_timestamps.clone(),
                canonical_cache: Arc::new(codemason_tools_core::CanonicalPathCache::new()),
                tool_registry: turn.tool_registry.clone(),
            };
            let agent_deny_rules = base_tool_ctx.config.as_deref().and_then(|config| {
                crate::session::permissions::AgentRules::for_agent(
                    config,
                    agent,
                    &base_tool_ctx.working_dir,
                )
                .map(Arc::new)
            });
            turn.tool_registry
                .adopted_sets()
                .set_agent_rules(session_id, agent_deny_rules.clone());
            // P-15: collect one `ToolCallBatchEntry` per tool call so a
            // single `Event::ToolCallBatch` can be published at the end of
            // the step, giving consumers an atomic view of all tool calls.
            // The per-call events are still published inside the spawned
            // task as a fallback (PERFPLAN Milestone D risk note).
            let mut batch_entries: Vec<codemason_types::event::ToolCallBatchEntry> = Vec::new();
            // T-007 (FR-011): set when a tool task panicked or failed to
            // join - an unrecoverable failure that terminates an active
            // loop after the tool phase. Panics discovered OUTSIDE the
            // result handler are staged here first: the closure captures
            // `tool_panic` mutably, so direct writes elsewhere are
            // rejected by the borrow checker.
            let mut tool_panic: Option<String> = None;
            let mut staged_tool_panic: Option<String> = None;
            // FR-013: the step's view of the unresolved-approval tracker.
            //
            // Read through a free function rather than captured by the
            // handler: the handler already borrows three step-local buffers
            // mutably, so it must stay a borrowing closure, and a captured
            // tracker would make it a `move` closure that takes those
            // buffers with it. Passing the tracker per call keeps the one
            // shared state - not a copy of it - on the FR-013 guard.
            let step_pending_verdicts = self.pending_verdicts.clone();
            // Scope the result handler: it holds mutable borrows of the step's
            // buffers, which the post-dispatch bookkeeping below reads once the
            // handler and the dispatch that feeds it are done.
            {
                let TurnState {
                    assistant_parts,
                    tool_result_parts,
                    assistant_content_parts,
                    agent_switch_requested,
                    agent_complete_requested,
                    watchdog_timed_out,
                    turn_snapshot_taken,
                    write_capable_tools,
                    loop_tracker,
                    ..
                } = &mut *state;
                let mut handle_tool_execution_result = |result: ToolExecutionResult| {
                    match result {
                        Ok((
                            tc,
                            input,
                            status,
                            output_value,
                            error,
                            duration_ms,
                            result_content,
                            tool_metadata,
                            additional_contexts,
                        )) => {
                            let success = status == ToolCallStatus::Completed;
                            // FR-013 (T-016): a result is appended only for a
                            // call whose permission verdict has resolved - so no
                            // history append can run while a permission verdict
                            // is unresolved. The record is still written, so the
                            // conversation carries the `tool_use` the provider
                            // listed and no model call is left orphaned, but it
                            // carries no output and no error: an unapproved
                            // call's outcome must never reach the model as if it
                            // had run. The guard reads a state the permission
                            // stage settled on every exit path, so reaching it
                            // means a verdict did not resolve - a wedged wait, an
                            // aborted task - and it is logged rather than passed
                            // over.
                            let verdict_resolved =
                                result_is_appendable(&step_pending_verdicts, session_id, &tc.id);
                            if !verdict_resolved {
                                tracing::warn!(
                                    session_id = %session_id,
                                    call_id = %tc.id,
                                    tool = %tc.name,
                                    "tool result withheld: the call's permission verdict \
                                     has not resolved (FR-013)"
                                );
                            }
                            std::sync::Arc::make_mut(assistant_parts).push(MessagePart::ToolCall {
                                tool: tc.name.clone(),
                                call_id: tc.id.clone(),
                                state: Box::new(ToolCallState {
                                    status: if verdict_resolved {
                                        status
                                    } else {
                                        ToolCallStatus::Pending
                                    },
                                    input,
                                    output: if verdict_resolved { output_value } else { None },
                                    error: if verdict_resolved {
                                        error.clone()
                                    } else {
                                        None
                                    },
                                    duration_ms: Some(duration_ms),
                                }),
                            });
                            // The result content: nothing for an unresolved
                            // verdict (FR-013), the rendered result otherwise.
                            if verdict_resolved {
                                tool_result_parts.push(ContentPart::ToolResult {
                                    tool_use_id: tc.id.clone(),
                                    content: tool_result_content_for_llm(
                                        &tc.name,
                                        &result_content,
                                        tool_metadata.as_ref(),
                                    ),
                                    // FR-014/T-017: from the recorded status.
                                    is_error: status.is_error(),
                                });
                            }
                            // FR-033: a PostToolUse hook (for example a Claude
                            // security-guidance pattern check) may return
                            // `hookSpecificOutput.additionalContext`; fold it
                            // into this tool's result so the model sees the
                            // guidance on the next iteration.
                            for guidance in additional_contexts {
                                tool_result_parts.push(ContentPart::Text {
                                    text: format!("[{} hook guidance]\n{guidance}", tc.name),
                                });
                            }
                            // P-15: capture the per-call summary for the batch
                            // event. Reuse the already-computed line count and
                            // preview from the spawned task where available;
                            // fall back to computing them here for the batch.
                            let content_line_count = tool_metadata
                                .as_ref()
                                .and_then(|m| m.get("lines"))
                                .and_then(serde_json::Value::as_u64)
                                .map_or_else(|| result_content.lines().count(), |n| n as usize);
                            // M-007: the batch event carries a truncated display
                            // preview too (the full content is preserved in
                            // `assistant_parts` and the activity log).
                            const BATCH_PREVIEW_CHARS: usize = 2000;
                            let batch_content =
                                truncate_preview(&result_content, BATCH_PREVIEW_CHARS);
                            batch_entries.push(codemason_types::event::ToolCallBatchEntry {
                                call_id: tc.id.clone(),
                                tool: tc.name.clone(),
                                args: tc.args_json.clone(),
                                error: error.clone(),
                                duration_ms,
                                content: batch_content,
                                content_line_count,
                                metadata: tool_metadata.clone(),
                                success,
                            });
                            if let Some(meta) = tool_metadata.as_ref() {
                                if meta.get("agent_switch").is_some()
                                    || meta.get("agent_restore").is_some()
                                {
                                    *agent_switch_requested = true;
                                    return true;
                                }
                                if meta.get("agent_complete").is_some() {
                                    *agent_complete_requested = true;
                                    return true;
                                }
                            }
                            false
                        }
                        Err(e) => {
                            warn!(error = %e, "Tool execution task panicked");
                            tool_panic = Some(e.to_string());
                            false
                        }
                    }
                };

                for (dispatch_order, tc) in llm_result.tool_calls.iter().enumerate() {
                    // C4: an interrupt raised mid-phase stops further
                    // dispatch. Not-yet-started calls have no `ToolUse`
                    // record in the assistant parts, so breaking here keeps
                    // the conversation history consistent (no orphaned
                    // tool_use); in-flight tasks complete under the
                    // watchdog as before.
                    if env.interrupt_requested() {
                        tracing::info!(
                            session_id = %session_id,
                            "interrupt during tool phase; skipping remaining tool calls"
                        );
                        break;
                    }
                    // Stages 1-3 of the one ordered pipeline (FR-012): decode
                    // the accumulated argument text once (FR-007), resolve the
                    // tool, then validate against its declared schema (FR-008,
                    // FR-009, FR-021). A malformed args JSON used to be silently
                    // coerced to `{}` (six parse sites), so the tool executed
                    // with empty arguments and the model only saw a misleading
                    // "missing parameter X" error; and an unregistered name used
                    // to be answered by a second, ad-hoc error. Both are now
                    // `ToolInputError` values built by the pipeline, so the
                    // sentence, the record status and the `is_error` flag are one
                    // derivation and a call can be measured against the tool it
                    // will not run.
                    let mut resolved = resolve_tool_call(&turn.tool_registry, tc);
                    // FR-020: a tool the deferred catalogue holds but the session
                    // has not loaded is refused here, naming its bundle and the
                    // `load_tools` call that would make it callable. The adopted
                    // set and the advertised array are unchanged.
                    if resolved.tool.is_ok()
                        && let Some(deferred) = crate::tool::lazy_load::deferred_tool_call(
                            &turn.tool_registry,
                            session_id,
                            &tc.name,
                        )
                    {
                        resolved.tool = Err(
                            crate::session::tool_input_error::ToolInputError::deferred_tool(
                                &deferred.tool,
                                &deferred.bundle,
                            ),
                        );
                    }
                    // The decoded, schema-validated arguments. A refused call
                    // keeps them in its record so the TUI can render what the
                    // model sent; it is `Value::Null` only when the payload would
                    // not decode at all.
                    let input: Value = resolved.input.clone();
                    // The tool use is recorded before the refusal check: a
                    // refused call still gets a `ToolResult` below, and a
                    // result whose `tool_use_id` has no matching tool use in
                    // the same request is rejected by the provider (400).
                    // Its input is normalised to an object for the same
                    // reason; the record below keeps the original value.
                    assistant_content_parts.push(ContentPart::ToolUse {
                        id: tc.id.clone(),
                        name: tc.name.clone(),
                        input: crate::session::history::provider_tool_input(&input),
                    });
                    if let Err(refusal) = &resolved.tool {
                        // A refusal is answered here, before the tool task is
                        // spawned, so no hook, permission check or backend call
                        // sees it. The outcome is built by the pipeline's refusal
                        // constructor: the loop states the content of a refusal
                        // nowhere, so its sentence, record status and `is_error`
                        // flag are one derivation (FR-008, FR-009, FR-021).
                        let synthetic = ToolDispatchPipeline::refusal(
                            &tc,
                            refusal,
                            input,
                            &self.event_bus,
                            session_id,
                        );
                        if parallel_tool_calls {
                            // A refused call still occupies its position: the
                            // record is emitted by the drain in the provider's
                            // order, so this step and the sequential one produce
                            // the same history (FR-012). Only the refusal's
                            // `ToolCallEnd` is published now, by the constructor
                            // above, so the UI closes the call out promptly.
                            futures.push(Err(Box::new((
                                Ok(synthetic),
                                None,
                                None,
                                dispatch_order,
                            ))));
                            continue;
                        }
                        if handle_tool_execution_result(Ok(synthetic)) {
                            break;
                        }
                        continue;
                    }
                    // Publish the fully-assembled tool arguments so the TUI can
                    // render the call summary regardless of provider-specific
                    // streaming quirks (some local providers omit ToolCallEnd
                    // stream events for the argument payload).
                    self.event_bus.publish(Event::ToolCallArgs {
                        session_id: session_id.to_string(),
                        call_id: tc.id.clone(),
                        tool: tc.name.clone(),
                        args: tc.args_json.clone(),
                    });
                    // Activity log: record the tool call.
                    let tc_id = tc.id.clone();
                    let tc_name = tc.name.clone();
                    let tc_args = tc.args_json.clone();
                    let run_id_for_tc = env.run_id.clone();
                    self.record_activity_event(move |log| {
                        log.record_tool_call(&run_id_for_tc, tc_id, tc_name, tc_args)
                            .map(Some)
                    })
                    .await;
                    // P-8/P-9: clone the per-step `ToolContext` rather than
                    // rebuilding it (and re-acquiring the `active_spec` async
                    // lock) for every tool call. `base_tool_ctx` is built once
                    // before the loop; the clone is cheap (Arc refcount bumps
                    // plus a `PathBuf`/`String` clone).
                    let tool_ctx = base_tool_ctx.clone();
                    let tc_clone = tc.clone();
                    // The pipeline's context borrows these rather than cloning
                    // them per stage: one `Arc` bump each, taken once per call.
                    let storage_clone = self.session_manager.storage().clone();
                    // T-015 (FR-006): resolve the analyzer client once per tool
                    // call, outside the spawned task (the resolve performs async
                    // config + provider I/O). `None` when the analyzer is
                    // disabled, so the task skips it entirely.
                    let security_analyzer = self
                        .security_analyzer_client(
                            &self.config_under(turn.job_rules.as_ref()),
                            &turn.model_ref,
                        )
                        .await;
                    // T-009 (FR-008/FR-009/FR-021/FR-022): the loop
                    // restriction guard runs inside the pipeline, before hooks
                    // and the permission checker, so a restricted loop
                    // cannot execute a call outside its tool set or scope.
                    let loop_spec = self.active_loop_specs.read().await.get(session_id).cloned();
                    // T-010 (FR-015): when the loop has destructive-action
                    // checkpoints enabled, `auto_approve` becomes `None` so
                    // `check_permission_with_prompt` forces the checkpoint
                    // prompt for destructive calls even under allow rules and
                    // in auto-approve mode (FR-024). Plain turns keep
                    // `Some(self.auto_approve)`.
                    let loop_checkpoint = loop_spec.as_ref().is_some_and(|spec| spec.checkpoints);
                    let auto_approve = if loop_checkpoint {
                        None
                    } else {
                        Some(self.auto_approve)
                    };
                    let checkpoint_timeout_secs = loop_spec
                        .as_ref()
                        .and_then(|spec| spec.checkpoint_timeout_secs)
                        .map_or_else(
                            || u64::from(self.load_config_cached().r#loop.checkpoint_timeout_secs),
                            u64::from,
                        );
                    // `/undo`: record the workspace as this turn found it, before
                    // its first tool call can change anything. Only a top-level
                    // run on the local backend is recorded; a failure costs the
                    // turn its file undo and nothing else.
                    if !*turn_snapshot_taken {
                        *turn_snapshot_taken = true;
                        if agent.mode != crate::agent::AgentMode::Subagent
                            && turn.session_config.effective_execution_backend()
                                == codemason_config::ExecutionBackendKind::Local
                            && let Some(repo) =
                                crate::session::turn_snapshot::SnapshotRepo::for_working_dir(
                                    &turn.working_dir,
                                )
                            && let Err(e) =
                                repo.record_turn(session_id, &env.turn_user_msg_id).await
                        {
                            tracing::warn!(
                                session_id = %session_id,
                                error = %e,
                                "pre-turn workspace snapshot failed; /undo will not restore files"
                            );
                        }
                    }
                    // The work of the process that has the loop now must not be
                    // written over, nor its stored files be replaced below, and
                    // most tools can do that: commands, sub-agents, MCP. It can
                    // take up to a heartbeat until this one notices. The call is
                    // answered, and the next safe point ends the turn.
                    if loop_tracker.is_some()
                        && self.loop_store.is_lost(&storage_clone, session_id).await
                    {
                        self.request_loop_interrupt(session_id);
                        let synthetic = ToolDispatchPipeline::synthesised(
                            &tc,
                            self.loop_store.why_lost(),
                            0,
                            &self.event_bus,
                            session_id,
                        );
                        if parallel_tool_calls {
                            futures.push(Err(Box::new((
                                Ok(synthetic),
                                None,
                                None,
                                dispatch_order,
                            ))));
                            continue;
                        }
                        if handle_tool_execution_result(Ok(synthetic)) {
                            break;
                        }
                        continue;
                    }
                    // T-012 (FR-018): capture the workspace BEFORE the first
                    // write action executes. The check is cheap when already
                    // captured (a map read); when armed, the storage-backed
                    // snapshot runs synchronously here so no write can slip
                    // through before the capture. Failures surface as a tool
                    // error observation instead of executing the call.
                    if loop_tracker.is_some()
                        && crate::session::loop_state::LOOP_WRITE_TOOLS.contains(&tc.name.as_str())
                    {
                        if let Err(e) = self
                            .ensure_pre_loop_capture(session_id, &turn.working_dir, &tc.id)
                            .await
                        {
                            let err_msg = format!("pre-loop workspace snapshot failed: {e:#}");
                            tracing::error!(
                                session_id = %session_id,
                                reason = %err_msg,
                                "loop terminated: workspace capture failed (FR-018)"
                            );
                            self.terminate_loop_inner(
                                session_id,
                                crate::session::loop_state::StopCondition::UnrecoverableError,
                                None,
                                None,
                                Some(format!("unrecoverable error: {err_msg}")),
                                Some(&turn.working_dir),
                            )
                            .await;
                            // Close the turn on the event bus before returning the
                            // error: the UI leaves its processing state only on
                            // MessageEnd or AgentError.
                            self.publish_turn_error(session_id, &env.assistant_msg_id, &err_msg);
                            return ControlFlow::Break(StepExit::Return(Err(anyhow::anyhow!(
                                err_msg
                            ))));
                        }
                    }
                    // Every stage after this point lives in
                    // `ToolDispatchPipeline::run` and nowhere
                    // else: the task below is a thin shell that awaits it, so the
                    // sequential arm (which awaits that future) and the concurrent
                    // arm (which collects it into `join_all`) cannot run a
                    // different pipeline (FR-012). This block owns only what is
                    // per-turn rather than per-call - the loop's first-write
                    // capture above, and the turn's borrows, cloned once here.
                    let dispatch_ctx = ToolDispatchContext {
                        session_id: session_id.to_string(),
                        permission_checker: self.checker_under(turn.job_rules.as_ref()),
                        event_bus: self.event_bus.clone(),
                        tool_ctx: tool_ctx.clone(),
                        loop_spec: loop_spec.clone(),
                        hook_configs: turn.parsed_hook_configs.clone(),
                        hook_working_dir: turn.working_dir.clone(),
                        tool_repeat_guard: self.tool_repeat_guard.clone(),
                        extraction_engine: self.extraction_engine.clone(),
                        storage: storage_clone.clone(),
                        team_context_cache: self.team_context_cache.clone(),
                        security_analyzer: security_analyzer.clone(),
                        agent_is_subagent: agent.mode == crate::agent::AgentMode::Subagent,
                        agent_name: agent.name.clone(),
                        tool_limit: agent.tool_limit,
                        // Read here: the call runs in a task of its own.
                        editor_tools_withheld: crate::session::permissions::editor_tools_withheld(
                            turn.session_config.effective_execution_backend(),
                        ),
                        desk_withheld: crate::desk::is_withheld(
                            session_id,
                            self.session_manager.storage(),
                        ),
                        agent_deny_rules: agent_deny_rules.clone(),
                        // The automatic sub-agent YOLO scope's membership test,
                        // resolved once from the surface this turn was offered. A
                        // read-only run yields an empty set, so an `explore`
                        // sub-agent keeps the ordinary prompt policy.
                        write_capable_tools: write_capable_tools.clone(),
                        auto_approve,
                        loop_checkpoint,
                        checkpoint_timeout_secs,
                        pending_verdicts: self.pending_verdicts.clone(),
                        permission_log: self.permission_log_sink(&env.run_id).await,
                    };
                    // Before the spawn, so the watchdog sees a question the
                    // call asks at once (see `run_under_tool_watchdog`).
                    let watchdog_events = Some(self.event_bus.subscribe());
                    let fut = tokio::spawn(async move {
                        ToolDispatchPipeline::run(&dispatch_ctx, &tc_clone, resolved).await
                    });
                    // Dropping a JoinHandle detaches its task, so a turn that is
                    // itself aborted (a teammate's loop when its team is closed)
                    // would leave the tool running on with no owner. The guard
                    // goes wherever the handle is awaited and aborts the task
                    // when that is dropped; after the call finishes it is a no-op.
                    let tool_task_guard = crate::session::AbortTaskOnDrop(fut.abort_handle());
                    if parallel_tool_calls {
                        // Capture the real call identity for the watchdog and
                        // panic paths BEFORE `tc` is borrowed/moved. C2 used
                        // to publish a placeholder `watchdog-parallel` call id
                        // and C1 dropped sibling results on the first failure.
                        let parallel_call_id = tc.id.clone();
                        let parallel_tool_name = tc.name.clone();
                        let parallel_args_json = tc.args_json.clone();
                        // The synthesised-outcome constructor publishes
                        // `ToolCallEnd` itself, so it needs its own handles: the
                        // ones above are moved into the spawned tool task.
                        let parallel_event_bus = self.event_bus.clone();
                        let parallel_session_id = session_id.to_string();
                        let watchdog_identity: WatchdogIdentity = (tc.id.clone(), tc.name.clone());
                        // The join-failure answer is built here, before the
                        // future is moved into the `join_all`, by the one
                        // synthesised-outcome constructor the sequential arm
                        // also uses (FR-012). It is a plain function returning
                        // the outcome, so neither arm assembles the tuple itself.
                        let synthesise_failure =
                            move |call_id: String,
                                  name: String,
                                  join_err: &dyn std::fmt::Display| {
                                let msg = format!("Tool task failed: {join_err}");
                                let synthetic_tc = crate::session::history::PendingToolCall {
                                    id: call_id,
                                    name,
                                    args_json: parallel_args_json.clone(),
                                };
                                crate::session::dispatch::ToolDispatchPipeline::synthesised(
                                    &synthetic_tc,
                                    &msg,
                                    0,
                                    &parallel_event_bus,
                                    &parallel_session_id,
                                )
                            };
                        let abort_handle = fut.abort_handle();
                        let watchdog_session_id = session_id.to_string();
                        futures.push(Ok(Box::pin(async move {
                            let _tool_task_guard = tool_task_guard;
                            // A tuple rather than a bare `None`, so the arm's
                            // shape is inferable from this line alone.
                            let no_stall: Option<(String, String)> = None;
                            let no_join_error: Option<String> = None;
                            match run_under_tool_watchdog(
                                fut,
                                watchdog_events,
                                &watchdog_session_id,
                                TOOL_WATCHDOG_TIMEOUT,
                                TOOL_QUESTION_WINDOW,
                            )
                            .await
                            {
                                Some(Ok(ok)) => (Ok(ok), no_stall, no_join_error, dispatch_order),
                                Some(Err(join_err)) => {
                                    // C1: the tool task panicked or failed to
                                    // join. Synthesise an error result so the
                                    // tool_use record is not orphaned in the
                                    // conversation history, and surface the
                                    // panic so loop sessions still terminate.
                                    // The outcome comes from the pipeline's one
                                    // synthesised-outcome constructor, so this
                                    // shape and the sequential one cannot word
                                    // the same failure differently (FR-012).
                                    let outcome = synthesise_failure(
                                        parallel_call_id,
                                        parallel_tool_name,
                                        &join_err,
                                    );
                                    (
                                        Ok(outcome),
                                        None,
                                        Some(join_err.to_string()),
                                        dispatch_order,
                                    )
                                }
                                None => {
                                    abort_handle.abort();
                                    (
                                        Err(ToolTaskError::WatchdogAbort),
                                        Some(watchdog_identity),
                                        None,
                                        dispatch_order,
                                    )
                                }
                            }
                        }) as StepOutcomeSlot));
                    } else {
                        let watchdog_identity: WatchdogIdentity = (tc.id.clone(), tc.name.clone());
                        let abort_handle = fut.abort_handle();
                        let _tool_task_guard = tool_task_guard;
                        let result = match run_under_tool_watchdog(
                            fut,
                            watchdog_events,
                            session_id,
                            TOOL_WATCHDOG_TIMEOUT,
                            TOOL_QUESTION_WINDOW,
                        )
                        .await
                        {
                            Some(result) => result.map_err(ToolTaskError::Join),
                            None => {
                                abort_handle.abort();
                                *watchdog_timed_out = true;
                                let msg = watchdog_timeout_msg(
                                    &watchdog_identity.1,
                                    &watchdog_identity.0,
                                );
                                // Structured fields so a structured consumer can
                                // attribute the timeout without parsing the message
                                // text (audit finding).
                                warn!(
                                    tool = %watchdog_identity.1,
                                    call_id = %watchdog_identity.0,
                                    timeout_ms = TOOL_WATCHDOG_TIMEOUT.as_millis() as u64,
                                    msg = %msg,
                                    "tool watchdog timed out; call aborted"
                                );
                                // Close out the tool call in the UI: no `ToolCallEnd`
                                // was published because the spawned task was aborted.
                                self.event_bus.publish(Event::ToolCallEnd {
                                    session_id: session_id.to_string(),
                                    call_id: watchdog_identity.0,
                                    tool: watchdog_identity.1,
                                    error: Some(msg.clone()),
                                    duration_ms: TOOL_WATCHDOG_TIMEOUT.as_millis() as u64,
                                });
                                self.event_bus.publish(Event::AgentError {
                                    session_id: session_id.to_string(),
                                    error: msg.clone(),
                                });
                                self.event_bus.publish(Event::AgentNotice {
                                    session_id: session_id.to_string(),
                                    message: msg,
                                });
                                // Stop processing further tool calls for this turn.
                                break;
                            }
                        };
                        match result {
                            Ok(ok) => {
                                if handle_tool_execution_result(Ok(ok)) {
                                    break;
                                }
                            }
                            Err(join_err) => {
                                // C1: a panicked/failed tool task must not
                                // orphan its tool_use record. Synthesise an
                                // error result (rendered through the normal
                                // handler) and stage the panic so active
                                // loops still terminate (T-007).
                                let msg = format!("Tool task failed: {join_err}");
                                warn!(error = %join_err, "Tool execution task panicked");
                                staged_tool_panic = Some(join_err.to_string());
                                let synthetic = Ok(ToolDispatchPipeline::synthesised(
                                    &tc,
                                    &msg,
                                    0,
                                    &self.event_bus,
                                    session_id,
                                ));
                                if handle_tool_execution_result(synthetic) {
                                    break;
                                }
                            }
                        }
                    }
                }
                if parallel_tool_calls {
                    // FR-012: the outcomes are applied in the provider's
                    // order, in this arm exactly as in the sequential one. The
                    // step is a list of slots in that order - a future for a
                    // call that runs, an already-decided outcome for a call the
                    // prepare loop refused - so waiting and then draining the
                    // list yields the calls in the order the provider listed
                    // them. Applying each outcome as it finished (or appending
                    // refusals where they were decided) would make the same step
                    // produce two different histories depending on
                    // `parallel_tool_calls`, which is what the one pipeline
                    // exists to prevent.
                    let results: Vec<ToolStepResult> = {
                        let settled =
                            futures::future::join_all(futures.into_iter().map(|slot| async move {
                                match slot {
                                    Ok(future) => Some(future.await),
                                    Err(outcome) => Some(*outcome),
                                }
                            }))
                            .await;
                        settled.into_iter().flatten().collect()
                    };
                    for (result, stalled_tool, panic_msg, _order) in results {
                        if let Some((call_id, tool_name)) = stalled_tool {
                            *watchdog_timed_out = true;
                            let msg = watchdog_timeout_msg(&tool_name, &call_id);
                            warn!(
                                tool = %tool_name,
                                call_id = %call_id,
                                timeout_ms = TOOL_WATCHDOG_TIMEOUT.as_millis() as u64,
                                msg = %msg,
                                "tool watchdog timed out; call aborted"
                            );
                            // C2: close out the stalled call with its REAL
                            // call id (a placeholder id left the TUI part
                            // open) and keep draining sibling results so
                            // completed calls are not dropped.
                            self.event_bus.publish(Event::ToolCallEnd {
                                session_id: session_id.to_string(),
                                call_id,
                                tool: tool_name,
                                error: Some(msg.clone()),
                                duration_ms: TOOL_WATCHDOG_TIMEOUT.as_millis() as u64,
                            });
                            self.event_bus.publish(Event::AgentError {
                                session_id: session_id.to_string(),
                                error: msg.clone(),
                            });
                            self.event_bus.publish(Event::AgentNotice {
                                session_id: session_id.to_string(),
                                message: msg,
                            });
                            continue;
                        }
                        if let Some(panic) = panic_msg {
                            staged_tool_panic = Some(panic);
                        }
                        match result {
                            Ok(ok) => {
                                if handle_tool_execution_result(Ok(ok)) {
                                    break;
                                }
                            }
                            Err(e) => {
                                // Defense-in-depth: the wrapper converts every
                                // join `Err` into `Ok(synthetic)` + a panic
                                // message, and the only remaining `Err` here is
                                // `WatchdogAbort`, which is paired with
                                // `stalled_tool` and handled above. If this arm
                                // ever fires, log LOUDLY - it means the wrapper
                                // contract was broken.
                                warn!(error = %e, "unreachable: tool task returned Err without a stalled-tool identity; wrapper contract violated");
                                staged_tool_panic = Some(e.to_string());
                                // C2: keep draining sibling results.
                                continue;
                            }
                        }
                    }
                }
            }
            // Merge any staged panic from the parallel drain paths.
            if tool_panic.is_none() {
                tool_panic = staged_tool_panic.take();
            }
            // P-15: publish a single `ToolCallBatch` for this step with
            // all per-call summaries, so consumers can render atomically.
            if !batch_entries.is_empty() {
                // Activity log: record each tool result from the batch
                // (PERF-040: queued onto the background writer task, which
                // batches the whole step into one blocking hop).
                self.record_step_tool_results(&env.run_id, &batch_entries)
                    .await;
                self.event_bus.publish(Event::ToolCallBatch {
                    session_id: env.session_id_arc.to_string(),
                    step: step as u64,
                    calls: batch_entries.clone(),
                });
            }
            if state.agent_switch_requested
                || state.agent_complete_requested
                || state.watchdog_timed_out
            {
                return ControlFlow::Break(StepExit::Break);
            }
            // T-007 (FR-011, FR-012): classify this step's tool results.
            // A panic/join failure or a permission hard-deny terminates an
            // active loop immediately (FR-011, no retry); recoverable
            // failures were appended as observations above and only
            // terminate the loop once the consecutive count exceeds the
            // retry allowance (FR-012). Successful steps reset the
            // consecutive-failure counter.
            if let Some(tracker) = state.loop_tracker.as_mut() {
                if self
                    .classify_step_failures(
                        session_id,
                        &turn,
                        tracker,
                        &batch_entries,
                        tool_panic.clone(),
                    )
                    .await
                    .is_break()
                {
                    return ControlFlow::Break(StepExit::Break);
                }
            }
            // Append to chat history (P-17: `std::mem::take` moves the
            // contents into `ChatContent::Parts` while leaving the Vec
            // buffer allocated for reuse on the next step). P-6: mutate the
            // shared `Arc<Vec>` via `Arc::make_mut` so an unchanged
            // history is not cloned.
            //
            // FR-013 (T-016): the turn's history is appended only here,
            // after every call of the step has been awaited and its
            // permission verdict settled, so this line can never run while
            // a verdict is unresolved - the step could not have reached it.
            let answer = crate::session::history::step_answer(
                std::mem::take(&mut state.tool_result_parts),
                &batch_entries,
            )
            .await;
            Arc::make_mut(&mut state.chat_messages).push(ChatMessage {
                role: "assistant".to_string(),
                content: ChatContent::Parts(std::mem::take(&mut state.assistant_content_parts)),
            });
            Arc::make_mut(&mut state.chat_messages).push(ChatMessage {
                role: "user".to_string(),
                content: ChatContent::Parts(answer),
            });
            crate::session::history::drop_old_tool_images(&mut state.chat_messages);
            ControlFlow::Continue(())
        }
    }
}
