//! The Kubernetes cluster client against a real cluster made with `kind`
//! (`docs/k8splan.md`, Task 4).
//!
//! The tests are ignored by default. They need `KUBECONFIG` and
//! `CODEMASON_TEST_KUBE_CONTEXT`, refuse a context that does not start with
//! `kind-`, and work in a namespace of their own that is deleted at the end,
//! also when the test fails. They need `kubectl` for that namespace.

use std::collections::HashMap;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use codemason_agent::backend::hosted::inventory::{CleanupLimits, Owner};
use codemason_agent::backend::hosted::janitor::{CleanupReport, cleanup_pass};
use codemason_agent::backend::hosted::{connect_host, object_name};
use codemason_agent::backend::kubernetes::{
    ClusterApi, ClusterError, KubernetesBackend, SandboxSpec, connect, pod as sandbox_pod, secret,
    volume,
};
use codemason_agent::backend::{
    BackendRegistry, BackendToolCall, ExecutionBackend, HealthState, MapSecretResolver,
    ResolvedSecret, SandboxCommand, resolve_backend_with_secrets,
};
use codemason_agent::storage::Storage;
use codemason_config::{BackendConfig, Config, KubernetesBackendConfig};
use codemason_storage::storage::SessionKind;
use k8s_openapi::api::core::v1::Pod;
use serde_json::{Value, json};

use crate::test_kubernetes_api::{Env, Proxy};
use crate::test_sandbox_dispatch::{NamedTool, ctx};

const IMAGE: &str = "docker.io/library/alpine:3.22";
const START_LIMIT: Duration = Duration::from_secs(120);

/// The test context, which must belong to a `kind` cluster. Without
/// `KUBECONFIG` the tests would read the user's own `~/.kube/config`.
fn context() -> String {
    assert!(
        std::env::var_os("KUBECONFIG").is_some_and(|files| !files.is_empty()),
        "set KUBECONFIG to the kind cluster's own file"
    );
    let context = std::env::var("CODEMASON_TEST_KUBE_CONTEXT")
        .expect("set CODEMASON_TEST_KUBE_CONTEXT and KUBECONFIG");
    assert!(context.starts_with("kind-"), "refusing context {context}");
    context
}

fn kubectl(args: &[&str]) {
    let output = Command::new("kubectl")
        .args(["--context", &context()])
        .args(args)
        .output()
        .expect("run kubectl");
    assert!(
        output.status.success(),
        "kubectl {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The test context's part of the kubeconfig, with its login.
fn kubeconfig() -> Value {
    let view = Command::new("kubectl")
        .args(["--context", &context()])
        .args(["config", "view", "--raw", "--minify", "-o", "json"])
        .output()
        .unwrap();
    serde_json::from_slice(&view.stdout).unwrap()
}

/// A namespace that is deleted when dropped.
struct Namespace {
    name: String,
}

impl Namespace {
    fn new() -> Self {
        let name = format!("cdmn-test-{}", uuid::Uuid::new_v4().simple());
        kubectl(&["create", "namespace", &name]);
        // The API server refuses pods until the account controller has run.
        let deadline = Instant::now() + START_LIMIT;
        let namespace = Self { name };
        while !Command::new("kubectl")
            .args(["--context", &context(), "-n", &namespace.name])
            .args(["get", "serviceaccount", "default"])
            .output()
            .expect("run kubectl")
            .status
            .success()
        {
            assert!(Instant::now() < deadline, "no default service account");
            std::thread::sleep(Duration::from_millis(200));
        }
        namespace
    }

    fn settings(&self) -> KubernetesBackendConfig {
        KubernetesBackendConfig {
            context: context(),
            namespace: self.name.clone(),
            ..KubernetesBackendConfig::default()
        }
    }

    async fn client(&self) -> Arc<dyn ClusterApi> {
        connect(&self.settings()).await.unwrap()
    }
}

impl Drop for Namespace {
    fn drop(&mut self) {
        // Not `kubectl()`: a panic while a failed test unwinds would abort.
        let deleted = Command::new("kubectl")
            .args(["--context", &context()])
            .args(["delete", "namespace", &self.name, "--wait=false"])
            .output();
        if !deleted.is_ok_and(|output| output.status.success()) {
            eprintln!("namespace {} was not deleted", self.name);
        }
    }
}

/// A pod with one container `sandbox` that runs `command`.
fn pod(name: &str, image: &str, command: &[&str]) -> Pod {
    serde_json::from_value(json!({
        "metadata": {"name": name, "labels": {"test": name}},
        "spec": {
            "restartPolicy": "Never",
            "terminationGracePeriodSeconds": 0,
            "containers": [{"name": "sandbox", "image": image, "command": command}],
        },
    }))
    .unwrap()
}

fn phase(pod: &Pod) -> Option<&str> {
    pod.status.as_ref()?.phase.as_deref()
}

async fn wait_for(cluster: &dyn ClusterApi, name: &str, wanted: &str) {
    let deadline = Instant::now() + START_LIMIT;
    loop {
        let pod = cluster.pod(name).await.unwrap().expect("the pod exists");
        if phase(&pod) == Some(wanted) {
            return;
        }
        assert!(Instant::now() < deadline, "{name}: {:?}", pod.status);
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

async fn running_pod(cluster: &dyn ClusterApi, name: &str) -> Pod {
    let made = cluster
        .create_pod(&pod(name, IMAGE, &["sleep", "600"]))
        .await
        .unwrap();
    wait_for(cluster, name, "Running").await;
    made
}

fn command(script: &str) -> SandboxCommand<'_> {
    SandboxCommand {
        script,
        stdin: None,
        timeout: Duration::from_secs(60),
    }
}

#[tokio::test]
#[ignore = "needs a kind cluster"]
async fn live_exec() {
    let namespace = Namespace::new();
    let cluster = namespace.client().await;
    running_pod(&*cluster, "box").await;

    let output = cluster
        .exec("box", command("echo out; echo err >&2; exit 3"))
        .await
        .unwrap();
    assert_eq!(output.exit_code, Some(3));
    assert_eq!(output.stdout, b"out\n");
    assert_eq!(output.stderr, b"err\n");

    let input = "0123456789abcdef".repeat(64 * 1024);
    let echoed = SandboxCommand {
        stdin: Some(&input),
        ..command("cat")
    };
    let started = Instant::now();
    let output = cluster.exec("box", echoed).await.unwrap();
    eprintln!("1 MiB there and back: {:?}", started.elapsed());
    assert_eq!(output.exit_code, Some(0));
    assert!(
        output.stdout == input.as_bytes(),
        "{} bytes",
        output.stdout.len()
    );

    // The end of the input reaches the command, or `base64` never finishes.
    let written = SandboxCommand {
        stdin: Some("aGVsbG8="),
        ..command("base64 -d > /tmp/f && cat /tmp/f")
    };
    assert_eq!(cluster.exec("box", written).await.unwrap().stdout, b"hello");

    // A command that never reads its input ends all the same.
    let unread = SandboxCommand {
        stdin: Some(&input),
        ..command("exit 4")
    };
    assert_eq!(
        cluster.exec("box", unread).await.unwrap().exit_code,
        Some(4)
    );

    // A script travels in the address of the request, so its length matters.
    let script = |kib: usize| format!("true {}; echo end", "x".repeat(kib * 1024));
    let output = cluster.exec("box", command(&script(60))).await.unwrap();
    assert_eq!(output.stdout, b"end\n");
    let refused = cluster.exec("box", command(&script(70))).await.unwrap_err();
    assert!(refused.to_string().contains("too long"), "{refused}");
}

/// Requests and commands, which use a websocket, go through a proxy.
#[tokio::test]
#[ignore = "needs a kind cluster"]
#[allow(clippy::await_holding_lock)] // The environment must stay as it is.
async fn live_proxy() {
    let namespace = Namespace::new();
    let proxy = Proxy::start(None).await;
    let dir = crate::test_temp_dir().unwrap();
    let file = dir.path().join("kubeconfig");
    let mut config = kubeconfig();
    let address = format!("http://me:fixture@{}", proxy.address);
    let cluster = &mut config["clusters"][0]["cluster"];
    let server = cluster["server"].as_str().unwrap();
    let port = server.rsplit(':').next().unwrap().to_string();
    // Without the proxy there is no way to this host.
    cluster["server"] = json!(format!("https://cluster.invalid:{port}"));
    cluster["tls-server-name"] = json!("localhost");
    cluster["proxy-url"] = json!(address);
    std::fs::write(&file, config.to_string()).unwrap();
    let settings = KubernetesBackendConfig {
        kubeconfig: Some(file.display().to_string()),
        ..namespace.settings()
    };
    let _env = Env::with(&[]);
    let cluster = connect(&settings).await.unwrap();
    running_pod(&*cluster, "box").await;
    let input = "0123456789abcdef".repeat(64 * 1024);
    let echoed = SandboxCommand {
        stdin: Some(&input),
        ..command("cat; exit 3")
    };
    let output = cluster.exec("box", echoed).await.unwrap();
    assert_eq!(output.exit_code, Some(3));
    assert!(output.stdout == input.as_bytes());
    let heads = proxy.heads();
    eprintln!("tunnels: {}, the first: {}", heads.len(), heads[0]);
    let request = format!("CONNECT cluster.invalid:{port} ");
    assert!(heads.iter().all(|head| head.starts_with(&request)));
}

/// The time limit holds while input is still being written.
#[tokio::test]
#[ignore = "needs a kind cluster"]
async fn live_exec_times_out() {
    let namespace = Namespace::new();
    let cluster = namespace.client().await;
    running_pod(&*cluster, "box").await;
    let input = "x".repeat(64 * 1024 * 1024);
    let stalled = SandboxCommand {
        script: "sleep 60",
        stdin: Some(&input),
        timeout: Duration::from_secs(3),
    };
    let started = Instant::now();
    let result = cluster.exec("box", stalled).await;
    assert_eq!(result, Err(ClusterError::Timeout(3)));
    assert!(started.elapsed() < Duration::from_secs(10));
}

/// Which failures prove that the command never began.
#[tokio::test]
#[ignore = "needs a kind cluster"]
async fn live_exec_failures() {
    let namespace = Namespace::new();
    let cluster = namespace.client().await;

    let result = cluster.exec("nobody", command("id")).await;
    eprintln!("no pod: {result:?}");
    assert!(matches!(result, Err(ClusterError::NotStarted(_))));

    let never = pod("pending", "localhost/no/such:1", &["sleep", "600"]);
    cluster.create_pod(&never).await.unwrap();
    let result = cluster.exec("pending", command("id")).await;
    eprintln!("pending pod: {result:?}");
    assert!(matches!(result, Err(ClusterError::NotStarted(_))));

    cluster
        .create_pod(&pod("done", IMAGE, &["true"]))
        .await
        .unwrap();
    wait_for(&*cluster, "done", "Succeeded").await;
    let result = cluster.exec("done", command("id")).await;
    eprintln!("finished pod: {result:?}");
    assert!(matches!(result, Err(ClusterError::NotStarted(_))));

    // The pause image holds one program and no shell.
    let bare = pod("bare", "registry.k8s.io/pause:3.10", &["/pause"]);
    cluster.create_pod(&bare).await.unwrap();
    wait_for(&*cluster, "bare", "Running").await;
    let result = cluster.exec("bare", command("id")).await;
    eprintln!("no sh: {result:?}");
    assert!(matches!(result, Err(ClusterError::NotStarted(_))));

    let doomed = running_pod(&*cluster, "doomed").await;
    let uid = doomed.metadata.uid.unwrap();
    let kill = async {
        tokio::time::sleep(Duration::from_secs(2)).await;
        cluster.delete_pod("doomed", &uid).await.unwrap();
    };
    let (result, ()) = tokio::join!(cluster.exec("doomed", command("echo hi; sleep 60")), kill);
    eprintln!("killed during the command: {result:?}");
    let output = result.unwrap();
    assert_eq!(
        (output.exit_code, &output.stdout[..]),
        (Some(137), &b"hi\n"[..])
    );
}

#[tokio::test]
#[ignore = "needs a kind cluster"]
async fn live_objects() {
    let namespace = Namespace::new();
    let cluster = namespace.client().await;
    assert_eq!(cluster.missing_permissions().await, Ok(vec![]));

    assert_eq!(cluster.pod("box").await, Ok(None));
    let first = pod("box", IMAGE, &["sleep", "600"]);
    let first = cluster.create_pod(&first).await.unwrap();
    let uid = first.metadata.uid.unwrap();
    assert_eq!(cluster.pods("test=box").await.unwrap().len(), 1);
    assert_eq!(cluster.pods("test=other").await.unwrap().len(), 0);

    // Another object of the same name survives, and that is no error.
    cluster.delete_pod("box", "another-uid").await.unwrap();
    let kept = cluster.pod("box").await.unwrap().unwrap();
    assert_eq!(kept.metadata.deletion_timestamp, None);

    let spec = SandboxSpec {
        installation: "inst-1".to_string(),
        backend_id: "dev".to_string(),
        session_id: "s".to_string(),
        image: IMAGE.to_string(),
        workspace: "/projects".to_string(),
        credential_names: vec![],
        cluster: namespace.settings(),
    };
    let values = [ResolvedSecret {
        name: "T".to_string(),
        value: "v".to_string(),
    }];
    let made = secret(&spec, &uid, &values);
    let name = made.metadata.name.clone().unwrap();
    assert!(cluster.secret(&name).await.unwrap().is_none());
    cluster.create_secret(&made).await.unwrap();
    let found = cluster.secret(&name).await.unwrap().unwrap();
    assert_eq!(found.data, made.data);

    cluster.create_volume(&volume(&spec)).await.unwrap();
    let ended_at = async || {
        let claim = cluster.volume(&name).await.unwrap().unwrap();
        let annotations = claim.metadata.annotations.unwrap();
        assert!(annotations.contains_key("codemason.dev/session-id"));
        annotations.get("codemason.dev/ended-at").cloned()
    };
    let version = async || {
        let claim = cluster.volume(&name).await.unwrap().unwrap();
        claim.metadata.resource_version.unwrap()
    };
    let claim_uid = cluster.volume(&name).await.unwrap().unwrap().metadata.uid;
    let claim_uid = claim_uid.unwrap();
    let mark = async |uid: &str, version: Option<&str>, at| {
        cluster.set_ended_at(&name, uid, version, at).await
    };
    mark(&claim_uid, None, None).await.unwrap();
    assert_eq!(ended_at().await, None);
    let now = chrono::Utc::now();
    // The cluster itself still changes a volume that was just made.
    let mut old_version = version().await;
    while let Err(error) = mark(&claim_uid, Some(&old_version), Some(now)).await {
        let newer = version().await;
        assert_ne!(newer, old_version, "{error}");
        old_version = newer;
    }
    let mark_text = ended_at().await.unwrap();
    assert_eq!(
        mark_text
            .parse::<chrono::DateTime<chrono::Utc>>()
            .unwrap()
            .timestamp(),
        now.timestamp()
    );
    // Another object, or one that changed since it was read, stays as it is.
    let refused = mark("another-uid", None, None).await;
    eprintln!("mark, other uid: {refused:?}");
    assert!(matches!(refused, Err(ClusterError::Rejected(_))));
    let refused = mark(&claim_uid, Some(&old_version), None).await;
    eprintln!("mark, old version: {refused:?}");
    assert_eq!(refused, Err(ClusterError::Changed));
    let refused = cluster
        .delete_volume(&name, &claim_uid, Some(&old_version))
        .await;
    eprintln!("delete, old version: {refused:?}");
    assert_eq!(refused, Err(ClusterError::Changed));
    let gone = cluster
        .set_ended_at("nothing", &claim_uid, None, None)
        .await;
    assert_eq!(gone, Err(ClusterError::Changed));
    assert_eq!(ended_at().await, Some(mark_text));
    mark(&claim_uid, None, None).await.unwrap();
    assert_eq!(ended_at().await, None);

    let claim = cluster
        .volumes("codemason.dev/installation=inst-1")
        .await
        .unwrap();
    assert_eq!(claim[0].metadata.uid.as_ref(), Some(&claim_uid));
    cluster
        .delete_volume(&name, "another-uid", None)
        .await
        .unwrap();
    let kept = cluster.volume(&name).await.unwrap().unwrap();
    assert_eq!(kept.metadata.deletion_timestamp, None);
    cluster
        .delete_volume(&name, &claim_uid, None)
        .await
        .unwrap();
    cluster
        .delete_volume("nothing", &claim_uid, None)
        .await
        .unwrap();

    cluster.delete_pod("box", &uid).await.unwrap();
    let deadline = Instant::now() + START_LIMIT;
    while cluster.pod("box").await.unwrap().is_some() {
        assert!(Instant::now() < deadline, "the pod was not deleted");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// An account that may only read pods lacks the rest of spec section 8.
#[tokio::test]
#[ignore = "needs a kind cluster"]
async fn live_missing_permissions_and_login_program() {
    let namespace = Namespace::new();
    let name = namespace.name.as_str();
    kubectl(&["-n", name, "create", "serviceaccount", "reader"]);
    kubectl(&[
        "-n",
        name,
        "create",
        "role",
        "reader",
        "--verb=get,list",
        "--resource=pods",
    ]);
    let account = format!("--serviceaccount={name}:reader");
    kubectl(&[
        "-n",
        name,
        "create",
        "rolebinding",
        "reader",
        "--role=reader",
        &account,
    ]);

    // The login program asks the cluster for a short-lived token itself.
    let dir = crate::test_temp_dir().unwrap();
    let program = dir.path().join("login.sh");
    let context = context();
    std::fs::write(
        &program,
        format!(
            "token=$(kubectl --context {context} -n {name} create token reader --duration=10m) || exit 1\n\
             printf '{{\"apiVersion\":\"client.authentication.k8s.io/v1\",\
             \"kind\":\"ExecCredential\",\"status\":{{\"token\":\"%s\"}}}}' \"$token\"\n"
        ),
    )
    .unwrap();
    let mut config = kubeconfig();
    config["users"][0]["user"] = json!({"exec": {
        "apiVersion": "client.authentication.k8s.io/v1",
        "command": "sh",
        "args": [program],
        "interactiveMode": "IfAvailable",
    }});
    let file = dir.path().join("kubeconfig");
    std::fs::write(&file, config.to_string()).unwrap();

    let settings = KubernetesBackendConfig {
        kubeconfig: Some(file.display().to_string()),
        ..namespace.settings()
    };
    let cluster = connect(&settings).await.unwrap();
    assert_eq!(cluster.pods("").await.unwrap().len(), 0);
    let missing = cluster.missing_permissions().await.unwrap();
    eprintln!("missing: {missing:?}");
    assert_eq!(missing.len(), 12);
    assert!(missing.contains(&"create pods/exec".to_string()));
    assert!(!missing.contains(&"get pods".to_string()));
    let refused = cluster.create_pod(&pod("box", IMAGE, &["true"])).await;
    assert!(
        matches!(refused, Err(ClusterError::Denied(_))),
        "{refused:?}"
    );
}

/// A session's tools share one pod and its workspace, from the first call on.
#[tokio::test]
#[ignore = "needs a kind cluster"]
async fn live_backend() {
    const TOKEN: &str = "fixture-credential-value";
    let namespace = Namespace::new();
    // Spec section 13: the pod is accepted under the strictest standard.
    kubectl(&[
        "label",
        "namespace",
        &namespace.name,
        "pod-security.kubernetes.io/enforce=restricted",
    ]);
    let storage = Storage::open_in_memory().unwrap();
    storage.create_session("live", "/work").unwrap();
    let descriptor = BackendConfig {
        id: "dev".to_string(),
        kind: "kubernetes".to_string(),
        image: Some(IMAGE.to_string()),
        credentials: vec!["LIVE_TOKEN".to_string()],
        kubernetes: Some(namespace.settings()),
        ..BackendConfig::default()
    };
    let storage = Arc::new(storage);
    let backend = |token: &str| {
        KubernetesBackend::new(
            &descriptor,
            "inst-live".to_string(),
            Some(Arc::clone(&storage)),
            Arc::new(MapSecretResolver::default().with("LIVE_TOKEN", token)),
        )
    };
    let mut ctx = ctx();
    ctx.session_id = "live".to_string();
    let run = async |backend: &KubernetesBackend, tool: &'static str, input: Value| {
        let tool = NamedTool::new(tool);
        let call = BackendToolCall {
            tool: &tool,
            input,
            ctx: &ctx,
        };
        backend.execute_tool(call).await.unwrap()
    };

    let first = backend(TOKEN);
    let started = Instant::now();
    let script = "hostname; id -u; id -g; echo $HOME; echo ${#LIVE_TOKEN}";
    let output = run(&first, "Bash", json!({"command": script})).await;
    eprintln!("first call: {:?}\n{}", started.elapsed(), output.content);
    let metadata = output.metadata.unwrap();
    let pod = metadata["container"].as_str().unwrap();
    let expected = format!("{pod}\n1000\n1000\n/tmp\n{}\n", TOKEN.len());
    assert!(output.content.contains(&expected), "{}", output.content);

    let text = "line one\n  $HOME 'two'\n";
    let file = json!({"path": "notes/a.txt", "content": text});
    run(&first, "Write", file).await;
    let read = run(&first, "read", json!({"path": "notes/a.txt"})).await;
    assert!(read.content.contains(text.trim_end()), "{}", read.content);
    let output = run(&first, "Bash", json!({"command": "cat notes/a.txt"})).await;
    assert!(output.content.contains(text), "{}", output.content);

    // A new credential value replaces the pod, and the workspace stays.
    let second = backend("another-fixture-value");
    let started = Instant::now();
    let script = "echo ${#LIVE_TOKEN}; cat notes/a.txt";
    let output = run(&second, "Bash", json!({"command": script})).await;
    eprintln!("replaced: {:?}", started.elapsed());
    let expected = format!("21\n{text}");
    assert!(output.content.contains(&expected), "{}", output.content);

    // A pod that vanished between two calls is replaced.
    let cluster = namespace.client().await;
    let uid = cluster.pod(pod).await.unwrap().unwrap().metadata.uid;
    cluster.delete_pod(pod, &uid.unwrap()).await.unwrap();
    let deadline = Instant::now() + START_LIMIT;
    while cluster.pod(pod).await.unwrap().is_some() {
        assert!(Instant::now() < deadline, "the pod was not deleted");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let output = run(&second, "Bash", json!({"command": "cat notes/a.txt"})).await;
    assert!(output.content.contains(text), "{}", output.content);
}

/// A pod that asks for more than the node has. This waits for the whole limit of
/// a start.
#[tokio::test]
#[ignore = "needs a kind cluster and 5 minutes"]
async fn live_no_room() {
    let namespace = Namespace::new();
    let storage = Storage::open_in_memory().unwrap();
    storage.create_session("live", "/work").unwrap();
    let mut settings = namespace.settings();
    settings.limits.cpu = "1000".to_string();
    let descriptor = BackendConfig {
        id: "dev".to_string(),
        kind: "kubernetes".to_string(),
        image: Some(IMAGE.to_string()),
        kubernetes: Some(settings),
        ..BackendConfig::default()
    };
    let backend = KubernetesBackend::new(
        &descriptor,
        "inst-live".to_string(),
        Some(Arc::new(storage)),
        Arc::new(MapSecretResolver::default()),
    );
    let mut ctx = ctx();
    ctx.session_id = "live".to_string();
    let tool = NamedTool::new("Bash");
    let call = BackendToolCall {
        tool: &tool,
        input: json!({"command": "id"}),
        ctx: &ctx,
    };
    let cluster = namespace.client().await;
    let events = async {
        tokio::time::sleep(Duration::from_secs(30)).await;
        let pod = cluster.pods("").await.unwrap().remove(0);
        let (name, uid) = (pod.metadata.name.unwrap(), pod.metadata.uid.unwrap());
        let other = cluster.pod_events(&name, "another-uid").await.unwrap();
        (cluster.pod_events(&name, &uid).await.unwrap(), other)
    };
    let (prepared, (events, other)) = tokio::join!(backend.prepare(&call), events);
    eprintln!("events: {events:#?}");
    let found = events
        .iter()
        .find(|event| event.reason == "FailedScheduling");
    let found = found.expect("the scheduler reported it");
    assert!(found.warning && found.last_seen.is_some());
    assert!(found.message.contains("Insufficient cpu"));
    assert_eq!(other, []);
    let error = prepared.unwrap_err().to_string();
    eprintln!("error: {error}");
    assert!(error.contains("Insufficient cpu"), "{error}");
    let left = cluster.pods("").await.unwrap();
    let kept = |pod: &Pod| pod.metadata.deletion_timestamp.is_none();
    assert!(!left.iter().any(kept), "the pod was not deleted");
}

/// The backend as the app selects it, in a namespace with the strictest pod
/// standard: points 1, 2 and 8 of spec section 13.
#[tokio::test]
#[ignore = "needs a kind cluster"]
async fn live_session() {
    let namespace = Namespace::new();
    kubectl(&[
        "label",
        "namespace",
        &namespace.name,
        "pod-security.kubernetes.io/enforce=restricted",
    ]);
    let project = crate::test_temp_dir().unwrap();
    std::fs::write(project.path().join("a.txt"), "host file").unwrap();
    let directory = project.path().display().to_string();
    let storage = Storage::open_in_memory().unwrap();
    storage.create_session("one", &directory).unwrap();
    storage.create_session("two", &directory).unwrap();
    storage
        .create_session_with("child", &directory, Some("one"), SessionKind::Subagent)
        .unwrap();
    let storage = Arc::new(storage);
    let config: Config = serde_json::from_value(json!({
        "execution_backend": "kubernetes",
        "backends": [{
            "id": "dev", "kind": "kubernetes", "image": IMAGE,
            "kubernetes": {"context": context(), "namespace": namespace.name},
        }],
    }))
    .unwrap();

    let mut registry = BackendRegistry::from_config(&config, project.path());
    registry.refresh_health().await;
    let entry = registry.get("dev").unwrap();
    assert_eq!(entry.health(), HealthState::Ok, "{:?}", entry.detail());

    let run = async |session: &str, tool: &'static str, input: Value| {
        let mut ctx = ctx();
        ctx.session_id = session.to_string();
        ctx.working_dir = project.path().to_path_buf();
        let tool = NamedTool::new(tool);
        let backend =
            resolve_backend_with_secrets(&config, &ctx.working_dir, Some(Arc::clone(&storage)));
        let call = BackendToolCall {
            tool: &tool,
            input,
            ctx: &ctx,
        };
        backend.prepare(&call).await.unwrap();
        let output = backend.execute_tool(call).await.unwrap();
        assert_eq!(tool.runs.load(Ordering::SeqCst), 0, "ran on the host");
        output
    };
    // The pod of `session`, which `hostname` must print.
    let pod_of = async |session: &str| {
        let output = run(session, "Bash", json!({"command": "hostname"})).await;
        let pod = output.metadata.unwrap()["container"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(output.content.contains(&pod), "{}", output.content);
        pod
    };
    let one = pod_of("one").await;
    let two = pod_of("two").await;
    let child = pod_of("child").await;
    eprintln!("one: {one}\ntwo: {two}\nchild of one: {child}");
    assert_ne!(one, two, "two sessions of one project");
    assert_eq!(one, child, "a sub-agent uses its parent's");
    let client = namespace.client().await;
    assert_eq!(client.pods("").await.unwrap().len(), 2);

    let file = json!({"path": "a.txt", "content": "sandbox file"});
    run("one", "Write", file).await;
    run("one", "Bash", json!({"command": "touch made.txt"})).await;
    let read = run("child", "read", json!({"path": "a.txt"})).await;
    assert!(read.content.contains("sandbox file"), "{}", read.content);
    let host = std::fs::read_dir(project.path()).unwrap();
    let names: Vec<_> = host.map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(names, ["a.txt"], "the host project changed");
    let kept = std::fs::read_to_string(project.path().join("a.txt")).unwrap();
    assert_eq!(kept, "host file");
}

/// Spec 7.7 with `keep_workspace_days` 0: what one pass leaves of an open, an
/// archived, a deleted and an unknown session, of a backend that is not
/// configured, and of another installation.
#[tokio::test]
#[ignore = "needs a kind cluster"]
async fn live_cleanup() {
    let namespace = Namespace::new();
    let storage = Storage::open_in_memory().unwrap();
    for session in ["open", "archived", "deleted"] {
        storage.create_session(session, "/work").unwrap();
    }
    let ours = storage.installation_id().unwrap();
    let cluster = namespace.client().await;
    let sandboxes = [
        (ours.as_str(), "dev", "open"),
        (&ours, "dev", "archived"),
        (&ours, "dev", "deleted"),
        (&ours, "dev", "unknown"),
        (&ours, "removed", "deleted"),
        ("another", "dev", "deleted"),
    ];
    for (installation, backend, session) in sandboxes {
        let spec = SandboxSpec {
            installation: installation.to_string(),
            backend_id: backend.to_string(),
            session_id: session.to_string(),
            image: IMAGE.to_string(),
            workspace: "/projects".to_string(),
            credential_names: vec![],
            cluster: namespace.settings(),
        };
        cluster.create_volume(&volume(&spec)).await.unwrap();
        cluster.create_pod(&sandbox_pod(&spec)).await.unwrap();
    }
    for (installation, backend, session) in sandboxes {
        let name = object_name(installation, backend, session);
        wait_for(&*cluster, &name, "Running").await;
    }
    storage.archive_session("archived").unwrap();
    storage.delete_session("deleted").unwrap();

    let descriptor = BackendConfig {
        id: "dev".to_string(),
        kind: "kubernetes".to_string(),
        kubernetes: Some(namespace.settings()),
        ..BackendConfig::default()
    };
    let host = connect_host(&descriptor, &MapSecretResolver::default())
        .await
        .unwrap();
    let storage = Arc::new(storage);
    let limits = CleanupLimits {
        keep: Duration::ZERO,
        idle: Duration::from_hours(1),
    };
    let owner = Owner {
        storage: &storage,
        installation: &ours,
        limits: &HashMap::from([("dev".to_string(), limits)]),
    };
    let report = cleanup_pass(&*host, &owner, chrono::Utc::now())
        .await
        .unwrap();
    eprintln!("{}: {report:?}", host.target());
    let expected = CleanupReport {
        stopped: 1,
        deleted: 1,
        ..CleanupReport::default()
    };
    assert_eq!(report, expected);

    // Pod and volume, once the cluster has removed what it was told to.
    let left = async || {
        let mut left = Vec::new();
        for (installation, backend, session) in sandboxes {
            let name = object_name(installation, backend, session);
            let pod = cluster.pod(&name).await.unwrap();
            let volume = cluster.volume(&name).await.unwrap();
            let kept = volume.as_ref().is_some_and(|volume| {
                let metadata = &volume.metadata;
                let annotations = metadata.annotations.as_ref().unwrap();
                assert!(!annotations.contains_key("codemason.dev/ended-at"));
                metadata.deletion_timestamp.is_none()
            });
            let runs = pod.as_ref().is_some_and(|pod| {
                pod.metadata.deletion_timestamp.is_none() && phase(pod) == Some("Running")
            });
            left.push((runs, kept, pod.is_some(), volume.is_some()));
        }
        left
    };
    let all = (true, true, true, true);
    let wanted = [
        all,
        (false, true, false, true),
        (false, false, false, false),
        all,
        all,
        all,
    ];
    let deadline = Instant::now() + START_LIMIT;
    while left().await != wanted {
        assert!(Instant::now() < deadline, "{:?}", left().await);
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    let again = cleanup_pass(&*host, &owner, chrono::Utc::now()).await;
    assert_eq!(again.unwrap(), CleanupReport::default());
    assert_eq!(left().await, wanted);
}
