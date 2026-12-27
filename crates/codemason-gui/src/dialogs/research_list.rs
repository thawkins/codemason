//! The Research menu's List dialog: the project's research items as a
//! scrollable table, with a **View** button and a row menu against each.
//!
//! # Run management (R-32 to R-34)
//!
//! **View** is the row's one button. Everything else is in its row menu
//! ([`MORE_LABEL`]): View deck (when the item has a `DECK-*.md`), Open folder,
//! Copy path, Update, Track changes, Continue, Archive or Unarchive, and Delete.
//! Track changes is there for a finished report that no run is working on: it
//! turns the item into a tracker, and says first what that means. Update
//! re-runs the whole pipeline and overwrites the report, and Delete cannot be
//! undone, so both first turn the dialog into a confirmation - Update's shows
//! the command it will replay - and run only on its confirm button. Continue
//! (R-55) asks the same way, with a field for an optional follow-up question.
//!
//! A chip for each type keeps the items of that type; several can be on, and none
//! means every type. The chips work together with the search, the tags and the
//! collection, and stay as they are when the rows are read again. When nothing is
//! left the dialog says which filters did that, and [`CLEAR_FILTERS_LABEL`] clears them.
//! The chips stand on one line that scrolls sideways, so that a project with many
//! tags keeps the room for its rows.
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
//! per item: its name, title, type, status (a Material badge) and the day it was
//! last written, then the two actions. A tracker has the counts of its last
//! edition under its type. Below 660 points the name moves under the
//! title, where the topic was: that leaves room for the type and keeps the sort by
//! date. Only a window narrower than the smallest one scrolls the table sideways.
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
    ResearchKind, ResearchManage, ResearchRow, ResearchSort, STATUS_RUNNING, STATUS_UNREADABLE,
    kind_name, search_and_sort, shown_tag, with_live_runs,
};
use codemason_app_core::app::research_schedule::{
    CADENCES, changes_file, form_span_warning, schedule_preview,
};
use egui::Id;

use crate::dialogs::research_collections::{
    CollectionDraft, DrawerAction, EDIT_COLLECTION, EditorAction, MOVE_LABEL, compact_drawer,
    drawer, editor, move_picker,
};

use crate::dialogs::research_create::DORMANT_BAR;
use crate::dialogs::{Headline, material_hint, material_modal_framed};
use crate::icons::Icon;
use crate::material::badge::{BadgeTone, badge};
use crate::material::button::{ButtonKind, button};
use crate::material::checkbox::checkbox;
use crate::material::chip::{ChipKind, chip, filter_chip_capped};
use crate::material::feedback::linear_progress;
use crate::material::icon_button::{IconButtonKind, icon_button};
use crate::material::menu::{SURFACE_PADDING, menu_frame, menu_item};
use crate::material::segmented::segmented_buttons;
use crate::material::table::{
    self, HEADER_HEIGHT, TableColumn, TableSort, column_widths, table_header, table_row, table_rows,
};
use crate::material::text_field::{field_id, outlined_text_field};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, palette_for, rgb};

/// Title of the dialog, also its accessible name.
pub const RESEARCH_LIST_TITLE: &str = "Research items";

/// The row menu entry that re-runs the item, as `/research update` does,
/// after a confirmation (R-33).
pub const UPDATE_LABEL: &str = "Update";

/// The row menu entry that turns a finished report into a tracker, as
/// `/research update <name> --type track` does, after a confirmation.
pub const TRACK_LABEL: &str = "Track changes";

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

/// The schedule form's checkbox: alert only when something changes.
pub const NOTIFY_CHANGES_LABEL: &str = "Only notify when something changes";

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

/// The button that takes the filters off a list in which nothing is left.
pub const CLEAR_FILTERS_LABEL: &str = "Clear filters";

/// The widest chip of a tag or a collection, in points.
pub(super) const CHIP_WIDTH: f32 = 160.0;

/// What a chip grows by when it is chosen, and a little more, in points.
const CHECK_ROOM: f32 = 24.0;

/// The chips that keep the items of a type.
pub const TYPE_CHIPS: [(ResearchKind, &str); 3] = [
    (ResearchKind::Report, "Reports"),
    (ResearchKind::Compare, "Comparisons"),
    (ResearchKind::Track, "Trackers"),
];

/// Label of the List's search field (R-35).
pub const SEARCH_LABEL: &str = "Search research items";

/// Accessible name prefix of a sortable column heading (R-35); the table
/// component names every sortable heading this way.
pub const SORT_BY_LABEL: &str = crate::material::table::SORT_BY_LABEL;

/// The status of an archived item.
const ARCHIVED: &str = "archived";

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

/// The narrowest table that has a column for the name. A narrower one has the name
/// under the title.
const WIDE_TABLE: f32 = TABLE_BESIDE_DRAWER;

/// A column of the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Column {
    /// The item's name.
    Name,
    /// Its title, with the topic or the name below.
    Title,
    /// Its type, with a tracker's last counts below.
    Type,
    /// Its status, with its next scheduled update below.
    Status,
    /// The day it was last written.
    Updated,
    /// View and the row's menu.
    Actions,
}

/// The columns of a table of at least [`WIDE_TABLE`] points.
const WIDE_COLUMNS: [Column; 6] = [
    Column::Name,
    Column::Title,
    Column::Type,
    Column::Status,
    Column::Updated,
    Column::Actions,
];

/// The columns of a narrower table.
const NARROW_COLUMNS: [Column; 5] = [
    Column::Title,
    Column::Type,
    Column::Status,
    Column::Updated,
    Column::Actions,
];

impl Column {
    /// The key that its heading sorts by.
    const fn sort(self) -> Option<ResearchSort> {
        match self {
            Self::Name => Some(ResearchSort::Name),
            Self::Title => Some(ResearchSort::Title),
            Self::Type => Some(ResearchSort::Type),
            Self::Status => Some(ResearchSort::Status),
            Self::Updated => Some(ResearchSort::Updated),
            Self::Actions => None,
        }
    }

    /// Its heading and widths (R-41, R-43): a share of the room over a floor, so a
    /// narrow window narrows every column instead of pushing the actions out of
    /// the dialog. The title takes the largest share. The floor of the type holds
    /// a tracker's counts, and the actions are as wide as their buttons.
    const fn layout(self) -> TableColumn<'static> {
        let (label, share, min_width) = match self {
            Self::Name => ("Name", 1.0, 88.0),
            Self::Title => ("Title", 4.0, 96.0),
            Self::Type => ("Type", 0.5, 104.0),
            Self::Status => ("Status", 0.5, 92.0),
            Self::Updated => ("Updated", 0.0, 84.0),
            Self::Actions => ("", 0.0, 136.0),
        };
        TableColumn {
            label,
            share,
            min_width,
            sortable: self.sort().is_some(),
        }
    }
}

/// What a row's button or menu entry does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResearchActionKind {
    /// Re-run the item, as `/research update <name>` does (confirmed).
    Update,
    /// Turn the finished report into a tracker, as `/research update <name>
    /// --type track` does (confirmed).
    Track {
        /// The item's folder when it was asked for, so that a window which has
        /// moved to another project does not start an item of the same name there.
        folder: std::path::PathBuf,
    },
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
    /// after every run rather than only when something changes.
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
    /// The schedule form's "only notify when something changes" box.
    changes_only: bool,
    /// The move picker's choice (gap G6); `None` is No collection.
    target: Option<String>,
    /// The item's folder, which Track changes hands on.
    folder: std::path::PathBuf,
}

impl Pending {
    /// `action`, waiting to be confirmed.
    fn new(app: &App, action: ResearchAction) -> Self {
        Self {
            question: confirm_question(app, &action),
            invocation: recorded_command(app, &action.name),
            // Where its row was read, and not where the window is by now.
            folder: app
                .research_list_root()
                .map(|root| root.join(&action.name))
                .unwrap_or_default(),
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
        form_span_warning(self.invocation.as_deref()?, &self.schedule())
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

/// The egui memory slot of the types whose chips are on.
fn type_filter_id() -> Id {
    Id::unique("codemason_research_list_type_filter")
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

/// Close the dialog without doing anything, as Escape does.
pub(super) fn close(ctx: &egui::Context) {
    ctx.data_mut(|d| {
        d.remove::<()>(state_id());
        d.remove::<Pending>(pending_id());
    });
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
        ARCHIVED => BadgeTone::Neutral,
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
                .map(|run| (run.name.as_str(), run.topic.as_str(), run.kind));
            let mut rows = with_live_runs(rows, live);
            // A scheduled update has no card, but holds its item.
            for row in &mut rows {
                if app.research_claimed().contains(&row.name) {
                    row.status = STATUS_RUNNING.to_string();
                }
            }
            let has_items = !rows.is_empty();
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
                        let mut edit = false;
                        if !wide {
                            match compact_drawer(ui, &palette, &collections, &rows, &mut filter) {
                                Some(DrawerAction::New) => ctx.data_mut(|d| {
                                    d.insert_temp(editor_id(), Some(CollectionDraft::default()));
                                }),
                                Some(DrawerAction::Edit) => edit = true,
                                None => {}
                            }
                        }
                        ctx.data_mut(|d| d.insert_temp(collection_filter_id(), filter.clone()));
                        if let Some(name) = &filter {
                            if let Some(collection) = collections.iter().find(|c| &c.name == name)
                                && (edit
                                    || wide
                                        && button(
                                            ui,
                                            &palette,
                                            ButtonKind::Text,
                                            None,
                                            EDIT_COLLECTION,
                                        )
                                        .clicked())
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
                        let (mut query, mut types, mut show_archived) = ctx.data(|d| {
                            (
                                d.get_temp::<String>(query_id()).unwrap_or_default(),
                                d.get_temp::<Vec<ResearchKind>>(type_filter_id())
                                    .unwrap_or_default(),
                                d.get_temp::<bool>(archived_id()).unwrap_or(false),
                            )
                        });
                        if wide {
                            // Room for the field's label, which stands on its border.
                            ui.add_space(space::SM);
                        }
                        ui.scope(|ui| {
                            ui.set_max_width(SEARCH_WIDTH.min(ui.available_width()));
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
                        chip_line(ui, "codemason_research_list_chips", |ui| {
                            type_chips(ui, &palette, &mut types);
                            let kind = ChipKind::Filter {
                                selected: show_archived,
                            };
                            let archived = chip(ui, &palette, kind, None, SHOW_ARCHIVED_LABEL);
                            if follow_chip(&archived).clicked() {
                                show_archived = !show_archived;
                            }
                            tag_chips(ui, &palette, &rows);
                        });
                        let tag = ctx
                            .data(|d| d.get_temp::<Option<String>>(tag_filter_id()))
                            .flatten();
                        let columns = columns_for(ui.available_width());
                        let (sort, ascending) = shown_sort(ctx, columns);
                        ctx.data_mut(|d| {
                            d.insert_temp(query_id(), query.clone());
                            d.insert_temp(type_filter_id(), types.clone());
                            d.insert_temp(archived_id(), show_archived);
                        });
                        rows.retain(|row| {
                            (types.is_empty() || types.contains(&row.kind))
                                && tag.as_ref().is_none_or(|tag| row.tags.contains(tag))
                        });
                        search_and_sort(&mut rows, &query, sort, ascending);
                        let found = rows.len();
                        if !show_archived {
                            rows.retain(|row| row.status != ARCHIVED);
                        }
                        if !has_items {
                            material_hint(ui, &palette, NOTHING_TO_SHOW);
                        } else if rows.is_empty() {
                            let why =
                                why_empty(&types, filter.as_deref(), tag.as_deref(), &query, found);
                            material_hint(ui, &palette, &why);
                            ui.add_space(space::SM);
                            let filtered = !types.is_empty()
                                || filter.is_some()
                                || tag.is_some()
                                || !query.trim().is_empty();
                            if filtered
                                && button(
                                    ui,
                                    &palette,
                                    ButtonKind::Tonal,
                                    None,
                                    CLEAR_FILTERS_LABEL,
                                )
                                .clicked()
                            {
                                clear_filters(ctx);
                            }
                        } else {
                            chosen = table(ui, &palette, &rows, &app.research_schedules(), columns);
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
        self::close(ctx);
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
            | ResearchActionKind::Track { .. }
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
        ResearchActionKind::Track { .. } if recorded_command(app, &action.name).is_none() => {
            format!(
                "{} recorded no command, so it cannot become a tracker. Create a tracker under \
                 a new name instead.",
                action.name
            )
        }
        ResearchActionKind::Track { .. } => format!(
            "Turn the report {} into a tracker?\n\n\
             First you check what to watch. The run then searches the web and writes a \
             newsletter of what changed since the report. The report is kept, and until the \
             newsletter is written the item stays a report.\n\n\
             After that, Update and schedules run the tracker. It cannot be turned back into a \
             report. Options that only a report has are left out, and the run's log names them.",
            action.name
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
    let tracking = matches!(pending.action.kind, ResearchActionKind::Track { .. });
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
        // Nor can a report that has no command to make a tracker of.
        let ready = if scheduling {
            pending.cadence < CADENCES.len() || schedule_preview(&pending.custom).is_ok()
        } else {
            !tracking || pending.invocation.is_some()
        };
        let confirmed = ui
            .add_enabled_ui(ready, |ui| {
                button(ui, palette, ButtonKind::Filled, None, CONFIRM_LABEL).clicked()
            })
            .inner
            && !crate::dialogs::is_multiple_click(ui.ctx());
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
            if tracking {
                action.kind = ResearchActionKind::Track {
                    folder: pending.folder.clone(),
                };
            }
            chosen = Some(action);
        }
    });
    chosen
}

/// Draw `chips` on one line, and the space below them. When they are wider than the
/// dialog the line scrolls sideways, with its bar in that space, so the table below
/// has the same room whatever the number of chips. `id_salt` is the line's own.
pub(super) fn chip_line(ui: &mut egui::Ui, id_salt: &str, chips: impl FnOnce(&mut egui::Ui)) {
    ui.scope(|ui| {
        // An ordinary wheel moves the line too.
        ui.style_mut().always_scroll_the_only_direction = true;
        ui.spacing_mut().scroll.dormant_handle_opacity = DORMANT_BAR;
        egui::ScrollArea::horizontal()
            .id_salt(id_salt)
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        chips(ui);
                        ui.add_space(CHECK_ROOM);
                    });
                    ui.add_space(space::SM);
                });
            });
    });
}

/// Scroll to `widget` when the keyboard moves to it: egui does not do that itself.
fn follow_focus(widget: &egui::Response) -> &egui::Response {
    if widget.gained_focus() {
        widget.scroll_to_me(None);
    }
    widget
}

/// Scroll to `chip` when the keyboard moves to it or it is chosen, with room for the
/// check mark that makes it wider from the next frame on.
pub(super) fn follow_chip(chip: &egui::Response) -> &egui::Response {
    if chip.gained_focus() || chip.clicked() {
        let mut wider = chip.clone();
        wider.rect.max.x += CHECK_ROOM;
        wider.scroll_to_me(None);
    }
    chip
}

/// Draw a filter chip for each type. Any number of `types` can be chosen.
fn type_chips(ui: &mut egui::Ui, palette: &Palette, types: &mut Vec<ResearchKind>) {
    for (kind, label) in TYPE_CHIPS {
        let selected = types.contains(&kind);
        let chip = chip(ui, palette, ChipKind::Filter { selected }, None, label);
        if follow_chip(&chip).clicked() {
            if selected {
                types.retain(|chosen| *chosen != kind);
            } else {
                types.push(kind);
            }
        }
    }
}

/// Why no item is listed though the project has some: the filters that are on, and
/// the `archived` items that they leave and that are hidden.
fn why_empty(
    types: &[ResearchKind],
    collection: Option<&str>,
    tag: Option<&str>,
    query: &str,
    archived: usize,
) -> String {
    /// The most of the searched text and of the tag that is repeated, in characters.
    const REPEATED: usize = 60;
    let cut = |text: &str| {
        let start: String = text.chars().take(REPEATED).collect();
        let dots = if start.len() < text.len() { "..." } else { "" };
        format!("{start}{dots}")
    };
    let chosen = TYPE_CHIPS.iter().filter(|(kind, _)| types.contains(kind));
    let chosen: Vec<String> = chosen.map(|(_, label)| label.to_lowercase()).collect();
    let mut what = match chosen.as_slice() {
        [one] => one.clone(),
        [first, second] => format!("{first} or {second}"),
        _ => "items".to_string(),
    };
    if let Some(name) = collection {
        what.push_str(&format!(" in the collection \"{name}\""));
    }
    if let Some(tag) = tag {
        what.push_str(&format!(" with the tag \"{}\"", cut(&shown_tag(tag))));
    }
    let query = query.trim();
    let mut why = if !query.is_empty() {
        let query = cut(query);
        if archived == 0 {
            format!("No {what} match \"{query}\".")
        } else {
            format!("No {what} matching \"{query}\" are shown.")
        }
    } else if what == "items" {
        return format!("Every item is archived. Turn on {SHOW_ARCHIVED_LABEL} to see them.");
    } else if archived == 0 {
        format!("There are no {what}.")
    } else {
        format!("No {what} are shown.")
    };
    match archived {
        0 => {}
        1 => why.push_str(&format!(
            " 1 archived item matches: turn on {SHOW_ARCHIVED_LABEL} to see it."
        )),
        many => why.push_str(&format!(
            " {many} archived items match: turn on {SHOW_ARCHIVED_LABEL} to see them."
        )),
    }
    why
}

/// Take the filters off, and leave the keyboard on the search: the button that did
/// it is gone. Show archived stays as it is, because it adds items.
fn clear_filters(ctx: &egui::Context) {
    ctx.data_mut(|d| {
        d.insert_temp(query_id(), String::new());
        d.insert_temp(type_filter_id(), Vec::<ResearchKind>::new());
        d.insert_temp(tag_filter_id(), None::<String>);
        d.insert_temp(collection_filter_id(), None::<String>);
    });
    ctx.memory_mut(|memory| memory.request_focus(field_id(SEARCH_LABEL)));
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
        let chip = filter_chip_capped(ui, palette, on, &shown_tag(tag), CHIP_WIDTH);
        if follow_chip(&chip).clicked() {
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

/// The columns of a table of `width` points.
fn columns_for(width: f32) -> &'static [Column] {
    if width < WIDE_TABLE {
        &NARROW_COLUMNS
    } else {
        &WIDE_COLUMNS
    }
}

/// The chosen sort, or the one the List opens with while `columns` do not have the
/// chosen column: an order that no heading shows could not be explained or changed.
fn shown_sort(ctx: &egui::Context, columns: &[Column]) -> (ResearchSort, bool) {
    ctx.data(|d| d.get_temp::<(ResearchSort, bool)>(sort_id()))
        .filter(|(sort, _)| columns.iter().any(|column| column.sort() == Some(*sort)))
        .unwrap_or(DEFAULT_SORT)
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
/// * `schedules` - when each scheduled item next runs.
/// * `columns` - the columns to draw.
///
/// # Returns
///
/// The action a row's buttons asked for this frame, if any.
fn table(
    ui: &mut egui::Ui,
    palette: &Palette,
    rows: &[ResearchRow],
    schedules: &[(String, String)],
    columns: &[Column],
) -> Option<ResearchAction> {
    let mut chosen = None;
    let layout: Vec<TableColumn<'_>> = columns.iter().map(|column| column.layout()).collect();
    let widths = column_widths(&layout, ui.available_width());
    // The room under the heading row, less a sideways scroll bar's.
    let rows_height = (ui.available_height() - HEADER_HEIGHT - space::SM).max(0.0);
    let (sort, ascending) = shown_sort(ui.ctx(), columns);
    let current = columns
        .iter()
        .position(|column| column.sort() == Some(sort))
        .map(|column| TableSort { column, ascending });
    egui::ScrollArea::horizontal()
        .id_salt("codemason_research_list_columns")
        .show(ui, |ui| {
            if let Some(key) = table_header(ui, palette, &layout, &widths, current)
                .and_then(|column| columns.get(column)?.sort())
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
                        && let Some(action) = item_row(ui, palette, row, schedule, columns, &widths)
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
/// * `columns` - the columns to draw.
/// * `widths` - their widths.
///
/// # Returns
///
/// The action the row's buttons asked for this frame, if any.
fn item_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    row: &ResearchRow,
    schedule: Option<&str>,
    columns: &[Column],
    widths: &[f32],
) -> Option<ResearchAction> {
    // One id per row, so two rows' buttons never share a widget id.
    ui.push_id(&row.name, |ui| {
        let mut chosen = None;
        let content = rgb(palette.m3.on_surface);
        let supporting = rgb(palette.m3.on_surface_variant);
        let has_name = columns.contains(&Column::Name);
        table_row(ui, palette, widths, false, |ui, at| match columns.get(at) {
            None => {}
            Some(Column::Name) => {
                ui.add(egui::Label::new(egui::RichText::new(&row.name).color(content)).truncate());
            }
            Some(Column::Title) => {
                // The topic (R-35), or the name when it has no column.
                let topic = !row.topic.is_empty() && row.topic != row.title;
                let below = if has_name {
                    topic.then_some(row.topic.as_str())
                } else {
                    Some(row.name.as_str())
                };
                two_lines(ui, supporting, below, |ui| {
                    let title = egui::RichText::new(&row.title).color(content);
                    ui.add(egui::Label::new(title).truncate());
                });
            }
            Some(Column::Type) => {
                two_lines(ui, supporting, row.counts.as_deref(), |ui| {
                    let kind = egui::RichText::new(kind_name(row.kind)).color(content);
                    ui.add(egui::Label::new(kind).truncate());
                });
            }
            Some(Column::Status) => {
                // A scheduled item says when it next updates under its status.
                two_lines(ui, supporting, schedule, |ui| {
                    badge(ui, palette, status_tone(&row.status), &row.status);
                });
            }
            Some(Column::Updated) => {
                ui.add(
                    egui::Label::new(egui::RichText::new(row.updated()).color(supporting))
                        .truncate(),
                );
            }
            Some(Column::Actions) => {
                // View is the row's one button (R-33); a row with no report
                // to open (unreadable, or running before its first write)
                // draws it disabled.
                let readable = row.status != STATUS_UNREADABLE && !row.created_at.is_empty();
                let view = ui
                    .add_enabled_ui(readable, |ui| named(ui, palette, VIEW_LABEL, &row.name))
                    .inner;
                table::follow_focus(ui, &view);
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

/// Draw `first` in a cell, with `below` as supporting text under it. One line or
/// two, they stand in the middle of the row, as the other cells do.
fn two_lines(
    ui: &mut egui::Ui,
    supporting: egui::Color32,
    below: Option<&str>,
    first: impl FnOnce(&mut egui::Ui),
) {
    let Some(below) = below else {
        first(ui);
        return;
    };
    let font = egui::FontId::proportional(text_size::SMALL);
    let body = ui.text_style_height(&egui::TextStyle::Body);
    let lines = body + ui.fonts_mut(|fonts| fonts.row_height(&font));
    let above = ((ui.available_height() - lines) / 2.0).max(0.0);
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.add_space(above);
        first(ui);
        let text = egui::RichText::new(below).font(font).color(supporting);
        ui.add(egui::Label::new(text).truncate());
    });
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
    table::follow_focus(ui, &response);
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
        if row.kind == ResearchKind::Report && row.status == "complete" {
            entries.push((
                TRACK_LABEL.to_string(),
                ResearchActionKind::Track {
                    folder: std::path::PathBuf::new(),
                },
            ));
        }
        entries.push((MOVE_LABEL.to_string(), ResearchActionKind::Move(None)));
        if row.status != ARCHIVED {
            entries.push((
                SCHEDULE_LABEL.to_string(),
                ResearchActionKind::Schedule {
                    cadence: String::new(),
                    notify_always: false,
                },
            ));
        }
        // An archived item is unarchived before it is worked on again.
        if row.status != ARCHIVED {
            entries.push((
                CONTINUE_LABEL.to_string(),
                ResearchActionKind::Continue(None),
            ));
        }
        if row.status == ARCHIVED {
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
            // Its bar shows while there is more than fits.
            ui.spacing_mut().scroll.dormant_handle_opacity = DORMANT_BAR;
            egui::ScrollArea::vertical()
                .max_height(room)
                .min_scrolled_height(room)
                .show(ui, |ui| {
                    for (label, kind) in entries {
                        let entry = menu_item(ui, palette, None, &label, None);
                        if follow_focus(&entry).clicked() {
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
