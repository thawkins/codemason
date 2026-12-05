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
use egui_kittest::kittest::{NodeT, Queryable};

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

/// Press `key` and draw the frame, as egui-winit sends a press and release.
fn press(harness: &mut Harness<'static, State>, key: egui::Key) {
    for pressed in [true, false] {
        harness.event(egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
    }
    harness.run();
}

/// Every shape the last frame painted, flattened out of its clip groups.
fn painted_shapes(output: &egui::FullOutput) -> Vec<egui::Shape> {
    let mut shapes = Vec::new();
    for clipped in &output.shapes {
        match &clipped.shape {
            egui::Shape::Vec(inner) => shapes.extend(inner.iter().cloned()),
            shape => shapes.push(shape.clone()),
        }
    }
    shapes
}

/// A window drawing the same wake-up with its whole ui disabled.
fn disabled_harness() -> Harness<'static, State> {
    let mut app = support::make_app();
    app.session.messages = vec![Message::user_text("s1", prompt())];
    Harness::builder()
        .with_size(egui::vec2(800.0, 600.0))
        .with_max_steps(64)
        .build_ui_state(
            |ui, state: &mut State| {
                let palette = palette_for(&state.app, ui.ctx());
                ui.add_enabled_ui(false, |ui| {
                    state.view.show(ui, &mut state.app, &palette);
                });
            },
            State {
                app,
                view: MessagesView::default(),
            },
        )
}

#[tokio::test]
async fn test_autofix_row_opens_from_the_keyboard() {
    // Finding E-03: the row sensed `Sense::CLICK`, which is not focusable, so a
    // keyboard reader could not reach the wake-up at all. It is a control now:
    // `Tab` reaches it and `Enter` opens it as a click does.
    let mut harness = wake_up_harness();
    harness.run();

    harness.get_by_label(HEADLINE).focus();
    harness.run();
    assert!(
        harness.get_by_label(HEADLINE).is_focused(),
        "Tab reaches the wake-up row"
    );

    press(&mut harness, egui::Key::Enter);
    harness.get_by_label_contains(DETAILS);

    press(&mut harness, egui::Key::Enter);
    assert!(
        harness.query_by_label_contains(DETAILS).is_none(),
        "Enter closes an opened row again, as a click does"
    );
}

#[tokio::test]
async fn test_autofix_row_shows_the_focus_ring_and_reports_its_ui() {
    let mut harness = wake_up_harness();
    harness.run();
    harness.get_by_label(HEADLINE).focus();
    harness.run();

    // A row reached by `Tab` is drawn with the Material focus ring, whose colour
    // is the theme's `secondary` role, grown around the row's own rect - so it is
    // matched to this row rather than to any stroke of that colour.
    let row = harness.get_by_label(HEADLINE).rect();
    let palette = palette_for(&harness.state().app, &harness.ctx);
    let secondary = codemason_gui::palette::rgb(palette.m3.secondary);
    let ring = painted_shapes(&harness.output())
        .iter()
        .any(|shape| match shape {
            egui::Shape::Rect(rect) => {
                rect.stroke.color == secondary
                    && rect.stroke.width > 0.0
                    && (rect.rect.center() - row.center()).length() < 1.0
                    && (rect.rect.width() - row.width()).abs() > 1.0
            }
            _ => false,
        });
    assert!(ring, "the focused row draws the focus ring");
    assert!(
        !harness
            .get_by_label(HEADLINE)
            .accesskit_node()
            .is_disabled(),
        "an enabled ui draws an enabled row"
    );
}

#[tokio::test]
async fn test_autofix_row_reports_the_ui_it_is_drawn_in() {
    // A wake-up inside a disabled region must not announce itself as pressable.
    let mut harness = disabled_harness();
    harness.run();
    assert!(
        harness
            .get_by_label(HEADLINE)
            .accesskit_node()
            .is_disabled(),
        "a row drawn in a disabled ui says so"
    );
}

/// A headline far wider than the harness, so the row cuts it.
const LONG_HEADLINE: &str = "Auto-fix: CI failed on PR \"Fix the flaky test in the integration suite on the \
                             Windows runners, which has been intermittent since the toolchain bump\" \
                             (branch `fix-flaky`, commit 0123456789).";

/// The app plus a view holding one wake-up with [`LONG_HEADLINE`].
fn long_harness() -> Harness<'static, State> {
    let mut app = support::make_app();
    app.session.messages = vec![Message::user_text(
        "s1",
        format!("{LONG_HEADLINE}\n\n{DETAILS}\n\nFind the cause, fix it, then commit and push."),
    )];
    harness(app)
}

#[tokio::test]
async fn test_autofix_row_tooltip_gives_a_cut_headline_back() {
    // Finding E-17: the row paints its own galley, so egui has no elided tooltip
    // for it. The accessible name is the whole headline, so assistive technology
    // reads it in full while a reader with a pointer saw only the cut.
    let mut harness = long_harness();
    harness.run();
    assert_eq!(
        harness.query_all_by_label(LONG_HEADLINE).count(),
        1,
        "the row names the headline whole"
    );
    let row = harness.get_by_label(LONG_HEADLINE).rect();
    harness.hover_at(row.center());
    harness.run();
    assert_eq!(
        harness.query_all_by_label(LONG_HEADLINE).count(),
        2,
        "hovering the cut headline repeats it whole"
    );
}
