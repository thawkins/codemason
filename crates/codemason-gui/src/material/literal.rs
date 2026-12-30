//! Untrusted text, such as a command from a workflow file, in a box of its own: a line
//! of it cannot pass for something that the app says.
//!
//! Dependencies: `egui`, and this crate's palette, metrics and [`written_out`].

use egui::{Response, RichText};

use crate::metrics::{radius, space};
use crate::palette::{Palette, rgb};
use crate::written_out::written_out;

/// Draw untrusted text, with all its lines and its hidden characters written out, in
/// a box of its own.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the box fills its width.
/// * `palette` - the colours.
/// * `text` - untrusted text.
///
/// # Returns
///
/// The box's response.
pub fn literal(ui: &mut egui::Ui, palette: &Palette, text: &str) -> Response {
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    literal_box(ui, palette, &written_out(ui.ctx(), &font, text))
}

/// Draw `written`, which is written out for the monospace font already, as [`literal`]
/// does.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the box fills its width.
/// * `palette` - the colours.
/// * `written` - the text.
///
/// # Returns
///
/// The box's response.
pub fn literal_box(ui: &mut egui::Ui, palette: &Palette, written: &str) -> Response {
    let m3 = &palette.m3;
    egui::Frame::new()
        .fill(rgb(m3.surface_container_low))
        .corner_radius(radius::SM)
        .inner_margin(space::SM)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let font = egui::TextStyle::Monospace.resolve(ui.style());
            let text = RichText::new(written).font(font);
            ui.add(egui::Label::new(text.color(rgb(m3.on_surface))).wrap());
        })
        .response
}
