//! The Spec menu's Implement picker: chooses one of the focused session's
//! specs and starts its implementation, as `/spec impl <spec-id>` does.
//!
//! The Spec tab's **Implement** (and the native menu's **Spec > Implement**)
//! opens it ([`open`]). [`show`] draws a Material dialog listing every spec
//! under the focused session's `specs/` root with its status and title, so the
//! choice is made from what is on disk rather than from a remembered ID.
//!
//! Implement (or a double-click on a row) closes it and hands the shell the
//! chosen ID ([`SpecPick`]), which passes it to
//! [`codemason_app_core::app::App::spec_impl_from_menu`] - the same backend
//! `/spec impl <spec-id>` reaches, so the plan's tasks run in dependency order
//! exactly as a typed command runs them, but the ID travels as a value rather
//! than as command text.
//!
//! A spec that is already `implemented` or `verified` is listed but cannot be
//! chosen: `/spec impl` refuses it, so offering it would only produce an
//! error. When nothing can be implemented the footer says why instead of
//! leaving a dead button.
//!
//! Cancel, Esc or a click outside closes it and runs nothing. While it is open
//! the shell sends no keys or menu commands to the App ([`is_open`]).
//!
//! Whether it is open, the highlight and the list read are GUI state (egui
//! memory), not App state: no other frontend draws this dialog.
//!
//! Dependencies: `egui`, `codemason-app-core` (the spec index behind
//! [`codemason_app_core::app::spec_menu::spec_index`]), and this crate's
//! Material components, list and palette.

use codemason_app_core::app::spec_menu::{SpecEntry, spec_index};
use egui::Id;

use crate::dialogs::{DIALOG_CHROME, body_height, material_hint, material_modal_response};
use crate::material::button::{ButtonKind, button};
use crate::material::dialog::dialog_actions;
use crate::material::list::list_item;
use crate::metrics::space;
use crate::palette::Palette;

/// Title of the dialog, also its accessible name.
pub const SPEC_IMPLEMENT_TITLE: &str = "Implement specification";

/// Accessible label of the spec list.
pub const SPECS_LABEL: &str = "Specifications";

/// The button that starts the highlighted spec's implementation. It is not
/// just "Implement": the ribbon's Spec tab keeps its own Implement button
/// behind the dialog, and two buttons with one accessible name are ambiguous
/// to a screen reader as well as to a test.
pub const OK_IMPLEMENT: &str = "Implement spec";

/// The button that closes the dialog without implementing anything.
pub const CANCEL_IMPLEMENT: &str = "Cancel";

/// Width of the dialog, in points.
const WIDTH: f32 = 560.0;

/// The share of the window the spec list may take.
const LIST_SHARE: f32 = 0.5;

/// What the picker hands over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecPick {
    /// The spec identifier to implement.
    pub id: String,
}

/// What the dialog holds while it is open.
#[derive(Debug, Clone)]
struct State {
    /// The specs read when the dialog opened, in ID order.
    specs: Vec<SpecEntry>,
    /// The highlight into `specs`.
    selected: usize,
}

/// The egui memory slot of the dialog's state; present while it is open.
fn state_id() -> Id {
    Id::unique("codemason_spec_implement_dialog")
}

/// The index of the first spec that can be implemented, if any.
///
/// The highlight starts there, so Enter implements something valid rather than
/// a spec `/spec impl` would refuse.
///
/// # Arguments
///
/// * `specs` - the specs the dialog read.
///
/// # Returns
///
/// The first implementable spec's index, or `None` when every spec is closed.
#[must_use]
fn first_implementable(specs: &[SpecEntry]) -> Option<usize> {
    specs.iter().position(SpecEntry::implementable)
}

/// Open the picker over the specs found for the focused session.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `specs_root` - the focused session's `specs/` directory.
pub fn open(ctx: &egui::Context, specs_root: &std::path::Path) {
    let specs = spec_index(specs_root);
    let selected = first_implementable(&specs).unwrap_or(0);
    ctx.data_mut(|d| d.insert_temp(state_id(), State { specs, selected }));
}

/// Whether the Implement picker is open.
///
/// # Arguments
///
/// * `ctx` - the window's context.
#[must_use]
pub fn is_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<State>(state_id())).is_some()
}

/// Draw the dialog while it is open.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `palette` - the colours.
///
/// # Returns
///
/// The spec to implement when Implement was chosen (the dialog is then
/// closed), else `None`.
#[must_use = "the pick must be run"]
pub fn show(ctx: &egui::Context, palette: &Palette) -> Option<SpecPick> {
    let mut state = ctx.data(|d| d.get_temp::<State>(state_id()))?;
    let mut implement = false;
    let mut cancel = false;
    let mut clicked: Option<usize> = None;
    let modal = material_modal_response(
        ctx,
        palette,
        "codemason_spec_implement_modal",
        SPEC_IMPLEMENT_TITLE,
        WIDTH,
        |ui| {
            if state.specs.is_empty() {
                material_hint(
                    ui,
                    palette,
                    "No specs found. Create one with Spec > Create, or add \
                     specs/<name>/SPEC.md to this project.",
                );
            } else {
                let height = body_height(ui.ctx(), LIST_SHARE, DIALOG_CHROME);
                material_hint(ui, palette, SPECS_LABEL);
                ui.add_space(space::SM);
                egui::ScrollArea::vertical()
                    .max_height(height)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            for (index, spec) in state.specs.iter().enumerate() {
                                let item = list_item(
                                    ui,
                                    palette,
                                    &spec.id,
                                    Some(&spec.hint()),
                                    None,
                                    index == state.selected,
                                );
                                let usable = spec.implementable();
                                if usable && item.double_clicked() {
                                    clicked = Some(index);
                                    implement = true;
                                } else if item.clicked() {
                                    clicked = Some(index);
                                }
                            }
                        });
                    });
            }
            if let Some(index) = clicked {
                state.selected = index;
            }
            let chosen = state
                .specs
                .get(state.selected)
                .filter(|spec| spec.implementable());
            if state.specs.is_empty() {
                material_hint(ui, palette, "Nothing to implement until a spec exists.");
            } else if chosen.is_none() {
                material_hint(
                    ui,
                    palette,
                    "Every spec here is implemented or verified, so none can be \
                     implemented again.",
                );
            }
            ui.add_space(space::LG);
            let ready = chosen.is_some();
            dialog_actions(ui, |ui| {
                let run = ui
                    .add_enabled_ui(ready, |ui| {
                        button(ui, palette, ButtonKind::Filled, None, OK_IMPLEMENT)
                    })
                    .inner;
                implement |= run.clicked() && ready;
                cancel = button(ui, palette, ButtonKind::Text, None, CANCEL_IMPLEMENT).clicked();
            });
        },
    );
    // Esc or a click outside cancels too.
    if implement || cancel || modal.should_close() {
        ctx.data_mut(|d| d.remove::<State>(state_id()));
        if !implement {
            return None;
        }
        let chosen = state
            .specs
            .get(state.selected)
            .filter(|spec| spec.implementable())?;
        return Some(SpecPick {
            id: chosen.id.clone(),
        });
    }
    ctx.data_mut(|d| d.insert_temp(state_id(), state));
    None
}
