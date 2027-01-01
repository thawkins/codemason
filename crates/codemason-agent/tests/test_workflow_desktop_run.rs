//! Desktop steps in a whole run: who is asked, what is done in the window, and what
//! stops it. The desktop is made up in memory and the model is scripted.

// `std::env::set_var` is unsafe in edition 2024.
#![allow(unsafe_code)]
// The lock of the environment is held for the whole test, on purpose.
#![allow(clippy::await_holding_lock, clippy::future_not_send)]

use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::Result;
use codemason_agent::desk::{self, DeskCapture};
use codemason_agent::event::Event;
use codemason_agent::llm::{ChatContent, ContentPart};
use codemason_agent::permission::PermissionDecision;
use codemason_agent::storage::Storage;
use codemason_agent::workflow::steps::PromptMode;
use codemason_agent::workflow::{RunEnd, RunHandle};
use codemason_storage::WorkflowStepRow;
use codemason_types::desk::Action;
use serde_json::{Value, json};
use tokio::sync::broadcast::Receiver;

#[path = "support/workflow_world.rs"]
mod workflow_world;
use workflow_world::*;

const CLICK: &str = r#"{"act":{"what":"click","x":3,"y":4}}"#;
const KEY: &str = r#"{"act":{"what":"key","name":"Return"}}"#;
const SEEN: &str = r#"{"verdict":"confirmed","reason":"the file is saved"}"#;

/// A desktop whose windows are 30 by 20 pixels.
#[derive(Default)]
struct Fake {
    last: Mutex<u32>,
    looks: Mutex<u32>,
    acts: Mutex<Vec<Action>>,
}

#[async_trait::async_trait]
impl DeskCapture for Fake {
    async fn add(&self) -> Result<Option<u32>> {
        *self.last.lock().unwrap() += 1;
        Ok(Some(*self.last.lock().unwrap()))
    }
    async fn look(&self, _window: u32) -> Result<Option<Vec<u8>>> {
        *self.looks.lock().unwrap() += 1;
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(30, 20).write_to(&mut bytes, image::ImageFormat::Png)?;
        Ok(Some(bytes.into_inner()))
    }
    async fn stop(&self, _window: u32) -> Result<()> {
        Ok(())
    }
    async fn act(&self, _window: u32, action: &Action) -> Result<()> {
        self.acts.lock().unwrap().push(action.clone());
        Ok(())
    }
    fn is_open(&self, _window: u32) -> bool {
        true
    }
    async fn end(&self) {}
}

/// Sets the switch as a start of the app does with a proven value.
fn turn(on: bool) {
    let saved = codemason_config::desk::DeskConfig {
        on,
        proof: "proof".into(),
    };
    codemason_config::desk::start(&saved, true);
}

/// `DESK` is on and the window `Editor` is shared, until this is dropped.
struct Shared {
    fake: Arc<Fake>,
    home: tempfile::TempDir,
    _env: std::sync::MutexGuard<'static, ()>,
}

impl Shared {
    async fn new() -> Self {
        static FAKE: OnceLock<Arc<Fake>> = OnceLock::new();
        let env = crate::global_env_lock();
        let fake = Arc::clone(FAKE.get_or_init(|| {
            let fake = Arc::new(Fake::default());
            assert!(desk::use_capture(Arc::clone(&fake) as Arc<dyn DeskCapture>));
            fake
        }));
        *fake.looks.lock().unwrap() = 0;
        fake.acts.lock().unwrap().clear();
        let home = crate::test_temp_dir().unwrap();
        // SAFETY: `global_env_lock` keeps the other tests of this process out.
        unsafe { std::env::set_var("XDG_DATA_HOME", home.path()) };
        desk::desk().stop_all().await;
        let window = desk::desk().add().await.unwrap().unwrap();
        assert!(desk::desk().rename(window.id, "Editor"));
        turn(true);
        Self {
            fake,
            home,
            _env: env,
        }
    }

    fn acts(&self) -> Vec<Action> {
        self.fake.acts.lock().unwrap().clone()
    }

    fn is_locked(&self) -> bool {
        self.home.path().join("codemason/desktop.lock").exists()
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        turn(false);
        // SAFETY: `_env` is still held.
        unsafe { std::env::remove_var("XDG_DATA_HOME") };
    }
}

/// A world whose default model sees pictures and answers with `replies`.
fn seeing(replies: &[&'static str]) -> World {
    with_model(replies, true)
}

fn with_model(replies: &[&'static str], sees: bool) -> World {
    with_config(replies, sees, json!({}))
}

fn with_config(replies: &[&'static str], sees: bool, more: Value) -> World {
    let replies = replies.iter().map(|it| ScriptedReply::TextOnly(it));
    let provider = ScriptedProvider {
        more_models: vec![("eyes", sees)],
        ..scripted(replies.collect())
    };
    let mut config = json!({ "agent": { "general": { "model": "ollama/eyes" } } });
    if let Some(rules) = more.get("permission") {
        config["agent"]["general"]["permission"] = rules.clone();
    }
    let config = serde_json::from_value(config).unwrap();
    let storage = Arc::new(Storage::open_in_memory().unwrap());
    with_agents(open_with_config(folder(), provider, storage, config), 4)
}

fn desktop(app: &str) -> Value {
    json!({ "type": "desktop", "goal": "the file is saved", "app": app, "timeout_secs": 60 })
}

async fn start(w: &World, steps: Value, prompts: PromptMode) -> RunHandle {
    let mut workflow = flow(steps, json!([]));
    workflow["version"] = json!(3);
    w.save(&workflow);
    let loaded = w.service.load("flow").expect("a good workflow");
    let inputs = BTreeMap::new();
    w.service
        .start(&loaded, inputs, None, prompts)
        .await
        .expect("started")
}

/// The next card: its session, its id and what it says.
async fn card(events: &mut Receiver<Event>) -> (String, String, String) {
    let wait = async {
        loop {
            if let Event::PermissionRequested {
                session_id,
                request_id,
                description,
                ..
            } = events.recv().await.unwrap()
            {
                return (session_id, request_id, description);
            }
        }
    };
    let card = tokio::time::timeout(Duration::from_secs(20), wait).await;
    card.expect("a card")
}

fn reply(w: &World, session: &str, request: &str, decision: PermissionDecision) {
    w.processor.event_bus.publish(Event::PermissionReplied {
        session_id: session.to_string(),
        request_id: request.to_string(),
        allowed: decision != PermissionDecision::Deny,
        decision,
    });
}

fn cards_left(events: &mut Receiver<Event>) -> usize {
    std::iter::from_fn(|| events.try_recv().ok())
        .filter(|event| matches!(event, Event::PermissionRequested { .. }))
        .count()
}

fn step(w: &World, run: &str, id: &str) -> WorkflowStepRow {
    let steps = w.storage.workflow_steps(run).unwrap();
    steps.into_iter().find(|row| row.step == id).expect("step")
}

/// Exit and reason of step `id`.
fn end_of(w: &World, run: &str, id: &str) -> (String, String) {
    let row = step(w, run, id);
    (row.exit.unwrap_or_default(), row.reason.unwrap_or_default())
}

#[tokio::test]
async fn an_allowed_action_is_done_and_the_goal_confirmed() {
    let shared = Shared::new().await;
    // `--yes` is on in this world, and must not answer for the person.
    let w = seeing(&[CLICK, SEEN]);
    let mut events = w.events();
    let handle = start(&w, json!({ "save": desktop("Editor") }), PromptMode::Ask).await;
    let run = handle.run_id.clone();
    let (session, request, says) = card(&mut events).await;
    assert_eq!(says, "desk_act: in the window \"Editor\": click at 3, 4");
    assert_eq!(step(&w, &run, "save").session_id, Some(session.clone()));
    assert_eq!(shared.acts(), [], "nothing before the answer");
    assert!(shared.is_locked());

    // Another session cannot answer for this one.
    reply(&w, "another", &request, PermissionDecision::Once);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(shared.acts(), []);

    reply(&w, &session, &request, PermissionDecision::Once);
    assert_eq!(handle.wait().await, RunEnd::Completed);
    assert_eq!(shared.acts(), [Action::Click { x: 3, y: 4 }]);
    let end = end_of(&w, &run, "save");
    assert_eq!(end, ("confirmed".into(), "the file is saved".into()));
    assert!(!shared.is_locked());

    let requests = w.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].model, "eyes");
    let ChatContent::Parts(parts) = &requests[1].messages[0].content else {
        panic!("no parts");
    };
    let [ContentPart::Text { text }, ContentPart::ImageUrl { url }] = parts.as_slice() else {
        panic!("{parts:?}");
    };
    assert!(text.contains("the file is saved") && text.contains("click at 3, 4"));
    assert!(url.starts_with("data:image/png;base64,"));
}

#[tokio::test]
async fn a_denied_action_is_not_done() {
    let shared = Shared::new().await;
    let w = seeing(&[CLICK]);
    let mut events = w.events();
    let handle = start(&w, json!({ "save": desktop("Editor") }), PromptMode::Ask).await;
    let run = handle.run_id.clone();
    let (session, request, _) = card(&mut events).await;
    reply(&w, &session, &request, PermissionDecision::Deny);
    handle.wait().await;
    assert_eq!(shared.acts(), []);
    let (exit, reason) = end_of(&w, &run, "save");
    assert_eq!(exit, "uncertain");
    assert!(reason.contains("did not confirm"), "{reason}");
}

#[tokio::test]
async fn allow_always_covers_the_rest_of_the_step_only() {
    let shared = Shared::new().await;
    let w = seeing(&[CLICK, KEY, SEEN, CLICK, SEEN]);
    for _ in 0..2 {
        let mut events = w.events();
        let handle = start(&w, json!({ "save": desktop("Editor") }), PromptMode::Ask).await;
        let (session, request, _) = card(&mut events).await;
        reply(&w, &session, &request, PermissionDecision::Always);
        assert_eq!(handle.wait().await, RunEnd::Completed);
        assert_eq!(cards_left(&mut events), 0);
    }
    assert_eq!(shared.acts().len(), 3);
}

#[tokio::test]
async fn a_run_that_nobody_watches_fails_at_once() {
    let shared = Shared::new().await;
    let w = seeing(&[CLICK, SEEN]);
    let mut events = w.events();
    let handle = start(&w, json!({ "save": desktop("Editor") }), PromptMode::Never).await;
    let end = handle.wait().await;
    let RunEnd::Failed { reason } = end else {
        panic!("{end:?}");
    };
    assert!(reason.contains("nobody can be asked"), "{reason}");
    assert_eq!(cards_left(&mut events), 0);
    assert_eq!(*shared.fake.looks.lock().unwrap(), 0);
    assert_eq!(w.requests.lock().unwrap().len(), 0);
}

#[tokio::test]
async fn desk_off_refuses_the_workflow_and_an_action_that_waits() {
    let shared = Shared::new().await;
    let w = seeing(&[CLICK, SEEN]);
    let mut events = w.events();
    let handle = start(&w, json!({ "save": desktop("Editor") }), PromptMode::Ask).await;
    let (session, request, _) = card(&mut events).await;
    turn(false);
    reply(&w, &session, &request, PermissionDecision::Once);
    handle.wait().await;
    assert_eq!(shared.acts(), []);

    let error = w.service.load("flow").expect_err("refused").to_string();
    assert!(error.contains("DESK, which is off"), "{error}");
}

#[tokio::test]
async fn one_desktop_step_works_at_a_time() {
    let shared = Shared::new().await;
    let w = seeing(&[CLICK, SEEN]);
    let mut events = w.events();
    let steps = json!({ "a": desktop("Editor"), "b": desktop("Editor") });
    let handle = start(&w, steps, PromptMode::Ask).await;
    let run = handle.run_id.clone();
    let (session, request, _) = card(&mut events).await;
    let first = if step(&w, &run, "a").session_id == Some(session.clone()) {
        "a"
    } else {
        "b"
    };
    let other = if first == "a" { "b" } else { "a" };
    let wait = async {
        while end_of(&w, &run, other).0.is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), wait)
        .await
        .expect("the other ended");
    let (exit, reason) = end_of(&w, &run, other);
    assert_eq!(exit, "uncertain");
    assert!(reason.contains("already running"), "{reason}");
    assert!(shared.is_locked(), "the first still has it");
    reply(&w, &session, &request, PermissionDecision::Deny);
    handle.wait().await;
    assert!(!shared.is_locked());
}

#[tokio::test]
async fn a_cancel_while_a_card_is_open_does_nothing_in_the_window() {
    let shared = Shared::new().await;
    let w = seeing(&[CLICK, SEEN]);
    let mut events = w.events();
    let handle = start(&w, json!({ "save": desktop("Editor") }), PromptMode::Ask).await;
    let run = handle.run_id.clone();
    let (session, request, _) = card(&mut events).await;
    w.service.cancel(&run).await.expect("cancelled");
    assert_eq!(handle.wait().await, RunEnd::Cancelled);
    reply(&w, &session, &request, PermissionDecision::Once);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(shared.acts(), []);
    assert!(!shared.is_locked());
}

/// The reason of a step that ends as uncertain without a card.
async fn unasked(w: &World, app: &str) -> String {
    let mut events = w.events();
    let handle = start(w, json!({ "save": desktop(app) }), PromptMode::Ask).await;
    let run = handle.run_id.clone();
    handle.wait().await;
    assert_eq!(cards_left(&mut events), 0);
    let (exit, reason) = end_of(w, &run, "save");
    assert_eq!(exit, "uncertain");
    reason
}

#[tokio::test]
async fn what_cannot_work_says_why_and_asks_nothing() {
    let shared = Shared::new().await;
    let reason = unasked(&seeing(&[SEEN]), "Browser").await;
    assert!(reason.contains("`Browser` is not shared"), "{reason}");
    let reason = unasked(&with_model(&[SEEN], false), "Editor").await;
    assert!(reason.contains("takes no pictures"), "{reason}");
    for (answer, part) in [
        (
            r#"{"act":{"what":"click","x":30,"y":4}}"#,
            "outside the window",
        ),
        (r#"{"act":{"what":"key","name":"F1"}}"#, "not allowed"),
        ("I would click", "no JSON"),
        (
            r#"{"act":{"what":"key","name":"Tab"},"verdict":"confirmed"}"#,
            "neither one action nor a verdict",
        ),
    ] {
        let reason = unasked(&seeing(&[answer]), "Editor").await;
        assert!(reason.contains(part), "{reason}");
    }
    assert_eq!(shared.acts(), []);
    assert!(!shared.is_locked());
}

/// Who forbids a model to see a window means a desktop step too, also with `--yes`.
#[tokio::test]
async fn a_rule_against_looking_at_the_window_stops_the_step() {
    let shared = Shared::new().await;
    let rule = |window| {
        json!({ "permission": [
            { "permission": "desk_look", "pattern": window, "action": "deny" }
        ] })
    };
    let reason = unasked(&with_config(&[SEEN], true, rule("Editor")), "Editor").await;
    assert!(reason.contains("desk_look"), "{reason}");
    assert_eq!(*shared.fake.looks.lock().unwrap(), 0);

    let w = with_config(&[SEEN], true, rule("Mail"));
    let handle = start(&w, json!({ "save": desktop("Editor") }), PromptMode::Ask).await;
    assert_eq!(handle.wait().await, RunEnd::Completed);
}
