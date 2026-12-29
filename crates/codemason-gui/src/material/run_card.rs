//! A card of the session map for a run: a `/loop` or a `/spec impl`, with what it
//! does, how far it has come and what can be done with it.
//!
//! [`run_card`] draws into a rectangle of the caller's choosing, like
//! [`super::map_card`], whose colours and buttons it shares.
//!
//! Dependencies: `egui`, and this crate's palette, icons and metrics.

use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{
    Color32, CornerRadius, FontId, Galley, Rect, Response, Role, Sense, Stroke, StrokeKind,
    UiBuilder, WidgetInfo, pos2, vec2,
};

use super::feedback::{TRACK_HEIGHT, paint_progress_in};
use super::map_card::{GAP, MapTone, PADDING, PillButton, PillSize, button_places, paint_icon};
use super::{elided_galley, label_font, one_line, paint_focus_ring};
use crate::icons::Icon;
use crate::metrics::{radius, text_size};
use crate::palette::{Palette, rgb};

/// Size of the icon, in points.
const ICON_SIZE: f32 = 20.0;

/// Room between two lines, and above and below the bar.
const LINE_GAP: f32 = 2.0;
const BAR_GAP: f32 = 4.0;

/// The least room between the last line and the first button.
const BUTTON_ROOM: f32 = 4.0;

/// The least room above the lines of a high card.
const TOP_ROOM: f32 = 8.0;

/// A piece of the line below the title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    /// Words.
    Text(String),
    /// A command or an id, in the monospace font.
    Code(String),
}

impl Part {
    /// What it says.
    fn text(&self) -> &str {
        match self {
            Self::Text(text) | Self::Code(text) => text,
        }
    }
}

/// A button of a [`RunCard`].
#[derive(Debug, Clone, Copy)]
pub struct RunAction<'a> {
    /// Its label.
    pub label: &'a str,
    /// The icon behind the label.
    pub icon: Option<Icon>,
    /// Whether it is only outlined, as the less important one.
    pub is_outlined: bool,
}

/// What a run's card shows.
#[derive(Debug, Clone, Copy)]
pub struct RunCard<'a> {
    /// What runs, or how it ended; drawn on one line.
    pub title: &'a str,
    /// What it works on, on one line, or on more in a high card.
    pub detail: &'a [Part],
    /// How far it has come, 0 to 1; `None` draws no bar.
    pub progress: Option<f32>,
    /// Its numbers and limits, on one line, or on more in a high card.
    pub facts: &'a str,
    /// The colour family of its state, which also chooses the icon.
    pub tone: MapTone,
    /// Its buttons, the main one last.
    pub actions: &'a [RunAction<'a>],
}

/// The parts of a drawn run card.
#[derive(Debug)]
pub struct RunCardResponse {
    /// The card itself.
    pub card: Response,
    /// Its buttons, in the order of [`RunCard::actions`].
    pub actions: Vec<Response>,
}

/// Draw the card of a run into `rect`.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `rect` - where the card goes. Its buttons hang over the bottom edge. With two of
///   them and room for all lines above, the card is high: the last line then does not
///   end at the buttons, and long lines wrap into the room that is left.
/// * `card` - what it shows.
/// * `pulse` - how far the icon of [`MapTone::Working`] has turned, 0 to 1; 0
///   without motion.
///
/// # Returns
///
/// The card's response, named after all its lines, and those of its buttons,
/// each named `label title`. All of them take the keyboard; the card cannot be
/// pressed.
///
/// The caller gives each card a scope of its own, since the ids of the buttons come
/// from `ui` and their labels.
pub fn run_card(
    ui: &mut egui::Ui,
    palette: &Palette,
    rect: Rect,
    card: &RunCard<'_>,
    pulse: f32,
) -> RunCardResponse {
    let response = ui.allocate_rect(rect, Sense::focusable_noninteractive());
    let detail: String = card.detail.iter().map(Part::text).collect();
    let lines = [card.title, &detail, card.facts];
    let name = lines.map(str::trim).into_iter().filter(|l| !l.is_empty());
    let name = name.collect::<Vec<_>>().join(", ");
    response.widget_info(|| WidgetInfo::labeled(Role::Group, ui.is_enabled(), &name));

    let buttons: Vec<PillButton<'_>> = (card.actions.iter())
        .map(|action| PillButton {
            label: action.label,
            icon: action.icon,
            is_outlined: action.is_outlined,
            size: PillSize::Card,
        })
        .collect();
    let places = button_places(ui, rect, &buttons);
    if ui.is_rect_visible(rect) {
        paint(ui, palette, &response, card, pulse, places.first());
    }
    let buttons = buttons.into_iter().zip(places);
    // Each has an id of its own: when the state changes, another button can take its
    // place, which must not get its focus or a press that began on it.
    let card_id = ui.unique_id();
    let actions = buttons
        .map(|(button, place)| {
            let own = UiBuilder::new().scope_id(card_id.with(button.label));
            ui.scope_builder(own, |ui| button.show(ui, palette, place, card.title))
                .inner
        })
        .collect();
    RunCardResponse {
        card: response,
        actions,
    }
}

/// Paint `card`, whose first button is at `button`.
fn paint(
    ui: &egui::Ui,
    palette: &Palette,
    response: &Response,
    card: &RunCard<'_>,
    pulse: f32,
    button: Option<&Rect>,
) {
    let m3 = &palette.m3;
    let rect = response.rect;
    let corner = CornerRadius::same(radius::MD);
    let tone = card.tone.colour(palette);
    let border = if card.tone == MapTone::Resting {
        rgb(m3.outline_variant)
    } else {
        tone
    };
    ui.painter().rect(
        rect,
        corner,
        rgb(m3.surface_container_high),
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    let (icon, turn) = match card.tone {
        MapTone::Working => (Icon::Autofix, pulse),
        MapTone::Waiting | MapTone::Bad => (Icon::Warning, 0.0),
        MapTone::Good | MapTone::Done => (Icon::Check, 0.0),
        MapTone::Resting | MapTone::Watching => (Icon::Pause, 0.0),
    };
    let centre = pos2(rect.left() + PADDING + ICON_SIZE / 2.0, rect.center().y);
    paint_icon(ui, icon, centre, ICON_SIZE, tone, turn);

    let left = rect.left() + PADDING + ICON_SIZE + GAP;
    let width = rect.right() - PADDING - left;
    let (strong, muted) = (rgb(m3.on_surface), rgb(m3.on_surface_variant));
    let bold = label_font(ui.ctx(), text_size::BODY - 1.0);
    let title = elided_galley(ui, &one_line(card.title), bold, strong, width);
    let bar = card
        .progress
        .map_or(LINE_GAP, |_| BAR_GAP.mul_add(2.0, TRACK_HEIGHT));
    let detail = |rows| parts_galley(ui, card.detail, (muted, strong), width, rows);
    let numbers = [Part::Text(card.facts.to_string())];
    let facts = |width, rows| parts_galley(ui, &numbers, (muted, strong), width, rows);

    let row = facts(width, 1).size().y;
    let fixed = title.size().y + LINE_GAP + bar;
    let above = button.map_or(rect.bottom(), |button| button.top() - BUTTON_ROOM);
    let spare = row.mul_add(-2.0, above - rect.top() - TOP_ROOM - fixed);
    let (detail, facts, middle) = if card.actions.len() > 1 && spare >= 0.0 {
        // The detail wraps first, and the facts into what it leaves.
        let rows = 2 + (spare / row) as usize;
        let detail = detail(rows - 1);
        let facts = facts(width, rows - detail.rows.len().max(1));
        let middle = f32::midpoint(rect.top() + TOP_ROOM, above);
        (detail, facts, middle)
    } else {
        let end = button.map_or(f32::INFINITY, |button| button.left() - BUTTON_ROOM);
        let facts = facts(width.min(end - left), 1);
        (detail(1), facts, rect.center().y)
    };
    let height = fixed + detail.size().y + facts.size().y;
    let mut at = pos2(left, middle - height / 2.0);
    let below = at.y + title.size().y + LINE_GAP;
    ui.painter().galley(at, title, strong);
    at.y = below;
    let below = at.y + detail.size().y;
    ui.painter().galley(at, detail, muted);
    if let Some(progress) = card.progress {
        let track = Rect::from_min_size(pos2(left, below + BAR_GAP), vec2(width, TRACK_HEIGHT));
        paint_progress_in(ui, palette, track, Some(progress), tone);
    }
    at.y = below + bar;
    ui.painter().galley(at, facts, muted);
    paint_focus_ring(ui, response, corner, palette);
}

/// `parts` on at most `rows` lines, the last one cut with an ellipsis to `width`; the
/// text in the first of `colours` and the code in the second.
fn parts_galley(
    ui: &egui::Ui,
    parts: &[Part],
    (text, code): (Color32, Color32),
    width: f32,
    rows: usize,
) -> Arc<Galley> {
    let mut job = LayoutJob::default();
    for part in parts {
        let (font, colour) = match part {
            Part::Text(_) => (FontId::proportional(text_size::SMALL), text),
            Part::Code(_) => (FontId::monospace(text_size::SMALL), code),
        };
        let format = TextFormat::simple(font, colour);
        job.append(&one_line(part.text()), 0.0, format);
    }
    job.wrap = TextWrapping {
        max_rows: rows,
        // One line is cut at a letter, more are broken between words.
        break_anywhere: rows == 1,
        ..TextWrapping::truncate_at_width(width.max(0.0))
    };
    ui.fonts_mut(|fonts| fonts.layout_job(job))
}
