//! Tests for the Auto-fix wake-up row in the GUI transcript
//! (`codemason_gui::panels::messages`): an `Autofix` block is drawn as one
//! click-only row that starts collapsed, opens to the rest of the prompt, and
//! closes again with the global collapse.

#[path = "support/mod.rs"]
mod support;

use codemason_agent::message::Message;
use codemason_app_core::app::App;
use codemason_gui::palette::palette_for;
use codemason_gui::panels::messages::{MessagesView, collapse_all};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

const HEADLINE: &str = "Auto-fix: CI failed on PR \"Fix the flaky test\" (branch `fix-flaky`, \
                        commit 0123456789).";
const DETAILS: &str = "error: no test named `flaky`";

/// The wake-up prompt the agent sends.
fn prompt() -> String {
    format!("{HEADLINE}\n\n{DETAILS}\n\nFind the cause, fix it, then commit and push.")
}

/// The app plus the view, drawing one wake-up message.
struct State {
    app: App,
    view: MessagesView,
}

fn harness(app: App) -> Harness<'static, State> {
    Harness::builder()
        .with_size(egui::vec2(800.0, 600.0))
        .with_max_steps(64)
        .build_ui_state(
            |ui, state: &mut State| {
                let palette = palette_for(&state.app, ui.ctx());
                state.view.show(ui, &mut state.app, &palette);
            },
            State {
                app,
                view: MessagesView::default(),
            },
        )
}

fn wake_up_harness() -> Harness<'static, State> {
    let mut app = support::make_app();
    app.session.messages = vec![Message::user_text("s1", prompt())];
    harness(app)
}

#[tokio::test]
async fn test_autofix_row_starts_collapsed() {
    let mut harness = wake_up_harness();
    harness.run();

    // The row is there, named by the whole headline...
    harness.get_by_label(HEADLINE);
    // ...and the prompt's remainder is not: it is behind the row.
    assert!(
        harness.query_by_label_contains(DETAILS).is_none(),
        "the details are behind the row until it is opened"
    );
}

#[tokio::test]
async fn test_autofix_row_opens_on_click_and_closes_again() {
    let mut harness = wake_up_harness();
    harness.run();

    harness.get_by_label(HEADLINE).click();
    harness.run();
    harness.get_by_label_contains(DETAILS);

    harness.get_by_label(HEADLINE).click();
    harness.run();
    assert!(
        harness.query_by_label_contains(DETAILS).is_none(),
        "a second click closes the row again"
    );
}

#[tokio::test]
async fn test_autofix_row_closes_with_the_global_collapse() {
    let mut harness = wake_up_harness();
    harness.run();
    harness.get_by_label(HEADLINE).click();
    harness.run();
    harness.get_by_label_contains(DETAILS);

    collapse_all(&harness.ctx);
    harness.run();

    assert!(
        harness.query_by_label_contains(DETAILS).is_none(),
        "collapse all closes an opened wake-up row"
    );
}
