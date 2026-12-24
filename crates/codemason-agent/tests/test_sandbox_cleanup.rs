//! The cleanup of hosted sandboxes (spec `k8sspec` section 7.7), on a host that
//! records what it is asked to do.
//!
//! These rules delete users' files for good, so most tests state what must
//! *not* happen.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, TimeZone as _, Utc};
use codemason_agent::backend::hosted::inventory::{
    Owner, SandboxUse, delete_sandbox, list_sandboxes, stop_sandbox,
};
use codemason_agent::backend::hosted::janitor::{
    CleanupReport, HostSource, SandboxJanitor, cleanup_pass,
};
use codemason_agent::backend::hosted::{HostedSandbox, LoginRefused, SandboxHost, SandboxState};
use codemason_agent::event::EventBus;
use codemason_agent::session::SessionManager;
use codemason_agent::storage::Storage;
use codemason_config::{BackendConfig, Config};
use parking_lot::Mutex;
use serde_json::json;
use tokio::sync::mpsc;
use tokio::time::Instant;

const OURS: &str = "inst-1";
const DAY: Duration = Duration::from_hours(24);
const HOUR: Duration = Duration::from_hours(1);

fn day(day: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, day, 12, 0, 0).unwrap()
}

/// A running sandbox of `session`, made on 1 December.
fn sandbox(session: &str) -> HostedSandbox {
    HostedSandbox {
        name: format!("sb-{session}"),
        installation: OURS.to_string(),
        session_id: session.to_string(),
        state: SandboxState::Running,
        has_container: true,
        created: Some(day(1)),
        ended_at: None,
        workspace_size: Some("10Gi".to_string()),
        guard: format!("guard-{session}"),
    }
}

/// Called with each change before it happens.
type Hook = Box<dyn Fn(&str) + Send + Sync>;

/// A host that does what it is asked and writes it down.
#[derive(Default)]
struct Recorder {
    sandboxes: Mutex<Vec<HostedSandbox>>,
    changes: Mutex<Vec<String>>,
    /// Changes that fail, such as `delete sb-one`, and whether with a refused
    /// login.
    failures: Mutex<HashMap<String, bool>>,
    /// The error of every list, and whether it is a refused login.
    unlisted: Mutex<Option<bool>>,
    hangs: bool,
    hook: Mutex<Option<Hook>>,
    /// Told of every list.
    passes: Option<mpsc::UnboundedSender<Instant>>,
}

fn failure(login: bool) -> anyhow::Error {
    if login {
        LoginRefused("no".to_string()).into()
    } else {
        anyhow::anyhow!("broken")
    }
}

impl Recorder {
    fn with(sandboxes: Vec<HostedSandbox>) -> Self {
        Self {
            sandboxes: Mutex::new(sandboxes),
            ..Self::default()
        }
    }

    fn changes(&self) -> Vec<String> {
        self.changes.lock().clone()
    }

    fn change(
        &self,
        what: &str,
        sandbox: &HostedSandbox,
        apply: impl FnOnce(&mut Vec<HostedSandbox>, usize),
    ) -> anyhow::Result<()> {
        let change = format!("{what} {}", sandbox.name);
        if let Some(hook) = &*self.hook.lock() {
            hook(&change);
        }
        self.changes.lock().push(change.clone());
        if let Some(login) = self.failures.lock().get(&change) {
            return Err(failure(*login));
        }
        let mut sandboxes = self.sandboxes.lock();
        let at = sandboxes.iter().position(|s| s.guard == sandbox.guard);
        apply(&mut sandboxes, at.expect("a listed sandbox"));
        Ok(())
    }
}

#[async_trait]
impl SandboxHost for Recorder {
    fn target(&self) -> String {
        "Test: host".to_string()
    }

    async fn missing_permissions(&self) -> anyhow::Result<Vec<String>> {
        Ok(vec![])
    }

    async fn list(&self) -> anyhow::Result<Vec<HostedSandbox>> {
        if let Some(passes) = &self.passes {
            passes.send(Instant::now()).unwrap();
        }
        if self.hangs {
            std::future::pending::<()>().await;
        }
        let unlisted = *self.unlisted.lock();
        match unlisted {
            Some(login) => Err(failure(login)),
            None => Ok(self.sandboxes.lock().clone()),
        }
    }

    async fn stop(&self, sandbox: &HostedSandbox) -> anyhow::Result<()> {
        self.change("stop", sandbox, |all, at| {
            all[at].has_container = false;
            all[at].state = SandboxState::Stopped;
        })
    }

    async fn delete(&self, sandbox: &HostedSandbox) -> anyhow::Result<()> {
        self.change("delete", sandbox, |all, at| drop(all.remove(at)))
    }

    async fn set_ended_at(
        &self,
        sandbox: &HostedSandbox,
        at: Option<DateTime<Utc>>,
    ) -> anyhow::Result<()> {
        let what = if at.is_some() { "mark" } else { "unmark" };
        self.change(what, sandbox, |all, index| all[index].ended_at = at)
    }
}

/// A database with the sessions `open` and `archived`; every other one is gone.
fn storage() -> Arc<Storage> {
    let storage = Storage::open_in_memory().unwrap();
    storage.create_session("open", "/work").unwrap();
    storage.create_session("archived", "/work").unwrap();
    storage.archive_session("archived").unwrap();
    Arc::new(storage)
}

/// Makes every later look at the sessions fail.
fn break_sessions(storage: &Storage) {
    let conn = storage.conn_lock_for_test().unwrap();
    conn.execute_batch("ALTER TABLE sessions RENAME TO unreadable")
        .unwrap();
}

fn owner(storage: &Arc<Storage>, keep: Duration) -> Owner<'_> {
    Owner {
        storage,
        installation: OURS,
        keep,
        idle: HOUR,
    }
}

async fn pass(host: &Recorder, storage: &Arc<Storage>, now: DateTime<Utc>) -> CleanupReport {
    cleanup_pass(host, &owner(storage, 7 * DAY), now)
        .await
        .unwrap()
}

#[tokio::test]
async fn an_unreadable_database_deletes_nothing() {
    let storage = storage();
    let ended = HostedSandbox {
        ended_at: Some(day(1)),
        ..sandbox("gone")
    };
    let host = Recorder::with(vec![ended, sandbox("open"), sandbox("archived")]);
    break_sessions(&storage);
    for keep in [Duration::ZERO, 7 * DAY] {
        let result = cleanup_pass(&host, &owner(&storage, keep), day(24)).await;
        assert!(result.is_err(), "{result:?}");
    }
    assert_eq!(host.changes(), [""; 0]);
}

/// The database breaks when the pass is half done: nothing changes from there.
#[tokio::test]
async fn a_database_that_breaks_midway_ends_the_pass() {
    let storage = storage();
    let host = Recorder::with(vec![sandbox("a"), sandbox("b"), sandbox("c")]);
    let broken = Arc::clone(&storage);
    let once = std::sync::Once::new();
    *host.hook.lock() = Some(Box::new(move |_| {
        once.call_once(|| break_sessions(&broken))
    }));
    let result = cleanup_pass(&host, &owner(&storage, Duration::ZERO), day(24)).await;
    assert!(result.is_err(), "{result:?}");
    assert_eq!(host.changes(), ["delete sb-a"]);
}

#[tokio::test]
async fn another_installation_is_never_touched() {
    let storage = storage();
    let theirs = |session: &str, state: SandboxState| HostedSandbox {
        installation: "inst-2".to_string(),
        has_container: state != SandboxState::Stopped,
        state,
        ended_at: Some(day(1)),
        ..sandbox(session)
    };
    let host = Recorder::with(vec![
        theirs("gone", SandboxState::Running),
        theirs("archived", SandboxState::Stopped),
        theirs("open", SandboxState::Starting),
        HostedSandbox {
            installation: String::new(),
            ..sandbox("unlabelled")
        },
    ]);
    let owner = owner(&storage, Duration::ZERO);
    let report = cleanup_pass(&host, &owner, day(24)).await.unwrap();
    assert_eq!(report, CleanupReport::default());

    for row in list_sandboxes(&host, &owner, day(24)).await.unwrap() {
        assert_eq!(row.usage, SandboxUse::OtherInstallation);
        for refused in [
            stop_sandbox(&host, &row).await,
            delete_sandbox(&host, &row).await,
        ] {
            let error = refused.unwrap_err().to_string();
            assert!(error.contains("another codemason installation"), "{error}");
        }
    }
    assert_eq!(host.changes(), [""; 0]);
}

#[tokio::test]
async fn an_open_session_keeps_a_running_sandbox() {
    let storage = storage();
    let host = Recorder::with(vec![sandbox("open")]);
    let report = pass(&host, &storage, day(24)).await;
    assert_eq!(report, CleanupReport::default());
    assert_eq!(host.changes(), [""; 0]);
}

#[tokio::test]
async fn a_sandbox_that_never_ran_is_stopped() {
    let storage = storage();
    for state in [
        SandboxState::Starting,
        SandboxState::Failed("ImagePullBackOff".to_string()),
    ] {
        let host = Recorder::with(vec![HostedSandbox {
            state,
            ..sandbox("open")
        }]);
        pass(&host, &storage, day(1) + HOUR - Duration::from_secs(1)).await;
        assert_eq!(host.changes(), [""; 0], "too young");
        let report = pass(&host, &storage, day(1) + HOUR).await;
        assert_eq!(report.stopped, 1);
        assert_eq!(host.changes(), ["stop sb-open"]);
    }
    // Its age is unknown, which is not the same as old.
    let host = Recorder::with(vec![HostedSandbox {
        state: SandboxState::Starting,
        created: None,
        ..sandbox("open")
    }]);
    pass(&host, &storage, day(24)).await;
    assert_eq!(host.changes(), [""; 0], "of unknown age");
}

/// A machine that is shut down reports no container, and is then left alone.
#[tokio::test]
async fn a_finished_container_of_an_open_session_is_stopped_once() {
    let storage = storage();
    let host = Recorder::with(vec![HostedSandbox {
        state: SandboxState::Stopped,
        ..sandbox("open")
    }]);
    pass(&host, &storage, day(1)).await;
    pass(&host, &storage, day(24)).await;
    assert_eq!(host.changes(), ["stop sb-open"]);
}

#[tokio::test]
async fn an_archived_session_keeps_its_workspace() {
    let storage = storage();
    let host = Recorder::with(vec![sandbox("archived")]);
    pass(&host, &storage, day(1)).await;
    let later = cleanup_pass(&host, &owner(&storage, Duration::ZERO), day(1) + 400 * DAY).await;
    assert_eq!(later.unwrap(), CleanupReport::default());
    assert_eq!(host.changes(), ["stop sb-archived"]);
}

#[tokio::test]
async fn an_ended_session_is_marked_then_deleted() {
    let storage = storage();
    let host = Recorder::with(vec![sandbox("gone")]);
    let first = pass(&host, &storage, day(1)).await;
    assert_eq!((first.stopped, first.deleted), (1, 0));
    assert_eq!(host.changes(), ["stop sb-gone", "mark sb-gone"]);

    let row = list_sandboxes(&host, &owner(&storage, 7 * DAY), day(7)).await;
    let delete_after = day(8);
    assert_eq!(row.unwrap()[0].usage, SandboxUse::Ended { delete_after });

    pass(&host, &storage, day(7)).await;
    assert_eq!(host.changes().len(), 2, "kept for 6 days");
    let last = pass(&host, &storage, day(8)).await;
    assert_eq!((last.stopped, last.deleted), (0, 1));
    assert_eq!(host.changes()[2..], ["delete sb-gone"]);
}

#[tokio::test]
async fn an_unmarked_ended_row_counts_from_now() {
    let storage = storage();
    let host = Recorder::with(vec![sandbox("gone")]);
    let use_with = async |keep: Duration| {
        let rows = list_sandboxes(&host, &owner(&storage, keep), day(1)).await;
        rows.unwrap().remove(0).usage
    };
    let delete_after = day(8);
    assert_eq!(use_with(7 * DAY).await, SandboxUse::Ended { delete_after });
    // More days than a date can hold is for ever, not a panic or the past.
    let delete_after = DateTime::<Utc>::MAX_UTC;
    let endless = SandboxUse::Ended { delete_after };
    assert_eq!(use_with(DAY * u32::MAX).await, endless);
}

#[tokio::test]
async fn keep_zero_deletes_at_once() {
    let storage = storage();
    let host = Recorder::with(vec![sandbox("gone")]);
    let report = cleanup_pass(&host, &owner(&storage, Duration::ZERO), day(1)).await;
    assert_eq!(report.unwrap().deleted, 1);
    assert_eq!(host.changes(), ["delete sb-gone"]);
}

/// Each sandbox's session is looked up again right before its own turn, not all
/// of them at the start.
#[tokio::test]
async fn a_session_that_returns_keeps_its_workspace() {
    let storage = storage();
    let host = Recorder::with(vec![sandbox("a"), sandbox("b"), sandbox("c")]);
    let restored = Arc::clone(&storage);
    *host.hook.lock() = Some(Box::new(move |change| {
        if change == "delete sb-a" {
            restored.create_session("b", "/work").unwrap();
        }
    }));
    let report = cleanup_pass(&host, &owner(&storage, Duration::ZERO), day(1)).await;
    assert_eq!(report.unwrap().deleted, 2);
    assert_eq!(host.changes(), ["delete sb-a", "delete sb-c"]);
}

/// Otherwise the old mark would count when the session ends for good, and the
/// workspace would go at once.
#[tokio::test]
async fn the_mark_of_a_returned_session_is_removed() {
    let storage = storage();
    let marked = |session: &str| HostedSandbox {
        ended_at: Some(day(1)),
        state: SandboxState::Stopped,
        has_container: false,
        ..sandbox(session)
    };
    let host = Recorder::with(vec![marked("open"), marked("archived")]);
    pass(&host, &storage, day(20)).await;
    assert_eq!(host.changes(), ["unmark sb-open", "unmark sb-archived"]);

    storage.delete_session("open").unwrap();
    pass(&host, &storage, day(21)).await;
    pass(&host, &storage, day(27)).await;
    assert_eq!(host.changes()[2..], ["mark sb-open"], "6 days later");
    pass(&host, &storage, day(28)).await;
    assert_eq!(host.changes()[3..], ["delete sb-open"]);
}

#[tokio::test]
async fn one_failure_does_not_stop_the_rest() {
    // A missing permission reads like a refused login, but lists still work.
    for login in [false, true] {
        let storage = storage();
        let host = Recorder::with(vec![sandbox("a"), sandbox("b")]);
        let failing = ("delete sb-a".to_string(), login);
        host.failures.lock().extend([failing]);
        let report = cleanup_pass(&host, &owner(&storage, Duration::ZERO), day(1)).await;
        let report = report.unwrap();
        assert_eq!(report.deleted, 1);
        assert_eq!(report.errors.len(), 1);
        assert!(report.errors[0].contains("sb-a"), "{:?}", report.errors);
        assert_eq!(host.changes(), ["delete sb-a", "delete sb-b"]);
    }
}

/// A login that is refused in the middle is not sent again for every sandbox.
#[tokio::test]
async fn a_login_refused_midway_ends_the_pass() {
    let storage = storage();
    let host = Arc::new(Recorder::with(vec![sandbox("a"), sandbox("b")]));
    let failing = ("delete sb-a".to_string(), true);
    host.failures.lock().extend([failing]);
    let refusing = Arc::downgrade(&host);
    *host.hook.lock() = Some(Box::new(move |_| {
        *refusing.upgrade().unwrap().unlisted.lock() = Some(true);
    }));
    let error = cleanup_pass(&*host, &owner(&storage, Duration::ZERO), day(1)).await;
    assert!(error.unwrap_err().is::<LoginRefused>());
    assert_eq!(host.changes(), ["delete sb-a"]);
}

// ---------------------------------------------------------------------------
// The loop
// ---------------------------------------------------------------------------

/// Hosts by backend id. The `url` of an entry stands for its place.
#[derive(Default)]
struct Hosts {
    places: HashMap<String, Arc<Recorder>>,
    /// Every connection, by backend id.
    connections: Mutex<Vec<String>>,
    /// Entries whose login is refused.
    refused: Mutex<Vec<String>>,
    /// Entries whose login never ends.
    waits: Vec<String>,
}

#[async_trait]
impl HostSource for Hosts {
    fn place(&self, descriptor: &BackendConfig) -> Option<anyhow::Result<String>> {
        Some(Ok(descriptor.url.clone()?))
    }

    async fn connect(&self, descriptor: &BackendConfig) -> anyhow::Result<Arc<dyn SandboxHost>> {
        let id = &descriptor.id;
        self.connections.lock().push(id.clone());
        if self.waits.contains(id) {
            std::future::pending::<()>().await;
        }
        if self.refused.lock().contains(id) {
            return Err(failure(true));
        }
        Ok(Arc::clone(&self.places[id]) as Arc<dyn SandboxHost>)
    }
}

/// A config with one entry for each id, place and days to keep.
fn config(entries: &[(&str, &str, u32)]) -> Arc<Config> {
    let entries: Vec<_> = entries
        .iter()
        .map(|(id, place, keep)| {
            json!({"id": id, "kind": "kubernetes", "url": place, "kubernetes": {
                "context": "c", "namespace": "n", "keep_workspace_days": keep,
            }})
        })
        .collect();
    Arc::new(serde_json::from_value(json!({"backends": entries})).unwrap())
}

/// A sandbox of this database whose session is gone.
fn ended_in(storage: &Storage) -> HostedSandbox {
    HostedSandbox {
        installation: storage.installation_id().unwrap(),
        ..sandbox("gone")
    }
}

/// Starts a janitor on a config that the test can change.
fn start(
    config: Arc<Config>,
    storage: &Arc<Storage>,
    hosts: &Arc<Hosts>,
) -> (SandboxJanitor, Arc<Mutex<Arc<Config>>>) {
    let live = Arc::new(Mutex::new(config));
    let read = Arc::clone(&live);
    let janitor = SandboxJanitor::start_with(
        move || Arc::clone(&read.lock()),
        Arc::clone(storage),
        Arc::clone(hosts) as Arc<dyn HostSource>,
    );
    (janitor, live)
}

async fn minutes(minutes: u64) {
    tokio::time::sleep(Duration::from_secs(minutes * 60)).await;
}

#[tokio::test(start_paused = true)]
async fn an_unreachable_host_does_not_hold_up_another() {
    let storage = storage();
    let good = Arc::new(Recorder::with(vec![ended_in(&storage)]));
    let hosts = Arc::new(Hosts {
        places: HashMap::from([
            (
                "a".to_string(),
                Arc::new(Recorder {
                    hangs: true,
                    ..Recorder::default()
                }),
            ),
            ("b".to_string(), Arc::clone(&good)),
        ]),
        ..Hosts::default()
    });
    let entries = config(&[("a", "one", 0), ("b", "two", 0)]);
    let (_janitor, _) = start(entries, &storage, &hosts);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(good.changes(), ["delete sb-gone"]);
    // The first one is given up, so the next pass comes.
    good.sandboxes.lock().push(ended_in(&storage));
    minutes(7).await;
    assert_eq!(good.changes().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn the_loop_reads_the_config_at_each_pass() {
    let storage = storage();
    let host = Arc::new(Recorder::with(vec![ended_in(&storage)]));
    let hosts = Arc::new(Hosts {
        places: HashMap::from([("a".to_string(), Arc::clone(&host))]),
        ..Hosts::default()
    });
    let (janitor, live) = start(config(&[]), &storage, &hosts);
    minutes(11).await;
    assert_eq!(*hosts.connections.lock(), [""; 0], "no entry");

    *live.lock() = config(&[("a", "one", 7)]);
    minutes(6).await;
    assert_eq!(host.changes(), ["stop sb-gone", "mark sb-gone"]);
    assert_eq!(*hosts.connections.lock(), ["a"]);
    minutes(6).await;
    assert_eq!(*hosts.connections.lock(), ["a"], "it stays connected");

    *live.lock() = config(&[("a", "one", 0)]);
    minutes(6).await;
    assert_eq!(host.changes()[2..], ["delete sb-gone"]);

    drop(janitor);
    host.sandboxes.lock().push(ended_in(&storage));
    minutes(20).await;
    assert_eq!(host.changes().len(), 3, "the loop ended with its handle");
}

/// Two entries for one place are one visit, with the more careful limits.
#[tokio::test(start_paused = true)]
async fn one_place_is_visited_once() {
    let storage = storage();
    let host = Arc::new(Recorder::with(vec![ended_in(&storage)]));
    let hosts = Arc::new(Hosts {
        places: HashMap::from([
            ("a".to_string(), Arc::clone(&host)),
            ("b".to_string(), Arc::clone(&host)),
        ]),
        ..Hosts::default()
    });
    let entries = config(&[("a", "one", 0), ("b", "one", 7)]);
    let (_janitor, _) = start(entries, &storage, &hosts);
    minutes(1).await;
    assert_eq!(*hosts.connections.lock(), ["a"]);
    assert_eq!(host.changes(), ["stop sb-gone", "mark sb-gone"]);
}

/// An entry given only as `execution_backend` has sandboxes too.
#[tokio::test(start_paused = true)]
async fn the_selected_backend_is_covered() {
    let storage = storage();
    let host = Arc::new(Recorder::with(vec![ended_in(&storage)]));
    let hosts = Arc::new(Hosts {
        places: HashMap::from([("a".to_string(), Arc::clone(&host))]),
        ..Hosts::default()
    });
    let inline = json!({"execution_backend": {
        "id": "a", "kind": "kubernetes", "url": "one",
        "kubernetes": {"context": "c", "namespace": "n", "keep_workspace_days": 0},
    }});
    let inline = Arc::new(serde_json::from_value(inline).unwrap());
    let (_janitor, _) = start(inline, &storage, &hosts);
    minutes(1).await;
    assert_eq!(host.changes(), ["delete sb-gone"]);
}

/// A login program may open a browser, so a login that failed is not tried at
/// every pass. A changed entry is a new attempt.
#[tokio::test(start_paused = true)]
async fn a_refused_login_is_not_repeated_at_every_pass() {
    for waits in [false, true] {
        let storage = storage();
        let host = Arc::new(Recorder::default());
        let hosts = Arc::new(Hosts {
            places: HashMap::from([("a".to_string(), host)]),
            refused: Mutex::new(vec!["a".to_string()]),
            waits: waits.then(|| "a".to_string()).into_iter().collect(),
            ..Hosts::default()
        });
        let (_janitor, live) = start(config(&[("a", "one", 7)]), &storage, &hosts);
        minutes(5 * 60).await;
        assert_eq!(hosts.connections.lock().len(), 1, "waits: {waits}");
        *live.lock() = config(&[("a", "one", 6)]);
        minutes(7).await;
        assert_eq!(hosts.connections.lock().len(), 2, "waits: {waits}");
        minutes(7 * 60).await;
        assert_eq!(hosts.connections.lock().len(), 3, "waits: {waits}");
    }
}

/// The login ran out after the connection was made.
#[tokio::test(start_paused = true)]
async fn a_login_that_runs_out_is_made_anew_later() {
    let storage = storage();
    let (passes, mut seen) = mpsc::unbounded_channel();
    let host = Arc::new(Recorder {
        unlisted: Mutex::new(Some(true)),
        passes: Some(passes),
        ..Recorder::default()
    });
    let hosts = Arc::new(Hosts {
        places: HashMap::from([("a".to_string(), host)]),
        ..Hosts::default()
    });
    let (_janitor, _) = start(config(&[("a", "one", 7)]), &storage, &hosts);
    let first = seen.recv().await.unwrap();
    let second = seen.recv().await.unwrap();
    assert!(second - first >= 6 * HOUR, "{:?}", second - first);
    assert_eq!(*hosts.connections.lock(), ["a", "a"]);
}

#[tokio::test(start_paused = true)]
async fn archiving_and_deleting_wake_the_janitor() {
    let storage = storage();
    let (passes, mut seen) = mpsc::unbounded_channel();
    let hosts = Arc::new(Hosts {
        places: HashMap::from([(
            "a".to_string(),
            Arc::new(Recorder {
                passes: Some(passes),
                ..Recorder::default()
            }),
        )]),
        ..Hosts::default()
    });
    let manager = SessionManager::new(Arc::clone(&storage), Arc::new(EventBus::new(16)));
    let session = manager.create_session(PathBuf::from("/work")).unwrap();
    let (_janitor, _) = start(config(&[("a", "one", 7)]), &storage, &hosts);
    let mut last = seen.recv().await.unwrap();
    for change in ["archive", "delete"] {
        minutes(1).await;
        if change == "archive" {
            manager.archive_session(&session.id).unwrap();
        } else {
            manager.delete_session(&session.id).unwrap();
        }
        let next = seen.recv().await.unwrap();
        assert!(next - last < Duration::from_secs(90), "{change}");
        last = next;
    }
    let next = seen.recv().await.unwrap();
    assert_eq!((next - last).as_secs(), 300, "by itself");
}
