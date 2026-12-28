//! The empty state of the Messages pane, and that of a pane with nothing to
//! show ([`nothing_ui`]).
//!
//! A session with no messages shows the product name, the version, three
//! starter actions and one tip instead of a blank pane. A starter action
//! fills the prompt with its text and leaves sending to the user.
//!
//! Dependencies: `egui` for the widgets, `codemason-app-core` for the `App`
//! whose prompt the actions fill.

use codemason_app_core::app::App;
use egui::accesskit::Role;
use egui::{RichText, WidgetInfo};

use crate::material::button::{ButtonKind, button, small_button};
use crate::palette::{Palette, rgb};

/// Accessible name of the empty-state group.
pub const EMPTY_STATE_LABEL: &str = "Welcome";

/// The product name shown as the heading.
pub const WORDMARK: &str = "codemason";

/// The tip shown under the starter actions.
pub const TIP: &str = "Tip: type / for commands, @ to mention a file, ! to run a shell command.";

/// The starter actions: the button label and the text it puts in the prompt.
pub const STARTERS: [(&str, &str); 3] = [
    (
        "Explain this project",
        "Explain what this project does and how it is organised.",
    ),
    ("List the commands", "/help"),
    ("Choose a model", "/model"),
];

/// Whether the focused session should show the empty state.
///
/// A session with a pending question is not empty: the question is drawn as
/// a widget in the transcript (spec `userquestion` FR-001), so the welcome
/// block must not be shown over it. A settled record is transcript content
/// too, so it keeps the welcome block away as well (FR-005, FR-030). So does the
/// line about a workflow that an agent handed over.
#[must_use]
pub fn is_empty_session(app: &App) -> bool {
    app.session.messages.is_empty()
        && app.session.questions.is_empty()
        && app.session.settled_questions.is_empty()
        && app.session.workflow_cards.is_empty()
}

/// Draw the empty state.
///
/// # Arguments
///
/// * `ui` - the Messages pane's ui; the block is drawn at its top.
/// * `app` - the App whose prompt a starter action fills.
/// * `palette` - the active palette.
pub fn empty_state_ui(ui: &mut egui::Ui, app: &mut App, palette: &Palette) {
    let group = ui.vertical(|ui| {
        ui.add_space(crate::metrics::space::XL);
        ui.label(RichText::new(WORDMARK).heading().color(palette.accent));
        ui.label(
            RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION"))).color(palette.muted),
        );
        ui.add_space(crate::metrics::space::MD);
        ui.horizontal_wrapped(|ui| {
            for (label, text) in STARTERS {
                // Click-only (`small_button`): a focusable button would share
                // Enter with the prompt, which sends the draft.
                if small_button(ui, palette, label, None).clicked() {
                    app.session.input = text.to_string();
                    // Moves the cursor to the end and rebuilds the completion
                    // menus for the new draft, so a menu opened for the old
                    // one cannot act on Enter.
                    app.input_edited(text.chars().count());
                    let prompt = super::prompt::prompt_id(ui.ctx());
                    ui.ctx().memory_mut(|memory| memory.request_focus(prompt));
                }
            }
        });
        ui.add_space(crate::metrics::space::MD);
        ui.label(RichText::new(TIP).color(palette.muted));
        ui.add_space(crate::metrics::space::MD);
    });
    group
        .response
        .widget_info(|| WidgetInfo::labeled(Role::Group, true, EMPTY_STATE_LABEL));
}

/// Draw the empty state of a pane that has nothing to show, in its middle.
///
/// # Arguments
///
/// * `ui` - the pane's ui.
/// * `palette` - the active palette.
/// * `text` - says that there is nothing.
/// * `action` - the label of a button that changes that, if one can.
///
/// # Returns
///
/// Whether the button was pressed.
pub fn nothing_ui(ui: &mut egui::Ui, palette: &Palette, text: &str, action: Option<&str>) -> bool {
    let room = crate::metrics::space::XL.mul_add(-2.0, ui.available_height() / 2.0);
    ui.vertical_centered(|ui| {
        ui.add_space(room.max(0.0));
        ui.label(
            RichText::new(text)
                .size(crate::metrics::text_size::LARGE)
                .color(rgb(palette.m3.on_surface_variant)),
        );
        ui.add_space(crate::metrics::space::MD);
        action.is_some_and(|label| {
            let button = button(ui, palette, ButtonKind::Tonal, None, label);
            super::keyboard_owner::register(ui.ctx(), button.id);
            button.clicked()
        })
    })
    .inner
}
