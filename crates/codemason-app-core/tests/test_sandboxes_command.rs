//! `/sandboxes` and the state behind the Sandboxes dialog (spec `k8sspec`
//! section 7.8), on hosts that record what they are asked to do.
//!
//! Deleting loses files for good, so most tests state what must stay.

#[path = "support/mod.rs"]
mod support;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::sync::MutexGuard;
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use codemason_agent::backend::hosted::inventory::SandboxUse;
use codemason_agent::backend::hosted::janitor::HostSource;
use codemason_agent::backend::hosted::{
    ChangeError, HostListing, HostUnreachable, HostedSandbox, Left, LoginRefused, SandboxHost,
    SandboxState,
};
use codemason_agent::message::Message;
use codemason_agent::session::processor::CachedConfig;
use codemason_agent::session::working::Working;
use codemason_agent::storage::Storage;
use codemason_app_core::app::{
    App, SANDBOX_DELETE_WARNING, SandboxAction, SandboxLoad, SandboxPanel, SandboxPanelRow,
    SessionView,
};
use codemason_app_core::status_text;
use codemason_config::{BackendConfig, Config};
use codemason_storage::SessionKind;
use parking_lot::Mutex;
use serde_json::{Value, json};

const OPEN: &str = "0be9c1f2-open";
const ARCHIVED: &str = "a4c1d2e3-archived";
const DELETED: &str = "4f2c91aa-deleted";
const UNKNOWN: &str = "77e0b5c4-unknown";
const OTHER: &str = "a4c1d2ff-other";

type Hook = Box<dyn Fn(&str) + Send + Sync>;

/// A host that does what it is asked and writes it down.
#[derive(Default)]
struct Host {
    sandboxes: Mutex<Vec<HostedSandbox>>,
    changes: Mutex<Vec<String>>,
    /// Why a change fails, such as `delete sb-one`: `partly` deletes the workspace
    /// only, `unclear` gives no clear answer, `panic` panics.
    failures: Mutex<HashMap<String, String>>,
    missing: Vec<String>,
    /// The names of its sandboxes that cannot be read.
    unreadable: Mutex<BTreeSet<String>>,
    /// Why it cannot be listed.
    unlisted: Mutex<Option<String>>,
    /// Lists wait while this is locked.
    gate: tokio::sync::Mutex<()>,
    /// Called with each change before it happens.
    hook: Mutex<Option<Hook>>,
    lists: Mutex<usize>,
    /// Whether deletes are begun and never end.
    stuck: Mutex<bool>,
}

impl Host {
    fn with(sandboxes: Vec<HostedSandbox>) -> Self {
        Self {
            sandboxes: Mutex::new(sandboxes),
            ..Self::default()
        }
    }

    fn changes(&self) -> Vec<String> {
        self.changes.lock().clone()
    }

    fn change(&self, what: &str, sandbox: &HostedSandbox) -> Result<(), ChangeError> {
        let change = format!("{what} {}", sandbox.name);
        if let Some(hook) = &*self.hook.lock() {
            hook(&change);
        }
        self.changes.lock().push(change.clone());
        let failure = self.failures.lock().get(&change).cloned();
        let (left, cause) = match failure.as_deref() {
            None => return Ok(()),
            Some("panic") => panic!("a bug in the host"),
            Some("login") => {
                let refused = LoginRefused("login refused".to_string());
                (Left::Unchanged, refused.into())
            }
            Some("away") => {
                let away = HostUnreachable("cluster is away".to_string());
                (Left::Unknown, away.into())
            }
            Some("partly") => {
                let mut all = self.sandboxes.lock();
                let hit = all.iter_mut().find(|s| s.name == sandbox.name).unwrap();
                hit.has_workspace = false;
                (Left::Container, anyhow::anyhow!("pod is stuck"))
            }
            Some("unclear") => (Left::Unknown, anyhow::anyhow!("HTTP 500")),
            Some(why) => (Left::Unchanged, anyhow::anyhow!(why.to_string())),
        };
        Err(ChangeError { left, cause })
    }
}

#[async_trait]
impl SandboxHost for Host {
    fn target(&self) -> String {
        "Test: host".to_string()
    }

    async fn missing_permissions(&self) -> anyhow::Result<Vec<String>> {
        Ok(self.missing.clone())
    }

    async fn list(&self) -> anyhow::Result<HostListing> {
        *self.lists.lock() += 1;
        let _open = self.gate.lock().await;
        match &*self.unlisted.lock() {
            Some(why) => anyhow::bail!(why.clone()),
            None => {
                let unreadable = self.unreadable.lock().clone();
                let mut sandboxes = self.sandboxes.lock().clone();
                sandboxes.retain(|sandbox| !unreadable.contains(&sandbox.name));
                Ok(HostListing {
                    sandboxes,
                    unreadable,
                })
            }
        }
    }

    async fn workspace_exists(&self, sandbox: &HostedSandbox) -> anyhow::Result<bool> {
        let mut all = self.sandboxes.lock().clone().into_iter();
        Ok(all.any(|one| one.name == sandbox.name && one.has_workspace))
    }

    async fn stop(&self, sandbox: &HostedSandbox) -> Result<(), ChangeError> {
        self.change("stop", sandbox)?;
        for one in self.sandboxes.lock().iter_mut() {
            if one.name == sandbox.name {
                one.state = SandboxState::Stopped;
                one.has_container = false;
            }
        }
        Ok(())
    }

    async fn delete(&self, sandbox: &HostedSandbox) -> Result<(), ChangeError> {
        self.change("delete", sandbox)?;
        if *self.stuck.lock() {
            std::future::pending::<()>().await;
        }
        self.sandboxes.lock().retain(|s| s.name != sandbox.name);
        Ok(())
    }

    async fn set_ended_at(
        &self,
        sandbox: &HostedSandbox,
        _at: Option<chrono::DateTime<Utc>>,
    ) -> anyhow::Result<()> {
        self.change("mark", sandbox)
            .map_err(ChangeError::into_error)
    }
}

/// Hosts by the id of their entry. Its `url` stands for its place.
#[derive(Default)]
struct Hosts {
    by_id: HashMap<String, Arc<Host>>,
    /// Entries whose login never ends.
    hangs: HashSet<String>,
    /// What replaces a place, as an edit of a file outside the config does.
    moved: Arc<Mutex<HashMap<String, String>>>,
    connects: Arc<Mutex<usize>>,
}

#[async_trait]
impl HostSource for Hosts {
    fn place(&self, descriptor: &BackendConfig) -> Option<anyhow::Result<String>> {
        let place = descriptor.url.clone().unwrap_or_default();
        Some(Ok(self.moved.lock().get(&place).cloned().unwrap_or(place)))
    }

    async fn connect(&self, descriptor: &BackendConfig) -> anyhow::Result<Arc<dyn SandboxHost>> {
        *self.connects.lock() += 1;
        if self.hangs.contains(&descriptor.id) {
            std::future::pending::<()>().await;
        }
        Ok(Arc::clone(&self.by_id[&descriptor.id]) as Arc<dyn SandboxHost>)
    }
}

fn entry(id: &str, place: &str) -> Value {
    json!({"id": id, "kind": "kubernetes", "url": place, "kubernetes": {
        "context": "c", "namespace": "n", "keep_workspace_days": 7,
    }})
}

/// An app with sessions of every kind, and hosts at the entries `a`, `b`, ...
struct Setup {
    app: App,
    storage: Arc<Storage>,
    /// The config override of the environment must stay unset.
    _env: MutexGuard<'static, ()>,
}

fn storage() -> Arc<Storage> {
    let storage = Storage::open_in_memory().unwrap();
    for (id, title) in [
        (OPEN, "Fix login redirect"),
        (ARCHIVED, "Old experiment"),
        (DELETED, "Secret plan"),
    ] {
        storage.create_session(id, "/work").unwrap();
        storage.update_session(id, title).unwrap();
    }
    storage.archive_session(ARCHIVED).unwrap();
    storage.delete_session(DELETED).unwrap();
    Arc::new(storage)
}

fn configure(app: &App, entries: Vec<Value>, load_error: Option<String>) {
    let config: Config = serde_json::from_value(json!({"backends": entries})).unwrap();
    *app.session_processor.cached_config.lock() = Some(CachedConfig {
        config: Arc::new(config),
        file_mtimes: Vec::new(),
        env_overrides_present: false,
        load_error,
    });
}

fn setup_with(storage: Arc<Storage>, hosts: Hosts, entries: Vec<Value>) -> Setup {
    let env = crate::global_env_lock();
    let mut app = support::make_app_with_storage(Arc::clone(&storage));
    app.session.session_id = Some(OPEN.to_string());
    configure(&app, entries, None);
    app.set_sandbox_hosts_for_test(Arc::new(hosts));
    Setup {
        app,
        storage,
        _env: env,
    }
}

/// One host, at the entry `a`.
fn setup(storage: Arc<Storage>, host: &Arc<Host>) -> Setup {
    let hosts = Hosts {
        by_id: HashMap::from([("a".to_string(), Arc::clone(host))]),
        ..Hosts::default()
    };
    setup_with(storage, hosts, vec![entry("a", "one")])
}

/// A running sandbox of `session`, named after its first characters.
fn sandbox(storage: &Storage, session: &str) -> HostedSandbox {
    let ours = storage.installation_id().unwrap();
    HostedSandbox {
        name: name(session),
        installation: if session == OTHER {
            "someone-else".to_string()
        } else {
            ours
        },
        session_id: session.to_string(),
        backend_id: Some("a".to_string()),
        state: SandboxState::Running,
        has_container: true,
        has_workspace: true,
        created: Some(Utc::now() - chrono::Duration::hours(50)),
        ended_at: None,
        workspace_size: Some("10Gi".to_string()),
        guard: format!("guard-{session}"),
    }
}

fn name(session: &str) -> String {
    format!("sb-{}", session.rsplit('-').next().unwrap())
}

/// One sandbox of each use.
fn all(storage: &Storage) -> Arc<Host> {
    let sessions = [OPEN, ARCHIVED, DELETED, UNKNOWN, OTHER];
    Arc::new(Host::with(sessions.map(|s| sandbox(storage, s)).to_vec()))
}

fn panel(app: &App) -> &SandboxPanel {
    app.sandbox_panel.as_deref().expect("the panel is open")
}

fn row<'a>(app: &'a App, session: &str) -> &'a SandboxPanelRow {
    let mut rows = panel(app).rows.iter();
    rows.find(|row| row.row.sandbox.session_id == session)
        .expect("a row")
}

/// Polls until `done`. The limit is far above what any step here needs.
async fn until(app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
    let started = std::time::Instant::now();
    loop {
        app.poll_sandbox_result();
        if done(app) {
            return;
        }
        assert!(started.elapsed() < Duration::from_secs(30), "{what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn opened(app: &mut App) {
    app.open_sandbox_panel();
    until(app, "the list", |app| panel(app).load == SandboxLoad::Ready).await;
}

async fn act(app: &mut App, action: SandboxAction) -> String {
    app.sandbox_run(action);
    until(app, "the action", |app| panel(app).working.is_none()).await;
    panel(app).notice.clone().expect("a notice")
}

/// Runs `command` and returns its answer.
async fn answer(app: &mut App, command: &str) -> String {
    let before = app.session.messages.len();
    app.execute_slash_command(command).await;
    until(app, command, |app| app.session.messages.len() > before).await;
    app.session.messages.last().unwrap().text_content()
}

// ---------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------

#[tokio::test]
#[allow(clippy::await_holding_lock)] // The environment must stay as it is.
async fn opening_does_not_wait_for_the_host() {
    let storage = storage();
    let host = all(&storage);
    let closed = host.gate.lock().await;
    let mut setup = setup(storage, &host);
    let started = std::time::Instant::now();
    setup.app.execute_slash_command("/sandboxes").await;
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(panel(&setup.app).load, SandboxLoad::Loading);
    until(&mut setup.app, "the backends", |app| {
        !panel(app).backends.is_empty()
    })
    .await;
    assert_eq!(panel(&setup.app).load, SandboxLoad::Loading);
    drop(closed);
    until(&mut setup.app, "the list", |app| {
        panel(app).load == SandboxLoad::Ready
    })
    .await;
    assert_eq!(panel(&setup.app).target, "Test: host");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn rows_show_local_titles() {
    let storage = storage();
    let host = all(&storage);
    let Setup { mut app, _env, .. } = setup(storage, &host);
    opened(&mut app).await;
    assert_eq!(row(&app, OPEN).title, "Fix login redirect");
    assert_eq!(row(&app, ARCHIVED).title, "Old experiment");
    assert_eq!(row(&app, DELETED).title, "(deleted) 4f2c91");
    assert_eq!(row(&app, UNKNOWN).title, "(unknown) 77e0b5");
    let now = Utc::now();
    assert_eq!(row(&app, OPEN).age_text(now), "2 d");
    assert_eq!(row(&app, OPEN).note(now), None);
    let note = row(&app, DELETED).note(now).unwrap();
    assert!(note.starts_with("Workspace is deleted in 6 days"), "{note}");
    assert_eq!(panel(&app).others(), 1);
    assert_eq!(panel(&app).visible_rows().count(), 4);
}

/// The window that ran the command waits for it, not the main one.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn the_answer_ends_the_status_of_its_window() {
    let storage = storage();
    let host = all(&storage);
    let Setup { mut app, _env, .. } = setup(storage, &host);
    app.open_session_window(OPEN).expect("window");
    app.status = "main".to_string();
    let entered = app.enter_session(OPEN).expect("enter");
    app.execute_slash_command("/sandboxes list").await;
    let working = app.status.clone();
    let before = app.session.messages.len();
    app.leave_session(entered);
    until(&mut app, "the answer", |app| {
        app.session.messages.len() > before
    })
    .await;
    assert_eq!(app.status, "main");
    let entered = app.enter_session(OPEN).expect("enter");
    assert_ne!(app.status, working);
    assert!(
        app.status.starts_with(&status_text::sandboxes("")),
        "{}",
        app.status
    );
    assert!(app.status_set_at.is_some(), "it expires");
    app.leave_session(entered);
}

/// Titles and reasons come from people and clusters.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn texts_from_elsewhere_are_cleaned() {
    let storage = storage();
    storage
        .update_session(OPEN, "a\u{1b}[2Jb\n| [x](http://e) `c`")
        .unwrap();
    let mut open = sandbox(&storage, OPEN);
    open.state = SandboxState::Failed("no\u{202e}\n<b>image</b> | *x*".to_string());
    let host = Arc::new(Host::with(vec![open]));
    let Setup { mut app, _env, .. } = setup(storage, &host);
    opened(&mut app).await;
    assert_eq!(row(&app, OPEN).title, "ab | [x](http://e) `c`");
    assert_eq!(
        row(&app, OPEN).state_text(),
        "Failed: no <b>image</b> | *x*"
    );
    app.close_sandbox_panel();
    let text = answer(&mut app, "/sandboxes list").await;
    assert!(text.contains(r"ab \| \[x\](http://e) \`c\`"), "{text}");
    assert!(text.contains(r"no \<b\>image\</b\> \| \*x\*"), "{text}");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_host_that_cannot_be_listed_is_explained() {
    let storage = storage();
    let host = Arc::new(Host {
        missing: vec!["list pods".to_string()],
        ..Host::default()
    });
    *host.unlisted.lock() =
        Some("refused: Authorization: Bearer abcdefghijklmnop1234567890".into());
    let Setup { mut app, _env, .. } = setup(storage, &host);
    app.open_sandbox_panel();
    until(&mut app, "the failure", |app| {
        matches!(panel(app).load, SandboxLoad::Failed(_))
    })
    .await;
    let SandboxLoad::Failed(why) = panel(&app).load.clone() else {
        unreachable!()
    };
    assert!(
        why.contains("list pods") && why.contains("refused"),
        "{why}"
    );
    assert!(!why.contains("abcdefghijklmnop"), "{why}");

    until(&mut app, "nothing left to do", |app| {
        !app.has_pending_work()
    })
    .await;
    *host.unlisted.lock() = None;
    app.sandbox_refresh();
    assert_eq!(panel(&app).load, SandboxLoad::Loading);
    assert!(app.has_pending_work(), "the frontend keeps polling");
    until(&mut app, "the list", |app| {
        panel(app).load == SandboxLoad::Ready
    })
    .await;
    assert_eq!(panel(&app).missing_permissions, ["list pods"]);

    // They were known of the list that is gone now.
    *host.unlisted.lock() = Some("away".into());
    app.sandbox_refresh();
    until(&mut app, "the second failure", |app| {
        matches!(panel(app).load, SandboxLoad::Failed(_))
    })
    .await;
    assert_eq!(panel(&app).missing_permissions, [""; 0]);
}

/// Another process can change the config while the panel is open.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_backend_that_is_gone_leaves_the_others_to_choose() {
    let storage = storage();
    let hosts = Hosts {
        by_id: HashMap::from([
            ("a".to_string(), all(&storage)),
            ("b".to_string(), Arc::new(Host::default())),
        ]),
        ..Hosts::default()
    };
    let entries = vec![entry("a", "one"), entry("b", "two")];
    let Setup { mut app, _env, .. } = setup_with(storage, hosts, entries);
    opened(&mut app).await;
    configure(&app, vec![entry("b", "two")], None);
    app.sandbox_refresh();
    until(&mut app, "the failure", |app| {
        matches!(panel(app).load, SandboxLoad::Failed(_))
    })
    .await;
    let why = format!("{:?}", panel(&app).load);
    assert!(why.contains("backend `a` is no longer configured"), "{why}");
    assert_eq!(panel(&app).backends, ["b"]);
    let shown = panel(&app).backends.get(panel(&app).backend);
    assert_eq!(shown, None, "none of them is the one that failed");
    app.sandbox_show_backend(0);
    until(&mut app, "the other list", |app| {
        panel(app).load == SandboxLoad::Ready
    })
    .await;
    assert_eq!(panel(&app).backend, 0);
}

/// The names of backends that are all gone lead nowhere.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn no_backend_is_offered_when_the_last_one_is_gone() {
    let storage = storage();
    let host = all(&storage);
    let Setup { mut app, _env, .. } = setup(storage, &host);
    opened(&mut app).await;
    assert_eq!(panel(&app).backends.len(), 1);
    configure(&app, Vec::new(), None);
    app.sandbox_refresh();
    until(&mut app, "the failure", |app| {
        matches!(panel(app).load, SandboxLoad::Failed(_))
    })
    .await;
    let why = format!("{:?}", panel(&app).load);
    assert!(why.contains("No backend with sandboxes"), "{why}");
    assert_eq!(panel(&app).backends, [""; 0]);
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn no_hosted_backend_is_explained() {
    let docker = json!({"id": "box", "kind": "docker", "image": "alpine"});
    let Setup { mut app, _env, .. } = setup_with(storage(), Hosts::default(), vec![docker]);
    app.open_sandbox_panel();
    until(&mut app, "the failure", |app| {
        matches!(panel(app).load, SandboxLoad::Failed(_))
    })
    .await;
    let shown = format!("{:?}", panel(&app).load);
    app.close_sandbox_panel();
    let text = answer(&mut app, "/sandboxes list").await;
    for text in [shown, text] {
        assert!(
            text.contains("`backends`") && text.contains("kubernetes"),
            "{text}"
        );
    }
}

/// The answer goes to the session that asked: a parked one shows it at once, a
/// closed one when it is opened again, and the selected one never.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_late_answer_goes_to_the_session_that_asked() {
    let Setup { mut app, _env, .. } = setup_with(storage(), Hosts::default(), Vec::new());
    let folder = app.cwd_path.clone();
    let manager = Arc::clone(&app.session_processor.session_manager);
    let create = || manager.create_session(folder.clone()).expect("session").id;
    let (a, b) = (create(), create());
    let answers = |view: &SessionView| {
        let texts = view.messages.iter().map(Message::text_content);
        texts.filter(|text| text.contains("/sandboxes")).count()
    };
    for closes in [false, true] {
        app.switch_to_session(&a).expect("select A");
        app.execute_slash_command("/sandboxes list").await;
        if closes {
            app.close_focused_session().expect("close A");
        }
        app.switch_to_session(&b).expect("select B");
        app.status.clear();
        until(&mut app, "the answer", |app| !app.status.is_empty()).await;
        assert_eq!(answers(&app.session), 0, "closes: {closes}");
        app.switch_to_session(&a).expect("select A again");
        // What a command has shown is not stored, so a closed session shows
        // only the answer that came after it was closed.
        assert_eq!(answers(&app.session), 1, "closes: {closes}");
    }
}

/// The fallback config could name other hosts and shorter limits.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_config_that_cannot_be_read_changes_nothing() {
    let storage = storage();
    let host = all(&storage);
    let Setup { mut app, _env, .. } = setup(storage, &host);
    configure(&app, vec![entry("a", "one")], Some("broken file".into()));
    let text = answer(&mut app, "/sandboxes cleanup --yes").await;
    assert!(text.contains("broken file"), "{text}");
    assert_eq!(host.changes(), [""; 0]);
    assert_eq!(*host.lists.lock(), 0);
}

#[tokio::test(start_paused = true)]
#[allow(clippy::await_holding_lock)]
async fn a_login_that_hangs_is_given_up() {
    let hosts = Hosts {
        hangs: HashSet::from(["a".to_string()]),
        ..Hosts::default()
    };
    let Setup { mut app, _env, .. } = setup_with(storage(), hosts, vec![entry("a", "one")]);
    app.open_sandbox_panel();
    let begun = tokio::time::Instant::now();
    while panel(&app).load == SandboxLoad::Loading {
        assert!(begun.elapsed() < Duration::from_mins(10), "still loading");
        tokio::time::sleep(Duration::from_secs(1)).await;
        app.poll_sandbox_result();
    }
    let load = format!("{:?}", panel(&app).load);
    assert!(load.contains("no answer within"), "{load}");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_late_answer_for_another_backend_is_dropped() {
    let storage = storage();
    let (slow, quick) = (all(&storage), Arc::new(Host::default()));
    let hosts = Hosts {
        by_id: HashMap::from([
            ("a".to_string(), Arc::clone(&slow)),
            ("b".to_string(), Arc::clone(&quick)),
        ]),
        ..Hosts::default()
    };
    let entries = vec![entry("a", "one"), entry("b", "two")];
    let Setup { mut app, _env, .. } = setup_with(storage, hosts, entries);
    let closed = slow.gate.lock().await;
    app.open_sandbox_panel();
    until(&mut app, "the slow list", |_| *slow.lists.lock() == 1).await;
    app.sandbox_show_backend(1);
    assert_eq!(panel(&app).load, SandboxLoad::Loading);
    drop(closed);
    until(&mut app, "the second list", |app| {
        assert!(panel(app).rows.is_empty(), "rows of the first backend");
        panel(app).load == SandboxLoad::Ready && !app.has_pending_work()
    })
    .await;
    assert_eq!((panel(&app).backend, panel(&app).rows.len()), (1, 0));

    // An action on the first, whose end comes after the switch.
    app.sandbox_show_backend(0);
    until(&mut app, "the first list", |app| {
        panel(app).load == SandboxLoad::Ready
    })
    .await;
    app.sandbox_set_selected(&name(UNKNOWN), true);
    let closed = slow.gate.lock().await;
    app.sandbox_run(SandboxAction::Stop);
    app.sandbox_show_backend(1);
    drop(closed);
    until(&mut app, "the stop", |app| {
        assert!(panel(app).rows.is_empty() && panel(app).notice.is_none());
        !slow.changes().is_empty() && !app.has_pending_work()
    })
    .await;
    app.close_sandbox_panel();
    app.poll_sandbox_result();
    assert!(app.sandbox_panel.is_none());
}

// ---------------------------------------------------------------------------
// Choosing
// ---------------------------------------------------------------------------

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn select_unused_takes_archived_and_ended() {
    let storage = storage();
    let host = all(&storage);
    let Setup { mut app, _env, .. } = setup(storage, &host);
    opened(&mut app).await;
    assert!(panel(&app).has_unused());
    app.sandbox_select_unused();
    let unused = [name(ARCHIVED), name(DELETED)];
    assert!(panel(&app).selected.iter().eq(&unused));
    // A person may add one that is unknown, but none of another installation.
    app.sandbox_set_selected(&name(UNKNOWN), true);
    app.sandbox_set_selected(&name(OTHER), true);
    assert_eq!(panel(&app).selected.len(), 3);
    assert!(!panel(&app).selected.contains(&name(OTHER)));
    app.close_sandbox_panel();

    let text = answer(&mut app, "/sandboxes cleanup --yes").await;
    let mut changes = host.changes();
    changes.sort();
    assert_eq!(changes, ["delete sb-archived", "delete sb-deleted"]);
    assert!(text.contains("Old experiment") && text.contains("4f2c91"));
}

/// The dialog cannot do it, and neither can code that fills the selection.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn another_installation_is_never_touched() {
    let storage = storage();
    let host = all(&storage);
    let Setup { mut app, _env, .. } = setup(storage, &host);
    opened(&mut app).await;
    let panel = app.sandbox_panel.as_mut().unwrap();
    panel.selected.insert(name(OTHER));
    let notice = act(&mut app, SandboxAction::Delete).await;
    assert!(
        notice.contains("another codemason installation"),
        "{notice}"
    );
    app.close_sandbox_panel();
    for session in [OTHER, "a4c1d2ff"] {
        let text = answer(&mut app, &format!("/sandboxes delete {session} --yes")).await;
        assert!(text.contains("No sandbox of this installation"), "{text}");
    }
    // `a4c1d2` begins the ids of the archived and of the other session.
    answer(&mut app, "/sandboxes stop a4c1d2").await;
    assert_eq!(host.changes(), ["stop sb-archived"]);
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_busy_session_cannot_be_selected() {
    let storage = storage();
    let kind = SessionKind::Interactive;
    storage
        .create_session_with("child", "/work", Some(OPEN), kind)
        .unwrap();
    let host = all(&storage);
    let Setup { mut app, _env, .. } = setup(storage, &host);
    opened(&mut app).await;
    app.sandbox_set_selected(&name(OPEN), true);
    assert_eq!(panel(&app).selected.len(), 1);

    // It becomes busy after it was ticked, through a sub-agent.
    let turn = Working::begin("child");
    let notice = act(&mut app, SandboxAction::Delete).await;
    assert!(
        notice.contains("Fix login redirect (0be9c1f2): in use"),
        "it says why: {notice}"
    );
    assert_eq!(host.changes(), [""; 0]);
    until(&mut app, "the mark", |app| row(app, OPEN).busy).await;
    assert!(row(&app, OPEN).blocked().unwrap().contains("in use"));
    app.sandbox_set_selected(&name(OPEN), false);
    app.sandbox_set_selected(&name(OPEN), true);
    assert!(panel(&app).selected.is_empty());

    drop(turn);
    until(&mut app, "the end of the turn", |app| !row(app, OPEN).busy).await;
    app.sandbox_set_selected(&name(OPEN), true);
    assert_eq!(act(&mut app, SandboxAction::Stop).await, "1 stopped.");
    assert_eq!(host.changes(), ["stop sb-open"]);
}

/// Each is looked at right before it is changed, not once for all.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_turn_that_begins_midway_saves_its_sandbox() {
    let storage = storage();
    let host = all(&storage);
    let turn = Arc::new(Mutex::new(None));
    let begun = Arc::clone(&turn);
    *host.hook.lock() = Some(Box::new(move |change| {
        let other = if change == "delete sb-archived" {
            DELETED
        } else {
            ARCHIVED
        };
        *begun.lock() = Some(Working::begin(other));
    }));
    let Setup { mut app, _env, .. } = setup(storage, &host);
    let text = answer(&mut app, "/sandboxes cleanup --yes").await;
    assert_eq!(host.changes().len(), 1, "{text}");
    assert!(text.contains("in use"), "{text}");
}

// ---------------------------------------------------------------------------
// Changing
// ---------------------------------------------------------------------------

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn delete_without_yes_only_reports() {
    let storage = storage();
    let host = all(&storage);
    let Setup { mut app, _env, .. } = setup(storage, &host);
    let text = answer(&mut app, &format!("/sandboxes delete {OPEN}")).await;
    assert!(text.contains("Fix login redirect"), "{text}");
    assert!(text.contains(SANDBOX_DELETE_WARNING), "{text}");
    let command = format!("/sandboxes delete {OPEN} --yes");
    assert!(text.contains(&command), "{text}");
    let text = answer(&mut app, "/sandboxes cleanup").await;
    assert!(text.contains("Old experiment") && text.contains("4f2c91"));
    assert!(!text.contains("Fix login redirect") && !text.contains("77e0b5"));
    assert!(text.contains(SANDBOX_DELETE_WARNING), "{text}");
    assert_eq!(host.changes(), [""; 0]);

    let text = answer(&mut app, &command).await;
    assert!(text.contains("deleted") && text.contains("Fix login redirect"));
    assert_eq!(host.changes(), ["delete sb-open"]);
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_partial_failure_lists_what_remains() {
    let storage = storage();
    let host = all(&storage);
    let failure = (
        "delete sb-deleted".to_string(),
        "volume is stuck".to_string(),
    );
    host.failures.lock().extend([failure]);
    let Setup { mut app, _env, .. } = setup(storage, &host);
    opened(&mut app).await;
    app.sandbox_select_unused();
    let notice = act(&mut app, SandboxAction::Delete).await;
    assert_eq!(
        notice,
        "1 deleted, 1 not deleted: (deleted) 4f2c91 (4f2c91aa): volume is stuck"
    );
    let left: Vec<_> = panel(&app).rows.iter().map(|r| &r.title).collect();
    assert!(!left.iter().any(|title| *title == "Old experiment"));
    assert!(left.iter().any(|title| *title == "(deleted) 4f2c91"));
    app.close_sandbox_panel();
    let text = answer(&mut app, "/sandboxes cleanup --yes").await;
    assert!(text.contains("volume is stuck"), "{text}");
}

/// Its login program may open a window each time.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_refused_login_is_not_repeated_for_each() {
    let storage = storage();
    let host = all(&storage);
    let refused = [ARCHIVED, DELETED]
        .map(|session| (format!("delete {}", name(session)), "login".to_string()));
    host.failures.lock().extend(refused);
    let Setup { mut app, _env, .. } = setup(storage, &host);
    let text = answer(&mut app, "/sandboxes cleanup --yes").await;
    assert_eq!(host.changes().len(), 1);
    assert!(text.contains("login refused") && text.contains("not tried"));
}

/// The user saw an archived session; by now it is open again.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_sandbox_whose_use_changed_is_left_alone() {
    let storage = storage();
    let host = all(&storage);
    let Setup {
        mut app,
        storage,
        _env,
    } = setup(storage, &host);
    opened(&mut app).await;
    app.sandbox_select_unused();
    storage.unarchive_session(ARCHIVED).unwrap();
    let notice = act(&mut app, SandboxAction::Delete).await;
    let expected = "Old experiment (a4c1d2e3): its use has changed from Archived to Open";
    assert!(notice.contains(expected), "{notice}");
    assert_eq!(host.changes(), ["delete sb-deleted"]);
    assert!(panel(&app).selected.is_empty(), "it is unticked");
}

/// Its session comes back after the second list.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_session_that_returns_midway_keeps_its_sandbox() {
    let storage = storage();
    let host = all(&storage);
    let sessions = Arc::clone(&storage);
    // `(deleted) 4f2c91` is listed before `Old experiment`.
    *host.hook.lock() = Some(Box::new(move |_| {
        sessions.unarchive_session(ARCHIVED).unwrap();
    }));
    let Setup { mut app, _env, .. } = setup(storage, &host);
    let text = answer(&mut app, "/sandboxes cleanup --yes").await;
    assert_eq!(host.changes(), ["delete sb-deleted"]);
    assert!(text.contains("its use has just changed"), "{text}");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_workspace_that_changed_since_it_was_seen_is_kept() {
    let storage = storage();
    let host = all(&storage);
    let Setup { mut app, _env, .. } = setup(storage, &host);
    opened(&mut app).await;
    app.sandbox_set_selected(&name(ARCHIVED), true);
    for sandbox in host.sandboxes.lock().iter_mut() {
        sandbox.guard.push_str("-new");
    }
    let notice = act(&mut app, SandboxAction::Delete).await;
    assert!(notice.contains("changed since it was listed"), "{notice}");
    assert_eq!(host.changes(), [""; 0]);
    // The list after it shows the sandbox as it is now.
    assert_eq!(act(&mut app, SandboxAction::Delete).await, "1 deleted.");
}

/// A refresh must not leave a tick, or an open question, on something else.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_refresh_unticks_what_has_changed() {
    let storage = storage();
    let host = all(&storage);
    let Setup {
        mut app,
        storage,
        _env,
    } = setup(storage, &host);
    opened(&mut app).await;
    app.sandbox_select_unused();
    app.sandbox_panel.as_mut().unwrap().confirm_delete = true;
    storage.unarchive_session(ARCHIVED).unwrap();
    app.sandbox_refresh();
    until(&mut app, "the list", |app| {
        panel(app).load == SandboxLoad::Ready
    })
    .await;
    assert!(panel(&app).selected.iter().eq([&name(DELETED)]));
    assert!(!panel(&app).confirm_delete);
}

/// `not deleted` would let the user look for files that are gone.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_delete_in_part_is_told_as_a_loss() {
    let storage = storage();
    let host = all(&storage);
    let partly = ("delete sb-deleted".to_string(), "partly".to_string());
    host.failures.lock().extend([partly]);
    let Setup { mut app, _env, .. } = setup(storage, &host);
    opened(&mut app).await;
    app.sandbox_select_unused();
    let notice = act(&mut app, SandboxAction::Delete).await;
    let expected = "1 deleted, 1 deleted in part: (deleted) 4f2c91 (4f2c91aa): pod is stuck. \
                    The files are lost. The container may still be there; the next cleanup or \
                    another delete removes it.";
    assert_eq!(notice, expected);
    let note = row(&app, DELETED).note(Utc::now()).unwrap();
    let expected =
        "Its workspace was not found; if it is gone, the next cleanup removes the container";
    assert_eq!(note, expected);
    app.close_sandbox_panel();

    let text = answer(&mut app, "/sandboxes cleanup --yes").await;
    assert!(
        text.contains("deleted in part. The files are lost."),
        "{text}"
    );
    assert!(!text.contains("not deleted"), "{text}");
    assert_eq!(
        app.status,
        status_text::sandboxes("0 deleted, 1 deleted in part")
    );
    // Another delete does remove it.
    host.failures.lock().clear();
    let text = answer(&mut app, "/sandboxes cleanup --yes").await;
    assert!(text.contains("[ok] These were deleted:"), "{text}");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_change_without_a_clear_answer_is_told_so() {
    let storage = storage();
    let host = all(&storage);
    let unclear = ["delete sb-deleted", "stop sb-open"];
    let unclear = unclear.map(|change| (change.to_string(), "unclear".to_string()));
    host.failures.lock().extend(unclear);
    let Setup { mut app, _env, .. } = setup(storage, &host);
    opened(&mut app).await;
    app.sandbox_select_unused();
    let notice = act(&mut app, SandboxAction::Delete).await;
    let expected = "1 deleted, 1 possibly deleted: (deleted) 4f2c91 (4f2c91aa): HTTP 500. \
                    There was no clear answer. A new list shows what is there.";
    assert_eq!(notice, expected);
    app.close_sandbox_panel();
    let text = answer(&mut app, "/sandboxes stop 0be9c1").await;
    assert!(text.contains("These were possibly stopped"), "{text}");
    assert!(!text.contains("not stopped"), "{text}");
}

/// The host was asked, but does not answer in time.
#[tokio::test(start_paused = true)]
#[allow(clippy::await_holding_lock)]
async fn a_change_that_takes_too_long_may_be_done() {
    let storage = storage();
    let host = all(&storage);
    *host.stuck.lock() = true;
    let Setup { mut app, _env, .. } = setup(storage, &host);
    app.execute_slash_command("/sandboxes cleanup --yes").await;
    let before = app.session.messages.len();
    // A second command could not tell what the first has done.
    app.execute_slash_command("/sandboxes cleanup --yes").await;
    let refused = app.session.messages.last().unwrap().text_content();
    assert!(refused.contains("still running"), "{refused}");
    let begun = tokio::time::Instant::now();
    while app.session.messages.len() < before + 2 {
        assert!(begun.elapsed() < Duration::from_mins(10), "no answer");
        tokio::time::sleep(Duration::from_secs(1)).await;
        app.poll_sandbox_result();
    }
    let text = app.session.messages.last().unwrap().text_content();
    assert!(text.contains("possibly deleted") && text.contains("no answer within 60 s"));
    assert!(text.contains("not tried"), "{text}");
    assert_eq!(host.changes().len(), 1);
}

/// What was done before it is still told.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_panic_does_not_lose_what_was_done() {
    let storage = storage();
    let host = all(&storage);
    // `(deleted) 4f2c91` and `(unknown) 77e0b5` are listed before it.
    let panic = ("delete sb-unknown".to_string(), "panic".to_string());
    host.failures.lock().extend([panic]);
    let Setup { mut app, _env, .. } = setup(storage, &host);
    opened(&mut app).await;
    app.sandbox_select_unused();
    app.sandbox_set_selected(&name(UNKNOWN), true);
    let notice = act(&mut app, SandboxAction::Delete).await;
    assert_eq!(host.changes(), ["delete sb-deleted", "delete sb-unknown"]);
    assert!(
        notice.starts_with("1 deleted, 1 possibly deleted: (unknown) 77e0b5 (77e0b5c4): an"),
        "{notice}"
    );
    let expected = "1 not deleted: Old experiment (a4c1d2e3): not tried";
    assert!(notice.contains(expected), "{notice}");
    assert_eq!(panel(&app).load, SandboxLoad::Ready, "the list still works");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_host_that_is_away_is_not_asked_for_each() {
    let storage = storage();
    let host = all(&storage);
    let away = [ARCHIVED, DELETED]
        .map(|session| (format!("delete {}", name(session)), "away".to_string()));
    host.failures.lock().extend(away);
    let Setup { mut app, _env, .. } = setup(storage, &host);
    let text = answer(&mut app, "/sandboxes cleanup --yes").await;
    assert_eq!(host.changes().len(), 1, "{text}");
    assert!(text.contains("cluster is away") && text.contains("not tried"));
}

/// A file outside the config decides where an entry leads.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn an_entry_that_leads_elsewhere_changes_nothing_there() {
    let storage = storage();
    let host = all(&storage);
    let hosts = Hosts {
        by_id: HashMap::from([("a".to_string(), Arc::clone(&host))]),
        ..Hosts::default()
    };
    let (moved, connects) = (Arc::clone(&hosts.moved), Arc::clone(&hosts.connects));
    let Setup { mut app, _env, .. } = setup_with(storage, hosts, vec![entry("a", "one")]);
    opened(&mut app).await;
    app.sandbox_refresh();
    until(&mut app, "the list", |app| {
        panel(app).load == SandboxLoad::Ready
    })
    .await;
    assert_eq!(*connects.lock(), 1, "the connection is kept");

    moved.lock().insert("one".to_string(), "two".to_string());
    app.sandbox_set_selected(&name(OPEN), true);
    let notice = act(&mut app, SandboxAction::Stop).await;
    assert!(notice.contains("leads to another place"), "{notice}");
    assert_eq!(host.changes(), [""; 0]);
    assert!(*connects.lock() > 1, "the old connection is not used");
    // The list after it is of the new place.
    app.sandbox_set_selected(&name(OPEN), true);
    assert_eq!(act(&mut app, SandboxAction::Stop).await, "1 stopped.");

    // A list alone does not use the old connection either.
    let before = *connects.lock();
    moved.lock().clear();
    app.sandbox_refresh();
    until(&mut app, "the list", |app| {
        panel(app).load == SandboxLoad::Ready
    })
    .await;
    assert_eq!(*connects.lock(), before + 1);
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn busy_marks_are_looked_up_again_after_a_failure() {
    let storage = storage();
    let host = all(&storage);
    let Setup {
        mut app,
        storage,
        _env,
    } = setup(storage, &host);
    opened(&mut app).await;
    let turn = Working::begin(OPEN);
    until(&mut app, "the mark", |app| {
        row(app, OPEN).busy && !app.has_pending_work()
    })
    .await;
    let rename = |from: &str, to: &str| {
        let sql = format!("ALTER TABLE {from} RENAME TO {to}");
        storage.conn_lock_for_test().unwrap().execute_batch(&sql)
    };
    rename("sessions", "hidden").unwrap();
    // Only a session that works makes the lookup read the database.
    let other = Working::begin(ARCHIVED);
    drop(turn);
    app.poll_sandbox_result();
    tokio::time::sleep(Duration::from_millis(500)).await;
    app.poll_sandbox_result();
    assert!(row(&app, OPEN).busy, "it could not be looked up");
    rename("hidden", "sessions").unwrap();
    until(&mut app, "the marks", |app| {
        !row(app, OPEN).busy && row(app, ARCHIVED).busy
    })
    .await;
    drop(other);
}

/// What was logged.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The panel may stay open for hours with a database that cannot be read.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_failed_lookup_of_busy_sessions_is_logged_once() {
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .finish();
    let _logged = tracing::subscriber::set_default(subscriber);
    let warnings = || {
        let log = String::from_utf8(log.0.lock().clone()).unwrap();
        log.matches("cannot tell which sandboxes are in use")
            .count()
    };
    let storage = storage();
    let host = all(&storage);
    let Setup {
        mut app,
        storage,
        _env,
    } = setup(storage, &host);
    opened(&mut app).await;
    let rename = |from: &str, to: &str| {
        let sql = format!("ALTER TABLE {from} RENAME TO {to}");
        storage.conn_lock_for_test().unwrap().execute_batch(&sql)
    };
    for (round, session) in [(1, OPEN), (2, ARCHIVED)] {
        until(&mut app, "no lookup", |app| !app.has_pending_work()).await;
        rename("sessions", "hidden").unwrap();
        let turn = Working::begin(session);
        // Long enough for a second lookup, 3 s after the first.
        let begun = std::time::Instant::now();
        while begun.elapsed() < Duration::from_secs(4) {
            app.poll_sandbox_result();
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(warnings(), round, "once until it works again");
        rename("hidden", "sessions").unwrap();
        until(&mut app, "the mark", |app| row(app, session).busy).await;
        drop(turn);
    }
}

// ---------------------------------------------------------------------------
// The command
// ---------------------------------------------------------------------------

/// The user agreed to what the preview named, and to nothing else.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_cleanup_deletes_no_more_than_its_preview_named() {
    let storage = storage();
    let host = all(&storage);
    let Setup {
        mut app,
        storage,
        _env,
    } = setup(storage, &host);
    let text = answer(&mut app, "/sandboxes cleanup").await;
    assert!(text.contains("another running codemason"), "{text}");
    storage.archive_session(OPEN).unwrap();
    let text = answer(&mut app, "/sandboxes cleanup --yes").await;
    let mut changes = host.changes();
    changes.sort();
    assert_eq!(changes, ["delete sb-archived", "delete sb-deleted"]);
    assert!(text.contains("The preview did not offer these"), "{text}");
    assert!(text.contains("Fix login redirect"), "{text}");
    assert!(text.contains("Run `/sandboxes cleanup` again"), "{text}");

    // The preview has served its `--yes`.
    let text = answer(&mut app, "/sandboxes cleanup --yes").await;
    assert!(!text.contains("The preview"), "{text}");
    assert_eq!(host.changes().last().unwrap(), "delete sb-open");
}

/// What the `--yes` did not carry out is still all that the user agreed to.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_repeated_yes_deletes_no_more_than_the_preview_named() {
    let storage = storage();
    let host = all(&storage);
    let refused = ("delete sb-archived".to_string(), "login".to_string());
    host.failures.lock().extend([refused]);
    let Setup {
        mut app,
        storage,
        _env,
    } = setup(storage, &host);
    answer(&mut app, "/sandboxes cleanup").await;
    let text = answer(&mut app, "/sandboxes cleanup --yes").await;
    assert!(text.contains("login refused"), "{text}");
    assert!(text.contains("The preview still offers"), "{text}");
    host.failures.lock().clear();
    host.changes.lock().clear();

    storage.archive_session(OPEN).unwrap();
    let text = answer(&mut app, "/sandboxes cleanup --yes").await;
    assert_eq!(host.changes(), ["delete sb-archived"], "{text}");
    assert!(text.contains("The preview did not offer these"), "{text}");
    assert!(!text.contains("The preview still offers"), "{text}");
    // All that it offered is gone now, so it is used up.
    answer(&mut app, "/sandboxes cleanup --yes").await;
    assert_eq!(host.changes(), ["delete sb-archived", "delete sb-open"]);
}

/// An automatic cleanup was quicker, and nothing else was unused then.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_preview_ends_when_all_it_named_is_gone() {
    let storage = storage();
    let host = all(&storage);
    let Setup {
        mut app,
        storage,
        _env,
    } = setup(storage, &host);
    answer(&mut app, "/sandboxes cleanup").await;
    let unused = [ARCHIVED, DELETED];
    host.sandboxes
        .lock()
        .retain(|sandbox| !unused.contains(&sandbox.session_id.as_str()));
    let text = answer(&mut app, "/sandboxes cleanup --yes").await;
    assert!(text.contains("it is no longer there"), "{text}");
    storage.archive_session(OPEN).unwrap();
    answer(&mut app, "/sandboxes cleanup --yes").await;
    assert_eq!(host.changes(), ["delete sb-open"]);
}

/// The same when it was typed for one session, by its id or the start of it.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_preview_of_one_session_ends_when_its_sandbox_is_gone() {
    for typed in ["0be9c1", OPEN] {
        let storage = storage();
        let host = all(&storage);
        let Setup { mut app, _env, .. } = setup(storage, &host);
        answer(&mut app, "/sandboxes delete 0be9c1").await;
        let before = host.sandboxes.lock().clone();
        let left = before.iter().filter(|sandbox| sandbox.session_id != OPEN);
        *host.sandboxes.lock() = left.cloned().collect();
        let command = format!("/sandboxes delete {typed} --yes");
        let text = answer(&mut app, &command).await;
        assert!(text.contains("it is no longer there"), "{text}");
        // It is used up, so the next `--yes` takes what is there by then.
        *host.sandboxes.lock() = before;
        host.sandboxes.lock()[0].name = "sb-new".to_string();
        let text = answer(&mut app, &command).await;
        assert_eq!(host.changes(), ["delete sb-new"], "{text}");
    }
}

/// The same for one session.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_failed_delete_stays_offered() {
    let storage = storage();
    let host = all(&storage);
    let failed = ("delete sb-open".to_string(), "volume is stuck".to_string());
    host.failures.lock().extend([failed]);
    let second = HostedSandbox {
        name: "sb-second".to_string(),
        ..sandbox(&storage, OPEN)
    };
    let Setup { mut app, _env, .. } = setup(storage, &host);
    answer(&mut app, "/sandboxes delete 0be9c1").await;
    answer(&mut app, "/sandboxes delete 0be9c1 --yes").await;
    host.failures.lock().clear();
    host.changes.lock().clear();
    host.sandboxes.lock().push(second);
    let text = answer(&mut app, "/sandboxes delete 0be9c1 --yes").await;
    assert_eq!(host.changes(), ["delete sb-open"], "{text}");
}

/// Nothing was shown, so a `--yes` after it has nothing to agree to.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_preview_without_a_config_offers_nothing() {
    let storage = storage();
    let host = all(&storage);
    let Setup { mut app, _env, .. } = setup(storage, &host);
    // An older preview of the same session does not count any more.
    answer(&mut app, &format!("/sandboxes delete {OPEN}")).await;
    configure(&app, vec![entry("a", "one")], Some("broken file".into()));
    answer(&mut app, "/sandboxes cleanup").await;
    answer(&mut app, "/sandboxes delete 0be9c1").await;
    // Neither does a `--yes` that could not even begin use it up.
    answer(&mut app, "/sandboxes cleanup --yes").await;
    configure(&app, vec![entry("a", "one")], None);
    for command in ["cleanup".to_string(), format!("delete {OPEN}")] {
        let text = answer(&mut app, &format!("/sandboxes {command} --yes")).await;
        assert_eq!(host.changes(), [""; 0], "{text}");
        assert!(text.contains("The preview did not offer these"), "{text}");
    }
}

/// It has no row, so its name is all that tells of it.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_sandbox_that_cannot_be_read_is_named() {
    const TEXT: &str = "1 sandbox could not be read and is not shown: sb-open.";
    let storage = storage();
    let host = Arc::new(Host::with(vec![sandbox(&storage, OPEN)]));
    let Setup { mut app, _env, .. } = setup(storage, &host);
    let text = answer(&mut app, "/sandboxes list").await;
    assert!(!text.contains("could not be read"), "{text}");
    opened(&mut app).await;
    assert_eq!(panel(&app).unreadable_text(), None);
    app.sandbox_set_selected("sb-open", true);

    host.unreadable.lock().insert("sb-open".to_string());
    let notice = act(&mut app, SandboxAction::Delete).await;
    assert!(notice.contains("1 not deleted"), "{notice}");
    assert!(notice.contains("could not be read"), "{notice}");
    assert!(!notice.contains("no longer there"), "{notice}");
    assert_eq!(host.changes(), [""; 0]);
    assert_eq!(panel(&app).rows, []);
    assert_eq!(panel(&app).unreadable_text().as_deref(), Some(TEXT));
    app.close_sandbox_panel();
    for command in ["list", "cleanup", "delete 0be9c1"] {
        let text = answer(&mut app, &format!("/sandboxes {command}")).await;
        assert!(text.contains(TEXT), "{command}: {text}");
    }
    // A name comes from elsewhere like any other text.
    host.unreadable.lock().insert("\u{1b}[2Jz|z".to_string());
    opened(&mut app).await;
    assert_eq!(
        panel(&app).unreadable_text().as_deref(),
        Some("2 sandboxes could not be read and are not shown: z|z, sb-open.")
    );
}

/// It may well be there, so what the preview offered still stands.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn an_offered_sandbox_that_cannot_be_read_stays_offered() {
    for (form, session, name) in [
        ("cleanup", ARCHIVED, "sb-archived"),
        ("delete a4c1d2", ARCHIVED, "sb-archived"),
        ("delete 0be9c1", OPEN, "sb-open"),
    ] {
        let storage = storage();
        let host = Arc::new(Host::with(vec![sandbox(&storage, session)]));
        let Setup { mut app, _env, .. } = setup(storage, &host);
        answer(&mut app, &format!("/sandboxes {form}")).await;
        host.unreadable.lock().insert(name.to_string());
        let text = answer(&mut app, &format!("/sandboxes {form} --yes")).await;
        assert!(text.contains("it could not be read"), "{form}: {text}");
        assert!(!text.contains("no longer there"), "{form}: {text}");
        assert!(text.contains("The preview still offers"), "{form}: {text}");
        assert_eq!(host.changes(), [""; 0]);

        host.unreadable.lock().clear();
        let text = answer(&mut app, &format!("/sandboxes {form} --yes")).await;
        assert_eq!(host.changes(), [format!("delete {name}")], "{text}");
        assert!(!text.contains("did not offer"), "{form}: {text}");
    }
}

/// By name, guard and use, each as it was shown.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_cleanup_leaves_what_changed_since_its_preview() {
    let storage = storage();
    let host = all(&storage);
    let Setup {
        mut app,
        storage,
        _env,
    } = setup(storage, &host);
    answer(&mut app, "/sandboxes cleanup").await;
    storage.delete_session(ARCHIVED).unwrap();
    for sandbox in host.sandboxes.lock().iter_mut() {
        if sandbox.session_id == DELETED {
            sandbox.guard.push_str("-new");
        }
    }
    let text = answer(&mut app, "/sandboxes cleanup --yes").await;
    assert_eq!(host.changes(), [""; 0], "{text}");
    assert!(text.contains("from Archived to Ended"), "{text}");
    assert!(text.contains("changed since it was listed"), "{text}");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_backend_missing_from_the_preview_is_not_touched() {
    let storage = storage();
    let (host, away) = (all(&storage), all(&storage));
    *away.unlisted.lock() = Some("cluster is away".to_string());
    let hosts = Hosts {
        by_id: HashMap::from([
            ("a".to_string(), Arc::clone(&host)),
            ("b".to_string(), Arc::clone(&away)),
        ]),
        ..Hosts::default()
    };
    let entries = vec![entry("a", "one"), entry("b", "two")];
    let Setup { mut app, _env, .. } = setup_with(storage, hosts, entries);
    answer(&mut app, "/sandboxes cleanup").await;
    // It is not certain that this names one session, so nothing is shown.
    answer(&mut app, "/sandboxes delete 0be9c1").await;
    *away.unlisted.lock() = None;
    let text = answer(&mut app, "/sandboxes cleanup --yes").await;
    assert_eq!(host.changes().len(), 2, "{text}");
    assert_eq!(away.changes(), [""; 0], "{text}");
    assert!(text.contains("The preview did not offer these"), "{text}");
    let text = answer(&mut app, "/sandboxes delete 0be9c1 --yes").await;
    assert_eq!(
        (host.changes().len(), away.changes().len()),
        (2, 0),
        "{text}"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_delete_takes_no_more_than_its_preview_named() {
    let storage = storage();
    let host = all(&storage);
    let second = HostedSandbox {
        name: "sb-second".to_string(),
        ..sandbox(&storage, OPEN)
    };
    let Setup { mut app, _env, .. } = setup(storage, &host);
    answer(&mut app, "/sandboxes delete 0be9c1").await;
    host.sandboxes.lock().push(second);
    // The preview of another form does not count.
    answer(&mut app, "/sandboxes cleanup").await;
    let command = format!("/sandboxes delete {OPEN} --yes");
    let text = answer(&mut app, &command).await;
    assert_eq!(host.changes(), ["delete sb-open"]);
    assert!(text.contains("The preview did not offer these"), "{text}");
    answer(&mut app, &command).await;
    assert_eq!(host.changes(), ["delete sb-open", "delete sb-second"]);
}

/// One that was in use then was said to be left alone.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn what_a_preview_would_leave_alone_stays() {
    let storage = storage();
    let host = all(&storage);
    let Setup { mut app, _env, .. } = setup(storage, &host);
    let turn = Working::begin(OPEN);
    let text = answer(&mut app, "/sandboxes delete 0be9c1").await;
    assert!(text.contains("Nothing can be deleted"), "{text}");
    drop(turn);
    let text = answer(&mut app, "/sandboxes delete 0be9c1 --yes").await;
    assert_eq!(host.changes(), [""; 0], "{text}");
    assert!(text.contains("The preview did not offer these"), "{text}");
    let text = answer(&mut app, "/sandboxes stop 0be9c1").await;
    assert!(text.contains("Fix login redirect (0be9c1f2)"), "{text}");
    assert!(text.contains("another running codemason"), "{text}");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_prefix_must_name_one_session() {
    let storage = storage();
    let twin = "a4c1d2e3-twin";
    let host = all(&storage);
    host.sandboxes.lock().push(sandbox(&storage, twin));
    let Setup { mut app, _env, .. } = setup(storage, &host);
    let text = answer(&mut app, "/sandboxes stop a4c1d2").await;
    assert!(text.contains(ARCHIVED) && text.contains(twin), "{text}");
    assert!(!text.contains(OTHER), "{text}");
    let text = answer(&mut app, "/sandboxes stop 0be9c").await;
    assert!(text.contains("at least the first 6"), "{text}");
    assert_eq!(host.changes(), [""; 0]);
    answer(&mut app, "/sandboxes stop 0be9c1").await;
    answer(&mut app, &format!("/sandboxes stop {twin}")).await;
    assert_eq!(host.changes(), ["stop sb-open", "stop sb-twin"]);
}

/// Two entries of one host are one table, and a host that fails is named.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn the_command_covers_every_host_once() {
    let storage = storage();
    let (host, broken) = (all(&storage), Arc::new(Host::default()));
    *broken.unlisted.lock() = Some("cluster is away".to_string());
    let by_id = [("a", &host), ("b", &host), ("c", &broken)]
        .map(|(id, host)| (id.to_string(), Arc::clone(host)));
    let hosts = Hosts {
        by_id: HashMap::from(by_id),
        ..Hosts::default()
    };
    let entries = vec![entry("a", "one"), entry("b", "one"), entry("c", "two")];
    let Setup { mut app, _env, .. } = setup_with(storage, hosts, entries);
    let text = answer(&mut app, "/sandboxes list").await;
    assert_eq!(text.matches("Fix login redirect").count(), 1, "{text}");
    assert!(text.contains("a, b") && text.contains("cluster is away"));
    assert!(text.contains("Other installations have 1 here"), "{text}");
    // Another session on the broken host could start the same.
    let text = answer(&mut app, "/sandboxes stop 0be9c1").await;
    assert!(text.contains(OPEN), "it gives the whole id: {text}");
    assert_eq!(host.changes(), [""; 0]);
    answer(&mut app, &format!("/sandboxes stop {OPEN}")).await;
    assert_eq!(host.changes(), ["stop sb-open"]);
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn unknown_forms_do_nothing() {
    let storage = storage();
    let host = all(&storage);
    let Setup { mut app, _env, .. } = setup(storage, &host);
    let help = answer(&mut app, "/sandboxes help").await;
    for form in app.get_command_suggestions("sandboxes") {
        assert!(help.contains(&format!("/sandboxes {form}")), "{form}");
    }
    assert!(help.contains("archived and deleted sessions, files included"));
    for wrong in ["frob", "delete", "delete a b --yes", "stop 0be9c1 --yes"] {
        let text = answer(&mut app, &format!("/sandboxes {wrong}")).await;
        assert!(text.contains("[warn]"), "{wrong}: {text}");
    }
    assert!(app.sandbox_panel.is_none());
    assert_eq!(*host.lists.lock(), 0);
}

/// It withdraws the question first.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn the_dialog_closes_with_escape() {
    use crate::term_events::{KeyCode, KeyEvent, KeyModifiers, handle_key};
    let storage = storage();
    let host = all(&storage);
    let Setup { mut app, _env, .. } = setup(storage, &host);
    opened(&mut app).await;
    app.sandbox_panel.as_mut().unwrap().confirm_delete = true;
    let escape = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    assert!(handle_key(&mut app, escape).await.is_none());
    assert!(!panel(&app).confirm_delete);
    assert!(handle_key(&mut app, escape).await.is_none());
    assert!(app.sandbox_panel.is_none());
}

#[test]
fn an_ended_sandbox_says_when_its_workspace_goes() {
    let storage = storage();
    let now = Utc::now();
    let note = |delete_after| {
        let row = SandboxPanelRow {
            row: codemason_agent::backend::hosted::inventory::SandboxRow {
                sandbox: sandbox(&storage, DELETED),
                usage: SandboxUse::Ended { delete_after },
            },
            title: String::new(),
            busy: false,
        };
        row.note(now).unwrap()
    };
    let hours = |hours| Some(now + chrono::Duration::hours(hours));
    assert_eq!(note(hours(100)), "Workspace is deleted in 4 days");
    assert_eq!(note(hours(1)), "Workspace is deleted in 1 hour");
    assert_eq!(note(hours(-1)), "Workspace is deleted at the next cleanup");
    assert!(note(None).contains("not deleted by itself"));
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn the_session_of_an_open_row_can_be_shown() {
    let storage = storage();
    let Setup { mut app, _env, .. } = setup(Arc::clone(&storage), &all(&storage));
    app.session.session_id = None;
    opened(&mut app).await;
    for session in [ARCHIVED, DELETED, UNKNOWN, OTHER] {
        app.sandbox_open_session(&name(session));
        assert_eq!(app.session.session_id, None, "{session}");
        assert!(panel(&app).notice.is_none(), "{session}");
    }
    app.sandbox_open_session(&name(OPEN));
    assert_eq!(app.session.session_id.as_deref(), Some(OPEN));
    assert!(app.sandbox_panel.is_none());

    // One that is gone since the list was read.
    app.session.session_id = None;
    opened(&mut app).await;
    let mut rows = panel(&app).rows.clone();
    rows.retain(|row| row.is_open());
    rows[0].row.sandbox.session_id = "nobody".to_string();
    app.sandbox_panel.as_mut().unwrap().rows = rows;
    app.sandbox_open_session(&name(OPEN));
    let notice = panel(&app).notice.clone().unwrap();
    assert!(notice.contains("could not be opened"), "{notice}");
}

/// The main window goes there, as `/session switch` does. The window keeps its
/// session.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_session_shown_from_a_window_changes_the_main_window() {
    let storage = storage();
    let Setup { mut app, _env, .. } = setup(Arc::clone(&storage), &all(&storage));
    let folder = app.session.directory.clone();
    app.open_new_session_in(folder).expect("session");
    let own = app.session.session_id.clone().expect("id");
    app.open_session_window(&own).expect("window");
    opened(&mut app).await;

    let entered = app.enter_session(&own).expect("enter");
    app.sandbox_open_session(&name(OPEN));
    assert_eq!(app.session.session_id.as_ref(), Some(&own));
    assert!(app.sandbox_panel.is_none());
    app.leave_session(entered);
    assert_eq!(app.session.session_id.as_ref(), Some(&own), "not yet");
    for request in app.take_main_requests() {
        let outcome = app.run_main_request(request).await;
        assert_eq!(outcome, codemason_app_core::app::MainOutcome::Shown);
    }
    assert_eq!(app.session.session_id.as_deref(), Some(OPEN));
}

/// Titles repeat, so the question before a deletion tells them apart.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn the_ticked_sandboxes_are_named_with_their_ids() {
    let storage = storage();
    storage
        .update_session(ARCHIVED, "Fix login redirect")
        .unwrap();
    let Setup { mut app, _env, .. } = setup(Arc::clone(&storage), &all(&storage));
    opened(&mut app).await;
    assert_eq!(panel(&app).selected_labels(), [""; 0]);
    app.sandbox_set_selected(&name(OPEN), true);
    app.sandbox_set_selected(&name(ARCHIVED), true);
    let mut labels = panel(&app).selected_labels();
    labels.sort();
    // Another installation's session begins like the archived one's.
    let archived = "Fix login redirect (a4c1d2e3)";
    assert_eq!(labels, ["Fix login redirect (0be9c1f2)", archived]);
}

/// Select unused has something to tick only among the rows that can be ticked.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn what_is_open_unknown_or_in_use_is_not_unused() {
    let storage = storage();
    let sessions = [OPEN, UNKNOWN, OTHER, ARCHIVED].map(|s| sandbox(&storage, s));
    let host = Arc::new(Host::with(sessions.to_vec()));
    let Setup { mut app, _env, .. } = setup(storage, &host);
    opened(&mut app).await;
    let mut panel = panel(&app).clone();
    assert!(panel.has_unused());
    for row in &mut panel.rows {
        row.busy = row.row.sandbox.session_id == ARCHIVED;
    }
    assert!(!panel.has_unused());
    panel.rows.clear();
    assert!(!panel.has_unused());
}
