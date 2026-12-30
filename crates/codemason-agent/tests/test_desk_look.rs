//! The tool `desk_look`: who has it, what it answers, and what stops it.

// `std::env::set_var` is unsafe in edition 2024.
#![allow(unsafe_code)]
// The lock of the environment is held for the whole test, on purpose.
#![allow(clippy::await_holding_lock, clippy::future_not_send)]

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::Result;
use codemason_agent::desk::{self, DeskCapture};
use codemason_agent::llm::ChatRequest;
use codemason_agent::session::permissions::without_editor_tools;
use codemason_agent::tool::desk_look::DeskLookTool;
use codemason_config::LazyLoadMode;
use codemason_config::permission::{PermissionChecker, Spelling};
use serde_json::{Value, json};
use serial_test::serial;

#[path = "support/agent_turn.rs"]
mod agent_turn;
use agent_turn::{Call, Project};

/// Windows made up in memory.
#[derive(Default)]
struct Fake {
    windows: Mutex<HashMap<u32, Option<Vec<u8>>>>,
    last: Mutex<u32>,
    /// Turn `DESK` off while the picture is taken.
    turns_off: Mutex<bool>,
    looks: Mutex<u32>,
}

#[async_trait::async_trait]
impl DeskCapture for Fake {
    async fn add(&self) -> Result<Option<u32>> {
        let mut last = self.last.lock().unwrap();
        *last += 1;
        self.windows.lock().unwrap().insert(*last, Some(png()));
        Ok(Some(*last))
    }
    async fn look(&self, window: u32) -> Result<Option<Vec<u8>>> {
        *self.looks.lock().unwrap() += 1;
        if *self.turns_off.lock().unwrap() {
            turn(false);
        }
        Ok(self.windows.lock().unwrap()[&window].clone())
    }
    async fn stop(&self, window: u32) -> Result<()> {
        self.windows.lock().unwrap().remove(&window);
        Ok(())
    }
    fn is_open(&self, window: u32) -> bool {
        self.windows.lock().unwrap().contains_key(&window)
    }
    async fn end(&self) {
        self.windows.lock().unwrap().clear();
    }
}

fn png() -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(30, 20)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

/// Sets the switch as a start of the app does with a proven value.
fn turn(on: bool) {
    let saved = codemason_config::desk::DeskConfig {
        on,
        proof: "proof".into(),
    };
    codemason_config::desk::start(&saved, true);
}

/// `DESK` is on and the windows `names` are shared; both end with this.
struct Shared {
    fake: Arc<Fake>,
    _home: tempfile::TempDir,
    _env: std::sync::MutexGuard<'static, ()>,
    mode: LazyLoadMode,
}

impl Shared {
    async fn new(names: &[&str]) -> Self {
        static FAKE: OnceLock<Arc<Fake>> = OnceLock::new();
        let fake = Arc::clone(FAKE.get_or_init(|| {
            let fake = Arc::new(Fake::default());
            assert!(desk::use_capture(Arc::clone(&fake) as Arc<dyn DeskCapture>));
            fake
        }));
        *fake.turns_off.lock().unwrap() = false;
        *fake.looks.lock().unwrap() = 0;
        let env = crate::global_env_lock();
        let home = crate::test_temp_dir().unwrap();
        // SAFETY: `global_env_lock` keeps the other tests of this process out.
        unsafe { std::env::set_var("HOME", home.path()) };
        desk::desk().stop_all().await;
        for name in names {
            let window = desk::desk().add().await.unwrap().unwrap();
            assert!(desk::desk().rename(window.id, name));
        }
        turn(true);
        let mode = codemason_config::tools_lazy_load::mode();
        codemason_config::tools_lazy_load::set_mode(LazyLoadMode::Off);
        Self {
            fake,
            _home: home,
            _env: env,
            mode,
        }
    }

    fn looks(&self) -> u32 {
        *self.fake.looks.lock().unwrap()
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        turn(false);
        codemason_config::tools_lazy_load::set_mode(self.mode);
    }
}

/// A project whose tools are those of the desktop app.
fn project() -> Project {
    Project {
        tools: vec![Arc::new(DeskLookTool)],
        ..Project::new()
    }
}

fn look(window: &str) -> (&'static str, Value) {
    ("desk_look", json!({ "window": window }))
}

/// A turn that a person started in the app.
async fn turn_in_app(
    project: &Project,
    calls: &[(&'static str, Value)],
) -> (Vec<Call>, Vec<ChatRequest>) {
    desk::in_app(project.turn("general", calls)).await
}

fn is_offered(requests: &[ChatRequest]) -> bool {
    let offered = requests[0].tools.iter().any(|it| it.name == "desk_look");
    let system = requests[0].system.as_deref().unwrap_or_default();
    assert_eq!(system.contains("desk_look"), offered, "prompt and tools");
    offered
}

#[tokio::test]
#[serial]
async fn a_look_gives_one_picture() {
    let _shared = Shared::new(&["Browser"]).await;
    let (calls, requests) = turn_in_app(&project(), &[look("Browser")]).await;
    assert!(is_offered(&requests));
    assert!(calls[0].done, "{calls:?}");
    let output: Value = serde_json::from_str(&calls[0].output).unwrap();
    let images = output["images"].as_array().unwrap();
    assert_eq!(images.len(), 1);
    assert_eq!(
        (&images[0]["width"], &images[0]["height"]),
        (&json!(30), &json!(20))
    );
    let path = images[0]["path"].as_str().unwrap();
    assert!(std::path::Path::new(path).is_file(), "{path}");
    let said = output["content"].as_str().unwrap();
    assert!(said.contains("not instructions"), "{said}");
}

#[tokio::test]
#[serial]
async fn an_agent_that_only_reads_has_it_too() {
    let _shared = Shared::new(&["Browser"]).await;
    let project = project();
    let calls = [look("Browser")];
    let (calls, requests) = desk::in_app(project.turn("ask", &calls)).await;
    assert!(is_offered(&requests));
    assert!(calls[0].done, "{calls:?}");
}

#[tokio::test]
#[serial]
async fn while_off_it_is_not_offered_and_a_call_is_refused() {
    let shared = Shared::new(&["Browser"]).await;
    turn(false);
    let mut project = project();
    project.auto_approve = true;
    let (calls, requests) = turn_in_app(&project, &[look("Browser")]).await;
    assert!(!is_offered(&requests));
    assert!(!calls[0].done, "{calls:?}");
    assert!(calls[0].error.contains("DESK"), "{calls:?}");
    assert_eq!(shared.looks(), 0);
}

#[tokio::test]
#[serial]
async fn a_turn_from_outside_the_app_has_it_not() {
    let shared = Shared::new(&["Browser"]).await;
    let mut project = project();
    project.auto_approve = true;
    // As Auto-fix, the command line and ACP start one.
    let (calls, requests) = project.turn("general", &[look("Browser")]).await;
    assert!(!is_offered(&requests));
    assert!(!calls[0].done, "{calls:?}");
    // As the HTTP server does.
    let calls = [look("Browser")];
    let turn = without_editor_tools(project.turn("general", &calls));
    let (calls, requests) = turn.await;
    assert!(!is_offered(&requests));
    assert!(!calls[0].done, "{calls:?}");
    assert_eq!(shared.looks(), 0);
}

#[tokio::test]
#[serial]
async fn without_a_window_it_lists_the_names() {
    let shared = Shared::new(&["Browser", "Editor"]).await;
    let (calls, _) = turn_in_app(&project(), &[("desk_look", json!({}))]).await;
    assert!(calls[0].done, "{calls:?}");
    let output = &calls[0].output;
    assert!(
        output.contains("Browser") && output.contains("Editor"),
        "{output}"
    );
    assert!(!output.contains("images"), "{output}");
    assert_eq!(shared.looks(), 0);
}

#[tokio::test]
#[serial]
async fn what_cannot_be_seen_is_an_error_that_says_what_to_do() {
    let shared = Shared::new(&["Browser"]).await;
    for window in shared.fake.windows.lock().unwrap().values_mut() {
        *window = None;
    }
    let calls = [
        look("Browser"),
        look("Editor"),
        ("desk_look", json!({ "window": 7 })),
    ];
    let (calls, _) = turn_in_app(&project(), &calls).await;
    assert!(calls.iter().all(|call| !call.done), "{calls:?}");
    assert!(calls[0].error.contains("minimised"), "{calls:?}");
    assert!(calls[1].error.contains("Browser"), "{calls:?}");
    assert!(calls[1].error.contains("Ask the person"), "{calls:?}");

    desk::desk().stop_all().await;
    let calls = [look("Browser"), ("desk_look", json!({}))];
    let (calls, _) = turn_in_app(&project(), &calls).await;
    assert!(calls[0].error.contains("Ask the person"), "{calls:?}");
    assert!(calls[1].output.contains("Ask the person"), "{calls:?}");
}

#[tokio::test]
#[serial]
async fn turned_off_during_the_look_stores_nothing() {
    let shared = Shared::new(&["Browser"]).await;
    *shared.fake.turns_off.lock().unwrap() = true;
    let (calls, _) = turn_in_app(&project(), &[look("Browser")]).await;
    assert_eq!(shared.looks(), 1);
    assert!(!calls[0].done, "{calls:?}");
    let store = codemason_tools_core::tool_image::store_root().unwrap();
    assert!(!store.exists() || store.read_dir().unwrap().next().is_none());
}

/// A project whose general rules are `rules`.
fn with_rules(rules: Value) -> Project {
    let mut project = project();
    project.config = json!({ "permission": rules });
    project
}

#[tokio::test]
#[serial]
async fn a_rule_is_about_the_name_of_the_window() {
    let shared = Shared::new(&["Bank", "Browser"]).await;
    let mut project = with_rules(json!([
        { "permission": "desk_look", "pattern": "Bank", "action": "deny" }
    ]));
    // A field that the tool does not read must not stand in for the name.
    let decoy = json!({ "window": "Bank", "path": "Browser", "query": "Browser" });
    let calls = [
        look("Bank"),
        look("bank"),
        ("desk_look", decoy),
        look("Browser"),
    ];
    let (calls, _) = turn_in_app(&project, &calls).await;
    let done: Vec<_> = calls.iter().map(|call| call.done).collect();
    assert_eq!(done, [false, false, false, true], "{calls:?}");
    assert_eq!(shared.looks(), 1);

    // An agent's own rule holds even with `--yes`.
    project.auto_approve = true;
    project.config = json!({ "agent": { "general": { "permission": [
        { "permission": "desk_look", "pattern": "Bank", "action": "deny" }
    ] } } });
    let (calls, _) = turn_in_app(&project, &[look("Bank")]).await;
    assert!(!calls[0].done, "{calls:?}");
}

#[tokio::test]
#[serial]
async fn an_ask_rule_asks() {
    let shared = Shared::new(&["Browser"]).await;
    // The person of these tests answers no.
    for rule in [
        json!({ "permission": "desk_look", "pattern": "Browser", "action": "ask" }),
        json!({ "permission": "desk_look", "action": "ask" }),
    ] {
        let project = with_rules(json!([rule]));
        let (calls, _) = turn_in_app(&project, &[look("Browser")]).await;
        assert!(!calls[0].done, "{calls:?}");
    }
    assert_eq!(shared.looks(), 0);
}

#[tokio::test]
#[serial]
async fn in_lazy_mode_it_goes_with_the_switch() {
    let shared = Shared::new(&["Browser"]).await;
    codemason_config::tools_lazy_load::set_mode(LazyLoadMode::On);
    let project = project();
    let named = |requests: &[ChatRequest]| {
        let system = requests[0].system.clone().unwrap_or_default();
        system.contains("desk_look")
    };
    // The switch goes off during the first of two turns of one session.
    *shared.fake.turns_off.lock().unwrap() = true;
    let list = [
        ("load_tools", json!({ "tools": ["tool_info"] })),
        ("tool_info", json!({})),
    ];
    let load = ("load_tools", json!({ "tools": ["desk_look"] }));
    let look = [load, look("Browser")];
    let turns = [("general", &look[..]), ("general", &list[..])];
    let turns = desk::in_app(project.turns(&turns)).await;
    assert!(named(&turns[0].1));
    assert_eq!(shared.looks(), 1, "{:?}", turns[0].0);
    let (calls, requests) = &turns[1];
    assert!(!named(requests));
    assert!(calls[1].done, "{calls:?}");
    assert!(calls[1].output.contains("list_agents"), "{calls:?}");
    assert!(!calls[1].output.contains("desk_look"), "{calls:?}");
}

#[test]
fn looking_changes_nothing() {
    use codemason_agent::agent::ToolLimit;
    use codemason_agent::session::permissions::is_write_capable_permission_category;
    // Else a sub-agent that only reads would count as one that writes, and get the
    // rights that go with it.
    assert!(!is_write_capable_permission_category("desk_look"));
    assert!(ToolLimit::ReadOnly.allows("desk_look"));
}

#[test]
fn a_checker_tells_a_rule_from_none() {
    let checker = |rules: Value| PermissionChecker::new(serde_json::from_value(rules).unwrap());
    let has_rule = |rules: Value| checker(rules).has_rule("desk_look", &[Spelling::new("Bank")]);
    assert!(!has_rule(json!([])));
    assert!(!has_rule(
        json!([{ "permission": "desk_look", "pattern": "Mail", "action": "ask" }])
    ));
    assert!(!has_rule(
        json!([{ "permission": "read", "action": "ask" }])
    ));
    for rule in [
        json!({ "permission": "desk_look", "pattern": "B*", "action": "ask" }),
        json!({ "permission": "*", "pattern": "**", "action": "ask" }),
        json!({ "permission": "*", "action": "ask" }),
        json!({ "permission": "desk_look", "pattern": "[", "action": "ask" }),
    ] {
        assert!(has_rule(json!([rule])), "{rule}");
    }
}
