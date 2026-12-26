//! The Spec menu's Implement picker: chooses one of the focused session's
//! specs and starts its implementation, as `/spec impl <spec-id>` does.
//!
//! The Spec tab's **Implement** (and the native menu's **Spec > Implement**)
//! opens it ([`open`]). [`show`] draws a Material dialog listing every spec
//! under the focused session's `specs/` root with its status and title, so the
//! choice is made from what is on disk rather than from a remembered ID.
//!
//! Implement (or Enter, or a double-click on a row) closes it and hands the
//! shell the chosen ID ([`SpecPick`]), which passes it to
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

use crate::dialogs::pickers::entry_list_with;
use crate::dialogs::{material_hint, material_modal_response};
use crate::material::button::{ButtonKind, button};
use crate::material::dialog::dialog_actions;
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

/// The dialog's keyboard hint: the keys it answers.
const HINT: &str = "Enter implement  Esc cancel";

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

/// The egui memory slot set by [`open`] until [`show`] has drawn one frame: the
/// Enter that opened the dialog (a focused ribbon button answers Enter) must not
/// also answer it.
fn fresh_id() -> Id {
    Id::unique("codemason_spec_implement_fresh")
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
    ctx.data_mut(|d| d.insert_temp(fresh_id(), true));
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

/// Close the dialog without doing anything, as Escape does.
pub(super) fn close(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<State>(state_id()));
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
    // The first frame only draws: the key press that opened the dialog is not
    // an answer to it.
    let fresh = ctx
        .data_mut(|d| d.remove_temp::<bool>(fresh_id()))
        .is_some();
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
                material_hint(ui, palette, SPECS_LABEL);
                ui.add_space(space::SM);
                let rows: Vec<String> = state.specs.iter().map(|s| s.id.clone()).collect();
                let hints: Vec<Option<String>> =
                    state.specs.iter().map(|s| Some(s.hint())).collect();
                if let Some((index, double)) = entry_list_with(
                    ui,
                    palette,
                    SPECS_LABEL,
                    &rows,
                    &hints,
                    state.selected,
                    LIST_SHARE,
                    |_, _| (),
                ) {
                    clicked = Some(index);
                    // A double click on a spec `/spec impl` refuses only
                    // selects it.
                    implement = double && state.specs[index].implementable();
                }
            }
            if let Some(index) = clicked {
                state.selected = index;
            }
            let chosen = state
                .specs
                .get(state.selected)
                .filter(|spec| spec.implementable());
            // The empty list already said what to do above, so only a list of
            // unimplementable specs needs its reason here.
            if !state.specs.is_empty() && chosen.is_none() {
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
            ui.add_space(space::MD);
            material_hint(ui, palette, HINT);
        },
    );
    // Enter implements the highlighted spec, as the hint says, but only one
    // `/spec impl` would accept: a spec that is already implemented must not
    // start. It counts only while this dialog is the one in front, because a
    // running session can raise its permission dialog over this one and that
    // dialog owns the keyboard until it is answered. Both facts come from
    // `ModalResponse`, which egui's own Escape check reads under the same
    // conditions (`ModalResponse::should_close`), so Enter and Escape agree on
    // whose dialog it is.
    let entered = !fresh
        && modal.is_top_modal
        && !modal.any_popup_open
        && ctx.input(|i| i.key_pressed(egui::Key::Enter));
    let ready = state
        .specs
        .get(state.selected)
        .is_some_and(SpecEntry::implementable);
    implement |= entered && ready;
    // Cancel wins when both arrive: egui answers a keyboard-focused button on
    // Enter without consuming the key, so Enter on a focused Cancel clicks
    // Cancel *and* sets `entered`. The answer the person gave is the one the
    // focused button shows.
    implement &= !cancel;
    // Esc or a click outside cancels too.
    if implement || cancel || modal.should_close() {
        self::close(ctx);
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
