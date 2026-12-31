//! What the app knows of the items of a For each step while and after they run: the
//! output of the selected one, and the question that the command of one asks.
#![allow(unsafe_code)]
#![cfg(test)]
// The env lock is held across the async test bodies on purpose.
#![allow(clippy::await_holding_lock)]
// The fixture owns the lock guard, so its futures stay on the test thread.
#![allow(clippy::future_not_send)]

use std::time::Duration;

use codemason_agent::event::Event;
use codemason_agent::permission::PermissionDecision;
use codemason_app_core::app::App;
use codemason_app_core::workflow_pane::{ItemKey, ItemText, StepState, StepView};
use codemason_workflow::Exit;
use serde_json::json;

#[path = "workflow_support/mod.rs"]
mod workflow_support;

use workflow_support::{Fixture, SESSION, flow};

fn each(app: &App) -> &StepView {
    let run = app.workflow_pane.run.as_ref().expect("a run");
    run.steps
        .iter()
        .find(|step| step.id == "each")
        .expect("each")
}

fn key(number: u32) -> ItemKey {
    ItemKey {
        step: "each".to_string(),
        attempt: 1,
        number,
    }
}

impl Fixture {
    /// Runs a step whose three commands each ask first; the second one fails.
    async fn start_three(&mut self) {
        let run = "echo \"I am $CODEMASON_ITEM\" && test \"$CODEMASON_ITEM\" != b";
        let mut workflow = flow(
            json!({ "each": {
                "type": "foreach", "items": "{{inputs.names}}", "max_items": 5, "run": run,
            } }),
            json!([]),
        );
        workflow["version"] = json!(2);
        workflow["inputs"] = json!({ "names": { "default": r#"["a","b","c"]"# } });
        self.save(&workflow);
        self.run("/workflow run flow").await;
    }

    async fn asked(&mut self) {
        let asks = |app: &App| !app.session.permission_queue.is_empty();
        self.pump("an item asks", asks).await;
    }

    /// Allows all programs of the item that asks, each with a question of its own, until
    /// the next item asks or the run has ended.
    async fn allow_item(&mut self) {
        let item = self.app.session.permission_queue[0].session_id.clone();
        loop {
            self.allow();
            let goes_on = |app: &App| {
                !app.session.permission_queue.is_empty() || app.workflow_runs.is_empty()
            };
            self.pump("it goes on", goes_on).await;
            let next = self.app.session.permission_queue.front();
            if next.is_none_or(|asked| asked.session_id != item) {
                return;
            }
        }
    }

    /// Answers the question of the session as its person does.
    fn allow(&mut self) {
        let asked = self.app.session.permission_queue.pop_front();
        let asked = asked.expect("a question");
        self.app.event_bus.publish(Event::PermissionReplied {
            session_id: asked.session_id,
            request_id: asked.id,
            allowed: true,
            decision: PermissionDecision::Once,
        });
    }

    async fn read_again(&mut self) {
        let past = std::time::Instant::now().checked_sub(Duration::from_secs(9));
        self.app.workflow_pane.read_at = Some(past.expect("clock"));
        self.finish_reads().await;
        self.finish_reads().await;
    }
}

#[tokio::test]
async fn a_question_of_an_item_names_the_step_and_is_answered_there() {
    let mut f = Fixture::new();
    f.start_three().await;
    f.asked().await;
    for number in 1..=3 {
        assert_eq!(f.app.session.session_id.as_deref(), Some(SESSION));
        assert_eq!(f.app.session.permission_queue.len(), 1, "one at a time");
        let asked = &f.app.session.permission_queue[0];
        let text = asked.patterns.concat();
        assert!(
            text.starts_with(&format!("[workflow flow / each, item {number} (run ")),
            "{text}"
        );
        assert_eq!(f.app.answering_session(&asked.session_id), SESSION);
        f.allow_item().await;
    }
    assert!(f.app.workflow_runs.is_empty(), "the run has ended");
}

#[tokio::test]
async fn the_output_of_an_item_is_read_when_it_is_selected() {
    let mut f = Fixture::new();
    f.start_three().await;
    f.asked().await;
    let run = f.newest_run();
    f.app.open_workflow_pane(Some(run));
    f.finish_reads().await;
    assert_eq!(each(&f.app).progress.as_deref(), Some("0 of 3"));
    let states = |app: &App| -> Vec<StepState> {
        each(app)
            .items_of(1)
            .iter()
            .map(|item| item.state)
            .collect()
    };
    let (not_started, running) = (StepState::NotStarted, StepState::Running);
    assert_eq!(states(&f.app), [running, not_started, not_started]);
    assert_eq!(
        f.app.workflow_pane.item_output(),
        ItemText::NotRead,
        "none is selected"
    );

    // Selected while it runs, its output comes with the read after its end.
    f.app.workflow_pane.select_item(Some(key(1)));
    f.read_again().await;
    assert_eq!(f.app.workflow_pane.item_output(), ItemText::Nothing);
    for _ in 0..2 {
        f.allow_item().await;
    }
    f.read_again().await;
    let output = |app: &App| match app.workflow_pane.item_output() {
        ItemText::Text(text) => Some(text),
        ItemText::NotRead | ItemText::Nothing => None,
    };
    let first = output(&f.app).expect("an output");
    assert!(first.contains("I am a"), "{first}");
    let (done, failed) = (Exit::Done, Exit::Failed);
    let wanted = [
        StepState::Finished(done),
        StepState::Finished(failed),
        running,
    ];
    assert_eq!(states(&f.app), wanted);
    assert_eq!(each(&f.app).progress.as_deref(), Some("1 of 3, 1 failed"));

    // Another one never shows what the first wrote.
    f.app.workflow_pane.select_item(Some(key(2)));
    assert_eq!(f.app.workflow_pane.item_output(), ItemText::NotRead);
    f.finish_reads().await;
    f.finish_reads().await;
    assert!(output(&f.app).expect("an output").contains("I am b"));

    // One that is not there is let go.
    f.app.workflow_pane.select_item(Some(key(9)));
    f.read_again().await;
    assert_eq!(f.app.workflow_pane.selected_item(), None);
    f.app.workflow_pane.select_item(Some(key(2)));
    f.app.workflow_pane.select_step(None);
    assert_eq!(f.app.workflow_pane.selected_item(), None);
}
