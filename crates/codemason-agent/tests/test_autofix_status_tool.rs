//! `autofix_status` tool: watched pull/merge requests and the Auto-fix
//! watcher state (spec SESSIONMENU). No network: bindings are written
//! straight to storage and the watcher is ticked with no bindings to poll.

#[path = "support/tool_context.rs"]
mod tool_context;

use std::path::PathBuf;
use std::sync::Arc;

use codemason_agent::autofix::{AutofixWatcher, HEARTBEAT_KEY, WatcherHeartbeat};
use codemason_agent::event::EventBus;
use codemason_agent::session::permissions::{
    is_hardwired_auto_approved_tool, is_write_capable_permission_category,
};
use codemason_agent::tool::autofix_status::render;
use codemason_agent::tool::{ToolContext, create_default_registry};
use codemason_storage::{SessionRequest, Storage};
use serde_json::{Value, json};

fn ctx(storage: Arc<Storage>) -> ToolContext {
    tool_context::tool_context(storage, "s1", PathBuf::from("target/temp"))
}

fn bind(storage: &Storage, session: &str, forge: &str, number: u64, state: &str) {
    storage
        .create_session(session, "/nonexistent/autofix-status")
        .expect("session");
    storage
        .set_session_request(&SessionRequest {
            session_id: session.to_string(),
            forge: forge.to_string(),
            host: "example.invalid".to_string(),
            repo: "acme/app".to_string(),
            number,
            title: format!("Request {number}"),
            web_url: format!("https://example.invalid/acme/app/{number}"),
            head_branch: format!("b{number}"),
            state: state.to_string(),
        })
        .expect("bind");
}

async fn run(storage: &Arc<Storage>, input: Value) -> (String, Value) {
    let registry = create_default_registry();
    let tool = registry.get("autofix_status").expect("registered");
    let out = tool
        .execute(input, &ctx(Arc::clone(storage)))
        .await
        .expect("execute");
    (out.content, out.metadata.expect("metadata"))
}

#[test]
fn test_autofix_status_tool_is_registered_read_only_and_auto_approved() {
    let registry = create_default_registry();
    let tool = registry.get("autofix_status").expect("registered");
    assert_eq!(tool.permission_category(), "system");
    assert!(!is_write_capable_permission_category(
        tool.permission_category()
    ));
    assert!(is_hardwired_auto_approved_tool("autofix_status"));
}

#[tokio::test]
async fn test_autofix_status_tool_lists_watched_requests() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    bind(&storage, "watched", "github", 7, "open");
    storage.set_session_autofix("watched", true).expect("on");
    bind(&storage, "off", "gitlab", 8, "open");
    bind(&storage, "paused", "github", 9, "open");
    storage.set_session_autofix("paused", true).expect("on");
    storage.set_autofix_paused("paused", true).expect("pause");
    bind(&storage, "merged", "github", 10, "merged");
    storage.set_session_autofix("merged", true).expect("on");

    let (text, meta) = run(&storage, json!({})).await;
    assert_eq!(meta["bound_count"], 4);
    assert_eq!(meta["watched_count"], 1);
    let requests = meta["requests"].as_array().expect("requests");
    assert_eq!(requests.len(), 1, "only watched ones by default: {meta}");
    assert_eq!(requests[0]["label"], "PR #7");
    assert_eq!(requests[0]["autofix"], "on");
    assert_eq!(requests[0]["watched"], true);
    assert!(text.contains("PR #7"), "{text}");
    assert!(!text.contains("MR !8"), "{text}");
    assert!(
        text.contains("| b7 |") && text.contains("Attempts at head"),
        "the branch and attempt columns reach the model: {text}"
    );
    assert_eq!(meta["watcher"]["state"], "never_started");
    assert!(text.contains("never started"), "{text}");
    assert_eq!(meta["config"]["max_attempts"], 3);
    assert_eq!(
        meta["config"]["wake_on_green"], true,
        "the settings report says whether a green request wakes the session, so \
         a default that is on can be confirmed: {meta}"
    );
    assert!(
        text.contains("green wakes on"),
        "the rendered settings say it too: {text}"
    );

    let (text, meta) = run(&storage, json!({ "all": true })).await;
    let modes: Vec<(&str, &str)> = meta["requests"]
        .as_array()
        .expect("requests")
        .iter()
        .map(|r| {
            (
                r["label"].as_str().unwrap_or_default(),
                r["autofix"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(
        modes,
        [
            ("PR #10", "on"),
            ("MR !8", "off"),
            ("PR #9", "paused"),
            ("PR #7", "on")
        ]
    );
    assert!(text.contains("MR !8") && text.contains("merged"), "{text}");
}

#[tokio::test]
async fn test_autofix_status_tool_reports_watcher_heartbeat() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let watcher = AutofixWatcher::new(
        Arc::clone(&storage),
        Arc::new(EventBus::default()),
        Arc::new(|_| None),
        &codemason_config::VcsAutofixConfig::default(),
    );
    assert_eq!(watcher.tick().await.len(), 0);

    let beat = WatcherHeartbeat::load(&storage).expect("heartbeat stored");
    assert_eq!(beat.pid, std::process::id());
    assert_eq!(beat.poll_secs, 60);
    assert!(beat.is_live(chrono::Utc::now()));

    // The next tick is due one period after the last one started, and that
    // tick may then run for a whole budget before it stores a new heartbeat -
    // so a watcher polling through a slow forge still reads as running. The
    // budget at the default 60 s period is 3 x 60 = 180 s.
    let grace = 60 + 180;
    let at = |secs: i64| chrono::Utc::now() + chrono::Duration::seconds(secs);
    assert!(
        beat.is_live(at(grace)),
        "still live until the due tick's whole budget is spent"
    );
    assert!(
        !beat.is_live(at(grace + 5)),
        "past the budget it is stopped"
    );

    let (text, meta) = run(&storage, json!({})).await;
    assert_eq!(meta["watcher"]["state"], "running");
    assert_eq!(meta["watcher"]["pid"], std::process::id());
    assert!(text.contains("Watcher: running"), "{text}");
    assert!(text.contains("pauses after 3 attempts"), "{text}");

    // A heartbeat older than two intervals reads as stopped.
    let stale = WatcherHeartbeat {
        last_tick_at: "2020-01-01T00:00:00+00:00".to_string(),
        ..beat
    };
    storage
        .set_setting(HEARTBEAT_KEY, &serde_json::to_string(&stale).expect("json"))
        .expect("store");
    let (_, meta) = run(&storage, json!({})).await;
    assert_eq!(meta["watcher"]["state"], "stopped");
}

#[tokio::test]
async fn test_autofix_status_tool_records_poll_problems() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    bind(&storage, "s", "github", 7, "open");
    storage.set_session_autofix("s", true).expect("on");
    // No credentials for the host: the poll is skipped and reported.
    let watcher = AutofixWatcher::new(
        Arc::clone(&storage),
        Arc::new(EventBus::default()),
        Arc::new(|_| None),
        &codemason_config::VcsAutofixConfig::default(),
    );
    watcher.tick().await;

    let (text, meta) = run(&storage, json!({})).await;
    assert_eq!(meta["watcher"]["watched_last_poll"], 1);
    let problems = meta["watcher"]["problems"].as_array().expect("problems");
    assert_eq!(problems.len(), 1, "{meta}");
    assert!(
        problems[0]
            .as_str()
            .is_some_and(|p| p.contains("PR #7") && p.contains("no github credentials")),
        "{problems:?}"
    );
    assert!(text.contains("problem: PR #7"), "{text}");
}

#[tokio::test]
async fn test_autofix_status_tool_keeps_at_most_ten_poll_problems() {
    // The heartbeat is rewritten after every poll and read by every status
    // surface, so an unbounded problem list would grow for as long as bindings
    // keep failing. Twelve credential-less bindings must still store ten.
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    for n in 1..=12u64 {
        let session = format!("s{n}");
        bind(&storage, &session, "github", n, "open");
        storage
            .set_session_autofix(&session, true)
            .expect("autofix on");
    }
    let watcher = AutofixWatcher::new(
        Arc::clone(&storage),
        Arc::new(EventBus::default()),
        Arc::new(|_| None),
        &codemason_config::VcsAutofixConfig::default(),
    );
    watcher.tick().await;

    let beat = WatcherHeartbeat::load(&storage).expect("heartbeat stored");
    assert_eq!(
        beat.problems.len(),
        10,
        "the stored problem list is capped at ten: {beat:?}"
    );
}

#[test]
fn test_autofix_status_tool_renders_an_unreadable_attempt_as_unknown() {
    // `request_json` answers `null` for an attempt count it could not read, so
    // it never claims "nothing tried yet" on a guess. That must survive the
    // rendering: printed as `0`, the only text the model sees would say the
    // opposite of what the report actually knows.
    let report = json!({
        "all": true,
        "watcher": { "state": "running", "pid": 1, "last_poll_at": "2020-01-01T00:00:00+00:00",
                     "poll_secs": 60, "max_attempts": 3, "watched_last_poll": 1,
                     "triggered_last_poll": 0, "problems": [] },
        "config": { "max_attempts": 3, "default_on": true, "poll_secs": 60, "wake_on_green": true },
        "requests": [{
            "session_id": "s", "session_title": "S", "label": "PR #7", "forge": "github",
            "host": "github.com", "repo": "acme/app", "number": 7, "title": "Fix",
            "url": "https://github.com/acme/app/pull/7", "branch": "fix", "state": "open",
            "autofix": "on", "automerge": false, "watched": true, "archived": false,
            "project_id": "p", "project_name": "app",
            "head_sha": "abcdef0123456789", "last_polled_at": null, "last_trigger": null,
            // `ci` could be read, `conflict` could not, `review` was never tried.
            "attempts": { "ci": 1, "conflict": null, "review": 0 }
        }]
    });

    let text = render(&report);
    assert!(
        text.contains("1/?/0 at abcdef0123"),
        "the unreadable count is `?`, not `0`: {text}"
    );
}

#[test]
fn test_autofix_status_tool_reads_off_the_runtime_thread() {
    // D-01: `execute` ran the bindings query, the heartbeat and one query per
    // attempt kind per request inside its own `async fn`, so a contended write
    // (the storage busy timeout is 30 s) parked the runtime worker running it -
    // and on a current-thread runtime, which is what a headless single-core
    // front end gets, it parked everything.
    //
    // The runtime here is current-thread, so the thread that drives it is this
    // one: a query that runs on it is a query that blocks the runtime.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    bind(&storage, "watched", "github", 7, "open");
    storage.set_session_autofix("watched", true).expect("on");

    let reads: Arc<std::sync::Mutex<Vec<std::thread::ThreadId>>> = Arc::default();
    let recorder = Arc::clone(&reads);
    let _hook = ReadHook::install(
        &storage,
        Arc::new(move || {
            recorder
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(std::thread::current().id());
        }),
    );

    runtime.block_on(async {
        let (text, meta) = run(&storage, json!({})).await;
        assert_eq!(meta["watched_count"], 1, "the report is the real one");
        assert!(text.contains("PR #7"), "{text}");
    });

    let threads = reads
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert_eq!(threads.len(), 1, "one execute, one read of the bindings");
    assert_ne!(
        threads[0],
        std::thread::current().id(),
        "the bindings were read on the thread driving the runtime"
    );
}

/// The storage read hook, uninstalled when it goes out of scope.
///
/// The hook belongs to the `Storage` it was installed on, so a database in
/// another test that runs alongside this one neither records these reads nor
/// clears the hook out from under it.
struct ReadHook(Arc<Storage>);

impl ReadHook {
    /// Record the id of every thread that reads `storage`'s Auto-fix bindings.
    fn install(storage: &Arc<Storage>, hook: Arc<dyn Fn() + Send + Sync>) -> Self {
        storage.set_autofix_bindings_read_hook(Some(hook));
        Self(Arc::clone(storage))
    }
}

impl Drop for ReadHook {
    fn drop(&mut self) {
        self.0.set_autofix_bindings_read_hook(None);
    }
}
