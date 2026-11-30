//! Tests for reaching and operating the widget from the keyboard (spec
//! `userquestion` FR-023).
//!
//! The widget adds no window-wide chord and intercepts nothing at window scope
//! (FR-016, FR-027). Instead its controls are ordinary focusable widgets, so
//! `Tab` and `Shift+Tab` walk them in draw order - the option rows, then
//! `Select` or `Submit`, then `Dismiss` - and `Enter` (or `Space`) activates the
//! one that holds the focus, exactly as a click does.
//!
//! Two things are asserted here that a click-only test cannot see:
//!
//! - every control is a stop on that walk, and the question text and the
//!   transcript node are not, so a keyboard reader reaches the answering
//!   controls without tabbing through static text;
//! - a press that navigates or activates belongs to the focused control, so it
//!   does not also run the window-wide action bound to the same chord. `Tab`
//!   cycles agents by default and `Enter` sends the prompt's draft; neither may
//!   fire while focus is inside the widget (TC-012).
//!
//! These draw the transcript directly and run `PromptInput::prepare` first, as
//! the shell does, so the focus the key router is given is the one the real
//! frame gives it.

#[path = "support/mod.rs"]
mod support;

use codemason_agent::event::Event;
use codemason_app_core::app::{
    App, PendingQuestion, QUESTION_ANSWER_DELAY, QuestionOutcome, QuestionRequest,
};
use codemason_app_core::input_event::{Key, KeyInput, Modifiers};
use codemason_gui::keys::{Focus, KeyRouter, default_keymap};
use codemason_gui::palette::palette_for;
use codemason_gui::panels::messages::MessagesView;
use codemason_gui::panels::prompt::{PromptInput, prompt_ui};
use codemason_gui::panels::question_widget::{
    ANSWER_LABEL, DISMISS, SELECT_OPTION, SUBMIT, holds_keyboard,
};
use craft_keymap::Platform;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// The focused session's id.
const SESSION: &str = "session-question-keyboard";

/// The app, the view under test and the prompt's pre-router input handling, as
/// one kittest state.
struct State {
    app: App,
    view: MessagesView,
    prompt: PromptInput,
    /// The focus `PromptInput::prepare` reported on the last frame.
    focus: Option<Focus>,
}

/// A harness that draws the transcript of the app and, before it, prepares the
/// prompt's input exactly as the shell does, recording the focus it reports.
fn harness(app: App) -> Harness<'static, State> {
    Harness::builder()
        .with_size(egui::vec2(1000.0, 900.0))
        .with_max_steps(64)
        .build_ui_state(
            |ui, state: &mut State| {
                state.focus = Some(state.prompt.prepare(ui.ctx(), &mut state.app));
                let palette = palette_for(&state.app, ui.ctx());
                // The prompt is drawn, so a typed letter has a place to land:
                // that is what FR-023's "the prompt never fires" is measured
                // against.
                prompt_ui(ui, &mut state.app);
                state.view.show(ui, &mut state.app, &palette);
                // The shell publishes the widget's choice on the same frame, so
                // a key-driven answer settles the question exactly as a click
                // does (FR-004, FR-009, FR-011).
                state.view.apply_actions(ui.ctx(), &mut state.app);
            },
            State {
                app,
                view: MessagesView::default(),
                prompt: PromptInput::default(),
                focus: None,
            },
        )
}

/// An app whose focused session is [`SESSION`] and whose clock is frozen, so
/// the answer delay is deterministic.
fn app() -> App {
    let mut app = support::make_app();
    app.session.session_id = Some(SESSION.to_string());
    app.advance_permission_clock_for_tests(std::time::Duration::ZERO);
    app
}

/// A pending question: `id`, its text and its options (free text when empty).
fn question(id: &str, text: &str, options: &[&str]) -> PendingQuestion {
    PendingQuestion::new(QuestionRequest {
        id: id.to_string(),
        session_id: SESSION.to_string(),
        question: text.to_string(),
        options: options.iter().map(|o| (*o).to_string()).collect(),
        default_index: (!options.is_empty()).then_some(0),
        expire_at_ms: None,
        secret: false,
    })
}

/// Draw the queue once so app-core stamps each question's answer delay, let it
/// elapse, then draw again so the controls can answer (FR-018). Nothing sleeps.
fn wait_answerable(harness: &mut Harness<'static, State>) {
    harness.run();
    harness
        .state_mut()
        .app
        .advance_permission_clock_for_tests(QUESTION_ANSWER_DELAY);
    harness.run();
}

/// A press (or release) of `key` with `mods`.
fn key_event(key: egui::Key, mods: egui::Modifiers, pressed: bool) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers: mods,
    }
}

/// Send one press of `key` (with `mods`) and draw the frame.
fn press(harness: &mut Harness<'static, State>, key: egui::Key, mods: egui::Modifiers) {
    harness
        .input_mut()
        .events
        .extend([key_event(key, mods, true), key_event(key, mods, false)]);
    harness.run();
}

/// Whether the control labelled `label` holds the keyboard focus.
fn focused(harness: &Harness<'static, State>, label: &str) -> bool {
    harness.get_by_label(label).is_focused()
}

/// Drain `bus` into the `(request_id, response)` pairs it answered with.
fn answered(bus: &mut tokio::sync::broadcast::Receiver<Event>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    while let Ok(event) = bus.try_recv() {
        if let Event::QuestionAnswered {
            request_id,
            response,
            ..
        } = event
        {
            out.push((request_id, response));
        }
    }
    out
}

/// Drain `bus` and report whether it carried any answer at all.
fn any_answer(bus: &mut tokio::sync::broadcast::Receiver<Event>) -> bool {
    let mut seen = false;
    while let Ok(event) = bus.try_recv() {
        if matches!(event, Event::QuestionAnswered { .. }) {
            seen = true;
        }
    }
    seen
}

/// The focus the last frame reported to the key router.
fn last_focus(harness: &Harness<'static, State>) -> Focus {
    harness
        .state()
        .focus
        .expect("prepare ran on the last frame")
}

// ---------------------------------------------------------------------------
// The controls are in the Tab order, in draw order
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_every_control_is_a_tab_stop_in_draw_order() {
    let mut app = app();
    app.session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    // The option rows are the first two stops, then the answering control and
    // the dismissing one (FR-023).
    harness.get_by_label("pytest").focus();
    harness.run();
    assert!(focused(&harness, "pytest"), "precondition: the first row");

    press(&mut harness, egui::Key::Tab, egui::Modifiers::NONE);
    assert!(
        focused(&harness, "jest"),
        "Tab walks to the next option row"
    );

    press(&mut harness, egui::Key::Tab, egui::Modifiers::NONE);
    assert!(
        focused(&harness, SELECT_OPTION),
        "then the answering control"
    );

    press(&mut harness, egui::Key::Tab, egui::Modifiers::NONE);
    assert!(
        focused(&harness, DISMISS),
        "and last the dismissing control"
    );
}

#[tokio::test]
async fn test_shift_tab_walks_the_controls_backwards() {
    let mut app = app();
    app.session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    harness.get_by_label(DISMISS).focus();
    harness.run();
    assert!(focused(&harness, DISMISS), "precondition: the last control");

    press(&mut harness, egui::Key::Tab, egui::Modifiers::SHIFT);
    assert!(
        focused(&harness, SELECT_OPTION),
        "Shift+Tab goes back one control"
    );

    press(&mut harness, egui::Key::Tab, egui::Modifiers::SHIFT);
    assert!(focused(&harness, "jest"), "and then to the option rows");
}

#[tokio::test]
async fn test_a_free_text_question_offers_its_field_then_its_buttons() {
    let mut app = app();
    app.session
        .questions
        .push(question("q-1", "What name?", &[]));
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    // The answer field is a Tab stop, not a click-only target, and the two
    // controls follow it (FR-023).
    harness.get_by_label(ANSWER_LABEL).focus();
    harness.run();
    assert!(focused(&harness, ANSWER_LABEL), "the field is a Tab stop");

    press(&mut harness, egui::Key::Tab, egui::Modifiers::NONE);
    assert!(focused(&harness, SUBMIT), "then Submit");

    press(&mut harness, egui::Key::Tab, egui::Modifiers::NONE);
    assert!(focused(&harness, DISMISS), "then Dismiss");
}

#[tokio::test]
async fn test_the_question_text_and_the_transcript_are_not_tab_stops() {
    let mut app = app();
    app.session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    // Static text is read, not operated, so a keyboard reader never tabs
    // through it to reach the controls (FR-023).
    let question = harness.get_by_label_contains("Which framework?");
    question.focus();
    harness.run();
    assert!(
        !harness
            .get_by_label_contains("Which framework?")
            .is_focused(),
        "the question text takes no focus"
    );
    // The transcript's own node is hover-only, so the widget is reached from the
    // prompt, not through the transcript frame.
    let transcript = harness.get_by_role_and_label(Role::Log, "Messages");
    transcript.focus();
    harness.run();
    assert!(
        !harness
            .get_by_role_and_label(Role::Log, "Messages")
            .is_focused(),
        "the transcript takes no focus"
    );
}

// ---------------------------------------------------------------------------
// Enter activates the focused control, as a click does
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_enter_on_a_focused_option_row_selects_it() {
    let mut app = app();
    app.session.questions.push(question(
        "q-1",
        "Which framework?",
        &["pytest", "jest", "junit"],
    ));
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    harness.get_by_label("jest").focus();
    harness.run();
    press(&mut harness, egui::Key::Enter, egui::Modifiers::NONE);

    // Enter selects the focused row exactly as a click on it would: the
    // question's own selection moves and nothing is answered yet (FR-023,
    // FR-010). The selection lives in the widget's per-question state, so it is
    // asserted where the reader sees it - the row's own selected state.
    assert_eq!(
        harness.state().app.session.questions.len(),
        1,
        "selecting a row answers nothing"
    );
    assert_eq!(
        harness.get_by_label("jest").accesskit_node().is_selected(),
        Some(true),
        "Enter selected jest"
    );
    assert_ne!(
        harness
            .get_by_label("pytest")
            .accesskit_node()
            .is_selected(),
        Some(true),
        "and moved the selection off the marked default"
    );
}

#[tokio::test]
async fn test_enter_on_select_answers_with_the_selected_option() {
    let mut app = app();
    let mut bus = app.event_bus.subscribe();
    app.session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    // As TC-012 reads it: `Enter` selects the second row, `Tab` reaches Select,
    // `Enter` submits.
    harness.get_by_label("jest").focus();
    harness.run();
    press(&mut harness, egui::Key::Enter, egui::Modifiers::NONE);
    press(&mut harness, egui::Key::Tab, egui::Modifiers::NONE);
    assert!(focused(&harness, SELECT_OPTION), "Tab reached Select");
    // One press per frame, as a person types them: egui decides where Tab moves
    // the focus when a frame begins, so an Enter in the same frame would press
    // the control the reader was on before the move.
    press(&mut harness, egui::Key::Enter, egui::Modifiers::NONE);

    assert_eq!(
        answered(&mut bus),
        vec![("q-1".to_string(), "jest".to_string())],
        "Enter on Select published the highlighted option"
    );
    let app = &harness.state().app;
    assert!(app.session.questions.is_empty(), "the question settled");
    assert_eq!(
        app.session.settled_questions.first().map(|s| s.outcome),
        Some(QuestionOutcome::Answered)
    );
}

#[tokio::test]
async fn test_enter_on_dismiss_settles_the_question_as_dismissed() {
    let mut app = app();
    let mut bus = app.event_bus.subscribe();
    app.session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    harness.get_by_label(DISMISS).focus();
    harness.run();
    press(&mut harness, egui::Key::Enter, egui::Modifiers::NONE);

    assert!(any_answer(&mut bus), "Dismiss answered the question");
    assert_eq!(
        harness
            .state()
            .app
            .session
            .settled_questions
            .first()
            .map(|s| s.outcome),
        Some(QuestionOutcome::Dismissed),
        "Enter on Dismiss settles it as dismissed"
    );
}

#[tokio::test]
async fn test_enter_on_submit_answers_a_free_text_question() {
    let mut app = app();
    let mut bus = app.event_bus.subscribe();
    app.session
        .questions
        .push(question("q-1", "What name?", &[]));
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    // The draft is this question's own; typing it into the field is how a reader
    // enters it (FR-021), and Submit is then reached by `Tab` and pressed with
    // `Enter` (FR-023).
    harness.get_by_label(ANSWER_LABEL).focus();
    harness.run();
    harness
        .input_mut()
        .events
        .push(egui::Event::Text("inline-widget-demo".to_string()));
    harness.run();
    harness.get_by_label(SUBMIT).focus();
    harness.run();
    press(&mut harness, egui::Key::Enter, egui::Modifiers::NONE);

    assert_eq!(
        answered(&mut bus),
        vec![("q-1".to_string(), "inline-widget-demo".to_string())],
        "Enter on Submit sent the typed draft"
    );
}

#[tokio::test]
async fn test_the_answer_delay_gates_the_keyboard_as_it_gates_a_click() {
    let mut app = app();
    let mut bus = app.event_bus.subscribe();
    app.session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut harness = harness(app);
    // One frame only: the question has just appeared, so its controls are drawn
    // disabled and cannot be focused, let alone answer it (FR-018).
    harness.run();

    assert!(
        harness.query_by_label(SELECT_OPTION).is_some(),
        "precondition: the widget is drawn"
    );
    press(&mut harness, egui::Key::Enter, egui::Modifiers::NONE);

    assert!(
        !any_answer(&mut bus),
        "an Enter aimed at a question that has just appeared answers nothing"
    );
    assert_eq!(
        harness.state().app.session.questions.len(),
        1,
        "the question is still pending"
    );
}

// ---------------------------------------------------------------------------
// The focus the router is given
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_a_focused_widget_control_reports_the_question_widget_focus() {
    let mut app = app();
    app.session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    // Nothing holds the keyboard, so the widget takes no key at window scope
    // (FR-016, FR-027).
    assert!(
        holds_keyboard(&harness.ctx).is_none(),
        "an unfocused widget owns no key"
    );
    assert!(
        !matches!(last_focus(&harness), Focus::Widget { .. }),
        "and the prompt keeps its ordinary focus report"
    );

    harness.get_by_label(SELECT_OPTION).focus();
    harness.run();
    assert_eq!(
        holds_keyboard(&harness.ctx).as_deref(),
        Some("q-1"),
        "the focused control names the question it belongs to"
    );
    // The prompt reports it as a focused widget, which is the focus under which
    // the router forwards no press to the App, so the widget keeps its own keys
    // (FR-023).
    assert!(
        matches!(last_focus(&harness), Focus::Widget { .. }),
        "the shell's focus report is the widget's: {:?}",
        last_focus(&harness)
    );
}

#[tokio::test]
async fn test_the_router_forwards_nothing_while_a_widget_control_has_the_keyboard() {
    // The same frame's report goes to the router, which is what decides whether
    // `Tab` also cycles agents and `Enter` also sends the prompt. Under the
    // widget's reported focus every one of those presses reaches no window-wide
    // action; under the focus the prompt reports with no widget control focused
    // they all do.
    const PRESSES: [(egui::Key, egui::Modifiers); 4] = [
        (egui::Key::Tab, egui::Modifiers::NONE),
        (egui::Key::Tab, egui::Modifiers::SHIFT),
        (egui::Key::Enter, egui::Modifiers::NONE),
        (egui::Key::Space, egui::Modifiers::NONE),
    ];

    let mut focused_app = app();
    focused_app
        .session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut focused_harness = harness(focused_app);
    wait_answerable(&mut focused_harness);
    focused_harness.get_by_label(SELECT_OPTION).focus();
    focused_harness.run();

    let widget_focus = last_focus(&focused_harness);
    assert!(
        matches!(widget_focus, Focus::Widget { .. }),
        "precondition: the widget's control holds the keyboard"
    );
    for (key, mods) in PRESSES {
        let (keys, kept) = route(widget_focus, key, mods);
        assert!(
            keys.is_empty(),
            "{key:?} with {mods:?} reached the App under the widget's focus: {keys:?}"
        );
        assert_eq!(kept, 1, "{key:?} stays in egui's input for the widget");
    }

    // Unfocused, the prompt reports no particular focus and the same presses do
    // run their window-wide action, so the widget is what made the difference.
    let mut unfocused_app = app();
    unfocused_app
        .session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut unfocused_harness = harness(unfocused_app);
    wait_answerable(&mut unfocused_harness);
    assert!(
        !matches!(last_focus(&unfocused_harness), Focus::Widget { .. }),
        "precondition: no widget control holds the keyboard"
    );
    let (keys, _) = route(Focus::Elsewhere, egui::Key::Tab, egui::Modifiers::NONE);
    assert_eq!(
        keys,
        vec![KeyInput {
            key: Key::Tab,
            mods: Modifiers::NONE,
        }],
        "unfocused, Tab is the window-wide agent cycle"
    );
}

#[tokio::test]
async fn test_typing_still_reaches_the_prompt_from_a_focused_control() {
    let mut app = app();
    app.session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    // A focused button keeps no typing: the prompt takes it, as it does from any
    // focused button, so a question pending in the transcript never makes the
    // window unauthorable (FR-017).
    harness.get_by_label(SELECT_OPTION).focus();
    harness.run();
    harness
        .input_mut()
        .events
        .extend([key_event(egui::Key::A, egui::Modifiers::NONE, true)]);
    harness
        .input_mut()
        .events
        .push(egui::Event::Text("a".to_string()));
    harness.run();

    assert_eq!(
        harness.state().app.session.input,
        "a",
        "the prompt took the typed letter"
    );
}

// ---------------------------------------------------------------------------
// The router keeps the widget's presses and forwards everything else
// ---------------------------------------------------------------------------

/// Route one press of `key` (with `mods`) under `focus`.
fn route(focus: Focus, key: egui::Key, mods: egui::Modifiers) -> (Vec<KeyInput>, usize) {
    let mut router = KeyRouter::new(default_keymap(Platform::Linux));
    let mut input = egui::InputState::default();
    input.modifiers = mods;
    input.events = vec![key_event(key, mods, true)];
    let keys = router.route(&mut input, focus);
    (keys, input.events.len())
}

/// The widget's focus, with no text selection: a focused inline question
/// control is reported as [`Focus::Widget`].
const WIDGET: Focus = Focus::Widget {
    has_selection: false,
};

#[test]
fn test_the_router_keeps_the_widget_keys_when_its_control_is_focused() {
    // The same presses under the widget's focus and under no focus at all: the
    // first keep their own event, the second run the bound command and are
    // removed from egui's input.
    let (keys, kept) = route(WIDGET, egui::Key::Tab, egui::Modifiers::NONE);
    assert!(
        keys.is_empty(),
        "the widget's Tab runs no window-wide action: {keys:?}"
    );
    assert_eq!(kept, 1, "and stays in egui's input to move the focus");

    let (keys, kept) = route(WIDGET, egui::Key::Tab, egui::Modifiers::SHIFT);
    assert!(
        keys.is_empty(),
        "Shift+Tab walks the widget's controls too: {keys:?}"
    );
    assert_eq!(kept, 1, "and stays in egui's input");

    let (keys, kept) = route(Focus::Elsewhere, egui::Key::Tab, egui::Modifiers::NONE);
    assert_eq!(
        keys,
        vec![KeyInput {
            key: Key::Tab,
            mods: Modifiers::NONE,
        }],
        "outside the widget Tab is the window-wide agent cycle"
    );
    assert_eq!(kept, 1, "and its press is also left for egui");
}

#[test]
fn test_the_router_leaves_enter_and_space_to_the_widget() {
    for key in [egui::Key::Enter, egui::Key::Space] {
        let (keys, kept) = route(WIDGET, key, egui::Modifiers::NONE);
        assert!(
            keys.is_empty(),
            "{key:?} on a focused control runs no window-wide action: {keys:?}"
        );
        assert_eq!(kept, 1, "{key:?} stays in egui's input for the control");
    }
}

#[test]
fn test_the_router_still_forwards_escape_and_typed_text_from_the_widget() {
    // Esc keeps its ordinary meaning (it cancels nothing here, and never
    // answers or dismisses the question), so it reaches the App.
    let (keys, kept) = route(WIDGET, egui::Key::Escape, egui::Modifiers::NONE);
    assert_eq!(
        keys,
        vec![KeyInput {
            key: Key::Esc,
            mods: Modifiers::NONE,
        }],
        "Esc is not the widget's key"
    );
    assert_eq!(kept, 1, "and its press is left for egui as well");

    // A letter is not the widget's key either: where it goes is the prompt's
    // business (it takes the typing), not a window-wide action.
    let (keys, kept) = route(WIDGET, egui::Key::J, egui::Modifiers::NONE);
    assert!(
        keys.is_empty(),
        "a letter runs no window-wide action: {keys:?}"
    );
    assert_eq!(kept, 1, "and stays in egui's input for the prompt");
}

/// A whole Shell frame: the transcript, the dialog dispatch and app-core's key
/// handling, so a press is measured where it would really go.
#[test]
fn test_tab_on_a_widget_control_does_not_cycle_agents_in_a_real_frame() {
    // The whole-window `Tab` cycles agents. While a widget control has the
    // keyboard it must not (spec `userquestion` FR-023, FR-027): the press
    // moves the widget's focus and nothing else.
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app = {
        let _enter = runtime.enter();
        let mut app = support::make_app();
        app.session.session_id = Some(SESSION.to_string());
        app.advance_permission_clock_for_tests(std::time::Duration::ZERO);
        app
    };
    assert!(
        app.cycleable_agents.len() > 1,
        "the window-wide Tab has agents to cycle"
    );
    let (events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = codemason_app_core::log_channel::tui_log_channel(16);
    let shell = codemason_gui::Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1000.0, 800.0))
        .build_ui_state(
            |ui, shell: &mut codemason_gui::Shell| shell.update(ui),
            shell,
        );

    events_tx
        .send(Event::QuestionRequested {
            session_id: SESSION.to_string(),
            request_id: "q-tab".to_string(),
            question: "Pick one?".to_string(),
            options: vec!["one".to_string(), "two".to_string()],
            default_index: Some(0),
            secret: false,
        })
        .expect("send question");
    // First frame draws the widget and stamps the question's answer delay.
    harness.run();
    harness
        .state_mut()
        .app_mut()
        .advance_permission_clock_for_tests(QUESTION_ANSWER_DELAY);
    harness.run();

    // Focus the second option row, a widget control.
    harness.get_by_label("two").focus();
    harness.run();
    assert!(
        holds_keyboard(&harness.ctx).is_some(),
        "an option row has the keyboard, so the widget owns it"
    );
    let before = harness.state().app().session.current_agent_index;

    // Press Tab: the widget walks its own controls; the window-wide binding
    // must not also switch agents.
    let key = egui::Event::Key {
        key: egui::Key::Tab,
        physical_key: Some(egui::Key::Tab),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    let release = egui::Event::Key {
        key: egui::Key::Tab,
        physical_key: Some(egui::Key::Tab),
        pressed: false,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    harness.input_mut().events.extend([key, release]);
    harness.run();
    assert_eq!(
        harness.state().app().session.current_agent_index,
        before,
        "Tab with a widget control focused still cycled agents"
    );

    // CONTROL: with nothing in the widget focused, the same Tab does cycle
    // agents - so the assertion above is measuring the widget's focus and not
    // a Tab that never worked.
    let focused = harness
        .ctx
        .memory(|m| m.focused())
        .expect("a widget control had the keyboard");
    harness.ctx.memory_mut(|m| m.surrender_focus(focused));
    harness.run();
    assert!(
        holds_keyboard(&harness.ctx).is_none(),
        "the control gave the keyboard up"
    );
    let key = egui::Event::Key {
        key: egui::Key::Tab,
        physical_key: Some(egui::Key::Tab),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    let release = egui::Event::Key {
        key: egui::Key::Tab,
        physical_key: Some(egui::Key::Tab),
        pressed: false,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    harness.input_mut().events.extend([key, release]);
    harness.run();
    assert_ne!(
        harness.state().app().session.current_agent_index,
        before,
        "CONTROL: without the widget's focus the window-wide Tab cycles agents"
    );
}
