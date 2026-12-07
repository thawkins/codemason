//! The Tasks and Memory panes are drawn in the Material side-sheet frame
//! (`codemason_gui::material::sheet::sheet_frame`), so their lists are inset
//! from the pane's edges by its 12 points of padding instead of running into
//! the pane's border.
//!
//! Each test draws a panel into a pane of a known rectangle - offset from the
//! window's origin, so a list that ignored the pane could not land on the
//! expected edge by accident - and compares the drawn list's rectangle with
//! that pane shrunk by [`PADDING`].

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::App;
use codemason_app_core::theme_tokens::{ThemeCatalog, ThemeSelection};
use codemason_gui::palette::Palette;
use codemason_gui::panels::memory::{MEMORY_LABEL, memory_ui};
use codemason_gui::panels::tasks::{TASKS_LABEL, tasks_ui};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// Points of padding the Material side-sheet frame puts around a panel.
const PADDING: f32 = 12.0;

/// The pane the panels are drawn into, in points.
fn pane() -> egui::Rect {
    egui::Rect::from_min_size(egui::pos2(40.0, 30.0), egui::vec2(320.0, 480.0))
}

/// The palette the tests draw with.
fn palette() -> Palette {
    Palette::from_tokens(&ThemeCatalog::builtin().resolve(&ThemeSelection::System, true))
}

/// Draw `panel` in a pane of [`pane`] and return the rectangle of the list it
/// labels `label`.
fn list_rect(
    app: &mut App,
    label: &str,
    panel: impl Fn(&mut egui::Ui, &mut App, &Palette),
) -> egui::Rect {
    let palette = palette();
    let pane = pane();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(640.0, 560.0))
        .allow_missing_glyphs()
        .build_ui(|ui| {
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(pane));
            panel(&mut child, app, &palette);
        });
    harness.run();
    harness.get_by_role_and_label(Role::List, label).rect()
}

/// Assert `rect` is `label`'s list, starting at the pane's top left corner
/// inset by [`PADDING`] and ending inside the pane inset by the same on its
/// trailing sides.
///
/// Both trailing edges are compared with the *padded* bounds rather than the
/// pane's, so a right or bottom margin that collapses to zero - the list
/// running flush against the border again - fails here instead of leaving the
/// list merely inside the pane.
fn assert_inset(rect: egui::Rect, label: &str) {
    let pane = pane();
    let padded = pane.shrink(PADDING);
    assert!(
        (rect.left() - padded.left()).abs() < 0.5,
        "{label} list not inset at the left: {rect:?} in {padded:?}"
    );
    assert!(
        (rect.top() - padded.top()).abs() < 0.5,
        "{label} list not inset at the top: {rect:?} in {padded:?}"
    );
    assert!(
        rect.right() <= padded.right() + 0.5 && rect.bottom() <= padded.bottom() + 0.5,
        "{label} list overruns the padded pane on the right or bottom: {rect:?} in {padded:?}"
    );
}

#[tokio::test]
async fn test_tasks_panel_list_is_inset_from_the_pane_edges() {
    let mut app = support::make_app();
    let rect = list_rect(&mut app, TASKS_LABEL, tasks_ui);
    assert_inset(rect, TASKS_LABEL);
}

#[tokio::test]
async fn test_memory_panel_list_is_inset_from_the_pane_edges() {
    let mut app = support::make_app();
    let rect = list_rect(&mut app, MEMORY_LABEL, memory_ui);
    assert_inset(rect, MEMORY_LABEL);
}
