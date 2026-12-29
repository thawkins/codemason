//! The lines in the transcript about what an agent handed to the workflow editor
//! (`codemason_gui::panels::workflow_widget`): what they say and offer in each state,
//! where they are, and that only a press that was meant for one does something.

#[path = "support/workflow_drafting.rs"]
#[allow(dead_code)]
mod drafting;
#[path = "support/panel_windows.rs"]
#[allow(dead_code)]
mod rig;
#[path = "support/mod.rs"]
mod support;

use codemason_agent::message::Message;
use codemason_app_core::app::workflow_editor::Answer;
use codemason_app_core::app::{App, CardState, CardWorkflow, WorkflowCard};
use codemason_app_core::status_text::NO_PROVIDER;
use codemason_app_core::transcript_prefs::Verbosity;
use codemason_gui::dock::PaneId;
use codemason_gui::palette::palette_for;
use codemason_gui::panel_windows::{WindowKey, viewport_id};
use codemason_gui::panels::empty_state::is_empty_session;
use codemason_gui::panels::messages::MessagesView;
use codemason_gui::panels::prompt::PROMPT_LABEL;
use codemason_gui::panels::workflow_editor::SAVE;
use codemason_gui::panels::workflow_widget::{
    CardAction, DISCARD, OPEN_IN_WINDOW, SHOW, workflow_card_ui,
};
use craft_ui::docking::PanelState;
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, Pos2, Rect, Vec2, ViewportId, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::{Value, json};

use rig::{Rig, beside, open_sessions, rig as window, rig_with, select, selected, view};

const STATES: [CardState; 8] = [
    CardState::DraftOpened,
    CardState::DraftWaiting,
    CardState::Proposed,
    CardState::DraftReplaced,
    CardState::DraftDiscarded,
    CardState::Accepted,
    CardState::Refused,
    CardState::Ended,
];

fn card(number: u64, name: &str, state: CardState) -> WorkflowCard {
    WorkflowCard {
        number,
        name: name.to_string(),
        anchor: None,
        state,
    }
}

/// What the line of a draft that waits says.
fn waits(name: &str) -> String {
    format!("A draft of the workflow {name} is ready.")
}

/// What the line of a draft says that is open and was never saved.
fn opened(name: &str) -> String {
    format!("Drafted the workflow {name}. It is not saved.")
}

/// What it says once the draft was saved, or closed.
fn drafted(name: &str) -> String {
    format!("Drafted the workflow {name}.")
}

// ------------------------------------------------------------- one card alone

/// One card, which follows what is chosen on it as the App would have it.
struct Alone {
    app: App,
    card: WorkflowCard,
    workflow: CardWorkflow,
    chosen: Vec<CardAction>,
}

fn alone(size: Vec2, card: WorkflowCard) -> Harness<'static, Alone> {
    let state = Alone {
        app: support::make_app(),
        card,
        workflow: CardWorkflow::NeverSaved,
        chosen: Vec::new(),
    };
    let mut harness = Harness::builder()
        .with_size(size)
        .allow_missing_glyphs()
        .build_ui_state(
            |ui, state: &mut Alone| {
                let palette = palette_for(&state.app, ui.ctx());
                let action = workflow_card_ui(ui, &palette, &state.card, state.workflow);
                let Some(action) = action else { return };
                state.chosen.push(action);
                state.card.state = match action {
                    CardAction::Show => state.card.state,
                    CardAction::OpenInWindow => CardState::DraftOpened,
                    CardAction::Discard => CardState::DraftDiscarded,
                };
            },
            state,
        );
    harness.run_steps(3);
    harness
}

/// The labels of all nodes with this role.
fn labels<S>(harness: &Harness<'_, S>, role: Role) -> Vec<String> {
    let nodes = harness.query_all_by_role(role);
    nodes
        .map(|node| {
            let node = node.accesskit_node();
            node.label().or_else(|| node.value()).unwrap_or_default()
        })
        .collect()
}

fn button<S>(harness: &Harness<'_, S>, label: &str) -> Rect {
    harness.get_by_role_and_label(Role::Button, label).rect()
}

fn key(key: Key, pressed: bool) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

fn click(at: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

#[tokio::test]
async fn each_state_has_its_text_and_buttons() {
    let mut harness = alone(vec2(800.0, 300.0), card(1, "flow", CardState::DraftOpened));
    let wanted: [(&str, &[&str]); 8] = [
        ("Drafted the workflow flow. It is not saved.", &[SHOW]),
        (
            "A draft of the workflow flow is ready.",
            &[DISCARD, OPEN_IN_WINDOW],
        ),
        ("Proposed changes to the workflow flow.", &[SHOW]),
        ("The draft of the workflow flow was replaced.", &[]),
        ("The draft of the workflow flow was discarded.", &[]),
        (
            "The proposed changes to the workflow flow were accepted.",
            &[],
        ),
        (
            "The proposed changes to the workflow flow were refused.",
            &[],
        ),
        (
            "The proposed changes to the workflow flow ended without a decision.",
            &[],
        ),
    ];
    for (state, (text, buttons)) in STATES.into_iter().zip(wanted) {
        harness.state_mut().card.state = state;
        harness.run_steps(2);
        assert_eq!(labels(&harness, Role::Label), [text], "{state:?}");
        let mut shown = labels(&harness, Role::Button);
        shown.sort();
        assert_eq!(shown, buttons, "{state:?}");
    }
    assert_eq!(
        [SHOW, OPEN_IN_WINDOW, DISCARD],
        ["Show", "Open in a window", "Discard"]
    );

    // Once it is saved it can still be shown.
    harness.state_mut().workflow = CardWorkflow::Saved;
    harness.state_mut().card.state = CardState::DraftOpened;
    harness.run_steps(2);
    assert_eq!(labels(&harness, Role::Label), [drafted("flow")]);
    assert_eq!(labels(&harness, Role::Button), [SHOW]);

    // Without anything to show, only the sentence is left.
    harness.state_mut().workflow = CardWorkflow::Closed;
    for (state, text) in [
        (CardState::DraftOpened, drafted("flow")),
        (
            CardState::Proposed,
            "Proposed changes to the workflow flow.".to_string(),
        ),
    ] {
        harness.state_mut().card.state = state;
        harness.run_steps(2);
        assert_eq!(labels(&harness, Role::Label), [text], "{state:?}");
        assert_eq!(labels(&harness, Role::Button), [""; 0], "{state:?}");
    }
}

/// Also at the least width that a pane has.
#[tokio::test]
async fn every_button_has_a_name() {
    for width in [900.0, 220.0] {
        for state in STATES {
            let harness = alone(vec2(width, 400.0), card(1, "flow", state));
            let window = Rect::from_min_size(Pos2::ZERO, vec2(width, 400.0));
            let mut buttons = harness.query_all_by_role(Role::Button);
            assert!(buttons.all(|node| window.contains_rect(node.rect())));
            let names = labels(&harness, Role::Button);
            assert!(names.iter().all(|name| !name.is_empty()), "{state:?}");
            assert_eq!(labels(&harness, Role::Label).len(), 1, "{state:?}");
        }
    }
}

#[tokio::test]
async fn a_name_is_only_a_name() {
    let name = "a\nDiscard\r\u{2028}\u{202e}b";
    let harness = alone(vec2(900.0, 300.0), card(1, name, CardState::DraftDiscarded));
    let text = labels(&harness, Role::Label).concat();
    assert_eq!(
        text,
        "The draft of the workflow a\\u{a}Discard\\u{d}\\u{2028}\\u{202e}b was discarded."
    );
    let line = harness.get_by_label(&text).rect().height();
    assert!(line < 30.0, "one line: {line}");

    // However long it is, the buttons stay in sight.
    let long = "n".repeat(5000);
    for size in [vec2(900.0, 300.0), vec2(500.0, 700.0), vec2(300.0, 300.0)] {
        let harness = alone(size, card(1, &long, CardState::DraftWaiting));
        let window = Rect::from_min_size(Pos2::ZERO, size);
        for label in [OPEN_IN_WINDOW, DISCARD] {
            let place = button(&harness, label);
            assert!(window.contains_rect(place), "{label} at {size}: {place}");
        }
        assert!(labels(&harness, Role::Label).concat().contains("nnn..."));
    }
}

#[tokio::test]
async fn a_name_that_is_cut_is_whole_in_the_tooltip() {
    let long = format!("{}-the-end", "n".repeat(100));
    for (name, is_cut) in [(long.as_str(), true), ("flow", false)] {
        let mut harness = alone(vec2(900.0, 300.0), card(1, name, CardState::DraftWaiting));
        let sentence = labels(&harness, Role::Label).concat();
        assert_eq!(sentence.contains(name), !is_cut);
        harness.hover_at(harness.get_by_label(&sentence).rect().center());
        harness.run_steps(3);
        let whole = harness.query_all_by_label(name).count();
        assert_eq!(whole, usize::from(is_cut), "{name}");
    }
}

/// What the second click hits is the button that came there with the first one.
#[tokio::test]
async fn a_double_click_chooses_once() {
    let mut harness = alone(vec2(800.0, 300.0), card(1, "flow", CardState::DraftWaiting));
    let (open, show) = {
        let after = alone(vec2(800.0, 300.0), card(1, "flow", CardState::DraftOpened));
        (button(&harness, OPEN_IN_WINDOW), button(&after, SHOW))
    };
    let both = open.intersect(show).shrink(2.0);
    assert!(both.is_positive(), "{open} {show}");
    let at = both.center();
    harness.hover_at(at);
    harness.run_steps(2);
    let now = harness.ctx.input(|i| i.time) + 2.0;
    harness.input_mut().time = Some(now);
    for _ in 0..3 {
        harness.input_mut().events.push(click(at, true));
        harness.input_mut().events.push(click(at, false));
        harness.run_steps(3);
    }
    assert_eq!(harness.state().chosen, [CardAction::OpenInWindow]);

    // Later it is a click of its own.
    harness.input_mut().time = Some(now + 5.0);
    harness.input_mut().events.push(click(at, true));
    harness.input_mut().events.push(click(at, false));
    harness.run_steps(3);
    let chosen = [CardAction::OpenInWindow, CardAction::Show];
    assert_eq!(harness.state().chosen, chosen);
}

/// The keyboard goes from the button that is gone to the sentence, where a key that is
/// still held does nothing. From there Tab goes on.
#[tokio::test]
async fn a_held_key_chooses_once() {
    for (label, action, held) in [
        (OPEN_IN_WINDOW, CardAction::OpenInWindow, Key::Enter),
        (DISCARD, CardAction::Discard, Key::Space),
    ] {
        let mut harness = alone(vec2(800.0, 300.0), card(1, "flow", CardState::DraftWaiting));
        harness.get_by_role_and_label(Role::Button, label).focus();
        harness.run_steps(2);
        for _ in 0..5 {
            harness.input_mut().events.push(key(held, true));
            harness.run_steps(1);
        }
        assert_eq!(harness.state().chosen, [action], "{label}");
        let text = labels(&harness, Role::Label).concat();
        assert!(harness.get_by_label(&text).is_focused(), "{label}");
        harness.input_mut().events.push(key(held, false));
        harness.run_steps(1);
        harness.key_press(held);
        harness.run_steps(2);
        assert_eq!(harness.state().chosen, [action], "{label}: the sentence");
        if action == CardAction::OpenInWindow {
            harness.key_press(Key::Tab);
            harness.run_steps(2);
            let show = harness.get_by_role_and_label(Role::Button, SHOW);
            assert!(show.is_focused());
        }
    }

    // A key that is held since before, on a button that then gets the keyboard.
    let mut harness = alone(vec2(800.0, 300.0), card(1, "flow", CardState::DraftWaiting));
    harness.input_mut().events.push(key(Key::Enter, true));
    harness.run_steps(1);
    harness.get_by_role_and_label(Role::Button, DISCARD).focus();
    harness.run_steps(1);
    for _ in 0..3 {
        harness.input_mut().events.push(key(Key::Enter, true));
        harness.run_steps(1);
    }
    assert_eq!(harness.state().chosen, []);
}

/// Between the press and the release, and in the frame in which the new one is first
/// drawn.
#[tokio::test]
async fn a_press_for_an_old_card_does_nothing_on_a_new_one() {
    for label in [OPEN_IN_WINDOW, DISCARD] {
        let mut harness = alone(vec2(800.0, 300.0), card(1, "flow", CardState::DraftWaiting));
        let place = button(&harness, label);
        let at = place.center();
        harness.hover_at(at);
        harness.run_steps(2);
        harness.input_mut().events.push(click(at, true));
        harness.run_steps(1);
        harness.state_mut().card.number = 2;
        harness.run_steps(1);
        assert_eq!(button(&harness, label), place);
        harness.input_mut().events.push(click(at, false));
        harness.run_steps(3);
        assert_eq!(harness.state().chosen, [], "{label}, held");

        harness.get_by_role_and_label(Role::Button, label).focus();
        harness.run_steps(2);
        harness.state_mut().card.number = 3;
        harness.key_press(Key::Enter);
        harness.run_steps(3);
        assert_eq!(harness.state().chosen, [], "{label}, by key");
        // It is still a button.
        harness.input_mut().events.push(click(at, true));
        harness.input_mut().events.push(click(at, false));
        harness.run_steps(3);
        assert_eq!(harness.state().chosen.len(), 1, "{label}");
    }
}

/// Nor on the button of another state in the same place.
#[tokio::test]
async fn a_press_for_an_old_state_does_nothing_on_the_new_one() {
    let mut harness = alone(vec2(800.0, 300.0), card(1, "flow", CardState::DraftWaiting));
    let at = button(&harness, OPEN_IN_WINDOW).right_center() - vec2(20.0, 0.0);
    harness.hover_at(at);
    harness.run_steps(2);
    harness.input_mut().events.push(click(at, true));
    harness.run_steps(1);
    harness.state_mut().card.state = CardState::DraftOpened;
    harness.run_steps(1);
    assert!(button(&harness, SHOW).contains(at));
    harness.input_mut().events.push(click(at, false));
    harness.run_steps(3);
    assert_eq!(harness.state().chosen, []);
}

// ------------------------------------------------------------- the transcript

struct Transcript {
    app: App,
    view: MessagesView,
}

/// A transcript with `count` messages in a pane of this size.
fn transcript(size: Vec2, count: usize) -> Harness<'static, Transcript> {
    let mut app = support::make_app();
    app.session.messages = (0..count)
        .map(|i| Message::assistant_text("s1", format!("message {i}.")))
        .collect();
    let view = MessagesView::default();
    let mut harness = Harness::builder()
        .with_size(size)
        .with_max_steps(64)
        .build_ui_state(
            |ui, state: &mut Transcript| {
                let palette = palette_for(&state.app, ui.ctx());
                state.view.show(ui, &mut state.app, &palette);
                state.view.apply_actions(ui.ctx(), &mut state.app);
            },
            Transcript { app, view },
        );
    harness.run();
    harness
}

impl Transcript {
    /// Adds a card after the message `after`, or after one that is not there.
    fn add(&mut self, number: u64, state: CardState, after: Option<usize>) {
        let mut card = card(number, &format!("flow-{number}"), state);
        let message = after.and_then(|at| self.app.session.messages.get(at));
        card.anchor = message.map(|message| message.id.clone());
        self.app.session.workflow_cards.push(card);
    }
}

fn top<S>(harness: &Harness<'_, S>, text: &str) -> f32 {
    harness.get_by_label_contains(text).rect().top()
}

/// Checks that these texts are below each other in this order.
fn assert_order<S>(harness: &Harness<'_, S>, texts: &[&str], when: &str) {
    let tops: Vec<f32> = texts.iter().map(|text| top(harness, text)).collect();
    assert!(
        tops.is_sorted_by(|a, b| a < b),
        "{when}: {texts:?} {tops:?}"
    );
}

#[tokio::test]
async fn the_card_stays_after_its_message() {
    let mut harness = transcript(vec2(800.0, 900.0), 2);
    let state = harness.state_mut();
    state.add(1, CardState::DraftReplaced, Some(1));
    state.add(2, CardState::DraftWaiting, Some(1));
    harness.run();
    let order = ["message 0", "message 1", "flow-1", "flow-2"];
    assert_order(&harness, &order, "at first");

    let more = Message::assistant_text("s1", "message 2.");
    harness.state_mut().app.session.messages.push(more);
    harness.run();
    let order = ["message 0", "message 1", "flow-1", "flow-2", "message 2"];
    assert_order(&harness, &order, "with another message");

    // However the messages are grouped.
    for verbosity in [Verbosity::High, Verbosity::Medium, Verbosity::Low] {
        harness.state_mut().app.transcript_prefs.verbosity = verbosity;
        harness.run();
        assert_order(&harness, &order, "grouped otherwise");
    }
}

/// As after `/undo`, `/clear` or compacting.
#[tokio::test]
async fn a_card_without_its_message_is_at_the_top() {
    let mut harness = transcript(vec2(800.0, 900.0), 6);
    let state = harness.state_mut();
    for number in 1..=5 {
        state.add(number, CardState::DraftReplaced, Some(number as usize));
    }
    state.add(6, CardState::DraftWaiting, None);
    harness.run();
    assert_order(
        &harness,
        &["flow-6", "message 0", "message 1", "flow-1"],
        "",
    );

    harness.state_mut().app.session.messages.truncate(1);
    let all = [
        "flow-1",
        "flow-2",
        "flow-3",
        "flow-4",
        "flow-5",
        "flow-6",
        "message 0",
    ];
    for _ in 0..10 {
        harness.step();
        harness.step();
        assert_order(&harness, &all, "their messages are gone");
    }

    harness.state_mut().app.session.messages.clear();
    harness.run();
    assert_order(&harness, &all[..6], "all messages are gone");
    let place = button(&harness, DISCARD);
    assert!(place.is_positive());
    assert!(
        !is_empty_session(&harness.state().app),
        "no welcome over it"
    );
}

/// How far the message after the card is below the message before it.
fn room(harness: &Harness<'_, Transcript>) -> f32 {
    top(harness, "message 1.") - top(harness, "message 0.")
}

#[tokio::test]
async fn the_height_follows_the_card() {
    // The room in a transcript that was never anything else.
    let fresh = |size: Vec2, scale: f32, state: CardState, name: &str| {
        let mut harness = transcript(size, 2);
        harness.set_pixels_per_point(scale);
        harness.state_mut().add(1, state, Some(0));
        harness.state_mut().app.session.workflow_cards[0].name = name.to_string();
        harness.run();
        room(&harness)
    };
    let (wide, narrow) = (vec2(900.0, 700.0), vec2(320.0, 700.0));
    let long = "a-long-name-".repeat(6);
    let mut harness = transcript(wide, 2);
    harness.state_mut().add(1, CardState::DraftWaiting, Some(0));
    harness.run();
    let waiting = room(&harness);

    let mut last = waiting;
    for (what, size, scale, state, name) in [
        ("state", wide, 1.0, CardState::DraftDiscarded, "flow"),
        ("width", narrow, 1.0, CardState::DraftDiscarded, "flow"),
        ("name", narrow, 1.0, CardState::DraftDiscarded, &*long),
        ("scale", narrow, 1.5, CardState::DraftWaiting, &*long),
    ] {
        harness.set_size(size);
        harness.set_pixels_per_point(scale);
        let card = &mut harness.state_mut().app.session.workflow_cards[0];
        card.state = state;
        card.name = name.to_string();
        harness.run();
        let now = room(&harness);
        let wanted = fresh(size, scale, state, name);
        assert!((now - wanted).abs() < 1.0, "{what}: {now} {wanted}");
        assert!((now - last).abs() > 5.0, "{what} changes it: {now}");
        last = now;
    }
}

/// In a narrow pane the sentence takes another line until the draft is saved.
#[test]
fn the_height_follows_what_is_open() {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let _enter = runtime.enter();
    let mut harness = transcript(vec2(320.0, 700.0), 2);
    let app = &mut harness.state_mut().app;
    let answer = drafting::draft(app, &sketch("a-sketch"));
    drafting::answered(app, &answer).expect("handed over");
    let more = Message::assistant_text("s1", "message 2.");
    app.session.messages.push(more);
    let room = |harness: &mut Harness<'_, Transcript>| {
        harness.run();
        top(harness, "message 2.") - top(harness, "message 1.")
    };
    let never_saved = room(&mut harness);
    assert!(harness.query_by_label(SHOW).is_some());
    let editor = &mut harness.state_mut().app.workflow_editor;
    let document = editor.document.as_mut().expect("the draft");
    document.mark_saved(document.text().to_string());
    let saved = room(&mut harness);
    assert!(saved < never_saved - 5.0, "{never_saved} {saved}");
    harness.state_mut().app.close_workflow_editor();
    let closed = room(&mut harness);
    assert!(closed < saved - 20.0, "{saved} {closed}");
}

#[tokio::test]
async fn a_card_that_arrives_moves_nothing() {
    let mut harness = transcript(vec2(800.0, 600.0), 300);
    // It follows its end.
    harness
        .state_mut()
        .add(1, CardState::DraftWaiting, Some(299));
    harness.run();
    let place = button(&harness, OPEN_IN_WINDOW);
    assert!(place.bottom() <= 600.0, "{place}");
    let more = Message::assistant_text("s1", "message 300.");
    harness.state_mut().app.session.messages.push(more);
    harness.run();
    assert!(top(&harness, "message 300.") < 600.0);

    // Scrolled up, it stays where it is.
    harness.hover_at(egui::pos2(400.0, 300.0));
    harness.event(Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, 2000.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    });
    harness.run();
    let first = |harness: &Harness<'_, Transcript>| {
        let id = harness.state().view.first_visible_id().map(str::to_string);
        let messages = harness.query_all_by_label_contains("message ");
        let top = messages.map(|node| node.rect().top()).reduce(f32::min);
        (id, top)
    };
    let before = first(&harness);
    harness.state_mut().add(2, CardState::Proposed, Some(300));
    harness.run();
    assert_eq!(first(&harness), before);
    // Nor when one out of sight changes.
    for card in &mut harness.state_mut().app.session.workflow_cards {
        card.state = CardState::Ended;
    }
    harness.run();
    assert_eq!(first(&harness), before);
}

/// Tab also reaches a button that is only half in sight.
#[tokio::test]
async fn a_button_with_the_keyboard_is_in_sight() {
    let size = vec2(800.0, 90.0);
    let mut harness = transcript(size, 1);
    harness.state_mut().add(1, CardState::DraftWaiting, Some(0));
    harness.run();
    harness.hover_at(egui::pos2(400.0, 50.0));
    harness.event(Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, 500.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    });
    harness.run();
    let window = Rect::from_min_size(Pos2::ZERO, size);
    assert!(!window.contains_rect(button(&harness, DISCARD)));
    harness.get_by_role_and_label(Role::Button, DISCARD).focus();
    harness.run();
    let place = button(&harness, DISCARD);
    assert!(window.contains_rect(place), "{place}");
}

// ------------------------------------------------------------ the whole window

/// A workflow with one approval.
fn sketch(name: &str) -> Value {
    json!({
        "version": 1,
        "name": name,
        "steps": { "accept": { "type": "approval", "message": "Fine?" } },
        "links": [],
    })
}

/// Has the agent of the selected session hand over a draft. Returns the number of its
/// card.
fn draft(rig: &mut Rig, name: &str) -> u64 {
    let workflow = sketch(name);
    rig.act(|app| {
        let answer = drafting::draft(app, &workflow);
        drafting::answered(app, &answer).expect("handed over");
    });
    rig.steps(5);
    let app = rig.app();
    app.session.workflow_cards.last().expect("a card").number
}

/// Has it propose another description for the workflow in the main tab.
fn propose(rig: &mut Rig) {
    let (name, text) = {
        let document = rig.document();
        (document.file().name.clone(), document.text().to_string())
    };
    let changes = json!([{ "op": "set_description", "text": "faster" }]);
    rig.act(|app| {
        let answer = drafting::propose(app, &name, &text, &changes);
        drafting::answered(app, &answer).expect("handed over");
    });
    rig.steps(5);
}

fn shows(rig: &Rig, text: &str) -> bool {
    rig.harness.query_all_by_label(text).next().is_some()
}

fn has_button(rig: &Rig, label: &str) -> bool {
    let mut buttons = rig.harness.query_all_by_role_and_label(Role::Button, label);
    buttons.next().is_some()
}

fn press(rig: &mut Rig, label: &str) {
    rig.harness
        .get_by_role_and_label(Role::Button, label)
        .click();
    rig.steps(5);
}

fn states(rig: &Rig) -> Vec<CardState> {
    let app = rig.app();
    let cards = app.session.workflow_cards.iter();
    cards.map(|card| card.state).collect()
}

fn prompt_has_focus(rig: &Rig) -> bool {
    let mut prompts = rig
        .harness
        .query_all_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL);
    prompts.any(|node| node.is_focused())
}

/// A window with a workflow beside the transcript, so that a draft waits.
fn busy() -> Rig {
    let mut rig = rig_with(&beside());
    open_sessions(&mut rig, ["a"]);
    rig.open_flow();
    rig
}

/// Presses Tab until the button with this label has the focus.
fn tab_to(rig: &mut Rig, label: &str) {
    for _ in 0..120 {
        let buttons = rig.harness.query_all_by_role_and_label(Role::Button, label);
        if buttons.into_iter().any(|node| node.is_focused()) {
            return;
        }
        rig.press_with(Modifiers::NONE, Key::Tab);
    }
    panic!("Tab never reached {label}");
}

#[test]
fn open_in_a_window_by_mouse_and_by_keyboard() {
    for by_mouse in [true, false] {
        let mut rig = busy();
        draft(&mut rig, "sketch");
        assert_eq!(states(&rig), [CardState::DraftWaiting]);
        assert!(shows(&rig, &waits("sketch")));
        assert!(!has_button(&rig, SHOW));
        if by_mouse {
            press(&mut rig, OPEN_IN_WINDOW);
        } else {
            rig.harness
                .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
                .focus();
            rig.steps(2);
            rig.type_text("unsent");
            tab_to(&mut rig, OPEN_IN_WINDOW);
            rig.press_with(Modifiers::NONE, Key::Enter);
        }
        rig.steps(5);
        assert_eq!(states(&rig), [CardState::DraftOpened]);
        assert!(shows(&rig, &opened("sketch")));
        assert!(!has_button(&rig, OPEN_IN_WINDOW) && !has_button(&rig, DISCARD));
        let window = rig.last_workflow_window();
        assert_eq!(rig.read_in(&window, |it| it.file().name.clone()), "sketch");
        assert_eq!(rig.document().file().name, "flow", "the tab keeps its own");
        assert!(rig.windows.open().contains(&viewport_id(&window)));
        assert!(rig.windows.has_label(viewport_id(&window), SAVE));
        if !by_mouse {
            let text = opened("sketch");
            assert!(rig.harness.get_by_label(&text).is_focused());
            // It sends nothing, and what is typed goes to the prompt.
            // Without a provider the App would only say so.
            rig.press_with(Modifiers::NONE, Key::Enter);
            rig.press_with(Modifiers::NONE, Key::Space);
            assert_ne!(rig.app().status, NO_PROVIDER);
            assert_eq!(rig.app().session.input, "unsent");
            assert_eq!(rig.app().session.messages.len(), 1);
            rig.type_text("!");
            assert_eq!(rig.app().session.input, "unsent!");
            assert!(prompt_has_focus(&rig));
        }
    }
}

#[test]
fn discard_by_mouse_and_by_keyboard() {
    for by_mouse in [true, false] {
        let mut rig = busy();
        draft(&mut rig, "sketch");
        if by_mouse {
            press(&mut rig, DISCARD);
        } else {
            tab_to(&mut rig, DISCARD);
            rig.press_with(Modifiers::NONE, Key::Space);
            let text = "The draft of the workflow sketch was discarded.";
            assert!(rig.harness.get_by_label(text).is_focused());
        }
        assert_eq!(states(&rig), [CardState::DraftDiscarded]);
        assert_eq!(rig.app().workflow_windows().len(), 0);
        assert_eq!(rig.app().session.input, "");
    }
}

/// The other decision comes to the place of the first.
#[test]
fn a_new_draft_takes_no_press_for_the_old_one() {
    let mut rig = busy();
    draft(&mut rig, "sketch");
    tab_to(&mut rig, DISCARD);
    draft(&mut rig, "sketch");
    let both = [CardState::DraftReplaced, CardState::DraftWaiting];
    assert_eq!(states(&rig), both);
    let text = "The draft of the workflow sketch was replaced.";
    assert!(rig.harness.get_by_label(text).is_focused());
    rig.press_with(Modifiers::NONE, Key::Enter);
    assert_eq!(states(&rig), both);
}

#[test]
fn a_card_takes_neither_the_keyboard_nor_the_front() {
    let mut rig = window();
    open_sessions(&mut rig, ["a"]);
    rig.type_text("hel");
    assert!(prompt_has_focus(&rig));
    draft(&mut rig, "sketch");
    assert_eq!(states(&rig), [CardState::DraftOpened]);
    propose(&mut rig);
    assert_eq!(states(&rig), [CardState::DraftOpened, CardState::Proposed]);
    draft(&mut rig, "other");
    assert_eq!(states(&rig)[2], CardState::DraftWaiting);
    assert_eq!(rig.state_of(PaneId::Messages), PanelState::Front);
    assert!(prompt_has_focus(&rig));
    rig.type_text("lo");
    assert_eq!(rig.app().session.input, "hello");
}

#[test]
fn show_brings_the_window_or_the_tab_to_the_front() {
    let mut rig = window();
    open_sessions(&mut rig, ["a"]);
    draft(&mut rig, "sketch");
    assert_ne!(rig.state_of(PaneId::Workflow), PanelState::Front);
    press(&mut rig, SHOW);
    assert_eq!(rig.state_of(PaneId::Workflow), PanelState::Front);

    // In a window of its own.
    let window = rig.tear_off_workflow();
    rig.press_with(Modifiers::ALT, Key::Num1);
    rig.steps(3);
    assert_eq!(rig.state_of(PaneId::Messages), PanelState::Front);
    rig.windows.commands(viewport_id(&window));
    press(&mut rig, SHOW);
    assert_eq!(rig.times_raised(viewport_id(&window)), 1);
    assert_eq!(rig.state_of(PaneId::Messages), PanelState::Front);

    // By keyboard, too.
    tab_to(&mut rig, SHOW);
    rig.press_with(Modifiers::NONE, Key::Enter);
    assert_eq!(rig.times_raised(viewport_id(&window)), 1);
}

#[test]
fn show_goes_with_what_it_shows() {
    let mut rig = window();
    open_sessions(&mut rig, ["a"]);
    draft(&mut rig, "sketch");
    propose(&mut rig);
    let shown = |rig: &Rig| {
        let buttons = rig.harness.query_all_by_role_and_label(Role::Button, SHOW);
        buttons.count()
    };
    assert_eq!(shown(&rig), 2, "the draft and the proposal");
    let number = rig.app().session.workflow_cards[1].number;
    rig.act(|app| assert!(app.refuse_workflow_proposal(number)));
    rig.steps(3);
    assert_eq!(shown(&rig), 1);
    // Another workflow in its place.
    rig.act(|app| {
        app.close_workflow_editor();
        app.answer_workflow_question(Answer::Discard);
    });
    rig.steps(5);
    assert_eq!(shown(&rig), 0);
    assert!(shows(&rig, &drafted("sketch")));
}

#[test]
fn a_draft_is_not_saved_only_until_it_is() {
    let mut rig = rig_with(&beside());
    open_sessions(&mut rig, ["a"]);
    draft(&mut rig, "sketch");
    assert!(shows(&rig, &opened("sketch")));
    press(&mut rig, SAVE);
    rig.step_until("it is saved", |app| {
        let document = app.workflow_editor.document.as_ref();
        document.is_some_and(|it| !it.is_unsaved())
    });
    assert!(shows(&rig, &drafted("sketch")) && !shows(&rig, &opened("sketch")));
    assert!(has_button(&rig, SHOW), "it is still open");
    rig.act(App::close_workflow_editor);
    rig.steps(5);
    assert!(shows(&rig, &drafted("sketch")));
    assert!(!has_button(&rig, SHOW));
}

/// The name was free when the draft came, and is not when the person wants to open it.
#[test]
fn a_draft_whose_name_was_opened_meanwhile_goes_on_waiting() {
    for by_mouse in [true, false] {
        let mut rig = busy();
        draft(&mut rig, "sketch");
        rig.write_workflow("sketch");
        rig.open_workflow("sketch");
        if by_mouse {
            press(&mut rig, OPEN_IN_WINDOW);
        } else {
            tab_to(&mut rig, OPEN_IN_WINDOW);
            rig.press_with(Modifiers::NONE, Key::Enter);
            let open = rig
                .harness
                .get_by_role_and_label(Role::Button, OPEN_IN_WINDOW);
            assert!(open.is_focused(), "the keyboard stays where it was");
        }
        let why = "A workflow named `sketch` is open already. \
                   Close it first, or discard the draft.";
        assert_eq!(rig.app().status, why);
        let mut lines = rig.harness.query_all_by_label_contains(why);
        assert!(lines.next().is_some(), "the status line says so");
        drop(lines);
        assert_eq!(states(&rig), [CardState::DraftWaiting]);
        assert!(shows(&rig, &waits("sketch")));
        assert!(has_button(&rig, OPEN_IN_WINDOW) && has_button(&rig, DISCARD));
        assert_eq!(rig.app().workflow_windows().len(), 0);
    }
}

#[test]
fn in_a_session_window() {
    let mut rig = window();
    let [a, b] = open_sessions(&mut rig, ["a", "b"]);
    rig.open_flow();
    select(&mut rig, &a);
    draft(&mut rig, "sketch");
    draft(&mut rig, "sketch-2");
    let window = rig.tear_off_session(&a);
    select(&mut rig, &b);
    let id = viewport_id(&window);
    assert!(rig.windows.has_label(id, &waits("sketch-2")));
    assert!(!shows(&rig, &waits("sketch-2")), "not in the other session");
    let of_a = |rig: &Rig| view(rig, &a, |view| view.workflow_cards[1].state);

    rig.click_button_in(&window, OPEN_IN_WINDOW);
    rig.steps(5);
    assert_eq!(of_a(&rig), CardState::DraftOpened);
    assert!(rig.windows.has_label(id, &opened("sketch-2")));
    let WindowKey::Workflow(_) = rig.last_workflow_window() else {
        panic!("a window of a workflow");
    };
    let opened = rig.last_workflow_window();
    assert!(rig.windows.open().contains(&viewport_id(&opened)));
    assert_eq!(selected(&rig), Some(b), "the selected session stays");

    rig.windows.commands(viewport_id(&opened));
    // Not the second click of a double click.
    rig.steps(60);
    rig.click_button_in(&window, SHOW);
    rig.steps(3);
    assert_eq!(rig.times_raised(viewport_id(&opened)), 1);
}

/// The tab is in another window than the transcript.
#[test]
fn show_in_a_session_window_calls_the_main_window() {
    let mut rig = window();
    let [a, b] = open_sessions(&mut rig, ["a", "b"]);
    select(&mut rig, &a);
    draft(&mut rig, "sketch");
    let window = rig.tear_off_session(&a);
    select(&mut rig, &b);
    assert_ne!(rig.state_of(PaneId::Workflow), PanelState::Front);
    rig.times_raised(ViewportId::ROOT);
    rig.click_button_in(&window, SHOW);
    rig.steps(5);
    assert_eq!(rig.state_of(PaneId::Workflow), PanelState::Front);
    assert!(rig.times_raised(ViewportId::ROOT) >= 1);
}

/// Only a frame of the main window opens another one, and it may be minimized.
#[test]
fn a_new_window_calls_the_main_window() {
    let mut rig = window();
    let [a, b] = open_sessions(&mut rig, ["a", "b"]);
    rig.open_flow();
    select(&mut rig, &a);
    draft(&mut rig, "sketch");
    let window = rig.tear_off_session(&a);
    select(&mut rig, &b);
    let id = viewport_id(&window);
    rig.windows.set_focused(id, true);
    rig.steps(3);
    rig.times_raised(ViewportId::ROOT);
    rig.windows.click_role(id, Role::Button, OPEN_IN_WINDOW);
    rig.wait_without_main();
    let opened = viewport_id(rig.last_workflow_window());
    assert!(!rig.windows.open().contains(&opened));
    assert_eq!(rig.times_raised(ViewportId::ROOT), 1);
    rig.steps(3);
    assert!(rig.windows.open().contains(&opened));
}
