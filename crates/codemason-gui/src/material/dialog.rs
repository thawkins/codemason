//! The Material Design 3 basic dialog: its surface, headline, body text
//! and action row.
//!
//! A dialog is drawn in [`dialog_frame`] (a `surface_container_high` fill
//! with extra-large corners at elevation 3) as [`dialog_headline`], then
//! [`dialog_body`] (and any [`dialog_error`]), then [`dialog_actions`],
//! which right-aligns its
//! buttons. [`dialog_actions_wrapped`] is the same row for a surface narrower
//! than its buttons: it wraps where `dialog_actions` would overflow.
//! [`dialog_headline_close`] is the headline of a dialog that can be
//! dismissed: the title with one close ("X") icon button at its right, the
//! place a side sheet ([`super::sheet::sheet_header`]) puts its close too.
//!
//! Dependencies: `egui`, and this crate's palette, icons and metrics.

use egui::{Align, CornerRadius, Frame, InnerResponse, Layout, Margin};

use super::elevation_shadow;
use super::icon_button::{IconButtonKind, icon_button};
use crate::icons::Icon;
use crate::metrics::{radius, space, text_size};
use crate::palette::{Palette, rgb};

/// Padding inside the dialog, in points.
const PADDING: i8 = 24;

/// Size of the headline, in points (M3 "headline small").
pub const HEADLINE_SIZE: f32 = 24.0;

/// The frame of a dialog.
///
/// # Returns
///
/// A `surface_container_high` frame with extra-large corners, 24 points of
/// padding and the elevation-3 shadow.
#[must_use]
pub fn dialog_frame(palette: &Palette) -> Frame {
    Frame::new()
        .fill(rgb(palette.m3.surface_container_high))
        .corner_radius(CornerRadius::same(radius::XL))
        .inner_margin(Margin::same(PADDING))
        .shadow(elevation_shadow(3, palette))
}

/// Draw a dialog's headline, followed by the gap before its body.
pub fn dialog_headline(ui: &mut egui::Ui, palette: &Palette, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .size(HEADLINE_SIZE)
            .color(rgb(palette.m3.on_surface)),
    );
    ui.add_space(space::LG);
}

/// Draw a dismissable dialog's headline: its title, and a close ("X") icon
/// button at the right of the same row, followed by the gap before the body.
///
/// This is the one close affordance a dialog draws: the X sits where the rest
/// of the window puts a close - a side sheet's header
/// ([`super::sheet::sheet_header`]) and the diff pane - so a dialog is never
/// closed from its foot while a sheet is closed from its head. The button is
/// [`Icon::Cross`] with `close_label` as its accessible name and hover text,
/// so a caller's key handling (`Esc` and a click on the backdrop) and this
/// click are the same action.
///
/// # Arguments
///
/// * `ui` - the dialog's ui.
/// * `palette` - the colours.
/// * `text` - the headline: the dialog's title.
/// * `close_label` - the close button's accessible name and hover text.
///
/// # Returns
///
/// `true` when the close button was clicked.
pub fn dialog_headline_close(
    ui: &mut egui::Ui,
    palette: &Palette,
    text: &str,
    close_label: &str,
) -> bool {
    headline_close(ui, palette, text, close_label, Align::Center)
}

/// [`dialog_headline_close`] with the title at the left edge, over a body that
/// starts there, as [`dialog_headline`] has it.
///
/// # Returns
///
/// `true` when the close button was clicked.
pub fn dialog_headline_close_left(
    ui: &mut egui::Ui,
    palette: &Palette,
    text: &str,
    close_label: &str,
) -> bool {
    headline_close(ui, palette, text, close_label, Align::Min)
}

/// Draw the headline with its close button, the title at `align` of its room.
fn headline_close(
    ui: &mut egui::Ui,
    palette: &Palette,
    text: &str,
    close_label: &str,
    align: Align,
) -> bool {
    let closed = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::SM;
            // The button reserves its square at the row's right edge and the
            // title takes the room it leaves, cut there (with its whole text on
            // hover) rather than wrapped: a headline is one line, and a long
            // one - a research item's name - must never push the close button
            // out of the dialog.
            let title_width =
                (ui.available_width() - super::icon_button::SIZE - space::SM).max(0.0);
            let size = egui::vec2(title_width, super::icon_button::SIZE);
            let title = egui::RichText::new(text)
                .size(HEADLINE_SIZE)
                .color(rgb(palette.m3.on_surface));
            let title = egui::Label::new(title).truncate();
            if align == Align::Min {
                let layout = Layout::left_to_right(Align::Center);
                ui.allocate_ui_with_layout(size, layout, |ui| {
                    ui.set_min_size(size);
                    ui.add(title);
                });
            } else {
                ui.add_sized(size, title);
            }
            icon_button(
                ui,
                palette,
                IconButtonKind::Standard,
                Icon::Cross,
                close_label,
                None,
            )
            .clicked()
        })
        .inner;
    ui.add_space(space::LG);
    closed
}

/// Draw a dialog's body text, wrapped, followed by the gap before its
/// actions.
pub fn dialog_body(ui: &mut egui::Ui, palette: &Palette, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .size(text_size::BODY)
            .color(rgb(palette.m3.on_surface_variant)),
    );
    ui.add_space(space::XL);
}

/// Draw a dialog's error message: Body Medium in the `error` role, wrapped,
/// followed by the gap before the next block.
///
/// Every dialog that reports a refusal or a failed check draws it here, so
/// the message has one size and colour across dialogs. An error that belongs
/// to one text field goes in that field's supporting text instead (M3 text
/// field error state); this is for errors about the form as a whole.
///
/// # Returns
///
/// The label's response.
pub fn dialog_error(ui: &mut egui::Ui, palette: &Palette, text: &str) -> egui::Response {
    let response = ui.add(
        egui::Label::new(
            egui::RichText::new(text)
                .size(text_size::BODY)
                .color(rgb(palette.m3.error)),
        )
        .wrap(),
    );
    ui.add_space(space::SM);
    response
}

/// The tallest a bounded dialog error gets, in points: about three lines of
/// Body Medium.
pub const ERROR_MAX_HEIGHT: f32 = 60.0;

/// [`dialog_error`] in a vertical scroll area at most [`ERROR_MAX_HEIGHT`]
/// tall, for an error drawn in a fixed footer: a long message (one quoting a
/// pasted value) scrolls in place instead of pushing the footer's actions
/// out of the window.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `id_salt` - the scroll area's id, unique in the dialog.
/// * `text` - the message.
///
/// # Returns
///
/// The label's response.
pub fn dialog_error_bounded(
    ui: &mut egui::Ui,
    palette: &Palette,
    id_salt: &str,
    text: &str,
) -> egui::Response {
    egui::ScrollArea::vertical()
        .id_salt(id_salt)
        .max_height(ERROR_MAX_HEIGHT)
        .show(ui, |ui| dialog_error(ui, palette, text))
        .inner
}

/// Draw a dialog's action row, one button high and as wide as the dialog:
/// `add` lays out its buttons right to left, so the first button added is
/// the rightmost (the confirming action).
///
/// # Returns
///
/// What `add` returned.
pub fn dialog_actions<R>(
    ui: &mut egui::Ui,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> InnerResponse<R> {
    let size = egui::Vec2::new(ui.available_width(), super::button::HEIGHT);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = space::SM;
        add(ui)
    })
}

/// Draw an action row that **wraps** onto a second right-aligned row instead of
/// running past the edge of the surface it is drawn in.
///
/// [`dialog_actions`] lays its buttons out on one non-wrapping row, which is
/// right for a dialog because the dialog owns its width. A row drawn inside a
/// pane the reader can narrow - an inline transcript card - cannot make that
/// assumption: each Material button reserves its whole label width, so a row of
/// wide labels puts the trailing buttons outside the pane, where not even
/// vertical scrolling can reach them.
///
/// This variant keeps [`dialog_actions`]'s order and alignment - the first
/// button added is still the rightmost, so the confirming action keeps the
/// right edge - and starts a new right-aligned row whenever the next button
/// does not fit.
///
/// # Returns
///
/// What `add` returned.
pub fn dialog_actions_wrapped<R>(
    ui: &mut egui::Ui,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> InnerResponse<R> {
    let size = egui::Vec2::new(ui.available_width(), super::button::HEIGHT);
    let layout = Layout::right_to_left(egui::Align::Center).with_main_wrap(true);
    ui.allocate_ui_with_layout(size, layout, |ui| {
        // One gap, both between two buttons on a row and between two rows.
        ui.spacing_mut().item_spacing = egui::Vec2::splat(space::SM);
        add(ui)
    })
}
