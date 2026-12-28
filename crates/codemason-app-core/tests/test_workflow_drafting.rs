//! An agent's draft of a workflow in the app (`app/workflow_drafting.rs`): where it
//! opens, when it waits, and what is refused. The tools are called as an agent calls
//! them, and the app answers them from `handle_event`, without a frame.
#![allow(unsafe_code)]
#![cfg(test)]
// The env lock is held across the async test bodies on purpose.
#![allow(clippy::await_holding_lock)]
// The fixture owns the lock guard, so its futures stay on the test thread.
#![allow(clippy::future_not_send)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use codemason_agent::event::Event;
use codemason_agent::tool::ToolContext;
use codemason_agent::workflow::{Scope, WorkflowFile};
use codemason_app_core::app::{App, CardState, WorkflowCard, WorkflowTabRequest};
use codemason_app_core::workflow_editor::Document;
use codemason_storage::SessionKind;
use codemason_workflow::Workflow;
use serde_json::{Value, json};
use tokio::task::JoinHandle;

#[path = "workflow_support/windows.rs"]
mod windows;
#[path = "workflow_support/mod.rs"]
mod workflow_support;

use windows::{describe, name, named, text, within};
use workflow_support::{Fixture, SESSION, approvals, flow};

/// What a tool returned: its answer, or why it refused.
type Answer = Result<String, String>;

/// The cards of the session `id`, which is open.
fn cards<'a>(app: &'a App, id: &str) -> &'a [WorkflowCard] {
    let mut views = std::iter::once(&app.session).chain(app.background.iter());
    let view = views.find(|view| view.session_id.as_deref() == Some(id));
    &view.expect("an open session").workflow_cards
}

/// The states of the cards of the session `id`, in their order.
fn states(app: &App, id: &str) -> Vec<CardState> {
    cards(app, id).iter().map(|card| card.state).collect()
}

/// The number of the last card of the session `id`.
fn last_number(app: &App, id: &str) -> u64 {
    cards(app, id).last().expect("a card").number
}

fn is_refused(answer: &Answer, why: &str) -> bool {
    answer.as_ref().is_err_and(|e| e.contains(why))
}

/// A draft of `count` approvals.
fn long(name: &str, count: usize) -> Value {
    let ids: Vec<String> = (0..count).map(|n| format!("step-{n}")).collect();
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let mut workflow = approvals(&ids);
    workflow["name"] = name.into();
    workflow
}

impl Fixture {
    /// A fixture whose app offers the tools.
    fn drafting() -> Self {
        let mut fixture = Self::new();
        fixture.app.offer_workflow_drafting();
        fixture
    }

    fn folder(&self) -> PathBuf {
        self.app.cwd_path.clone()
    }

    fn path(&self, name: &str) -> PathBuf {
        let folder = self.temp.path().join(".codemason/workflows");
        folder.join(format!("{name}.json"))
    }

    /// Calls `tool` as the agent of `session`, which works in `folder`.
    fn call(&self, tool: &str, session: &str, folder: &Path, input: Value) -> JoinHandle<Answer> {
        let registry = &self.app.session_processor.tool_registry;
        let tool = registry.get(tool).expect("the tool is registered");
        let ctx = ToolContext {
            session_id: session.to_string(),
            working_dir: folder.to_path_buf(),
            event_bus: Arc::clone(&self.app.event_bus),
            storage: None,
            agent_manager: None,
            active_model: None,
            provider_registry: None,
            team_context: None,
            team_manager: None,
            code_index: None,
            bg_service: None,
            spec_manager: None,
            active_spec_id: None,
            config: None,
            read_timestamps: Arc::default(),
            cached_team_dir: Arc::default(),
            agent_role: codemason_agent::agent::AgentRole::Standard,
            user_input_pending: None,
            permission_checker: None,
            allowed_roots: Vec::new(),
            canonical_cache: Arc::new(codemason_tools_core::CanonicalPathCache::new()),
            tool_registry: Arc::clone(registry),
        };
        tokio::spawn(async move {
            let output = tool.execute(input, &ctx).await;
            output.map(|it| it.content).map_err(|e| format!("{e:#}"))
        })
    }

    fn call_draft(&self, session: &str, folder: &Path, workflow: &Value) -> JoinHandle<Answer> {
        let input = json!({ "name": workflow["name"], "workflow": workflow });
        self.call("workflow_draft", session, folder, input)
    }

    /// The event that a call has sent, which the app has not handled yet.
    async fn desk_event(&mut self) -> Event {
        loop {
            let event = tokio::time::timeout(Duration::from_secs(60), self.events.recv());
            let event = event.await.expect("an event in time").expect("an event");
            if matches!(event, Event::WorkflowDeskCalled { .. }) {
                return event;
            }
        }
    }

    /// Gives the app the published events until `call` has returned.
    async fn answered(&mut self, mut call: JoinHandle<Answer>) -> Answer {
        loop {
            tokio::select! {
                answer = &mut call => return answer.expect("the call ends"),
                event = self.events.recv() => {
                    self.app.handle_event(event.expect("an event")).await;
                }
            }
        }
    }

    async fn draft_from(&mut self, session: &str, folder: &Path, workflow: &Value) -> Answer {
        let call = self.call_draft(session, folder, workflow);
        self.answered(call).await
    }

    /// Hands over `workflow` as the agent of the first session.
    async fn draft(&mut self, workflow: &Value) -> Answer {
        let folder = self.folder();
        self.draft_from(SESSION, &folder, workflow).await
    }

    async fn read(&mut self, session: &str, folder: &Path, input: Value) -> Answer {
        let call = self.call("workflow_read", session, folder, input);
        self.answered(call).await
    }

    /// Opens a workflow in the main tab, and changes it to say "mine".
    async fn fill_tab(&mut self) {
        self.open("busy").await;
        describe(&mut self.app, "mine");
    }
}

#[test]
fn a_draft_is_written_like_a_file_by_hand() {
    let file = WorkflowFile {
        name: "new-flow".to_string(),
        path: PathBuf::from("new-flow.json"),
        scope: Scope::Project,
    };
    let mut workflow = named("new-flow");
    workflow["layout"] = json!({ "accept": [10.0, 20.0] });
    let workflow = Workflow::parse(&workflow.to_string()).expect("a workflow");
    let document = Document::draft(file, &workflow, vec!["general".to_string()]).expect("a draft");
    let written = document.text();
    assert!(written.starts_with("{\n  \"version\": 1,\n  \"name\": \"new-flow\",\n"));
    assert!(written.ends_with("\n}\n"));
    let fields = ["version", "name", "description", "roles", "limits", "steps"];
    let places = fields.map(|field| written.find(&format!("\n  \"{field}\"")).expect(field));
    assert!(places.is_sorted(), "{written}");
    assert!(!written.contains("layout"));
    assert!(document.is_unsaved());
    assert_eq!(document.workflow().steps, workflow.steps);
    assert_eq!(document.issues(), []);
}

#[tokio::test]
async fn a_draft_opens_unsaved_in_an_empty_tab() {
    let mut f = Fixture::drafting();
    let sessions = f.app.storage.list_sessions().expect("sessions").len();
    f.app.append_assistant_text("Here is a draft.");
    let anchor = f.app.session.messages.last().expect("a message").id.clone();

    let answer = f.draft(&named("new-flow")).await.expect("handed over");
    assert!(answer.contains("A person decides"), "{answer}");

    assert_eq!(name(&f.app), Some("new-flow"));
    let editor = &f.app.workflow_editor;
    assert!(editor.document.as_ref().expect("a document").is_unsaved());
    assert!(!editor.raise && !editor.asked_for);
    assert_eq!(f.app.take_workflow_tab_request(), None);
    assert!(!f.path("new-flow").exists());
    assert_eq!(f.app.storage.workflow_runs(1).expect("runs"), []);
    let sessions_after = f.app.storage.list_sessions().expect("sessions").len();
    assert_eq!(sessions_after, sessions);
    assert_eq!(f.app.workflow_windows(), []);
    let [card] = cards(&f.app, SESSION) else {
        panic!("one card");
    };
    assert_eq!(card.state, CardState::DraftOpened);
    assert_eq!(card.name, "new-flow");
    assert_eq!(card.anchor.as_deref(), Some(anchor.as_str()));

    // It is an ordinary new workflow.
    let number = card.number;
    assert!(!f.app.open_workflow_draft(number), "it is open already");
    f.app.show_workflow_card(number);
    f.app.save_workflow();
    f.finish(None).await;
    assert!(f.path("new-flow").exists());
}

#[tokio::test]
async fn showing_the_card_brings_the_draft_to_the_front() {
    const WITH_KEYBOARD: WorkflowTabRequest = WorkflowTabRequest {
        gets_keyboard: true,
    };
    let mut f = Fixture::drafting();
    f.draft(&named("first")).await.expect("handed over");
    let first = last_number(&f.app, SESSION);
    f.app.show_workflow_card(first + 1);
    assert_eq!(f.app.take_workflow_tab_request(), None);
    f.app.show_workflow_card(first);
    assert_eq!(f.app.take_workflow_tab_request(), Some(WITH_KEYBOARD));

    f.draft(&named("second")).await.expect("handed over");
    let second = last_number(&f.app, SESSION);
    f.app.show_workflow_card(second);
    assert_eq!(f.app.take_workflow_tab_request(), None, "it only waits");
    assert!(f.app.open_workflow_draft(second));
    let window = f.app.workflow_windows()[0];
    let request = f.app.take_workflow_window_request();
    assert_eq!(request, Some((window, WITH_KEYBOARD)));
    f.app.show_workflow_card(second);
    let request = f.app.take_workflow_window_request();
    assert_eq!(request, Some((window, WITH_KEYBOARD)));

    // Another file in the place of the draft is not what the card is about.
    f.save(&named("other"));
    f.app.save_workflow();
    f.finish(None).await;
    f.app.edit_workflow("other".to_string());
    f.finish(None).await;
    assert_eq!(name(&f.app), Some("other"));
    f.app.take_workflow_tab_request();
    f.app.show_workflow_card(first);
    assert_eq!(f.app.take_workflow_tab_request(), None);
}

#[tokio::test]
async fn a_draft_leaves_an_open_workflow_alone() {
    let mut f = Fixture::drafting();
    f.fill_tab().await;
    let before = text(&f.app).to_string();
    f.app.take_workflow_tab_request();

    f.draft(&named("new-flow")).await.expect("handed over");

    assert_eq!(text(&f.app), before);
    assert!(f.app.workflow_editor.has_unsaved_changes());
    assert!(f.app.workflow_question().is_none());
    assert_eq!(f.app.take_workflow_tab_request(), None);
    assert_eq!(f.app.workflow_windows(), []);
    assert_eq!(states(&f.app, SESSION), [CardState::DraftWaiting]);
    assert!(!f.path("new-flow").exists());

    let number = last_number(&f.app, SESSION);
    assert!(f.app.discard_workflow_draft(number));
    assert_eq!(states(&f.app, SESSION), [CardState::DraftDiscarded]);
    assert!(!f.app.discard_workflow_draft(number));
    assert!(!f.app.open_workflow_draft(number));
}

/// The person has asked to quit and is looking at that question: nothing comes up
/// that would have to be asked about as well.
#[tokio::test]
async fn a_draft_waits_while_the_app_asks_about_quitting() {
    let mut f = Fixture::drafting();
    f.app.request_quit();
    assert!(f.app.quit_confirm_open);
    f.draft(&named("new-flow")).await.expect("handed over");
    assert_eq!(states(&f.app, SESSION), [CardState::DraftWaiting]);
    assert_eq!(name(&f.app), None);
}

#[tokio::test]
async fn a_draft_of_another_folder_waits() {
    let mut f = Fixture::drafting();
    let other = f.other_folder();
    let theirs = f.select_new_session_in(&other);
    f.app.switch_to_session(SESSION).expect("switch");
    assert!(f.app.main_workflow_is_empty());

    let answer = f.draft_from(&theirs, &other, &named("new-flow")).await;
    answer.expect("handed over");
    assert_eq!(name(&f.app), None);
    assert_eq!(states(&f.app, &theirs), [CardState::DraftWaiting]);
    assert_eq!(cards(&f.app, SESSION), []);

    let number = last_number(&f.app, &theirs);
    assert!(f.app.open_workflow_draft(number));
    assert_eq!(states(&f.app, &theirs), [CardState::DraftOpened]);
    assert_eq!(f.selected(), SESSION, "the selected session stays");
    let [window] = f.app.workflow_windows()[..] else {
        panic!("one window");
    };
    f.finish(Some(window)).await;
    within(&mut f.app, window, |app| {
        assert_eq!(name(app), Some("new-flow"));
        assert_eq!(app.workflow_editor.error, None);
        app.save_workflow();
    });
    f.finish(Some(window)).await;
    let saved = other.join(".codemason/workflows/new-flow.json");
    assert!(saved.exists());
    assert!(!f.path("new-flow").exists());
}

/// A parked session with the folder of the selected one is no other project.
#[tokio::test]
async fn a_draft_of_a_parked_session_with_the_same_folder_opens() {
    let mut f = Fixture::drafting();
    let folder = f.folder();
    f.select_new_session_in(&folder);
    f.draft(&named("new-flow")).await.expect("handed over");
    assert_eq!(name(&f.app), Some("new-flow"));
    assert_eq!(states(&f.app, SESSION), [CardState::DraftOpened]);
}

#[tokio::test]
async fn a_second_draft_takes_the_place_of_the_first() {
    let mut f = Fixture::drafting();
    f.fill_tab().await;
    f.draft(&named("new-flow")).await.expect("handed over");
    let first = last_number(&f.app, SESSION);
    let mut corrected = named("new-flow");
    corrected["description"] = "corrected".into();
    f.draft(&corrected).await.expect("handed over");
    let second = last_number(&f.app, SESSION);
    assert_ne!(first, second);
    let both = [CardState::DraftReplaced, CardState::DraftWaiting];
    assert_eq!(states(&f.app, SESSION), both);

    assert!(!f.app.open_workflow_draft(first));
    assert!(!f.app.discard_workflow_draft(first));
    assert_eq!(f.app.workflow_windows(), []);
    assert_eq!(states(&f.app, SESSION), both);

    // One that is refused leaves the one that waits.
    assert!(is_refused(&f.draft(&named("busy")).await, "already used"));
    assert_eq!(states(&f.app, SESSION), both);

    assert!(f.app.open_workflow_draft(second));
    let window = f.app.workflow_windows()[0];
    let is_corrected = |app: &mut App| text(app).contains("corrected");
    assert!(within(&mut f.app, window, is_corrected));
}

#[tokio::test]
async fn a_name_in_use_is_refused() {
    let mut f = Fixture::drafting();
    let folder = f.folder();
    f.save(&named("on-disk"));
    assert!(is_refused(&f.draft(&named("on-disk")).await, "`on-disk`"));

    // Open, but not saved yet: only the app knows it.
    f.app.new_workflow("in-window".to_string());
    f.finish(None).await;
    let window = f.app.open_workflow_window();
    f.app.new_workflow("in-tab".to_string());
    f.finish(None).await;
    for used in ["in-tab", "in-window"] {
        assert!(!f.path(used).exists());
        let answer = f.draft(&named(used)).await;
        assert!(is_refused(&answer, "already used"), "{answer:?}");
    }
    assert!(f.app.workflow_windows().contains(&window));
    assert_eq!(cards(&f.app, SESSION), []);

    f.draft(&named("waiting")).await.expect("handed over");
    let second = f.select_new_session_in(&folder);
    let answer = f.draft_from(&second, &folder, &named("waiting")).await;
    assert!(is_refused(&answer, "already used"), "{answer:?}");
    assert_eq!(states(&f.app, SESSION), [CardState::DraftWaiting]);
    assert_eq!(cards(&f.app, &second), []);

    // The same name in another project is another file.
    let other = f.other_folder();
    let theirs = f.select_new_session_in(&other);
    let answer = f.draft_from(&theirs, &other, &named("waiting")).await;
    answer.expect("handed over");
}

#[tokio::test]
async fn the_name_is_checked_again_when_the_draft_is_opened() {
    let mut f = Fixture::drafting();
    f.fill_tab().await;
    f.draft(&named("new-flow")).await.expect("handed over");
    let number = last_number(&f.app, SESSION);

    // Open in the app by now: the draft goes on waiting.
    f.app.open_workflow_window();
    f.app.new_workflow("new-flow".to_string());
    f.finish(None).await;
    let windows = f.app.workflow_windows();
    assert!(!f.app.open_workflow_draft(number));
    assert!(f.app.status.contains("`new-flow`"), "{}", f.app.status);
    assert_eq!(states(&f.app, SESSION), [CardState::DraftWaiting]);
    assert_eq!(f.app.workflow_windows(), windows);
    f.app.close_workflow_editor();
    f.app
        .answer_workflow_question(codemason_app_core::app::workflow_editor::Answer::Discard);
    assert_eq!(name(&f.app), None);

    // On disk by now: the person is told, and saving would ask.
    f.save(&named("new-flow"));
    let on_disk = std::fs::read_to_string(f.path("new-flow")).expect("the file");
    assert!(f.app.open_workflow_draft(number));
    let window = *f.app.workflow_windows().last().expect("a window");
    f.settle().await;
    within(&mut f.app, window, |app| {
        let error = app.workflow_editor.error.clone().unwrap_or_default();
        assert!(error.contains("already exists"), "{error}");
        app.save_workflow();
    });
    f.finish(Some(window)).await;
    within(&mut f.app, window, |app| {
        assert!(
            app.workflow_question().is_some(),
            "it asks before it writes"
        );
    });
    let now = std::fs::read_to_string(f.path("new-flow")).expect("the file");
    assert_eq!(now, on_disk);
}

#[tokio::test]
async fn a_draft_with_an_error_is_not_shown() {
    let mut f = Fixture::drafting();
    let mut broken = named("new-flow");
    broken["links"] = json!([{ "from": "accept", "on": "approved", "to": "nowhere" }]);
    let answer = f.draft(&broken).await;
    assert!(is_refused(&answer, "nowhere"), "{answer:?}");

    let mut stranger = named("new-flow");
    stranger["roles"] = json!({ "builder": { "agent": "nobody-knows" } });
    let answer = f.draft(&stranger).await;
    assert!(is_refused(&answer, "nobody-knows"), "{answer:?}");
    assert_eq!(name(&f.app), None);
    assert_eq!(cards(&f.app, SESSION), []);

    let step = json!({ "type": "approval", "message": "" });
    let mut unclear = flow(json!({ "accept": step }), json!([]));
    unclear["name"] = "new-flow".into();
    let answer = f.draft(&unclear).await.expect("a warning is no obstacle");
    assert!(answer.contains("Warnings:"), "{answer}");
    assert!(answer.contains("is empty"), "{answer}");
    assert_eq!(name(&f.app), Some("new-flow"));
}

#[tokio::test]
async fn too_many_steps_or_bytes() {
    const LIMIT: usize = 256 * 1024;
    let mut f = Fixture::drafting();
    f.fill_tab().await;
    let answer = f.draft(&long("steps", 51)).await;
    assert!(is_refused(&answer, "too large"), "{answer:?}");

    // Small enough as it arrives, and one byte too large as the editor writes it.
    let sized = |bytes: usize| {
        let mut workflow = named("bytes");
        workflow["description"] = "x".repeat(bytes).into();
        workflow
    };
    let parsed = Workflow::parse(&sized(1).to_string()).expect("a workflow");
    let written = serde_json::to_string_pretty(&parsed).expect("text") + "\n";
    let fits = LIMIT - written.len() + 1;
    assert!(sized(fits + 1).to_string().len() <= LIMIT);
    let answer = f.draft(&sized(fits + 1)).await;
    assert!(is_refused(&answer, "too large"), "{answer:?}");
    assert_eq!(cards(&f.app, SESSION), []);

    f.draft(&long("steps", 50)).await.expect("50 steps fit");
    f.draft(&sized(fits)).await.expect("256 KiB fit");
}

#[tokio::test]
async fn reading_sees_unsaved_text() {
    let mut f = Fixture::drafting();
    let folder = f.folder();
    let other = f.other_folder();
    f.select_new_session_in(&other);
    f.app.edit_workflow("theirs".to_string());
    f.finish(None).await;
    f.app.open_workflow_window();
    f.app.switch_to_session(SESSION).expect("switch");
    f.fill_tab().await;
    f.app.open_workflow_window();
    // A new one is where a save would put it.
    f.app.new_workflow("unsaved".to_string());
    f.finish(None).await;
    f.draft(&named("waiting")).await.expect("handed over");

    let list = f.read(SESSION, &folder, json!({})).await.expect("a list");
    assert!(list.contains("`busy`: open, unsaved changes"), "{list}");
    assert!(list.contains("`unsaved`: open"), "{list}");
    assert!(list.contains("`waiting`: your draft"), "{list}");
    assert!(!list.contains("theirs"), "{list}");

    let input = json!({ "name": "busy" });
    let read = f.read(SESSION, &folder, input).await.expect("the text");
    assert!(read.contains("mine"), "{read}");
    let input = json!({ "name": "theirs" });
    let answer = f.read(SESSION, &folder, input).await;
    assert!(is_refused(&answer, "not open"), "{answer:?}");

    let input = json!({ "format": true });
    let format = f.read(SESSION, &folder, input).await.expect("the format");
    assert!(format.contains("\ngeneral\n"), "{format}");

    // Another session does not see the draft of this one.
    let second = f.select_new_session_in(&folder);
    let list = f.read(&second, &folder, json!({})).await.expect("a list");
    assert!(!list.contains("waiting"), "{list}");
}

#[tokio::test]
async fn a_late_request_does_nothing() {
    let mut f = Fixture::drafting();
    let folder = f.folder();
    let call = f.call_draft(SESSION, &folder, &named("new-flow"));
    let event = f.desk_event().await;
    // The turn was stopped before the app came to it.
    call.abort();
    assert!(call.await.expect_err("aborted").is_cancelled());

    f.app.handle_event(event).await;
    assert_eq!(name(&f.app), None);
    assert_eq!(cards(&f.app, SESSION), []);

    // Nor does it stand in the way of the next one.
    f.draft(&named("new-flow")).await.expect("handed over");
    assert_eq!(states(&f.app, SESSION), [CardState::DraftOpened]);
}

#[tokio::test]
async fn the_editor_does_not_answer() {
    let mut f = Fixture::drafting();
    let folder = f.folder();
    let call = f.call_draft(SESSION, &folder, &named("new-flow"));
    let event = f.desk_event().await;
    tokio::time::pause();
    let before = tokio::time::Instant::now();
    let answer = call.await.expect("the call ends");
    let waited = before.elapsed();
    tokio::time::resume();
    assert!(is_refused(&answer, "did not answer"), "{answer:?}");
    assert!(waited > Duration::from_secs(9), "{waited:?}");
    assert!(waited < Duration::from_secs(11), "{waited:?}");

    f.app.handle_event(event).await;
    assert_eq!(name(&f.app), None);
    assert_eq!(cards(&f.app, SESSION), []);
}

#[tokio::test]
async fn a_closed_or_child_session_is_refused() {
    let mut f = Fixture::drafting();
    let folder = f.folder();
    let directory = folder.display().to_string();
    let storage = Arc::clone(&f.app.storage);
    storage.create_session("closed", &directory).expect("row");
    let child =
        storage.create_session_with("child", &directory, Some(SESSION), SessionKind::Subagent);
    child.expect("row");
    // A person looks at the sub-agent, so that it has a view.
    f.app.switch_to_session("child").expect("switch");
    for session in ["closed", "child", "never-stored"] {
        let answer = f.draft_from(session, &folder, &named("new-flow")).await;
        assert!(
            is_refused(&answer, "not available"),
            "{session}: {answer:?}"
        );
        let answer = f.read(session, &folder, json!({})).await;
        assert!(
            is_refused(&answer, "not available"),
            "{session}: {answer:?}"
        );
    }
    assert_eq!(name(&f.app), None);
    // The parent is parked, and that is open enough.
    f.draft(&named("new-flow")).await.expect("handed over");
}

#[tokio::test]
async fn deleting_the_session_drops_its_draft() {
    let mut f = Fixture::drafting();
    let folder = f.folder();
    f.open("busy").await;
    let second = f.select_new_session_in(&folder);
    let answer = f.draft_from(&second, &folder, &named("new-flow")).await;
    answer.expect("handed over");
    let number = last_number(&f.app, &second);

    // Quitting does not ask about it.
    f.app.request_quit();
    assert!(f.app.quit_confirm_open);
    assert!(f.app.quit_workflows().is_none());
    f.app.quit_confirm_cancel();

    f.app.request_delete_session(&second).expect("confirmation");
    f.app.row_action_confirm_accept();
    assert!(f.app.storage.get_session(&second).expect("read").is_none());
    assert!(!f.app.open_workflow_draft(number));
    // Its name is free again.
    f.draft(&named("new-flow")).await.expect("handed over");
}

/// The draft is lost only on quitting and with its session, so its card is there
/// again when the session is.
#[tokio::test]
async fn a_draft_outlasts_the_view_of_its_session() {
    let mut f = Fixture::drafting();
    let folder = f.folder();
    f.open("busy").await;
    let second = f.select_new_session_in(&folder);
    let answer = f.draft_from(&second, &folder, &named("new-flow")).await;
    answer.expect("handed over");
    let number = last_number(&f.app, &second);
    f.app.close_focused_session().expect("close");
    assert!(!f.app.open_workflow_draft(number), "it has no session now");

    f.app.switch_to_session(&second).expect("open again");
    assert_eq!(states(&f.app, &second), [CardState::DraftWaiting]);
    assert_eq!(last_number(&f.app, &second), number);

    // Clearing the history leaves what still waits.
    let reset = Event::SessionHistoryReset {
        session_id: second.clone(),
    };
    f.app.handle_event(reset).await;
    assert_eq!(states(&f.app, &second), [CardState::DraftWaiting]);
    assert!(f.app.open_workflow_draft(number));
    let reset = Event::SessionHistoryReset {
        session_id: second.clone(),
    };
    f.app.handle_event(reset).await;
    assert_eq!(cards(&f.app, &second), []);
}
