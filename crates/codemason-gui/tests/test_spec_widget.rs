//! Tests for the inline spec-progress card and its place in the transcript.
//!
//! A `/spec impl` run drives one agent turn per task. App-core used to publish
//! a message per task, each restating the run's progress in a bracket token the
//! reader had to decode, and the transcript of a five-task run was five such
//! messages. The run is now drawn as one card, where the run was asked for, and
//! these tests assert:
//!
//! - the card is drawn once, with its rank, its bar and one row per task of the
//!   window it draws, and it is a block rather than a message;
//! - a long run draws at most [`TASKS_MAX_ROWS`] rows and counts the tasks
//!   either side of the window in one fold row each;
//! - the card is anchored directly after the message the run was started at;
//! - a run that has ended is drawn as a one-line record in the card's place,
//!   naming how it ended, and the two are never drawn for one run at once;
//! - a run that was halted is drawn as paused, naming `/resume`, rather than
//!   going on reporting the task it stopped at as running.

#[path = "support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};

use codemason_agent::message::Message;
use codemason_app_core::app::{App, SettledSpec, SpecImplState, SpecOutcome};
use codemason_app_core::message_blocks::SPEC_HALTED_NOTE;
use codemason_gui::palette::palette_for;
use codemason_gui::panels::messages::MessagesView;
use codemason_gui::panels::spec_widget::{SPEC_PROGRESS_LABEL, SPEC_SETTLED_LABEL, TASKS_MAX_ROWS};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// The app plus the view under test, as one kittest state.
struct State {
    app: App,
    view: MessagesView,
}

/// A harness 800 x 600 points that draws the transcript and, as the shell
/// does, applies its actions afterwards.
fn harness(app: App) -> Harness<'static, State> {
    Harness::builder()
        .with_size(egui::vec2(800.0, 600.0))
        .with_max_steps(64)
        .build_ui_state(
            |ui, state: &mut State| {
                let palette = palette_for(&state.app, ui.ctx());
                state.view.show(ui, &mut state.app, &palette);
                state.view.apply_actions(ui.ctx(), &mut state.app);
            },
            State {
                app,
                view: MessagesView::default(),
            },
        )
}

/// The messages these tests build, with stable ids the anchors can name.
fn messages(prefix: &str, texts: &[&str]) -> Vec<Message> {
    texts
        .iter()
        .enumerate()
        .map(|(i, text)| {
            let mut msg = Message::assistant_text("s1", *text);
            msg.id = format!("{prefix}-{i}");
            msg
        })
        .collect()
}

/// Write a `SPEC.md` / `PLAN.md` pair for `sample` under `root`, with one plan
/// task per `(id, title)` in `tasks`, and return the specs root.
fn write_spec(root: &Path, tasks: &[(&str, &str)]) -> PathBuf {
    let specs_root = root.join("specs");
    let dir = specs_root.join("sample");
    std::fs::create_dir_all(&dir).expect("create spec dir");
    std::fs::write(
        dir.join("SPEC.md"),
        "---\nstatus: in_progress\n---\n# Sample Spec\n\n## Requirements\n\n\
         FR-001: The system shall always expose the sample behaviour.\n",
    )
    .expect("write SPEC.md");
    let mut plan = String::from(
        "# Plan\n\n## Tasks\n\n\
         | ID | Title | Requirement | Effort | Priority | Dependencies |\n\
         |---|---|---|---|---|---|\n",
    );
    for (index, (id, title)) in tasks.iter().enumerate() {
        let depends = if index == 0 {
            "-".to_string()
        } else {
            tasks[index - 1].0.to_string()
        };
        plan.push_str(&format!(
            "| {id} | {title} | FR-001 | S | High | {depends} |\n"
        ));
    }
    std::fs::write(dir.join("PLAN.md"), plan).expect("write PLAN.md");
    specs_root
}

/// An app whose focused session is running `/spec impl sample`, `current_rank`
/// tasks in, anchored after the message `anchor`.
async fn app_with_run(
    root: &Path,
    tasks: &[(&str, &str)],
    current_rank: usize,
    anchor: Option<&str>,
) -> App {
    let specs_root = write_spec(root, tasks);
    let runner = codemason_specs::SpecImplRunner::new(
        "sample",
        specs_root.clone(),
        codemason_specs::ImplOptions::default(),
    )
    .await
    .expect("build runner");
    let mut app = support::make_app();
    app.session.session_id = Some("s1".to_string());
    app.session.messages = messages("m", &["message one", "message two"]);
    app.session.spec_anchor = anchor.map(str::to_string);
    app.session.spec_impl_state = Some(SpecImplState {
        spec_id: "sample".to_string(),
        specs_root,
        task_ids: tasks.iter().map(|(id, _)| (*id).to_string()).collect(),
        current_rank,
        total: tasks.len(),
        runner,
    });
    app
}

/// An app whose focused session has finished a run with `outcome`.
fn app_with_settled(outcome: SpecOutcome, done: usize, total: usize, anchor: Option<&str>) -> App {
    let mut app = support::make_app();
    app.session.session_id = Some("s1".to_string());
    app.session.messages = messages("m", &["message one", "message two"]);
    app.session.spec_settled = Some(SettledSpec {
        spec_id: "sample".to_string(),
        done,
        total,
        outcome,
        anchor: anchor.map(str::to_string),
    });
    app
}

/// Two plan tasks, the shape most of these tests build a run from.
const TWO: &[(&str, &str)] = &[("T-001", "Build the thing"), ("T-002", "Test the thing")];

#[tokio::test]
async fn test_a_run_draws_one_card_with_its_rank_and_a_row_per_task() {
    let temp = crate::test_temp_dir().expect("tempdir");
    let mut harness = harness(app_with_run(temp.path(), TWO, 2, None).await);
    harness.run();

    assert_eq!(harness.state().view.spec_count(), 1, "one card per run");
    assert_eq!(
        harness.state().view.settled_spec_count(),
        0,
        "a run in progress has no settled record"
    );
    harness.get_by_label(SPEC_PROGRESS_LABEL);
    harness.get_by_label_contains("2 of 2");
    harness.get_by_label_contains("T-001 Build the thing");
    harness.get_by_label_contains("T-002 Test the thing");
    // The card is a block, not a message: no message was added for the run.
    assert_eq!(harness.state().view.message_heights().len(), 2);
}

#[tokio::test]
async fn test_a_run_is_drawn_after_the_message_it_was_started_at() {
    let temp = crate::test_temp_dir().expect("tempdir");
    let mut harness = harness(app_with_run(temp.path(), TWO, 1, Some("m-0")).await);
    harness.run();

    let started_after = harness.get_by_label_contains("message one").rect();
    let card = harness.get_by_label(SPEC_PROGRESS_LABEL).rect();
    let after = harness.get_by_label_contains("message two").rect();

    assert!(
        card.top() >= started_after.bottom(),
        "the card at {} is not below the message the run was started at, ending at {}",
        card.top(),
        started_after.bottom()
    );
    assert!(
        after.top() >= card.bottom(),
        "message two at {} is not below the card ending at {} - the card is not \
         anchored where the run was asked for",
        after.top(),
        card.bottom()
    );
}

#[tokio::test]
async fn test_a_long_run_draws_at_most_five_rows_and_counts_the_rest() {
    let temp = crate::test_temp_dir().expect("tempdir");
    // Nine tasks, six of them reached: the window keeps the running task in
    // view, so it draws T-003 to T-007 and counts two either side.
    let tasks: Vec<(&str, &str)> = vec![
        ("T-001", "First"),
        ("T-002", "Second"),
        ("T-003", "Third"),
        ("T-004", "Fourth"),
        ("T-005", "Fifth"),
        ("T-006", "Sixth"),
        ("T-007", "Seventh"),
        ("T-008", "Eighth"),
        ("T-009", "Ninth"),
    ];
    let mut harness = harness(app_with_run(temp.path(), &tasks, 6, None).await);
    harness.run();

    assert_eq!(TASKS_MAX_ROWS, 5, "the cap this test asserts");
    for shown in [
        "T-003 Third",
        "T-004 Fourth",
        "T-005 Fifth",
        "T-006 Sixth",
        "T-007 Seventh",
    ] {
        harness.get_by_label_contains(shown);
    }
    for hidden in ["T-001 First", "T-002 Second", "T-008 Eighth", "T-009 Ninth"] {
        assert!(
            harness.query_by_label_contains(hidden).is_none(),
            "{hidden} is outside the five-row window"
        );
    }
    // The rows either side of the window are counted, not dropped silently.
    harness.get_by_label_contains("+ 2 earlier tasks");
    harness.get_by_label_contains("+ 2 more tasks");
}

#[tokio::test]
async fn test_a_settled_run_draws_one_record_in_place_of_the_card() {
    let mut harness = harness(app_with_settled(
        SpecOutcome::Implemented,
        5,
        5,
        Some("m-0"),
    ));
    harness.run();

    assert_eq!(
        harness.state().view.spec_count(),
        0,
        "no progress card survives a finished run"
    );
    assert_eq!(harness.state().view.settled_spec_count(), 1);
    harness.get_by_label(SPEC_SETTLED_LABEL);
    harness.get_by_label_contains("sample");
    harness.get_by_label_contains("5 of 5 tasks");
    harness.get_by_label_contains("implemented");
    // A record holds nothing a click can act on.
    assert!(
        harness.query_by_label("Stop").is_none(),
        "the card reports the run; it does not drive it"
    );
}

#[tokio::test]
async fn test_a_stopped_run_names_what_stopped_it() {
    let note = "task `T-003` is blocked; re-run `/spec impl sample` to resume";
    let mut harness = harness(app_with_settled(
        SpecOutcome::Stopped(note.to_string()),
        2,
        5,
        Some("m-0"),
    ));
    harness.run();

    assert_eq!(harness.state().view.settled_spec_count(), 1);
    harness.get_by_label_contains("stopped");
    harness.get_by_label_contains(note);
    harness.get_by_label_contains("2 of 5 tasks");
}

#[tokio::test]
async fn test_a_run_whose_status_was_left_alone_says_so() {
    let note = "every task completed; the spec status is left as `draft`";
    let mut harness = harness(app_with_settled(
        SpecOutcome::LeftAs(note.to_string()),
        3,
        3,
        None,
    ));
    harness.run();

    // The badge's word, matched exactly: the note below it also contains it.
    assert!(
        harness.query_by_label("completed").is_some(),
        "the record is badged with the outcome's own word"
    );
    harness.get_by_label_contains(note);
}

#[tokio::test]
async fn test_an_executing_run_labels_its_current_task_running() {
    let temp = crate::test_temp_dir().expect("tempdir");
    let mut harness = harness(app_with_run(temp.path(), TWO, 2, None).await);
    harness.run();

    harness.get_by_label_contains("T-002 Test the thing  running");
    assert!(
        harness.query_by_label_contains(SPEC_HALTED_NOTE).is_none(),
        "a run that is executing does not claim to be paused"
    );
}

/// Stop halts the turn but keeps the run - and the driver `/resume` continues it
/// from - in place, so the card is still drawn while nothing executes. It must
/// not go on labelling the task it stopped at `running`: no thread is doing that
/// task, and an indefinite `running` is a card that lies about the session.
#[tokio::test]
async fn test_a_halted_run_is_drawn_paused_and_names_the_way_back() {
    let temp = crate::test_temp_dir().expect("tempdir");
    let mut app = app_with_run(temp.path(), TWO, 2, None).await;
    app.session.agent_halted = true;
    let mut harness = harness(app);
    harness.run();

    assert_eq!(
        harness.state().view.spec_count(),
        1,
        "the halted run is still listed where it stopped"
    );
    harness.get_by_label_contains("T-002 Test the thing  paused");
    harness.get_by_label_contains(SPEC_HALTED_NOTE);
    assert!(
        harness.query_by_label_contains("running").is_none(),
        "a halted run's current task must not read as running"
    );
}

#[tokio::test]
async fn test_an_implemented_run_offers_converge() {
    let mut harness = harness(app_with_settled(
        SpecOutcome::Implemented,
        5,
        5,
        Some("m-0"),
    ));
    harness.run();
    harness.get_by_label_contains("/spec converge");
}

#[tokio::test]
async fn test_a_stopped_run_does_not_offer_converge() {
    let mut harness = harness(app_with_settled(
        SpecOutcome::Stopped("blocked".to_string()),
        2,
        5,
        Some("m-0"),
    ));
    harness.run();
    assert!(harness.query_by_label_contains("/spec converge").is_none());
}
