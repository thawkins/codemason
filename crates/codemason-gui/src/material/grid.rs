//! A grid of cells to choose from, whose row names and column headings stay in
//! view while the cells scroll in both directions.
//!
//! Material Design 3 has no grid of this kind, so it takes the look of
//! [`super::table`]: `on_surface_variant` headings, `outline_variant` lines, and
//! the `secondary_container` fill for the chosen cell. The whole grid is one `Tab`
//! stop. The arrows move between its cells, `Home` and `End` go to the ends of a
//! row, and `Enter` or `Space` chooses, as a click does.
//!
//! Dependencies: `egui`, and this crate's palette and metrics.

use egui::accesskit::Action;
use egui::text::LayoutJob;
use egui::{CornerRadius, EventFilter, Id, Key, Modifiers, Pos2, Rect, Response, Role, Sense};
use egui::{Stroke, Vec2, WidgetInfo};

use super::{elided_galley, label_font, paint_focus_ring, paint_state_layer};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};

/// The height of the row of headings, in points.
pub const HEADER_HEIGHT: f32 = 44.0;

/// The height of a row, in points: two lines of text.
pub const ROW_HEIGHT: f32 = 48.0;

/// The narrowest that a column of cells is, in points.
pub const COLUMN_WIDTH: f32 = 148.0;

/// The widest that a column of cells gets where there is room, in points.
const COLUMN_MOST: f32 = 240.0;

/// The widest that the column of row names gets, in points.
pub const NAMES_WIDTH: f32 = 180.0;

/// The most of the grid's width that the row names take.
const NAMES_SHARE: f32 = 0.35;

/// Room at the foot and the right of the cells, which the scroll bars cover.
const BAR_ROOM: f32 = 12.0;

/// A cell, by its row and column.
pub type Place = (usize, usize);

/// What a cell shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GridCell {
    /// Its text, cut to the cell.
    pub text: String,
    /// A smaller second line, or nothing.
    pub supporting: String,
    /// There is nothing in it: its text is drawn quieter.
    pub empty: bool,
    /// Its accessible name, which says all that the cell shows.
    pub name: String,
    /// What its tooltip says; empty for none.
    pub tooltip: String,
}

/// Draw a grid of `rows` by `columns`.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the grid takes its available width.
/// * `palette` - the colours.
/// * `id` - the grid's id, unique among those drawn at once.
/// * `columns` - the headings.
/// * `rows` - the row names.
/// * `max_height` - the tallest the grid gets, in points.
/// * `chosen` - the chosen cell; a click, `Enter` or `Space` sets it.
/// * `cell` - what the cell at a row and column shows.
///
/// # Returns
///
/// The response of the cell that `Tab` reaches, which takes the grid's keys while it
/// has the focus; `None` without any cell.
#[allow(clippy::too_many_arguments)] // as `rating`, and the names and cells
pub fn choice_grid(
    ui: &mut egui::Ui,
    palette: &Palette,
    id: Id,
    columns: &[String],
    rows: &[String],
    max_height: f32,
    chosen: &mut Option<Place>,
    cell: impl Fn(Place) -> GridCell,
) -> Option<Response> {
    if columns.is_empty() || rows.is_empty() {
        return None;
    }
    let available = ui.available_width();
    let names_width = NAMES_WIDTH.min(available * NAMES_SHARE);
    let count = columns.len() as f32;
    let column_width = ((available - names_width - BAR_ROOM) / count).floor();
    let column_width = column_width.clamp(COLUMN_WIDTH, COLUMN_MOST);
    let content = Vec2::new(column_width * count, ROW_HEIGHT * rows.len() as f32);
    let width = available.min(names_width + content.x + BAR_ROOM);
    let height = (HEADER_HEIGHT + content.y + BAR_ROOM).min(max_height);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let corner = rect.min + Vec2::new(names_width, HEADER_HEIGHT);
    let body = Rect::from_min_max(corner, rect.max);

    let mut wanted = None;
    let (active, moved) = active_cell(ui, id, (rows.len(), columns.len()), *chosen);
    let mut body_ui = ui.new_child(egui::UiBuilder::new().max_rect(body));
    let mut area = egui::ScrollArea::both()
        .id_salt(id)
        .auto_shrink([false, false]);
    // Where the last frame asked the cells to scroll to.
    let goal = id.with("goal");
    if let Some(offset) = ui.data_mut(|d| d.remove_temp::<Vec2>(goal)) {
        area = area.scroll_offset(offset);
    }
    let output = area.show(&mut body_ui, |ui| {
        let room = content + Vec2::splat(BAR_ROOM);
        let (area, _) = ui.allocate_exact_size(room, Sense::hover());
        let mut reached = None;
        for row in 0..rows.len() {
            for column in 0..columns.len() {
                let place = (row, column);
                let rect = Rect::from_min_size(
                    area.min + Vec2::new(column_width * column as f32, ROW_HEIGHT * row as f32),
                    Vec2::new(column_width, ROW_HEIGHT),
                );
                let is_active = place == active;
                let on = *chosen == Some(place);
                let shown = cell(place);
                // Taken before egui sees it, see `bring_into_view`.
                ui.input_mut(|input| {
                    input.consume_accesskit_action_requests(id.with(place), |request| {
                        let asks = request.action == Action::ScrollIntoView;
                        if asks {
                            wanted = Some(place);
                        }
                        asks
                    });
                });
                let response = draw_cell(ui, palette, rect, id.with(place), is_active, on, &shown);
                if response.clicked() {
                    *chosen = Some(place);
                    ui.data_mut(|d| d.insert_temp(id, place));
                    response.request_focus();
                }
                if is_active && (moved || response.gained_focus()) {
                    wanted = Some(place);
                }
                if is_active {
                    reached = Some(response);
                }
            }
        }
        reached
    });
    let scrolled = output.state.clamped_offset();
    draw_names(
        ui,
        palette,
        rect,
        body,
        scrolled,
        column_width,
        columns,
        rows,
    );
    if let Some((row, column)) = wanted {
        let at = Pos2::new(column_width * column as f32, ROW_HEIGHT * row as f32);
        let cell = Rect::from_min_size(at, Vec2::new(column_width, ROW_HEIGHT));
        let offset = bring_into_view(scrolled, output.inner_rect.size(), cell);
        ui.data_mut(|d| d.insert_temp(goal, offset));
        // Where the grid is in a scroll area itself, it comes into view with its cell.
        ui.scroll_to_rect(rect, None);
        ui.ctx().request_repaint();
    }
    output.inner
}

/// How far to scroll a view of this `size`, now at `offset`, to have all of `cell` in
/// it, with no more movement than that takes.
///
/// egui's own `scroll_to_rect` measures with the part of the area that is on screen,
/// and scrolls to the wrong place when a scroll area around the grid hides it all.
fn bring_into_view(offset: Vec2, size: Vec2, cell: Rect) -> Vec2 {
    let axis = |offset: f32, size: f32, start: f32, end: f32| offset.max(end - size).min(start);
    Vec2::new(
        axis(offset.x, size.x, cell.left(), cell.right()),
        axis(offset.y, size.y, cell.top(), cell.bottom()),
    )
}

/// The cell that `Tab` reaches, and whether a key moved there in this frame.
fn active_cell(
    ui: &egui::Ui,
    id: Id,
    (rows, columns): (usize, usize),
    chosen: Option<Place>,
) -> (Place, bool) {
    let (last_row, last_column) = (rows.saturating_sub(1), columns.saturating_sub(1));
    // A screen reader can focus a cell that `Tab` does not reach.
    let asked = ui.input(|input| {
        let mut places = (0..rows).flat_map(|row| (0..columns).map(move |column| (row, column)));
        places.find(|place| input.has_accesskit_action_request(id.with(*place), Action::Focus))
    });
    if let Some(asked) = asked {
        ui.data_mut(|d| d.insert_temp(id, asked));
        ui.memory_mut(|m| m.request_focus(id.with(asked)));
    }
    let at = ui.data(|d| d.get_temp::<Place>(id)).or(chosen);
    let (row, column) = at.unwrap_or_default();
    let (row, column) = (row.min(last_row), column.min(last_column));
    let focus = id.with((row, column));
    if !ui.memory(|m| m.has_focus(focus)) {
        return ((row, column), false);
    }
    // Without the lock egui moves the focus off to another widget.
    let filter = EventFilter {
        horizontal_arrows: true,
        vertical_arrows: true,
        ..EventFilter::default()
    };
    ui.memory_mut(|m| m.set_focus_lock_filter(focus, filter));
    let to = ui.input_mut(|input| {
        let mut pressed = |key| input.consume_key(Modifiers::NONE, key);
        let (mut row, mut column) = (row, column);
        if pressed(Key::ArrowDown) {
            row = (row + 1).min(last_row);
        }
        if pressed(Key::ArrowUp) {
            row = row.saturating_sub(1);
        }
        if pressed(Key::ArrowRight) {
            column = (column + 1).min(last_column);
        }
        if pressed(Key::ArrowLeft) {
            column = column.saturating_sub(1);
        }
        if pressed(Key::Home) {
            column = 0;
        }
        if pressed(Key::End) {
            column = last_column;
        }
        (row, column)
    });
    let moved = to != (row, column);
    if moved {
        ui.data_mut(|d| d.insert_temp(id, to));
        ui.memory_mut(|m| {
            m.request_focus(id.with(to));
            m.set_focus_lock_filter(id.with(to), filter);
        });
        ui.ctx().request_repaint();
    }
    (to, moved || asked.is_some())
}

/// Draw one cell in `rect`. Only the active one is a `Tab` stop.
fn draw_cell(
    ui: &egui::Ui,
    palette: &Palette,
    rect: Rect,
    id: Id,
    active: bool,
    on: bool,
    cell: &GridCell,
) -> Response {
    let m3 = &palette.m3;
    let sense = if active { Sense::click() } else { Sense::CLICK };
    let response = ui.interact(rect, id, sense);
    response.widget_info(|| WidgetInfo::selected(Role::GridCell, ui.is_enabled(), on, &cell.name));
    ui.ctx().accesskit_node_builder(id, |node| {
        node.set_selected(on);
        node.add_action(Action::Focus);
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let (ink, quiet) = if on {
        (m3.on_secondary_container, m3.on_secondary_container)
    } else if cell.empty {
        (m3.on_surface_variant, m3.on_surface_variant)
    } else {
        (m3.on_surface, m3.on_surface_variant)
    };
    let painter = ui.painter();
    if on {
        painter.rect_filled(rect, CornerRadius::ZERO, rgb(m3.secondary_container));
    }
    paint_state_layer(ui, &response, CornerRadius::ZERO, rgb(ink));
    let line = Stroke::new(1.0, rgb(m3.outline_variant));
    painter.hline(rect.x_range(), rect.bottom() - 0.5, line);
    painter.vline(rect.right() - 0.5, rect.y_range(), line);
    let room = rect.shrink2(Vec2::new(space::SM, 0.0));
    let text = |text: &str, size: f32, colour| {
        elided_galley(
            ui,
            text,
            egui::FontId::proportional(size),
            rgb(colour),
            room.width(),
        )
    };
    let first = text(&cell.text, text_size::BODY, ink);
    if cell.supporting.is_empty() {
        let y = rect.center().y - first.size().y / 2.0;
        painter.galley(Pos2::new(room.left(), y), first, rgb(ink));
    } else {
        let second = text(&cell.supporting, text_size::SMALL, quiet);
        let y = rect.center().y - f32::midpoint(first.size().y, second.size().y);
        let below = y + first.size().y;
        painter.galley(Pos2::new(room.left(), y), first, rgb(ink));
        painter.galley(Pos2::new(room.left(), below), second, rgb(quiet));
    }
    // Inside the cell: its neighbours and the edge of the grid would cut it.
    if response.has_focus() {
        let mut inner = response.clone();
        inner.rect = rect.shrink(super::FOCUS_RING_ROOM);
        paint_focus_ring(ui, &inner, CornerRadius::ZERO, palette);
    }
    if cell.tooltip.is_empty() {
        response
    } else {
        super::feedback::plain_tooltip(response, palette, &cell.tooltip)
    }
}

/// Draw the headings and the row names beside the cells, which are `scrolled` by
/// that much in `body`.
#[allow(clippy::too_many_arguments)] // the parts of one grid
fn draw_names(
    ui: &egui::Ui,
    palette: &Palette,
    rect: Rect,
    body: Rect,
    scrolled: Vec2,
    column_width: f32,
    columns: &[String],
    rows: &[String],
) {
    let m3 = &palette.m3;
    let font = label_font(ui.ctx(), text_size::SMALL);
    let colour = rgb(m3.on_surface_variant);
    let heading = |strip: Rect, at: Rect, role: Role, name: &str| {
        let room = at.shrink2(Vec2::new(space::SM, 0.0));
        let mut job = LayoutJob::simple(name.to_string(), font.clone(), colour, room.width());
        // Long names often begin alike, so one line would not tell them apart.
        job.wrap.max_rows = 2;
        let text = ui.fonts_mut(|fonts| fonts.layout_job(job));
        let y = at.center().y - text.size().y / 2.0;
        let elided = text.elided;
        ui.painter_at(strip)
            .galley(Pos2::new(room.left(), y), text, colour);
        let id = ui
            .scope_id()
            .with((name, at.min.x.to_bits(), at.min.y.to_bits()));
        let response = ui.interact(at.intersect(strip), id, Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(role, true, name));
        if elided {
            super::feedback::plain_tooltip(response, palette, name);
        }
    };
    let above = Rect::from_min_max(Pos2::new(body.left(), rect.top()), body.right_top());
    for (column, name) in columns.iter().enumerate() {
        let left = column_width.mul_add(column as f32, body.left()) - scrolled.x;
        let size = Vec2::new(column_width, HEADER_HEIGHT);
        let at = Rect::from_min_size(Pos2::new(left, rect.top()), size);
        if at.intersects(above) {
            heading(above, at, Role::ColumnHeader, name);
        }
    }
    let beside = Rect::from_min_max(Pos2::new(rect.left(), body.top()), body.left_bottom());
    let line = Stroke::new(1.0, rgb(m3.outline_variant));
    for (row, name) in rows.iter().enumerate() {
        let top = ROW_HEIGHT.mul_add(row as f32, body.top()) - scrolled.y;
        let size = Vec2::new(beside.width(), ROW_HEIGHT);
        let at = Rect::from_min_size(Pos2::new(rect.left(), top), size);
        if at.intersects(beside) {
            heading(beside, at, Role::RowHeader, name);
            let y = at.bottom() - 0.5;
            ui.painter_at(beside).hline(beside.x_range(), y, line);
        }
    }
    // The lines end with the cells.
    let cells = Vec2::new(
        column_width * columns.len() as f32,
        ROW_HEIGHT * rows.len() as f32,
    );
    let end = (body.min + cells - scrolled).min(rect.max);
    ui.painter()
        .hline(rect.left()..=end.x, body.top() - 0.5, line);
    ui.painter()
        .vline(body.left() - 0.5, rect.top()..=end.y, line);
}
