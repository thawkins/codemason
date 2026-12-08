//! The Research menu's List dialog: the project's research items as a
//! scrollable table, with an **Update** and a **View** button against each.
//!
//! The Research tab's **List** (and the native menu's **Research > List**)
//! opens it ([`open`]) over the rows
//! [`App::research_list_rows`](codemason_app_core::app::App::research_list_rows)
//! reads from the focused session's `research/` root - the same items
//! `/research list` lists, read when the dialog opens so a row is never stale.
//! [`show`] draws a Material dialog with a heading row and one row per item:
//! its name, title, status (a Material badge) and the day it was last written,
//! then the two actions.
//!
//! Each button is one of the menu's other backends, never command text:
//! **Update** hands the row's name to
//! [`App::research_update_from_menu`](codemason_app_core::app::App::research_update_from_menu),
//! which runs `/research update <name>` (replay the invocation the item's
//! frontmatter recorded and overwrite `RESEARCH.md`), and **View** hands it to
//! [`App::research_open_from_menu`](codemason_app_core::app::App::research_open_from_menu),
//! which runs `/research open <name>` and shows the report in the markdown
//! viewer ([`crate::dialogs::research_view`]). Either closes the dialog first:
//! one modal at a time, and the report an update writes belongs in the
//! transcript rather than behind a table.
//!
//! Close, Esc or a click outside closes it and runs nothing. While it is open
//! the shell sends no keys or menu commands to the App ([`is_open`]), so typing
//! goes nowhere else.
//!
//! The rows are GUI state (egui memory), not App state: no other frontend draws
//! this dialog, and re-reading them when it opens is what keeps it current.
//!
//! Dependencies: `egui`, `codemason-app-core` (the row reader and the two
//! backends), and this crate's Material components and palette.

use codemason_app_core::app::App;
use codemason_app_core::app::research_menu::ResearchRow;
use egui::Id;

use crate::dialogs::{material_hint, material_modal_response};
use crate::material::badge::{BadgeTone, badge};
use crate::material::button::{ButtonKind, button};
use crate::material::dialog::dialog_actions;
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};

/// Title of the dialog, also its accessible name.
pub const RESEARCH_LIST_TITLE: &str = "Research items";

/// The button that re-runs the item on its row, as `/research update` does.
pub const UPDATE_LABEL: &str = "Update";

/// The button that opens the item's report in the markdown viewer, as
/// `/research open` does.
pub const VIEW_LABEL: &str = "View";

/// The button that closes the dialog without doing anything.
pub const CLOSE_LIST: &str = "Close";

/// What the dialog says when the project has no research items.
pub const NOTHING_TO_SHOW: &str =
    "No research items yet. Start one with Research > Create, or type /research create.";

/// The table's column headings, in drawing order. The last column holds the
/// row's two buttons and has no heading of its own.
pub const COLUMNS: [&str; 4] = ["Name", "Title", "Status", "Updated"];

/// Width of the dialog, in points.
const WIDTH: f32 = 980.0;

/// The share of the window the table may take at most.
const TABLE_SHARE: f32 = 0.68;

/// The points the dialog needs around the table: the headline, the heading
/// row, the action row and their gaps, plus the margin a Material dialog keeps
/// from the window's edge. The table takes what the window has left, so the
/// dialog's own Close button never scrolls out of reach.
const CHROME_HEIGHT: f32 = 250.0;

/// Tallest the table grows, in points.
const TABLE_MAX_HEIGHT: f32 = 620.0;

/// The width of each fixed column, in points. The title column takes what the
/// others leave, so a long title is cut at the column's edge instead of
/// pushing the buttons off the row.
const NAME_WIDTH: f32 = 190.0;
const STATUS_WIDTH: f32 = 104.0;
const UPDATED_WIDTH: f32 = 96.0;
const ACTIONS_WIDTH: f32 = 200.0;

/// Number of gaps between the five columns.
const GAPS: f32 = 4.0;

/// Gap between two columns, in points.
const COLUMN_GAP: f32 = 12.0;

/// Height of a row, in points: a Material button's height with room above and
/// below it, so the actions sit comfortably inside the row.
const ROW_HEIGHT: f32 = 44.0;

/// What a row's button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResearchActionKind {
    /// Re-run the item, as `/research update <name>` does.
    Update,
    /// Show the item's report, as `/research open <name>` does.
    View,
}

/// What the dialog hands the shell: an item and what was asked of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResearchAction {
    /// The kind of action chosen.
    pub kind: ResearchActionKind,
    /// The item's name, which both backends take.
    pub name: String,
}

/// The egui memory slot of the rows; present while the dialog is open.
fn state_id() -> Id {
    Id::unique("codemason_research_list_dialog")
}

/// Open the List dialog over the items found for the focused session.
///
/// The rows are read now, so a dialog opened after an item was created,
/// updated or removed shows what is on disk.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `app` - the App whose research root is read.
pub fn open(ctx: &egui::Context, app: &App) {
    let rows = app.research_list_rows();
    ctx.data_mut(|d| d.insert_temp(state_id(), rows));
}

/// Whether the List dialog is open.
///
/// # Arguments
///
/// * `ctx` - the window's context.
#[must_use]
pub fn is_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<Vec<ResearchRow>>(state_id()))
        .is_some()
}

/// The Material tone a row's status is drawn in.
///
/// # Arguments
///
/// * `status` - the status word from the item's frontmatter.
#[must_use]
fn status_tone(status: &str) -> BadgeTone {
    match status {
        "complete" => BadgeTone::Success,
        "in-progress" => BadgeTone::Primary,
        "archived" => BadgeTone::Neutral,
        _ => BadgeTone::Secondary,
    }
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
/// The action chosen this frame (the dialog is then closed), else `None` when
/// it stays open or was closed without choosing one.
#[must_use = "the action must be run"]
pub fn show(ctx: &egui::Context, palette: &Palette) -> Option<ResearchAction> {
    let rows = ctx.data(|d| d.get_temp::<Vec<ResearchRow>>(state_id()))?;
    let mut chosen: Option<ResearchAction> = None;
    let mut close = false;
    let modal = material_modal_response(
        ctx,
        palette,
        "codemason_research_list_modal",
        RESEARCH_LIST_TITLE,
        WIDTH,
        |ui| {
            if rows.is_empty() {
                material_hint(ui, palette, NOTHING_TO_SHOW);
            } else {
                // The columns are the table's, so every row's gaps are the
                // same and the title column's width is exactly what they leave.
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.x = COLUMN_GAP;
                    let title = title_width(ui.available_width());
                    heading_row(ui, palette, title);
                    ui.add_space(space::XS);
                    let height = table_height(ctx);
                    egui::ScrollArea::vertical()
                        .id_salt("codemason_research_list_rows")
                        .max_height(height)
                        .show(ui, |ui| {
                            for (index, row) in rows.iter().enumerate() {
                                if index > 0 {
                                    ui.separator();
                                }
                                if let Some(action) = item_row(ui, palette, row, title) {
                                    chosen = Some(action);
                                }
                            }
                        });
                });
            }
            ui.add_space(space::LG);
            dialog_actions(ui, |ui| {
                close = button(ui, palette, ButtonKind::Text, None, CLOSE_LIST).clicked();
            });
        },
    );
    // Esc or a click outside closes too.
    if chosen.is_some() || close || modal.should_close() {
        ctx.data_mut(|d| d.remove::<Vec<ResearchRow>>(state_id()));
        return chosen;
    }
    None
}

/// The width the title column takes: what the other columns and their gaps
/// leave of `available`, never less than a few characters.
///
/// # Arguments
///
/// * `available` - the dialog's content width, in points.
#[must_use]
fn title_width(available: f32) -> f32 {
    let fixed = NAME_WIDTH + STATUS_WIDTH + UPDATED_WIDTH + ACTIONS_WIDTH;
    COLUMN_GAP.mul_add(-GAPS, available - fixed).max(80.0)
}

/// The height the table may take in this window, in points.
///
/// # Arguments
///
/// * `ctx` - the frame's context, for the window's size.
#[must_use]
fn table_height(ctx: &egui::Context) -> f32 {
    let window = ctx.content_rect().height();
    (window - CHROME_HEIGHT)
        .clamp(ROW_HEIGHT, TABLE_MAX_HEIGHT)
        .min(window * TABLE_SHARE)
}

/// Draw the table's heading row.
///
/// # Arguments
///
/// * `ui` - the dialog's ui.
/// * `palette` - the colours.
/// * `title_width` - the width of the title column, in points.
fn heading_row(ui: &mut egui::Ui, palette: &Palette, title_width: f32) {
    let colour = rgb(palette.m3.on_surface_variant);
    let heading = |ui: &mut egui::Ui, width: f32, label: &str| {
        column(ui, width, |ui| {
            if label.is_empty() {
                return;
            }
            ui.add(
                egui::Label::new(
                    egui::RichText::new(label)
                        .size(text_size::SMALL)
                        .color(colour),
                )
                .truncate()
                .selectable(false),
            );
        });
    };
    ui.horizontal(|ui| {
        heading(ui, NAME_WIDTH, COLUMNS[0]);
        heading(ui, title_width, COLUMNS[1]);
        heading(ui, STATUS_WIDTH, COLUMNS[2]);
        heading(ui, UPDATED_WIDTH, COLUMNS[3]);
        heading(ui, ACTIONS_WIDTH, "");
    });
}

/// Draw one item's row.
///
/// # Arguments
///
/// * `ui` - the dialog's ui.
/// * `palette` - the colours.
/// * `row` - the item to draw.
/// * `title_width` - the width of the title column, in points.
///
/// # Returns
///
/// The action the row's buttons asked for this frame, if any.
fn item_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    row: &ResearchRow,
    title_width: f32,
) -> Option<ResearchAction> {
    // One id per row, so two rows' buttons never share a widget id.
    ui.push_id(&row.name, |ui| {
        let mut chosen = None;
        ui.horizontal(|ui| {
            let content = rgb(palette.m3.on_surface);
            let supporting = rgb(palette.m3.on_surface_variant);
            column(ui, NAME_WIDTH, |ui| {
                ui.add(egui::Label::new(egui::RichText::new(&row.name).color(content)).truncate());
            });
            column(ui, title_width, |ui| {
                ui.add(egui::Label::new(egui::RichText::new(&row.title).color(content)).truncate());
            });
            column(ui, STATUS_WIDTH, |ui| {
                badge(ui, palette, status_tone(&row.status), &row.status);
            });
            column(ui, UPDATED_WIDTH, |ui| {
                ui.add(
                    egui::Label::new(egui::RichText::new(row.updated()).color(supporting))
                        .truncate(),
                );
            });
            column(ui, ACTIONS_WIDTH, |ui| {
                // The visible word is the action; the accessible name adds the
                // item, so a screen reader hears which row a button belongs to.
                let update = named(ui, palette, UPDATE_LABEL, &row.name);
                ui.add_space(space::XS);
                let view = named(ui, palette, VIEW_LABEL, &row.name);
                if update.clicked() {
                    chosen = Some(ResearchAction {
                        kind: ResearchActionKind::Update,
                        name: row.name.clone(),
                    });
                }
                if view.clicked() {
                    chosen = Some(ResearchAction {
                        kind: ResearchActionKind::View,
                        name: row.name.clone(),
                    });
                }
            });
        });
        chosen
    })
    .inner
}

/// Draw a row action, named for the item it acts on.
///
/// # Arguments
///
/// * `ui` - the row's action column.
/// * `palette` - the colours.
/// * `label` - the button's visible text.
/// * `item` - the row's item, added to the button's accessible name.
///
/// # Returns
///
/// The button's response.
fn named(ui: &mut egui::Ui, palette: &Palette, label: &str, item: &str) -> egui::Response {
    let response = button(ui, palette, ButtonKind::Text, None, label);
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_label(format!("{label} {item}"));
    });
    response
}

/// Draw `add` in a column `width` points wide and one row tall, so every row's
/// columns line up with the heading's.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `width` - the column's width, in points.
/// * `add` - the column's content.
fn column(ui: &mut egui::Ui, width: f32, add: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(
        egui::vec2(width, ROW_HEIGHT),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            // The column's width is the table's, not its text's: a wider child
            // would let a long title push the buttons off the row.
            ui.set_min_width(width);
            ui.set_max_width(width);
            ui.set_min_height(ROW_HEIGHT);
            add(ui);
        },
    );
}
