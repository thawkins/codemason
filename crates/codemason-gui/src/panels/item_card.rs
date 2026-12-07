//! Material Design 3 cards for the Tasks and Memory side panes.
//!
//! Both panes list rows app-core keeps cached, and both draw them the same
//! way: one outlined card per row ([`card`]), with the row's state as a
//! [badge](crate::material::badge) at the card's left edge, the facts that
//! qualify it at the right edge of that same line, the row's name as the
//! card's headline (or, for a row whose name is prose, as its body text) and
//! anything else worth saying on supporting lines under it.
//!
//! The type is the window's Material scale rather than the monospace grid the
//! panes used to draw: a bold proportional headline, a proportional body and
//! small supporting text. A card therefore reads as a card, not as a terminal
//! row with its columns padded to a fixed width. A line too wide for the pane
//! is cut with an ellipsis, and every line that had to be cut gives its whole
//! text back on hover, through the pane's one plain tooltip.
//!
//! [`Metrics`] measures the card from the window's fonts, so the height a card
//! reserves and the text it paints inside that height come from one
//! measurement and cannot disagree.
//!
//! [`follow_offset`] and [`keep_in_view`] are the two ways a pane keeps its
//! content in front of the reader: the first turns app-core's Ctrl+PageUp/
//! PageDown line offset into a scroll nudge, the second brings the cursor's
//! card back into view when the keys move it. [`empty_state`] is what a pane
//! says instead of cards when it has none.
//!
//! Dependencies: `egui`, [`crate::material`], and this crate's palette and
//! metrics.

use codemason_app_core::theme_tokens::Rgb;
use egui::{Align, Color32, FontId, Rect, Response, Role, ScrollArea, Sense, Vec2, WidgetInfo};

use super::rows::Follow;
use crate::material::badge::{self, BadgeTone};
use crate::material::card::{self, CardKind};
use crate::material::feedback::plain_tooltip;
use crate::material::strip::{self, Weight};
use crate::material::{
    elided_galley, label_font, paint_focus_ring, paint_state_layer, supporting_role, type_scale,
};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};

/// The colour role a supporting line is drawn in: what the line reports.
///
/// The caller names the role rather than a resolved colour, because the pair
/// that is legible on the surface is not the pair that is legible on a selected
/// card's `secondary_container` fill ([`crate::material::supporting_role`]), and
/// only the card knows which of the two it is drawn as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineTone {
    /// A fact about the row, in the card's supporting ink.
    Supporting,
    /// The row's accent for this kind of fact, in the role the pane gives it.
    Accent(Rgb),
    /// Something wrong with the row.
    Error,
}

/// One supporting line of a card: a fact about the row, under its name.
#[derive(Clone, Debug)]
pub struct CardLine {
    /// The line's text.
    pub text: String,
    /// What the line reports, and so the role it is drawn in.
    pub tone: LineTone,
}

impl CardLine {
    /// A line reporting `tone`.
    ///
    /// # Arguments
    ///
    /// * `text` - the line's text.
    /// * `tone` - what it reports, and so the role it is drawn in.
    ///
    /// # Returns
    ///
    /// The line.
    #[must_use]
    pub fn new(text: impl Into<String>, tone: LineTone) -> Self {
        Self {
            text: text.into(),
            tone,
        }
    }
}

/// One card's content.
#[derive(Clone, Copy, Debug)]
pub struct Card<'a> {
    /// The state badge that leads the card's first line, and its tone.
    pub badge: (&'a str, BadgeTone),
    /// Small text at the first line's right edge: the facts about the row.
    pub trailing: &'a str,
    /// The row's name, painted as the card's headline; `None` for a row whose
    /// name is its body text.
    pub headline: Option<&'a str>,
    /// The colour the headline is painted in (`on_surface`, or a muted role
    /// for a row that is no longer live).
    pub headline_colour: Color32,
    /// The card's body text, for a row whose name is prose.
    pub body: Option<&'a str>,
    /// The supporting lines under the name, in order.
    pub lines: &'a [CardLine],
    /// Whether the card is the pane's selected row.
    pub selected: bool,
    /// Whether the card takes clicks.
    pub clickable: bool,
}

impl Card<'_> {
    /// The card's accessible name: its badge and its name, so a reader hears
    /// what the row is and what state it is in as one item.
    ///
    /// # Returns
    ///
    /// The badge's label and the row's name, or whichever of the two exists.
    fn name(&self) -> String {
        let name = self.headline.or(self.body).unwrap_or_default();
        match (self.badge.0.is_empty(), name.is_empty()) {
            (false, false) => format!("{}, {name}", self.badge.0),
            (false, true) => self.badge.0.to_string(),
            _ => name.to_string(),
        }
    }

    /// The facts the card draws beside its name, for the reader who cannot see
    /// them.
    ///
    /// # Returns
    ///
    /// The trailing facts and the supporting lines, joined; empty when the
    /// card draws none.
    fn description(&self) -> String {
        let mut facts: Vec<&str> = Vec::with_capacity(self.lines.len() + 1);
        if !self.trailing.is_empty() {
            facts.push(self.trailing);
        }
        facts.extend(self.lines.iter().map(|line| line.text.as_str()));
        facts.join(" - ")
    }
}

/// One card's line heights, its inset and the fonts those lines are painted
/// in, in points, every one of them measured from the window.
///
/// [`Metrics::height`] and [`card`] both read this, so the room a card reserves
/// and the text drawn in it are one rule.
#[derive(Clone, Debug)]
pub struct Metrics {
    /// Between the card's edge and its content.
    inset: f32,
    /// Between one block of the card and the next.
    gap: f32,
    /// The first line, which also holds the badge and the trailing facts.
    badge_line: f32,
    /// The headline line.
    headline: f32,
    /// The body line.
    body: f32,
    /// One supporting line.
    support: f32,
    /// The font the row's name is painted in.
    headline_font: FontId,
    /// The font the row's body text is painted in.
    body_font: FontId,
    /// The font the trailing facts and the supporting lines are painted in.
    support_font: FontId,
}

impl Metrics {
    /// Measure a card from `ctx`'s type scale and its fonts.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the window's context, for its style and its fonts.
    ///
    /// # Returns
    ///
    /// The metrics every card of the pane is laid out and drawn with.
    #[must_use]
    pub fn new(ctx: &egui::Context) -> Self {
        let scale = type_scale(ctx);
        let headline_font = label_font(ctx, text_size::BODY * scale);
        let body_font = FontId::proportional(text_size::BODY * scale);
        let support_font = FontId::proportional(text_size::SMALL * scale);
        let row = |font: &FontId| ctx.fonts_mut(|fonts| fonts.row_height(font));
        let support = row(&support_font);
        Self {
            inset: space::MD,
            gap: space::SM,
            // Never shorter than the badge that shares the line.
            badge_line: support.max(badge::HEIGHT),
            headline: row(&headline_font),
            body: row(&body_font),
            support,
            headline_font,
            body_font,
            support_font,
        }
    }

    /// How tall `card` is: its inset twice, its first line, and every block it
    /// has content for. [`card`] allocates exactly this.
    ///
    /// # Arguments
    ///
    /// * `card` - the card to measure.
    ///
    /// # Returns
    ///
    /// The card's height, in points.
    #[must_use]
    pub fn height(&self, card: &Card<'_>) -> f32 {
        let mut height = 2.0f32.mul_add(self.inset, self.badge_line);
        if card.headline.is_some() {
            height += self.gap + self.headline;
        }
        if card.body.is_some() {
            height += self.gap + self.body;
        }
        (card.lines.len() as f32).mul_add(self.gap + self.support, height)
    }

    /// The pane's scroll unit: the height of one supporting line, which
    /// app-core's Ctrl+PageUp/PageDown offset is counted in.
    ///
    /// # Returns
    ///
    /// The supporting line's height, in points.
    #[must_use]
    pub fn line(&self) -> f32 {
        self.support
    }
}

/// Draw one card, returning its response.
///
/// The card is one list item: a click anywhere on it is the row's click, its
/// accessible name is what it draws (`Card::name`), and the facts beside the
/// name are its description. A selected card fills with `secondary_container`
/// and takes `on_secondary_container` ink, as a selected list item does. A
/// clickable card draws the Material state layer, the focus ring and a pointing
/// cursor, so it behaves like every other Material surface in the window.
///
/// Every field is drawn whatever the others did: a line that does not fit is cut
/// with an ellipsis, and the whole text of each cut line is given back in the
/// card's one hover tooltip.
///
/// # Arguments
///
/// * `ui` - the pane's body; the card fills its available width.
/// * `palette` - the colours to draw with.
/// * `metrics` - the line heights and fonts the pane was measured with.
/// * `card` - the card's content and state.
///
/// # Returns
///
/// The card's response.
pub fn card(ui: &mut egui::Ui, palette: &Palette, metrics: &Metrics, card: &Card<'_>) -> Response {
    let sense = if card.clickable {
        Sense::click()
    } else {
        Sense::hover()
    };
    let size = Vec2::new(ui.available_width(), metrics.height(card));
    let (rect, mut response) = ui.allocate_exact_size(size, sense);
    response.widget_info(|| {
        WidgetInfo::selected(Role::ListItem, ui.is_enabled(), card.selected, card.name())
    });
    let description = card.description();
    if !description.is_empty() {
        ui.ctx()
            .accesskit_node_builder(response.id, |node| node.set_description(description));
    }
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let m3 = &palette.m3;
    let radius = card::corner_radius();
    let fill = if card.selected {
        rgb(m3.secondary_container)
    } else {
        rgb(m3.surface)
    };
    card::paint_card_filled(ui, CardKind::Outlined, palette, rect, fill);
    let content = rgb(if card.selected {
        m3.on_secondary_container
    } else {
        m3.on_surface
    });
    let variant = rgb(supporting_role(m3, card.selected));
    if card.clickable {
        paint_state_layer(ui, &response, radius, content);
        paint_focus_ring(ui, &response, radius, palette);
        response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }

    let left = rect.left() + metrics.inset;
    let right = rect.right() - metrics.inset;
    let mut y = rect.top() + metrics.inset;
    // Every line that had to be cut, in the order the card draws them, so the
    // tooltip gives back all of the text the pane could not show rather than
    // only the first line that did not fit.
    let mut cut: Vec<String> = Vec::new();
    // The first line: the state badge at the left edge and the row's facts at
    // the right, so the state is at a fixed place on every card.
    let centre = y + metrics.badge_line / 2.0;
    let mut facts_left = left;
    if !card.badge.0.is_empty() {
        let badge_rect = Rect::from_min_size(
            egui::pos2(left, centre - badge::HEIGHT / 2.0),
            badge::badge_size(ui, card.badge.0),
        );
        badge::paint_badge(ui, palette, card.badge.1, card.badge.0, badge_rect);
        facts_left = badge_rect.right() + space::SM;
    }
    if !card.trailing.is_empty() {
        let galley = elided_galley(
            ui,
            card.trailing,
            metrics.support_font.clone(),
            variant,
            (right - facts_left).max(0.0),
        );
        if galley.elided {
            cut.push(card.trailing.to_string());
        }
        paint_right(ui, &galley, variant, right, centre);
    }
    y += metrics.badge_line;
    if let Some(headline) = card.headline.filter(|text| !text.is_empty()) {
        y += metrics.gap;
        if paint_line(
            ui,
            headline,
            metrics.headline_font.clone(),
            card.headline_colour,
            left,
            right,
            y + metrics.headline / 2.0,
        ) {
            cut.push(headline.to_string());
        }
        y += metrics.headline;
    }
    if let Some(body) = card.body.filter(|text| !text.is_empty()) {
        y += metrics.gap;
        if paint_line(
            ui,
            body,
            metrics.body_font.clone(),
            content,
            left,
            right,
            y + metrics.body / 2.0,
        ) {
            cut.push(body.to_string());
        }
        y += metrics.body;
    }
    for line in card.lines {
        y += metrics.gap;
        if paint_line(
            ui,
            &line.text,
            metrics.support_font.clone(),
            line_colour(line.tone, palette, card.selected),
            left,
            right,
            y + metrics.support / 2.0,
        ) {
            cut.push(line.text.clone());
        }
        y += metrics.support;
    }
    if cut.is_empty() {
        response
    } else {
        plain_tooltip(response, palette, &cut.join("\n"))
    }
}

/// The colour `tone` is drawn in on a card that is, or is not, the pane's
/// selected row.
///
/// `secondary_container` is only checked against its own `on_` role, so a
/// selected card draws every supporting line in that ink; on the surface each
/// line keeps the role its tone names.
///
/// # Arguments
///
/// * `tone` - what the line reports.
/// * `palette` - the colours to draw with.
/// * `selected` - whether the card is the pane's selected row.
///
/// # Returns
///
/// The line's colour.
fn line_colour(tone: LineTone, palette: &Palette, selected: bool) -> Color32 {
    let m3 = &palette.m3;
    match (tone, selected) {
        (_, true) | (LineTone::Supporting, false) => rgb(supporting_role(m3, selected)),
        (LineTone::Accent(role), false) => rgb(role),
        (LineTone::Error, false) => rgb(m3.error),
    }
}

/// Paint `galley` with its right edge at `right`, vertically centred on
/// `centre_y`.
fn paint_right(
    ui: &egui::Ui,
    galley: &std::sync::Arc<egui::Galley>,
    colour: Color32,
    right: f32,
    centre_y: f32,
) {
    let size = galley.size();
    ui.painter().galley(
        egui::pos2(right - size.x, centre_y - size.y / 2.0),
        galley.clone(),
        colour,
    );
}

/// Paint `text` in `font` on one line, cut with an ellipsis to the room
/// between `left` and `right`.
///
/// # Returns
///
/// Whether the line had to be cut.
fn paint_line(
    ui: &egui::Ui,
    text: &str,
    font: FontId,
    colour: Color32,
    left: f32,
    right: f32,
    centre_y: f32,
) -> bool {
    let galley = elided_galley(ui, text, font, colour, (right - left).max(0.0));
    let cut = galley.elided;
    let pos = egui::pos2(left, centre_y - galley.size().y / 2.0);
    ui.painter().galley(pos, galley, colour);
    cut
}

/// The pixel scroll offset this frame's line offset asks for, for a pane the
/// reader scrolls with Ctrl+PageUp/PageDown.
///
/// app-core counts that offset in lines (`Follow`); a pane of cards nudges its
/// scroll area by [`Metrics::line`] for each one, keeping the offset it
/// already has. Only a *change* moves the pane, so a scroll area the reader has
/// dragged keeps its place.
///
/// Call it in the same ui the pane's [`ScrollArea`] is created in, before the
/// scroll area is shown.
///
/// # Arguments
///
/// * `ui` - the ui the pane's scroll area is created in.
/// * `salt` - the scroll area's id salt, unique per pane.
/// * `follow` - the App's offset for this pane, in lines.
/// * `line` - the height of one line, in points.
///
/// # Returns
///
/// The scroll offset to apply, or `None` when the offset did not change.
#[must_use]
pub fn follow_offset(ui: &mut egui::Ui, salt: &str, follow: Follow, line: f32) -> Option<f32> {
    let (lines, sign) = match follow {
        Follow::None => return None,
        Follow::FromBottom(lines) => (lines, -1.0),
        Follow::FromTop(lines) => (lines, 1.0),
    };
    let id = ui.make_persistent_id(salt);
    let memo = id.with("cards_follow");
    let last = ui.ctx().data(|data| data.get_temp::<u16>(memo));
    ui.ctx().data_mut(|data| data.insert_temp(memo, lines));
    let before = last.filter(|before| *before != lines)?;
    let offset =
        egui::scroll_area::State::load(ui.ctx(), id).map_or(0.0, |state| state.clamped_offset().y);
    let delta = f32::from(lines) - f32::from(before);
    Some((sign * delta).mul_add(line, offset).max(0.0))
}

/// Bring `rect` (the cursor's card) into view when the cursor moved since the
/// last frame.
///
/// The cursor is moved with the keys, so the card it lands on is the one the
/// reader must see next; a pointer that scrolls the pane does not move the
/// cursor and so does not fight the scroll.
///
/// # Arguments
///
/// * `ui` - the ui inside the pane's scroll area.
/// * `salt` - the scroll area's id salt, unique per pane.
/// * `cursor` - the selected row.
/// * `rect` - the rectangle the selected row was drawn in.
pub fn keep_in_view(ui: &mut egui::Ui, salt: &str, cursor: usize, rect: Rect) {
    let memo = ui.make_persistent_id(salt).with("cards_cursor");
    let last = ui.ctx().data(|data| data.get_temp::<usize>(memo));
    if last == Some(cursor) {
        return;
    }
    ui.ctx().data_mut(|data| data.insert_temp(memo, cursor));
    ui.scroll_to_rect(rect, Some(Align::Center));
}

/// Draw the pane's empty state: what the pane will hold, then what puts
/// something in it.
///
/// # Arguments
///
/// * `ui` - the pane's body.
/// * `palette` - the colours.
/// * `text` - what the pane will hold.
/// * `hint` - the line under it.
pub fn empty_state(ui: &mut egui::Ui, palette: &Palette, text: &str, hint: &str) {
    let m3 = &palette.m3;
    ui.add_space(space::SM);
    strip::line(
        ui,
        palette,
        text,
        text_size::BODY,
        rgb(m3.on_surface),
        Weight::Strong,
    );
    strip::paragraph(ui, hint, text_size::SMALL, rgb(m3.on_surface_variant));
}

/// The scroll area both panes' card lists are drawn in.
///
/// # Arguments
///
/// * `salt` - the scroll area's id salt, unique per pane.
///
/// # Returns
///
/// The scroll area, sized to the pane and scrolling from the top.
#[must_use]
pub fn scroll_area(salt: &str) -> ScrollArea {
    ScrollArea::vertical()
        .id_salt(salt)
        .auto_shrink([false, false])
}
