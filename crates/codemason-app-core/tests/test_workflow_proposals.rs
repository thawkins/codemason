//! An agent's changes to an open workflow in the app (`app/workflow_drafting.rs`):
//! what is handed over, what accepting and refusing do, how a proposal ends, and how
//! the agent hears of it. The tools are called as an agent calls them.
#![allow(unsafe_code)]
#![cfg(test)]
// The env lock is held across the async test bodies on purpose.
#![allow(clippy::await_holding_lock)]
// The fixture owns the lock guard, so its futures stay on the test thread.
#![allow(clippy::future_not_send)]

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use codemason_agent::event::{Event, FinishReason};
use codemason_agent::message::{ImageData, Message, MessagePart, Role};
use codemason_agent::session::prompt_builders::append_language_reminder;
use codemason_agent::task::{AgentManager, ReportStatus, TaskEntry, TaskStatus};
use codemason_agent::workflow::desk::{drop_notes, note, revision};
use codemason_app_core::app::workflow_editor::{Answer as Choice, Question};
use codemason_app_core::app::{
    self, App, CardState, ConfiguredProvider, MessageOrigin, ProviderSource, QueuedInput,
    WorkflowTabRequest,
};
use codemason_app_core::workflow_editor::{Document, Named, ProposalView, Selection, Unfinished};
use codemason_llm::llm::{
    ChatContent, ChatMessage, ChatRequest, ContentPart, LlmClient, StreamEvent,
};
use codemason_llm::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_llm::providers::router_client::RouterClient;
use codemason_llm::providers::router_config::{RouterConfig, Tier, TierConfig, TierEntry};
use codemason_storage::SessionKind;
use codemason_workflow::{Edit, Link, Mark, Workflow, apply};
use serde_json::{Value, json};
use tokio::task::JoinHandle;

use crate::term_events::{CrosstermAppExt, KeyCode, KeyEvent, KeyModifiers};

#[path = "workflow_support/drafting.rs"]
mod drafting;
#[path = "workflow_support/windows.rs"]
mod windows;
#[path = "workflow_support/mod.rs"]
mod workflow_support;

use drafting::{Answer, cards, is_refused, last_number, states};
use windows::{describe, name, named, text, within};
use workflow_support::{Fixture, SESSION, flow};

/// `build`, then `test`, then the approval `accept`.
fn job() -> Value {
    flow(
        json!({
            "build": { "type": "command", "run": "make" },
            "test": { "type": "command", "run": "make test" },
            "accept": { "type": "approval", "message": "Output: {{steps.test.output}}" },
        }),
        json!([
            { "from": "build", "on": "done", "to": "test" },
            { "from": "test", "on": "done", "to": "accept" },
        ]),
    )
}

/// Two changes: the description, and the command of `test`.
fn two_changes() -> Value {
    json!([
        { "op": "set_description", "text": "faster" },
        { "op": "set_step", "id": "test", "step": { "type": "command", "run": "make check" } },
    ])
}

fn set_command(id: &str, run: &str) -> Edit {
    let step = json!({ "type": "command", "run": run });
    Edit::SetStep {
        id: id.to_string(),
        step: serde_json::from_value(step).expect("a step"),
    }
}

fn edit(app: &mut App, edit: &Edit) {
    assert!(app.change_workflow(|document| document.edit(edit, None)));
}

fn document(app: &App) -> &Document {
    let document = app.workflow_editor.document.as_ref();
    document.expect("a document")
}

fn proposal(app: &App) -> &ProposalView {
    document(app).proposal().expect("a proposal")
}

fn error(app: &App) -> &str {
    proposal(app).error.as_deref().unwrap_or_default()
}

/// The texts of the user messages that the session `id` has in storage: each with
/// its text parts, what was typed first.
fn stored(app: &App, id: &str) -> Vec<Vec<String>> {
    let messages = app.storage.get_messages(id).expect("messages");
    let typed = messages.iter().filter(|it| it.role == Role::User);
    typed.map(text_parts).collect()
}

fn text_parts(message: &Message) -> Vec<String> {
    let texts = message.parts.iter().filter_map(|part| match part {
        MessagePart::Text { text } => Some(text.clone()),
        MessagePart::ToolCall { .. } | MessagePart::Reasoning { .. } | MessagePart::Image(_) => {
            None
        }
    });
    texts.collect()
}

/// What the transcript shows as typed.
fn bubbles(app: &App) -> Vec<String> {
    let messages = app.session.messages.iter();
    let typed = messages.filter(|it| it.role == Role::User);
    typed.map(Message::text_content).collect()
}

fn told(what: &str) -> String {
    format!("\n<workflow-editor>{what}</workflow-editor>")
}

impl Fixture {
    /// A fixture with `workflow`, which is named `flow`, open in the main tab.
    /// Boxed, because the `App` in it is large (`clippy::large_futures`).
    async fn with_open(workflow: &Value) -> Box<Self> {
        let mut f = Box::new(Self::drafting());
        // No turn of these tests may reach a real provider.
        f.app.session.selected_model = Some("unregistered-test/none".to_string());
        f.save(workflow);
        f.app.edit_workflow("flow".to_string());
        f.finish(None).await;
        assert_eq!(name(&f.app), Some("flow"));
        f
    }

    fn call_propose(&self, session: &str, folder: &Path, changes: &Value) -> JoinHandle<Answer> {
        let read = revision(text(&self.app));
        let input = json!({ "name": "flow", "revision": read, "changes": changes });
        self.call("workflow_propose", session, folder, input)
    }

    async fn propose_from(&mut self, session: &str, changes: &Value) -> Answer {
        let folder = self.folder();
        let call = self.call_propose(session, &folder, changes);
        self.answered(call).await
    }

    /// Proposes `changes` as the agent of the first session, and returns the number.
    async fn propose(&mut self, changes: &Value) -> u64 {
        self.propose_from(SESSION, changes).await.expect("proposed");
        proposal(&self.app).number
    }

    /// Ends the turn of the selected session, which sends what is queued there.
    async fn end_turn(&mut self) {
        let ended = Event::MessageEnd {
            session_id: self.selected(),
            message_id: "any".to_string(),
            reason: FinishReason::Stop,
        };
        self.app.handle_event(ended).await;
    }

    /// Sends `message` from the queue of the selected session.
    async fn send_queued(&mut self, message: &str, origin: MessageOrigin) {
        self.app.session.selected_model = Some("unregistered-test/none".to_string());
        self.app.session.input_queue.push_back(QueuedInput {
            text: message.to_string(),
            image_paths: Vec::new(),
            origin,
        });
        self.end_turn().await;
        self.until_stored(message).await;
    }

    /// Types `message` in the selected session, and presses Enter.
    async fn send_typed(&mut self, message: &str) {
        self.end_turn().await;
        self.app.configured_provider = Some(ConfiguredProvider {
            id: "unregistered-test".to_string(),
            name: "None".to_string(),
            source: ProviderSource::AutoDiscovered,
        });
        self.app.session.input = message.to_string();
        self.app.session.input_cursor = self.app.input_len_chars();
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        self.app.handle_key_event(enter).await;
        self.until_stored(message).await;
    }

    async fn until_stored(&self, message: &str) {
        let id = self.selected();
        for _ in 0..2000 {
            let stored = stored(&self.app, &id);
            let mut last = stored.last().into_iter().flatten();
            if last.any(|text| text == message) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("never stored: {message}");
    }

    fn file(&self) -> String {
        std::fs::read_to_string(self.path("flow")).expect("the file")
    }
}

#[tokio::test]
async fn a_proposal_waits_and_changes_nothing() {
    let mut f = Fixture::with_open(&job()).await;
    let before = text(&f.app).to_string();
    f.app.take_workflow_tab_request();
    f.app
        .storage
        .update_session(SESSION, "The parser")
        .expect("title");

    let answer = f.propose_from(SESSION, &two_changes()).await;
    let answer = answer.expect("proposed");
    assert!(answer.contains("A person decides"), "{answer}");

    assert_eq!(text(&f.app), before);
    assert!(!f.app.workflow_editor.has_unsaved_changes());
    assert_eq!(f.app.take_workflow_tab_request(), None);
    let view = proposal(&f.app);
    assert_eq!(view.from, "The parser");
    assert_eq!(view.proposal.items().len(), 2);
    let changed = BTreeMap::from([("test".to_string(), Mark::Changed)]);
    assert_eq!(view.preview.steps, changed);
    assert_eq!(view.graph.positions.len(), 3);
    assert!(!view.is_on_canvas);
    assert_eq!(view.error, None);
    let [card] = cards(&f.app, SESSION) else {
        panic!("one card");
    };
    assert_eq!(
        (card.number, card.state, card.name.as_str()),
        (view.number, CardState::Proposed, "flow")
    );

    let folder = f.folder();
    let input = json!({});
    let list = f.read(SESSION, &folder, input).await.expect("a list");
    assert!(
        list.contains("last proposal waits for the person"),
        "{list}"
    );

    // Its card leads to it.
    let number = last_number(&f.app, SESSION);
    f.app.show_workflow_card(number);
    let request = WorkflowTabRequest {
        gets_keyboard: true,
    };
    assert_eq!(f.app.take_workflow_tab_request(), Some(request));
}

#[tokio::test]
async fn accepting_is_one_undo_step() {
    let mut f = Fixture::with_open(&job()).await;
    let on_disk = f.file();
    describe(&mut f.app, "mine");
    let before = text(&f.app).to_string();
    let changes = json!([
        { "op": "set_step", "id": "test", "step": { "type": "command", "run": "make check" } },
        { "op": "rename_step", "from": "test", "to": "check" },
        { "op": "delete_link", "from": "build", "on": "done", "to": "check" },
    ]);
    let number = f.propose(&changes).await;
    let rename = Edit::RenameStep {
        from: "test".to_string(),
        to: "check".to_string(),
    };
    let link = json!({ "from": "build", "on": "done", "to": "check" });
    let unlink = Edit::DeleteLink(serde_json::from_value(link).expect("a link"));
    let mut by_hand = before.clone();
    for edit in [set_command("test", "make check"), rename, unlink] {
        by_hand = apply(&by_hand, &edit).expect("an edit").text;
    }

    assert_eq!(f.app.workflow_proposal_can_be_accepted(), Ok(()));
    assert!(f.app.accept_workflow_proposal(number));
    assert_eq!(text(&f.app), by_hand);
    assert_eq!(f.file(), on_disk);
    assert!(document(&f.app).proposal().is_none());
    assert_eq!(states(&f.app, SESSION), [CardState::Accepted]);
    assert!(!f.app.accept_workflow_proposal(number), "it is over");

    assert!(f.app.change_workflow(|document| {
        assert!(document.undo());
        Ok(())
    }));
    assert_eq!(text(&f.app), before);
    f.settle().await;
    assert_eq!(states(&f.app, SESSION), [CardState::Accepted]);
    let folder = f.folder();
    let list = f.read(SESSION, &folder, json!({})).await.expect("a list");
    assert!(list.contains("last proposal accepted"), "{list}");
}

/// A new step gets a position only if the file has some, and a free one.
#[tokio::test]
async fn a_new_step_gets_a_free_place() {
    let changes = json!([
        { "op": "add_step", "id": "one", "step": { "type": "command", "run": "a" } },
        { "op": "add_step", "id": "two", "step": { "type": "command", "run": "b" } },
    ]);
    let mut f = Fixture::with_open(&job()).await;
    let number = f.propose(&changes).await;
    assert!(f.app.accept_workflow_proposal(number));
    assert!(document(&f.app).workflow().layout.is_empty());
    drop(f);

    let mut placed = job();
    placed["layout"] = json!({ "build": [0.0, 0.0], "test": [240.0, 0.0], "accept": [480.0, 0.0] });
    let mut f = Fixture::with_open(&placed).await;
    let number = f.propose(&changes).await;
    let preview = proposal(&f.app).preview.workflow.layout.clone();
    assert!(f.app.accept_workflow_proposal(number));
    let layout = &document(&f.app).workflow().layout;
    assert_eq!(layout["one"], [0.0, 120.0]);
    assert_eq!(layout["two"], [0.0, 240.0]);
    assert_eq!(*layout, preview, "it was shown where it is");
}

#[tokio::test]
async fn refusing_changes_nothing() {
    let mut f = Fixture::with_open(&job()).await;
    let before = text(&f.app).to_string();
    let number = f.propose(&two_changes()).await;
    assert!(!f.app.refuse_workflow_proposal(number + 1));
    assert_eq!(states(&f.app, SESSION), [CardState::Proposed]);
    assert!(f.app.refuse_workflow_proposal(number));
    assert_eq!(text(&f.app), before);
    assert!(!document(&f.app).can_undo());
    assert!(document(&f.app).proposal().is_none());
    assert_eq!(states(&f.app, SESSION), [CardState::Refused]);
    assert!(!f.app.accept_workflow_proposal(number));
    assert!(!f.app.refuse_workflow_proposal(number));
}

#[tokio::test]
async fn an_edit_meanwhile_is_kept() {
    let mut f = Fixture::with_open(&job()).await;
    let number = f.propose(&two_changes()).await;
    edit(&mut f.app, &set_command("build", "make mine"));
    assert!(f.app.accept_workflow_proposal(number));
    for kept in ["make mine", "faster", "make check"] {
        assert!(text(&f.app).contains(kept), "{kept}");
    }

    // The same field as the second change.
    let changes = json!([
        { "op": "set_description", "text": "slower" },
        { "op": "set_step", "id": "test", "step": { "type": "command", "run": "theirs" } },
    ]);
    let number = f.propose(&changes).await;
    edit(&mut f.app, &set_command("test", "make mine too"));
    let mine = text(&f.app).to_string();
    assert!(!f.app.accept_workflow_proposal(number));
    assert!(error(&f.app).contains("change 2 "), "{}", error(&f.app));
    assert_eq!(text(&f.app), mine);
    assert_eq!(states(&f.app, SESSION).last(), Some(&CardState::Proposed));

    // Its one undo step is that of the edit.
    assert!(f.app.change_workflow(|document| {
        assert!(document.undo());
        Ok(())
    }));
    assert!(text(&f.app).contains("make check"));
    assert_eq!(proposal(&f.app).error, None, "that was about another text");
    assert!(f.app.accept_workflow_proposal(number));
    assert!(text(&f.app).contains("theirs"));
}

#[tokio::test]
async fn not_during_a_dry_run_a_question_or_an_unfinished_field() {
    let mut f = Fixture::with_open(&job()).await;
    let reason = |app: &App| {
        let can = app.workflow_proposal_can_be_accepted();
        can.expect_err("it cannot be accepted")
    };
    assert!(reason(&f.app).contains("No changes"));
    let number = f.propose(&two_changes()).await;
    let before = text(&f.app).to_string();

    f.app.start_workflow_dry_run();
    assert!(document(&f.app).dry_run().is_some());
    assert!(reason(&f.app).contains("dry run"));
    assert!(!f.app.accept_workflow_proposal(number));
    assert!(document(&f.app).dry_run().is_some());
    f.app.close_workflow_dry_run();

    f.app.run_edited_workflow();
    f.finish(None).await;
    let question = f.app.workflow_question().map(|asked| asked.question);
    assert!(matches!(question, Some(Question::Start { .. })));
    assert!(reason(&f.app).contains("question"));
    assert!(!f.app.accept_workflow_proposal(number));
    f.app.answer_workflow_question(Choice::Cancel);

    let field = Named::Step("build".to_string()).field();
    let unfinished = Unfinished {
        text: "x".to_string(),
        why: "it is not a number".to_string(),
    };
    assert!(f.app.change_workflow(|document| {
        document.set_unfinished(&field, Some(unfinished.clone()));
        Ok(())
    }));
    assert!(reason(&f.app).contains("it is not a number"));
    assert!(!f.app.accept_workflow_proposal(number));
    assert_eq!(document(&f.app).unfinished_in(&field), Some(&unfinished));
    assert_eq!(text(&f.app), before);

    assert!(f.app.change_workflow(|document| {
        document.set_unfinished(&field, None);
        Ok(())
    }));
    assert!(f.app.accept_workflow_proposal(number));
}

#[tokio::test]
async fn a_typed_name_is_used_first() {
    let mut f = Fixture::with_open(&job()).await;
    let type_name = |app: &mut App, from: &str, to: &str| {
        let (named, to) = (Named::Step(from.to_string()), to.to_string());
        assert!(app.change_workflow(|document| {
            document.type_name(named, to);
            Ok(())
        }));
    };
    let number = f.propose(&two_changes()).await;
    let before = text(&f.app).to_string();

    // A name that cannot be used, and one of the step that is changed: it stays typed.
    for (from, to, why) in [("build", "accept", "typed"), ("test", "check", "change 2 ")] {
        type_name(&mut f.app, from, to);
        assert!(!f.app.accept_workflow_proposal(number));
        assert!(error(&f.app).contains(why), "{}", error(&f.app));
        assert_eq!(text(&f.app), before);
        let typed = document(&f.app).typed_name();
        assert_eq!(typed, Some((&Named::Step(from.to_string()), to)));
        type_name(&mut f.app, from, from);
    }

    let build = Selection::Step("build".to_string());
    assert!(f.app.change_workflow(|document| {
        document.select(build);
        Ok(())
    }));
    type_name(&mut f.app, "build", "compile");
    assert!(f.app.accept_workflow_proposal(number));
    let compile = Selection::Step("compile".to_string());
    assert_eq!(*document(&f.app).selection(), compile);
    let steps = &document(&f.app).workflow().steps;
    assert!(steps.contains_key("compile"));
    assert!(text(&f.app).contains("make check"));
    assert_eq!(document(&f.app).typed_name(), None);

    // Undoing the changes keeps the name, which the person typed.
    assert!(f.app.change_workflow(|document| {
        assert!(document.undo());
        Ok(())
    }));
    assert!(!text(&f.app).contains("make check"));
    let steps = &document(&f.app).workflow().steps;
    assert!(steps.contains_key("compile"));
}

#[tokio::test]
async fn an_outdated_revision_is_refused() {
    let mut f = Fixture::with_open(&job()).await;
    let folder = f.folder();
    let call = f.call_propose(SESSION, &folder, &two_changes());
    describe(&mut f.app, "mine");
    let answer = f.answered(call).await;
    assert!(
        is_refused(&answer, "edited after you read it"),
        "{answer:?}"
    );

    // Now between the check and the adoption.
    let call = f.call_propose(SESSION, &folder, &two_changes());
    let looks = f.desk_event().await;
    f.app.handle_event(looks).await;
    let hands_over = f.desk_event().await;
    describe(&mut f.app, "mine again");
    f.app.handle_event(hands_over).await;
    let answer = call.await.expect("the call ends");
    assert!(
        is_refused(&answer, "edited after you read it"),
        "{answer:?}"
    );
    assert!(document(&f.app).proposal().is_none());
    assert_eq!(cards(&f.app, SESSION), []);

    // The same when it was closed.
    let call = f.call_propose(SESSION, &folder, &two_changes());
    let looks = f.desk_event().await;
    f.app.handle_event(looks).await;
    let hands_over = f.desk_event().await;
    f.app.close_workflow_editor();
    f.app.answer_workflow_question(Choice::Discard);
    f.app.handle_event(hands_over).await;
    let answer = call.await.expect("the call ends");
    assert!(is_refused(&answer, "not open"), "{answer:?}");
}

#[tokio::test]
async fn a_new_error_refuses_it() {
    let mut f = Fixture::with_open(&job()).await;
    let nobody = json!([{ "op": "set_role", "name": "b", "role": { "agent": "nobody-knows" } }]);
    let answer = f.propose_from(SESSION, &nobody).await;
    assert!(is_refused(&answer, "nobody-knows"), "{answer:?}");
    // `accept` reads the output of `test`.
    let deletes = json!([{ "op": "delete_step", "id": "test" }]);
    let answer = f.propose_from(SESSION, &deletes).await;
    assert!(is_refused(&answer, "unknown step `test`"), "{answer:?}");
    let missing = json!([{ "op": "delete_step", "id": "nowhere" }]);
    let answer = f.propose_from(SESSION, &missing).await;
    assert!(is_refused(&answer, "change 1 cannot be made"), "{answer:?}");
    assert!(document(&f.app).proposal().is_none());

    let silent = json!({ "type": "approval", "message": "" });
    let warns = json!([{ "op": "add_step", "id": "ask", "step": silent }]);
    let answer = f.propose_from(SESSION, &warns).await.expect("a warning");
    assert!(answer.contains("message is empty"), "{answer}");
}

/// The person's edit and the changes are each fine, and together they are not.
#[tokio::test]
async fn a_new_error_together_with_an_edit_is_not_accepted() {
    let mut f = Fixture::with_open(&job()).await;
    let back = json!([{ "op": "add_link", "from": "test", "on": "failed", "to": "build" }]);
    let answer = f.propose_from(SESSION, &back).await;
    assert!(is_refused(&answer, "cycle"), "{answer:?}");

    let link = |from: &str, on: &str, to: &str| {
        let link = json!({ "from": from, "on": on, "to": to });
        serde_json::from_value(link).expect("a link")
    };
    edit(&mut f.app, &Edit::DeleteLink(link("build", "done", "test")));
    let number = f.propose(&back).await;
    edit(&mut f.app, &Edit::AddLink(link("build", "done", "test")));
    let mine = text(&f.app).to_string();
    assert!(!f.app.accept_workflow_proposal(number));
    assert!(error(&f.app).contains("cycle"), "{}", error(&f.app));
    assert_eq!(text(&f.app), mine);
}

/// Also not the name that is being typed, which the changes would come after.
#[tokio::test]
async fn a_failed_accept_changes_nothing() {
    let mut f = Fixture::with_open(&job()).await;
    let link: Link = serde_json::from_value(json!({ "from": "build", "on": "done", "to": "test" }))
        .expect("a link");
    edit(&mut f.app, &Edit::DeleteLink(link.clone()));
    let back = json!([{ "op": "add_link", "from": "test", "on": "failed", "to": "build" }]);
    let number = f.propose(&back).await;
    edit(&mut f.app, &Edit::AddLink(link));
    let named = Named::Step("accept".to_string());
    assert!(f.app.change_workflow(|document| {
        document.select(Selection::Step("accept".to_string()));
        document.type_name(named.clone(), "ask".to_string());
        Ok(())
    }));
    let mine = text(&f.app).to_string();

    assert!(!f.app.accept_workflow_proposal(number));
    assert!(error(&f.app).contains("cycle"), "{}", error(&f.app));
    let document = document(&f.app);
    assert_eq!(document.text(), mine);
    assert_eq!(document.typed_name(), Some((&named, "ask")));
    let accept = Selection::Step("accept".to_string());
    assert_eq!(*document.selection(), accept);

    // One undo is for the name, and the next one for the link, as before.
    for (undone, has_link) in [("the name", true), ("the link", false)] {
        assert!(f.app.change_workflow(|document| {
            assert!(document.undo(), "{undone}");
            Ok(())
        }));
        let links = &self::document(&f.app).workflow().links;
        assert_eq!(links.len() == 2, has_link, "{undone}");
    }
}

/// What the person broke meanwhile is theirs, also under the name that the changes, or
/// the person, give a step that the error is about.
#[tokio::test]
async fn an_error_of_the_person_does_not_refuse_it() {
    let link = |from: &str, to: &str| json!({ "from": from, "on": "done", "to": to });
    let step = |run: &str| json!({ "type": "command", "run": run });
    let steps = json!({ "build": step("a"), "test": step("b"), "check": step("c") });
    let links = json!([link("check", "build"), link("build", "test")]);
    let mut f = Fixture::with_open(&flow(steps, links)).await;
    let messages = |app: &App| -> Vec<String> {
        let issues = document(app).issues().iter();
        issues.map(|it| it.message.clone()).collect()
    };
    let renames = json!([{ "op": "rename_step", "from": "build", "to": "compile" }]);
    let number = f.propose(&renames).await;
    let closes = serde_json::from_value(link("test", "check")).expect("a link");
    edit(&mut f.app, &Edit::AddLink(closes));
    let cycle = |members: &str| vec![format!("links form a cycle through steps: {members}")];
    assert_eq!(messages(&f.app), cycle("build, check, test"));
    assert!(f.app.accept_workflow_proposal(number), "{}", error(&f.app));
    assert_eq!(messages(&f.app), cycle("check, compile, test"));

    let describes = json!([{ "op": "set_description", "text": "faster" }]);
    let number = f.propose(&describes).await;
    let named = Named::Step("compile".to_string());
    assert!(f.app.change_workflow(|document| {
        document.type_name(named, "make".to_string());
        Ok(())
    }));
    assert!(f.app.accept_workflow_proposal(number), "{}", error(&f.app));
    assert_eq!(messages(&f.app), cycle("check, make, test"));
}

#[tokio::test]
async fn an_old_error_does_not_refuse_it() {
    let mut broken = job();
    broken["steps"]["build"]["timeout_secs"] = 0.into();
    broken["steps"]["accept"]["message"] = "{{steps.gone.output}} {{inputs.goal}}".into();
    let mut f = Fixture::with_open(&broken).await;
    assert_eq!(document(&f.app).issues().len(), 3);
    let number = f.propose(&two_changes()).await;
    assert!(f.app.accept_workflow_proposal(number));

    // Under another name it is still the old one, also when accepting checks again.
    let renames = json!([
        { "op": "rename_step", "from": "build", "to": "compile" },
        { "op": "rename_step", "from": "compile", "to": "make" },
        { "op": "rename_step", "from": "accept", "to": "ask" },
    ]);
    let number = f.propose(&renames).await;
    describe(&mut f.app, "mine");
    assert!(f.app.accept_workflow_proposal(number));
    let steps: Vec<_> = document(&f.app)
        .issues()
        .iter()
        .map(|it| &it.step)
        .collect();
    assert_eq!(document(&f.app).issues().len(), 3, "{steps:?}");

    // The same error in another step is a new one.
    let spreads = json!([
        { "op": "rename_step", "from": "make", "to": "build" },
        { "op": "set_step", "id": "test",
          "step": { "type": "command", "run": "make", "timeout_secs": 0 } },
    ]);
    let answer = f.propose_from(SESSION, &spreads).await;
    assert!(is_refused(&answer, "timeout_secs"), "{answer:?}");
    assert!(!is_refused(&answer, "gone"), "only the new one: {answer:?}");
}

#[tokio::test]
async fn the_result_can_be_too_large() {
    let mut f = Fixture::with_open(&job()).await;
    let add = |n: usize| {
        let step = json!({ "type": "approval", "message": "Fine?" });
        json!({ "op": "add_step", "id": format!("more-{n}"), "step": step })
    };
    let many = |count: usize| Value::Array((0..count).map(add).collect());
    let answer = f.propose_from(SESSION, &many(48)).await;
    assert!(is_refused(&answer, "too large"), "{answer:?}");
    let long = json!([{ "op": "set_description", "text": "x".repeat(256 * 1024) }]);
    let answer = f.propose_from(SESSION, &long).await;
    assert!(is_refused(&answer, "too large"), "{answer:?}");

    let number = f.propose(&many(47)).await;
    let approval = json!({ "type": "approval", "message": "Mine?" });
    let mine = Edit::AddStep {
        id: "mine".to_string(),
        step: serde_json::from_value(approval).expect("a step"),
        role: None,
        at: None,
    };
    edit(&mut f.app, &mine);
    assert!(!f.app.accept_workflow_proposal(number));
    assert!(error(&f.app).contains("50 steps"), "{}", error(&f.app));
    assert_eq!(document(&f.app).workflow().steps.len(), 4);
}

#[tokio::test]
async fn a_newer_proposal_takes_its_place() {
    let mut f = Fixture::with_open(&job()).await;
    let before = text(&f.app).to_string();
    let first = f.propose(&two_changes()).await;
    let newer = json!([{ "op": "set_description", "text": "newer" }]);
    let second = f.propose(&newer).await;
    assert_ne!(first, second);
    let both = [CardState::Ended, CardState::Proposed];
    assert_eq!(states(&f.app, SESSION), both);
    assert!(!f.app.accept_workflow_proposal(first));
    assert!(!f.app.refuse_workflow_proposal(first));
    assert_eq!(text(&f.app), before);
    assert_eq!(states(&f.app, SESSION), both);

    let folder = f.folder();
    let other = f.select_new_session_in(&folder);
    let answer = f.propose_from(&other, &two_changes()).await;
    assert!(is_refused(&answer, "another session"), "{answer:?}");
    assert_eq!(proposal(&f.app).number, second);
    assert_eq!(cards(&f.app, &other), []);

    assert!(f.app.accept_workflow_proposal(second));
    assert!(text(&f.app).contains("newer"));
    f.propose_from(&other, &two_changes())
        .await
        .expect("free now");

    // The agent has replaced the first one itself, so it hears only of the second.
    f.app.switch_to_session(SESSION).expect("switch");
    f.send_queued("go on", MessageOrigin::User).await;
    let decided = told("The person accepted your proposal for `flow`.");
    assert_eq!(stored(&f.app, SESSION), [["go on", decided.as_str()]]);
}

#[tokio::test]
async fn leaving_the_workflow_ends_it() {
    let mut f = Fixture::with_open(&job()).await;
    f.save(&named("other"));

    // Closing it.
    f.propose(&two_changes()).await;
    f.app.close_workflow_editor();
    assert!(f.app.workflow_question().is_none());
    assert_eq!(name(&f.app), None);
    assert!(f.app.has_pending_work(), "the card has to change");
    f.settle().await;
    assert_eq!(states(&f.app, SESSION), [CardState::Ended]);

    // Opening another one.
    f.app.edit_workflow("flow".to_string());
    f.finish(None).await;
    f.propose(&two_changes()).await;
    f.app.edit_workflow("other".to_string());
    assert!(f.app.workflow_question().is_none());
    f.finish(None).await;
    f.settle().await;
    assert_eq!(states(&f.app, SESSION), [CardState::Ended; 2]);

    // Closing its window, while the main tab has something.
    f.app.edit_workflow("flow".to_string());
    f.finish(None).await;
    f.propose(&two_changes()).await;
    let window = f.app.open_workflow_window();
    f.app.edit_workflow("other".to_string());
    f.finish(None).await;
    f.settle().await;
    assert_eq!(states(&f.app, SESSION).last(), Some(&CardState::Proposed));
    let _ = f.app.close_workflow_window(window);
    assert_eq!(f.app.workflow_windows(), []);
    f.settle().await;
    assert_eq!(states(&f.app, SESSION), [CardState::Ended; 3]);
}

/// Back in the main tab it is still open.
#[tokio::test]
async fn a_proposal_moves_with_its_workflow() {
    let mut f = Fixture::with_open(&job()).await;
    let number = f.propose(&two_changes()).await;
    let window = f.app.open_workflow_window();
    f.settle().await;
    assert!(
        !f.app.accept_workflow_proposal(number),
        "not the main tab's"
    );
    let _ = f.app.close_workflow_window(window);
    f.settle().await;
    assert_eq!(states(&f.app, SESSION), [CardState::Proposed]);
    assert!(f.app.accept_workflow_proposal(number));
}

#[tokio::test]
async fn deleting_the_session_ends_it() {
    let mut f = Fixture::with_open(&job()).await;
    let folder = f.folder();
    let other = f.select_new_session_in(&folder);
    let answer = f.propose_from(&other, &two_changes()).await;
    answer.expect("proposed");
    let number = proposal(&f.app).number;
    let before = text(&f.app).to_string();
    f.app.request_delete_session(&other).expect("confirmation");
    f.app.row_action_confirm_accept();
    assert!(f.app.storage.get_session(&other).expect("read").is_none());

    assert_eq!(name(&f.app), Some("flow"), "the workflow stays");
    assert!(document(&f.app).proposal().is_none());
    assert!(f.app.workflow_question().is_none());
    assert!(!f.app.accept_workflow_proposal(number));
    assert_eq!(text(&f.app), before);
    let list = f.read(SESSION, &folder, json!({})).await.expect("a list");
    assert!(list.contains("ended without a decision"), "{list}");
    f.propose(&two_changes()).await;
}

/// Closing the session is not deleting it: the person can still decide.
#[tokio::test]
async fn a_proposal_outlasts_the_view_of_its_session() {
    let mut f = Fixture::with_open(&job()).await;
    let folder = f.folder();
    let other = f.select_new_session_in(&folder);
    let answer = f.propose_from(&other, &two_changes()).await;
    answer.expect("proposed");
    let number = proposal(&f.app).number;
    f.app.close_focused_session().expect("close");
    f.app.switch_to_session(&other).expect("open again");
    assert_eq!(states(&f.app, &other), [CardState::Proposed]);
    assert_eq!(last_number(&f.app, &other), number);

    f.app.close_focused_session().expect("close");
    assert!(f.app.accept_workflow_proposal(number));
    f.app.switch_to_session(&other).expect("open again");
    assert_eq!(cards(&f.app, &other), []);
    f.send_queued("go on", MessageOrigin::User).await;
    let decided = told("The person accepted your proposal for `flow`.");
    assert_eq!(stored(&f.app, &other), [["go on", decided.as_str()]]);
}

#[tokio::test]
async fn loading_from_disk_keeps_it() {
    let mut f = Fixture::with_open(&job()).await;
    let number = f.propose(&two_changes()).await;
    let mut theirs = job();
    theirs["steps"]["build"]["run"] = "from disk".into();
    f.save(&theirs);
    edit(&mut f.app, &set_command("build", "mine"));
    f.app.save_workflow();
    f.finish(None).await;
    let question = f.app.workflow_question().map(|asked| asked.question);
    assert!(matches!(question, Some(Question::Changed { .. })));
    f.app.answer_workflow_question(Choice::LoadFromDisk);
    assert!(text(&f.app).contains("from disk"));
    assert_eq!(proposal(&f.app).number, number);
    assert!(f.app.accept_workflow_proposal(number));
    assert!(text(&f.app).contains("from disk"));
    assert!(text(&f.app).contains("make check"));
}

#[tokio::test]
async fn the_next_typed_message_carries_the_decisions() {
    let mut f = Fixture::with_open(&job()).await;
    let folder = f.folder();
    let number = f.propose(&two_changes()).await;
    assert!(f.app.accept_workflow_proposal(number));
    let newer = json!([{ "op": "set_description", "text": "newer" }]);
    let number = f.propose(&newer).await;
    assert!(f.app.refuse_workflow_proposal(number));
    for keeps in [false, true] {
        f.draft(&named("sketch")).await.expect("handed over");
        let number = last_number(&f.app, SESSION);
        if keeps {
            assert!(f.app.open_workflow_draft(number));
        } else {
            assert!(f.app.discard_workflow_draft(number));
        }
    }
    f.propose(&two_changes_again()).await;
    f.app.close_workflow_editor();
    f.app.answer_workflow_question(Choice::Discard);

    // Neither another session nor what nobody typed takes them.
    let other = f.select_new_session_in(&folder);
    f.send_queued("hello", MessageOrigin::User).await;
    assert_eq!(stored(&f.app, &other), [["hello"]]);
    f.app.switch_to_session(SESSION).expect("switch");
    f.send_queued("It failed.", MessageOrigin::Plan).await;
    f.app.session.autopilot_enabled = true;
    f.app.session.autopilot_pending_continue = Some("continue".to_string());
    f.app.session.cancel_flag = None;
    app::poll_autopilot_continue_for_tests(&mut f.app);
    f.until_stored("continue").await;
    f.app.session.autopilot_enabled = false;
    assert_eq!(stored(&f.app, SESSION), [["It failed."], ["continue"]]);

    f.send_typed("and now?").await;
    f.send_queued("and then?", MessageOrigin::User).await;
    let decisions = [
        told("The person accepted your proposal for `flow`."),
        told("The person refused your proposal for `flow`."),
        told("The person discarded your draft `sketch`."),
        told("The person opened your draft `sketch`."),
        told("Your proposal for `flow` ended without a decision."),
    ]
    .concat();
    let sent = stored(&f.app, SESSION);
    assert_eq!(sent[2], ["and now?", decisions.as_str()]);
    assert_eq!(sent[3], ["and then?"], "once");
    let typed = ["It failed.", "continue", "and now?", "and then?"];
    assert_eq!(bubbles(&f.app), typed);
    assert_eq!(f.app.session.last_prompt, "and then?");

    // Nor when the session is loaded from storage.
    f.app.switch_to_session(&other).expect("switch");
    f.app.switch_to_session(SESSION).expect("switch");
    f.end_turn().await;
    f.app.close_focused_session().expect("close");
    f.app.switch_to_session(SESSION).expect("open again");
    assert_eq!(bubbles(&f.app), typed);
    assert_eq!(stored(&f.app, SESSION), sent, "the agent still has it");
}

fn two_changes_again() -> Value {
    json!([{ "op": "set_description", "text": "again" }])
}

#[tokio::test]
async fn a_message_from_the_queue_carries_the_decision() {
    let mut f = Fixture::with_open(&job()).await;
    let number = f.propose(&two_changes()).await;
    assert!(f.app.refuse_workflow_proposal(number));
    f.send_queued("go on", MessageOrigin::User).await;
    let decided = told("The person refused your proposal for `flow`.");
    assert_eq!(stored(&f.app, SESSION), [["go on", decided.as_str()]]);
    assert_eq!(bubbles(&f.app), ["go on"]);
}

/// Both put the stored messages in the place of those of the transcript.
#[tokio::test]
async fn compacting_and_pruning_do_not_show_the_decisions() {
    let mut f = Fixture::with_open(&job()).await;
    let number = f.propose(&two_changes()).await;
    assert!(f.app.refuse_workflow_proposal(number));
    f.send_queued("go on", MessageOrigin::User).await;

    let kept = f.app.storage.get_messages(SESSION).expect("messages");
    assert_eq!(text_parts(&kept[0]).len(), 2);
    *f.app.session.compact_result.lock().expect("slot") = Some(Ok(kept));
    f.app.poll_compaction_result();
    assert_eq!(bubbles(&f.app), ["go on"]);

    f.app.run_compaction_prune(0, true);
    assert_eq!(bubbles(&f.app), ["go on"]);
    assert_eq!(stored(&f.app, SESSION)[0].len(), 2);
}

#[tokio::test]
async fn a_message_to_a_sub_agent_does_not_carry_it() {
    let mut f = Fixture::with_open(&job()).await;
    let manager = AgentManager::new(
        Arc::clone(&f.app.event_bus),
        Arc::clone(&f.app.session_processor),
        1,
        60,
    );
    let set = f.app.session_processor.agent_manager.set(Arc::new(manager));
    assert!(set.is_ok());
    let directory = f.folder().display().to_string();
    let child = f.app.storage.create_session_with(
        "child",
        &directory,
        Some(SESSION),
        SessionKind::Subagent,
    );
    child.expect("row");
    let number = f.propose(&two_changes()).await;
    assert!(f.app.accept_workflow_proposal(number));

    // To one that has ended, and to one that runs.
    f.app.switch_to_session("child").expect("switch");
    f.send_queued("hello", MessageOrigin::User).await;
    assert_eq!(stored(&f.app, "child"), [["hello"]]);
    f.app.active_tasks.push(running_child());
    f.app.session.input_queue.push_back(QueuedInput {
        text: "are you there?".to_string(),
        ..QueuedInput::default()
    });
    f.end_turn().await;
    assert!(f.app.session.input_queue.is_empty());
    assert_eq!(stored(&f.app, "child"), [["hello"]]);

    f.app.active_tasks.clear();
    f.app.switch_to_session(SESSION).expect("switch");
    f.send_queued("go on", MessageOrigin::User).await;
    let decided = told("The person accepted your proposal for `flow`.");
    assert_eq!(stored(&f.app, SESSION), [["go on", decided.as_str()]]);
}

fn running_child() -> TaskEntry {
    TaskEntry {
        id: "task-child".to_string(),
        parent_session_id: SESSION.to_string(),
        child_session_id: "child".to_string(),
        agent_name: "explore".to_string(),
        task_prompt: "work".to_string(),
        model: None,
        background: true,
        detached: false,
        status: TaskStatus::Running,
        result: None,
        error: None,
        created_at: chrono::Utc::now(),
        completed_at: None,
        reported: false,
        waiter_count: 0,
        output_file: None,
        report_status: ReportStatus::default(),
        time_bound_secs: None,
    }
}

/// With its history, the agent has lost what a decision is about.
#[tokio::test]
async fn clearing_the_history_forgets_the_decisions() {
    let mut f = Fixture::with_open(&job()).await;
    let number = f.propose(&two_changes()).await;
    assert!(f.app.accept_workflow_proposal(number));
    let reset = Event::SessionHistoryReset {
        session_id: SESSION.to_string(),
    };
    f.app.handle_event(reset).await;
    f.send_queued("go on", MessageOrigin::User).await;
    assert_eq!(stored(&f.app, SESSION), [["go on"]]);
}

/// Also when it is not open: a scheduled run clears the history of its session.
#[tokio::test]
async fn clearing_the_history_of_a_closed_session_forgets_its_decisions() {
    let mut f = Fixture::with_open(&job()).await;
    let folder = f.folder();
    let other = f.select_new_session_in(&folder);
    let answer = f.propose_from(&other, &two_changes()).await;
    answer.expect("proposed");
    let number = proposal(&f.app).number;
    f.app.close_focused_session().expect("close");
    assert!(f.app.accept_workflow_proposal(number));
    let number = f.propose(&two_changes_again()).await;
    assert!(f.app.accept_workflow_proposal(number));

    let reset = Event::SessionHistoryReset {
        session_id: other.clone(),
    };
    f.app.handle_event(reset).await;
    f.app.switch_to_session(&other).expect("open again");
    f.send_queued("go on", MessageOrigin::User).await;
    assert_eq!(stored(&f.app, &other), [["go on"]]);

    f.app.switch_to_session(SESSION).expect("switch");
    f.send_queued("go on", MessageOrigin::User).await;
    let decided = told("The person accepted your proposal for `flow`.");
    assert_eq!(stored(&f.app, SESSION), [["go on", decided.as_str()]]);
}

/// The model and the messages that each request of the router was sent on with.
type Sent = Arc<Mutex<Vec<(String, Vec<ChatMessage>)>>>;

/// Keeps what it is sent, and answers nothing.
struct Recorder(Sent);

#[async_trait::async_trait]
impl LlmClient for Recorder {
    async fn chat(
        &self,
        request: ChatRequest,
    ) -> anyhow::Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        let sent = (request.model, request.messages.to_vec());
        self.0.lock().expect("sent").push(sent);
        Ok(Box::pin(futures::stream::empty()))
    }
}

#[async_trait::async_trait]
impl Provider for Recorder {
    fn id(&self) -> &'static str {
        "recorder"
    }

    fn name(&self) -> &'static str {
        "Recorder"
    }

    fn default_models(&self) -> Vec<ModelInfo> {
        Vec::new()
    }

    fn as_any_static(&self) -> &dyn std::any::Any {
        self
    }

    async fn create_client(
        &self,
        _api_key: &str,
        _base_url: Option<&str>,
        _options: &HashMap<String, Value>,
    ) -> anyhow::Result<Box<dyn LlmClient>> {
        Ok(Box::new(Self(Arc::clone(&self.0))))
    }
}

/// The model that the router takes for a user message with these text parts, one for
/// each tier, and the text parts that the model gets.
async fn routed(texts: &[String], language: Option<&str>) -> (String, Vec<String>) {
    let sent = Sent::default();
    let mut registry = ProviderRegistry::new();
    registry.register(Box::new(Recorder(Arc::clone(&sent))));
    let mut config = RouterConfig {
        enabled: true,
        ..RouterConfig::default()
    };
    for tier in Tier::all() {
        let models = vec![TierEntry {
            provider_id: "recorder".to_string(),
            model: tier.to_string(),
        }];
        let tier_config = TierConfig {
            models,
            timeout_ms: None,
        };
        config.tiers.insert(tier.to_string(), tier_config);
    }
    let parts = texts
        .iter()
        .map(|text| ContentPart::Text { text: text.clone() });
    let mut messages = vec![ChatMessage {
        role: "user".to_string(),
        content: ChatContent::Parts(parts.collect()),
    }];
    append_language_reminder(&mut messages, language);
    let request = ChatRequest {
        model: "router".to_string(),
        messages: Arc::new(messages),
        tools: Arc::new(Vec::new()),
        temperature: None,
        top_p: None,
        max_tokens: None,
        system: None,
        options: HashMap::new(),
        session_id: None,
        request_id: None,
        stream_timeout_secs: None,
        thinking: None,
    };
    let router = RouterClient::new(config, Some(Arc::new(registry)), None);
    assert!(router.chat(request).await.is_ok());
    let (model, messages) = sent.lock().expect("sent").remove(0);
    let ChatContent::Parts(parts) = &messages[0].content else {
        panic!("parts");
    };
    let texts = parts.iter().map(|part| match part {
        ContentPart::Text { text } => text.clone(),
        other => panic!("only text was sent: {other:?}"),
    });
    (model, texts.collect())
}

/// The model router reads the first text of a message: its tier, and a word in front
/// that asks for one, must come from what was typed.
#[tokio::test]
async fn a_decision_does_not_change_how_a_message_is_routed() {
    let mut f = Fixture::with_open(&job()).await;
    let hard = "Prove step by step that this distributed consensus algorithm is correct, \
                analyse its complexity, and design and implement a concurrent architecture \
                for it in Rust, with a migration of the database schema.";
    let cases = [
        ("[max] go on", "go on", Some(Tier::Reasoning)),
        ("deep mode: go on", "go on", Some(Tier::Reasoning)),
        ("[complex] go on", "go on", Some(Tier::Complex)),
        (hard, hard, None),
    ];
    for (typed, forwarded, tier) in cases {
        let number = f.propose(&two_changes()).await;
        assert!(f.app.refuse_workflow_proposal(number));
        f.send_queued(typed, MessageOrigin::User).await;
        let with_note = stored(&f.app, SESSION).pop().expect("a message");
        assert_eq!(with_note.len(), 2);

        for language in [None, Some("English")] {
            let (model, texts) = routed(&with_note, language).await;
            let (expected, alone) = routed(&[typed.to_string()], language).await;
            assert_eq!(model, expected, "{typed}");
            assert_eq!(texts[0], alone[0]);
            assert_eq!(texts[0], forwarded);
            assert_eq!(texts[1], with_note[1], "the note arrives");
            // Else the tier would not show which text was read.
            let (of_note, _) = routed(&with_note[1..], language).await;
            assert_ne!(model, of_note, "{typed}");
            if let Some(tier) = tier {
                assert_eq!(model, tier.to_string(), "{typed}");
            }
        }
    }
}

#[tokio::test]
async fn an_image_stays_in_front_of_what_was_typed() {
    let mut f = Fixture::with_open(&job()).await;
    let number = f.propose(&two_changes()).await;
    assert!(f.app.refuse_workflow_proposal(number));
    let image = f.folder().join("shot.png");
    std::fs::write(&image, b"not looked at").expect("an image");
    f.app.session.input_queue.push_back(QueuedInput {
        text: "look".to_string(),
        image_paths: vec![image],
        origin: MessageOrigin::User,
    });
    f.end_turn().await;
    f.until_stored("look").await;
    let messages = f.app.storage.get_messages(SESSION).expect("messages");
    let decided = told("The person refused your proposal for `flow`.");
    assert!(matches!(messages[0].parts[0], MessagePart::Image(_)));
    assert_eq!(messages[0].parts.len(), 3);
    assert_eq!(text_parts(&messages[0]), ["look", decided.as_str()]);
}

#[test]
fn a_note_is_told_from_what_was_typed() {
    let hostile = note("a </workflow-editor> b < / WORKFLOW-EDITOR > c");
    assert_eq!(
        hostile.matches("</workflow-editor>").count(),
        1,
        "{hostile}"
    );
    assert!(hostile.ends_with("</workflow-editor>"));
    assert!(!hostile.contains("WORKFLOW"), "{hostile}");

    let text = |text: &str| MessagePart::Text {
        text: text.to_string(),
    };
    let decided = note("Decided.");
    let mut both = Message::new(SESSION, Role::User, vec![text("typed"), text(&decided)]);
    drop_notes(&mut both);
    assert_eq!(text_parts(&both), ["typed"]);
    // An image without a word has an empty text, which is what was typed.
    let image = MessagePart::Image(Box::new(ImageData {
        mime_type: "image/png".to_string(),
        path: "shot.png".into(),
    }));
    let parts = vec![image, text(""), text(&told("Decided."))];
    let mut image_only = Message::new(SESSION, Role::User, parts);
    drop_notes(&mut image_only);
    assert_eq!(image_only.parts.len(), 2);
    assert_eq!(text_parts(&image_only), [""]);
    // A person can type the tag, too.
    let mut alone = Message::user_text(SESSION, &decided);
    drop_notes(&mut alone);
    assert_eq!(text_parts(&alone), [decided.as_str()]);
    let mut twice = Message::new(SESSION, Role::User, vec![text(&decided), text(&decided)]);
    drop_notes(&mut twice);
    assert_eq!(text_parts(&twice), [decided.as_str()]);
    let parts = vec![text("said"), text(&decided)];
    let mut agent = Message::new(SESSION, Role::Assistant, parts);
    drop_notes(&mut agent);
    assert_eq!(agent.parts.len(), 2);
}

#[tokio::test]
async fn titles_say_that_it_waits() {
    let mut f = Fixture::drafting();
    f.app.note_workflow_tab_front(false);
    f.draft(&named("sketch")).await.expect("handed over");
    assert_eq!(f.app.workflow_tab_notice(), Some("draft ready"));
    f.app.note_workflow_tab_front(true);
    assert_eq!(f.app.workflow_tab_notice(), None);
    f.app.note_workflow_tab_front(false);
    assert_eq!(f.app.workflow_tab_notice(), None, "it was seen");
    drop(f);

    let mut f = Fixture::with_open(&job()).await;
    f.app.note_workflow_tab_front(false);
    let number = f.propose(&two_changes()).await;
    assert_eq!(f.app.workflow_tab_notice(), Some("proposal waiting"));
    f.app.note_workflow_tab_front(true);
    assert_eq!(f.app.workflow_tab_notice(), None);
    f.app.note_workflow_tab_front(false);
    assert_eq!(f.app.workflow_tab_notice(), Some("proposal waiting"));
    f.app.workflow_editor.error = Some("no".to_string());
    assert_eq!(f.app.workflow_tab_notice(), Some("error"));
    f.app.workflow_editor.error = None;

    let window = f.app.open_workflow_window();
    assert_eq!(f.app.workflow_tab_notice(), None, "it is in the window");
    let title = |f: &Fixture| f.app.workflow_window_title(window);
    assert_eq!(title(&f), "codemason - flow (proposal waiting)");
    let accepted = |app: &mut App| app.accept_workflow_proposal(number);
    assert!(within(&mut f.app, window, accepted));
    assert_eq!(title(&f), "codemason - flow*");
}

/// What is selected, and every name that a frontend remembers, follow the renames of
/// the list, also on undo and redo.
#[tokio::test]
async fn accepting_follows_renames() {
    let mut f = Fixture::with_open(&job()).await;
    let step = |id: &str| Selection::Step(id.to_string());
    let select = |app: &mut App, id: &str| {
        assert!(app.change_workflow(|document| {
            document.select(step(id));
            Ok(())
        }));
    };
    let undo = |document: &mut Document| {
        assert!(document.undo());
        Ok(())
    };
    let redo = |document: &mut Document| {
        assert!(document.redo());
        Ok(())
    };
    let renames = json!([
        { "op": "rename_step", "from": "test", "to": "check" },
        { "op": "rename_step", "from": "build", "to": "test" },
        { "op": "set_input", "name": "goal", "input": {} },
        { "op": "rename_input", "from": "goal", "to": "aim" },
    ]);
    let number = f.propose(&renames).await;
    select(&mut f.app, "test");
    assert!(f.app.accept_workflow_proposal(number));
    assert_eq!(*document(&f.app).selection(), step("check"));
    let editor = &mut f.app.workflow_editor;
    let renamed = editor.document.as_mut().expect("open").take_renames();
    let named = |id: &str| Named::Step(id.to_string());
    let input = |name: &str| Named::Input(name.to_string());
    assert_eq!(
        renamed,
        [
            (named("test"), named("check")),
            (named("build"), named("test")),
            (input("goal"), input("aim")),
        ]
    );
    assert!(f.app.change_workflow(undo));
    assert_eq!(*document(&f.app).selection(), step("test"));
    assert!(f.app.change_workflow(redo));
    assert_eq!(*document(&f.app).selection(), step("check"));

    // What gets the name of a deleted step is not what was selected.
    let replaced = json!([
        { "op": "delete_step", "id": "test" },
        { "op": "rename_step", "from": "check", "to": "test" },
    ]);
    let number = f.propose(&replaced).await;
    select(&mut f.app, "test");
    assert!(f.app.accept_workflow_proposal(number));
    assert_eq!(*document(&f.app).selection(), Selection::Workflow);
}

#[tokio::test]
async fn the_canvas_shows_the_result_with_later_edits() {
    let mut f = Fixture::with_open(&job()).await;
    f.app.show_workflow_proposal_on_canvas(true);
    let adds = json!([
        { "op": "add_step", "id": "more", "step": { "type": "command", "run": "a" } },
    ]);
    f.propose(&adds).await;
    let mine = Edit::DeleteStep {
        id: "build".to_string(),
    };
    edit(&mut f.app, &mine);
    f.app.show_workflow_proposal_on_canvas(true);
    let view = proposal(&f.app);
    assert!(view.is_on_canvas);
    let shown: Vec<_> = view.graph.positions.keys().collect();
    assert_eq!(shown, ["accept", "more", "test"]);
    let new = BTreeMap::from([("more".to_string(), Mark::New)]);
    assert_eq!(view.preview.steps, new);
    f.app.show_workflow_proposal_on_canvas(false);
    assert!(!proposal(&f.app).is_on_canvas);
}

#[tokio::test]
async fn a_result_that_no_longer_fits_is_not_on_the_canvas() {
    let mut f = Fixture::with_open(&job()).await;
    let deletes = json!([{ "op": "delete_step", "id": "build" }]);
    f.propose(&deletes).await;
    f.app.show_workflow_proposal_on_canvas(true);
    assert!(proposal(&f.app).shows_result());

    let mine = Edit::DeleteStep {
        id: "build".to_string(),
    };
    edit(&mut f.app, &mine);
    f.app.show_workflow_proposal_on_canvas(true);
    let view = proposal(&f.app);
    assert!(view.is_on_canvas && !view.shows_result());
    let why = view.outdated.as_deref().unwrap_or_default();
    assert!(
        why.starts_with("The canvas shows the present workflow: change 1 "),
        "{why}"
    );

    assert!(f.app.change_workflow(|document| {
        document.undo();
        Ok(())
    }));
    f.app.show_workflow_proposal_on_canvas(true);
    assert!(proposal(&f.app).shows_result());
    edit(&mut f.app, &mine);
    f.app.show_workflow_proposal_on_canvas(true);
    f.app.show_workflow_proposal_on_canvas(false);
    assert_eq!(proposal(&f.app).outdated, None);
}

/// An event can be lost when too many come at once.
#[tokio::test]
async fn a_request_is_answered_without_its_event() {
    let mut f = Fixture::with_open(&job()).await;
    f.settle().await;
    let folder = f.folder();
    let call = f.call("workflow_read", SESSION, &folder, json!({}));
    f.desk_event().await;
    assert!(f.app.has_pending_work());
    f.pass().await;
    let answer = call.await.expect("the call ends").expect("a list");
    assert!(answer.contains("`flow`: open"), "{answer}");
}

#[tokio::test]
async fn a_name_that_waits_elsewhere_has_a_reason_of_its_own() {
    let mut f = Fixture::with_open(&job()).await;
    let folder = f.folder();
    f.draft(&named("sketch")).await.expect("handed over");
    let other = f.select_new_session_in(&folder);
    let answer = f.draft_from(&other, &folder, &named("sketch")).await;
    let why = "a draft of that name waits in another session";
    assert!(is_refused(&answer, why), "{answer:?}");
}

/// The tools hand something over, and only a person's press does more.
#[tokio::test]
async fn no_call_of_the_desk_saves_or_runs() {
    let mut f = Fixture::with_open(&job()).await;
    describe(&mut f.app, "mine");
    let folder = f.folder();
    let files = |f: &Fixture| {
        let entries = std::fs::read_dir(f.path("flow").parent().expect("a folder"));
        let entries = entries.expect("the folder").map(|it| it.expect("a file"));
        let read = |path: &Path| std::fs::read_to_string(path).expect("a text");
        let files = entries.map(|it| (it.file_name(), read(&it.path())));
        files.collect::<BTreeMap<_, _>>()
    };
    let state = |f: &Fixture| {
        let runs = f.app.storage.workflow_runs(10).expect("runs").len();
        let asks = f.app.workflow_question().is_some();
        (files(f), runs, text(&f.app).to_string(), asks)
    };
    let before = state(&f);

    for input in [
        json!({}),
        json!({ "name": "flow" }),
        json!({ "format": true }),
    ] {
        f.read(SESSION, &folder, input).await.expect("read");
        assert_eq!(state(&f), before);
    }
    f.draft(&named("sketch")).await.expect("handed over");
    assert_eq!(state(&f), before);
    for _ in 0..2 {
        f.propose(&two_changes()).await;
        assert_eq!(state(&f), before);
    }
    let refused = json!([{ "op": "delete_step", "id": "nowhere" }]);
    let answer = f.propose_from(SESSION, &refused).await;
    assert!(answer.is_err());
    f.settle().await;
    assert_eq!(state(&f), before);
    assert_eq!(f.app.workflow_windows(), []);

    // Nor do they answer a question that is open.
    f.app.close_workflow_editor();
    let asked = f.app.workflow_question().expect("a question").number;
    f.propose(&two_changes()).await;
    f.draft(&named("sketch")).await.expect("handed over");
    let still = f.app.workflow_question().expect("the question");
    assert_eq!((still.number, still.is_busy), (asked, false));
    assert_eq!(files(&f), before.0);
    assert_eq!(text(&f.app), before.2);
    Workflow::parse(text(&f.app)).expect("a workflow");
}

#[tokio::test]
async fn only_the_session_that_proposed_hears_what_was_decided() {
    let mut f = Fixture::with_open(&job()).await;
    let folder = f.folder();
    let other = f.select_new_session_in(&folder);
    let changes = |text: &str| json!([{ "op": "set_description", "text": text }]);
    for (accepts, text, decided) in [(true, "a", "accepted"), (false, "b", "refused")] {
        let number = f.propose(&changes(text)).await;
        for input in [json!({}), json!({ "name": "flow" })] {
            let own = f.read(SESSION, &folder, input.clone()).await.expect("read");
            assert!(own.contains("your last proposal waits"), "{own}");
            let others = f.read(&other, &folder, input).await.expect("read");
            assert!(others.contains("from another session waits"), "{others}");
            assert!(!others.contains("your last proposal"), "{others}");
        }
        assert!(if accepts {
            f.app.accept_workflow_proposal(number)
        } else {
            f.app.refuse_workflow_proposal(number)
        });
        for input in [json!({}), json!({ "name": "flow" })] {
            let own = f.read(SESSION, &folder, input.clone()).await.expect("read");
            let says = format!("your last proposal {decided}");
            assert!(own.contains(&says), "{own}");
            let others = f.read(&other, &folder, input).await.expect("read");
            assert!(!others.contains("proposal"), "{others}");
        }
    }

    // Each keeps what became of its own.
    let answer = f.propose_from(&other, &changes("c")).await;
    answer.expect("proposed");
    let number = proposal(&f.app).number;
    assert!(f.app.accept_workflow_proposal(number));
    let own = f.read(SESSION, &folder, json!({})).await.expect("read");
    assert!(own.contains("your last proposal refused"), "{own}");
    let others = f.read(&other, &folder, json!({})).await.expect("read");
    assert!(others.contains("your last proposal accepted"), "{others}");
}

/// A person can have made a workflow over the limits. Changes may make it smaller, or
/// leave its size, but not larger.
#[tokio::test]
async fn a_workflow_over_the_limits_can_be_made_smaller() {
    let approval = || json!({ "type": "approval", "message": "Fine?" });
    let steps = (0..53).map(|n| (format!("s{n}"), approval()));
    let mut f = Fixture::with_open(&flow(Value::Object(steps.collect()), json!([]))).await;
    let add = json!([{ "op": "add_step", "id": "more", "step": approval() }]);
    let answer = f.propose_from(SESSION, &add).await;
    assert!(is_refused(&answer, "itself is already over"), "{answer:?}");
    let delete = |id: &str| json!([{ "op": "delete_step", "id": id }]);
    let number = f.propose(&delete("s0")).await;
    assert!(f.app.accept_workflow_proposal(number), "{}", error(&f.app));
    let number = f.propose(&two_changes_again()).await;
    assert!(f.app.accept_workflow_proposal(number), "{}", error(&f.app));
    assert_eq!(document(&f.app).workflow().steps.len(), 52);

    // Deleting something does not make up for adding more.
    let swap = json!([
        { "op": "delete_step", "id": "s1" },
        { "op": "add_step", "id": "a", "step": approval() },
        { "op": "add_step", "id": "b", "step": approval() },
    ]);
    let answer = f.propose_from(SESSION, &swap).await;
    assert!(is_refused(&answer, "itself is already over"), "{answer:?}");
}

/// The text has a limit of its own.
#[tokio::test]
async fn a_workflow_with_too_much_text_can_be_made_smaller() {
    let add = json!([{ "op": "add_step", "id": "more",
        "step": { "type": "approval", "message": "Fine?" } }]);
    let delete = |id: &str| json!([{ "op": "delete_step", "id": id }]);
    let mut long = job();
    long["steps"]["accept"]["message"] = "x".repeat(257 * 1024).into();
    let mut f = Fixture::with_open(&long).await;
    let answer = f.propose_from(SESSION, &add).await;
    assert!(is_refused(&answer, "itself is already over"), "{answer:?}");
    let number = f.propose(&delete("build")).await;
    assert!(f.app.accept_workflow_proposal(number), "{}", error(&f.app));
    let number = f.propose(&delete("accept")).await;
    assert!(f.app.accept_workflow_proposal(number), "{}", error(&f.app));
}

/// What became too large meanwhile is the person's, and does not stop a deletion.
#[tokio::test]
async fn an_edit_over_the_limit_does_not_stop_a_smaller_result() {
    let approval = || json!({ "type": "approval", "message": "Fine?" });
    let steps = (0..50).map(|n| (format!("s{n}"), approval()));
    let mut f = Fixture::with_open(&flow(Value::Object(steps.collect()), json!([]))).await;
    let mine = |id: &str| Edit::AddStep {
        id: id.to_string(),
        step: serde_json::from_value(approval()).expect("a step"),
        role: None,
        at: None,
    };
    let deletes = json!([{ "op": "delete_step", "id": "s0" }]);
    let number = f.propose(&deletes).await;
    edit(&mut f.app, &mine("mine"));
    edit(&mut f.app, &mine("mine-too"));
    assert!(f.app.accept_workflow_proposal(number), "{}", error(&f.app));
    assert_eq!(document(&f.app).workflow().steps.len(), 51);

    let deletes = json!([{ "op": "delete_step", "id": "s1" }]);
    let number = f.propose(&deletes).await;
    assert!(f.app.accept_workflow_proposal(number), "{}", error(&f.app));
    assert_eq!(document(&f.app).workflow().steps.len(), 50);

    let swap = json!([
        { "op": "delete_step", "id": "s2" },
        { "op": "delete_step", "id": "s3" },
        { "op": "add_step", "id": "a", "step": approval() },
        { "op": "add_step", "id": "b", "step": approval() },
        { "op": "add_step", "id": "c", "step": approval() },
    ]);
    for id in ["s4", "s5"] {
        edit(&mut f.app, &Edit::DeleteStep { id: id.to_string() });
    }
    let number = f.propose(&swap).await;
    for id in ["one", "two", "three"] {
        edit(&mut f.app, &mine(id));
    }
    assert!(!f.app.accept_workflow_proposal(number));
    assert!(error(&f.app).contains("already has more than 50 steps"));
    assert_eq!(document(&f.app).workflow().steps.len(), 51);
}

#[tokio::test]
async fn a_deleted_or_archived_session_leaves_no_note_about_its_tools() {
    let mut f = Fixture::with_open(&job()).await;
    let folder = f.folder();
    let note = |f: &Fixture, id: &str| {
        let sets = f.app.session_processor.adopted_sets();
        assert!(sets.withhold_editor_tools(id, true));
    };
    let is_noted = |f: &Fixture, id: &str| {
        let sets = f.app.session_processor.adopted_sets();
        sets.editor_tools_withheld(id)
    };
    let deleted = f.select_new_session_in(&folder);
    note(&f, &deleted);
    f.app.request_delete_session(&deleted).expect("a question");
    f.app.row_action_confirm_accept();
    assert!(!is_noted(&f, &deleted));

    let archived = f.select_new_session_in(&folder);
    note(&f, &archived);
    note(&f, SESSION);
    f.app.execute_slash_command("/session archive").await;
    assert!(!is_noted(&f, &archived));
    assert!(is_noted(&f, SESSION), "it goes on");
}
