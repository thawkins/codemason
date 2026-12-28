//! A card of the session map: a session, an agent or a pull/merge request, with
//! its state as an icon and in words, and at most two buttons.
//!
//! [`map_card`] draws into a rectangle of the caller's choosing, such as a place
//! on a pan-and-zoom canvas. The colours of a [`MapTone`] only repeat what the
//! icon and the words say. The parts it shares with [`super::run_card`] are here
//! too: the colours, the turning icon and the pill button.
//!
//! It is not a Material 3 component; it is made of the outlined card, the
//! Material colour roles and the filled button.
//!
//! Dependencies: `egui`, and this crate's palette, icons and metrics.

use std::f32::consts::TAU;
use std::sync::Arc;

use egui::epaint::TextShape;
use egui::{
    Align2, Color32, CornerRadius, Galley, Pos2, Rect, Response, Role, Sense, Stroke, StrokeKind,
    UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};

use super::{
    elided_galley, icon_galley, label_font, one_line, paint_focus_ring, paint_state_layer,
    text_galley,
};
use crate::icons::Icon;
use crate::metrics::{radius, text_size};
use crate::palette::{Palette, readable_text, rgb};

/// Padding beside the content of a card, in points.
pub(super) const PADDING: f32 = 12.0;

/// Gap between the icon and the text, in points.
pub(super) const GAP: f32 = 10.0;

/// Size of the state icon, in points, and that of a small card.
const ICON_SIZE: f32 = 22.0;
const SMALL_ICON_SIZE: f32 = 17.0;

/// The most of a small card's text that its state takes; the rest is its title.
const SMALL_STATE_SHARE: f32 = 0.65;

/// Height of a card's button, in points, and that on a small card.
pub(super) const BUTTON_HEIGHT: f32 = 28.0;
const SMALL_BUTTON_HEIGHT: f32 = 22.0;

/// Height of a button in a toolbar, in points.
const TOOLBAR_BUTTON_HEIGHT: f32 = 36.0;

/// How far a button hangs over the bottom of its card: less than the room to the
/// card below.
const BUTTON_OVERHANG: f32 = 11.0;

/// Gap between two buttons, and between a button and the card's right edge.
const BUTTON_INSET: f32 = 4.0;

/// Gap between a small card and its button.
const BUTTON_GAP: f32 = 6.0;

/// Padding beside a button's label, in points.
const BUTTON_PADDING: f32 = 12.0;

/// Size of a button's icon, in points.
const BUTTON_ICON_SIZE: f32 = 17.0;

/// Room before and behind a button's icon: less than beside a label, as an icon
/// has some of its own.
const BUTTON_ICON_ROOM: f32 = 4.0;
const BUTTON_ICON_END: f32 = 8.0;

/// Width of the glow around a card that waits, at rest and at its widest.
const GLOW: (f32, f32) = (3.0, 6.0);

/// The opacity of that glow, at rest and at its widest.
const GLOW_OPACITY: (f32, f32) = (0.18, 0.08);

/// The colour family of a card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapTone {
    /// Work is going on.
    Working,
    /// Waits for the person.
    Waiting,
    /// Waits for something that wakes it by itself.
    Watching,
    /// All is well.
    Good,
    /// Something is wrong.
    Bad,
    /// Nothing happens.
    Resting,
    /// Has finished.
    Done,
}

impl MapTone {
    /// The tone's colour, for a border, an icon or a line.
    ///
    /// # Arguments
    ///
    /// * `palette` - the colours.
    ///
    /// # Returns
    ///
    /// The colour. Small text takes [`readable_text`] of it.
    #[must_use]
    pub const fn colour(self, palette: &Palette) -> Color32 {
        match self {
            Self::Working => rgb(palette.m3.primary),
            Self::Waiting => palette.warning,
            Self::Watching => palette.info,
            Self::Good => palette.success,
            Self::Bad => palette.error,
            Self::Resting => rgb(palette.m3.on_surface_variant),
            Self::Done => palette.done,
        }
    }
}

/// What a card shows.
#[derive(Debug, Clone, Copy)]
pub struct MapCard<'a> {
    /// The name of what it stands for; any text, drawn on one line.
    pub title: &'a str,
    /// One more fact, or empty. A small card does not draw it.
    pub detail: &'a str,
    /// The state in words.
    pub state: &'a str,
    /// What is drawn in place of `state` where that has no room. A small card has
    /// none.
    pub short_state: Option<&'a str>,
    /// The icon of the state.
    pub icon: Icon,
    /// The colour family of the state.
    pub tone: MapTone,
    /// Whether it is one line high, with the state at the right.
    pub is_small: bool,
    /// Whether it stands for a request: rounder, on a darker fill, and a button.
    pub is_round: bool,
    /// Whether the card itself can be pressed; one of a request always can.
    pub is_pressable: bool,
    /// The label of its button.
    pub action: Option<&'a str>,
    /// The label of a second button, left of the first one. A small card has no room
    /// for it.
    pub other_action: Option<&'a str>,
}

/// The parts of a drawn card.
#[derive(Debug)]
pub struct MapCardResponse {
    /// The card itself.
    pub card: Response,
    /// Its button, if it has one.
    pub action: Option<Response>,
    /// Its second button, if it has one.
    pub other_action: Option<Response>,
}

/// Draw a card of the session map into `rect`.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `rect` - where the card goes. Its buttons hang over the bottom edge; that of a
///   small card stands right of it.
/// * `card` - what it shows.
/// * `pulse` - how far its motion has come, 0 to 1 and again: a turn of the icon
///   of [`MapTone::Working`], a pulse of the glow of [`MapTone::Waiting`]. 0
///   without motion.
///
/// # Returns
///
/// The card's response, named `title, state`, and those of its buttons, each named
/// `label title`. All of them take the keyboard.
///
/// The caller gives each card a scope of its own, since the ids of the buttons come
/// from `ui` and their labels.
pub fn map_card(
    ui: &mut egui::Ui,
    palette: &Palette,
    rect: Rect,
    card: &MapCard<'_>,
    pulse: f32,
) -> MapCardResponse {
    let (sense, role) = if card.is_round || card.is_pressable {
        (Sense::click(), Role::Button)
    } else {
        (Sense::focusable_noninteractive(), Role::Group)
    };
    let response = ui.allocate_rect(rect, sense);
    let name = format!("{}, {}", card.title, card.state);
    response.widget_info(|| WidgetInfo::labeled(role, ui.is_enabled(), &name));
    let pill = |label, is_outlined| PillButton {
        label,
        icon: Some(Icon::ChevronRight),
        is_outlined,
        size: if card.is_small {
            PillSize::Small
        } else {
            PillSize::Card
        },
    };
    let action = card.action.map(|label| pill(label, false));
    let other = card.other_action.filter(|_| !card.is_small);
    let other = other.map(|label| pill(label, action.is_some()));
    let buttons: Vec<PillButton<'_>> = other.into_iter().chain(action).collect();
    let places = if card.is_small {
        let beside = |button: &PillButton<'_>| {
            let size = button.size(ui);
            let min = rect.right_center() + vec2(BUTTON_GAP, -size.y / 2.0);
            Rect::from_min_size(min, size)
        };
        buttons.iter().map(beside).collect()
    } else {
        button_places(ui, rect, &buttons)
    };
    if ui.is_rect_visible(rect.expand(GLOW.1)) {
        let below = places.first().map_or(f32::INFINITY, Rect::top);
        paint(ui, palette, &response, card, pulse, below);
    }
    // Each has an id of its own: when the state changes, the other button can take its
    // place, which must not get its focus or a press that began on it.
    let card_id = ui.unique_id();
    let mut drawn = buttons.into_iter().zip(places).map(|(button, place)| {
        let own = UiBuilder::new().scope_id(card_id.with(button.label));
        ui.scope_builder(own, |ui| button.show(ui, palette, place, card.title))
            .inner
    });
    let other_action = other.and_then(|_| drawn.next());
    MapCardResponse {
        card: response,
        action: drawn.next(),
        other_action,
    }
}

/// Paint the surface, the icon and the lines of `card`. The lines of one that is not
/// small end above `button`, the top of its button, so that none has to be cut short.
fn paint(
    ui: &egui::Ui,
    palette: &Palette,
    response: &Response,
    card: &MapCard<'_>,
    pulse: f32,
    button: f32,
) {
    let m3 = &palette.m3;
    let rect = response.rect;
    let corner = CornerRadius::same(match (card.is_small, card.is_round) {
        (true, _) => radius::SM,
        (false, true) => radius::LG,
        (false, false) => radius::MD,
    });
    let fill = if card.is_round {
        rgb(m3.surface)
    } else {
        rgb(m3.surface_container_high)
    };
    let tone = card.tone.colour(palette);
    // A session's border also says that it works. That of an agent or a request
    // stands out only for what a person has to look at.
    let is_session = !card.is_small && !card.is_round;
    let border = match card.tone {
        MapTone::Waiting | MapTone::Bad => tone,
        MapTone::Working if is_session => tone,
        MapTone::Working | MapTone::Watching | MapTone::Good | MapTone::Resting | MapTone::Done => {
            rgb(m3.outline_variant)
        }
    };
    if is_session && card.tone == MapTone::Waiting {
        paint_glow(ui, rect, corner, tone, pulse);
    }
    ui.painter().rect_filled(rect, corner, fill);
    paint_state_layer(ui, response, corner, rgb(m3.on_surface));
    let stroke = Stroke::new(1.0, border);
    ui.painter()
        .rect_stroke(rect, corner, stroke, StrokeKind::Inside);

    let icon_size = if card.is_small {
        SMALL_ICON_SIZE
    } else {
        ICON_SIZE
    };
    let centre = pos2(rect.left() + PADDING + icon_size / 2.0, rect.center().y);
    let turn = if card.tone == MapTone::Working {
        pulse
    } else {
        0.0
    };
    paint_icon(ui, card.icon, centre, icon_size, tone, turn);

    let left = rect.left() + PADDING + icon_size + GAP;
    let width = rect.right() - PADDING - left;
    let on_surface = rgb(m3.on_surface);
    let small = egui::FontId::proportional(text_size::SMALL);
    let ink = readable_text(fill, tone);
    let title = one_line(card.title);
    if card.is_small {
        let most = width * SMALL_STATE_SHARE;
        let state = elided_galley(ui, card.state, small, ink, most);
        let font = label_font(ui.ctx(), text_size::SMALL);
        let room = width - state.size().x - GAP;
        let title = elided_galley(ui, &title, font, on_surface, room);
        let y = |galley: &Galley| rect.center().y - galley.size().y / 2.0;
        let state_at = pos2(rect.right() - PADDING - state.size().x, y(&state));
        ui.painter()
            .galley(pos2(left, y(&title)), title, on_surface);
        ui.painter().galley(state_at, state, ink);
    } else {
        let muted = rgb(m3.on_surface_variant);
        let bold = label_font(ui.ctx(), text_size::BODY);
        let mut lines = vec![(
            elided_galley(ui, &title, bold, on_surface, width),
            on_surface,
        )];
        if !card.detail.is_empty() {
            let detail = one_line(card.detail);
            lines.push((
                elided_galley(ui, &detail, small.clone(), muted, width),
                muted,
            ));
        }
        let mut state = elided_galley(ui, card.state, small.clone(), ink, width);
        if let Some(short) = card.short_state.filter(|_| state.elided) {
            state = elided_galley(ui, short, small, ink, width);
        }
        lines.push((state, ink));
        paint_lines(ui, pos2(left, rect.center().y), button, lines);
    }
    paint_focus_ring(ui, response, corner, palette);
}

/// Paint `lines` below each other, their left edge at `at` and their middle at
/// its height, or higher if they would reach below `bottom`.
fn paint_lines(ui: &egui::Ui, at: Pos2, bottom: f32, lines: Vec<(Arc<Galley>, Color32)>) {
    let height: f32 = lines.iter().map(|(line, _)| line.size().y + LINE_GAP).sum();
    let height = height - LINE_GAP;
    let mut y = (at.y - height / 2.0).min(bottom - LINE_CLEARANCE - height);
    for (line, colour) in lines {
        let below = y + line.size().y + LINE_GAP;
        ui.painter().galley(pos2(at.x, y), line, colour);
        y = below;
    }
}

/// The least room between the last line of a card and its button.
const LINE_CLEARANCE: f32 = 1.0;

/// Room between two lines of a card, in points.
const LINE_GAP: f32 = 2.0;

/// Paint the glow around a card that waits, as far into its pulse as `pulse`.
pub(super) fn paint_glow(
    ui: &egui::Ui,
    rect: Rect,
    corner: CornerRadius,
    colour: Color32,
    pulse: f32,
) {
    // Out and back again.
    let wide = 1.0 - (2.0f32.mul_add(pulse, -1.0)).abs();
    let width = egui::lerp(GLOW.0..=GLOW.1, wide);
    let opacity = egui::lerp(GLOW_OPACITY.0..=GLOW_OPACITY.1, wide);
    let stroke = Stroke::new(width, colour.gamma_multiply(opacity));
    ui.painter()
        .rect_stroke(rect, corner, stroke, StrokeKind::Outside);
}

/// Paint `icon` around `centre`, turned clockwise by `turn` of a circle.
pub(super) fn paint_icon(
    ui: &egui::Ui,
    icon: Icon,
    centre: Pos2,
    size: f32,
    colour: Color32,
    turn: f32,
) {
    let galley = icon_galley(ui, icon, size, colour);
    let at = centre - galley.size() / 2.0;
    let shape = TextShape::new(at, galley, colour);
    ui.painter()
        .add(shape.with_angle_and_anchor(turn * TAU, Align2::CENTER_CENTER));
}

/// The label of [`waiting_button`] as a button.
const fn waiting_pill(label: &str) -> PillButton<'_> {
    PillButton {
        label,
        icon: Some(Icon::ChevronRight),
        is_outlined: false,
        size: PillSize::Toolbar,
    }
}

/// The room that [`waiting_button`] takes, in points.
///
/// # Arguments
///
/// * `ui` - for the fonts.
/// * `label` - its label.
#[must_use]
pub fn waiting_button_size(ui: &egui::Ui, label: &str) -> Vec2 {
    waiting_pill(label).size(ui)
}

/// Draw a button that leads to what waits for the person, in the colour of
/// [`MapTone::Waiting`], where the layout of `ui` puts it.
///
/// # Arguments
///
/// * `ui` - the ui to draw in, such as a toolbar.
/// * `palette` - the colours.
/// * `label` - what it says, which is also its accessible name.
///
/// # Returns
///
/// Its response.
pub fn waiting_button(ui: &mut egui::Ui, palette: &Palette, label: &str) -> Response {
    let button = waiting_pill(label);
    let (_, rect) = ui.allocate_space(button.size(ui));
    button.show(ui, palette, rect, "")
}

/// Where a [`PillButton`] is, which decides how large it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PillSize {
    /// Beside a small card.
    Small,
    /// Over the edge of a card.
    Card,
    /// In a row with other controls.
    Toolbar,
}

/// The button of a card on the map.
#[derive(Debug, Clone, Copy)]
pub(super) struct PillButton<'a> {
    pub(super) label: &'a str,
    /// The icon behind the label.
    pub(super) icon: Option<Icon>,
    /// Whether it is the less important one.
    pub(super) is_outlined: bool,
    pub(super) size: PillSize,
}

impl PillButton<'_> {
    /// Its height, in points.
    const fn height(self) -> f32 {
        match self.size {
            PillSize::Small => SMALL_BUTTON_HEIGHT,
            PillSize::Card => BUTTON_HEIGHT,
            PillSize::Toolbar => TOOLBAR_BUTTON_HEIGHT,
        }
    }

    /// What it has at each side beyond the padding of a card's button.
    const fn side_room(self) -> f32 {
        match self.size {
            PillSize::Small | PillSize::Card => 0.0,
            PillSize::Toolbar => 4.0,
        }
    }

    /// Its label in `colour`.
    fn galley(self, ui: &egui::Ui, colour: Color32) -> Arc<Galley> {
        let size = match self.size {
            PillSize::Small => text_size::SMALL,
            PillSize::Card => text_size::BODY - 1.0,
            PillSize::Toolbar => text_size::BODY,
        };
        text_galley(ui, self.label, label_font(ui.ctx(), size), colour)
    }

    /// The room it needs, in points.
    fn size(self, ui: &egui::Ui) -> Vec2 {
        // Measuring only: no pixel is painted, so no colour is needed.
        let label = self.galley(ui, Color32::TRANSPARENT).size().x;
        let side = self.side_room();
        let end = if self.icon.is_some() {
            BUTTON_ICON_ROOM + BUTTON_ICON_SIZE + BUTTON_ICON_END
        } else {
            BUTTON_PADDING
        };
        vec2(side + BUTTON_PADDING + label + end + side, self.height())
    }

    /// Its place over the bottom edge of `card`, left of `right`.
    fn place(self, ui: &egui::Ui, card: Rect, right: f32) -> Rect {
        let corner = pos2(right - BUTTON_INSET, card.bottom() + BUTTON_OVERHANG);
        Rect::from_min_size(corner - self.size(ui), self.size(ui))
    }

    /// Draw it into `rect`, named after itself and `subject`.
    pub(super) fn show(
        self,
        ui: &mut egui::Ui,
        palette: &Palette,
        rect: Rect,
        subject: &str,
    ) -> Response {
        let response = ui.allocate_rect(rect, Sense::click());
        let name = format!("{} {subject}", self.label);
        let name = name.trim_end();
        response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), name));
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let corner = CornerRadius::same((rect.height() / 2.0) as u8);
        let accent = MapTone::Waiting.colour(palette);
        let (fill, ink) = if self.is_outlined {
            let fill = rgb(palette.m3.surface_container_high);
            (fill, readable_text(fill, accent))
        } else {
            (accent, readable_text(accent, rgb(palette.m3.surface)))
        };
        ui.painter().rect_filled(rect, corner, fill);
        if self.is_outlined {
            let stroke = Stroke::new(1.0, accent);
            ui.painter()
                .rect_stroke(rect, corner, stroke, StrokeKind::Inside);
        }
        paint_state_layer(ui, &response, corner, ink);
        let label = self.galley(ui, ink);
        let at = pos2(
            rect.left() + self.side_room() + BUTTON_PADDING,
            rect.center().y - label.size().y / 2.0,
        );
        ui.painter().galley(at, label, ink);
        if let Some(icon) = self.icon {
            let end = self.side_room() + BUTTON_ICON_END;
            let centre = rect.right_center() - vec2(end + BUTTON_ICON_SIZE / 2.0, 0.0);
            paint_icon(ui, icon, centre, BUTTON_ICON_SIZE, ink, 0.0);
        }
        paint_focus_ring(ui, &response, corner, palette);
        response
    }
}

/// Where `buttons` go at the bottom right of a card `rect`, the first one at the
/// left.
pub(super) fn button_places(ui: &egui::Ui, rect: Rect, buttons: &[PillButton<'_>]) -> Vec<Rect> {
    let mut right = rect.right();
    let mut places: Vec<Rect> = buttons
        .iter()
        .rev()
        .map(|button| {
            let place = button.place(ui, rect, right);
            right = place.left();
            place
        })
        .collect();
    places.reverse();
    places
}
