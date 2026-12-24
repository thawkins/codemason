//! The Research menu's List dialog: the project's research items as a
//! scrollable table, with a **View** button and a row menu against each.
//!
//! # Run management (R-32 to R-34)
//!
//! **View** is the row's one button. Everything else is in its row menu
//! ([`MORE_LABEL`]): View deck (when the item has a `DECK-*.md`), Open folder,
//! Copy path, Update, Continue, Archive or Unarchive, and Delete. Update
//! re-runs the whole pipeline and overwrites the report, and Delete cannot be
//! undone, so both first turn the dialog into a confirmation - Update's shows
//! the command it will replay - and run only on its confirm button. Continue
//! (R-55) asks the same way, with a field for an optional follow-up question.
//!
//! A search field keeps the rows whose name, title, topic or status contains
//! its text, and each column heading sorts by that column, again to reverse
//! (R-35). The topic is drawn under the title as supporting text. The table is
//! `material::table` (R-41): its columns share the dialog's width, and its rows
//! fill the room the dialog's fixed headline leaves (R-43).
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
use codemason_app_core::app::research_collection::Collection;
use codemason_app_core::app::research_menu::{
    ResearchManage, ResearchRow, ResearchSort, STATUS_RUNNING, STATUS_UNREADABLE, search_and_sort,
    with_live_runs,
};
use codemason_app_core::app::research_schedule::{
    CADENCES, changes_file, schedule_preview, span_warning,
};
use egui::Id;

use crate::dialogs::research_collections::{
    CollectionDraft, DrawerAction, EDIT_COLLECTION, EditorAction, MOVE_LABEL, compact_drawer,
    drawer, editor, move_picker,
};

use crate::dialogs::{Headline, material_hint, material_modal_framed};
use crate::icons::Icon;
use crate::material::badge::{BadgeTone, badge};
use crate::material::button::{ButtonKind, button};
use crate::material::checkbox::checkbox;
use crate::material::chip::{ChipKind, chip};
use crate::material::feedback::linear_progress;
use crate::material::icon_button::{IconButtonKind, icon_button};
use crate::material::menu::{SURFACE_PADDING, menu_frame, menu_item};
use crate::material::segmented::segmented_buttons;
use crate::material::table::{
    HEADER_HEIGHT, TableColumn, TableSort, column_widths, table_header, table_row, table_rows,
};
use crate::material::text_field::outlined_text_field;
use crate::metrics::{space, text_size};
use crate::palette::{Palette, palette_for, rgb};

/// Title of the dialog, also its accessible name.
pub const RESEARCH_LIST_TITLE: &str = "Research items";

/// The row menu entry that re-runs the item, as `/research update` does,
/// after a confirmation (R-33).
pub const UPDATE_LABEL: &str = "Update";

/// The row menu entry that continues the item, as `/research continue` does,
/// after a confirmation that takes an optional follow-up (R-55).
pub const CONTINUE_LABEL: &str = "Continue";

/// Label of the follow-up field Continue's confirmation shows (R-55).
pub const FOLLOW_UP_LABEL: &str = "Follow-up question (optional)";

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

/// The row menu entry that opens the schedule form.
pub const SCHEDULE_LABEL: &str = "Schedule updates...";

/// The row menu entry that removes an item's schedule.
pub const UNSCHEDULE_LABEL: &str = "Remove schedule";

/// The schedule form's checkbox: alert only when findings change.
pub const NOTIFY_CHANGES_LABEL: &str = "Only notify when findings change";

/// The schedule form's segment for a schedule typed as an expression.
pub const CUSTOM_CADENCE: &str = "Custom";

/// The schedule form's custom expression field.
pub const CUSTOM_SCHEDULE_LABEL: &str = "Schedule expression";

/// The custom field's supporting text while it is empty.
const CUSTOM_HINT: &str = "For example: every 12h, or from 2026-01-05T09:00:00Z every 7d";

/// The prefix of a row menu's export entries ("Export as PDF", ...).
pub const EXPORT_AS_LABEL: &str = "Export as";

/// The chip that shows archived items too (R-32).
pub const SHOW_ARCHIVED_LABEL: &str = "Show archived";

/// Label of the List's search field (R-35).
pub const SEARCH_LABEL: &str = "Search research items";

/// Accessible name prefix of a sortable column heading (R-35); the table
/// component names every sortable heading this way.
pub const SORT_BY_LABEL: &str = crate::material::table::SORT_BY_LABEL;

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

/// The drawer column's width: the drawer and its padding (gap G6).
const DRAWER_COLUMN: f32 = crate::dialogs::research_collections::DRAWER_WIDTH + 24.0;

/// The narrowest the table column gets beside the drawer; a dialog with
/// less room shows the collections as a row of chips above the table.
const TABLE_BESIDE_DRAWER: f32 = 660.0;

/// Width of the search field, in points.
const SEARCH_WIDTH: f32 = 320.0;

/// Width of a row's menu, in points: its longest entry with some room.
const MENU_WIDTH: f32 = 240.0;

/// Width of the dialog, in points.
const WIDTH: f32 = 980.0;

/// The sort key behind each heading of [`COLUMNS`], in the same order.
const SORTS: [ResearchSort; 4] = [
    ResearchSort::Name,
    ResearchSort::Title,
    ResearchSort::Status,
    ResearchSort::Updated,
];

/// The table's columns (R-41, R-43): proportional widths over a floor each,
/// so a narrow window narrows every column instead of pushing the actions out
/// of the dialog. The title takes the largest share, and the actions column
/// is as wide as View and the row's menu button need.
const TABLE_COLUMNS: [TableColumn<'static>; 5] = [
    TableColumn {
        label: COLUMNS[0],
        share: 2.0,
        min_width: 88.0,
        sortable: true,
    },
    TableColumn {
        label: COLUMNS[1],
        share: 4.0,
        min_width: 72.0,
        sortable: true,
    },
    TableColumn {
        label: COLUMNS[2],
        share: 1.0,
        min_width: 92.0,
        sortable: true,
    },
    TableColumn {
        label: COLUMNS[3],
        share: 1.0,
        min_width: 84.0,
        sortable: true,
    },
    TableColumn {
        label: "",
        share: 0.0,
        min_width: 136.0,
        sortable: false,
    },
];

/// What a row's button or menu entry does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResearchActionKind {
    /// Re-run the item, as `/research update <name>` does (confirmed).
    Update,
    /// Continue the item, as `/research continue <name> [follow-up]` does
    /// (confirmed): the follow-up the confirmation was given, if any (R-55).
    Continue(Option<String>),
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
    /// Export the newest report, as `/research export <name> --format` does.
    Export(codemason_app_core::app::research_menu::ExportFormat),
    /// Re-run the item on a schedule, as `/research schedule` does (asked
    /// for on the schedule form): the cadence word and whether to alert
    /// after every run rather than only when findings change.
    Schedule {
        /// `daily`, `weekly` or `monthly`.
        cadence: String,
        /// Alert after every run.
        notify_always: bool,
    },
    /// Remove the item's schedule, as `/research unschedule` does.
    Unschedule,
    /// Put the item in this collection (`None` takes it out), as
    /// `/research move` does (gap G6; chosen on the move picker).
    Move(Option<String>),
    /// Write this collection (the action's name is the collection's). The
    /// List stays open.
    SaveCollection(Collection),
    /// Delete the collection the action names. The List stays open.
    DeleteCollection,
}

/// An action the reader must confirm before it runs (R-33): the dialog shows
/// this instead of its table until Confirm or Back.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Pending {
    /// The action to run on Confirm.
    action: ResearchAction,
    /// What the confirmation says.
    question: String,
    /// The follow-up typed into Continue's confirmation (R-55).
    follow_up: String,
    /// The schedule form's cadence: an index into
    /// [`CADENCES`](codemason_app_core::app::research_schedule::CADENCES),
    /// or one past its end for [`CUSTOM_CADENCE`].
    cadence: usize,
    /// The schedule form's custom expression.
    custom: String,
    /// The item's recorded command, which the schedule form checks the cadence
    /// against.
    invocation: Option<String>,
    /// The schedule form's "only notify when findings change" box.
    changes_only: bool,
    /// The move picker's choice (gap G6); `None` is No collection.
    target: Option<String>,
}

impl Pending {
    /// `action`, waiting to be confirmed.
    fn new(app: &App, action: ResearchAction) -> Self {
        Self {
            question: confirm_question(app, &action),
            invocation: recorded_command(app, &action.name),
            action,
            follow_up: String::new(),
            cadence: 0,
            custom: String::new(),
            changes_only: true,
            target: None,
        }
    }

    /// The schedule form's choice: a cadence word, or the custom expression as
    /// typed (`schedule_for` passes an expression through).
    fn schedule(&self) -> String {
        match CADENCES.get(self.cadence) {
            Some((label, _)) => label.to_ascii_lowercase(),
            None => self.custom.trim().to_string(),
        }
    }

    /// The warning that the chosen schedule leaves days unsearched.
    fn span_warning(&self) -> Option<String> {
        span_warning(self.invocation.as_deref()?, &self.schedule())
    }
}

/// The egui memory slot of the project's collections, read when the List
/// opens and after a collection is saved or deleted.
fn collections_id() -> Id {
    Id::unique("codemason_research_list_collections")
}

/// The egui memory slot of the drawer's chosen collection.
fn collection_filter_id() -> Id {
    Id::unique("codemason_research_list_collection_filter")
}

/// The egui memory slot of the chosen tag filter.
fn tag_filter_id() -> Id {
    Id::unique("codemason_research_list_tag_filter")
}

/// The egui memory slot of the Collection editor's draft; present while the
/// editor shows.
fn editor_id() -> Id {
    Id::unique("codemason_research_list_collection_editor")
}

/// Re-read the project's collections into the List (gap G6).
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `app` - the App whose research root is read.
pub fn refresh_collections(ctx: &egui::Context, app: &App) {
    let collections = app.research_collections();
    ctx.data_mut(|d| {
        // A deleted collection no longer filters the table.
        let filter = d
            .get_temp::<Option<String>>(collection_filter_id())
            .flatten();
        if filter.is_some_and(|name| !collections.iter().any(|c| c.name == name)) {
            d.insert_temp(collection_filter_id(), None::<String>);
        }
        d.insert_temp(collections_id(), collections);
    });
}

/// Show a refused collection save on the editor page, which stays open.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `error` - why the save was refused.
pub fn collection_save_failed(ctx: &egui::Context, error: &str) {
    ctx.data_mut(|d| {
        if let Some(draft) = d.get_temp_mut_or_default::<Option<CollectionDraft>>(editor_id()) {
            draft.error = Some(error.to_string());
        }
    });
}

/// Close the editor page after its collection was saved or deleted.
///
/// # Arguments
///
/// * `ctx` - the window's context.
pub fn close_collection_editor(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<Option<CollectionDraft>>(editor_id()));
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
    refresh_collections(ctx, app);
    ctx.data_mut(|d| d.insert_temp(state_id(), ()));
}

/// Open the List dialog on the schedule form of item `name`, as **Schedule
/// updates...** in the item's menu does. Back leads to the List.
///
/// The recorded command, which the form checks the cadence against, is there as
/// soon as the rows have been read.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `app` - the App whose research root is read.
/// * `name` - the item to schedule.
pub fn open_schedule(ctx: &egui::Context, app: &mut App, name: &str) {
    open(ctx, app);
    let action = ResearchAction {
        name: name.to_string(),
        kind: ResearchActionKind::Schedule {
            cadence: String::new(),
            notify_always: false,
        },
    };
    ctx.data_mut(|d| d.insert_temp(pending_id(), Pending::new(app, action)));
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
    // A fixed headline over a body the table fills (R-43): the table's rows
    // take the room the window leaves, measured, rather than an estimate.
    let (modal, close) = material_modal_framed(
        ctx,
        &palette,
        "codemason_research_list_modal",
        RESEARCH_LIST_TITLE,
        WIDTH,
        Headline::Close(CLOSE_LIST),
        &mut (),
        |ui, ()| {
            let collections = ctx
                .data(|d| d.get_temp::<Vec<Collection>>(collections_id()))
                .unwrap_or_default();
            if let Some(mut pending) = ctx.data(|d| d.get_temp::<Pending>(pending_id())) {
                if pending.invocation.is_none() {
                    // The rows were not read yet when the form opened.
                    pending.invocation = recorded_command(app, &pending.action.name);
                    pending.question = confirm_question(app, &pending.action);
                }
                chosen = confirm(ui, &palette, pending, &collections);
                confirmed = chosen.is_some();
                return;
            }
            if let Some(Some(mut draft)) =
                ctx.data(|d| d.get_temp::<Option<CollectionDraft>>(editor_id()))
            {
                match editor(ui, &palette, &mut draft) {
                    Some(EditorAction::Back) => {
                        ctx.data_mut(|d| d.remove::<Option<CollectionDraft>>(editor_id()));
                        return;
                    }
                    Some(EditorAction::Save) => {
                        let collection = draft.to_collection();
                        chosen = Some(ResearchAction {
                            name: collection.name.clone(),
                            kind: ResearchActionKind::SaveCollection(collection),
                        });
                    }
                    Some(EditorAction::Delete) => {
                        chosen = Some(ResearchAction {
                            name: draft.original.clone().unwrap_or_default(),
                            kind: ResearchActionKind::DeleteCollection,
                        });
                    }
                    None => {}
                }
                confirmed = chosen.is_some();
                ctx.data_mut(|d| d.insert_temp(editor_id(), Some(draft)));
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
                .research_runs_in_project()
                .map(|run| (run.name.as_str(), run.topic.as_str()));
            let mut rows = with_live_runs(rows, live);
            let mut filter = ctx
                .data(|d| d.get_temp::<Option<String>>(collection_filter_id()))
                .flatten();
            let height = ui.available_height();
            let wide = ui.available_width() >= DRAWER_COLUMN + TABLE_BESIDE_DRAWER;
            ui.horizontal_top(|ui| {
                if wide {
                    ui.allocate_ui_with_layout(
                        egui::vec2(DRAWER_COLUMN, height),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            if let Some(DrawerAction::New) =
                                drawer(ui, &palette, &collections, &rows, &mut filter)
                            {
                                ctx.data_mut(|d| {
                                    d.insert_temp(editor_id(), Some(CollectionDraft::default()));
                                });
                            }
                        },
                    );
                    ui.add_space(space::MD);
                }
                let width = ui.available_width();
                ui.allocate_ui_with_layout(
                    egui::vec2(width, height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        if !wide
                            && let Some(DrawerAction::New) =
                                compact_drawer(ui, &palette, &collections, &rows, &mut filter)
                        {
                            ctx.data_mut(|d| {
                                d.insert_temp(editor_id(), Some(CollectionDraft::default()));
                            });
                        }
                        ctx.data_mut(|d| d.insert_temp(collection_filter_id(), filter.clone()));
                        if let Some(name) = &filter {
                            if let Some(collection) = collections.iter().find(|c| &c.name == name)
                                && button(ui, &palette, ButtonKind::Text, None, EDIT_COLLECTION)
                                    .clicked()
                            {
                                ctx.data_mut(|d| {
                                    d.insert_temp(
                                        editor_id(),
                                        Some(CollectionDraft::from_collection(collection)),
                                    );
                                });
                            }
                            rows.retain(|row| row.collection.as_deref() == Some(name.as_str()));
                        }
                        let show_archived =
                            ctx.data(|d| d.get_temp::<bool>(archived_id()).unwrap_or(false));
                        let mut query =
                            ctx.data(|d| d.get_temp::<String>(query_id()).unwrap_or_default());
                        ui.horizontal(|ui| {
                            ui.allocate_ui(egui::vec2(SEARCH_WIDTH, ui.available_height()), |ui| {
                                outlined_text_field(
                                    ui,
                                    &palette,
                                    SEARCH_LABEL,
                                    &mut query,
                                    None,
                                    false,
                                );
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
                            tag_chips(ui, &palette, &rows);
                        });
                        if let Some(tag) = ctx
                            .data(|d| d.get_temp::<Option<String>>(tag_filter_id()))
                            .flatten()
                        {
                            rows.retain(|row| row.tags.contains(&tag));
                        }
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
                            chosen = table(ui, &palette, &rows, &app.research_schedules());
                        }
                    },
                );
            });
        },
        |_, ()| {},
    );
    // A row asked for an action that must be confirmed first: show the
    // confirmation in place of the table, and run nothing yet.
    if let Some(action) = chosen.take_if(|action| !confirmed && needs_confirm(&action.kind)) {
        ctx.data_mut(|d| d.insert_temp(pending_id(), Pending::new(app, action)));
    }
    // A collection saved or deleted from the editor leaves the List open.
    if chosen.as_ref().is_some_and(|action| {
        matches!(
            action.kind,
            ResearchActionKind::SaveCollection(_) | ResearchActionKind::DeleteCollection
        )
    }) {
        return chosen;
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
/// whole pipeline and overwrites the report, Delete cannot be undone, and
/// Continue starts a paid run that may take a follow-up (R-55).
fn needs_confirm(kind: &ResearchActionKind) -> bool {
    matches!(
        kind,
        ResearchActionKind::Update
            | ResearchActionKind::Continue(_)
            | ResearchActionKind::Schedule { .. }
            | ResearchActionKind::Move(_)
            | ResearchActionKind::Manage(ResearchManage::Delete)
    )
}

/// The command that the listed item `name` recorded.
fn recorded_command(app: &App, name: &str) -> Option<String> {
    let rows = app.research_list_rows()?;
    let row = rows.iter().find(|row| row.name == name)?;
    row.invocation.clone()
}

/// What the confirmation for `action` says: Update's names the command it
/// will replay, so the reader sees what will run (R-33).
fn confirm_question(app: &App, action: &ResearchAction) -> String {
    match action.kind {
        ResearchActionKind::Manage(ResearchManage::Delete) => format!(
            "Delete research/{} and everything in it? This cannot be undone.",
            action.name
        ),
        ResearchActionKind::Schedule { .. } => format!(
            "Re-run {} on a schedule? Each run replays its recorded command while \
             the app is open, and the changes are written to {}.",
            action.name,
            changes_file(recorded_command(app, &action.name).as_deref())
        ),
        ResearchActionKind::Move(_) => {
            format!("Move {} into which collection?", action.name)
        }
        ResearchActionKind::Continue(_) => format!(
            "Continue {}? A run that stopped after gathering picks up from its \
             checkpoint. Add a follow-up question to research it too.",
            action.name
        ),
        _ => match recorded_command(app, &action.name) {
            Some(line) => format!(
                "Re-run {} and overwrite its report? This replays:\n\n{line}",
                action.name
            ),
            None => format!(
                "Re-run {} and overwrite its report? It recorded no command to \
                 replay, so the update will say so.",
                action.name
            ),
        },
    }
}

/// Draw the confirmation the dialog shows in place of its table.
///
/// # Returns
///
/// The confirmed action on Confirm; `None` while it waits, or after Back
/// (which returns to the table).
fn confirm(
    ui: &mut egui::Ui,
    palette: &Palette,
    mut pending: Pending,
    collections: &[Collection],
) -> Option<ResearchAction> {
    let continuing = matches!(pending.action.kind, ResearchActionKind::Continue(_));
    let scheduling = matches!(pending.action.kind, ResearchActionKind::Schedule { .. });
    let moving = matches!(pending.action.kind, ResearchActionKind::Move(_));
    // The cadence can change below; the warning follows in the next frame.
    let warning = scheduling.then(|| pending.span_warning()).flatten();
    // The question scrolls in the room above Back and Confirm: a long
    // recorded command must not push the buttons out of the window.
    let field_room = if continuing {
        crate::material::text_field::HEIGHT + space::MD
    } else if scheduling {
        let form = 2.0 * (crate::material::button::HEIGHT + space::MD);
        // Two lines for the warning.
        form + warning
            .as_ref()
            .map_or(0.0, |_| 3.0f32.mul_add(text_size::SMALL, space::MD))
    } else if moving {
        // A dense row each for No collection and every collection.
        #[allow(clippy::cast_precision_loss)] // a handful of collections
        let rows = (collections.len() + 1) as f32;
        rows.mul_add(crate::material::list::DENSE_HEIGHT, space::MD)
    } else {
        0.0
    };
    let question_height =
        (ui.available_height() - crate::material::button::HEIGHT - space::MD - field_room).max(0.0);
    egui::ScrollArea::vertical()
        .id_salt("codemason_research_list_confirm")
        .max_height(question_height)
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(&pending.question)
                    .size(text_size::BODY)
                    .color(rgb(palette.m3.on_surface)),
            );
        });
    ui.add_space(space::MD);
    if continuing {
        let before = pending.follow_up.clone();
        outlined_text_field(
            ui,
            palette,
            FOLLOW_UP_LABEL,
            &mut pending.follow_up,
            None,
            false,
        );
        if pending.follow_up != before {
            ui.ctx()
                .data_mut(|d| d.insert_temp(pending_id(), pending.clone()));
        }
        ui.add_space(space::MD);
    }
    if scheduling {
        let before = (
            pending.cadence,
            pending.changes_only,
            pending.custom.clone(),
        );
        let labels: Vec<&str> = CADENCES
            .iter()
            .map(|(label, _)| *label)
            .chain(std::iter::once(CUSTOM_CADENCE))
            .collect();
        segmented_buttons(ui, palette, &labels, &mut pending.cadence);
        ui.add_space(space::MD);
        if pending.cadence == CADENCES.len() {
            let preview = schedule_preview(&pending.custom);
            let (supporting, error) = match &preview {
                Ok(next) => (next.clone(), false),
                Err(_) if pending.custom.trim().is_empty() => (CUSTOM_HINT.to_string(), false),
                Err(e) => (e.clone(), true),
            };
            outlined_text_field(
                ui,
                palette,
                CUSTOM_SCHEDULE_LABEL,
                &mut pending.custom,
                Some(&supporting),
                error,
            );
            ui.add_space(space::MD);
        }
        if let Some(warning) = &warning {
            material_hint(ui, palette, warning);
            ui.add_space(space::MD);
        }
        if checkbox(ui, palette, pending.changes_only, NOTIFY_CHANGES_LABEL).clicked() {
            pending.changes_only = !pending.changes_only;
        }
        if (
            pending.cadence,
            pending.changes_only,
            pending.custom.clone(),
        ) != before
        {
            ui.ctx()
                .data_mut(|d| d.insert_temp(pending_id(), pending.clone()));
        }
        ui.add_space(space::MD);
    }
    if moving {
        let before = pending.target.clone();
        move_picker(ui, palette, collections, &mut pending.target);
        if pending.target != before {
            ui.ctx()
                .data_mut(|d| d.insert_temp(pending_id(), pending.clone()));
        }
        ui.add_space(space::MD);
    }
    let mut chosen = None;
    ui.horizontal(|ui| {
        if button(ui, palette, ButtonKind::Text, None, BACK_LABEL).clicked() {
            ui.ctx().data_mut(|d| d.remove::<Pending>(pending_id()));
        }
        // A custom schedule the scheduler would refuse cannot be confirmed.
        let ready = !scheduling
            || pending.cadence < CADENCES.len()
            || schedule_preview(&pending.custom).is_ok();
        let confirmed = ui
            .add_enabled_ui(ready, |ui| {
                button(ui, palette, ButtonKind::Filled, None, CONFIRM_LABEL).clicked()
            })
            .inner;
        if confirmed {
            let mut action = pending.action.clone();
            if continuing {
                let follow_up = pending.follow_up.trim();
                action.kind =
                    ResearchActionKind::Continue((!follow_up.is_empty()).then(|| follow_up.into()));
            }
            if scheduling {
                action.kind = ResearchActionKind::Schedule {
                    cadence: pending.schedule(),
                    notify_always: !pending.changes_only,
                };
            }
            if moving {
                action.kind = ResearchActionKind::Move(pending.target.clone());
            }
            chosen = Some(action);
        }
    });
    chosen
}

/// Draw a filter chip for each tag the listed items carry (gap G6); a
/// chosen chip keeps only the items with that tag.
fn tag_chips(ui: &mut egui::Ui, palette: &Palette, rows: &[ResearchRow]) {
    let chosen = ui
        .ctx()
        .data(|d| d.get_temp::<Option<String>>(tag_filter_id()))
        .flatten();
    // The chosen tag keeps its chip even when no listed item carries it (a
    // collection switch), or the filter would hide every row with no way to
    // clear it.
    let mut tags: Vec<&str> = rows
        .iter()
        .flat_map(|row| row.tags.iter().map(String::as_str))
        .chain(chosen.as_deref())
        .collect();
    tags.sort_unstable();
    tags.dedup();
    for tag in tags {
        let on = chosen.as_deref() == Some(tag);
        if chip(ui, palette, ChipKind::Filter { selected: on }, None, tag).clicked() {
            let next = (!on).then(|| tag.to_string());
            ui.ctx().data_mut(|d| d.insert_temp(tag_filter_id(), next));
        }
    }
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
/// The columns share the dialog's width (R-43), and the rows take the height
/// the dialog's body has left under the heading, so View and each row's menu
/// stay inside the dialog at the smallest window the shell runs in. Only a
/// window too narrow for every column's floor (a large zoom) is wider than
/// the table's room, and then the table scrolls sideways - heading and rows
/// together, so a heading never sits over another column's values.
///
/// # Arguments
///
/// * `ui` - the dialog's body, bounded to the room it has.
/// * `palette` - the colours.
/// * `rows` - the items to draw, in the order they are listed.
///
/// # Returns
///
/// The action a row's buttons asked for this frame, if any.
fn table(
    ui: &mut egui::Ui,
    palette: &Palette,
    rows: &[ResearchRow],
    schedules: &[(String, String)],
) -> Option<ResearchAction> {
    let mut chosen = None;
    let widths = column_widths(&TABLE_COLUMNS, ui.available_width());
    // The room under the heading row, less a sideways scroll bar's.
    let rows_height = (ui.available_height() - HEADER_HEIGHT - space::SM).max(0.0);
    let (sort, ascending) = ui.ctx().data(|d| {
        d.get_temp::<(ResearchSort, bool)>(sort_id())
            .unwrap_or(DEFAULT_SORT)
    });
    let current = SORTS
        .iter()
        .position(|key| *key == sort)
        .map(|column| TableSort { column, ascending });
    egui::ScrollArea::horizontal()
        .id_salt("codemason_research_list_columns")
        .show(ui, |ui| {
            if let Some(key) = table_header(ui, palette, &TABLE_COLUMNS, &widths, current)
                .and_then(|column| SORTS.get(column).copied())
            {
                // A second click on the sorted column reverses it; a new
                // column starts in its natural direction (A to Z, newest
                // first for Updated).
                let next = if key == sort {
                    (key, !ascending)
                } else {
                    (key, key != ResearchSort::Updated)
                };
                ui.ctx().data_mut(|d| d.insert_temp(sort_id(), next));
            }
            // Only the rows in view are laid out (R-27).
            table_rows(
                ui,
                "codemason_research_list_rows",
                rows_height,
                rows.len(),
                |ui, index| {
                    let schedule = rows.get(index).and_then(|row| {
                        schedules
                            .iter()
                            .find(|(name, _)| *name == row.name)
                            .map(|(_, due)| due.as_str())
                    });
                    if let Some(row) = rows.get(index)
                        && let Some(action) = item_row(ui, palette, row, schedule, &widths)
                    {
                        chosen = Some(action);
                    }
                },
            );
        });
    chosen
}

/// Draw one item's row.
///
/// # Arguments
///
/// * `ui` - the table's ui.
/// * `palette` - the colours.
/// * `row` - the item to draw.
/// * `schedule` - when the item's scheduled update next runs, if it has one.
/// * `widths` - the columns' widths.
///
/// # Returns
///
/// The action the row's buttons asked for this frame, if any.
fn item_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    row: &ResearchRow,
    schedule: Option<&str>,
    widths: &[f32],
) -> Option<ResearchAction> {
    // One id per row, so two rows' buttons never share a widget id.
    ui.push_id(&row.name, |ui| {
        let mut chosen = None;
        let content = rgb(palette.m3.on_surface);
        let supporting = rgb(palette.m3.on_surface_variant);
        table_row(ui, palette, widths, false, |ui, column| match column {
            0 => {
                ui.add(egui::Label::new(egui::RichText::new(&row.name).color(content)).truncate());
            }
            1 => {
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
            }
            2 => {
                // A scheduled item says when it next updates under its status.
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    badge(ui, palette, status_tone(&row.status), &row.status);
                    if let Some(due) = schedule {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(due)
                                    .size(text_size::SMALL)
                                    .color(supporting),
                            )
                            .truncate(),
                        );
                    }
                });
            }
            3 => {
                ui.add(
                    egui::Label::new(egui::RichText::new(row.updated()).color(supporting))
                        .truncate(),
                );
            }
            _ => {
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
                if let Some(kind) = row_menu(ui, palette, row, schedule.is_some()) {
                    chosen = Some(ResearchAction {
                        kind,
                        name: row.name.clone(),
                    });
                }
            }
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
fn row_menu(
    ui: &mut egui::Ui,
    palette: &Palette,
    row: &ResearchRow,
    scheduled: bool,
) -> Option<ResearchActionKind> {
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
    let mut entries: Vec<(String, ResearchActionKind)> = Vec::new();
    if let Some(deck) = &row.deck {
        entries.push((
            VIEW_DECK_LABEL.to_string(),
            ResearchActionKind::ViewDeck(deck.clone()),
        ));
    }
    entries.push((
        OPEN_FOLDER_LABEL.to_string(),
        ResearchActionKind::OpenFolder,
    ));
    entries.push((COPY_PATH_LABEL.to_string(), ResearchActionKind::CopyPath));
    // A running item is changed by its run; managing it now would race it.
    if !running && row.status != STATUS_UNREADABLE {
        // A report that can be read can be exported.
        entries.extend(
            codemason_app_core::app::research_menu::ExportFormat::ALL
                .into_iter()
                .map(|format| {
                    (
                        format!("{EXPORT_AS_LABEL} {}", format.label()),
                        ResearchActionKind::Export(format),
                    )
                }),
        );
        entries.push((UPDATE_LABEL.to_string(), ResearchActionKind::Update));
        entries.push((MOVE_LABEL.to_string(), ResearchActionKind::Move(None)));
        if row.status != "archived" {
            entries.push((
                SCHEDULE_LABEL.to_string(),
                ResearchActionKind::Schedule {
                    cadence: String::new(),
                    notify_always: false,
                },
            ));
        }
        // An archived item is unarchived before it is worked on again.
        if row.status != "archived" {
            entries.push((
                CONTINUE_LABEL.to_string(),
                ResearchActionKind::Continue(None),
            ));
        }
        if row.status == "archived" {
            entries.push((
                UNARCHIVE_LABEL.to_string(),
                ResearchActionKind::Manage(ResearchManage::Unarchive),
            ));
        } else {
            entries.push((
                ARCHIVE_LABEL.to_string(),
                ResearchActionKind::Manage(ResearchManage::Archive),
            ));
        }
    }
    if scheduled {
        entries.push((UNSCHEDULE_LABEL.to_string(), ResearchActionKind::Unschedule));
    }
    if !running {
        entries.push((
            DELETE_LABEL.to_string(),
            ResearchActionKind::Manage(ResearchManage::Delete),
        ));
    }
    egui::Popup::menu(&response)
        .width(MENU_WIDTH)
        .frame(menu_frame(palette))
        .show(|ui| {
            let mut picked = None;
            // The entries are higher than a small window. The area asks for the whole
            // room, or it would settle for what is left below the button.
            let edge = SURFACE_PADDING + space::SM;
            let room = ui.ctx().content_rect().height() - edge - edge;
            egui::ScrollArea::vertical()
                .max_height(room)
                .min_scrolled_height(room)
                .show(ui, |ui| {
                    for (label, kind) in entries {
                        if menu_item(ui, palette, None, &label, None).clicked() {
                            picked = Some(kind);
                        }
                    }
                });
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
