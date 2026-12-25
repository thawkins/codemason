//! Tests for the tool dispatch shared by every sandbox backend
//! (`backend::sandbox`, spec `k8sspec` section 7.5).
//!
//! A recording [`Sandbox`] stands in for a container or pod, so the tests see
//! exactly what the dispatch asks a backend to do.

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use codemason_agent::backend::sandbox::{
    Sandbox, SandboxCommand, SandboxOutput, execute_in_sandbox,
};
use codemason_agent::backend::{BackendError, BackendErrorKind, BackendToolCall};
use codemason_agent::event::EventBus;
use codemason_agent::tool::{Tool, ToolContext, ToolOutput};
use codemason_config::ExecutionBackendKind;
use serde_json::{Value, json};

/// What one `exec` call was asked to run.
struct Recorded {
    script: String,
    stdin: Option<String>,
    timeout: Duration,
}

/// A sandbox that records calls and answers every command with `exit_code`, or
/// fails without one.
struct RecordingSandbox {
    kind: ExecutionBackendKind,
    exit_code: Option<i32>,
    ready_calls: AtomicUsize,
    commands: Mutex<Vec<Recorded>>,
}

impl RecordingSandbox {
    fn new(exit_code: i32) -> Self {
        Self {
            kind: ExecutionBackendKind::Kubernetes,
            exit_code: Some(exit_code),
            ready_calls: AtomicUsize::new(0),
            commands: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait]
impl Sandbox for RecordingSandbox {
    fn kind(&self) -> ExecutionBackendKind {
        self.kind
    }

    fn workspace(&self) -> &'static str {
        "/projects"
    }

    async fn ensure_ready(&self, _session_id: &str) -> Result<String, BackendError> {
        self.ready_calls.fetch_add(1, Ordering::SeqCst);
        Ok("recording-pod".to_string())
    }

    async fn exec(
        &self,
        _session_id: &str,
        command: SandboxCommand<'_>,
    ) -> anyhow::Result<SandboxOutput> {
        assert!(command.timeout > Duration::ZERO);
        self.commands.lock().expect("lock").push(Recorded {
            script: command.script.to_string(),
            stdin: command.stdin.map(str::to_string),
            timeout: command.timeout,
        });
        anyhow::ensure!(self.exit_code.is_some(), "no answer");
        Ok(SandboxOutput {
            exit_code: self.exit_code,
            stdout: b"out\n".to_vec(),
            stderr: Vec::new(),
        })
    }
}

/// A tool double: a name, and a count of host executions.
pub struct NamedTool {
    name: &'static str,
    pub runs: AtomicUsize,
}

impl NamedTool {
    pub fn new(name: &'static str) -> Self {
        Self {
            name,
            runs: AtomicUsize::new(0),
        }
    }
}

#[async_trait]
impl Tool for NamedTool {
    fn name(&self) -> &str {
        self.name
    }

    fn description(&self) -> &'static str {
        "test double"
    }

    fn parameters_schema(&self) -> Value {
        json!({ "type": "object", "properties": {} })
    }

    fn permission_category(&self) -> &'static str {
        "none"
    }

    async fn execute(&self, _input: Value, _ctx: &ToolContext) -> anyhow::Result<ToolOutput> {
        self.runs.fetch_add(1, Ordering::SeqCst);
        Ok(ToolOutput {
            content: "ran on host".to_string(),
            metadata: None,
        })
    }
}

pub fn ctx() -> ToolContext {
    ToolContext {
        session_id: "sandbox-test".to_string(),
        working_dir: std::env::current_dir().expect("cwd"),
        event_bus: Arc::new(EventBus::new(16)),
        storage: None,
        agent_manager: None,
        active_model: None,
        provider_registry: None,
        team_context: None,
        team_manager: None,
        code_index: None,
        bg_service: None,
        spec_manager: None,
        active_spec_id: None,
        config: None,
        allowed_roots: Vec::new(),
        read_timestamps: Arc::new(std::sync::RwLock::new(std::collections::HashMap::new())),
        cached_team_dir: Arc::new(std::sync::Mutex::new(None)),
        agent_role: codemason_agent::agent::AgentRole::Standard,
        user_input_pending: None,
        permission_checker: None,
        canonical_cache: Arc::new(codemason_tools_core::CanonicalPathCache::new()),
        tool_registry: ToolContext::default_tool_registry(),
    }
}

async fn dispatch(
    sandbox: &RecordingSandbox,
    tool: &NamedTool,
    input: Value,
) -> anyhow::Result<ToolOutput> {
    let ctx = ctx();
    execute_in_sandbox(
        sandbox,
        BackendToolCall {
            tool,
            input,
            ctx: &ctx,
        },
    )
    .await
}

#[tokio::test]
async fn a_rejected_command_never_reaches_the_sandbox() {
    let sandbox = RecordingSandbox::new(0);
    let tool = NamedTool::new("Bash");

    let err = dispatch(&sandbox, &tool, json!({ "command": "mkfs.ext4 /dev/sda1" }))
        .await
        .expect_err("the validator denies mkfs");

    assert!(err.to_string().contains("7-layer"), "{err}");
    assert_eq!(sandbox.ready_calls.load(Ordering::SeqCst), 0);
    assert!(sandbox.commands.lock().expect("lock").is_empty());
}

#[tokio::test]
async fn an_unsupported_tool_is_refused() {
    let sandbox = RecordingSandbox::new(0);
    let tool = NamedTool::new("web_fetch");

    let err = dispatch(&sandbox, &tool, json!({}))
        .await
        .expect_err("no sandbox adapter for this tool");

    let backend = err.downcast_ref::<BackendError>().expect("a backend error");
    assert_eq!(backend.error_kind(), BackendErrorKind::Unavailable);
    assert_eq!(sandbox.ready_calls.load(Ordering::SeqCst), 0);
    assert!(sandbox.commands.lock().expect("lock").is_empty());
    assert_eq!(tool.runs.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn file_content_travels_on_stdin() {
    let sandbox = RecordingSandbox::new(0);
    let tool = NamedTool::new("Write");

    dispatch(
        &sandbox,
        &tool,
        json!({ "path": "a.txt", "content": "hello" }),
    )
    .await
    .expect("write");

    let commands = sandbox.commands.lock().expect("lock");
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].stdin.as_deref(), Some("aGVsbG8="));
    assert!(!commands[0].script.contains("aGVsbG8="));
}

/// `Bash` gets ten seconds more than its own limit, so that the watchdog in the
/// sandbox ends the command first.
#[tokio::test]
async fn every_command_has_a_time_limit() {
    for (tool, input, seconds) in [
        ("Bash", json!({ "command": "ls", "timeout": 7 }), 17),
        ("Bash", json!({ "command": "ls" }), 130),
        ("read", json!({ "path": "a.txt" }), 120),
        ("Write", json!({ "path": "a.txt", "content": "x" }), 120),
    ] {
        let sandbox = RecordingSandbox::new(0);
        dispatch(&sandbox, &NamedTool::new(tool), input)
            .await
            .expect("dispatch");
        let commands = sandbox.commands.lock().expect("lock");
        assert_eq!(commands[0].timeout, Duration::from_secs(seconds), "{tool}");
    }
}

#[tokio::test]
async fn an_exit_code_reaches_the_metadata() {
    let sandbox = RecordingSandbox::new(3);
    let tool = NamedTool::new("Bash");

    let output = dispatch(&sandbox, &tool, json!({ "command": "ls" }))
        .await
        .expect("a failing command is still a result");

    let metadata = output.metadata.expect("metadata");
    assert_eq!(metadata["exit_code"], 3);
    assert_eq!(metadata["backend"], "kubernetes");
    assert_eq!(metadata["container"], "recording-pod");
}

/// What the model is shown of a failure. A container's texts must not change;
/// a pod's say "pod" and include the cause.
#[tokio::test]
async fn failures_name_the_kind_of_sandbox() {
    let bash = json!({ "command": "ls" });
    let read = |path: &str| json!({ "path": path });
    let refused = |noun: &str| {
        format!(
            "failed (Unavailable): the {noun} execution backend cannot dispatch the 'web_fetch' \
             tool inside a sandbox; it was not executed on the host (FR-031). Run this tool \
             through the local backend instead."
        )
    };
    for (tool, input, exit_code, container, pod) in [
        (
            "Bash",
            bash,
            None,
            "container 'recording-pod' (runtime docker) failed to execute the command".to_string(),
            "pod 'recording-pod' failed to execute the command: no answer".to_string(),
        ),
        (
            "read",
            read("a"),
            None,
            "container 'recording-pod' (runtime docker) failed to execute 'read'".to_string(),
            "pod 'recording-pod' failed to execute 'read': no answer".to_string(),
        ),
        (
            "read",
            read("a"),
            Some(1),
            "container 'docker' sandbox 'read' failed (exit 1): out".to_string(),
            "pod 'kubernetes' sandbox 'read' failed (exit 1): out".to_string(),
        ),
        (
            "read",
            read("../a"),
            Some(0),
            "path '../a' escapes the container workspace '/projects' via '..' (FR-035)".to_string(),
            "path '../a' escapes the pod workspace '/projects' via '..' (FR-035)".to_string(),
        ),
        (
            "read",
            read("/etc/a"),
            Some(0),
            "path '/etc/a' is outside the container workspace '/projects'; container file tools \
             are confined to the mounted workspace (FR-035)"
                .to_string(),
            "path '/etc/a' is outside the pod workspace '/projects'; pod file tools are confined \
             to the mounted workspace (FR-035)"
                .to_string(),
        ),
        (
            "web_fetch",
            json!({}),
            Some(0),
            format!("execution backend 'docker' {}", refused("container")),
            format!("execution backend 'kubernetes' {}", refused("pod")),
        ),
    ] {
        for (kind, expected) in [
            (ExecutionBackendKind::Docker, container),
            (ExecutionBackendKind::Kubernetes, pod),
        ] {
            let sandbox = RecordingSandbox {
                kind,
                exit_code,
                ..RecordingSandbox::new(0)
            };
            let error = dispatch(&sandbox, &NamedTool::new(tool), input.clone())
                .await
                .expect_err("a failure");
            assert_eq!(error.to_string(), expected);
        }
    }
}
