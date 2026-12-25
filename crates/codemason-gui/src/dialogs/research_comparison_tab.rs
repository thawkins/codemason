//! The research viewer's Comparison tab: the ranking of a finished comparison, how
//! much each property counts, and the grid of what was found.
//!
//! The order and the scores come from [`Comparison::ranking`], and the sentence
//! above them from the ranking alone. The reader can try another importance: that
//! changes a copy in the window ([`ComparisonDraft`]) and ranks it again. Nothing is
//! written, and no model is asked. The reasons were written for the saved
//! importance, so the tab says so once it differs, and names the alternative that
//! each is about when that is not plainly the winner.
//!
//! A cell of the grid shows the value, how well web pages back it, and a `!` when
//! pages disagree. Choosing one shows every value with its quote and its page.
//!
//! Every text comes from a page, a model or a file that can have been edited by
//! hand: it is cleaned and drawn as text, never as markup.
//!
//! Dependencies: `codemason-app-core` (the comparison and its cleaning), `egui`, and
//! this crate's Material components.

use codemason_app_core::app::research_documents::{
    Cell, CellState, Comparison, Evidence, Ranked, Reading, SavedComparison, cell_support, is_tie,
    option_support, rank_text, standing, support_text, verdict_reasons,
};
use codemason_app_core::app::research_review_edit::{plain_name, plain_text};
use egui::text::LayoutJob;
use egui::{Align, CornerRadius, Id, Layout, RichText, Role, Vec2, WidgetInfo};

use crate::dialogs::material_hint;
use crate::dialogs::research_view_tabs::{TabAction, show_report_button};
use crate::material::button::focusable_small_button;
use crate::material::feedback::{error_banner, linear_progress};
use crate::material::grid::{COLUMN_WIDTH, GridCell, NAMES_WIDTH, Place, choice_grid};
use crate::material::paint_focus_ring;
use crate::material::rating;
use crate::material::table::{
    TableColumn, column_widths, dense_table_row, table_header, table_row,
};
use crate::metrics::{radius, space, text_size};
use crate::palette::{Palette, rgb};
use crate::panels::keyboard_owner;

/// The title of the stars that say how much each property counts.
pub const IMPORTANCE_LABEL: &str = "Importance";

/// The button that brings the saved importance back.
pub const RESET_LABEL: &str = "Reset importance";

/// What the tab says while the order is not the saved one.
pub const NOT_SAVED: &str =
    "This order uses the importance you set here. It is not saved, and the report keeps its own.";

/// The title of the reasons.
pub const REASONS_LABEL: &str = "Why";

/// The title of the reasons while the importance is not the saved one.
pub const REASONS_FOR_SAVED: &str = "Why, written for the saved importance";

/// What an empty cell says.
pub const NOT_FOUND: &str = "Not found";

/// What a cell says when only one site gives its value.
const ONE_SOURCE: &str = "1 source";

/// What the `!` of a cell means.
pub const PAGES_DIFFER: &str = "Pages give different values";

/// What the tab says beside the grid while no cell is chosen.
pub const CHOOSE_A_CELL: &str =
    "Choose a value to see the pages it is from. ! means that pages give different values.";

/// What the tab says for an item without a comparison.
pub const NO_COMPARISON: &str = "This item has no saved comparison.";

/// What the tab says while the file is read.
pub const READING_COMPARISON: &str = "Reading the comparison";

/// What the columns of the ranking mean.
const RANKING_HINT: &str = "Score is the average from 0 to 10, counted by importance. Coverage is \
     how much of the importance has a score: below 50% is not recommended. Source support says \
     how well web pages back the values. It does not change the order.";

/// The columns of the ranking.
const RANKING: [TableColumn<'static>; 5] = [
    column("Rank", 0.0, 36.0),
    column("Alternative", 3.0, 100.0),
    column("Score", 0.0, 40.0),
    column("Coverage", 1.0, 118.0),
    column("Source support", 0.0, 88.0),
];

/// The place in [`RANKING`] of the names.
const NAMES_COLUMN: usize = 1;

/// A column of the ranking.
const fn column(label: &'static str, share: f32, min_width: f32) -> TableColumn<'static> {
    TableColumn {
        label,
        share,
        min_width,
        sortable: false,
    }
}

/// The width of the importance beside the ranking, in points.
const IMPORTANCE_WIDTH: f32 = 270.0;

/// The narrowest that the ranking is with the importance beside it, in points.
const RANKING_WIDTH: f32 = 420.0;

/// The width of the chosen cell's pages beside the grid, in points.
const DETAIL_WIDTH: f32 = 300.0;

/// The lowest that the grid gets where the view is not lower still, in points.
const GRID_MIN_HEIGHT: f32 = 160.0;

/// In a view that is lower than this the reasons are below the ranking, so that it
/// begins with who leads and not with headings alone, in points.
const LOW_VIEW: f32 = 240.0;

/// The highest importance.
const MOST: u8 = 5;

/// What the tab keeps of the open comparison: the importance being tried, and the
/// chosen cell.
#[derive(Debug, Default)]
pub struct ComparisonDraft {
    /// The comparison made ready to draw, once it is read.
    shown: Option<Shown>,
    /// The chosen cell: a property and an alternative.
    chosen: Option<Place>,
}

/// A comparison made ready to draw, so that a frame does not work it out again.
#[derive(Debug)]
struct Shown {
    /// The comparison with the importance being tried.
    tried: Comparison,
    /// The saved importance of each property.
    saved: Vec<u8>,
    /// The ranking with the importance being tried.
    ranked: Vec<Ranked>,
    /// What that ranking says.
    standing: String,
    /// The reasons of the verdict, each with the place of its alternative.
    reasons: Vec<(usize, String)>,
    /// Several alternatives share the top with the saved importance.
    is_tied: bool,
    /// The names of the alternatives and of the properties.
    alternatives: Vec<String>,
    properties: Vec<String>,
    /// The source support of each alternative.
    support: Vec<String>,
    /// The cells of the grid, by property and alternative.
    cells: Vec<Vec<GridCell>>,
}

impl ComparisonDraft {
    /// Forget the importance being tried and the chosen cell: another comparison was
    /// opened.
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

impl Shown {
    fn new(saved: &Comparison) -> Self {
        let plan = &saved.plan;
        let alternatives: Vec<String> = (plan.alternatives.iter())
            .map(|option| plain_name(&option.name))
            .collect();
        let properties: Vec<String> = (plan.properties.iter())
            .map(|property| plain_name(&property.name))
            .collect();
        let cells = (properties.iter().enumerate())
            .map(|(property, label)| {
                (alternatives.iter().enumerate())
                    .map(|(option, name)| grid_cell(saved, option, property, name, label))
                    .collect()
            })
            .collect();
        let ranked = saved.ranking();
        Self {
            saved: plan.properties.iter().map(|p| p.weight).collect(),
            standing: plain_name(&standing(saved, &ranked)),
            is_tied: matches!(ranked.as_slice(), [first, second, ..] if is_tie(first, second)),
            ranked,
            reasons: (verdict_reasons(saved).iter())
                .map(|reason| (reason.alternative, plain_text(&reason.text)))
                .collect(),
            support: (0..alternatives.len())
                .map(|option| {
                    let support = option_support(saved, option);
                    support.map_or_else(|| "-".to_string(), |score| format!("{score:.1}/10"))
                })
                .collect(),
            alternatives,
            properties,
            cells,
            tried: saved.clone(),
        }
    }

    /// Whether the importance is not the saved one.
    fn is_changed(&self) -> bool {
        let tried = self.tried.plan.properties.iter().map(|p| p.weight);
        !tried.eq(self.saved.iter().copied())
    }

    /// Put the saved importance back.
    fn reset(&mut self) {
        for (property, saved) in self.tried.plan.properties.iter_mut().zip(&self.saved) {
            property.weight = *saved;
        }
        self.rank();
    }

    /// Rank by the importance being tried.
    fn rank(&mut self) {
        self.ranked = self.tried.ranking();
        self.standing = plain_name(&standing(&self.tried, &self.ranked));
    }
}

/// The cell of an alternative and a property, if the file has it.
fn cell_of(comparison: &Comparison, option: usize, property: usize) -> Option<&Cell> {
    comparison.cells.get(option)?.get(property)
}

/// What the grid shows for alternative `name` and property `label`.
fn grid_cell(
    comparison: &Comparison,
    option: usize,
    property: usize,
    name: &str,
    label: &str,
) -> GridCell {
    let cell = cell_of(comparison, option, property);
    let Some((cell, shown)) = cell.and_then(|cell| Some((cell, cell.shown()?))) else {
        return GridCell {
            text: NOT_FOUND.to_string(),
            empty: true,
            name: format!("{name}, {label}: {NOT_FOUND}"),
            ..GridCell::default()
        };
    };
    let value = plain_name(&shown.value);
    let score = cell_support(comparison, option, property).map(|support| support.score);
    let support = score.map_or_else(String::new, |score| format!("Source support {score}/10"));
    let supporting = match (cell.state == CellState::Single, score) {
        (true, Some(score)) => format!("{ONE_SOURCE}, support {score}/10"),
        (true, None) => ONE_SOURCE.to_string(),
        (false, _) => support.clone(),
    };
    let differ = cell.state == CellState::Conflict;
    let said = [differ.then_some(PAGES_DIFFER), Some(support.as_str())];
    let said = said.into_iter().flatten().filter(|text| !text.is_empty());
    let mut full = format!("{name}, {label}: {value}");
    for text in said {
        full = format!("{full}. {text}");
    }
    GridCell {
        text: if differ {
            format!("! {value}")
        } else {
            value.clone()
        },
        supporting,
        empty: false,
        name: full,
        tooltip: if differ {
            format!("{value}. {PAGES_DIFFER}.")
        } else {
            value
        },
    }
}

/// Draw the tab.
///
/// # Arguments
///
/// * `ui` - the scrolling body's ui.
/// * `palette` - the colours.
/// * `saved` - the comparison as it was read.
/// * `draft` - the importance being tried and the chosen cell.
/// * `room` - the height of the part of the body that is in view, in points.
/// * `opened` - the day of the open report; `None` when another file is open.
/// * `place` - an id of the open item, which its grid keeps its place under.
///
/// # Returns
///
/// What the tab asked for this frame, if anything.
pub fn comparison_tab(
    ui: &mut egui::Ui,
    palette: &Palette,
    saved: &Reading<Option<Box<SavedComparison>>>,
    draft: &mut ComparisonDraft,
    room: f32,
    opened: Option<&str>,
    place: Id,
) -> Option<TabAction> {
    let saved = match saved {
        Reading::Ready(Some(saved)) => saved,
        Reading::Ready(None) => {
            material_hint(ui, palette, NO_COMPARISON);
            ui.add_space(space::SM);
            return show_report_button(ui, palette);
        }
        Reading::NotAsked | Reading::Waiting => {
            material_hint(ui, palette, READING_COMPARISON);
            linear_progress(ui, palette, None);
            return None;
        }
        Reading::Failed(why) => {
            let why = plain_text(why);
            return error_banner(ui, palette, &why, |ui| show_report_button(ui, palette)).inner;
        }
    };
    let ComparisonDraft { shown, chosen } = draft;
    let shown = shown.get_or_insert_with(|| Shown::new(&saved.comparison));
    let day = plain_text(&saved.day);
    let other_day = (opened != Some(saved.day.as_str())).then_some(day.as_str());
    if let Some(day) = other_day {
        let mut note = format!("This is the comparison of {day}.");
        if let Some(opened) = opened {
            note = format!("{note} There is none of {opened}, the day of the open report.");
        }
        paragraph(ui, palette, &note);
        ui.add_space(space::SM);
    }
    let text = RichText::new(&shown.standing).size(text_size::LARGE);
    ui.add(egui::Label::new(text.color(rgb(palette.m3.on_surface))).wrap());
    let is_low = room < LOW_VIEW;
    if !is_low {
        reasons(ui, palette, shown, other_day);
    }
    ui.add_space(space::MD);
    let width = ui.available_width();
    if width >= RANKING_WIDTH + space::XL + IMPORTANCE_WIDTH {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = space::XL;
            let left = width - space::XL - IMPORTANCE_WIDTH;
            column_of(ui, left, |ui| ranking(ui, palette, shown));
            column_of(ui, IMPORTANCE_WIDTH, |ui| importance(ui, palette, shown));
        });
    } else {
        ranking(ui, palette, shown);
        ui.add_space(space::MD);
        importance(ui, palette, shown);
    }
    if is_low {
        reasons(ui, palette, shown, other_day);
    }
    ui.add_space(space::LG);
    // Never taller than the view, or the headings would scroll out of it.
    let height = (room * 0.75).max(GRID_MIN_HEIGHT).min(room);
    let id = place.with(("grid", &saved.day));
    let width = ui.available_width();
    let mut action = None;
    if width >= 2.0f32.mul_add(COLUMN_WIDTH, NAMES_WIDTH) + space::LG + DETAIL_WIDTH {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = space::LG;
            let left = width - space::LG - DETAIL_WIDTH;
            column_of(ui, left, |ui| grid(ui, palette, shown, chosen, height, id));
            action = column_of(ui, DETAIL_WIDTH, |ui| {
                detail(ui, palette, &saved.comparison, shown, *chosen)
            });
        });
    } else {
        let before = *chosen;
        grid(ui, palette, shown, chosen, height, id);
        ui.add_space(space::MD);
        if *chosen != before {
            // The pages are below, out of view.
            let top = egui::Rect::from_min_size(ui.cursor().min, Vec2::new(width, room));
            ui.scroll_to_rect(top, Some(Align::Min));
        }
        action = detail(ui, palette, &saved.comparison, shown, *chosen);
    }
    action
}

/// Draw `add` in a column of `width`.
fn column_of<R>(ui: &mut egui::Ui, width: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let layout = Layout::top_down(Align::Min);
    let column = ui.allocate_ui_with_layout(Vec2::new(width, 0.0), layout, |ui| {
        ui.spacing_mut().item_spacing.x = space::SM;
        ui.set_width(width);
        add(ui)
    });
    column.inner
}

/// A wrapped paragraph in the colour of the body text.
fn paragraph(ui: &mut egui::Ui, palette: &Palette, text: &str) {
    let text = RichText::new(text).size(text_size::BODY);
    ui.add(egui::Label::new(text.color(rgb(palette.m3.on_surface))).wrap());
}

/// A small title.
fn title(ui: &mut egui::Ui, palette: &Palette, text: &str) {
    let text = RichText::new(text).size(text_size::BODY).strong();
    ui.add(egui::Label::new(text.color(rgb(palette.m3.on_surface))).wrap());
}

/// Why the ranking is as it is. `other_day` is the day of the comparison when it is
/// not that of the open report.
fn reasons(ui: &mut egui::Ui, palette: &Palette, shown: &Shown, other_day: Option<&str>) {
    if shown.reasons.is_empty() {
        return;
    }
    ui.add_space(space::SM);
    let label = if shown.is_changed() {
        REASONS_FOR_SAVED
    } else {
        REASONS_LABEL
    };
    title(ui, palette, label);
    // Below the name of one winner a reason is about that one.
    let named = shown.is_tied || shown.is_changed();
    for (alternative, reason) in &shown.reasons {
        let text = match shown.alternatives.get(*alternative) {
            Some(name) if named => format!("- {name}: {reason}"),
            _ => format!("- {reason}"),
        };
        paragraph(ui, palette, &text);
    }
    let report = other_day.map_or_else(String::new, |day| format!(" of {day}"));
    let hint = format!("[1] is source 1 in the report{report}.");
    material_hint(ui, palette, &hint);
}

/// The ranking.
fn ranking(ui: &mut egui::Ui, palette: &Palette, shown: &Shown) {
    let widths = column_widths(&RANKING, ui.available_width());
    let between = std::mem::take(&mut ui.spacing_mut().item_spacing.y);
    table_header(ui, palette, &RANKING, &widths, None);
    // Long names often begin alike, so one line would not tell them apart.
    let room = widths.get(NAMES_COLUMN).copied().unwrap_or_default();
    let font = egui::FontId::proportional(text_size::BODY);
    let ink = rgb(palette.m3.on_surface);
    let is_long = ui.fonts_mut(|fonts| {
        shown.alternatives.iter().any(|name| {
            let galley = fonts.layout_no_wrap(name.clone(), font.clone(), ink);
            galley.size().x > room
        })
    });
    for (at, ranked) in shown.ranked.iter().enumerate() {
        let text = |list: &[String]| list.get(ranked.alternative).cloned().unwrap_or_default();
        let mut coverage = ranked.coverage_text();
        if !ranked.eligible {
            coverage.push_str(", too little");
        }
        let cells = [
            rank_text(&shown.ranked, at),
            text(&shown.alternatives),
            ranked.score_text(),
            coverage,
            text(&shown.support),
        ];
        let draw = |ui: &mut egui::Ui, column: usize| {
            let (Some(text), Some(heading)) = (cells.get(column), RANKING.get(column)) else {
                return;
            };
            // Heard without the headings, a number alone says nothing.
            let name = format!("{}: {text}", heading.label);
            let font = egui::FontId::proportional(text_size::BODY);
            let mut job = LayoutJob::simple(text.clone(), font, ink, ui.available_width());
            job.wrap.max_rows = 2;
            let response = ui.add(if is_long && column == NAMES_COLUMN {
                egui::Label::new(job).wrap()
            } else {
                egui::Label::new(job).truncate()
            });
            response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &name));
        };
        if is_long {
            table_row(ui, palette, &widths, false, draw);
        } else {
            dense_table_row(ui, palette, &widths, false, draw);
        }
    }
    ui.spacing_mut().item_spacing.y = between;
    ui.add_space(space::SM);
    material_hint(ui, palette, RANKING_HINT);
}

/// The stars of each property, and the way back to the saved ones.
fn importance(ui: &mut egui::Ui, palette: &Palette, shown: &mut Shown) {
    title(ui, palette, IMPORTANCE_LABEL);
    let mut changed = false;
    let stars = rating::STAR_WIDTH * f32::from(MOST);
    for (at, name) in shown.properties.iter().enumerate() {
        let Some(property) = shown.tried.plan.properties.get_mut(at) else {
            break;
        };
        let layout = Layout::left_to_right(Align::Center);
        let label = (ui.available_width() - stars - space::MD).max(0.0);
        // Names often begin alike, so a long one gets a second line.
        let font = egui::FontId::proportional(text_size::BODY);
        let ink = rgb(palette.m3.on_surface);
        let mut job = LayoutJob::simple(name.clone(), font, ink, label);
        job.wrap.max_rows = 2;
        let text = ui.fonts_mut(|fonts| fonts.layout_job(job));
        let height = rating::HEIGHT.max(text.size().y + space::XS);
        let size = Vec2::new(ui.available_width(), height);
        ui.allocate_ui_with_layout(size, layout, |ui| {
            let row = Vec2::new(label, height);
            ui.allocate_ui_with_layout(row, layout, |ui| {
                ui.set_width(label);
                ui.add(egui::Label::new(text));
            });
            let id = Id::unique(("codemason_research_view_importance", at));
            let label = format!("{IMPORTANCE_LABEL}: {name}");
            let response = rating::rating(ui, palette, id, &label, MOST, &mut property.weight);
            keyboard_owner::register(ui.ctx(), id);
            changed |= response.changed();
            if response.gained_focus() {
                response.scroll_to_me(None);
            }
        });
    }
    if changed {
        shown.rank();
    }
    if shown.is_changed() {
        ui.add_space(space::XS);
        material_hint(ui, palette, NOT_SAVED);
        if focusable_small_button(ui, palette, RESET_LABEL, None).clicked() {
            shown.reset();
        }
    }
}

/// The grid of what was found. It keeps its place under `id`.
fn grid(
    ui: &mut egui::Ui,
    palette: &Palette,
    shown: &Shown,
    chosen: &mut Option<Place>,
    height: f32,
    id: Id,
) {
    let cells = |(property, option): Place| {
        let cell = shown.cells.get(property).and_then(|row| row.get(option));
        cell.cloned().unwrap_or_default()
    };
    let (columns, rows) = (&shown.alternatives, &shown.properties);
    let reached = choice_grid(ui, palette, id, columns, rows, height, chosen, cells);
    if let Some(cell) = reached {
        keyboard_owner::register(ui.ctx(), cell.id);
    }
}

/// Every value of the chosen cell, with its quote and its page.
fn detail(
    ui: &mut egui::Ui,
    palette: &Palette,
    comparison: &Comparison,
    shown: &Shown,
    chosen: Option<Place>,
) -> Option<TabAction> {
    let Some((property, option)) = chosen else {
        material_hint(ui, palette, CHOOSE_A_CELL);
        return None;
    };
    let name = |names: &[String], at: usize| names.get(at).cloned().unwrap_or_default();
    let heading = format!(
        "{}: {}",
        name(&shown.alternatives, option),
        name(&shown.properties, property)
    );
    title(ui, palette, &heading);
    let values = cell_of(comparison, option, property)
        .filter(|cell| cell.shown().is_some())
        .map(|cell| (cell.state, cell.values.as_slice()));
    let Some((state, values)) = values else {
        paragraph(ui, palette, NOT_FOUND);
        material_hint(ui, palette, "No page that was read gives this value.");
        return None;
    };
    if state == CellState::Conflict {
        paragraph(ui, palette, &format!("! {PAGES_DIFFER}."));
    }
    if let Some(support) = cell_support(comparison, option, property) {
        material_hint(ui, palette, &support_text(&support));
    }
    let mut action = None;
    for found in values {
        ui.add_space(space::SM);
        if evidence(ui, palette, found) {
            action = Some(TabAction::OpenLink(found.url.clone()));
        }
    }
    action
}

/// One value, its quote and its page.
///
/// # Returns
///
/// Whether the page was chosen.
fn evidence(ui: &mut egui::Ui, palette: &Palette, found: &Evidence) -> bool {
    title(ui, palette, &plain_name(&found.value));
    paragraph(ui, palette, &format!("\"{}\"", plain_text(&found.quote)));
    let (page, site) = (plain_name(&found.title), plain_text(&found.site));
    let mut label = match (page.is_empty(), site.is_empty()) {
        (false, false) => format!("{page} - {site}"),
        (false, true) => page,
        (true, false) => site,
        (true, true) => plain_text(&found.url),
    };
    if let Some(day) = &found.published {
        label = format!("{label}, {}", plain_text(day));
    }
    let text = RichText::new(label).size(text_size::BODY);
    let link = ui.add(egui::Link::new(text.color(rgb(palette.m3.primary))));
    paint_focus_ring(ui, &link, CornerRadius::same(radius::XS), palette);
    if link.gained_focus() {
        link.scroll_to_me(None);
    }
    link.clicked()
}
