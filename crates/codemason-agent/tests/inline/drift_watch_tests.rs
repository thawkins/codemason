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

fn tool_step(server: &MockServer, storage: &Arc<Storage>) -> ToolStep {
    ToolStep {
        config: DriftWatchConfig {
            mode: DriftWatchMode::Log,
            base_url: server.uri(),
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

    assert!(start_check(tool_step(&server, &storage)));
    stop_all();
    assert!(!start_check(tool_step(&server, &storage)), "stopped");
    resume_all();
    assert!(
        !start_check(tool_step(&server, &storage)),
        "the cancelled check is still in flight"
    );
    wait_until_idle().await;

    assert_eq!(requests(&server).await, 0);
    assert!(storage.recent_drift_checks(SESSION, 9).unwrap().is_empty());
}

#[tokio::test]
#[serial]
async fn a_good_check_is_stored_and_leaves_no_entry_behind() {
    resume_all();
    let server = answering_server().await;
    let storage = storage_with_message();

    assert!(start_check(tool_step(&server, &storage)));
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

    assert!(start_check(tool_step(&server, &storage)));
    wait_until_idle().await;

    assert_eq!(requests(&server).await, 0);
    assert!(storage.recent_drift_checks(SESSION, 9).unwrap().is_empty());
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
