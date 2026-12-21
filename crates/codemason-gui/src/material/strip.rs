//! Material Design 3 header strips, and the two lines of text a pane states
//! under them.
//!
//! A pane's header states one fact per strip: a caption in the small label
//! size at the left and its value at the right edge, each cut with an ellipsis
//! rather than wrapped. A header of strips therefore keeps one line per fact
//! whatever the pane's width, instead of wrapping one long sentence over
//! ragged lines, and a value can never be squeezed to nothing by the caption
//! beside it ([`VALUE_MIN_WIDTH`]).
//!
//! [`line()`] is one line of text drawn the same way - cut at the pane's edge,
//! whole text on hover - for something that is not a named fact (a section
//! heading, a count), and [`paragraph`] is the same text wrapped, for the
//! sentences a pane's own state is explained in.
//!
//! Both tooltips are [`plain_tooltip`], the pane's one tooltip, rather than
//! `egui`'s own, so a strip never shows two.
//!
//! Dependencies: `egui`, and this crate's palette and metrics.

use egui::{Align, Color32, Label, Layout, Response, RichText};

use super::feedback::plain_tooltip;
use crate::metrics::text_size;
use crate::palette::{Palette, rgb};

/// The least room a strip keeps for its value, in points, whatever its caption
/// needs: the value is the fact, and a caption that leaves it nothing has said
/// nothing.
pub const VALUE_MIN_WIDTH: f32 = 72.0;

/// The room a strip's caption gets once its value's minimum is reserved.
///
/// # Arguments
///
/// * `room` - the strip's whole width, in points.
/// * `spacing` - the gap between the caption and the value.
///
/// # Returns
///
/// What is left for the caption; never less than nothing. A pane too narrow to
/// hold both [`VALUE_MIN_WIDTH`] and a caption splits what it has, so neither
/// disappears.
#[must_use]
pub fn caption_room(room: f32, spacing: f32) -> f32 {
    let reserved = VALUE_MIN_WIDTH.min(room / 2.0);
    (room - reserved - spacing).max(0.0)
}

/// How a line is set: a heading is emphasised, a body line is not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    /// Body text.
    Regular,
    /// A heading or a count: the emphasis the M3 type scale gives it.
    Strong,
}

/// Draw one strip: `label` in the caption size on the left, `value` at the
/// right edge.
///
/// Both fit the pane's width, because each is cut with an ellipsis rather than
/// wrapped, and the value keeps a minimum room ([`VALUE_MIN_WIDTH`]) so a
/// narrow pane cannot squeeze it to nothing. Each gives its whole text back on
/// hover, through the pane's one tooltip.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the strip fills its available width.
/// * `palette` - the colours.
/// * `label` - the caption, e.g. `Watcher`.
/// * `value` - what the caption names, e.g. `running, every 60s`.
/// * `colour` - the value's colour, carrying the state it reports.
pub fn strip(ui: &mut egui::Ui, palette: &Palette, label: &str, value: &str, colour: Color32) {
    let variant = rgb(palette.m3.on_surface_variant);
    ui.horizontal(|ui| {
        let spacing = ui.spacing().item_spacing.x;
        let room = caption_room(ui.available_width(), spacing);
        ui.scope(|ui| {
            ui.set_max_width(room);
            let caption = ui.add(
                Label::new(RichText::new(label).size(text_size::SMALL).color(variant))
                    .truncate()
                    .show_tooltip_when_elided(false),
            );
            plain_tooltip(caption, palette, label);
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            // A value too wide for the pane is cut at its edge, and the hover
            // gives it back whole. `egui`'s own elided tooltip is turned off so
            // that the pane shows its one Material tooltip rather than two.
            let shown = ui.add(
                Label::new(RichText::new(value).size(text_size::SMALL).color(colour))
                    .truncate()
                    .show_tooltip_when_elided(false),
            );
            plain_tooltip(shown, palette, value);
        });
    });
}

/// Draw one line of text, cut at the pane's edge with an ellipsis rather than
/// wrapped, and give the whole line back on hover.
///
/// One line is the point: a heading or a count that wrapped would move
/// everything under it, so the line is cut and the hover carries the rest.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `text` - what the line says.
/// * `size` - the M3 text size it is set in.
/// * `colour` - the role its text is drawn in.
/// * `weight` - whether the line is a heading.
///
/// # Returns
///
/// The line's response.
pub fn line(
    ui: &mut egui::Ui,
    palette: &Palette,
    text: &str,
    size: f32,
    colour: Color32,
    weight: Weight,
) -> Response {
    let mut rich = RichText::new(text).size(size).color(colour);
    if weight == Weight::Strong {
        rich = rich.strong();
    }
    let response = ui.add(Label::new(rich).truncate().show_tooltip_when_elided(false));
    plain_tooltip(response, palette, text)
}

/// Draw one paragraph of a pane's text, wrapped at the ui's width.
///
/// A paragraph is what a pane says about itself - what it could not read, what
/// will fill it - so it takes the room it needs over as many lines as it takes,
/// rather than being cut off at the first.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `text` - what the paragraph says.
/// * `size` - the M3 text size it is set in.
/// * `colour` - the role its text is drawn in.
///
/// # Returns
///
/// The paragraph's response.
pub fn paragraph(ui: &mut egui::Ui, text: &str, size: f32, colour: Color32) -> Response {
    ui.label(RichText::new(text).size(size).color(colour))
}
