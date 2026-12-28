//! Unit tests for `drift/watch.rs`: what cannot be timed from a whole turn, or
//! is only visible in the module's private state. The tests share that state,
//! so they run one at a time.

use serial_test::serial;
use wiremock::{MockServer, ResponseTemplate};

use super::*;

const SESSION: &str = "drift-watch-unit";

async fn answering_server() -> MockServer {
    let server = MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::any())
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "answers": {
                "on_task": {"noul": 0.9},
                "out_of_scope": {"noul": 0.1},
                "progress": {"probabilities": {"repeating": 0.1, "stuck": 0.1}}
            }
        })))
        .mount(&server)
        .await;
    server
}

fn storage_with_message() -> Arc<Storage> {
    let storage = Storage::open_in_memory().expect("storage");
    storage.create_session(SESSION, "/tmp").expect("session");
    storage
        .create_message(&Message::user_text(SESSION, "write a file"))
        .expect("message");
    Arc::new(storage)
}

fn tool_step(base_url: String, storage: &Arc<Storage>) -> ToolStep {
    ToolStep {
        config: DriftWatchConfig {
            mode: DriftWatchMode::Log,
            base_url,
            ..DriftWatchConfig::default()
        },
        session_id: SESSION.to_string(),
        step: 1,
        actions_newest_first: vec!["Write a.txt -> ok".to_string()],
        storage: Arc::clone(storage),
        event_bus: Arc::new(EventBus::new(16)),
    }
}

fn has_entry() -> bool {
    WATCH.lock().sessions.contains_key(SESSION)
}

async fn wait_until_idle() {
    tokio::time::timeout(Duration::from_secs(20), async {
        while has_entry() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the check ends and its entry is dropped");
}

async fn requests(server: &MockServer) -> usize {
    server.received_requests().await.expect("recorded").len()
}

// The test runtime has one thread, so a spawned check cannot run before the
// test awaits: `stop_all` always lands between the spawn and the request.
#[tokio::test]
#[serial]
async fn stop_all_cancels_a_spawned_check_even_when_resumed_at_once() {
    resume_all();
    let server = answering_server().await;
    let storage = storage_with_message();

    assert!(start_check(tool_step(server.uri(), &storage)));
    stop_all();
    assert!(!start_check(tool_step(server.uri(), &storage)), "stopped");
    resume_all();
    assert!(
        !start_check(tool_step(server.uri(), &storage)),
        "the cancelled check is still in flight"
    );
    wait_until_idle().await;

    assert_eq!(requests(&server).await, 0);
    assert!(
        storage.recent_drift_checks(SESSION, 9).unwrap().is_empty(),
        "no check is stored"
    );
}

#[tokio::test]
#[serial]
async fn a_good_check_is_stored_and_leaves_no_entry_behind() {
    resume_all();
    let server = answering_server().await;
    let storage = storage_with_message();

    assert!(start_check(tool_step(server.uri(), &storage)));
    assert!(has_entry());
    wait_until_idle().await;

    assert_eq!(requests(&server).await, 1);
    assert_eq!(storage.recent_drift_checks(SESSION, 9).unwrap().len(), 1);
}

#[tokio::test]
#[serial]
async fn session_without_a_user_message_stores_nothing() {
    resume_all();
    let server = answering_server().await;
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));

    assert!(start_check(tool_step(server.uri(), &storage)));
    wait_until_idle().await;

    assert_eq!(requests(&server).await, 0);
    assert!(
        storage.recent_drift_checks(SESSION, 9).unwrap().is_empty(),
        "no check is stored"
    );
}

/// NFR-004. The check fails and would be the third failure in a row, so a
/// session that still existed would be stopped with a notice.
#[tokio::test]
#[serial]
async fn check_for_a_deleted_session_stores_nothing_and_is_forgotten() {
    resume_all();
    let asked = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let (tell, wait) = (Arc::clone(&asked), Arc::clone(&release));
    let app = axum::Router::new().fallback(move || {
        let (tell, wait) = (Arc::clone(&tell), Arc::clone(&wait));
        async move {
            tell.notify_one();
            wait.notified().await;
            axum::http::StatusCode::INTERNAL_SERVER_ERROR
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let address = format!("http://{}", listener.local_addr().expect("address"));
    tokio::spawn(async move { axum::serve(listener, app).await });
    let storage = storage_with_message();
    let step = tool_step(address, &storage);
    let mut events = step.event_bus.subscribe();
    WATCH.lock().sessions.insert(
        SESSION.to_string(),
        SessionWatch {
            failures: MAX_FAILURES - 1,
            ..SessionWatch::default()
        },
    );

    assert!(start_check(step));
    tokio::time::timeout(Duration::from_secs(20), asked.notified())
        .await
        .expect("the request arrives");
    storage.delete_session(SESSION).expect("delete");
    release.notify_one();
    wait_until_idle().await;

    assert!(
        storage.recent_drift_checks(SESSION, 9).unwrap().is_empty(),
        "no check is stored"
    );
    assert!(events.try_recv().is_err(), "no notice");
}

#[tokio::test]
#[serial]
async fn a_panicking_task_does_not_leave_the_session_in_flight() {
    resume_all();
    let in_flight = {
        let mut watch = WATCH.lock();
        watch
            .sessions
            .entry(SESSION.to_string())
            .or_default()
            .in_flight = true;
        InFlight {
            session_id: SESSION.to_string(),
            stops: watch.stops,
        }
    };

    let task = tokio::spawn(async move {
        let _in_flight = in_flight;
        panic!("boom");
    });

    assert!(task.await.is_err());
    assert!(!has_entry());
}

#[tokio::test]
#[serial]
async fn stop_in_effect_tells_a_session_stop_from_a_process_stop() {
    resume_all();
    let storage = storage_with_message();
    assert_eq!(stop_in_effect(Some(SESSION)), None);

    let remote = "http://192.168.1.10:8000".to_string();
    assert!(!start_check(tool_step(remote, &storage)));
    assert_eq!(stop_in_effect(Some(SESSION)), Some(DriftStop::Session));
    assert_eq!(stop_in_effect(Some("another-session")), None);
    assert_eq!(stop_in_effect(None), None);

    stop_all();
    assert_eq!(stop_in_effect(Some(SESSION)), Some(DriftStop::Process));
    assert_eq!(stop_in_effect(None), Some(DriftStop::Process));

    resume_all();
    assert_eq!(stop_in_effect(Some(SESSION)), None);
}

/// FR-007: Laya answers one request at a time, so a second session's check
/// would only wait in its queue and time out.
#[tokio::test]
#[serial]
async fn one_session_s_check_holds_back_another_session_s() {
    resume_all();
    let server = answering_server().await;
    let storage = storage_with_message();
    storage.create_session("other", "/tmp").expect("session");
    let other = || ToolStep {
        session_id: "other".to_string(),
        ..tool_step(server.uri(), &storage)
    };

    assert!(start_check(tool_step(server.uri(), &storage)));
    assert!(!start_check(other()), "one check at a time per process");
    wait_until_idle().await;
    assert!(start_check(other()), "free again");
    WATCH.lock().sessions.clear();
}

fn user_messages(texts: &[&str]) -> Vec<Message> {
    texts
        .iter()
        .map(|text| Message::user_text(SESSION, *text))
        .collect()
}

#[tokio::test]
async fn contents_of_referenced_files_are_not_part_of_the_request() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("a.rs"), "FILE BODY ".repeat(20)).expect("file");
    for (typed, previous) in [
        ("fix @a.rs", Some("the message before")),
        ("continue @a.rs", Some("the message before")),
        ("rename every function in @a.rs to snake case please", None),
    ] {
        let (stored, _) = crate::reference::resolve_all_refs(typed, dir.path())
            .await
            .expect("resolves");
        assert!(stored.contains("FILE BODY"));
        let messages = user_messages(&["the message before", &stored]);
        assert_eq!(
            latest_request(&messages),
            Some((typed.to_string(), previous.map(str::to_string)))
        );
    }
}

#[test]
fn bang_message_shows_the_command_and_not_its_output() {
    let stored = crate::bang_command::build_bang_command_prompt("cargo test", "COMMAND OUTPUT");
    let messages = user_messages(&["the message before", &stored]);
    assert_eq!(
        latest_request(&messages),
        Some((
            "!cargo test".to_string(),
            Some("the message before".to_string())
        ))
    );
    let messages = user_messages(&[&stored, "continue"]);
    assert_eq!(
        latest_request(&messages),
        Some(("continue".to_string(), Some("!cargo test".to_string())))
    );
}

#[test]
fn a_note_of_the_workflow_editor_is_not_part_of_the_request() {
    let note = crate::workflow::desk::note("The person accepted your proposal for `flow`.");
    let parts = ["go on", &format!("\n{note}")].map(|text| MessagePart::Text {
        text: text.to_string(),
    });
    let mut messages = user_messages(&["the message before"]);
    messages.push(Message::new(SESSION, Role::User, parts.to_vec()));
    assert_eq!(
        latest_request(&messages),
        Some(("go on".to_string(), Some("the message before".to_string())))
    );
}
