//! Workflows in windows of their own, for the tests of those windows.
//!
//! A test file declares it beside its `mod rig;` (`panel_windows.rs`).

use codemason_app_core::workflow_editor::{Edit, Selection};
use codemason_gui::panel_windows::WindowKey;
use codemason_gui::panels::workflow_editor::settings;
use egui::{Key, UserAttentionType, ViewportCommand};

use super::rig::{CTRL, Rig, rig};

/// The card of the step of a stored workflow.
pub const CARD: &str = "build, command, ready";

/// What a window sends to call for a person when it does not get the focus.
pub const ATTENTION: ViewportCommand =
    ViewportCommand::RequestUserAttention(UserAttentionType::Informational);

/// Two workflows in windows, in the order of their names, and an empty main tab.
pub fn two_windows() -> (Rig, [WindowKey; 2]) {
    let mut rig = rig();
    rig.write_workflow("other");
    let windows = ["flow", "other"].map(|name| {
        rig.open_workflow(name);
        rig.tear_off_workflow()
    });
    (rig, windows)
}

/// The name of the workflow that is open in the main tab.
pub fn name_in_main(rig: &Rig) -> Option<String> {
    let app = rig.app();
    let document = app.workflow_editor.document.as_ref();
    document.map(|it| it.file().name.clone())
}

pub fn description_in(rig: &Rig, window: &WindowKey) -> String {
    rig.read_in(window, |document| document.workflow().description.clone())
}

pub fn selection_in(rig: &Rig, window: &WindowKey) -> Selection {
    rig.read_in(window, |document| document.selection().clone())
}

/// Changes the description in `window`, so that there are unsaved changes.
pub fn describe(rig: &Rig, window: &WindowKey, text: &str) {
    let edit = Edit::SetDescription(text.to_string());
    rig.in_workflow(window, |app| {
        assert!(app.change_workflow(|document| document.edit(&edit, None)));
    });
}

/// Types `text` at the end of the description in `window`.
pub fn type_description(rig: &mut Rig, window: &WindowKey, text: &str) {
    rig.click_in(window, settings::DESCRIPTION);
    rig.press_in(window, CTRL, Key::End);
    rig.type_in(window, text);
}
