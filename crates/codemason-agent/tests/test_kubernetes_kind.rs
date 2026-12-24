//! The `kubernetes` kind as the app selects it (spec `k8sspec` sections 7.1 and
//! 10): one adapter per configured entry and session database, and no tool on
//! the host when the sandbox cannot start.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use codemason_agent::backend::{
    BackendToolCall, ExecutionBackend, resolve_backend, resolve_backend_for_config,
    resolve_backend_with_secrets,
};
use codemason_agent::storage::Storage;
use codemason_config::{Config, ExecutionBackendKind};
use serde_json::{Value, json};

use crate::test_kubernetes_api::{Env, kubeconfig};
use crate::test_sandbox_dispatch::{NamedTool, ctx};

fn entry() -> Value {
    json!({
        "id": "dev-cluster", "kind": "kubernetes", "image": "debian:stable",
        "kubernetes": {"context": "dev", "namespace": "codemason", "kubeconfig": "/no/such/file"},
    })
}

fn config(entry: &Value) -> Config {
    let config = json!({"execution_backend": "kubernetes", "backends": [entry]});
    serde_json::from_value(config).expect("parse config")
}

fn database() -> Arc<Storage> {
    let storage = Storage::open_in_memory().expect("database");
    storage.create_session("one", "/work").expect("session");
    Arc::new(storage)
}

/// Whether both are the same adapter, not only equal ones.
fn same(a: &Arc<dyn ExecutionBackend>, b: &Arc<dyn ExecutionBackend>) -> bool {
    Arc::as_ptr(a).cast::<()>() == Arc::as_ptr(b).cast::<()>()
}

#[test]
fn resolves_to_an_adapter_of_its_own_kind() {
    let backend = resolve_backend_for_config(&config(&entry()), Path::new("/projects/x"));
    assert_eq!(backend.kind(), ExecutionBackendKind::Kubernetes);
}

/// The adapter holds the locks and the known pods of the sessions, and is
/// resolved again for every tool call.
#[test]
fn two_folders_share_one_adapter() {
    let (config, storage) = (config(&entry()), database());
    let resolve =
        |dir| resolve_backend_with_secrets(&config, Path::new(dir), Some(Arc::clone(&storage)));
    assert!(same(&resolve("/projects/x"), &resolve("/projects/x")));
    assert!(same(&resolve("/projects/x"), &resolve("/projects/y")));
}

/// Two handles of one database see the same sessions, whose pods have the same
/// names, so they must share the locks too.
#[test]
fn two_handles_of_one_database_share_one_adapter() {
    let dir = crate::test_temp_dir().expect("scratch");
    let resolve = || {
        let storage = Storage::open(&dir.path().join("codemason.db")).expect("database");
        resolve_backend_with_secrets(&config(&entry()), dir.path(), Some(Arc::new(storage)))
    };
    assert!(same(&resolve(), &resolve()));
}

#[test]
fn a_changed_cluster_block_is_not_served_from_cache() {
    let storage = database();
    let resolve = |entry: &Value, storage: Option<&Arc<Storage>>| {
        resolve_backend_with_secrets(&config(entry), Path::new("/projects/x"), storage.cloned())
    };
    let first = resolve(&entry(), Some(&storage));
    for (field, value) in [
        ("/id", json!("other")),
        ("/image", json!("alpine")),
        ("/kubernetes/context", json!("prod")),
        ("/kubernetes/namespace", json!("other")),
        ("/kubernetes/kubeconfig", json!("/no/other/file")),
    ] {
        let mut changed = entry();
        *changed.pointer_mut(field).expect(field) = value;
        assert!(!same(&first, &resolve(&changed, Some(&storage))), "{field}");
    }
    for (field, value) in [
        ("name", json!("Dev")),
        ("workspace", json!("/work")),
        ("credentials", json!(["GITHUB_TOKEN"])),
    ] {
        let mut changed = entry();
        changed[field] = value;
        assert!(!same(&first, &resolve(&changed, Some(&storage))), "{field}");
    }
    for (field, value) in [
        ("cpu", json!("2")),
        ("idle_timeout_minutes", json!(30)),
        ("service_account", json!("sandbox")),
    ] {
        let mut changed = entry();
        changed["kubernetes"][field] = value;
        assert!(!same(&first, &resolve(&changed, Some(&storage))), "{field}");
    }
    assert!(!same(&first, &resolve(&entry(), Some(&database()))));
    assert!(!same(&first, &resolve(&entry(), None)));
    assert!(same(&first, &resolve(&entry(), Some(&storage))));
}

/// Calls tools through the resolved backend and returns what the model is told.
/// Every call must fail, without the tool's own code running, and a failed
/// `prepare` must say the same as the call.
async fn refusals(entry: &Value, storage: Option<Arc<Storage>>) -> Vec<String> {
    let mut texts = Vec::new();
    for tool in ["Bash", "read", "Write", "webfetch"] {
        let tool = NamedTool::new(tool);
        let mut ctx = ctx();
        ctx.session_id = "one".to_string();
        let backend =
            resolve_backend_with_secrets(&config(entry), &ctx.working_dir, storage.clone());
        let call = BackendToolCall {
            tool: &tool,
            input: json!({"command": "ls", "path": "a.txt", "content": "x"}),
            ctx: &ctx,
        };
        let prepared = backend.prepare(&call).await;
        let error = backend.execute_tool(call).await.expect_err("must fail");
        if let Err(prepared) = prepared {
            assert_eq!(prepared.to_string(), error.to_string());
        }
        assert_eq!(tool.runs.load(Ordering::SeqCst), 0, "ran on the host");
        texts.push(error.to_string());
    }
    texts
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // The environment must stay as it is.
async fn an_unreachable_cluster_runs_nothing_on_the_host() {
    let _env = Env::with(&[]);
    let dir = crate::test_temp_dir().expect("scratch");
    // Nothing listens on the discard port.
    let file = kubeconfig(dir.path(), "http://127.0.0.1:9", "{}");
    let mut entry = entry();
    entry["kubernetes"]["kubeconfig"] = json!(file);
    let storage = database();
    // A start keeps trying for 300 s, which paused time skips. `Bash` cannot run
    // on it, so this start fails first, and the calls below are told of it.
    let mut ctx = ctx();
    ctx.session_id = "one".to_string();
    let backend = resolve_backend_with_secrets(
        &config(&entry),
        &ctx.working_dir,
        Some(Arc::clone(&storage)),
    );
    let call = BackendToolCall {
        tool: &NamedTool::new("read"),
        input: json!({"path": "a.txt"}),
        ctx: &ctx,
    };
    tokio::time::pause();
    backend.prepare(&call).await.expect_err("must fail");
    tokio::time::resume();
    let texts = refusals(&entry, Some(storage)).await;
    assert!(texts[0].contains("cannot reach the cluster"), "{texts:?}");
    assert!(texts[0].contains("not executed on the host"), "{texts:?}");
}

#[tokio::test]
async fn an_incomplete_entry_runs_nothing_on_the_host() {
    for (field, named) in [
        ("/image", "`image`"),
        ("/kubernetes/context", "`context`"),
        ("/kubernetes/namespace", "`namespace`"),
    ] {
        let mut entry = entry();
        *entry.pointer_mut(field).expect(field) = json!("");
        let texts = refusals(&entry, Some(database())).await;
        assert!(texts[0].contains(named), "{texts:?}");
    }
    let texts = refusals(&entry(), Some(database())).await;
    assert!(texts[0].contains("/no/such/file"), "{texts:?}");
    let bare = json!({"id": "c", "kind": "kubernetes"});
    refusals(&bare, Some(database())).await;
}

#[tokio::test]
async fn a_missing_database_runs_nothing_on_the_host() {
    let texts = refusals(&entry(), None).await;
    assert!(texts[0].contains("no session database"), "{texts:?}");
}

/// Without the id of the installation, the sandbox of a session has no name.
#[tokio::test]
async fn an_unreadable_database_runs_nothing_on_the_host() {
    let dir = crate::test_temp_dir().expect("scratch");
    let file = dir.path().join("codemason.db");
    let storage = Storage::open(&file).expect("database");
    let other = rusqlite::Connection::open(&file).expect("second connection");
    other
        .execute_batch("DROP TABLE settings")
        .expect("damage it");
    let texts = refusals(&entry(), Some(Arc::new(storage))).await;
    assert!(texts[0].contains("session database"), "{texts:?}");
    assert!(texts[0].contains("not executed on the host"), "{texts:?}");
}

/// Only a hosted sandbox starts something ahead of the call.
#[tokio::test]
async fn the_other_backends_prepare_nothing() {
    for kind in ["local", "docker", "podman", "remote"] {
        let entry = json!({"id": "it", "kind": kind, "image": "alpine", "url": "http://127.0.0.1:9", "api_key": "k"});
        let config = json!({"execution_backend": kind, "backends": [entry]});
        let config: Config = serde_json::from_value(config).unwrap();
        let ctx = ctx();
        let tool = NamedTool::new("Bash");
        let call = BackendToolCall {
            tool: &tool,
            input: json!({"command": "ls"}),
            ctx: &ctx,
        };
        let backend = resolve_backend_with_secrets(&config, &ctx.working_dir, None);
        assert_eq!(backend.kind().as_str(), kind);
        backend.prepare(&call).await.expect(kind);
        assert_eq!(tool.runs.load(Ordering::SeqCst), 0);
    }
}

/// A sandbox cannot be made from the kind alone.
#[tokio::test]
async fn a_kind_without_an_entry_says_that_it_needs_one() {
    for kind in [
        ExecutionBackendKind::Docker,
        ExecutionBackendKind::Podman,
        ExecutionBackendKind::Kubernetes,
    ] {
        let (tool, ctx) = (NamedTool::new("Bash"), ctx());
        let call = BackendToolCall {
            tool: &tool,
            input: json!({"command": "ls"}),
            ctx: &ctx,
        };
        let error = resolve_backend(kind).execute_tool(call).await.unwrap_err();
        let text = error.to_string();
        assert!(
            text.contains("needs a configured `backends` entry"),
            "{text}"
        );
        assert!(text.contains("not executed on the host"), "{text}");
        assert_eq!(tool.runs.load(Ordering::SeqCst), 0);
    }
}
