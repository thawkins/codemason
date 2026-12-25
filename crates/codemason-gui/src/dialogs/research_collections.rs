//! The Research List's collection parts (gap G6): the collection drawer, the
//! Collection editor page, and the Move to collection picker.
//!
//! - The drawer, left of the table, lists **All research** and each
//!   collection with its item count; choosing one filters the table.
//!   **+ New collection** opens the editor on a blank collection.
//! - The editor page takes the table's place: name (fixed once saved),
//!   instructions, pinned sources (an editable list of URLs and file paths) and the
//!   four run defaults. **Save collection** and **Delete collection** are
//!   handed to the shell as list actions; **Back** returns to the table.
//! - The move picker lists the collections and **No collection** for the
//!   row menu's **Move to collection...** confirmation.
//!
//! Dependencies: `codemason-app-core` (the collection type, the rows), `egui`,
//! and this crate's Material sheet, list, text field and button components.

use codemason_app_core::app::research_collection::{Collection, CollectionDefaults};
use codemason_app_core::app::research_menu::ResearchRow;

use crate::dialogs::research_list::{CHIP_WIDTH, chip_line, follow_chip};
use crate::material::button::{ButtonKind, button};
use crate::material::chip::{ChipKind, focusable_chip_dense};
use crate::material::editable::editable_lines;
use crate::material::list::dense_item_option;
use crate::material::sheet::{drawer_item_with_count, sheet_frame};
use crate::material::text_field::{outlined_text_area, outlined_text_field};
use crate::metrics::space;
use crate::palette::Palette;

/// The drawer entry that shows every item.
pub const ALL_RESEARCH: &str = "All research";

/// The drawer button that opens the editor on a new collection.
pub const NEW_COLLECTION: &str = "+ New collection";

/// The button over the table, or the chip in a narrow window, that edits the chosen
/// collection.
pub const EDIT_COLLECTION: &str = "Edit collection";

/// The row menu entry that moves an item.
pub const MOVE_LABEL: &str = "Move to collection...";

/// The move picker's entry that takes an item out of its collection.
pub const NO_COLLECTION: &str = "No collection";

/// The editor's name field.
pub const NAME_FIELD: &str = "Collection name";

/// The editor's instructions field.
pub const INSTRUCTIONS_FIELD: &str = "Instructions for every run";

/// The label of each pinned source row: row `n` is `"Pinned source n"`.
pub const PINNED_FIELD: &str = "Pinned source";

/// The label of the field that pins another source.
pub const ADD_PINNED: &str = "Pin a URL or file path";

/// The tallest the pinned source rows grow before they scroll, in points.
const PINNED_HEIGHT: f32 = 168.0;

/// The editor's save button.
pub const SAVE_COLLECTION: &str = "Save collection";

/// The editor's delete button.
pub const DELETE_COLLECTION: &str = "Delete collection";

/// The editor's back button.
pub const EDITOR_BACK: &str = "Back to the list";

/// The drawer's width, in points.
pub const DRAWER_WIDTH: f32 = 220.0;

/// The labels of the four default fields, in the order they are drawn.
pub const DEFAULT_FIELDS: [&str; 4] = [
    "Default depth (shallow, standard, deep)",
    "Default tier (light, full, dissertation)",
    "Default mode (tiered, supervisor, competitive)",
    "Default format (report, comparison-table, ...)",
];

/// A collection as the editor edits it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CollectionDraft {
    /// The saved collection's name; `None` for a new one.
    pub original: Option<String>,
    /// The name field.
    pub name: String,
    /// The instructions field.
    pub instructions: String,
    /// The pinned sources, one per line.
    pub pinned: String,
    /// Depth, tier, mode and format.
    pub defaults: [String; 4],
    /// Why the last save was refused, if it was.
    pub error: Option<String>,
}

impl CollectionDraft {
    /// The editor's draft of `collection`.
    #[must_use]
    pub fn from_collection(collection: &Collection) -> Self {
        let d = &collection.defaults;
        let text = |v: &Option<String>| v.clone().unwrap_or_default();
        Self {
            original: Some(collection.name.clone()),
            name: collection.name.clone(),
            instructions: collection.instructions.clone(),
            pinned: collection.pinned_sources.join("\n"),
            defaults: [
                text(&d.depth),
                text(&d.tier),
                text(&d.mode),
                text(&d.format),
            ],
            error: None,
        }
    }

    /// The collection the draft describes; blank fields are left unset.
    #[must_use]
    pub fn to_collection(&self) -> Collection {
        let set = |v: &str| Some(v.trim().to_string()).filter(|v| !v.is_empty());
        let [depth, tier, mode, format] = &self.defaults;
        Collection {
            name: self.name.trim().to_string(),
            instructions: self.instructions.trim().to_string(),
            pinned_sources: self
                .pinned
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect(),
            defaults: CollectionDefaults {
                depth: set(depth),
                tier: set(tier),
                mode: set(mode),
                format: set(format),
            },
        }
    }
}

/// What the drawer asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DrawerAction {
    /// Open the editor on a new collection.
    New,
    /// Open the editor on the chosen collection.
    Edit,
}

/// Draw the collection drawer.
///
/// # Arguments
///
/// * `ui` - the drawer's column.
/// * `palette` - the colours.
/// * `collections` - the project's collections.
/// * `rows` - the items the table can show, for the counts.
/// * `filter` - the chosen collection; `None` is All research.
///
/// # Returns
///
/// What was asked for this frame, if anything.
pub fn drawer(
    ui: &mut egui::Ui,
    palette: &Palette,
    collections: &[Collection],
    rows: &[ResearchRow],
    filter: &mut Option<String>,
) -> Option<DrawerAction> {
    let mut action = None;
    sheet_frame(palette).show(ui, |ui| {
        ui.set_width(DRAWER_WIDTH);
        if drawer_item_with_count(ui, palette, ALL_RESEARCH, rows.len(), filter.is_none()).clicked()
        {
            *filter = None;
        }
        for collection in collections {
            let count = rows
                .iter()
                .filter(|row| row.collection.as_deref() == Some(collection.name.as_str()))
                .count();
            let on = filter.as_deref() == Some(collection.name.as_str());
            if drawer_item_with_count(ui, palette, &collection.name, count, on).clicked() {
                *filter = Some(collection.name.clone());
            }
        }
        ui.add_space(space::SM);
        if button(ui, palette, ButtonKind::Text, None, NEW_COLLECTION).clicked() {
            action = Some(DrawerAction::New);
        }
    });
    action
}

/// Draw the collections as one line of filter chips, for a dialog too narrow
/// for the drawer. The chips carry the drawer items' labels, and the chosen
/// collection has one beside it that edits it.
///
/// # Arguments
///
/// See [`drawer`].
///
/// # Returns
///
/// What was asked for this frame, if anything.
pub fn compact_drawer(
    ui: &mut egui::Ui,
    palette: &Palette,
    collections: &[Collection],
    rows: &[ResearchRow],
    filter: &mut Option<String>,
) -> Option<DrawerAction> {
    let mut action = None;
    let show = |ui: &mut egui::Ui, kind, label: &str| {
        let chip = focusable_chip_dense(ui, palette, kind, label, CHIP_WIDTH);
        follow_chip(&chip).clicked()
    };
    chip_line(ui, "codemason_research_list_collection_chips", |ui| {
        let all = format!("{ALL_RESEARCH} ({})", rows.len());
        let kind = ChipKind::Filter {
            selected: filter.is_none(),
        };
        if show(ui, kind, &all) {
            *filter = None;
        }
        for collection in collections {
            let count = rows
                .iter()
                .filter(|row| row.collection.as_deref() == Some(collection.name.as_str()))
                .count();
            let on = filter.as_deref() == Some(collection.name.as_str());
            let label = format!("{} ({count})", collection.name);
            if show(ui, ChipKind::Filter { selected: on }, &label) {
                *filter = Some(collection.name.clone());
            }
            // A button above the table would take a row's room.
            if on && show(ui, ChipKind::Assist, EDIT_COLLECTION) {
                action = Some(DrawerAction::Edit);
            }
        }
        if show(ui, ChipKind::Assist, NEW_COLLECTION) {
            action = Some(DrawerAction::New);
        }
    });
    action
}

/// What the editor page asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorAction {
    /// Save the draft.
    Save,
    /// Delete the saved collection.
    Delete,
    /// Return to the table.
    Back,
}

/// Draw the Collection editor page.
///
/// # Arguments
///
/// * `ui` - the dialog's body.
/// * `palette` - the colours.
/// * `draft` - the collection being edited.
///
/// # Returns
///
/// What was asked for this frame, if anything.
pub fn editor(
    ui: &mut egui::Ui,
    palette: &Palette,
    draft: &mut CollectionDraft,
) -> Option<EditorAction> {
    let mut action = None;
    egui::ScrollArea::vertical()
        .id_salt("codemason_research_collection_editor")
        .max_height((ui.available_height() - crate::material::button::HEIGHT - space::MD).max(0.0))
        .show(ui, |ui| {
            if draft.original.is_none() {
                outlined_text_field(ui, palette, NAME_FIELD, &mut draft.name, None, false);
            } else {
                crate::dialogs::material_hint(ui, palette, &format!("Collection: {}", draft.name));
            }
            ui.add_space(space::MD);
            outlined_text_area(
                ui,
                palette,
                egui::Id::unique("codemason_research_collection_instructions"),
                INSTRUCTIONS_FIELD,
                &mut draft.instructions,
                88.0,
                Some("Put in front of the brief of every run created in the collection"),
                false,
            );
            ui.add_space(space::MD);
            crate::dialogs::material_hint(
                ui,
                palette,
                "Pinned sources: URLs are fetched and files are read at the start of every run",
            );
            editable_lines(
                ui,
                palette,
                egui::Id::unique("codemason_research_collection_pinned"),
                PINNED_FIELD,
                ADD_PINNED,
                &mut draft.pinned,
                PINNED_HEIGHT,
            );
            for (label, value) in DEFAULT_FIELDS.iter().zip(draft.defaults.iter_mut()) {
                ui.add_space(space::SM);
                outlined_text_field(ui, palette, label, value, None, false);
            }
            if let Some(error) = &draft.error {
                ui.add_space(space::SM);
                crate::material::dialog::dialog_error(ui, palette, error);
            }
        });
    ui.add_space(space::MD);
    ui.horizontal(|ui| {
        if button(ui, palette, ButtonKind::Text, None, EDITOR_BACK).clicked() {
            action = Some(EditorAction::Back);
        }
        if draft.original.is_some()
            && button(ui, palette, ButtonKind::Text, None, DELETE_COLLECTION).clicked()
        {
            action = Some(EditorAction::Delete);
        }
        if button(ui, palette, ButtonKind::Filled, None, SAVE_COLLECTION).clicked() {
            action = Some(EditorAction::Save);
        }
    });
    action
}

/// Draw the move picker.
///
/// # Arguments
///
/// * `ui` - the confirmation's body.
/// * `palette` - the colours.
/// * `collections` - the project's collections.
/// * `target` - the chosen collection; `None` is No collection.
pub fn move_picker(
    ui: &mut egui::Ui,
    palette: &Palette,
    collections: &[Collection],
    target: &mut Option<String>,
) {
    if dense_item_option(ui, palette, 0.0, NO_COLLECTION, target.is_none()).clicked() {
        *target = None;
    }
    for collection in collections {
        let on = target.as_deref() == Some(collection.name.as_str());
        if dense_item_option(ui, palette, 0.0, &collection.name, on).clicked() {
            *target = Some(collection.name.clone());
        }
    }
}
