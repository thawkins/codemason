//! `KubernetesBackend` on the in-memory cluster (spec `k8sspec` sections 7.4 to
//! 7.6, 9 and 10). Waits run on paused time.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use codemason_agent::backend::hosted::inventory::{
    CleanupLimits, Owner, SandboxRow, SandboxUse, delete_sandbox, list_sandboxes,
};
use codemason_agent::backend::hosted::janitor::{CleanupReport, cleanup_pass};
use codemason_agent::backend::hosted::{
    HostedSandbox, Left, LoginRefused, LoginUnanswered, SandboxChanged, SandboxHost, SandboxState,
    object_name,
};
use codemason_agent::backend::kubernetes::fake::FakeCluster;
use codemason_agent::backend::kubernetes::{
    ClusterApi, ClusterError, KubernetesBackend, KubernetesHost, PodEvent, SandboxSpec, connect,
    pod, volume,
};
use codemason_agent::backend::{
    BackendError, BackendErrorKind, BackendToolCall, ExecutionBackend, MapSecretResolver,
    SandboxOutput,
};
use codemason_agent::storage::Storage;
use codemason_agent::tool::ToolOutput;
use codemason_config::{BackendConfig, KubernetesBackendConfig};
use codemason_storage::storage::SessionKind;
use k8s_openapi::api::core::v1::PodStatus;
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::test_kubernetes_api::{LOGIN_REFUSED, Proxy, proxied};
use crate::test_sandbox_dispatch::{NamedTool, ctx};

const TOKEN: &str = "ghp_fixture_value";

/// A session database with the sessions `one`, `two` and `child`, a sub-agent
/// of `one`, all in one directory.
fn storage() -> Arc<Storage> {
    let storage = Storage::open_in_memory().unwrap();
    storage.create_session("one", "/work").unwrap();
    storage.create_session("two", "/work").unwrap();
    storage
        .create_session_with("child", "/work", Some("one"), SessionKind::Subagent)
        .unwrap();
    Arc::new(storage)
}

fn descriptor() -> BackendConfig {
    BackendConfig {
        id: "dev".to_string(),
        kind: "kubernetes".to_string(),
        image: Some("alpine".to_string()),
        credentials: vec!["GITHUB_TOKEN".to_string()],
        kubernetes: Some(KubernetesBackendConfig::default()),
        ..BackendConfig::default()
    }
}

/// The backend of a freshly started codemason.
fn backend_with(cluster: &Arc<FakeCluster>, config: &BackendConfig, token: &str) -> Backend {
    let resolver = MapSecretResolver::default().with("GITHUB_TOKEN", token);
    KubernetesBackend::new(
        config,
        "inst-1".to_string(),
        Some(storage()),
        Arc::new(resolver),
    )
    .with_cluster(Arc::clone(cluster) as Arc<dyn ClusterApi>)
}

type Backend = KubernetesBackend;

fn new() -> (Arc<FakeCluster>, Backend) {
    let cluster = Arc::new(FakeCluster::default());
    let backend = backend_with(&cluster, &descriptor(), TOKEN);
    (cluster, backend)
}

fn pod_name(session: &str) -> String {
    object_name("inst-1", "dev", session)
}

/// Not `Bash`: checking its command starts a program, which paused time ends.
async fn list(backend: &Backend, session: &str) -> anyhow::Result<ToolOutput> {
    let tool = NamedTool::new("list");
    let result = call(backend, session, &tool, json!({})).await;
    assert_eq!(tool.runs.load(Ordering::SeqCst), 0, "ran on the host");
    result
}

async fn call(
    backend: &Backend,
    session: &str,
    tool: &NamedTool,
    input: Value,
) -> anyhow::Result<ToolOutput> {
    let mut ctx = ctx();
    ctx.session_id = session.to_string();
    let call = BackendToolCall {
        tool,
        input,
        ctx: &ctx,
    };
    backend.execute_tool(call).await
}

/// What the model is shown of a failed call.
async fn list_error(backend: &Backend, session: &str) -> String {
    let error = list(backend, session).await.unwrap_err();
    let text = error.to_string();
    assert!(!format!("{error:?}").contains(TOKEN), "{text}");
    text
}

/// The names of the calls that changed the cluster, in order.
fn changes(cluster: &FakeCluster) -> Vec<String> {
    let calls = cluster.calls().into_iter();
    calls
        .filter_map(|call| {
            let name = call.split(' ').next()?.to_string();
            let read = ["pod", "pod_events", "volume", "secret", "exec"].contains(&name.as_str());
            (!read).then_some(name)
        })
        .collect()
}

fn count(cluster: &FakeCluster, wanted: &str) -> usize {
    let changes = changes(cluster);
    changes.iter().filter(|name| *name == wanted).count()
}

fn status(value: Value) -> PodStatus {
    serde_json::from_value(value).unwrap()
}

fn waiting(reason: &str, message: &str) -> PodStatus {
    status(json!({"phase": "Pending", "containerStatuses": [{
        "name": "sandbox", "image": "alpine", "imageID": "", "ready": false, "restartCount": 0,
        "state": {"waiting": {"reason": reason, "message": message}},
    }]}))
}

fn running() -> PodStatus {
    status(json!({"phase": "Running", "containerStatuses": [
        container("sandbox", json!({"running": {}})),
    ]}))
}

fn container(name: &str, state: Value) -> Value {
    json!({
        "name": name, "image": "alpine", "imageID": "", "ready": false, "restartCount": 0,
        "state": state,
    })
}

/// Whether the pod and the secret of session `one` exist.
async fn left(cluster: &FakeCluster) -> (bool, bool) {
    let name = pod_name("one");
    let pod = cluster.pod(&name).await.unwrap();
    let secret = cluster.secret(&name).await.unwrap();
    (pod.is_some(), secret.is_some())
}

/// Calls a tool and drops the call after `seconds`, as cancelling a turn does.
async fn cancelled_after(backend: &Backend, seconds: u64) {
    let limit = Duration::from_secs(seconds);
    let dropped = tokio::time::timeout(limit, list(backend, "one")).await;
    assert!(dropped.is_err(), "the call ended by itself");
}

#[tokio::test(start_paused = true)]
async fn the_first_call_starts_one_sandbox() {
    let (cluster, backend) = new();
    list(&backend, "one").await.unwrap();
    assert_eq!(cluster.execs()[0].pod, pod_name("one"));
    let created = ["create_volume", "create_pod", "create_secret"];
    assert_eq!(changes(&cluster), created);
    list(&backend, "one").await.unwrap();
    assert_eq!(changes(&cluster), created);
}

/// Runs only [`ExecutionBackend::prepare`] of a call.
async fn prepare(backend: &Backend, tool: &'static str, input: Value) -> anyhow::Result<()> {
    let tool = NamedTool::new(tool);
    let mut ctx = ctx();
    ctx.session_id = "one".to_string();
    let call = BackendToolCall {
        tool: &tool,
        input,
        ctx: &ctx,
    };
    let prepared = backend.prepare(&call).await;
    assert_eq!(tool.runs.load(Ordering::SeqCst), 0, "ran on the host");
    prepared
}

#[tokio::test(start_paused = true)]
async fn a_prepared_call_finds_its_pod() {
    let (cluster, backend) = new();
    prepare(&backend, "list", json!({})).await.unwrap();
    assert_eq!(left(&cluster).await, (true, true));
    assert_eq!(cluster.execs().len(), 0);
    let calls = cluster.calls().len();
    list(&backend, "one").await.unwrap();
    // Only the command itself is left to do.
    assert_eq!(cluster.calls().len(), calls + 1);
    assert_eq!(cluster.execs().len(), 1);
}

#[tokio::test]
async fn a_refused_call_prepares_nothing() {
    for (tool, input) in [
        ("webfetch", json!({"url": "https://example.com"})),
        ("Bash", json!({"command": "rm -rf /"})),
        ("Bash", json!({})),
        ("read", json!({})),
    ] {
        let (cluster, backend) = new();
        let prepared = prepare(&backend, tool, input.clone()).await.unwrap_err();
        let result = call(&backend, "one", &NamedTool::new(tool), input).await;
        assert_eq!(prepared.to_string(), result.unwrap_err().to_string());
        assert_eq!(cluster.calls(), [""; 0], "{tool}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_failed_prepare_reads_like_the_failed_call() {
    let failing = || {
        let (cluster, backend) = new();
        let quota = ClusterError::Rejected("exceeded quota".to_string());
        cluster.fail("create_pod", quota);
        backend
    };
    let prepared = prepare(&failing(), "list", json!({})).await.unwrap_err();
    let error = prepared.downcast_ref::<BackendError>().unwrap();
    assert_eq!(error.error_kind(), BackendErrorKind::Provision);
    assert_eq!(prepared.to_string(), list_error(&failing(), "one").await);
}

/// A pod ends itself when it was idle, so this is the usual case after a break.
/// Its replacement can take minutes, which `prepare` must spend, not the call.
#[tokio::test(start_paused = true)]
async fn an_ended_pod_is_replaced_by_prepare() {
    let name = pod_name("one");
    for end in ["finished", "deleted", "changed"] {
        let (cluster, backend) = new();
        list(&backend, "one").await.unwrap();
        tokio::time::advance(Duration::from_secs(3600)).await;
        let old = cluster.pod(&name).await.unwrap().unwrap();
        let uid = old.metadata.uid.clone().unwrap();
        if end == "finished" {
            cluster.set_pod_status(&name, status(json!({"phase": "Succeeded"})));
        } else {
            cluster.delete_pod(&name, &uid).await.unwrap();
        }
        if end == "changed" {
            cluster.create_pod(&old).await.unwrap();
        }
        prepare(&backend, "list", json!({})).await.unwrap();
        let new = cluster.pod(&name).await.unwrap().unwrap();
        assert_ne!(new.metadata.uid, Some(uid), "{end}");
        let made = count(&cluster, "create_pod");
        // The changed pod is the test's own, and lacks the secret.
        assert_eq!(made, if end == "changed" { 3 } else { 2 }, "{end}");

        list(&backend, "one").await.unwrap();
        assert_eq!(cluster.execs().len(), 2, "{end}: a command met no pod");
        assert_eq!(count(&cluster, "create_pod"), made, "{end}");
    }
}

/// As `dispatch_tool_leaf` runs a call: `prepare`, then the permit, then the tool.
#[tokio::test(start_paused = true)]
async fn calls_after_an_ended_pod_hold_no_permit_while_it_restarts() {
    use codemason_types::resource::{
        MAX_CONCURRENT_TOOLS, acquire_tool_permit, available_tool_permits,
    };
    let (cluster, backend) = new();
    list(&backend, "one").await.unwrap();
    tokio::time::advance(Duration::from_secs(3600)).await;
    cluster.set_pod_status(&pod_name("one"), status(json!({"phase": "Succeeded"})));
    cluster.delay_next("create_pod", Duration::from_secs(200));
    let calls = futures::future::join_all((0..MAX_CONCURRENT_TOOLS).map(|_| async {
        prepare(&backend, "list", json!({})).await.unwrap();
        let _permit = acquire_tool_permit().await.unwrap();
        list(&backend, "one").await.unwrap();
    }));
    let look = async {
        tokio::time::sleep(Duration::from_secs(100)).await;
        (available_tool_permits(), cluster.execs().len())
    };
    let (_, seen) = tokio::join!(calls, look);
    assert_eq!(seen, (MAX_CONCURRENT_TOOLS, 1), "free permits, commands");
    assert_eq!(count(&cluster, "create_pod"), 2);
    assert_eq!(cluster.execs().len(), 1 + MAX_CONCURRENT_TOOLS);
}

/// The login has expired and the pod has ended. Only the call that was refused
/// fails; the others look for themselves instead of trusting its look.
#[tokio::test(start_paused = true)]
async fn a_refused_look_is_not_shared() {
    use codemason_types::resource::{
        MAX_CONCURRENT_TOOLS, acquire_tool_permit, available_tool_permits,
    };
    let (cluster, backend) = new();
    list(&backend, "one").await.unwrap();
    tokio::time::advance(Duration::from_secs(3600)).await;
    cluster.set_pod_status(&pod_name("one"), status(json!({"phase": "Succeeded"})));
    cluster.fail_nth("pod", 1, ClusterError::Denied("Unauthorized".to_string()));
    // The other calls arrive while the first one looks.
    cluster.delay_next("pod", Duration::from_secs(1));
    cluster.delay_next("create_pod", Duration::from_secs(200));
    let calls = futures::future::join_all((0..5).map(|_| async {
        prepare(&backend, "list", json!({})).await?;
        let _permit = acquire_tool_permit().await.unwrap();
        list(&backend, "one").await
    }));
    let look = async {
        tokio::time::sleep(Duration::from_secs(100)).await;
        (available_tool_permits(), cluster.execs().len())
    };
    let (results, seen) = tokio::join!(calls, look);
    assert_eq!(seen, (MAX_CONCURRENT_TOOLS, 1), "free permits, commands");
    let refused: Vec<String> = results
        .into_iter()
        .filter_map(|result| result.err().map(|error| error.to_string()))
        .collect();
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert!(refused[0].contains("Unauthorized"), "{refused:?}");
    assert_eq!(count(&cluster, "create_pod"), 2);
}

#[tokio::test(start_paused = true)]
async fn a_failed_look_in_prepare_replaces_nothing() {
    for brief in brief_errors() {
        let (cluster, backend) = new();
        list(&backend, "one").await.unwrap();
        tokio::time::advance(Duration::from_secs(3600)).await;
        let before = changes(&cluster);
        cluster.fail("pod", brief);
        let looks = cluster.calls().len();
        prepare(&backend, "list", json!({})).await.unwrap();
        assert_eq!(cluster.calls().len(), looks + 1, "one look");
        list(&backend, "one").await.unwrap();
        assert_eq!(changes(&cluster), before);
    }
}

/// The next call logs in again, and the pod stays.
#[tokio::test(start_paused = true)]
async fn a_refused_look_in_prepare_connects_again() {
    let cluster = Arc::new(FakeCluster::default());
    let connected = Arc::new(AtomicUsize::new(0));
    let (shared, counter) = (Arc::clone(&cluster), Arc::clone(&connected));
    let backend = backend_with(&cluster, &descriptor(), TOKEN).with_connector(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        Ok(Arc::clone(&shared) as Arc<dyn ClusterApi>)
    });
    list(&backend, "one").await.unwrap();
    tokio::time::advance(Duration::from_secs(3600)).await;
    let before = changes(&cluster);
    cluster.fail("pod", ClusterError::Denied("Unauthorized".to_string()));
    let refused = prepare(&backend, "list", json!({})).await.unwrap_err();
    assert!(refused.to_string().contains("Unauthorized"), "{refused}");
    cluster.recover("pod");
    prepare(&backend, "list", json!({})).await.unwrap();
    assert_eq!(connected.load(Ordering::SeqCst), 2);
    assert_eq!(changes(&cluster), before);
}

#[tokio::test(start_paused = true)]
async fn a_burst_of_calls_looks_once() {
    let (cluster, backend) = new();
    list(&backend, "one").await.unwrap();
    tokio::time::advance(Duration::from_secs(3600)).await;
    let before = cluster.calls().len();
    let burst = (0..5).map(|_| prepare(&backend, "list", json!({})));
    for prepared in futures::future::join_all(burst).await {
        prepared.unwrap();
    }
    assert_eq!(cluster.calls().len(), before + 1);
    tokio::time::advance(Duration::from_secs(60)).await;
    prepare(&backend, "list", json!({})).await.unwrap();
    assert_eq!(cluster.calls().len(), before + 2);
}

/// Without a client nothing was sent, so the command cannot have run.
#[tokio::test(start_paused = true)]
async fn a_failed_connection_does_not_say_that_the_command_may_have_run() {
    for error in [
        ClusterError::Timeout(120),
        ClusterError::Unclear("HTTP 503".to_string()),
    ] {
        let cluster = Arc::new(FakeCluster::default());
        let connected = Arc::new(AtomicUsize::new(0));
        let (shared, failure) = (Arc::clone(&cluster), error.clone());
        let backend = backend_with(&cluster, &descriptor(), TOKEN).with_connector(move || {
            match connected.fetch_add(1, Ordering::SeqCst) {
                0 => Ok(Arc::clone(&shared) as Arc<dyn ClusterApi>),
                _ => Err(failure.clone()),
            }
        });
        // This makes the backend drop its client.
        cluster.next_exec(Err(ClusterError::Timeout(120)));
        list_error(&backend, "one").await;
        let text = list_error(&backend, "one").await;
        assert!(text.contains(&error.to_string()), "{text}");
        assert!(!text.contains("may have run"), "{text}");
        let prepared = prepare(&backend, "list", json!({})).await.unwrap_err();
        assert!(text.ends_with(&prepared.to_string()), "{prepared}");
        assert_eq!(cluster.execs().len(), 1);
    }
}

/// The lease is the call's own time limit (120 s, and 10 s for the backstop)
/// plus the idle timeout of one hour.
#[tokio::test]
async fn every_command_renews_the_lease() {
    let (cluster, backend) = new();
    let tool = NamedTool::new("Bash");
    let output = call(&backend, "one", &tool, json!({"command": "ls"})).await;
    assert_eq!(
        output.unwrap().metadata.unwrap()["container"],
        pod_name("one")
    );
    let script = &cluster.execs()[0].script;
    assert!(script.contains("$(date +%s) + 3730"), "{script}");
}

#[tokio::test(start_paused = true)]
async fn parallel_first_calls_start_one_pod() {
    let (cluster, backend) = new();
    let calls = (0..8).map(|_| list(&backend, "one"));
    for result in futures::future::join_all(calls).await {
        result.unwrap();
    }
    assert_eq!(count(&cluster, "create_pod"), 1);
    assert_eq!(cluster.execs().len(), 8);
}

#[tokio::test(start_paused = true)]
async fn sessions_have_separate_pods() {
    let (cluster, backend) = new();
    list(&backend, "one").await.unwrap();
    list(&backend, "two").await.unwrap();
    let pods: Vec<String> = cluster.execs().into_iter().map(|exec| exec.pod).collect();
    assert_eq!(pods, [pod_name("one"), pod_name("two")]);
}

#[tokio::test(start_paused = true)]
async fn a_slow_start_does_not_hold_up_other_sessions() {
    let (cluster, backend) = new();
    cluster.set_new_pod_status(waiting("ContainerCreating", ""));
    let slow = list(&backend, "one");
    let other = async {
        tokio::time::sleep(Duration::from_secs(5)).await;
        cluster.set_new_pod_status(running());
        let started = Instant::now();
        list(&backend, "two").await.unwrap();
        assert!(started.elapsed() < Duration::from_secs(1));
        cluster.set_pod_status(&pod_name("one"), running());
    };
    let (slow, ()) = tokio::join!(slow, other);
    slow.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_sub_agent_uses_its_parents_pod() {
    let (cluster, backend) = new();
    list(&backend, "one").await.unwrap();
    list(&backend, "child").await.unwrap();
    assert_eq!(cluster.execs()[1].pod, pod_name("one"));
    assert_eq!(count(&cluster, "create_pod"), 1);
}

#[tokio::test(start_paused = true)]
async fn no_session_database_fails() {
    let cluster = Arc::new(FakeCluster::default());
    let resolver = Arc::new(MapSecretResolver::default());
    let backend = KubernetesBackend::new(&descriptor(), "inst-1".to_string(), None, resolver)
        .with_cluster(Arc::clone(&cluster) as Arc<dyn ClusterApi>);
    let error = list(&backend, "one").await.unwrap_err();
    let error = error.downcast_ref::<BackendError>().unwrap();
    assert_eq!(error.error_kind(), BackendErrorKind::Provision);
    assert_eq!(cluster.calls(), [""; 0]);
}

#[tokio::test(start_paused = true)]
async fn a_missing_credential_creates_nothing() {
    let (cluster, _) = new();
    let mut config = descriptor();
    config.credentials.push("NPM_TOKEN".to_string());
    let backend = backend_with(&cluster, &config, TOKEN);
    let error = list_error(&backend, "one").await;
    assert!(error.contains("NPM_TOKEN"), "{error}");
    assert_eq!(changes(&cluster), [""; 0]);
}

#[tokio::test(start_paused = true)]
async fn a_missing_image_creates_nothing() {
    let (cluster, _) = new();
    let config = BackendConfig {
        image: Some(" ".to_string()),
        ..descriptor()
    };
    let error = list_error(&backend_with(&cluster, &config, TOKEN), "one").await;
    assert!(error.contains("`image`"), "{error}");
    assert_eq!(changes(&cluster), [""; 0]);
}

#[tokio::test(start_paused = true)]
async fn no_credentials_need_no_secret() {
    let (cluster, _) = new();
    let config = BackendConfig {
        credentials: vec![],
        ..descriptor()
    };
    list(&backend_with(&cluster, &config, TOKEN), "one")
        .await
        .unwrap();
    assert_eq!(changes(&cluster), ["create_volume", "create_pod"]);
    // A restarted codemason uses the pod again.
    list(&backend_with(&cluster, &config, TOKEN), "one")
        .await
        .unwrap();
    assert_eq!(count(&cluster, "create_pod"), 1);
    let calls = cluster.calls();
    assert!(!calls.iter().any(|call| call.contains("secret")));
}

#[tokio::test(start_paused = true)]
async fn a_failed_secret_removes_the_pod() {
    let (cluster, backend) = new();
    cluster.fail(
        "create_secret",
        ClusterError::Rejected("exceeded quota".to_string()),
    );
    let error = list_error(&backend, "one").await;
    assert!(error.contains("exceeded quota"), "{error}");
    assert_eq!(count(&cluster, "delete_pod"), 1);
    assert_eq!(cluster.pod(&pod_name("one")).await, Ok(None));
}

/// A restarted codemason finds the pod it left running.
#[tokio::test(start_paused = true)]
async fn an_unchanged_pod_is_used_again() {
    let (cluster, backend) = new();
    list(&backend, "one").await.unwrap();
    list(&backend_with(&cluster, &descriptor(), TOKEN), "one")
        .await
        .unwrap();
    assert_eq!(count(&cluster, "create_pod"), 1);
    assert_eq!(count(&cluster, "delete_pod"), 0);
}

/// Asserts that a new codemason with `config` and `token` replaces the pod of
/// session `one`, while the cluster takes a while to remove the old objects.
async fn assert_replaced(cluster: &Arc<FakeCluster>, config: &BackendConfig, token: &str) {
    let name = pod_name("one");
    let volume = cluster.volume(&name).await.unwrap().unwrap();
    let old = cluster.pod(&name).await.unwrap().unwrap();
    let before = cluster.calls().len();
    cluster.keep_deleted(3);
    list(&backend_with(cluster, config, token), "one")
        .await
        .unwrap();
    let made = ["delete_pod", "create_pod", "create_secret"];
    let calls = cluster.calls().split_off(before);
    let changed: Vec<&str> = calls
        .iter()
        .filter_map(|call| call.split(' ').next())
        .filter(|name| name.contains('_'))
        .collect();
    assert_eq!(changed, made);
    let new = cluster.pod(&name).await.unwrap().unwrap();
    assert_ne!(new.metadata.uid, old.metadata.uid);
    let kept = cluster.volume(&name).await.unwrap().unwrap();
    assert_eq!(kept.metadata.uid, volume.metadata.uid);
}

#[tokio::test(start_paused = true)]
async fn a_changed_image_replaces_the_pod_and_keeps_the_volume() {
    let (cluster, backend) = new();
    list(&backend, "one").await.unwrap();
    let config = BackendConfig {
        image: Some("debian".to_string()),
        ..descriptor()
    };
    assert_replaced(&cluster, &config, TOKEN).await;
}

#[tokio::test(start_paused = true)]
async fn a_changed_credential_value_replaces_the_pod() {
    let (cluster, backend) = new();
    list(&backend, "one").await.unwrap();
    assert_replaced(&cluster, &descriptor(), "ghp_rotated_value").await;
}

/// The idle timeout ended the pod, and codemason was restarted since.
#[tokio::test(start_paused = true)]
async fn a_finished_pod_is_replaced() {
    let (cluster, backend) = new();
    list(&backend, "one").await.unwrap();
    cluster.set_pod_status(&pod_name("one"), status(json!({"phase": "Succeeded"})));
    assert_replaced(&cluster, &descriptor(), TOKEN).await;
}

#[tokio::test(start_paused = true)]
async fn an_old_pod_that_stays_is_reported() {
    let (cluster, backend) = new();
    list(&backend, "one").await.unwrap();
    cluster.set_pod_status(&pod_name("one"), status(json!({"phase": "Failed"})));
    cluster.keep_deleted(10_000);
    let started = Instant::now();
    let error = list_error(&backend_with(&cluster, &descriptor(), TOKEN), "one").await;
    assert!(error.contains("the old pod was not removed"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(310));
    assert_eq!(count(&cluster, "create_pod"), 1);
}

#[tokio::test(start_paused = true)]
async fn an_ended_mark_is_removed_on_use() {
    let (cluster, backend) = new();
    list(&backend, "one").await.unwrap();
    // An unmarked volume needs no change.
    list(&backend_with(&cluster, &descriptor(), TOKEN), "one")
        .await
        .unwrap();
    assert_eq!(count(&cluster, "set_ended_at"), 0);
    let name = pod_name("one");
    let now = chrono::Utc::now();
    let marked = cluster.volume(&name).await.unwrap().unwrap();
    let uid = marked.metadata.uid.unwrap();
    cluster
        .set_ended_at(&name, &uid, None, Some(now))
        .await
        .unwrap();
    list(&backend_with(&cluster, &descriptor(), TOKEN), "one")
        .await
        .unwrap();
    let volume = cluster.volume(&name).await.unwrap().unwrap();
    let annotations = volume.metadata.annotations.unwrap();
    assert!(!annotations.contains_key("codemason.dev/ended-at"));
}

#[tokio::test(start_paused = true)]
async fn the_clusters_reason_is_reported() {
    let unschedulable = status(json!({"phase": "Pending", "conditions": [{
        "type": "PodScheduled", "status": "False", "reason": "Unschedulable",
        "message": "0/1 nodes are available",
    }]}));
    let ended = status(json!({"phase": "Failed", "containerStatuses": [{
        "name": "sandbox", "image": "alpine", "imageID": "", "ready": false, "restartCount": 0,
        "state": {"terminated": {"exitCode": 128, "reason": "StartError", "message": "no sh"}},
    }]}));
    let evicted = status(json!({"phase": "Failed", "reason": "Evicted"}));
    for (status, parts, from, to) in [
        (
            waiting("ImagePullBackOff", "Back-off pulling image"),
            vec!["ImagePullBackOff", "Back-off pulling image"],
            30,
            35,
        ),
        (waiting("ErrImagePull", ""), vec!["ErrImagePull"], 30, 35),
        (
            waiting("InvalidImageName", ""),
            vec!["InvalidImageName"],
            0,
            5,
        ),
        (
            waiting("CreateContainerError", ""),
            vec!["CreateContainerError"],
            0,
            5,
        ),
        (ended, vec!["StartError", "no sh"], 0, 5),
        (evicted, vec!["Evicted"], 0, 5),
        (
            unschedulable,
            vec!["Unschedulable", "0/1 nodes are available"],
            300,
            305,
        ),
    ] {
        let (cluster, backend) = new();
        cluster.set_new_pod_status(status);
        let started = Instant::now();
        let error = list_error(&backend, "one").await;
        let elapsed = started.elapsed().as_secs();
        for part in parts {
            assert!(error.contains(part), "{part}: {error}");
        }
        assert!((from..to).contains(&elapsed), "{elapsed} s: {error}");
    }
}

/// An event of the given second.
fn event(warning: bool, reason: &str, message: &str, second: i64) -> PodEvent {
    PodEvent {
        warning,
        reason: reason.to_string(),
        message: message.to_string(),
        last_seen: chrono::DateTime::from_timestamp(second, 0),
    }
}

/// The error of a start whose pod waits forever and has `events`.
async fn error_with_events(
    cluster: &FakeCluster,
    backend: &Backend,
    events: &[PodEvent],
) -> String {
    cluster.set_new_pod_status(waiting("ContainerCreating", ""));
    let report = async {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let pod = cluster.pod(&pod_name("one")).await.unwrap().unwrap();
        let uid = pod.metadata.uid.unwrap();
        for event in events {
            cluster.add_event(&uid, event.clone());
        }
    };
    tokio::join!(list_error(backend, "one"), report).0
}

#[tokio::test(start_paused = true)]
async fn a_failed_start_gives_the_clusters_event() {
    for (events, expected) in [
        (
            vec![
                event(true, "FailedScheduling", "no node yet", 1),
                event(true, "FailedAttachVolume", "Multi-Attach error", 3),
                event(true, "FailedMount", "timed out", 2),
                event(false, "Pulling", "Pulling image", 4),
            ],
            "FailedAttachVolume: Multi-Attach error",
        ),
        (
            vec![event(true, "FailedScheduling", "Insufficient cpu", 1)],
            "FailedScheduling: Insufficient cpu",
        ),
        // Some parts of a cluster give no message.
        (
            vec![event(true, "BackOff", "", 1)],
            "(the cluster reported BackOff)",
        ),
        // A slow pull is no warning, but it explains the wait.
        (
            vec![
                event(false, "Scheduled", "assigned", 1),
                event(false, "Pulling", "Pulling image", 2),
            ],
            "Pulling: Pulling image",
        ),
    ] {
        let (cluster, backend) = new();
        cluster.add_event("another-uid", event(true, "Evicted", "another pod", 9));
        let error = error_with_events(&cluster, &backend, &events).await;
        assert!(error.contains(expected), "{error}");
        for part in ["within 300 s", "ContainerCreating"] {
            assert!(error.contains(part), "{error}");
        }
        assert!(!error.contains("another pod"), "{error}");
        let calls = cluster.calls();
        let of = |call: &str| calls.iter().position(|made| made.starts_with(call));
        assert!(of("pod_events").unwrap() < of("delete_pod").unwrap());
        assert_eq!(left(&cluster).await, (false, false));
    }
}

/// Anything in the cluster may write events.
#[tokio::test(start_paused = true)]
async fn the_text_of_an_event_is_cleaned() {
    use base64::Engine as _;
    let (cluster, backend) = new();
    let encoded = base64::engine::general_purpose::STANDARD.encode(TOKEN);
    let message = format!("one\ntwo\u{1b}[31m {TOKEN} {encoded} {}", "x".repeat(1000));
    let events = [event(true, "Failed\nMount", &message, 1)];
    let error = error_with_events(&cluster, &backend, &events).await;
    assert!(error.contains("Failed Mount: one two [31m "), "{error}");
    assert!(!error.contains(char::is_control), "{error:?}");
    // `list_error` looks for the plain value.
    assert!(!error.contains(&encoded), "{error}");
    let start = error.find("one two").unwrap();
    let end = error.find("). The tool").unwrap();
    assert_eq!(end - start, 300, "{error}");
}

#[tokio::test(start_paused = true)]
async fn an_event_that_says_nothing_new_is_left_out() {
    let (cluster, backend) = new();
    cluster.set_new_pod_status(waiting("InvalidImageName", "couldn't parse image"));
    let plain = list_error(&backend, "one").await;
    let (cluster, backend) = new();
    cluster.set_new_pod_status(waiting("InvalidImageName", "couldn't parse image"));
    // The volume is made first.
    cluster.add_event(
        "uid-2",
        event(true, "InspectFailed", "couldn't parse image", 1),
    );
    assert_eq!(list_error(&backend, "one").await, plain);
    assert_eq!(
        cluster
            .calls()
            .iter()
            .filter(|call| call.starts_with("pod_events"))
            .count(),
        1
    );
}

#[tokio::test(start_paused = true)]
async fn events_that_cannot_be_read_change_nothing() {
    let (cluster, backend) = new();
    let plain = error_with_events(&cluster, &backend, &[]).await;
    let reported = [event(true, "FailedMount", "timed out", 1)];
    for refused in [true, false] {
        let (cluster, backend) = new();
        if refused {
            cluster.fail("pod_events", ClusterError::Denied("no right".to_string()));
        } else {
            cluster.delay_next("pod_events", Duration::from_secs(3600));
        }
        let started = Instant::now();
        let error = error_with_events(&cluster, &backend, &reported).await;
        assert_eq!(error, plain);
        let elapsed = started.elapsed().as_secs();
        assert!((300..=307).contains(&elapsed), "{elapsed} s");
        assert_eq!(left(&cluster).await, (false, false));
    }
}

/// The events are about the pod, not about a call that failed or a good start.
#[tokio::test(start_paused = true)]
async fn events_are_read_only_when_the_pod_did_not_run() {
    let (cluster, backend) = new();
    list(&backend, "one").await.unwrap();
    let (failing, other) = new();
    let quota = ClusterError::Rejected("exceeded quota".to_string());
    failing.fail("create_secret", quota);
    list_error(&other, "one").await;
    for cluster in [cluster, failing] {
        let calls = cluster.calls();
        assert!(!calls.iter().any(|call| call.starts_with("pod_events")));
    }
}

/// A pod whose container never starts has no idle timeout to end it.
#[tokio::test(start_paused = true)]
async fn a_pod_that_cannot_run_is_deleted() {
    let (cluster, backend) = new();
    cluster.set_new_pod_status(waiting("InvalidImageName", ""));
    list_error(&backend, "one").await;
    assert_eq!(left(&cluster).await, (false, false));
}

#[tokio::test(start_paused = true)]
async fn a_pod_that_does_not_run_in_time_is_deleted() {
    let (cluster, backend) = new();
    cluster.set_new_pod_status(waiting("ContainerCreating", ""));
    let error = list_error(&backend, "one").await;
    assert!(error.contains("within 300 s"), "{error}");
    assert_eq!(left(&cluster).await, (false, false));
}

#[tokio::test(start_paused = true)]
async fn a_failed_delete_does_not_hide_the_reason() {
    let (cluster, backend) = new();
    cluster.set_new_pod_status(waiting("InvalidImageName", ""));
    cluster.fail("delete_pod", ClusterError::Denied("no right".to_string()));
    let error = list_error(&backend, "one").await;
    assert!(error.contains("InvalidImageName"), "{error}");
    assert!(!error.contains("no right"), "{error}");
}

#[tokio::test(start_paused = true)]
async fn a_call_dropped_before_the_secret_still_makes_it() {
    let (cluster, backend) = new();
    cluster.delay_next("create_secret", Duration::from_secs(5));
    cancelled_after(&backend, 2).await;
    assert_eq!(left(&cluster).await, (true, false));
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(left(&cluster).await, (true, true));
}

#[tokio::test(start_paused = true)]
async fn a_dropped_start_that_fails_leaves_no_pod() {
    let (cluster, backend) = new();
    cluster.set_new_pod_status(waiting("ImagePullBackOff", ""));
    cancelled_after(&backend, 5).await;
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(left(&cluster).await, (false, false));
}

#[tokio::test(start_paused = true)]
async fn a_call_after_a_dropped_one_waits_for_its_pod() {
    let (cluster, backend) = new();
    cluster.set_new_pod_status(waiting("ContainerCreating", ""));
    cancelled_after(&backend, 5).await;
    let start = async {
        tokio::time::sleep(Duration::from_secs(5)).await;
        cluster.set_pod_status(&pod_name("one"), running());
    };
    let (result, ()) = tokio::join!(list(&backend, "one"), start);
    result.unwrap();
    assert_eq!(count(&cluster, "create_pod"), 1);
}

#[tokio::test(start_paused = true)]
async fn a_panic_during_a_start_is_an_error() {
    let (cluster, backend) = new();
    cluster.panic_in("create_volume");
    let error = list_error(&backend, "one").await;
    assert!(error.contains("internal error"), "{error}");
    // The session is not blocked by it.
    list_error(&backend, "one").await;
    assert_eq!(count(&cluster, "create_volume"), 2);
}

/// The cluster accepted the pod, but its answer was lost.
#[tokio::test(start_paused = true)]
async fn a_pod_whose_creation_is_unknown_is_deleted() {
    for lost in [
        ClusterError::Timeout(30),
        ClusterError::Unreachable("connection reset".to_string()),
        ClusterError::Unclear("HTTP 503".to_string()),
    ] {
        let (cluster, backend) = new();
        cluster.lose_created_pod(lost.clone());
        let error = list_error(&backend, "one").await;
        assert!(error.contains(&lost.to_string()), "{error}");
        assert_eq!(count(&cluster, "create_pod"), 1);
        assert_eq!(left(&cluster).await, (false, false));
    }
}

/// Another codemason made a different pod for the session in the meantime.
#[tokio::test(start_paused = true)]
async fn a_pod_of_another_make_is_not_deleted() {
    let (cluster, backend) = new();
    cluster.delay_next("create_pod", Duration::from_secs(5));
    let other = async {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let spec = SandboxSpec {
            installation: "inst-1".to_string(),
            backend_id: "dev".to_string(),
            session_id: "one".to_string(),
            image: "debian".to_string(),
            workspace: "/projects".to_string(),
            credential_names: vec![],
            cluster: KubernetesBackendConfig::default(),
        };
        cluster.create_pod(&pod(&spec)).await.unwrap();
        cluster.fail("create_pod", ClusterError::Timeout(30));
    };
    let (error, ()) = tokio::join!(list_error(&backend, "one"), other);
    assert!(error.contains("within 30 s"), "{error}");
    assert_eq!(left(&cluster).await, (true, false));
}

/// A second codemason on the same database made the same pod in the meantime. The
/// cluster's refusal is clear, so that pod is not taken for a lost one.
#[tokio::test(start_paused = true)]
async fn a_refused_pod_is_not_looked_for() {
    let (cluster, backend) = new();
    let other = backend_with(&cluster, &descriptor(), TOKEN);
    cluster.delay_next("create_pod", Duration::from_secs(5));
    let second = async {
        tokio::time::sleep(Duration::from_secs(2)).await;
        list(&other, "one").await.unwrap();
    };
    let (error, ()) = tokio::join!(list_error(&backend, "one"), second);
    assert!(error.contains("already exists"), "{error}");
    assert_eq!(left(&cluster).await, (true, true));
}

/// The errors that say nothing about the pod itself.
fn brief_errors() -> [ClusterError; 4] {
    [
        ClusterError::Busy("too many requests".to_string()),
        ClusterError::Timeout(30),
        ClusterError::Unreachable("connection reset".to_string()),
        ClusterError::Unclear("HTTP 503".to_string()),
    ]
}

#[tokio::test(start_paused = true)]
async fn a_failed_look_at_a_starting_pod_does_not_end_the_start() {
    for brief in brief_errors() {
        let (cluster, backend) = new();
        cluster.set_new_pod_status(waiting("ContainerCreating", ""));
        let events = async {
            tokio::time::sleep(Duration::from_secs(5)).await;
            cluster.fail("pod", brief.clone());
            tokio::time::sleep(Duration::from_secs(20)).await;
            cluster.set_pod_status(&pod_name("one"), running());
            cluster.recover("pod");
        };
        let (result, ()) = tokio::join!(list(&backend, "one"), events);
        result.unwrap();
        assert_eq!(count(&cluster, "create_pod"), 1);
        assert_eq!(count(&cluster, "delete_pod"), 0);
    }
}

/// The reads of a start before it creates its pod: the method, and which of its
/// calls. The second look for a pod, and the secret, are the wait for the old
/// ones to go.
const FIRST_READS: [(&str, usize); 4] = [("volume", 1), ("pod", 1), ("pod", 2), ("secret", 1)];

#[tokio::test(start_paused = true)]
async fn a_brief_error_does_not_end_a_start() {
    for brief in brief_errors() {
        for (read, nth) in FIRST_READS {
            let (cluster, backend) = new();
            cluster.fail_nth(read, nth, brief.clone());
            let result = prepare(&backend, "list", json!({})).await;
            assert!(result.is_ok(), "{read} {nth}: {result:?}");
            let created = ["create_volume", "create_pod", "create_secret"];
            assert_eq!(changes(&cluster), created, "{read} {nth}");
        }
        // A restarted codemason compares the secret of the pod it finds.
        let (cluster, backend) = new();
        list(&backend, "one").await.unwrap();
        cluster.fail_nth("secret", 1, brief);
        let restarted = backend_with(&cluster, &descriptor(), TOKEN);
        prepare(&restarted, "list", json!({})).await.unwrap();
        assert_eq!(count(&cluster, "create_pod"), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn a_cluster_without_an_answer_ends_the_start_after_30_seconds() {
    for brief in brief_errors() {
        for read in ["volume", "pod", "secret"] {
            let (cluster, backend) = new();
            cluster.fail(read, brief.clone());
            let started = Instant::now();
            let error = prepare(&backend, "list", json!({})).await.unwrap_err();
            let error = error.to_string();
            for part in ["the cluster gave no usable answer", &brief.to_string()] {
                assert!(error.contains(part), "{read}: {error}");
            }
            let elapsed = started.elapsed().as_secs();
            assert!((30..33).contains(&elapsed), "{read}: {elapsed} s");
            assert_eq!(count(&cluster, "create_pod"), 0);
        }
    }
}

/// Every answer starts the 30 s anew.
#[tokio::test(start_paused = true)]
async fn an_answer_in_between_keeps_a_start_going() {
    for brief in brief_errors() {
        let (cluster, backend) = new();
        list(&backend, "one").await.unwrap();
        cluster.set_pod_status(&pod_name("one"), status(json!({"phase": "Succeeded"})));
        cluster.keep_deleted(60);
        let restarted = backend_with(&cluster, &descriptor(), TOKEN);
        let outages = async {
            for _ in 0..3 {
                tokio::time::sleep(Duration::from_secs(5)).await;
                cluster.fail("pod", brief.clone());
                tokio::time::sleep(Duration::from_secs(20)).await;
                cluster.recover("pod");
            }
        };
        let (result, ()) = tokio::join!(prepare(&restarted, "list", json!({})), outages);
        result.unwrap();
        assert_eq!(count(&cluster, "create_pod"), 2);
    }
}

/// The cluster goes away between `prepare` and the command. The tool slots are
/// shared by all sessions, so no call may hold one while it waits for it.
#[tokio::test(start_paused = true)]
async fn an_outage_does_not_hold_the_tool_slots() {
    use codemason_types::resource::{
        MAX_CONCURRENT_TOOLS, acquire_tool_permit, available_tool_permits,
    };
    for brief in brief_errors() {
        let (cluster, backend) = new();
        list(&backend, "one").await.unwrap();
        tokio::time::advance(Duration::from_secs(6)).await;
        let away = ClusterError::NotStarted("connection refused".to_string());
        cluster.fail("exec", away);
        cluster.fail("pod", brief.clone());
        cluster.fail("volume", brief.clone());
        // The other calls arrive while the first one looks, and share its look.
        cluster.delay_next("pod", Duration::from_secs(1));
        let before = cluster.calls().len();
        let calls = futures::future::join_all((0..MAX_CONCURRENT_TOOLS).map(|_| async {
            prepare(&backend, "list", json!({})).await.unwrap();
            let _permit = acquire_tool_permit().await.unwrap();
            list_error(&backend, "one").await
        }));
        let look = async {
            tokio::time::sleep(Duration::from_secs(3)).await;
            available_tool_permits()
        };
        let (errors, free) = tokio::join!(calls, look);
        assert_eq!(free, MAX_CONCURRENT_TOOLS, "{brief:?}");
        for error in errors {
            assert!(error.contains(&brief.to_string()), "{error}");
            assert!(!error.contains("may have run"), "{error}");
        }
        // One look, one attempt at each command, and one start for all of them.
        let calls = cluster.calls().split_off(before);
        let made = |name: &str| calls.iter().filter(|call| call.starts_with(name)).count();
        assert_eq!(made("exec"), MAX_CONCURRENT_TOOLS);
        assert_eq!((made("pod"), made("volume")), (1, 1), "{calls:?}");
        assert_eq!(count(&cluster, "create_pod"), 1);
    }
}

/// The time may have gone into a login program, which gets more of it when the
/// client is made.
#[tokio::test(start_paused = true)]
async fn a_start_without_an_answer_connects_again() {
    let cluster = Arc::new(FakeCluster::default());
    let connected = Arc::new(AtomicUsize::new(0));
    let (shared, counter) = (Arc::clone(&cluster), Arc::clone(&connected));
    let backend = backend_with(&cluster, &descriptor(), TOKEN).with_connector(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        Ok(Arc::clone(&shared) as Arc<dyn ClusterApi>)
    });
    cluster.fail("volume", ClusterError::Timeout(30));
    prepare(&backend, "list", json!({})).await.unwrap_err();
    assert_eq!(connected.load(Ordering::SeqCst), 1);
    cluster.recover("volume");
    tokio::time::advance(Duration::from_secs(61)).await;
    prepare(&backend, "list", json!({})).await.unwrap();
    assert_eq!(connected.load(Ordering::SeqCst), 2);
}

/// Nobody would be left to see the new pod run.
#[tokio::test(start_paused = true)]
async fn no_pod_is_created_after_the_limit() {
    let (cluster, backend) = new();
    list(&backend, "one").await.unwrap();
    let name = pod_name("one");
    let uid = cluster.pod(&name).await.unwrap().unwrap().metadata.uid;
    cluster.set_pod_status(&name, status(json!({"phase": "Succeeded"})));
    cluster.keep_deleted(10_000);
    let restarted = backend_with(&cluster, &descriptor(), TOKEN);
    let removal = async {
        tokio::time::sleep(Duration::from_secs(290)).await;
        // This look sees that the pod is gone, but only after the limit.
        cluster.delay_next("pod", Duration::from_secs(20));
        tokio::time::sleep(Duration::from_secs(5)).await;
        cluster.keep_deleted(0);
        cluster.delete_pod(&name, &uid.unwrap()).await.unwrap();
    };
    let (prepared, ()) = tokio::join!(prepare(&restarted, "list", json!({})), removal);
    let error = prepared.unwrap_err().to_string();
    assert!(error.contains("the old pod was not removed"), "{error}");
    assert_eq!(left(&cluster).await, (false, false));
    assert_eq!(count(&cluster, "create_pod"), 1);
}

#[tokio::test(start_paused = true)]
async fn a_refused_read_ends_the_start_at_once() {
    for (read, nth) in FIRST_READS {
        let (cluster, backend) = new();
        let refusal = ClusterError::Denied("Unauthorized".to_string());
        cluster.fail_nth(read, nth, refusal);
        let started = Instant::now();
        let error = list_error(&backend, "one").await;
        assert!(error.contains("Unauthorized"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(1), "{read} {nth}");
        assert_eq!(count(&cluster, "create_pod"), 0);
    }
}

/// The cluster may have done what was asked.
#[tokio::test(start_paused = true)]
async fn a_change_without_a_clear_answer_is_not_repeated() {
    for brief in brief_errors() {
        for change in ["create_volume", "delete_pod"] {
            let (cluster, backend) = new();
            if change == "delete_pod" {
                list(&backend, "one").await.unwrap();
                cluster.set_pod_status(&pod_name("one"), status(json!({"phase": "Succeeded"})));
            }
            cluster.fail(change, brief.clone());
            let restarted = backend_with(&cluster, &descriptor(), TOKEN);
            list_error(&restarted, "one").await;
            assert_eq!(count(&cluster, change), 1, "{brief:?}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_cluster_that_stays_away_ends_the_start_at_the_limit() {
    for brief in brief_errors() {
        let (cluster, backend) = new();
        cluster.set_new_pod_status(waiting("ContainerCreating", ""));
        let started = Instant::now();
        let events = async {
            tokio::time::sleep(Duration::from_secs(5)).await;
            cluster.fail("pod", brief.clone());
        };
        let (error, ()) = tokio::join!(list_error(&backend, "one"), events);
        assert!(error.contains("within 300 s"), "{error}");
        assert!(error.contains(&brief.to_string()), "{error}");
        assert!((300..305).contains(&started.elapsed().as_secs()), "{error}");
        cluster.recover("pod");
        assert_eq!(left(&cluster).await, (false, false));
    }
}

#[tokio::test(start_paused = true)]
async fn a_refused_look_at_a_starting_pod_ends_the_start() {
    let (cluster, backend) = new();
    cluster.set_new_pod_status(waiting("ContainerCreating", ""));
    let started = Instant::now();
    let events = async {
        tokio::time::sleep(Duration::from_secs(5)).await;
        cluster.fail("pod", ClusterError::Denied("Unauthorized".to_string()));
    };
    let (error, ()) = tokio::join!(list_error(&backend, "one"), events);
    assert!(error.contains("Unauthorized"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(8));
    cluster.recover("pod");
    assert_eq!(left(&cluster).await, (false, false));
}

/// Some clusters add a container of their own to every pod.
#[tokio::test(start_paused = true)]
async fn only_the_sandbox_container_counts() {
    let sidecar = || container("proxy", json!({"running": {}}));
    for (phase, state, reason) in [
        (
            "Pending",
            json!({"waiting": {"reason": "InvalidImageName"}}),
            "InvalidImageName",
        ),
        (
            "Running",
            json!({"waiting": {"reason": "ContainerCreating"}}),
            "ContainerCreating",
        ),
        (
            "Running",
            json!({"terminated": {"exitCode": 128, "reason": "StartError"}}),
            "StartError",
        ),
    ] {
        let (cluster, backend) = new();
        let containers = [sidecar(), container("sandbox", state)];
        let status = status(json!({"phase": phase, "containerStatuses": containers}));
        cluster.set_new_pod_status(status);
        let error = list_error(&backend, "one").await;
        assert!(error.contains(reason), "{error}");
    }
}

/// The pod waits for its secret, which is created after it.
#[tokio::test(start_paused = true)]
async fn a_pod_waiting_for_its_secret_is_waited_for() {
    let (cluster, backend) = new();
    cluster.set_new_pod_status(waiting("CreateContainerConfigError", "secret not found"));
    let start = async {
        tokio::time::sleep(Duration::from_secs(60)).await;
        cluster.set_pod_status(&pod_name("one"), running());
    };
    let (result, ()) = tokio::join!(list(&backend, "one"), start);
    result.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_failure_is_replayed_for_60_seconds() {
    let (cluster, backend) = new();
    let quota = ClusterError::Rejected("exceeded quota".to_string());
    cluster.fail("create_pod", quota);
    let first = list_error(&backend, "one").await;
    let calls = cluster.calls();
    tokio::time::advance(Duration::from_secs(59)).await;
    assert_eq!(list_error(&backend, "one").await, first);
    assert_eq!(cluster.calls(), calls);
    // Another session has not failed yet.
    list_error(&backend, "two").await;
    assert_eq!(count(&cluster, "create_pod"), 2);
    cluster.recover("create_pod");
    tokio::time::advance(Duration::from_secs(2)).await;
    list(&backend, "one").await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_vanished_pod_is_replaced_once() {
    let (cluster, backend) = new();
    let name = pod_name("one");
    list(&backend, "one").await.unwrap();
    let vanish = async || {
        let pod = cluster.pod(&name).await.unwrap().unwrap();
        let uid = pod.metadata.uid.unwrap();
        cluster.delete_pod(&name, &uid).await.unwrap();
    };
    vanish().await;
    list(&backend, "one").await.unwrap();
    assert_eq!(count(&cluster, "create_pod"), 2);
    assert_eq!(cluster.execs().len(), 3);

    vanish().await;
    cluster.next_exec(Err(ClusterError::NotStarted("no container".to_string())));
    let error = list_error(&backend, "one").await;
    assert!(error.contains("no container"), "{error}");
    assert_eq!(count(&cluster, "create_pod"), 3);
    assert_eq!(cluster.execs().len(), 5);
}

/// For a moment the cluster still calls a pod running that has just ended.
#[tokio::test(start_paused = true)]
async fn a_pod_that_has_just_ended_is_replaced() {
    let (cluster, backend) = new();
    list(&backend, "one").await.unwrap();
    cluster.next_exec(Err(ClusterError::NotStarted("no container".to_string())));
    let end = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        cluster.set_pod_status(&pod_name("one"), status(json!({"phase": "Succeeded"})));
    };
    let (result, ()) = tokio::join!(list(&backend, "one"), end);
    result.unwrap();
    assert_eq!(count(&cluster, "create_pod"), 2);
    assert_eq!(cluster.execs().len(), 3);
}

/// The pods of parallel calls vanish together, and one new pod serves them.
#[tokio::test(start_paused = true)]
async fn parallel_calls_replace_a_vanished_pod_once() {
    let (cluster, backend) = new();
    list(&backend, "one").await.unwrap();
    cluster.set_pod_status(&pod_name("one"), status(json!({"phase": "Succeeded"})));
    let calls = (0..8).map(|_| list(&backend, "one"));
    for result in futures::future::join_all(calls).await {
        result.unwrap();
    }
    assert_eq!(count(&cluster, "create_pod"), 2);
}

/// Deleting a pod that still runs would end the other commands in it.
#[tokio::test(start_paused = true)]
async fn a_running_pod_is_not_replaced() {
    let (cluster, backend) = new();
    list(&backend, "one").await.unwrap();
    cluster.next_exec(Err(ClusterError::NotStarted("no connection".to_string())));
    list(&backend, "one").await.unwrap();
    assert_eq!(cluster.execs().len(), 3);
    assert_eq!(count(&cluster, "delete_pod"), 0);
}

#[tokio::test(start_paused = true)]
async fn a_script_that_is_too_long_is_not_retried() {
    let (cluster, backend) = new();
    cluster.next_exec(Err(ClusterError::TooLong));
    let error = list_error(&backend, "one").await;
    assert!(error.contains("too long"), "{error}");
    assert_eq!(cluster.execs().len(), 1);
    assert_eq!(count(&cluster, "create_pod"), 1);
    assert_eq!(count(&cluster, "delete_pod"), 0);
}

#[tokio::test(start_paused = true)]
async fn a_lost_connection_is_not_repeated() {
    for lost in [
        ClusterError::OutcomeUnknown("connection reset".to_string()),
        ClusterError::Timeout(130),
    ] {
        let (cluster, backend) = new();
        cluster.next_exec(Err(lost.clone()));
        let error = list_error(&backend, "one").await;
        assert!(error.contains(&lost.to_string()), "{error}");
        assert!(error.contains("may have run"), "{error}");
        assert_eq!(cluster.execs().len(), 1);
        assert_eq!(count(&cluster, "create_pod"), 1);
    }
}

/// How a pod deleted during a command reports it: the command did run.
#[tokio::test]
async fn a_killed_command_is_a_result() {
    let (cluster, backend) = new();
    cluster.next_exec(Ok(SandboxOutput {
        exit_code: Some(137),
        stdout: b"partial".to_vec(),
        stderr: Vec::new(),
    }));
    let tool = NamedTool::new("Bash");
    let output = call(&backend, "one", &tool, json!({"command": "ls"})).await;
    assert_eq!(output.unwrap().metadata.unwrap()["exit_code"], 137);
    assert_eq!(cluster.execs().len(), 1);
}

/// `kube` does not renew every login, so a refused or slow one connects anew.
#[tokio::test(start_paused = true)]
async fn a_refused_login_connects_again() {
    for (refusal, connects) in [
        (ClusterError::Denied("Unauthorized".to_string()), 2),
        (ClusterError::Timeout(30), 2),
        (ClusterError::Rejected("exceeded quota".to_string()), 1),
    ] {
        let cluster = Arc::new(FakeCluster::default());
        let connected = Arc::new(AtomicUsize::new(0));
        let (shared, counter) = (Arc::clone(&cluster), Arc::clone(&connected));
        let backend = backend_with(&cluster, &descriptor(), TOKEN).with_connector(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            Ok(Arc::clone(&shared) as Arc<dyn ClusterApi>)
        });
        cluster.fail("volume", refusal);
        list_error(&backend, "one").await;
        cluster.recover("volume");
        tokio::time::advance(Duration::from_secs(61)).await;
        list(&backend, "one").await.unwrap();
        assert_eq!(connected.load(Ordering::SeqCst), connects);
    }
}

/// Sending a wrong password many times can lock the account.
#[tokio::test]
#[allow(clippy::await_holding_lock)] // The environment must stay as it is.
async fn a_login_that_the_proxy_refused_is_not_repeated() {
    let dir = crate::test_temp_dir().unwrap();
    let proxy = Proxy::start(Some(LOGIN_REFUSED)).await;
    let address = format!("http://me:{TOKEN}@{}", proxy.address);
    let server = "https://dev.example:6443";
    let (settings, _env) = proxied(dir.path(), server, None, &address, None);
    let real = connect(&settings).await.unwrap();
    let reason = "the proxy in front of it refused the login";

    // A start: calls that wait for it are told of the same failure.
    let (cluster, _) = new();
    let behind = Arc::clone(&real);
    let backend = backend_with(&cluster, &descriptor(), TOKEN)
        .with_connector(move || Ok(Arc::clone(&behind)));
    let calls = (0..5).map(|_| prepare(&backend, "list", json!({})));
    for prepared in futures::future::join_all(calls).await {
        let error = prepared.unwrap_err().to_string();
        assert!(error.contains(reason), "{error}");
    }
    assert_eq!(proxy.heads().len(), 1);

    // A command: the pod runs, and the proxy refuses the login from then on.
    let connected = Arc::new(AtomicUsize::new(0));
    let (shared, counter) = (Arc::clone(&cluster), Arc::clone(&connected));
    let backend = backend_with(&cluster, &descriptor(), TOKEN).with_connector(move || {
        Ok(match counter.fetch_add(1, Ordering::SeqCst) {
            0 => Arc::clone(&shared) as Arc<dyn ClusterApi>,
            _ => Arc::clone(&real),
        })
    });
    cluster.next_exec(Err(ClusterError::Timeout(120)));
    list_error(&backend, "one").await;
    for sent in 2..4 {
        let error = list_error(&backend, "one").await;
        assert!(error.contains(reason), "{error}");
        assert!(!error.contains("may have run"), "{error}");
        assert_eq!(proxy.heads().len(), sent, "one for each call");
        // The address of the proxy may have been corrected since.
        assert_eq!(connected.load(Ordering::SeqCst), sent);
    }
    assert_eq!(count(&cluster, "create_pod"), 1);
}

/// The time may have gone into a login program, which gets more of it when the
/// client is made. The command is not repeated.
#[tokio::test(start_paused = true)]
async fn a_command_without_an_answer_connects_again() {
    let cluster = Arc::new(FakeCluster::default());
    let connected = Arc::new(AtomicUsize::new(0));
    let (shared, counter) = (Arc::clone(&cluster), Arc::clone(&connected));
    let backend = backend_with(&cluster, &descriptor(), TOKEN).with_connector(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        Ok(Arc::clone(&shared) as Arc<dyn ClusterApi>)
    });
    cluster.next_exec(Err(ClusterError::Timeout(120)));
    list_error(&backend, "one").await;
    assert_eq!(cluster.execs().len(), 1);
    assert_eq!(connected.load(Ordering::SeqCst), 1);
    list(&backend, "one").await.unwrap();
    assert_eq!(connected.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn nothing_runs_on_the_host() {
    let text = || "reason".to_string();
    let errors = [
        ClusterError::Config(text()),
        ClusterError::Unreachable(text()),
        ClusterError::Denied(text()),
        ClusterError::Rejected(text()),
        ClusterError::Unclear(text()),
        ClusterError::Busy(text()),
        ClusterError::NotStarted(text()),
        ClusterError::TooLong,
        ClusterError::OutcomeUnknown(text()),
        ClusterError::Timeout(30),
    ];
    let steps = [
        "volume",
        "create_volume",
        "pod",
        "create_pod",
        "create_secret",
        "exec",
    ];
    for error in &errors {
        for step in steps {
            let (cluster, backend) = new();
            cluster.fail(step, error.clone());
            for tool in ["Bash", "read"] {
                let tool = NamedTool::new(tool);
                let input = json!({"command": "ls", "path": "a.txt"});
                let result = call(&backend, "one", &tool, input).await;
                let text = format!("{:#}", result.unwrap_err());
                assert!(text.contains(&error.to_string()), "{step}: {text}");
                assert_eq!(tool.runs.load(Ordering::SeqCst), 0, "{step}: {error:?}");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The sandboxes as the cleanup sees them (spec 7.7)
// ---------------------------------------------------------------------------

/// The spec of the sandbox of `session`, whose pod and volume a test makes.
fn sandbox_spec(installation: &str, session: &str) -> SandboxSpec {
    SandboxSpec {
        installation: installation.to_string(),
        backend_id: "dev".to_string(),
        session_id: session.to_string(),
        image: "alpine".to_string(),
        workspace: "/projects".to_string(),
        credential_names: vec![],
        cluster: KubernetesBackendConfig::default(),
    }
}

fn host_of(cluster: &Arc<FakeCluster>) -> KubernetesHost {
    let settings = KubernetesBackendConfig {
        context: "dev".to_string(),
        namespace: "codemason".to_string(),
        ..KubernetesBackendConfig::default()
    };
    KubernetesHost::new(Arc::clone(cluster) as Arc<dyn ClusterApi>, &settings, false)
}

async fn hosted(cluster: &Arc<FakeCluster>, session: &str) -> Option<HostedSandbox> {
    let all = host_of(cluster).list().await.unwrap().sandboxes;
    all.into_iter().find(|found| found.session_id == session)
}

/// The backend `dev` keeps workspaces `days`.
fn keeping(days: u64) -> HashMap<String, CleanupLimits> {
    let limits = CleanupLimits {
        keep: Duration::from_secs(days * 86_400),
        idle: Duration::from_hours(1),
    };
    HashMap::from([("dev".to_string(), limits)])
}

/// Runs one pass for the sessions of [`storage`], from which `gone` was deleted,
/// keeping workspaces `days`.
async fn clean(cluster: &Arc<FakeCluster>, days: u64) -> anyhow::Result<usize> {
    let report = report(cluster, days).await?;
    assert_eq!(report.errors, [""; 0]);
    Ok(report.stopped + report.deleted)
}

async fn report(cluster: &Arc<FakeCluster>, days: u64) -> anyhow::Result<CleanupReport> {
    let storage = storage();
    storage.create_session("gone", "/work").unwrap();
    storage.delete_session("gone").unwrap();
    let owner = Owner {
        storage: &storage,
        installation: "inst-1",
        limits: &keeping(days),
    };
    cleanup_pass(&host_of(cluster), &owner, chrono::Utc::now()).await
}

fn hours_ago(hours: i64) -> k8s_openapi::apimachinery::pkg::apis::meta::v1::Time {
    let at = chrono::Utc::now() - chrono::Duration::hours(hours);
    serde_json::from_value(json!(at.to_rfc3339())).unwrap()
}

#[tokio::test]
async fn pods_and_volumes_are_joined() {
    let cluster = Arc::new(FakeCluster::default());
    for session in ["both", "volume"] {
        let claim = volume(&sandbox_spec("inst-1", session));
        cluster.create_volume(&claim).await.unwrap();
    }
    for session in ["both", "pod"] {
        let pod = pod(&sandbox_spec("inst-1", session));
        cluster.create_pod(&pod).await.unwrap();
    }
    let host = host_of(&cluster);
    assert_eq!(host.target(), "Kubernetes: dev / codemason");
    assert_eq!(host.list().await.unwrap().sandboxes.len(), 3);
    for (session, state, has_container, size) in [
        ("both", SandboxState::Running, true, Some("10Gi")),
        ("volume", SandboxState::Stopped, false, Some("10Gi")),
        ("pod", SandboxState::Running, true, None),
    ] {
        let found = hosted(&cluster, session).await.unwrap();
        assert_eq!(found.name, pod_name(session));
        assert_eq!(found.installation, "inst-1");
        assert_eq!(found.backend_id.as_deref(), Some("dev"));
        assert_eq!((found.state, found.has_container), (state, has_container));
        assert_eq!(found.workspace_size.as_deref(), size, "{session}");
        assert!(found.created.is_some(), "{session}");
    }
}

#[tokio::test]
async fn an_object_without_a_session_annotation_is_left_out() {
    let cluster = Arc::new(FakeCluster::default());
    for (index, value) in [None, Some(""), Some("  ")].into_iter().enumerate() {
        let mut claim = volume(&sandbox_spec("inst-1", "gone"));
        claim.metadata.name = Some(format!("volume-{index}"));
        let mut pod = pod(&sandbox_spec("inst-1", "gone"));
        pod.metadata.name = Some(format!("pod-{index}"));
        for annotations in [
            &mut claim.metadata.annotations,
            &mut pod.metadata.annotations,
        ] {
            let annotations = annotations.as_mut().unwrap();
            annotations.remove("codemason.dev/session-id");
            if let Some(value) = value {
                annotations.insert("codemason.dev/session-id".to_string(), value.to_string());
            }
        }
        cluster.create_volume(&claim).await.unwrap();
        cluster.create_pod(&pod).await.unwrap();
    }
    let listed = host_of(&cluster).list().await.unwrap();
    assert_eq!(listed.sandboxes, []);
    let names = [
        "pod-0", "pod-1", "pod-2", "volume-0", "volume-1", "volume-2",
    ];
    assert!(listed.unreadable.iter().eq(names), "{listed:?}");
    assert_eq!(clean(&cluster, 0).await.unwrap(), 0);
}

/// A mark that cannot be read says neither that the session ended nor when.
#[tokio::test]
async fn an_unreadable_mark_leaves_the_sandbox_alone() {
    let cluster = Arc::new(FakeCluster::default());
    let spec = sandbox_spec("inst-1", "gone");
    let mut claim = volume(&spec);
    let annotations = claim.metadata.annotations.as_mut().unwrap();
    annotations.insert(
        "codemason.dev/ended-at".to_string(),
        "last week".to_string(),
    );
    cluster.create_volume(&claim).await.unwrap();
    cluster.create_pod(&pod(&spec)).await.unwrap();
    assert_eq!(clean(&cluster, 0).await.unwrap(), 0);
    let name = pod_name("gone");
    assert!(cluster.volume(&name).await.unwrap().is_some());
    assert!(cluster.pod(&name).await.unwrap().is_some());
}

#[tokio::test]
async fn a_finished_pod_of_an_open_session_is_removed() {
    for state in ["Succeeded", "Failed"] {
        let (cluster, backend) = new();
        list(&backend, "one").await.unwrap();
        assert_eq!(clean(&cluster, 0).await.unwrap(), 0, "it still runs");
        let name = pod_name("one");
        let end = json!({"exitCode": 0, "startedAt": "2026-12-24T10:00:00Z"});
        cluster.set_pod_status(
            &name,
            status(json!({"phase": state, "containerStatuses": [
                container("sandbox", json!({"terminated": end})),
            ]})),
        );
        assert_eq!(clean(&cluster, 0).await.unwrap(), 1);
        assert_eq!(left(&cluster).await, (false, false));
        assert!(cluster.volume(&name).await.unwrap().is_some());
    }
}

/// The workspace can be weeks old while its new pod starts at this moment.
#[tokio::test]
async fn the_age_of_a_starting_pod_is_its_own() {
    let cluster = Arc::new(FakeCluster::default());
    cluster.set_new_pod_status(waiting("ContainerCreating", ""));
    let spec = sandbox_spec("inst-1", "one");
    let mut claim = volume(&spec);
    claim.metadata.creation_timestamp = Some(hours_ago(500));
    cluster.create_volume(&claim).await.unwrap();
    cluster.create_pod(&pod(&spec)).await.unwrap();
    let found = hosted(&cluster, "one").await.unwrap();
    assert_eq!(found.state, SandboxState::Starting);
    assert_eq!(clean(&cluster, 7).await.unwrap(), 0);

    let name = pod_name("one");
    let young = cluster.pod(&name).await.unwrap().unwrap();
    let uid = young.metadata.uid.unwrap();
    cluster.delete_pod(&name, &uid).await.unwrap();
    let mut old = pod(&spec);
    old.metadata.creation_timestamp = Some(hours_ago(2));
    cluster.create_pod(&old).await.unwrap();
    assert_eq!(clean(&cluster, 7).await.unwrap(), 1);
    assert!(cluster.pod(&name).await.unwrap().is_none());
    assert!(cluster.volume(&name).await.unwrap().is_some());
}

#[tokio::test]
async fn a_pod_that_never_ran_is_told_from_one_that_did() {
    let cluster = Arc::new(FakeCluster::default());
    let spec = sandbox_spec("inst-1", "one");
    cluster.create_pod(&pod(&spec)).await.unwrap();
    let state = async |status: PodStatus| {
        cluster.set_pod_status(&pod_name("one"), status);
        hosted(&cluster, "one").await.unwrap().state
    };
    let ended = |end: Value| {
        status(json!({"phase": "Failed", "containerStatuses": [
            container("sandbox", json!({"terminated": end})),
        ]}))
    };
    let ran = json!({"exitCode": 137, "reason": "OOMKilled", "startedAt": "2026-12-24T10:00:00Z"});
    assert_eq!(state(ended(ran)).await, SandboxState::Stopped);
    // So a cluster reports a container whose program could not be started.
    let never =
        json!({"exitCode": 128, "reason": "StartError", "startedAt": "1970-01-01T00:00:00Z"});
    for (status, reason) in [
        (ended(never), "StartError"),
        (
            status(json!({"phase": "Failed", "reason": "Evicted"})),
            "Evicted",
        ),
        (waiting("ImagePullBackOff", ""), "ImagePullBackOff"),
        (waiting("InvalidImageName", ""), "InvalidImageName"),
    ] {
        let found = state(status).await;
        let SandboxState::Failed(text) = &found else {
            panic!("{reason}: {found:?}");
        };
        assert!(text.contains(reason), "{text}");
    }
}

/// What the cluster is already removing is not removed again.
#[tokio::test]
async fn objects_being_deleted_are_gone() {
    let (cluster, backend) = new();
    list(&backend, "one").await.unwrap();
    cluster.keep_deleted(5);
    let found = hosted(&cluster, "one").await.unwrap();
    host_of(&cluster).stop(&found).await.unwrap();
    let found = hosted(&cluster, "one").await.unwrap();
    assert_eq!(
        (found.state, found.has_container),
        (SandboxState::Stopped, false)
    );

    let claim = {
        let mut claim = volume(&sandbox_spec("inst-1", "gone"));
        claim.metadata.deletion_timestamp = Some(hours_ago(1));
        claim
    };
    cluster.create_volume(&claim).await.unwrap();
    assert_eq!(hosted(&cluster, "gone").await, None);
}

#[tokio::test]
async fn an_ended_session_loses_its_pod_and_then_its_volume() {
    let cluster = Arc::new(FakeCluster::default());
    let spec = sandbox_spec("inst-1", "gone");
    cluster.create_volume(&volume(&spec)).await.unwrap();
    cluster.create_pod(&pod(&spec)).await.unwrap();
    // Another installation has the same session id.
    let theirs = sandbox_spec("inst-2", "gone");
    cluster.create_volume(&volume(&theirs)).await.unwrap();
    cluster.create_pod(&pod(&theirs)).await.unwrap();

    assert_eq!(clean(&cluster, 7).await.unwrap(), 1);
    let name = pod_name("gone");
    assert!(cluster.pod(&name).await.unwrap().is_none());
    let found = host_of(&cluster).list().await.unwrap().sandboxes;
    let ours = found.iter().find(|s| s.installation == "inst-1").unwrap();
    let age = chrono::Utc::now() - ours.ended_at.unwrap();
    assert!(age.num_seconds() < 60, "{age}");

    // With the mark in place, only the days decide.
    assert_eq!(clean(&cluster, 7).await.unwrap(), 0);
    assert_eq!(clean(&cluster, 0).await.unwrap(), 1);
    assert!(cluster.volume(&name).await.unwrap().is_none());
    let their_name = object_name("inst-2", "dev", "gone");
    assert!(cluster.volume(&their_name).await.unwrap().is_some());
    assert!(cluster.pod(&their_name).await.unwrap().is_some());
}

/// The backend took the sandbox into use after the pass had looked at it: its
/// start removes the mark, and that must save the workspace.
#[tokio::test(start_paused = true)]
async fn a_volume_that_changed_since_the_list_is_kept() {
    let (cluster, backend) = new();
    let name = pod_name("one");
    let claim = volume(&sandbox_spec("inst-1", "one"));
    cluster.create_volume(&claim).await.unwrap();
    let uid = cluster.volume(&name).await.unwrap().unwrap();
    let uid = uid.metadata.uid.unwrap();
    let now = chrono::Utc::now();
    cluster
        .set_ended_at(&name, &uid, None, Some(now))
        .await
        .unwrap();
    let host = host_of(&cluster);
    let listed = hosted(&cluster, "one").await.unwrap();
    assert!(listed.ended_at.is_some());

    list(&backend, "one").await.unwrap();
    let refused = host.delete(&listed).await.unwrap_err();
    assert!(refused.cause.is::<SandboxChanged>(), "{refused:?}");
    assert_eq!(refused.left, Left::Unchanged);
    let refused = host.set_ended_at(&listed, Some(now)).await.unwrap_err();
    assert!(refused.is::<SandboxChanged>(), "{refused}");
    assert_eq!(left(&cluster).await, (true, true));
    let kept = hosted(&cluster, "one").await.unwrap();
    assert_eq!(kept.ended_at, None);
    list(&backend, "one").await.unwrap();
    assert_eq!(count(&cluster, "create_pod"), 1);
}

/// A new pod and a new volume took the names of the listed ones.
#[tokio::test]
async fn new_objects_of_the_same_name_survive() {
    let cluster = Arc::new(FakeCluster::default());
    let spec = sandbox_spec("inst-1", "one");
    let make = async || {
        cluster.create_volume(&volume(&spec)).await.unwrap();
        cluster.create_pod(&pod(&spec)).await.unwrap();
    };
    make().await;
    let host = host_of(&cluster);
    let old = hosted(&cluster, "one").await.unwrap();
    host.delete(&old).await.unwrap();
    assert_eq!(hosted(&cluster, "one").await, None);
    make().await;
    let new = hosted(&cluster, "one").await.unwrap();
    host.stop(&old).await.unwrap();
    host.delete(&old).await.unwrap();
    host.set_ended_at(&old, Some(chrono::Utc::now()))
        .await
        .unwrap_err();
    assert_eq!(hosted(&cluster, "one").await, Some(new));
}

#[tokio::test]
async fn a_sub_agent_uses_the_sandbox_of_its_open_root() {
    let (cluster, backend) = new();
    list(&backend, "child").await.unwrap();
    let owner = Owner {
        storage: &storage(),
        installation: "inst-1",
        limits: &keeping(0),
    };
    let rows = list_sandboxes(&host_of(&cluster), &owner, chrono::Utc::now()).await;
    let rows = rows.unwrap().rows;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].sandbox.session_id, "one");
    assert_eq!(rows[0].usage, SandboxUse::Open);
    assert_eq!(clean(&cluster, 0).await.unwrap(), 0);
}

#[tokio::test]
async fn a_pass_lists_each_kind_once_and_stops_at_a_refused_login() {
    let cluster = Arc::new(FakeCluster::default());
    clean(&cluster, 0).await.unwrap();
    let selector = "app.kubernetes.io/managed-by=codemason";
    let lists = [format!("pods {selector}"), format!("volumes {selector}")];
    assert_eq!(cluster.calls(), lists);

    cluster.fail("pods", ClusterError::Denied("Unauthorized".to_string()));
    let error = clean(&cluster, 0).await.unwrap_err();
    assert!(error.is::<LoginRefused>(), "{error}");
    assert_eq!(cluster.calls().len(), 3, "the login is not sent again");

    // Without an answer only a login program can be to blame.
    cluster.fail("pods", ClusterError::Timeout(30));
    for login_program in [false, true] {
        let api = Arc::clone(&cluster) as Arc<dyn ClusterApi>;
        let host = KubernetesHost::new(api, &KubernetesBackendConfig::default(), login_program);
        let error = host.list().await.unwrap_err();
        assert!(!error.is::<LoginRefused>(), "{error}");
        assert_eq!(error.is::<LoginUnanswered>(), login_program);
    }
}

/// The volume goes first, so a delete can fail after the files are lost.
#[tokio::test]
async fn a_failed_delete_says_what_it_did() {
    let denied = || ClusterError::Denied("no".to_string());
    let rejected = || ClusterError::Rejected("no".to_string());
    let unclear = || ClusterError::Unclear("HTTP 500".to_string());
    let unreachable = || ClusterError::Unreachable("reset".to_string());
    for (call, error, left) in [
        ("delete_volume", denied(), Left::Unchanged),
        ("delete_volume", rejected(), Left::Unchanged),
        ("delete_volume", unclear(), Left::Unknown),
        ("delete_volume", unreachable(), Left::Unknown),
        ("delete_volume", ClusterError::Timeout(30), Left::Unknown),
        ("delete_pod", denied(), Left::Container),
        ("delete_pod", rejected(), Left::Container),
        ("delete_pod", unclear(), Left::Container),
        ("delete_pod", ClusterError::Timeout(30), Left::Container),
    ] {
        let cluster = Arc::new(FakeCluster::default());
        let spec = sandbox_spec("inst-1", "one");
        cluster.create_volume(&volume(&spec)).await.unwrap();
        cluster.create_pod(&pod(&spec)).await.unwrap();
        cluster.fail(call, error.clone());
        let found = hosted(&cluster, "one").await.unwrap();
        let failed = host_of(&cluster).delete(&found).await.unwrap_err();
        assert_eq!(failed.left, left, "{call}: {error}");
    }
    // A stop, and a delete of what an earlier one left, only touch the pod.
    for (error, left) in [
        (rejected(), Left::Unchanged),
        (unclear(), Left::Unknown),
        (ClusterError::Timeout(30), Left::Unknown),
    ] {
        let cluster = Arc::new(FakeCluster::default());
        let pod = pod(&sandbox_spec("inst-1", "one"));
        cluster.create_pod(&pod).await.unwrap();
        cluster.fail("delete_pod", error);
        let found = hosted(&cluster, "one").await.unwrap();
        let host = host_of(&cluster);
        assert_eq!(host.stop(&found).await.unwrap_err().left, left);
        assert_eq!(host.delete(&found).await.unwrap_err().left, left);
    }
}

/// The pod runs on without a volume. It must not keep an open session in a
/// workspace that is lost.
#[tokio::test(start_paused = true)]
async fn a_pod_whose_volume_is_gone_can_be_removed_and_replaced() {
    let (cluster, backend) = new();
    list(&backend, "one").await.unwrap();
    let whole = hosted(&cluster, "one").await.unwrap();
    assert!(whole.has_workspace);
    cluster.fail("delete_pod", ClusterError::Rejected("no".to_string()));
    let failed = host_of(&cluster).delete(&whole).await.unwrap_err();
    assert_eq!(failed.left, Left::Container);
    cluster.recover("delete_pod");

    let rest = hosted(&cluster, "one").await.expect("it is still listed");
    assert_eq!((rest.has_container, rest.has_workspace), (true, false));
    // Until it is removed, the calls of its session still run in it.
    list(&backend, "one").await.unwrap();
    assert_eq!(count(&cluster, "create_pod"), 1);

    assert_eq!(clean(&cluster, 7).await.unwrap(), 1, "a pass removes it");
    assert_eq!(hosted(&cluster, "one").await, None);
    tokio::time::sleep(Duration::from_secs(10)).await;
    list(&backend, "one").await.unwrap();
    let new = hosted(&cluster, "one").await.unwrap();
    assert!(new.has_container && new.has_workspace, "a new, empty one");

    // A person can remove it too.
    cluster.fail("delete_pod", ClusterError::Rejected("no".to_string()));
    host_of(&cluster).delete(&new).await.unwrap_err();
    cluster.recover("delete_pod");
    let rest = hosted(&cluster, "one").await.unwrap();
    host_of(&cluster).delete(&rest).await.unwrap();
    assert_eq!(hosted(&cluster, "one").await, None);
}

/// Such as one restored by hand. The session works in it, so its pod must stay.
#[tokio::test]
async fn a_volume_that_cannot_be_read_keeps_its_pod() {
    for session in ["one", "gone", "unheard-of"] {
        let cluster = Arc::new(FakeCluster::default());
        let spec = sandbox_spec("inst-1", session);
        let mut claim = volume(&spec);
        claim.metadata.annotations = None;
        cluster.create_volume(&claim).await.unwrap();
        cluster.create_pod(&pod(&spec)).await.unwrap();
        let listed = host_of(&cluster).list().await.unwrap();
        assert_eq!(listed.sandboxes, [], "{session}");
        // One name for both of its objects.
        assert!(listed.unreadable.iter().eq([&pod_name(session)]));
        assert_eq!(clean(&cluster, 0).await.unwrap(), 0, "{session}");
        assert!(cluster.pod(&pod_name(session)).await.unwrap().is_some());
    }
}

/// The list cannot show it, so it is asked for by name before a pod is removed.
#[tokio::test]
async fn a_volume_that_is_not_listed_keeps_its_pod() {
    for session in ["one", "gone", "unheard-of"] {
        let cluster = Arc::new(FakeCluster::default());
        let spec = sandbox_spec("inst-1", session);
        let mut claim = volume(&spec);
        claim.metadata.labels = None;
        cluster.create_volume(&claim).await.unwrap();
        cluster.create_pod(&pod(&spec)).await.unwrap();
        let name = pod_name(session);
        let report = report(&cluster, 0).await.unwrap();
        assert_eq!((report.stopped, report.deleted), (0, 0), "{session}");
        let expected = format!("{name}: a workspace of this name is still there");
        assert!(report.errors[0].starts_with(&expected), "{report:?}");

        // A person's delete asks as well.
        let row = SandboxRow {
            sandbox: hosted(&cluster, session).await.unwrap(),
            usage: SandboxUse::Open,
        };
        let refused = delete_sandbox(&host_of(&cluster), &row).await.unwrap_err();
        assert_eq!(refused.left, Left::Unchanged);
        assert!(cluster.pod(&name).await.unwrap().is_some(), "{session}");
    }
}

#[tokio::test]
async fn a_pod_stays_when_its_volume_cannot_be_looked_up() {
    let cluster = Arc::new(FakeCluster::default());
    let pod = pod(&sandbox_spec("inst-1", "one"));
    cluster.create_pod(&pod).await.unwrap();
    cluster.fail("volume", ClusterError::Unclear("HTTP 500".to_string()));
    let failed = report(&cluster, 0).await.unwrap();
    assert_eq!((failed.stopped, failed.errors.len()), (0, 1), "{failed:?}");
    assert!(failed.errors[0].contains("HTTP 500"), "{failed:?}");
    let row = SandboxRow {
        sandbox: hosted(&cluster, "one").await.unwrap(),
        usage: SandboxUse::Open,
    };
    let refused = delete_sandbox(&host_of(&cluster), &row).await.unwrap_err();
    assert_eq!(refused.left, Left::Unchanged);
    assert!(hosted(&cluster, "one").await.is_some(), "it stays");

    cluster.recover("volume");
    assert_eq!(clean(&cluster, 0).await.unwrap(), 1, "it is surely alone");
}
