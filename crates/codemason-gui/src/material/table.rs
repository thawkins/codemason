//! A Material data table: a heading row, then rows of one height whose cells
//! line up under the headings.
//!
//! Material 3 has no table component of its own, so this follows its list and
//! state-layer rules: headings are `on_surface_variant` label text, a sortable
//! heading is a button that carries an arrow for the sorted direction and
//! turns `on_surface`, a row shows the `on_surface` state layer while hovered
//! and the `secondary_container` fill while selected, and rows are divided by
//! `outline_variant` lines.
//!
//! Column widths are proportional ([`TableColumn::share`]) with a floor each
//! ([`TableColumn::min_width`]), worked out once a frame by [`column_widths`]
//! from the width the table has, so a narrow window narrows every column
//! rather than pushing the last ones out of the dialog. Only a window too
//! narrow for every column's floor is left wider than the table's room, and
//! the caller scrolls it sideways.
//!
//! [`table_header`] draws the heading row, [`table_rows`] the rows in a
//! vertical scroll area that lays out only those in view and one on either side,
//! and [`table_row`] one row (for a caller that scrolls the rows itself).
//! [`follow_focus`] scrolls to a row's control when the keyboard moves to it.
//!
//! Dependencies: `egui`, and this crate's palette, icons and metrics.

use egui::{CornerRadius, Rect, Response, Role, Sense, Stroke, Vec2, WidgetInfo};

use super::{icon_galley, label_font, paint_state_layer, text_galley};
use crate::icons::Icon;
use crate::metrics::text_size;
use crate::palette::{Palette, rgb};

/// Height of the heading row, in points.
pub const HEADER_HEIGHT: f32 = 40.0;

/// Height of a row, in points: a Material button's 40 points with room above
/// and below it, so a row's actions sit inside the row.
pub const ROW_HEIGHT: f32 = 48.0;

/// Height of a dense row, in points: one line of small text with a dense chip's
/// 20 points inside it, for a table with many rows where no row may grow past
/// its one line.
pub const DENSE_ROW_HEIGHT: f32 = 22.0;

/// Height of a noted row's cells, in points; its note takes the rest of
/// [`ROW_HEIGHT`] (see [`noted_table_row`]).
const NOTED_CELL_HEIGHT: f32 = 27.0;

/// Gap between two columns, in points.
pub const COLUMN_GAP: f32 = 8.0;

/// Accessible name prefix of a sortable heading: `Sort by Name`.
pub const SORT_BY_LABEL: &str = "Sort by";

/// Size of a sorted heading's direction arrow, in points.
const ARROW_SIZE: f32 = 16.0;

/// One column of a table.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TableColumn<'a> {
    /// The heading; empty for a column with no heading (a row's actions).
    pub label: &'a str,
    /// The column's share of the width left after every column's floor.
    pub share: f32,
    /// The narrowest the column gets, in points.
    pub min_width: f32,
    /// Whether a click on the heading sorts by this column.
    pub sortable: bool,
}

/// The column a table is sorted by, and in which direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableSort {
    /// The sorted column's index.
    pub column: usize,
    /// Whether it runs A to Z (oldest first for a date).
    pub ascending: bool,
}

/// The width of each column when the table has `available` points.
///
/// Every column gets its floor; what is left after the floors and the gaps is
/// shared out by [`TableColumn::share`]. When `available` cannot hold the
/// floors, each column keeps its floor and the table is wider than
/// `available`.
///
/// # Arguments
///
/// * `columns` - the table's columns.
/// * `available` - the width the table has, in points.
///
/// # Returns
///
/// One width per column, in the columns' order.
#[must_use]
pub fn column_widths(columns: &[TableColumn<'_>], available: f32) -> Vec<f32> {
    let gaps = COLUMN_GAP * columns.len().saturating_sub(1) as f32;
    let floors: f32 = columns.iter().map(|column| column.min_width).sum();
    let shares: f32 = columns.iter().map(|column| column.share).sum();
    let spare = (available - gaps - floors).max(0.0);
    columns
        .iter()
        .map(|column| {
            let extra = if shares > 0.0 {
                spare * column.share / shares
            } else {
                0.0
            };
            column.min_width + extra
        })
        .collect()
}

/// The width a table with columns `widths` takes: the columns and the gaps
/// between them.
///
/// # Arguments
///
/// * `widths` - the columns' widths, from [`column_widths`].
#[must_use]
pub fn table_width(widths: &[f32]) -> f32 {
    let gaps = COLUMN_GAP * widths.len().saturating_sub(1) as f32;
    widths.iter().sum::<f32>() + gaps
}

/// Draw the heading row.
///
/// A sortable heading is a button named `Sort by <label>`; the sorted one is
/// drawn in `on_surface` with an arrow for its direction.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `columns` - the table's columns.
/// * `widths` - the columns' widths, from [`column_widths`].
/// * `sort` - the column the rows are sorted by, if any.
///
/// # Returns
///
/// The index of the sortable heading clicked this frame, if any.
pub fn table_header(
    ui: &mut egui::Ui,
    palette: &Palette,
    columns: &[TableColumn<'_>],
    widths: &[f32],
    sort: Option<TableSort>,
) -> Option<usize> {
    let m3 = &palette.m3;
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(table_width(widths), HEADER_HEIGHT),
        Sense::hover(),
    );
    let font = label_font(ui.ctx(), text_size::SMALL);
    let mut clicked = None;
    let mut x = rect.left();
    for (index, (column, width)) in columns.iter().zip(widths).enumerate() {
        let cell = Rect::from_min_size(egui::pos2(x, rect.top()), Vec2::new(*width, HEADER_HEIGHT));
        x += width + COLUMN_GAP;
        if column.label.is_empty() {
            continue;
        }
        let sorted = sort.filter(|sort| sort.column == index);
        let colour = if sorted.is_some() {
            rgb(m3.on_surface)
        } else {
            rgb(m3.on_surface_variant)
        };
        if column.sortable {
            let response = ui.interact(
                cell,
                ui.scope_id().with(("table_heading", index)),
                Sense::click(),
            );
            let name = format!("{SORT_BY_LABEL} {}", column.label);
            response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &name));
            paint_state_layer(ui, &response, CornerRadius::ZERO, rgb(m3.on_surface));
            if response.clicked() {
                clicked = Some(index);
            }
        }
        let text = text_galley(ui, column.label, font.clone(), colour);
        let arrow = sorted.map(|sort| {
            let icon = if sort.ascending {
                Icon::ArrowUpward
            } else {
                Icon::ArrowDownward
            };
            icon_galley(ui, icon, ARROW_SIZE, colour)
        });
        let painter = ui.painter_at(cell);
        let text_y = cell.center().y - text.size().y / 2.0;
        let text_width = text.size().x;
        painter.galley(egui::pos2(cell.left(), text_y), text, colour);
        if let Some(arrow) = arrow {
            let arrow_x = cell.left() + text_width + 4.0;
            let arrow_y = cell.center().y - arrow.size().y / 2.0;
            painter.galley(egui::pos2(arrow_x, arrow_y), arrow, colour);
        }
    }
    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        Stroke::new(1.0, rgb(m3.outline_variant)),
    );
    clicked
}

/// Draw one row: its state layer, its divider and its cells.
///
/// Each cell is a left-to-right ui exactly its column's width and the row's
/// height, with its content centred vertically; a cell's content is cut at
/// its edge rather than widening the column.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `widths` - the columns' widths, from [`column_widths`].
/// * `selected` - whether the row is selected.
/// * `cell` - draws cell `column` into the ui it is given.
///
/// # Returns
///
/// The row's response, hovered while the pointer is over it.
pub fn table_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    widths: &[f32],
    selected: bool,
    cell: impl FnMut(&mut egui::Ui, usize),
) -> Response {
    row_with_height(ui, palette, widths, ROW_HEIGHT, selected, None, cell)
}

/// Draw one row with a line of small text under its cells, from the second column
/// to the row's end.
///
/// The row is as tall as [`table_row`]'s, so both can stand in one table. The
/// first column is for the row's checkbox and keeps the whole height; the cells
/// of the others get one line of text. A note that is too long is cut, with the
/// whole of it on hover.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `widths` - the columns' widths, from [`column_widths`].
/// * `selected` - whether the row is selected.
/// * `note` - the line under the cells.
/// * `cell` - draws cell `column` into the ui it is given.
///
/// # Returns
///
/// The row's response, hovered while the pointer is over it.
pub fn noted_table_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    widths: &[f32],
    selected: bool,
    note: &str,
    cell: impl FnMut(&mut egui::Ui, usize),
) -> Response {
    row_with_height(ui, palette, widths, ROW_HEIGHT, selected, Some(note), cell)
}

/// Draw one dense row: [`table_row`] at [`DENSE_ROW_HEIGHT`].
///
/// The row is one line of text: a cell's content is cut at its edge rather
/// than growing the row, so a long cell never makes the table taller.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `palette` - the colours.
/// * `widths` - the columns' widths, from [`column_widths`].
/// * `selected` - whether the row is selected.
/// * `cell` - draws cell `column` into the ui it is given.
///
/// # Returns
///
/// The row's response, hovered while the pointer is over it.
pub fn dense_table_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    widths: &[f32],
    selected: bool,
    cell: impl FnMut(&mut egui::Ui, usize),
) -> Response {
    ROWS_LAID_OUT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    row_with_height(ui, palette, widths, DENSE_ROW_HEIGHT, selected, None, cell)
}

/// Draw one row `height` points tall: its state layer, its divider, its cells
/// and the note under them.
#[allow(clippy::too_many_arguments)]
fn row_with_height(
    ui: &mut egui::Ui,
    palette: &Palette,
    widths: &[f32],
    height: f32,
    selected: bool,
    note: Option<&str>,
    mut cell: impl FnMut(&mut egui::Ui, usize),
) -> Response {
    let m3 = &palette.m3;
    let size = Vec2::new(table_width(widths), height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    if selected {
        ui.painter()
            .rect_filled(rect, CornerRadius::ZERO, rgb(m3.secondary_container));
    }
    // The layer follows the pointer over the whole row, its buttons included:
    // `hovered` would turn off over a cell's own button.
    if response.contains_pointer() && ui.is_enabled() {
        ui.painter().rect_filled(
            rect,
            CornerRadius::ZERO,
            rgb(m3.on_surface).gamma_multiply(super::HOVER_OPACITY),
        );
    }
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, rgb(m3.outline_variant)),
    );
    let mut x = rect.left();
    for (index, width) in widths.iter().enumerate() {
        let height = if note.is_some() && index > 0 {
            NOTED_CELL_HEIGHT
        } else {
            height
        };
        let cell_rect = Rect::from_min_size(egui::pos2(x, rect.top()), Vec2::new(*width, height));
        x += width + COLUMN_GAP;
        let mut cell_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(cell_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        cell_ui.set_clip_rect(cell_rect.intersect(ui.clip_rect()));
        cell(&mut cell_ui, index);
    }
    if let Some(note) = note {
        let left = rect.left() + widths.first().map_or(0.0, |width| width + COLUMN_GAP);
        let top = rect.top() + NOTED_CELL_HEIGHT;
        let place = Rect::from_min_max(egui::pos2(left, top), rect.max);
        let mut note_ui = ui.new_child(egui::UiBuilder::new().max_rect(place));
        let text = egui::RichText::new(note)
            .size(text_size::SMALL)
            .color(rgb(m3.on_surface_variant));
        note_ui.add(egui::Label::new(text).truncate());
    }
    response
}

/// How many table rows have been laid out in this process, for tests that
/// check a long table lays out only the rows in view (R-27, R-56).
static ROWS_LAID_OUT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The number of table rows laid out so far (see [`ROWS_LAID_OUT`]).
#[doc(hidden)]
#[must_use]
pub fn rows_laid_out() -> usize {
    ROWS_LAID_OUT.load(std::sync::atomic::Ordering::Relaxed)
}

/// Scroll to `control`, which is in the cell drawn by `ui`, when the keyboard
/// moves to it: egui does not do that itself. With the rows of [`table_rows`], Tab
/// and Shift+Tab then go through all of them.
///
/// # Arguments
///
/// * `ui` - the cell's ui.
/// * `control` - the control's response.
pub fn follow_focus(ui: &egui::Ui, control: &Response) {
    if control.gained_focus() {
        // The whole height of the row, and at once: the next press of Tab must find
        // the next row laid out.
        let rect = Rect::from_x_y_ranges(control.rect.x_range(), ui.max_rect().y_range());
        ui.scroll_to_rect_animation(rect, None, egui::style::ScrollAnimation::none());
    }
}

/// Draw `count` rows in a vertical scroll area at most `max_height` points
/// tall, laying out only the rows in view and one above and below them, which the
/// keyboard can go to ([`follow_focus`]).
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `id_salt` - the scroll area's id salt, unique in the ui.
/// * `max_height` - the tallest the rows' area grows, in points.
/// * `count` - how many rows the table has.
/// * `row` - draws row `index` (with [`table_row`]).
pub fn table_rows(
    ui: &mut egui::Ui,
    id_salt: &str,
    max_height: f32,
    count: usize,
    mut row: impl FnMut(&mut egui::Ui, usize),
) {
    ui.scope(|ui| {
        // The rows abut: the divider is each row's own bottom line. Set before
        // the scroll area, which reads the spacing to place the rows in view.
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical()
            .id_salt(id_salt)
            .max_height(max_height)
            .show_viewport(ui, |ui, viewport| {
                ui.set_height(ROW_HEIGHT * count as f32);
                // `show_rows` lays none out above the view, so Shift+Tab would stop.
                let end = ((viewport.max.y / ROW_HEIGHT).ceil() as usize + 1).min(count);
                let in_view = (viewport.height() / ROW_HEIGHT).ceil() as usize + 1;
                let start = (viewport.min.y / ROW_HEIGHT).floor() as usize;
                let start = start.min(end.saturating_sub(in_view)).saturating_sub(1);
                let mut rect = ui.max_rect();
                rect.min.y = ROW_HEIGHT.mul_add(start as f32, rect.min.y);
                ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                    // A row keeps its ids, and so the focus, while the rows scroll.
                    ui.skip_ahead_auto_ids(start);
                    for index in start..end {
                        ROWS_LAID_OUT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        ui.push_id(index, |ui| row(ui, index));
                    }
                });
            });
    });
}
