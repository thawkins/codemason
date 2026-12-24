//! Whose limits and whose database decide about a hosted sandbox (spec `k8sspec`
//! section 7.7): the loop of the cleanup on clusters in memory.
//!
//! Every sandbox here has a workspace that the cleanup could delete. Each test
//! states which one must stay.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use codemason_agent::backend::hosted::janitor::{HostSource, SandboxJanitor};
use codemason_agent::backend::hosted::{SandboxHost, object_name};
use codemason_agent::backend::kubernetes::fake::FakeCluster;
use codemason_agent::backend::kubernetes::{
    ClusterApi, ClusterError, KubernetesHost, SandboxSpec, pod, volume,
};
use codemason_agent::storage::Storage;
use codemason_config::{BackendConfig, Config, KubernetesBackendConfig};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{ObjectMeta, Time};
use serde_json::{Value, json};

const ENDED_AT: &str = "codemason.dev/ended-at";
const BACKEND: &str = "codemason.dev/backend-id";

/// Clusters by address, which is the `url` of an entry. An entry without one
/// cannot be read.
#[derive(Default)]
struct Clusters {
    by_address: HashMap<String, Arc<FakeCluster>>,
    login_program: bool,
}

impl Clusters {
    /// `cluster` at each of `addresses`.
    fn of(cluster: &Arc<FakeCluster>, addresses: &[&str]) -> Self {
        let one = |address: &&str| ((*address).to_string(), Arc::clone(cluster));
        Self {
            by_address: addresses.iter().map(one).collect(),
            login_program: false,
        }
    }
}

#[async_trait]
impl HostSource for Clusters {
    fn place(&self, descriptor: &BackendConfig) -> Option<anyhow::Result<String>> {
        Some(descriptor.url.clone().context("there is no such context"))
    }

    async fn connect(&self, descriptor: &BackendConfig) -> anyhow::Result<Arc<dyn SandboxHost>> {
        let cluster = Arc::clone(&self.by_address[descriptor.url.as_ref().unwrap()]);
        let settings = KubernetesBackendConfig::default();
        let host = KubernetesHost::new(cluster, &settings, self.login_program);
        Ok(Arc::new(host))
    }
}

/// An entry that keeps workspaces `days` and lets a pod take `minutes` to run.
fn entry(id: &str, address: Option<&str>, days: u32, minutes: u32) -> Value {
    json!({"id": id, "kind": "kubernetes", "url": address, "kubernetes": {
        "context": "c", "namespace": "n", "keep_workspace_days": days,
        "idle_timeout_minutes": minutes,
    }})
}

/// Runs the cleanup with `entries` for `minutes`.
async fn run(entries: Vec<Value>, storage: &Arc<Storage>, clusters: Clusters, minutes: u64) {
    let config: Config = serde_json::from_value(json!({"backends": entries})).unwrap();
    let config = Arc::new(config);
    let read = move || Ok(Arc::clone(&config));
    let _janitor = SandboxJanitor::start_with(read, Arc::clone(storage), Arc::new(clusters));
    tokio::time::sleep(Duration::from_mins(minutes)).await;
}

fn hours_ago(hours: i64) -> DateTime<Utc> {
    Utc::now() - chrono::Duration::hours(hours)
}

/// The pod and the volume of one sandbox, and how a test changes them.
struct Made {
    backend: &'static str,
    session: &'static str,
    /// Hours since the volume was made.
    age: i64,
    /// Hours since the session was found to have ended.
    ended: Option<i64>,
    /// Whether the objects name their backend.
    named: bool,
}

/// A sandbox of a month ago whose session ended two days ago.
const ENDED: Made = Made {
    backend: "dev",
    session: "gone",
    age: 24 * 30,
    ended: Some(48),
    named: true,
};

fn name(storage: &Storage, made: &Made) -> String {
    let installation = storage.installation_id().unwrap();
    object_name(&installation, made.backend, made.session)
}

async fn make(cluster: &FakeCluster, storage: &Storage, made: &Made) {
    let spec = SandboxSpec {
        installation: storage.installation_id().unwrap(),
        backend_id: made.backend.to_string(),
        session_id: made.session.to_string(),
        image: "alpine".to_string(),
        workspace: "/projects".to_string(),
        credential_names: vec![],
        cluster: KubernetesBackendConfig::default(),
    };
    let change = |metadata: &mut ObjectMeta, hours: i64| {
        let at = json!(hours_ago(hours).to_rfc3339());
        metadata.creation_timestamp = Some(serde_json::from_value::<Time>(at).unwrap());
        if !made.named {
            metadata.annotations.as_mut().unwrap().remove(BACKEND);
        }
    };
    let mut claim = volume(&spec);
    change(&mut claim.metadata, made.age);
    if let Some(hours) = made.ended {
        let annotations = claim.metadata.annotations.as_mut().unwrap();
        annotations.insert(ENDED_AT.to_string(), hours_ago(hours).to_rfc3339());
    }
    cluster.create_volume(&claim).await.unwrap();
    let mut pod = pod(&spec);
    change(&mut pod.metadata, 2);
    cluster.create_pod(&pod).await.unwrap();
}

/// Whether the pod and the volume of `made` are there.
async fn left(cluster: &FakeCluster, storage: &Storage, made: &Made) -> (bool, bool) {
    let name = name(storage, made);
    let pod = cluster.pod(&name).await.unwrap();
    let volume = cluster.volume(&name).await.unwrap();
    (pod.is_some(), volume.is_some())
}

/// When the volume of `made` says that its session ended.
async fn mark(cluster: &FakeCluster, storage: &Storage, made: &Made) -> Option<DateTime<Utc>> {
    let claim = cluster.volume(&name(storage, made)).await.unwrap().unwrap();
    let text = claim.metadata.annotations.unwrap().remove(ENDED_AT)?;
    Some(text.parse().unwrap())
}

/// A database in which `sessions` were deleted.
fn deleted(sessions: &[&str]) -> Arc<Storage> {
    let storage = Storage::open_in_memory().unwrap();
    for session in sessions {
        storage.create_session(session, "/work").unwrap();
        storage.delete_session(session).unwrap();
    }
    Arc::new(storage)
}

/// Two entries made a sandbox each on one cluster. The session of both ended two
/// days ago; one entry keeps workspaces a day, the other seven.
async fn long_and_short(entries: Vec<Value>, addresses: &[&str]) -> [(bool, bool); 2] {
    let storage = deleted(&["gone"]);
    let cluster = Arc::new(FakeCluster::default());
    let both = ["long", "short"].map(|backend| Made { backend, ..ENDED });
    for made in &both {
        make(&cluster, &storage, made).await;
    }
    run(entries, &storage, Clusters::of(&cluster, addresses), 1).await;
    [
        left(&cluster, &storage, &both[0]).await,
        left(&cluster, &storage, &both[1]).await,
    ]
}

#[tokio::test(start_paused = true)]
async fn the_sandbox_of_a_removed_entry_is_left_alone() {
    let entries = vec![entry("short", Some("one"), 1, 60)];
    let [long, short] = long_and_short(entries, &["one"]).await;
    assert_eq!(long, (true, true), "not stopped and not deleted");
    assert_eq!(short, (false, false));
}

#[tokio::test(start_paused = true)]
async fn an_unreadable_entry_still_protects_its_sandboxes() {
    let entries = vec![
        entry("long", None, 7, 60),
        entry("short", Some("one"), 1, 60),
    ];
    let [long, short] = long_and_short(entries, &["one"]).await;
    assert_eq!(long, (false, true), "stopped, and kept for 7 days");
    assert_eq!(short, (false, false));
}

#[tokio::test(start_paused = true)]
async fn two_addresses_of_one_cluster_do_not_mix_the_limits() {
    let entries = vec![
        entry("long", Some("one"), 7, 60),
        entry("short", Some("two"), 1, 60),
    ];
    let [long, short] = long_and_short(entries, &["one", "two"]).await;
    assert_eq!(long, (false, true), "stopped, and kept for 7 days");
    assert_eq!(short, (false, false));
}

#[tokio::test(start_paused = true)]
async fn a_sandbox_that_names_no_backend_is_left_alone() {
    let storage = deleted(&["gone"]);
    let cluster = Arc::new(FakeCluster::default());
    let unnamed = Made {
        named: false,
        ..ENDED
    };
    make(&cluster, &storage, &unnamed).await;
    let entries = vec![entry("dev", Some("one"), 0, 60)];
    run(entries, &storage, Clusters::of(&cluster, &["one"]), 1).await;
    assert_eq!(left(&cluster, &storage, &unnamed).await, (true, true));
}

/// Two pods have waited two hours for a node.
#[tokio::test(start_paused = true)]
async fn the_idle_limit_is_that_of_the_entry() {
    let storage = Arc::new(Storage::open_in_memory().unwrap());
    storage.create_session("open", "/work").unwrap();
    let cluster = Arc::new(FakeCluster::default());
    cluster.set_new_pod_status(serde_json::from_value(json!({"phase": "Pending"})).unwrap());
    let both = ["patient", "quick"].map(|backend| Made {
        backend,
        session: "open",
        ended: None,
        ..ENDED
    });
    for made in &both {
        make(&cluster, &storage, made).await;
    }
    let entries = vec![
        entry("patient", Some("one"), 7, 180),
        entry("quick", Some("one"), 7, 60),
    ];
    run(entries, &storage, Clusters::of(&cluster, &["one"]), 1).await;
    assert_eq!(left(&cluster, &storage, &both[0]).await, (true, true));
    assert_eq!(left(&cluster, &storage, &both[1]).await, (false, true));
}

/// The same id twice: nobody can tell which of them made the sandbox.
#[tokio::test(start_paused = true)]
async fn the_longer_limit_of_two_entries_with_one_id_counts() {
    for days in [[1, 7], [7, 1]] {
        let storage = deleted(&["gone"]);
        let cluster = Arc::new(FakeCluster::default());
        make(&cluster, &storage, &ENDED).await;
        let entries = days
            .map(|days| entry("dev", Some("one"), days, 60))
            .to_vec();
        run(entries, &storage, Clusters::of(&cluster, &["one"]), 1).await;
        let left = left(&cluster, &storage, &ENDED).await;
        assert_eq!(left, (false, true), "{days:?}");
    }
}

/// A second computer, or a backup put back: the copy never knew the session, and
/// yet it is the same installation.
#[tokio::test(start_paused = true)]
async fn a_copied_database_deletes_nothing_it_does_not_know() {
    let dir = crate::test_temp_dir().unwrap();
    let (original, copy) = (dir.path().join("a.db"), dir.path().join("b.db"));
    let storage = Storage::open(&original).unwrap();
    let installation = storage.installation_id().unwrap();
    storage.checkpoint_wal().unwrap();
    drop(storage);
    std::fs::copy(&original, &copy).unwrap();
    let original = Storage::open(&original).unwrap();
    original.create_session("gone", "/work").unwrap();
    let copy = Arc::new(Storage::open(&copy).unwrap());
    assert_eq!(copy.installation_id().unwrap(), installation);

    let cluster = Arc::new(FakeCluster::default());
    for made in [
        ENDED,
        Made {
            backend: "new",
            ended: None,
            ..ENDED
        },
    ] {
        make(&cluster, &copy, &made).await;
    }
    let entries = vec![
        entry("dev", Some("one"), 0, 60),
        entry("new", Some("one"), 7, 60),
    ];
    run(entries, &copy, Clusters::of(&cluster, &["one"]), 20).await;
    for made in [
        ENDED,
        Made {
            backend: "new",
            ended: None,
            ..ENDED
        },
    ] {
        assert_eq!(left(&cluster, &copy, &made).await, (true, true));
        let marked = mark(&cluster, &copy, &made).await.is_some();
        assert_eq!(marked, made.ended.is_some(), "the mark is as it was");
    }
}

/// The clock was behind when the mark was written, so it says nothing about how
/// long the session has been gone.
#[tokio::test(start_paused = true)]
async fn a_mark_from_before_its_volume_is_written_again() {
    let storage = deleted(&["gone"]);
    let cluster = Arc::new(FakeCluster::default());
    let made = Made { age: 1, ..ENDED };
    make(&cluster, &storage, &made).await;
    let entries = vec![entry("dev", Some("one"), 1, 60)];
    run(entries, &storage, Clusters::of(&cluster, &["one"]), 1).await;
    assert_eq!(left(&cluster, &storage, &made).await, (false, true));
    let mark = mark(&cluster, &storage, &made).await.unwrap();
    assert!(mark > hours_ago(1), "{mark}");
}

/// A slow answer can have many causes, so one of them is no failed login. A
/// second one in a row may be a login program that waits for the user.
#[tokio::test(start_paused = true)]
async fn only_a_second_missing_answer_pauses_a_host() {
    let storage = deleted(&[]);
    let lists = |cluster: &FakeCluster| {
        let calls = cluster.calls();
        calls.iter().filter(|call| call.starts_with("pods")).count()
    };
    for (once, passes) in [(true, 13), (false, 2)] {
        let cluster = Arc::new(FakeCluster::default());
        if once {
            cluster.fail_nth("pods", 1, ClusterError::Timeout(30));
        } else {
            cluster.fail("pods", ClusterError::Timeout(30));
        }
        let mut clusters = Clusters::of(&cluster, &["one"]);
        clusters.login_program = true;
        let entries = vec![entry("dev", Some("one"), 7, 60)];
        run(entries, &storage, clusters, 61).await;
        assert_eq!(lists(&cluster), passes, "once: {once}");
    }
}
