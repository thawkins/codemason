//! Integration tests for the container execution backend (spec `openhands` T-002;
//! FR-001, FR-002, FR-009, FR-020, FR-026, FR-031, FR-035).
//!
//! The tests split into two groups:
//!
//! - **Hermetic** cases that need no container runtime: runtime detection and the
//!   `podman` default (FR-026), the fail-without-fallback path for a bad image
//!   (FR-031), the refusal of tools with no sandbox adapter (FR-031), and workspace
//!   path confinement (FR-020, FR-035).
//! - **Live** cases guarded on `podman`/`docker` plus a small image (FR-009,
//!   FR-020): a `Bash` command runs *inside* the sandbox, a file created there is
//!   absent from the host working directory, and the 7-layer validator still gates
//!   the command (FR-002).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use codemason_agent::backend::{
    BackendError, BackendErrorKind, BackendToolCall, CONTAINER_WORKSPACE, ContainerBackend,
    ContainerRuntime, ExecutionBackend, detect_container_runtime, local_backend, resolve_backend,
    resolve_backend_for_config, resolve_container_runtime,
};
use codemason_agent::event::EventBus;
use codemason_agent::tool::{Tool, ToolContext, ToolOutput};
use codemason_config::{BackendConfig, Config, ExecutionBackendKind};
use serde_json::{Value, json};

/// Test image for the live sandbox cases: tiny, with a POSIX shell userland.
const TEST_IMAGE: &str = "docker.io/library/alpine:latest";

/// A tool double that only reports a *name* and counts invocations.
///
/// The container backend routes on `tool.name()` and reads `input`; it does not
/// call the tool's `execute`. Using a named double lets a test drive every branch
/// (routed `Bash`/file tool, refused tool) without constructing the real tool, and
/// the run counter proves the tool never executed on the host.
struct NamedTool {
    name: &'static str,
    runs: Arc<AtomicUsize>,
}

impl NamedTool {
    fn new(name: &'static str) -> (Self, Arc<AtomicUsize>) {
        let runs = Arc::new(AtomicUsize::new(0));
        (
            Self {
                name,
                runs: Arc::clone(&runs),
            },
            runs,
        )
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

fn ctx() -> ToolContext {
    ToolContext {
        session_id: "container-test".to_string(),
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

fn descriptor(kind: &str, image: Option<&str>) -> BackendConfig {
    // A distinct id per call gives each test its own sandbox container/volume, so
    // tests that provision a live container do not collide on a shared name.
    static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
    let id = format!("sandbox-{}", NEXT_ID.fetch_add(1, Ordering::SeqCst));
    BackendConfig {
        id,
        name: Some("Test sandbox".to_string()),
        kind: kind.to_string(),
        image: image.map(str::to_string),
        workspace: None,
        url: None,
        api_key: None,
        credentials: Vec::new(),
        kubernetes: None,
    }
}

// ---------------------------------------------------------------------------
// FR-026: runtime detection and the podman default.
// ---------------------------------------------------------------------------

#[test]
fn default_container_runtime_is_podman() {
    // FR-026: podman is the default container backend when none is specified.
    assert_eq!(ContainerRuntime::default(), ContainerRuntime::Podman);
    assert_eq!(ContainerRuntime::default().as_str(), "podman");
    assert_eq!(
        resolve_container_runtime(None),
        Some(detect_container_runtime().unwrap_or_default())
    );
}

#[test]
fn resolved_runtime_matches_the_requested_kind() {
    // A named container kind resolves to exactly that runtime, even when its
    // binary is absent (the backend then fails at provisioning, FR-031).
    assert_eq!(
        resolve_container_runtime(Some(ExecutionBackendKind::Docker)),
        Some(ContainerRuntime::Docker)
    );
    assert_eq!(
        resolve_container_runtime(Some(ExecutionBackendKind::Podman)),
        Some(ContainerRuntime::Podman)
    );
    // `local`/`remote` are not container kinds.
    assert_eq!(
        resolve_container_runtime(Some(ExecutionBackendKind::Local)),
        None
    );
    assert_eq!(
        resolve_container_runtime(Some(ExecutionBackendKind::Remote)),
        None
    );
}

#[test]
fn kind_maps_to_runtime_both_ways() {
    assert_eq!(
        ContainerRuntime::Podman.kind(),
        ExecutionBackendKind::Podman
    );
    assert_eq!(
        ContainerRuntime::Docker.kind(),
        ExecutionBackendKind::Docker
    );
    assert_eq!(
        ContainerRuntime::from_kind(ExecutionBackendKind::Docker),
        Some(ContainerRuntime::Docker)
    );
    assert_eq!(
        ContainerRuntime::from_kind(ExecutionBackendKind::Local),
        None
    );
}

// ---------------------------------------------------------------------------
// FR-031: provisioning failure never falls back to host execution.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn missing_image_fails_provisioning_without_host_execution() {
    // A container backend with no image cannot provision; the dispatch fails with
    // a Provision error and the tool never runs on the host (FR-031).
    // Use the runtime that is actually present: hard-coding `podman` on a
    // docker-only host fails with "runtime not found" instead of exercising the
    // missing-image path this test is about.
    let Some(runtime) = detect_container_runtime() else {
        eprintln!("skipping: no container runtime on PATH");
        return;
    };
    let (tool, runs) = NamedTool::new("Bash");
    let ctx = ctx();
    let backend =
        ContainerBackend::from_descriptor(&descriptor(runtime.as_str(), None), &ctx.working_dir);
    assert_eq!(backend.kind(), runtime.kind());

    let err = ExecutionBackend::execute_tool(
        &backend,
        BackendToolCall {
            tool: &tool,
            input: json!({ "command": "echo hello" }),
            ctx: &ctx,
        },
    )
    .await
    .expect_err("a backend without an image must fail provisioning");

    assert_eq!(runs.load(Ordering::SeqCst), 0, "no host execution");
    let backend_err = err
        .downcast_ref::<BackendError>()
        .expect("structured backend failure");
    assert_eq!(backend_err.error_kind(), BackendErrorKind::Provision);
    assert!(
        err.to_string().contains("image"),
        "the error should name the missing image: {err}"
    );
}

#[tokio::test]
async fn nonexistent_image_fails_provisioning_without_host_execution() {
    // The runtime is present but the image cannot be pulled; the turn fails with
    // the provisioning error and the command is NOT executed on the host (FR-031,
    // test-plan TC-003 step 7).
    let Some(runtime) = detect_container_runtime() else {
        eprintln!("skipping: no container runtime on PATH");
        return;
    };
    let (tool, runs) = NamedTool::new("Bash");
    let ctx = ctx();
    let backend = ContainerBackend::from_descriptor(
        &descriptor(
            runtime.as_str(),
            Some("localhost/codemason-sandbox-does-not-exist:latest"),
        ),
        &ctx.working_dir,
    );

    let err = ExecutionBackend::execute_tool(
        &backend,
        BackendToolCall {
            tool: &tool,
            input: json!({ "command": "echo hello" }),
            ctx: &ctx,
        },
    )
    .await
    .expect_err("a missing image must fail provisioning");

    assert_eq!(runs.load(Ordering::SeqCst), 0, "no host execution");
    assert_eq!(
        err.downcast_ref::<BackendError>()
            .map(BackendError::error_kind),
        Some(BackendErrorKind::Provision)
    );
    assert!(
        !err.to_string().contains("ran on host"),
        "the tool must not have run: {err}"
    );
}

#[tokio::test]
async fn unadapted_tool_is_refused_without_host_execution() {
    // A tool the sandbox cannot dispatch is refused: no adapter, no host fallback
    // (FR-031). This needs no runtime because the refusal precedes provisioning.
    let (tool, runs) = NamedTool::new("websearch");
    let ctx = ctx();
    let backend = ContainerBackend::from_descriptor(
        &descriptor("podman", Some(TEST_IMAGE)),
        &ctx.working_dir,
    );

    let err = ExecutionBackend::execute_tool(
        &backend,
        BackendToolCall {
            tool: &tool,
            input: json!({ "query": "irrelevant" }),
            ctx: &ctx,
        },
    )
    .await
    .expect_err("an unadapted tool must be refused");

    assert_eq!(
        runs.load(Ordering::SeqCst),
        0,
        "the tool never ran on the host"
    );
    assert_eq!(
        err.downcast_ref::<BackendError>()
            .map(BackendError::error_kind),
        Some(BackendErrorKind::Unavailable)
    );
    assert!(
        err.to_string().contains("websearch") && err.to_string().contains("host"),
        "the refusal should name the tool and the no-host-fallback rule: {err}"
    );
}

#[tokio::test]
async fn container_file_tools_reject_paths_outside_the_workspace() {
    // A sandbox file tool is confined to the mounted workspace: an absolute host
    // path is rejected before any container is touched (FR-020, FR-035).
    let (tool, runs) = NamedTool::new("read");
    let ctx = ctx();
    let backend = ContainerBackend::from_descriptor(
        &descriptor("podman", Some(TEST_IMAGE)),
        &ctx.working_dir,
    );

    for path in [
        "/etc/passwd",
        "/home/someone/.ssh/id_rsa",
        "../../etc/shadow",
    ] {
        let err = ExecutionBackend::execute_tool(
            &backend,
            BackendToolCall {
                tool: &tool,
                input: json!({ "path": path }),
                ctx: &ctx,
            },
        )
        .await
        .expect_err("a path outside the workspace must be rejected");
        assert!(
            err.to_string().contains("workspace") || err.to_string().contains("FR-035"),
            "the error should cite the workspace confinement for {path}: {err}"
        );
    }
    assert_eq!(runs.load(Ordering::SeqCst), 0, "no host execution");
}

// ---------------------------------------------------------------------------
// Config-aware resolution (FR-001, FR-009, FR-026).
// ---------------------------------------------------------------------------

#[tokio::test]
async fn config_resolution_builds_a_container_backend_for_a_podman_descriptor() {
    // `resolve_backend_for_config` reads the descriptor so a `podman` selection
    // carries its image/workspace into a real ContainerBackend (FR-001, FR-009).
    let config: Config = serde_json::from_str(
        r#"{
            "execution_backend": "podman",
            "backends": [
                { "id": "box", "name": "Podman sandbox", "kind": "podman",
                  "image": "docker.io/library/alpine:latest", "workspace": "/projects" }
            ]
        }"#,
    )
    .expect("parse config");
    let descriptor = config
        .effective_backend_config()
        .expect("the podman label resolves to the registered entry");
    assert_eq!(descriptor.id, "box");
    assert_eq!(descriptor.image.as_deref(), Some(TEST_IMAGE));
    assert_eq!(
        config.effective_execution_backend(),
        ExecutionBackendKind::Podman
    );

    let ctx = ctx();
    let backend = resolve_backend_for_config(&config, &ctx.working_dir);
    assert_eq!(backend.kind(), ExecutionBackendKind::Podman);
}

#[test]
fn config_resolution_defaults_to_local_without_a_backend() {
    // No backend configured resolves to the host adapter (FR-019).
    let config = Config::default();
    assert!(config.effective_backend_config().is_none());
    let backend = resolve_backend_for_config(&config, std::path::Path::new("."));
    assert_eq!(backend.kind(), ExecutionBackendKind::Local);
    // The shared local handle is reused, so the cheap default path stays cheap.
    assert_eq!(
        resolve_backend(ExecutionBackendKind::Local).kind(),
        local_backend().kind()
    );
}

// ---------------------------------------------------------------------------
// Live sandbox cases (skipped when no runtime/image is available).
// ---------------------------------------------------------------------------

/// Whether the detected runtime has `image` locally (so a live case can run).
fn image_available(runtime: ContainerRuntime, image: &str) -> bool {
    let binary = runtime.binary();
    // Podman supports `image exists`; Docker does not (its probe is
    // `image inspect`), so each runtime must be probed with its own verb.
    let args: &[&str] = match runtime {
        ContainerRuntime::Podman => &["image", "exists", image],
        ContainerRuntime::Docker => &["image", "inspect", image],
    };
    let ok = std::process::Command::new(binary)
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false);
    if !ok {
        eprintln!(
            "skipping: image '{image}' is not present for runtime '{binary}' \
             (pull it with `{binary} pull {image}` to exercise this case)"
        );
    }
    ok
}

/// Remove a test sandbox container and its backing volume (best effort).
fn remove_sandbox(runtime: ContainerRuntime, container: &str, volume: &str) {
    let _ = std::process::Command::new(runtime.binary())
        .args(["rm", "-f", container])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    let _ = std::process::Command::new(runtime.binary())
        .args(["volume", "rm", "-f", volume])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

#[tokio::test]
async fn sandbox_runs_bash_inside_the_container_and_not_on_the_host() {
    // FR-009, FR-020: the project workspace is provisioned before the tool runs,
    // the command executes inside the sandbox, and a file created there does not
    // appear in the host working directory.
    let Some(runtime) = detect_container_runtime() else {
        eprintln!("skipping: no container runtime on PATH");
        return;
    };
    if !image_available(runtime, TEST_IMAGE) {
        return;
    }

    let ctx = ctx();
    let backend = ContainerBackend::from_descriptor(
        &descriptor(runtime.as_str(), Some(TEST_IMAGE)),
        &ctx.working_dir,
    );
    let container = backend.container_name().to_string();
    let volume = backend.volume_name().to_string();

    let (bash, bash_runs) = NamedTool::new("Bash");
    let marker = format!("CONTAINER_MARKER_{}.txt", std::process::id());

    // 1. Provision by running a shell command; it must print the workspace path
    //    and prove the host has no such marker.
    let output = ExecutionBackend::execute_tool(
        &backend,
        BackendToolCall {
            tool: &bash,
            input: json!({
                "command": "pwd; cat HOST_MARKER.txt 2>/dev/null || echo HOST_MARKER_NOT_VISIBLE"
            }),
            ctx: &ctx,
        },
    )
    .await
    .expect("the sandbox must run a bash command");
    assert!(
        output.content.contains("HOST_MARKER_NOT_VISIBLE"),
        "the host working directory must not be visible in the sandbox: {}",
        output.content
    );
    assert!(
        output.content.contains(CONTAINER_WORKSPACE),
        "cwd is the workspace"
    );
    assert_eq!(
        bash_runs.load(Ordering::SeqCst),
        0,
        "bash ran in the container"
    );

    // 2. Create a marker *inside* the sandbox and confirm it is not on the host.
    ExecutionBackend::execute_tool(
        &backend,
        BackendToolCall {
            tool: &bash,
            input: json!({ "command": format!("touch {CONTAINER_WORKSPACE}/{marker}") }),
            ctx: &ctx,
        },
    )
    .await
    .expect("touch inside the sandbox must succeed");

    let host_marker = ctx.working_dir.join(&marker);
    assert!(
        !host_marker.exists(),
        "the host working directory must not gain the sandbox file: {}",
        host_marker.display()
    );

    let listed = ExecutionBackend::execute_tool(
        &backend,
        BackendToolCall {
            tool: &bash,
            input: json!({ "command": format!("ls {CONTAINER_WORKSPACE}/{marker}") }),
            ctx: &ctx,
        },
    )
    .await
    .expect("the sandbox file must exist inside the container");
    assert!(
        listed.content.contains(&marker),
        "the file should exist inside the sandbox: {}",
        listed.content
    );

    remove_sandbox(runtime, &container, &volume);
}

#[tokio::test]
async fn sandbox_routes_file_tools_inside_the_container() {
    // FR-020, FR-035: the file/search subset runs inside the sandbox against the
    // mounted workspace and never touches the host working directory.
    let Some(runtime) = detect_container_runtime() else {
        eprintln!("skipping: no container runtime on PATH");
        return;
    };
    if !image_available(runtime, TEST_IMAGE) {
        return;
    }
    let ctx = ctx();
    let backend = ContainerBackend::from_descriptor(
        &descriptor(runtime.as_str(), Some(TEST_IMAGE)),
        &ctx.working_dir,
    );
    let container = backend.container_name().to_string();
    let volume = backend.volume_name().to_string();
    let name = format!("routed_{}.txt", std::process::id());
    let payload = "alpha\nneedle-in-haystack\nomega\n";

    // write -> read -> grep -> glob -> list, all sandbox-routed.
    let (write, _runs) = NamedTool::new("Write");
    ExecutionBackend::execute_tool(
        &backend,
        BackendToolCall {
            tool: &write,
            input: json!({ "path": name, "content": payload }),
            ctx: &ctx,
        },
    )
    .await
    .expect("write must be routed into the sandbox");

    // The host must not have gained the file: file tools are sandbox-routed.
    assert!(
        !ctx.working_dir.join(&name).exists(),
        "write must not touch the host working directory"
    );

    let (read, _runs) = NamedTool::new("read");
    let read_out = ExecutionBackend::execute_tool(
        &backend,
        BackendToolCall {
            tool: &read,
            input: json!({ "path": name }),
            ctx: &ctx,
        },
    )
    .await
    .expect("read must return the sandbox file");
    assert!(
        read_out.content.contains("needle-in-haystack"),
        "the content written inside the sandbox must round-trip: {}",
        read_out.content
    );

    let (grep, _runs) = NamedTool::new("Grep");
    let grep_out = ExecutionBackend::execute_tool(
        &backend,
        BackendToolCall {
            tool: &grep,
            input: json!({ "pattern": "needle-in-haystack" }),
            ctx: &ctx,
        },
    )
    .await
    .expect("grep must run inside the sandbox");
    assert!(
        grep_out.content.contains("needle-in-haystack"),
        "grep should find the in-sandbox pattern: {}",
        grep_out.content
    );

    let (glob, _runs) = NamedTool::new("Glob");
    let glob_out = ExecutionBackend::execute_tool(
        &backend,
        BackendToolCall {
            tool: &glob,
            input: json!({ "pattern": name }),
            ctx: &ctx,
        },
    )
    .await
    .expect("glob must run inside the sandbox");
    assert!(
        glob_out.content.contains(&name),
        "glob should match the in-sandbox file: {}",
        glob_out.content
    );

    remove_sandbox(runtime, &container, &volume);
}

#[tokio::test]
async fn sandbox_bash_still_enforces_the_seven_layer_validator() {
    // FR-002, FR-037: the host 7-layer validator gates the command before it
    // reaches the sandbox, so a banned command is rejected and never runs.
    let Some(runtime) = detect_container_runtime() else {
        eprintln!("skipping: no container runtime on PATH");
        return;
    };
    if !image_available(runtime, TEST_IMAGE) {
        return;
    }
    let ctx = ctx();
    let backend = ContainerBackend::from_descriptor(
        &descriptor(runtime.as_str(), Some(TEST_IMAGE)),
        &ctx.working_dir,
    );
    let container = backend.container_name().to_string();
    let volume = backend.volume_name().to_string();
    let (bash, _runs) = NamedTool::new("Bash");

    let err = ExecutionBackend::execute_tool(
        &backend,
        BackendToolCall {
            tool: &bash,
            input: json!({ "command": "mkfs.ext4 /dev/sda1" }),
            ctx: &ctx,
        },
    )
    .await
    .expect_err("a banned command must be rejected by the 7-layer validator");
    assert!(
        err.to_string().contains("7-layer"),
        "the rejection should cite the validator: {err}"
    );

    remove_sandbox(runtime, &container, &volume);
}

/// Two concurrent first dispatches provision the sandbox once. Without a lock
/// across the check / `rm -f` / `run` sequence both saw `Unprovisioned` and both
/// ran it, so one call's `rm -f` removed the container the other had just
/// started (or its `run` hit the name clash and left a sticky `Failed` state).
#[cfg(unix)]
#[tokio::test]
async fn concurrent_first_dispatches_provision_the_sandbox_once() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp")
        .join(format!("container-race-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let log = dir.join("calls.log");
    let _ = std::fs::remove_file(&log); // INTENTIONAL: a fresh log per run.
    // A scripted runtime: no container is running yet, `run` is slow enough for
    // the two dispatches to overlap, and `exec` succeeds.
    let script = format!(
        "#!/bin/sh\ncase \"$1\" in\n  container) exit 1 ;;\n  rm) echo rm >> '{log}'; exit 0 ;;\n  \
         run) echo run >> '{log}'; sleep 1; echo cid; exit 0 ;;\n  exec) echo hi; exit 0 ;;\nesac\nexit 0\n",
        log = log.display()
    );
    let runtime = dir.join("podman");
    std::fs::write(&runtime, script).expect("write scripted runtime");
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o755))
        .expect("make scripted runtime executable");

    let ctx = ctx();
    let backend = ContainerBackend::from_descriptor(
        &descriptor("podman", Some("example/image:latest")),
        &ctx.working_dir,
    )
    .with_runtime_path(runtime);
    let (bash, _) = NamedTool::new("Bash");
    let call = || {
        ExecutionBackend::execute_tool(
            &backend,
            BackendToolCall {
                tool: &bash,
                input: json!({ "command": "echo hi" }),
                ctx: &ctx,
            },
        )
    };

    let (first, second) = tokio::join!(call(), call());
    assert!(first.is_ok(), "first dispatch: {first:?}");
    assert!(second.is_ok(), "second dispatch: {second:?}");
    let calls = std::fs::read_to_string(&log).expect("runtime call log");
    assert_eq!(
        calls.lines().filter(|l| *l == "run").count(),
        1,
        "the sandbox must be started once, calls: {calls:?}"
    );
}

/// A fresh `target/temp/<name>-<pid>` scratch directory.
#[cfg(unix)]
fn scratch_dir(name: &str) -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp")
        .join(format!("{name}-{}", std::process::id()));
    // INTENTIONAL: a fresh scratch tree per run; absence is fine.
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

/// Write a scripted `podman` into `dir` and return its path. `arms` holds the
/// `case "$1"` arms.
#[cfg(unix)]
fn scripted_runtime(dir: &std::path::Path, arms: &str) -> std::path::PathBuf {
    let runtime = dir.join("podman");
    write_script(
        &runtime,
        &format!("#!/bin/sh\ncase \"$1\" in\n{arms}\nesac\nexit 0\n"),
    );
    runtime
}

/// Writes an executable `script` to `path`.
#[cfg(unix)]
fn write_script(path: &std::path::Path, script: &str) {
    use std::os::unix::fs::PermissionsExt as _;

    std::fs::write(path, script).expect("write script");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .expect("make script executable");
}

/// Dispatch `Bash` with `echo hi` through `backend` for `ctx`.
#[cfg(unix)]
async fn dispatch_bash(
    backend: &ContainerBackend,
    tool: &NamedTool,
    ctx: &ToolContext,
) -> anyhow::Result<ToolOutput> {
    ExecutionBackend::execute_tool(
        backend,
        BackendToolCall {
            tool,
            input: json!({ "command": "echo hi" }),
            ctx,
        },
    )
    .await
}

/// A failed `append_to_file` / `rm` inside the sandbox must fail the call. The
/// scripts used to end in `; echo ...`, so the shell exited 0 and the model was
/// told the write or delete had happened.
#[cfg(unix)]
#[tokio::test]
async fn container_append_and_rm_report_a_failed_shell_step() {
    // The runtime reports the container as running and runs `exec` scripts on
    // the host inside the scratch workspace, so the real shell exit status is
    // what `file_output` sees. The `rm` it finds first cannot delete anything, as
    // one in a read-only directory; that would not stop root.
    let dir = scratch_dir("container-exit-status");
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).expect("bin dir");
    write_script(
        &bin.join("rm"),
        "#!/bin/sh\necho 'rm: cannot remove: Permission denied' >&2\nexit 1\n",
    );
    let runtime = scripted_runtime(
        &dir,
        &format!(
            "  container) echo true; exit 0 ;;\n  exec) shift 2; PATH='{}':\"$PATH\" exec \"$@\" ;;",
            bin.display()
        ),
    );
    let workspace = dir.join("ws");
    std::fs::create_dir_all(workspace.join("adir")).expect("dir target for append");
    std::fs::create_dir_all(workspace.join("locked")).expect("locked dir");
    std::fs::write(workspace.join("locked/keep.txt"), "x").expect("file to rm");

    let ctx = ctx();
    let mut desc = descriptor("podman", Some("example/image:latest"));
    desc.workspace = Some(workspace.display().to_string());
    let backend =
        ContainerBackend::from_descriptor(&desc, &ctx.working_dir).with_runtime_path(runtime);

    let (append, _) = NamedTool::new("append_to_file");
    let appended = ExecutionBackend::execute_tool(
        &backend,
        BackendToolCall {
            tool: &append,
            input: json!({ "path": "adir", "content": "more" }),
            ctx: &ctx,
        },
    )
    .await;
    let (rm, _) = NamedTool::new("rm");
    let removed = ExecutionBackend::execute_tool(
        &backend,
        BackendToolCall {
            tool: &rm,
            input: json!({ "path": "locked/keep.txt" }),
            ctx: &ctx,
        },
    )
    .await;

    assert!(
        appended.is_err(),
        "append to a directory must fail: {appended:?}"
    );
    assert!(
        workspace.join("locked/keep.txt").exists() && removed.is_err(),
        "an rm that could not delete must fail: {removed:?}"
    );
}

/// A provisioning failure is replayed for the session that hit it (FR-031: the
/// turn fails, nothing runs on the host), but the backend is cached for the
/// whole process, so a new session must get a fresh provisioning attempt rather
/// than inherit the failure until restart.
#[cfg(unix)]
#[tokio::test]
async fn container_provision_failure_is_sticky_per_session_only() {
    let dir = scratch_dir("container-sticky");
    let marker = dir.join("fail-run");
    let log = dir.join("calls.log");
    std::fs::write(&marker, "").expect("failure marker");
    // `run` fails while the marker exists; no container is running.
    let runtime = scripted_runtime(
        &dir,
        &format!(
            "  container) exit 1 ;;\n  rm) exit 0 ;;\n  run) echo run >> '{log}'; \
             if [ -e '{marker}' ]; then echo 'pull timed out' >&2; exit 1; fi; echo cid; exit 0 ;;\n  \
             exec) echo hi; exit 0 ;;",
            log = log.display(),
            marker = marker.display()
        ),
    );

    let first = ctx();
    let mut second = ctx();
    second.session_id = "container-test-2".to_string();
    let backend = ContainerBackend::from_descriptor(
        &descriptor("podman", Some("example/image:latest")),
        &first.working_dir,
    )
    .with_runtime_path(runtime);
    let (bash, runs) = NamedTool::new("Bash");

    assert!(
        dispatch_bash(&backend, &bash, &first).await.is_err(),
        "first provision fails"
    );
    // The cause is fixed (e.g. the registry is reachable again).
    std::fs::remove_file(&marker).expect("clear failure marker");
    assert!(
        dispatch_bash(&backend, &bash, &first).await.is_err(),
        "the failing session replays its error"
    );
    let retried = dispatch_bash(&backend, &bash, &second).await;
    assert!(
        retried.is_ok(),
        "a new session must retry provisioning: {retried:?}"
    );
    assert_eq!(runs.load(Ordering::SeqCst), 0, "no host execution");
    let calls = std::fs::read_to_string(&log).expect("runtime call log");
    assert_eq!(calls.lines().count(), 2, "one failed and one fresh `run`");
}

/// A session's provisioning failure stays sticky for that session even after
/// another session retries: a second session failing must not replace the
/// first session's error, and a second session succeeding must not turn the
/// first session's next dispatch into a success.
#[cfg(unix)]
#[tokio::test]
async fn container_provision_failure_survives_another_sessions_retry() {
    let dir = scratch_dir("container-sticky-retry");
    let marker = dir.join("fail-run");
    // `run` fails with the marker's text while the marker exists.
    let runtime = scripted_runtime(
        &dir,
        &format!(
            "  container) exit 1 ;;\n  rm) exit 0 ;;\n  run) \
             if [ -e '{marker}' ]; then cat '{marker}' >&2; exit 1; fi; echo cid; exit 0 ;;\n  \
             exec) echo hi; exit 0 ;;",
            marker = marker.display()
        ),
    );

    let a = ctx();
    let mut b = ctx();
    b.session_id = "container-test-b".to_string();
    let mut c = ctx();
    c.session_id = "container-test-c".to_string();
    let backend = ContainerBackend::from_descriptor(
        &descriptor("podman", Some("example/image:latest")),
        &a.working_dir,
    )
    .with_runtime_path(runtime);
    let (bash, runs) = NamedTool::new("Bash");
    let err_text = |r: anyhow::Result<ToolOutput>| match r {
        Ok(out) => panic!("expected a provisioning error, got {out:?}"),
        Err(e) => e.to_string(),
    };

    std::fs::write(&marker, "failure-of-a").expect("marker a");
    let a_err = err_text(dispatch_bash(&backend, &bash, &a).await);
    assert!(a_err.contains("failure-of-a"), "a's own failure: {a_err}");

    std::fs::write(&marker, "failure-of-b").expect("marker b");
    let b_err = err_text(dispatch_bash(&backend, &bash, &b).await);
    assert!(b_err.contains("failure-of-b"), "b's own failure: {b_err}");
    let a_again = err_text(dispatch_bash(&backend, &bash, &a).await);
    assert!(
        a_again.contains("failure-of-a"),
        "a must replay its own failure, not b's: {a_again}"
    );

    std::fs::remove_file(&marker).expect("clear marker");
    let c_ok = dispatch_bash(&backend, &bash, &c).await;
    assert!(c_ok.is_ok(), "a new session provisions: {c_ok:?}");
    let a_after = dispatch_bash(&backend, &bash, &a).await;
    assert!(
        a_after.is_err_and(|e| e.to_string().contains("failure-of-a")),
        "a must still replay its failure after another session succeeds"
    );
    assert_eq!(runs.load(Ordering::SeqCst), 0, "no host execution");
}

/// A `Bash` timeout must kill the command *inside* the sandbox, not only the
/// host-side `exec` client (killing the client leaves the in-container process
/// running for the rest of the sandbox's life), and must report a timed-out
/// Bash failure with the partial output, as the local backend does.
#[cfg(unix)]
#[tokio::test]
async fn container_bash_timeout_kills_the_in_sandbox_command() {
    // `exec` runs the script on the host, standing in for the sandbox shell.
    let dir = scratch_dir("container-bash-timeout");
    let runtime = scripted_runtime(
        &dir,
        "  container) echo true; exit 0 ;;\n  exec) shift 2; exec \"$@\" ;;",
    );
    let workspace = dir.join("ws");
    std::fs::create_dir_all(&workspace).expect("workspace");

    let ctx = ctx();
    let mut desc = descriptor("podman", Some("example/image:latest"));
    desc.workspace = Some(workspace.display().to_string());
    let backend =
        ContainerBackend::from_descriptor(&desc, &ctx.working_dir).with_runtime_path(runtime);

    let (bash, _) = NamedTool::new("Bash");
    let result = ExecutionBackend::execute_tool(
        &backend,
        BackendToolCall {
            tool: &bash,
            input: json!({
                "command": "echo partial; sh -c 'echo $$ > pid; exec sleep 300'",
                "timeout": 1
            }),
            ctx: &ctx,
        },
    )
    .await;

    let pid = std::fs::read_to_string(workspace.join("pid")).expect("pid written");
    let proc_dir = std::path::Path::new("/proc").join(pid.trim());
    // A SIGKILLed process can linger briefly before it is reaped.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while proc_dir.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let survived = proc_dir.exists();
    if survived {
        // INTENTIONAL: clean up the leaked process before failing.
        let _ = std::process::Command::new("kill")
            .args(["-9", pid.trim()])
            .status();
    }
    assert!(!survived, "the in-sandbox command survived the timeout");
    let error = format!("{:#}", result.expect_err("a timeout is a Bash failure"));
    assert!(
        error.contains("timed out after 1 seconds") && error.contains("partial"),
        "timeout error must name the timeout and keep partial output: {error}"
    );
}

/// The watchdog's own exit can trail the kill it sends: the outer `wait` sees
/// the command die while the watchdog shell is still alive. That ordering must
/// still report a timeout, not the killed command's exit status 137. A
/// `setsid` shim keeps the watchdog alive for a second after its kill, so the
/// late ordering happens on every run instead of only on a loaded CI host.
#[cfg(unix)]
#[tokio::test]
async fn container_bash_timeout_reported_when_the_watchdog_exits_late() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = scratch_dir("container-bash-timeout-late-watchdog");
    let real_setsid = ["/usr/bin/setsid", "/bin/setsid"]
        .into_iter()
        .find(|p| std::path::Path::new(p).exists())
        .expect("setsid is installed");
    let shims = dir.join("shims");
    std::fs::create_dir_all(&shims).expect("shim dir");
    let shim = shims.join("setsid");
    std::fs::write(
        &shim,
        format!(
            "#!/bin/sh\n\
             if [ \"$1\" = sh ] && [ \"$2\" = -c ]; then\n\
             \x20 case \"$3\" in *'kill -KILL'*) exec {real_setsid} sh -c \"$3; sleep 1\" ;; esac\n\
             fi\n\
             exec {real_setsid} \"$@\"\n"
        ),
    )
    .expect("write setsid shim");
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).expect("chmod shim");
    let runtime = scripted_runtime(
        &dir,
        &format!(
            "  container) echo true; exit 0 ;;\n  exec) shift 2; PATH='{}':\"$PATH\" exec \"$@\" ;;",
            shims.display()
        ),
    );
    let workspace = dir.join("ws");
    std::fs::create_dir_all(&workspace).expect("workspace");

    let ctx = ctx();
    let mut desc = descriptor("podman", Some("example/image:latest"));
    desc.workspace = Some(workspace.display().to_string());
    let backend =
        ContainerBackend::from_descriptor(&desc, &ctx.working_dir).with_runtime_path(runtime);

    let (bash, _) = NamedTool::new("Bash");
    let result = ExecutionBackend::execute_tool(
        &backend,
        BackendToolCall {
            tool: &bash,
            input: json!({ "command": "echo partial; exec sleep 300", "timeout": 1 }),
            ctx: &ctx,
        },
    )
    .await;

    let error = format!("{:#}", result.expect_err("a timeout is a Bash failure"));
    assert!(
        error.contains("timed out after 1 seconds") && error.contains("partial"),
        "timeout error must name the timeout and keep partial output: {error}"
    );
}

/// A credential miss must fail provisioning before the sandbox is touched: a
/// running container's `rm -f` must not run when the credentials cannot be
/// resolved, so a failed spawn leaves the existing sandbox alive.
#[cfg(unix)]
#[tokio::test]
async fn container_credential_miss_does_not_remove_the_sandbox() {
    let dir = scratch_dir("container-cred-miss");
    let log = dir.join("calls.log");
    let runtime = scripted_runtime(
        &dir,
        &format!(
            "  container) echo container >> '{log}'; exit 1 ;;\n  \
               rm) echo rm >> '{log}'; exit 0 ;;\n  \
               run) echo run >> '{log}'; exit 0 ;;\n  \
               exec) echo hi; exit 0 ;;",
            log = log.display()
        ),
    );
    let ctx = ctx();
    let mut desc = descriptor("podman", Some("example/image:latest"));
    desc.credentials = vec!["missing-cred-name".to_string()];
    let backend =
        ContainerBackend::from_descriptor(&desc, &ctx.working_dir).with_runtime_path(runtime);
    let (bash, runs) = NamedTool::new("Bash");

    let err = dispatch_bash(&backend, &bash, &ctx)
        .await
        .expect_err("a missing credential must fail provisioning");
    assert!(
        err.to_string().contains("missing-cred-name"),
        "the failure names the credential: {err}"
    );
    let calls = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(
        !calls.lines().any(|line| line == "rm"),
        "the sandbox must not be removed on a credential miss: {calls:?}"
    );
    assert!(
        !calls.lines().any(|line| line == "run"),
        "no sandbox may be started without its credential: {calls:?}"
    );
    assert_eq!(runs.load(Ordering::SeqCst), 0, "no host execution");
}

/// The credential-reuse gate compares both the credential name and its value:
/// a container carrying a rotated or absent value must be replaced, never
/// reused (FR-010).
#[test]
fn secret_names_match_requires_the_exact_name_and_value() {
    use codemason_agent::backend::{ResolvedSecret, secrets::secret_names_match};
    let secret = |name: &str, value: &str| ResolvedSecret {
        name: name.to_string(),
        value: value.to_string(),
    };

    let secrets = vec![secret("API_KEY", "value-1")];
    assert!(secret_names_match(
        "PATH=/usr/bin\nAPI_KEY=value-1\nHOME=/root\n",
        &secrets
    ));
    assert!(
        !secret_names_match("API_KEY=value-old\n", &secrets),
        "a stale value must not be reused"
    );
    assert!(
        !secret_names_match("API_KEY_EXTRA=value-1\n", &secrets),
        "a name that is a prefix of another name must not match"
    );
    assert!(
        !secret_names_match("PATH=/usr/bin\n", &secrets),
        "an absent credential must not match"
    );
}

/// A running container whose environment lacks the descriptor's credential is
/// replaced (rm then run), while one that already carries it is reused.
#[cfg(unix)]
#[tokio::test]
async fn container_credential_reuse_gate_replaces_a_stale_container() {
    use codemason_agent::backend::MapSecretResolver;

    let run_case = |name: &'static str, env_line: &'static str| async move {
        let dir = scratch_dir(name);
        let log = dir.join("calls.log");
        let runtime = scripted_runtime(
            &dir,
            &format!(
                "  container) case \"$4\" in '{{{{.State.Running}}}}') echo true ;; \
                   *) printf '%s\\n' '{env_line}' ;; esac; exit 0 ;;\n  \
                   rm) echo rm >> '{log}'; exit 0 ;;\n  \
                   run) echo run >> '{log}'; echo cid; exit 0 ;;\n  \
                   exec) echo hi; exit 0 ;;",
                log = log.display()
            ),
        );
        let ctx = ctx();
        let mut desc = descriptor("podman", Some("example/image:latest"));
        desc.credentials = vec!["EXAMPLE_API_KEY".to_string()];
        let resolver = MapSecretResolver::default().with("EXAMPLE_API_KEY", "fresh-value");
        let backend = ContainerBackend::from_descriptor(&desc, &ctx.working_dir)
            .with_runtime_path(runtime)
            .with_secret_resolver(Arc::new(resolver));
        let (bash, _) = NamedTool::new("Bash");
        dispatch_bash(&backend, &bash, &ctx)
            .await
            .expect("the dispatch must succeed");
        std::fs::read_to_string(&log).unwrap_or_default()
    };

    let stale = run_case("container-cred-gate-stale", "EXAMPLE_API_KEY=stale-value").await;
    assert!(
        stale.lines().any(|line| line == "rm") && stale.lines().any(|line| line == "run"),
        "a container with a stale credential must be replaced: {stale:?}"
    );

    let matching = run_case("container-cred-gate-match", "EXAMPLE_API_KEY=fresh-value").await;
    assert!(
        !matching.lines().any(|line| line == "rm") && !matching.lines().any(|line| line == "run"),
        "a container already carrying the credential must be reused: {matching:?}"
    );
}

/// The 7-layer validator's directory-escape check judges `cd` against the
/// container workspace the command actually runs in, not the host working dir.
#[cfg(unix)]
#[tokio::test]
async fn container_bash_validates_against_the_sandbox_workspace() {
    let dir = scratch_dir("container-validator-workspace");
    let runtime = scripted_runtime(
        &dir,
        "  container) echo true; exit 0 ;;\n  exec) echo hi; exit 0 ;;",
    );
    let workspace = dir.join("ws");
    std::fs::create_dir_all(workspace.join("sub")).expect("workspace subdir");
    let host_dir = scratch_dir("container-validator-host");
    std::fs::create_dir_all(host_dir.join("sub")).expect("host subdir");

    let ctx = ctx();
    let mut desc = descriptor("podman", Some("example/image:latest"));
    desc.workspace = Some(workspace.display().to_string());
    let backend =
        ContainerBackend::from_descriptor(&desc, &ctx.working_dir).with_runtime_path(runtime);
    let (bash, _) = NamedTool::new("Bash");

    let in_workspace = format!("cd {}/sub && ls", workspace.display());
    let result = ExecutionBackend::execute_tool(
        &backend,
        BackendToolCall {
            tool: &bash,
            input: json!({ "command": in_workspace }),
            ctx: &ctx,
        },
    )
    .await;
    assert!(
        result.is_ok(),
        "an in-container `cd` into the workspace must be allowed: {result:?}"
    );

    let on_host = format!("cd {}/sub && ls", host_dir.display());
    let err = ExecutionBackend::execute_tool(
        &backend,
        BackendToolCall {
            tool: &bash,
            input: json!({ "command": on_host }),
            ctx: &ctx,
        },
    )
    .await
    .expect_err("a host path outside the sandbox workspace must be rejected");
    assert!(
        err.to_string().contains("7-layer"),
        "the rejection comes from the 7-layer validator: {err}"
    );
}

/// The resolved secret reaches the runtime's environment, never its argv.
#[cfg(unix)]
#[tokio::test]
async fn container_provision_passes_secret_through_the_runtime_environment() {
    use codemason_agent::backend::MapSecretResolver;

    let dir = scratch_dir("container-secret-env");
    let argv_log = dir.join("argv.log");
    let env_log = dir.join("env.log");
    let runtime = scripted_runtime(
        &dir,
        &format!(
            "  container) exit 1 ;;\n  \
               rm) exit 0 ;;\n  \
               run) for a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{argv}'; \
                    printf '%s' \"$EXAMPLE_API_KEY\" > '{env}'; echo cid; exit 0 ;;\n  \
               exec) echo hi; exit 0 ;;",
            argv = argv_log.display(),
            env = env_log.display()
        ),
    );
    let ctx = ctx();
    let mut desc = descriptor("podman", Some("example/image:latest"));
    desc.credentials = vec!["EXAMPLE_API_KEY".to_string()];
    let resolver = MapSecretResolver::default().with("EXAMPLE_API_KEY", "top-secret-value");
    let backend = ContainerBackend::from_descriptor(&desc, &ctx.working_dir)
        .with_runtime_path(runtime)
        .with_secret_resolver(Arc::new(resolver));
    let (bash, _) = NamedTool::new("Bash");
    dispatch_bash(&backend, &bash, &ctx)
        .await
        .expect("provisioning must succeed");

    let argv = std::fs::read_to_string(&argv_log).expect("argv log");
    assert!(
        !argv.contains("top-secret-value"),
        "the secret value must never be on the runtime's command line: {argv:?}"
    );
    assert!(
        argv.lines().any(|line| line == "-e") && argv.lines().any(|line| line == "EXAMPLE_API_KEY"),
        "the runtime is told the credential's name: {argv:?}"
    );
    assert_eq!(
        std::fs::read_to_string(&env_log).expect("env log"),
        "top-secret-value",
        "the value is passed through the runtime child's environment"
    );
}

/// A large routed `Write` sends its base64 payload on stdin so the `exec`
/// argument list stays bounded; inline content exceeded Linux's 128 KiB
/// `MAX_ARG_STRLEN` and failed to spawn.
#[cfg(unix)]
#[tokio::test]
async fn container_write_transports_large_content_on_stdin() {
    let script = codemason_agent::backend::container::container_script_for_test(
        "Write",
        &json!({ "path": "big.txt", "content": "payload" }),
        CONTAINER_WORKSPACE,
    )
    .expect("the Write script builds")
    .expect("Write is routed");
    let encoded = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, b"payload");
    assert!(
        !script.script.contains(&encoded),
        "the payload must not be embedded in the exec script: {}",
        script.script
    );
    assert_eq!(
        script.stdin.as_deref(),
        Some(encoded.as_str()),
        "the payload travels on stdin"
    );

    let dir = scratch_dir("container-write-stdin");
    let len_log = dir.join("script-len.log");
    let runtime = scripted_runtime(
        &dir,
        &format!(
            "  container) echo true; exit 0 ;;\n  \
               exec) shift 2; printf '%s' \"${{#3}}\" > '{log}'; exec \"$@\" ;;",
            log = len_log.display()
        ),
    );
    let workspace = dir.join("ws");
    std::fs::create_dir_all(&workspace).expect("workspace");
    let ctx = ctx();
    let mut desc = descriptor("podman", Some("example/image:latest"));
    desc.workspace = Some(workspace.display().to_string());
    let backend =
        ContainerBackend::from_descriptor(&desc, &ctx.working_dir).with_runtime_path(runtime);
    let (write, _) = NamedTool::new("Write");
    let content = "x".repeat(200 * 1024);
    let result = ExecutionBackend::execute_tool(
        &backend,
        BackendToolCall {
            tool: &write,
            input: json!({ "path": "big.txt", "content": content }),
            ctx: &ctx,
        },
    )
    .await;
    assert!(
        result.is_ok(),
        "a 200 KiB write must not exceed the argument limit: {result:?}"
    );
    let script_len: usize = std::fs::read_to_string(&len_log)
        .expect("script length log")
        .parse()
        .expect("script length");
    assert!(
        script_len < 4096,
        "the exec script must stay bounded, got {script_len} bytes"
    );
    let written = std::fs::read_to_string(workspace.join("big.txt")).expect("the file was written");
    assert_eq!(written.len(), content.len());
}

/// The generated sandbox scripts are asserted directly: the exact `sed` range,
/// the `-name` vs `-path` glob predicate, and POSIX single-quote escaping for a
/// path containing a quote.
#[test]
fn routed_tool_scripts_are_exact() {
    use codemason_agent::backend::container::container_script_for_test;

    let read = container_script_for_test(
        "read",
        &json!({ "path": "src/lib.rs", "start_line": 2, "num_lines": 3 }),
        CONTAINER_WORKSPACE,
    )
    .expect("read script builds")
    .expect("read is routed");
    assert_eq!(
        read.script,
        "f='/projects/src/lib.rs'; if [ ! -e \"$f\" ]; then echo \"Error: no such file: $f\"; exit 1; fi; if [ -d \"$f\" ]; then echo \"Error: $f is a directory\"; exit 1; fi; total=$(wc -l < \"$f\"); echo \"File: $f (lines 2-4 of $total)\"; sed -n '2,4p' \"$f\""
    );
    assert!(read.stdin.is_none());

    // A quote in a path is escaped for `sh -lc` so it cannot break out of the
    // single-quoted argument.
    let quoted = container_script_for_test(
        "Glob",
        &json!({ "pattern": "*.rs", "path": "src/o'brien" }),
        CONTAINER_WORKSPACE,
    )
    .expect("glob script builds")
    .expect("Glob is routed");
    assert!(
        quoted.script.contains("-name '*.rs'"),
        "a bare final segment selects -name: {}",
        quoted.script
    );
    assert!(
        quoted.script.contains("'/projects/src/o'\\''brien'"),
        "the single quote is escaped: {}",
        quoted.script
    );

    // A pattern whose tail has a separator selects -path, matched from the base.
    let path_glob = container_script_for_test(
        "Glob",
        &json!({ "pattern": "src/**/sub/*.ts", "path": "src" }),
        CONTAINER_WORKSPACE,
    )
    .expect("glob script builds")
    .expect("Glob is routed");
    assert!(
        path_glob.script.contains("-path '/projects/src/sub/*.ts'"),
        "a tail with `/` selects -path: {}",
        path_glob.script
    );

    let grep = container_script_for_test(
        "Grep",
        &json!({ "pattern": "needle", "path": "src", "case_insensitive": true, "include": "*.rs" }),
        CONTAINER_WORKSPACE,
    )
    .expect("grep script builds")
    .expect("Grep is routed");
    assert!(
        grep.script
            .contains("grep -rIni --include='*.rs' -e 'needle' '/projects/src'"),
        "grep flags, include and pattern are quoted as expected: {}",
        grep.script
    );
}
