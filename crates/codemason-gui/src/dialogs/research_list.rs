//! The Research menu's List dialog: the project's research items as a
//! scrollable table, with a **View** button and a row menu against each.
//!
//! # Run management (R-32 to R-34)
//!
//! **View** is the row's one button. Everything else is in its row menu
//! ([`MORE_LABEL`]): View deck (when the item has a `DECK-*.md`), Open folder,
//! Copy path, Update, Archive or Unarchive, and Delete. Update re-runs the
//! whole pipeline and overwrites the report, and Delete cannot be undone, so
//! both first turn the dialog into a confirmation - Update's shows the command
//! it will replay - and run only on its confirm button.
//!
//! A search field keeps the rows whose name, title, topic or status contains
//! its text, and each column heading sorts by that column, again to reverse
//! (R-35). The topic is drawn under the title as supporting text. (R-41's
//! `material::table` does not exist yet, so the headings are this dialog's own
//! clickable labels; they move to that component when it lands.)
//!
//! Archived items are hidden until the **Show archived** chip is on. A run
//! going now is listed as `running` (merged from app-core's trackers when the
//! dialog draws, so it appears without a re-scan), and a folder whose report
//! cannot be read as `unreadable`, so the list never contradicts a run's card.
//!
//! The Research tab's **List** (and the native menu's **Research > List**)
//! opens it ([`open`]), which asks app-core to read the focused session's
//! `research/` root ([`App::open_research_list`]) - the items `/research list`
//! lists. Opening a collection means opening every one of its reports, so that
//! read runs on the blocking pool rather than in the frame that opens the
//! dialog: [`show`] draws a reading state until
//! [`App::research_list_rows`] holds the rows, so the window keeps drawing and
//! taking input however many items there are and however slow the disk is.
//!
//! The rows are then drawn as a Material table with a heading row and one row
//! per item: its name, title, status (a Material badge) and the day it was last
//! written, then the two actions. The columns are as wide as the table needs
//! and scroll sideways together when the window is too narrow to hold them, so
//! a 640-point window can still reach **Update** and **View** rather than
//! losing them past the dialog's edge.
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
//! The headline's close ("X") button, Esc or a click outside closes it and
//! runs nothing. While it is open the shell sends no keys or menu commands to
//! the App ([`is_open`]), so typing goes nowhere else.
//!
//! Only whether the dialog is open is GUI state (egui memory): no other
//! frontend draws this dialog. The rows themselves are the App's, so they can
//! arrive from the blocking pool, and re-reading them when the dialog opens is
//! what keeps it current.
//!
//! Dependencies: `egui`, `codemason-app-core` (the row scan and the two
//! backends), and this crate's Material components and palette.

use codemason_app_core::app::App;
use codemason_app_core::app::research_menu::{
    ResearchManage, ResearchRow, ResearchSort, STATUS_RUNNING, STATUS_UNREADABLE, search_and_sort,
    with_live_runs,
};
use egui::Id;

use crate::dialogs::{material_hint, material_modal_closable};
use crate::icons::Icon;
use crate::material::badge::{BadgeTone, badge};
use crate::material::button::{ButtonKind, button};
use crate::material::chip::{ChipKind, chip};
use crate::material::feedback::linear_progress;
use crate::material::icon_button::{IconButtonKind, icon_button};
use crate::material::menu::{menu_frame, menu_item};
use crate::material::text_field::outlined_text_field;
use crate::metrics::{space, text_size};
use crate::palette::{Palette, palette_for, rgb};

/// Title of the dialog, also its accessible name.
pub const RESEARCH_LIST_TITLE: &str = "Research items";

/// The row menu entry that re-runs the item, as `/research update` does,
/// after a confirmation (R-33).
pub const UPDATE_LABEL: &str = "Update";

/// Accessible name prefix of a row's menu button (R-32).
pub const MORE_LABEL: &str = "More actions for";

/// The row menu entry that opens the item's newest deck.
pub const VIEW_DECK_LABEL: &str = "View deck";

/// The row menu entry that opens the item's folder.
pub const OPEN_FOLDER_LABEL: &str = "Open folder";

/// The row menu entry that copies the item's folder path.
pub const COPY_PATH_LABEL: &str = "Copy path";

/// The row menu entry that archives the item.
pub const ARCHIVE_LABEL: &str = "Archive";

/// The row menu entry that returns an archived item to the list.
pub const UNARCHIVE_LABEL: &str = "Unarchive";

/// The row menu entry that deletes the item, after a confirmation.
pub const DELETE_LABEL: &str = "Delete";

/// The chip that shows archived items too (R-32).
pub const SHOW_ARCHIVED_LABEL: &str = "Show archived";

/// Label of the List's search field (R-35).
pub const SEARCH_LABEL: &str = "Search research items";

/// Accessible name prefix of a sortable column heading (R-35).
pub const SORT_BY_LABEL: &str = "Sort by";

/// The confirmation's button that runs the confirmed action.
pub const CONFIRM_LABEL: &str = "Confirm";

/// The confirmation's button that goes back to the table.
pub const BACK_LABEL: &str = "Back";

/// The button that opens the item's report in the markdown viewer, as
/// `/research open` does.
pub const VIEW_LABEL: &str = "View";

/// The accessible name (and hover text) of the dialog's close button.
pub const CLOSE_LIST: &str = "Close";

/// What the dialog says when the project has no research items.
pub const NOTHING_TO_SHOW: &str =
    "No research items yet. Start one with Research > Create, or type /research create.";

/// What the dialog says while its rows are being read.
pub const READING: &str = "Reading this project's research items...";

/// The table's column headings, in drawing order. The last column holds the
/// row's two buttons and has no heading of its own.
pub const COLUMNS: [&str; 4] = ["Name", "Title", "Status", "Updated"];

/// Width of the search field, in points.
const SEARCH_WIDTH: f32 = 320.0;

/// Width of the dialog, in points.
const WIDTH: f32 = 980.0;

/// The share of the window the table may take at most.
const TABLE_SHARE: f32 = 0.68;

/// The points the dialog needs around the table: the headline, the heading
/// row and their gaps, plus the margin a Material dialog keeps
/// from the window's edge. The table takes what the window has left, so the
/// dialog's own close button never scrolls out of reach.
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

/// Narrowest the title column gets, in points: enough for a few characters, so
/// a title is cut at the column's edge rather than vanishing. A window too
/// narrow to hold the columns at this width scrolls the table sideways.
const TITLE_MIN_WIDTH: f32 = 80.0;

/// Number of gaps between the five columns.
const GAPS: f32 = 4.0;

/// Gap between two columns, in points.
const COLUMN_GAP: f32 = 12.0;

/// Height of a row, in points: a Material button's height with room above and
/// below it, so the actions sit comfortably inside the row.
const ROW_HEIGHT: f32 = 44.0;

/// What a row's button or menu entry does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResearchActionKind {
    /// Re-run the item, as `/research update <name>` does (confirmed).
    Update,
    /// Show the item's report, as `/research open <name>` does.
    View,
    /// Show this deck file in the viewer.
    ViewDeck(std::path::PathBuf),
    /// Open the item's folder in the system file manager.
    OpenFolder,
    /// Copy the item's folder path.
    CopyPath,
    /// Archive, unarchive or delete (confirmed) the item.
    Manage(ResearchManage),
}

/// An action the reader must confirm before it runs (R-33): the dialog shows
/// this instead of its table until Confirm or Back.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Pending {
    /// The action to run on Confirm.
    action: ResearchAction,
    /// What the confirmation says.
    question: String,
}

/// The egui memory slot of the confirmation the dialog is showing.
fn pending_id() -> Id {
    Id::unique("codemason_research_list_pending")
}

/// The egui memory slot of the search field's text (R-35).
fn query_id() -> Id {
    Id::unique("codemason_research_list_query")
}

/// The egui memory slot of the sort column and direction (R-35).
fn sort_id() -> Id {
    Id::unique("codemason_research_list_sort")
}

/// The sort the List opens with: newest first.
const DEFAULT_SORT: (ResearchSort, bool) = (ResearchSort::Updated, false);

/// The egui memory slot of the Show archived chip.
fn archived_id() -> Id {
    Id::unique("codemason_research_list_archived")
}

/// What the dialog hands the shell: an item and what was asked of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResearchAction {
    /// The kind of action chosen.
    pub kind: ResearchActionKind,
    /// The item's name, which both backends take.
    pub name: String,
}

/// The egui memory slot of whether the dialog is open; present while it is.
///
/// The rows are not kept here: they are the App's
/// ([`App::research_list_rows`]), because they are read on the blocking pool
/// and arrive after the dialog has opened.
fn state_id() -> Id {
    Id::unique("codemason_research_list_dialog")
}

/// Open the List dialog over the focused session's research items.
///
/// The scan is started now, so a dialog opened after an item was created,
/// updated or removed shows what is on disk; it runs off the UI thread
/// ([`App::open_research_list`]), so the dialog opens at once and fills when the
/// rows land.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `app` - the App whose research root is read.
pub fn open(ctx: &egui::Context, app: &mut App) {
    app.open_research_list();
    ctx.data_mut(|d| d.insert_temp(state_id(), ()));
}

/// Whether the List dialog is open.
///
/// # Arguments
///
/// * `ctx` - the window's context.
#[must_use]
pub fn is_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<()>(state_id())).is_some()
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
        STATUS_RUNNING => BadgeTone::Primary,
        STATUS_UNREADABLE => BadgeTone::Error,
        _ => BadgeTone::Secondary,
    }
}

/// Draw the dialog while it is open.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose rows are drawn.
///
/// # Returns
///
/// The action chosen this frame (the dialog is then closed), else `None` when
/// it stays open or was closed without choosing one.
#[must_use = "the action must be run"]
pub fn show(ctx: &egui::Context, app: &App) -> Option<ResearchAction> {
    if !is_open(ctx) {
        return None;
    }
    let palette = palette_for(app, ctx);
    let mut chosen: Option<ResearchAction> = None;
    // An action the confirmation released, which runs without asking again.
    let mut confirmed = false;
    let (modal, close) = material_modal_closable(
        ctx,
        &palette,
        "codemason_research_list_modal",
        RESEARCH_LIST_TITLE,
        WIDTH,
        CLOSE_LIST,
        |ui| {
            if let Some(pending) = ctx.data(|d| d.get_temp::<Pending>(pending_id())) {
                chosen = confirm(ui, &palette, pending);
                confirmed = chosen.is_some();
                return;
            }
            let Some(rows) = app.research_list_rows() else {
                // The scan app-core started when the dialog opened has not
                // landed yet, so what it will hold is not known: say so rather
                // than draw an empty table.
                reading(ui, &palette);
                return;
            };
            let live = app
                .research_progress
                .iter()
                .filter(|run| run.is_running())
                .map(|run| (run.name.as_str(), run.topic.as_str()));
            let mut rows = with_live_runs(rows, live);
            let show_archived = ctx.data(|d| d.get_temp::<bool>(archived_id()).unwrap_or(false));
            let mut query = ctx.data(|d| d.get_temp::<String>(query_id()).unwrap_or_default());
            ui.horizontal(|ui| {
                ui.allocate_ui(egui::vec2(SEARCH_WIDTH, ui.available_height()), |ui| {
                    outlined_text_field(ui, &palette, SEARCH_LABEL, &mut query, None, false);
                });
                ui.add_space(space::SM);
                if chip(
                    ui,
                    &palette,
                    ChipKind::Filter {
                        selected: show_archived,
                    },
                    None,
                    SHOW_ARCHIVED_LABEL,
                )
                .clicked()
                {
                    ctx.data_mut(|d| d.insert_temp(archived_id(), !show_archived));
                }
            });
            ctx.data_mut(|d| d.insert_temp(query_id(), query.clone()));
            ui.add_space(space::SM);
            if !show_archived {
                rows.retain(|row| row.status != "archived");
            }
            let (sort, ascending) = ctx.data(|d| {
                d.get_temp::<(ResearchSort, bool)>(sort_id())
                    .unwrap_or(DEFAULT_SORT)
            });
            search_and_sort(&mut rows, &query, sort, ascending);
            if rows.is_empty() {
                material_hint(ui, &palette, NOTHING_TO_SHOW);
            } else {
                chosen = table(ctx, ui, &palette, &rows);
            }
        },
    );
    // A row asked for an action that must be confirmed first: show the
    // confirmation in place of the table, and run nothing yet.
    if let Some(action) = chosen.take_if(|action| !confirmed && needs_confirm(&action.kind)) {
        let question = confirm_question(app, &action);
        ctx.data_mut(|d| d.insert_temp(pending_id(), Pending { action, question }));
    }
    // Esc or a click outside closes too.
    if chosen.is_some() || close || modal.should_close() {
        ctx.data_mut(|d| {
            d.remove::<()>(state_id());
            d.remove::<Pending>(pending_id());
        });
        return chosen;
    }
    None
}

/// Whether `kind` must be confirmed before it runs (R-33): Update re-runs the
/// whole pipeline and overwrites the report, and Delete cannot be undone.
fn needs_confirm(kind: &ResearchActionKind) -> bool {
    matches!(
        kind,
        ResearchActionKind::Update | ResearchActionKind::Manage(ResearchManage::Delete)
    )
}

/// What the confirmation for `action` says: Update's names the command it
/// will replay, so the reader sees what will run (R-33).
fn confirm_question(app: &App, action: &ResearchAction) -> String {
    match action.kind {
        ResearchActionKind::Manage(ResearchManage::Delete) => format!(
            "Delete research/{} and everything in it? This cannot be undone.",
            action.name
        ),
        _ => {
            let recorded = app
                .research_list_rows()
                .and_then(|rows| rows.iter().find(|row| row.name == action.name))
                .and_then(|row| row.invocation.clone());
            match recorded {
                Some(line) => format!(
                    "Re-run {} and overwrite its report? This replays:\n\n{line}",
                    action.name
                ),
                None => format!(
                    "Re-run {} and overwrite its report? It recorded no command to \
                     replay, so the update will say so.",
                    action.name
                ),
            }
        }
    }
}

/// Draw the confirmation the dialog shows in place of its table.
///
/// # Returns
///
/// The confirmed action on Confirm; `None` while it waits, or after Back
/// (which returns to the table).
fn confirm(ui: &mut egui::Ui, palette: &Palette, pending: Pending) -> Option<ResearchAction> {
    ui.label(
        egui::RichText::new(&pending.question)
            .size(text_size::BODY)
            .color(rgb(palette.m3.on_surface)),
    );
    ui.add_space(space::MD);
    let mut chosen = None;
    ui.horizontal(|ui| {
        if button(ui, palette, ButtonKind::Text, None, BACK_LABEL).clicked() {
            ui.ctx().data_mut(|d| d.remove::<Pending>(pending_id()));
        }
        if button(ui, palette, ButtonKind::Filled, None, CONFIRM_LABEL).clicked() {
            chosen = Some(pending.action.clone());
        }
    });
    chosen
}

/// Draw what the dialog shows while its rows are being read.
///
/// # Arguments
///
/// * `ui` - the dialog's ui.
/// * `palette` - the colours.
fn reading(ui: &mut egui::Ui, palette: &Palette) {
    material_hint(ui, palette, READING);
    ui.add_space(space::MD);
    // Indeterminate: the scan reports nothing until it is done, and a still
    // dialog would read as an empty one.
    linear_progress(ui, palette, None);
}

/// Draw the item table: the heading row, then one row per item.
///
/// The table is as wide as its columns need, and scrolls sideways - heading and
/// rows together, so a heading never sits over another column's values - when
/// the window cannot hold them. That is what keeps **Update** and **View**
/// reachable at the smallest window the shell runs in, where the columns are
/// wider than the dialog.
///
/// # Arguments
///
/// * `ctx` - the frame's context, for the table's height.
/// * `ui` - the dialog's ui.
/// * `palette` - the colours.
/// * `rows` - the items to draw, newest first.
///
/// # Returns
///
/// The action a row's buttons asked for this frame, if any.
fn table(
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    palette: &Palette,
    rows: &[ResearchRow],
) -> Option<ResearchAction> {
    let mut chosen = None;
    // The columns are the table's, so every row's gaps are the same and the
    // title column's width is exactly what they leave.
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = COLUMN_GAP;
        let title = title_width(ui.available_width());
        let width = table_width(title);
        egui::ScrollArea::horizontal()
            .id_salt("codemason_research_list_columns")
            .show(ui, |ui| {
                // The columns' own width, whatever the window offers: a narrow
                // window scrolls to the rest instead of losing it.
                ui.set_min_width(width);
                heading_row(ui, palette, title);
                ui.add_space(space::XS);
                let height = table_height(ctx);
                // Rows are one height, so only those in view are drawn (R-27):
                // a long list no longer lays out, and labels, every row each
                // frame. A row's divider is painted on its top edge rather than
                // taking a separator's space, which keeps every row the same
                // height for `show_rows`.
                egui::ScrollArea::vertical()
                    .id_salt("codemason_research_list_rows")
                    .max_height(height)
                    .show_rows(ui, ROW_HEIGHT, rows.len(), |ui, range| {
                        for index in range {
                            let Some(row) = rows.get(index) else {
                                continue;
                            };
                            if index > 0 {
                                let top = ui.cursor().top() - ui.spacing().item_spacing.y / 2.0;
                                ui.painter().hline(
                                    ui.max_rect().x_range(),
                                    top,
                                    ui.visuals().widgets.noninteractive.bg_stroke,
                                );
                            }
                            if let Some(action) = item_row(ui, palette, row, title) {
                                chosen = Some(action);
                            }
                        }
                    });
            });
    });
    chosen
}

/// The width the title column takes: what the other columns and their gaps
/// leave of `available`, never less than [`TITLE_MIN_WIDTH`].
///
/// A window too narrow to hold the columns leaves the floor here, and the table
/// scrolls sideways to the rest.
///
/// # Arguments
///
/// * `available` - the dialog's content width, in points.
#[must_use]
fn title_width(available: f32) -> f32 {
    let fixed = NAME_WIDTH + STATUS_WIDTH + UPDATED_WIDTH + ACTIONS_WIDTH;
    COLUMN_GAP
        .mul_add(-GAPS, available - fixed)
        .max(TITLE_MIN_WIDTH)
}

/// The width the table needs for a title column of `title_width`, in points:
/// every column and the gaps between them.
///
/// # Arguments
///
/// * `title_width` - the width the title column takes, in points.
#[must_use]
fn table_width(title_width: f32) -> f32 {
    let columns = NAME_WIDTH + title_width + STATUS_WIDTH + UPDATED_WIDTH + ACTIONS_WIDTH;
    COLUMN_GAP.mul_add(GAPS, columns)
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
    let current = ui.ctx().data(|d| {
        d.get_temp::<(ResearchSort, bool)>(sort_id())
            .unwrap_or(DEFAULT_SORT)
    });
    let heading = |ui: &mut egui::Ui, width: f32, label: &str, key: ResearchSort| {
        column(ui, width, |ui| {
            // The sorted column carries an ASCII arrow for its direction.
            let marker = match current {
                (sorted, true) if sorted == key => " ^",
                (sorted, false) if sorted == key => " v",
                _ => "",
            };
            let response = ui.add(
                egui::Label::new(
                    egui::RichText::new(format!("{label}{marker}"))
                        .size(text_size::SMALL)
                        .color(colour),
                )
                .truncate()
                .selectable(false)
                .sense(egui::Sense::click()),
            );
            let name = format!("{SORT_BY_LABEL} {label}");
            ui.ctx().accesskit_node_builder(response.id, |node| {
                node.set_role(egui::accesskit::Role::Button);
                node.set_label(name);
            });
            if response.clicked() {
                // A second click on the sorted column reverses it; a new
                // column starts in its natural direction (A to Z, newest
                // first for Updated).
                let next = match current {
                    (sorted, ascending) if sorted == key => (key, !ascending),
                    _ => (key, key != ResearchSort::Updated),
                };
                ui.ctx().data_mut(|d| d.insert_temp(sort_id(), next));
            }
        });
    };
    ui.horizontal(|ui| {
        heading(ui, NAME_WIDTH, COLUMNS[0], ResearchSort::Name);
        heading(ui, title_width, COLUMNS[1], ResearchSort::Title);
        heading(ui, STATUS_WIDTH, COLUMNS[2], ResearchSort::Status);
        heading(ui, UPDATED_WIDTH, COLUMNS[3], ResearchSort::Updated);
        column(ui, ACTIONS_WIDTH, |_| {});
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
                // The topic under the title, as supporting text (R-35).
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.add(
                        egui::Label::new(egui::RichText::new(&row.title).color(content)).truncate(),
                    );
                    if !row.topic.is_empty() && row.topic != row.title {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&row.topic)
                                    .size(text_size::SMALL)
                                    .color(supporting),
                            )
                            .truncate(),
                        );
                    }
                });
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
                // View is the row's one button (R-33); a row with no report
                // to open (unreadable, or running before its first write)
                // draws it disabled.
                let readable = row.status != STATUS_UNREADABLE && !row.created_at.is_empty();
                let view = ui
                    .add_enabled_ui(readable, |ui| named(ui, palette, VIEW_LABEL, &row.name))
                    .inner;
                if view.clicked() {
                    chosen = Some(ResearchAction {
                        kind: ResearchActionKind::View,
                        name: row.name.clone(),
                    });
                }
                ui.add_space(space::XS);
                if let Some(kind) = row_menu(ui, palette, row) {
                    chosen = Some(ResearchAction {
                        kind,
                        name: row.name.clone(),
                    });
                }
            });
        });
        chosen
    })
    .inner
}

/// Draw a row's menu button and, while it is open, its menu (R-32).
///
/// # Returns
///
/// The entry chosen this frame, if any.
fn row_menu(ui: &mut egui::Ui, palette: &Palette, row: &ResearchRow) -> Option<ResearchActionKind> {
    let label = format!("{MORE_LABEL} {}", row.name);
    let response = icon_button(
        ui,
        palette,
        IconButtonKind::Standard,
        Icon::ChevronDown,
        &label,
        None,
    );
    let running = row.status == STATUS_RUNNING;
    let mut entries: Vec<(&str, ResearchActionKind)> = Vec::new();
    if let Some(deck) = &row.deck {
        entries.push((VIEW_DECK_LABEL, ResearchActionKind::ViewDeck(deck.clone())));
    }
    entries.push((OPEN_FOLDER_LABEL, ResearchActionKind::OpenFolder));
    entries.push((COPY_PATH_LABEL, ResearchActionKind::CopyPath));
    // A running item is changed by its run; managing it now would race it.
    if !running && row.status != STATUS_UNREADABLE {
        entries.push((UPDATE_LABEL, ResearchActionKind::Update));
        if row.status == "archived" {
            entries.push((
                UNARCHIVE_LABEL,
                ResearchActionKind::Manage(ResearchManage::Unarchive),
            ));
        } else {
            entries.push((
                ARCHIVE_LABEL,
                ResearchActionKind::Manage(ResearchManage::Archive),
            ));
        }
    }
    if !running {
        entries.push((
            DELETE_LABEL,
            ResearchActionKind::Manage(ResearchManage::Delete),
        ));
    }
    egui::Popup::menu(&response)
        .frame(menu_frame(palette))
        .show(|ui| {
            let mut picked = None;
            for (label, kind) in entries {
                if menu_item(ui, palette, None, label, None).clicked() {
                    picked = Some(kind);
                }
            }
            picked
        })
        .and_then(|shown| shown.inner)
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
