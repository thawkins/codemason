//! Tests for the inline plan-review widget and its place in the transcript.
//!
//! A plan awaiting review is drawn where it was proposed, in the transcript of
//! the session that produced it, so the reader can re-read the code above it
//! while deciding and the window stays non-modal. These tests assert:
//!
//! - the widget carries the plan body and one button per decision, and the
//!   decision travels through app-core's single resolution path
//!   (`App::resolve_plan_pending`) rather than a dialog;
//! - the widget is anchored directly after the message that carried the plan,
//!   and a settled record replaces it in place once it is decided, so the plan
//!   text and its record are never both drawn for one decision;
//! - the card holds no keyboard chord of its own: while one of its buttons has
//!   the focus the prompt keeps `Tab`/`Enter`, and a plan that has settled
//!   leaves no focus stop behind.

#[path = "support/mod.rs"]
mod support;

use codemason_agent::message::Message;
use codemason_app_core::app::{App, PlanApprovalState, PlanDecision, SettledPlan};
use codemason_gui::palette::palette_for;
use codemason_gui::panels::messages::MessagesView;
use codemason_gui::panels::plan_widget::{
    BUTTONS, PLAN_SETTLED_LABEL, PLAN_WAITING_LABEL, holds_keyboard,
};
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

/// The messages this file builds, with stable ids the anchors can name.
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

/// An app whose focused session holds `text` as the plan awaiting review,
/// anchored after the message `anchor`.
fn app_with_plan(text: &str, anchor: Option<&str>) -> App {
    let mut app = support::make_app();
    app.session.session_id = Some("s1".to_string());
    app.session.messages = messages("m", &["message one", "message two"]);
    app.session.plan_approval_pending = Some(PlanApprovalState {
        plan_text: text.to_string(),
        anchor: anchor.map(str::to_string),
    });
    app
}

#[tokio::test]
async fn test_a_pending_plan_draws_its_body_and_one_button_per_decision() {
    let mut harness = harness(app_with_plan("1. Read the code", None));
    harness.run();

    // The widget is drawn, and it is the whole footprint of that plan: nothing
    // is settled yet, so no record accompanies it.
    assert_eq!(harness.state().view.plan_count(), 1);
    assert_eq!(harness.state().view.settled_plan_count(), 0);
    harness.get_by_label(PLAN_WAITING_LABEL);
    harness.get_by_label_contains("Read the code");
    for (label, _, _) in BUTTONS {
        harness.get_by_label(label);
    }
    // It is a transcript block, not a message: the message heights cover
    // exactly the two messages.
    assert_eq!(harness.state().view.message_heights().len(), 2);
}

#[tokio::test]
async fn test_a_pending_plan_is_drawn_after_the_message_it_was_proposed_in() {
    let mut harness = harness(app_with_plan("1. Read the code", Some("m-0")));
    harness.run();

    let proposed_in = harness.get_by_label_contains("message one").rect();
    let widget = harness.get_by_label(PLAN_WAITING_LABEL).rect();
    let after = harness.get_by_label_contains("message two").rect();

    // Directly after the message that carried the plan, and before every
    // message that followed - not at the end of the transcript.
    assert!(
        widget.top() >= proposed_in.bottom(),
        "the widget at {} is not below the message that proposed the plan, ending at {}",
        widget.top(),
        proposed_in.bottom()
    );
    assert!(
        after.top() >= widget.bottom(),
        "message two at {} is not below the widget ending at {} - the widget is \
         not anchored where the plan was proposed",
        after.top(),
        widget.bottom()
    );
}

#[tokio::test]
async fn test_a_plan_with_no_anchor_is_drawn_at_the_top_of_the_transcript() {
    let mut harness = harness(app_with_plan("1. Read the code", None));
    harness.run();

    let widget = harness.get_by_label(PLAN_WAITING_LABEL).rect();
    let first = harness.get_by_label_contains("message one").rect();
    assert!(
        widget.top() <= first.top(),
        "an unanchored plan at {} is drawn below the first message at {}",
        widget.top(),
        first.top()
    );
}

#[tokio::test]
async fn test_each_button_resolves_the_plan_through_the_single_path() {
    // One app per decision, so each button is exercised on its own plan.
    for (label, _, expected) in BUTTONS {
        let mut harness = harness(app_with_plan("1. Read the code", Some("m-0")));
        harness.run();
        harness.get_by_label(label).click();
        harness.run();

        let app = &harness.state().app;
        assert!(
            app.session.plan_approval_pending.is_none(),
            "pressing {label} must settle the plan"
        );
        assert_eq!(
            app.session.settled_plans.last().map(|p| p.decision),
            Some(expected),
            "pressing {label} must record {expected:?}"
        );
        assert_eq!(
            app.session
                .settled_plans
                .last()
                .and_then(|p| p.anchor.as_deref()),
            Some("m-0"),
            "the record keeps the anchor the widget was drawn at"
        );
    }
}

#[tokio::test]
async fn test_a_settled_plan_draws_its_record_in_place_of_the_widget() {
    let mut app = app_with_plan("1. Read the code", Some("m-0"));
    app.session.settle_plan(SettledPlan {
        decision: PlanDecision::Approve,
        anchor: Some("m-0".to_string()),
    });
    app.session.plan_approval_pending = None;
    let mut harness = harness(app);
    harness.run();

    assert_eq!(harness.state().view.plan_count(), 0, "no widget survives");
    assert_eq!(harness.state().view.settled_plan_count(), 1);
    harness.get_by_label_contains(PLAN_SETTLED_LABEL);
    harness.get_by_label_contains(PlanDecision::Approve.label());
    // The record holds no control, so a settled plan can never be decided
    // again.
    for (label, _, _) in BUTTONS {
        assert!(
            harness.query_by_label(label).is_none(),
            "a settled record must not draw the {label:?} button"
        );
    }
    // It is drawn in the widget's place, at the anchor.
    let record = harness.get_by_label_contains(PLAN_SETTLED_LABEL).rect();
    let after = harness.get_by_label_contains("message two").rect();
    assert!(
        after.top() >= record.bottom(),
        "message two at {} is not below the record ending at {}",
        after.top(),
        record.bottom()
    );
}

#[tokio::test]
async fn test_a_plan_widget_button_owns_its_own_navigation_keys() {
    let mut harness = harness(app_with_plan("1. Read the code", None));
    harness.run();

    // Before any of its buttons is focused, the card holds no keyboard.
    assert!(
        !holds_keyboard(&harness.ctx),
        "the card takes the keyboard only once one of its buttons has the focus"
    );

    // Tab to the first button: it is a real egui stop, so the card now holds
    // the keys that would otherwise cycle agents or send the prompt's draft.
    harness.get_by_label(BUTTONS[0].0).focus();
    harness.run();
    assert!(
        holds_keyboard(&harness.ctx),
        "a focused plan button must report that it owns the keyboard"
    );
}

#[tokio::test]
async fn test_a_settled_plan_leaves_no_keyboard_stop_behind() {
    let mut app = app_with_plan("1. Read the code", None);
    app.session.settle_plan(SettledPlan {
        decision: PlanDecision::Reject,
        anchor: None,
    });
    app.session.plan_approval_pending = None;
    let mut harness = harness(app);
    harness.run();

    // The widget drew no buttons this frame, so a `Tab` press belongs to the
    // window again rather than to a card that is no longer there.
    assert!(
        !holds_keyboard(&harness.ctx),
        "a settled plan must not keep the keyboard"
    );
}
