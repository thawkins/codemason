//! The Memory panel (the Memory pane): the project's structured memories.
//!
//! app-core keeps the rows (`memory_cache_entries`, `memory_cache_count` and
//! `memory_cache_tags`, refreshed by `App::refresh_memory_cache` only when a
//! memory change marked them dirty) and the cursor (`memory_cursor`). This
//! panel draws them as Material cards, grouped under the category they were
//! stored in:
//!
//! - a header strip saying how many memories the panel lists and how many the
//!   project holds (the panel lists at most
//!   `codemason_app_core::app::side_panels`' cap), with their total size;
//! - one section heading per category ([`heading`]) with its count;
//! - one card per memory: the category as a
//!   [badge](crate::material::badge) at the card's left edge, the memory's id,
//!   confidence and size at the right edge of that line, the memory's content
//!   as the card's body text in the window's proportional body type, and its
//!   tags and source as supporting lines under it.
//!
//! A memory's content is one line of body text cut at the pane's edge - the
//! card gives it back whole on hover, and `Enter` opens the memory itself. The
//! card under the cursor fills with `secondary_container` and takes
//! `on_secondary_container` ink, as a selected list item does.
//!
//! # Keys and clicks
//!
//! The keys are app-core's, run while the panel is shown (the router sends them
//! to the App): Up/Down move the cursor, Enter on an empty prompt opens the
//! memory (`App::memory_view`), Delete on an empty prompt asks to delete it
//! (`App::pending_memory_delete`, drawn by `crate::dialogs::confirm`), and
//! `/memory clear` asks before clearing every memory. A click on a memory's
//! card moves the cursor there (`App::select_memory_row`).
//!
//! A right-click on a card opens that card's own menu: `Edit` opens the memory
//! in the window's editor ([`crate::dialogs::memory_edit`]), and `Delete` asks
//! the same confirmation before it deletes the memory the card draws
//! (`App::prompt_memory_delete_row`), so the pointer acts on a memory it can
//! see rather than on whichever one the cursor happens to be on. Each card and
//! its menu are drawn in an id scope keyed by the memory's own id, so a refresh
//! that drops or reorders rows cannot hand an open menu to another memory.
//!
//! The list follows app-core's `memory_scroll_offset` (Ctrl+PageUp/PageDown,
//! lines from the top) and keeps the cursor's card in view when the keys move
//! it. It is drawn in the Material side-sheet frame ([`sheet_frame`]), so it is
//! inset from the pane's edges instead of running into them. With no memories
//! it says what the panel will hold ([`EMPTY_TEXT`], [`EMPTY_HINT`]) instead.
//!
//! Dependencies: `codemason-app-core`, `codemason-storage` (the rows) and
//! `egui`.

use codemason_app_core::app::App;
use codemason_storage::storage::MemoryIdentity;
use egui::{Response, Role};

use super::item_card::{self, Card, CardLine, LineTone, Metrics};
use super::rows::{Follow, label_panel};
use crate::material::badge::BadgeTone;
use crate::material::menu::{menu_frame, menu_item};
use crate::material::sheet::sheet_frame;
use crate::material::strip::{self, Weight};
use crate::metrics::text_size;
use crate::palette::{Palette, rgb};

/// Accessible label of the memory list.
pub const MEMORY_LABEL: &str = "Memory";

/// Shown while the project has no memories.
pub const EMPTY_TEXT: &str = "No memories for this project yet";

/// The line under [`EMPTY_TEXT`]: what will fill the panel.
pub const EMPTY_HINT: &str = "The agent saves what it learns here.";

/// The key hint under the list, worded as the Agents window's legend.
pub const KEY_HINT: &str = "Up/Down select  Enter open  Del delete";

/// The card menu's item that edits the memory the card draws, in this window's
/// editor ([`crate::dialogs::memory_edit`]).
pub const EDIT: &str = "Edit";

/// The card menu's item that deletes the memory the card draws, after asking.
pub const DELETE: &str = "Delete";

/// The scroll area's id salt.
const SCROLL_ID: &str = "memory_rows";

/// The Memory pane's dock tab title: the pane name and the number of memories
/// the project has, e.g. `Memory (12)`.
///
/// The count is `App::memory_cache_count`, the project total the panel's own
/// header reports (not the length of the capped list), so a project with more
/// memories than the panel lists still shows its real total. The title
/// refreshes the cache first exactly as the panel body does, so a tab drawn
/// while another tab is in front is current.
///
/// # Arguments
///
/// * `app` - the App whose memory cache is counted.
///
/// # Returns
///
/// The tab title.
pub fn tab_title(app: &mut App) -> String {
    app.refresh_memory_cache();
    format!("{MEMORY_LABEL} ({})", app.memory_cache_count)
}

/// `category` with its first letter in upper case (`fact` -> `Fact`).
fn heading(category: &str) -> String {
    let mut chars = category.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// The colour family a category's badge is drawn in, so the categories read
/// apart at a glance and a memory's kind is one thing in one colour.
///
/// [`BadgeTone::Secondary`] is deliberately never used: its container role is
/// `secondary_container`, which is the fill the cursor's card takes, so a
/// `Secondary` badge on the selected card would be the same colour as the
/// surface under it and disappear.
///
/// # Arguments
///
/// * `category` - the stored category.
///
/// # Returns
///
/// The badge's tone.
fn category_tone(category: &str) -> BadgeTone {
    match category {
        "fact" => BadgeTone::Primary,
        "preference" => BadgeTone::Tertiary,
        "insight" => BadgeTone::TertiarySolid,
        "error" => BadgeTone::Error,
        _ => BadgeTone::Neutral,
    }
}

/// The header strip's value: how many memories the panel lists, of how many the
/// project holds, and their total size.
///
/// The two counts are the same number until a project holds more memories than
/// the panel lists, which is exactly when the reader needs to be told that
/// what they see is not all of it.
///
/// # Arguments
///
/// * `listed` - the rows the panel drew.
/// * `total` - the memories the project holds.
/// * `bytes` - the listed rows' content size, in bytes.
///
/// # Returns
///
/// The strip's value.
fn listed(listed: usize, total: u64, bytes: usize) -> String {
    let noun = if total == 1 { "memory" } else { "memories" };
    let all = usize::try_from(total).is_ok_and(|total| total == listed);
    if all {
        format!("{listed} {noun}, {bytes} bytes")
    } else {
        format!("{listed} of {total} {noun}, {bytes} bytes")
    }
}

/// The item a memory card's menu chose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    /// Edit the memory in the window's editor
    /// ([`crate::dialogs::memory_edit`]).
    Edit,
    /// Ask to delete the memory.
    Delete,
}

/// The card's menu, opened by a right-click on the card.
///
/// Its items are [`EDIT`], which opens the memory in the window's editor, and
/// [`DELETE`], which asks before it acts: app-core arms the same confirmation
/// `Delete` on the cursor row arms (`App::pending_memory_delete`, drawn by
/// `crate::dialogs::confirm`), so nothing leaves the store until the reader
/// confirms.
///
/// The menu is keyed by `memory`, the memory's own id, rather than by the id
/// egui derives from the card's response. The card's response id is
/// position-based, and the list is re-read whenever the cache is dirty, so a
/// memory forgotten elsewhere while this menu is open (a tool call, another
/// turn) moves every card below it up one place and the card that inherits the
/// vacated position would inherit the open menu with it - its items would then
/// act on a memory the pointer was never on. Keyed by the id, the menu follows
/// its memory to its new place instead.
///
/// # Arguments
///
/// * `response` - the card's response, which is what the menu belongs to.
/// * `memory` - the memory's own id, which is what the menu's state belongs to.
/// * `palette` - the colours.
///
/// # Returns
///
/// The item chosen this frame, if any.
fn card_menu(response: &Response, memory: i64, palette: &Palette) -> Option<Choice> {
    // A right-click opens the menu and a primary click closes it, as the
    // Auto-fix pane's cards do. The contents are drawn only while the menu is
    // open, so a closed menu costs one secondary-click check per card.
    let open = if response.container_secondary_clicked() {
        Some(egui::SetOpenCommand::Bool(true))
    } else if response.clicked() {
        Some(egui::SetOpenCommand::Bool(false))
    } else {
        None
    };
    egui::Popup::menu(response)
        .id(egui::Id::unique(("memory_card_menu", memory)))
        .at_pointer_fixed()
        .open_memory(open)
        .frame(menu_frame(palette))
        .show(|ui| {
            let edit = menu_item(ui, palette, None, EDIT, None);
            // While an item holds the keyboard, `Enter` presses it rather than
            // opening the memory the cursor is on.
            super::keyboard_owner::register(ui.ctx(), edit.id);
            let delete = menu_item(ui, palette, None, DELETE, None);
            super::keyboard_owner::register(ui.ctx(), delete.id);
            if edit.clicked() {
                Some(Choice::Edit)
            } else if delete.clicked() {
                Some(Choice::Delete)
            } else {
                None
            }
        })
        .and_then(|done| done.inner)
}

/// The line that names one memory in the editor's dialog: its category and its
/// id, e.g. `Fact memory #12`.
///
/// It is composed here rather than in the editor because how a category reads
/// is this pane's (`heading`), and the editor would otherwise carry a second
/// copy of that.
///
/// # Arguments
///
/// * `category` - the stored category.
/// * `memory` - the memory's id.
///
/// # Returns
///
/// The dialog's summary line.
fn summary(category: &str, memory: i64) -> String {
    format!("{} memory #{memory}", heading(category))
}

/// Draw the Memory panel into `ui`, refreshing app-core's memory cache first
/// when it is dirty, and move the cursor to a clicked card.
///
/// # Arguments
///
/// * `ui` - the Memory pane's body.
/// * `app` - the App whose memories are drawn; a click selects through
///   `App::select_memory_row`, and the card menu's `Delete` asks through
///   `App::prompt_memory_delete_row`.
/// * `palette` - the colours to draw with.
pub fn memory_ui(ui: &mut egui::Ui, app: &mut App, palette: &Palette) {
    app.refresh_memory_cache();
    let entries = &app.memory_cache_entries;
    let total = app.memory_cache_count;
    let tags = &app.memory_cache_tags;
    let cursor = app.memory_cursor;
    let metrics = Metrics::new(ui.ctx());
    let m3 = &palette.m3;
    let content = rgb(m3.on_surface);
    let variant = rgb(m3.on_surface_variant);
    let bytes: usize = entries.iter().map(|row| row.content.len()).sum();
    // The cache is sorted by category then id, so the memories of one category
    // are adjacent and the cursor index of a row is its position in the cache.
    let mut groups: Vec<(&str, Vec<usize>)> = Vec::new();
    for (index, row) in entries.iter().enumerate() {
        match groups.last_mut() {
            Some((category, rows)) if *category == row.category => rows.push(index),
            _ => groups.push((row.category.as_str(), vec![index])),
        }
    }
    let follow = Follow::FromTop(app.memory_scroll_offset);
    let mut clicked = None;
    let mut edited = None;
    let mut deleted = None;
    let rect = sheet_frame(palette)
        .show(ui, |ui| {
            let mut scroll = item_card::scroll_area(SCROLL_ID);
            if let Some(target) = item_card::follow_offset(ui, SCROLL_ID, follow, metrics.line()) {
                scroll = scroll.vertical_scroll_offset(target);
            }
            scroll
                .show(ui, |ui| {
                    if entries.is_empty() {
                        item_card::empty_state(ui, palette, EMPTY_TEXT, EMPTY_HINT);
                        return;
                    }
                    strip::strip(
                        ui,
                        palette,
                        "Listed",
                        &listed(entries.len(), total, bytes),
                        content,
                    );
                    for (category, rows) in &groups {
                        strip::line(
                            ui,
                            palette,
                            &format!("{} ({})", heading(category), rows.len()),
                            text_size::SMALL,
                            variant,
                            Weight::Strong,
                        );
                        for index in rows {
                            let row = &entries[*index];
                            let selected = *index == cursor;
                            let word = heading(&row.category);
                            let facts = format!(
                                "#{} - {:.2} - {} B",
                                row.id,
                                row.confidence,
                                row.content.len()
                            );
                            // The tags take the tertiary accent, which the card
                            // resolves against its own fill: the cursor's card is
                            // filled with `secondary_container`, where that accent
                            // is not checked, so it draws them in that card's ink.
                            let mut lines = Vec::new();
                            if let Some(tags) = tags.get(&row.id).filter(|tags| !tags.is_empty()) {
                                lines.push(CardLine::new(
                                    format!("tags: {}", tags.join(", ")),
                                    LineTone::Accent(m3.tertiary),
                                ));
                            }
                            if !row.source.is_empty() {
                                lines.push(CardLine::new(
                                    format!("source: {}", row.source),
                                    LineTone::Supporting,
                                ));
                            }
                            let body = row.content.replace('\n', " ");
                            // The card and its menu live inside an id scope keyed
                            // by the memory itself, not by the card's position in
                            // the list. Every id the card allocates (its response,
                            // and the menu popup egui derives from that response) is
                            // a child of that scope, so a refresh that drops or
                            // reorders rows cannot move an open menu onto another
                            // memory. The list is re-read whenever the cache is
                            // dirty, and a memory forgotten elsewhere (a tool call,
                            // another turn) while the menu is open makes every card
                            // below it inherit the place of the one before: with
                            // position-based ids that card would draw the open menu
                            // and its items would act on the memory the pointer was
                            // never on.
                            let (response, chosen) = ui
                                .push_id(row.id, |ui| {
                                    let response = item_card::card(
                                        ui,
                                        palette,
                                        &metrics,
                                        &Card {
                                            badge: (&word, category_tone(&row.category)),
                                            trailing: &facts,
                                            headline: None,
                                            headline_colour: content,
                                            body: Some(&body),
                                            lines: &lines,
                                            selected,
                                            clickable: true,
                                        },
                                    );
                                    let chosen = card_menu(&response, row.id, palette);
                                    (response, chosen)
                                })
                                .inner;
                            // The follow memo stays outside the scope: it records
                            // which row the cursor was on, which is one fact about
                            // the pane, not one per card.
                            if selected {
                                item_card::keep_in_view(ui, SCROLL_ID, cursor, response.rect);
                            }
                            if response.clicked() {
                                clicked = Some(*index);
                            }
                            match chosen {
                                Some(Choice::Edit) => edited = Some(*index),
                                Some(Choice::Delete) => deleted = Some(*index),
                                None => {}
                            }
                        }
                    }
                    strip::line(
                        ui,
                        palette,
                        KEY_HINT,
                        text_size::SMALL,
                        variant,
                        Weight::Regular,
                    );
                })
                .inner_rect
        })
        .inner;
    label_panel(ui, rect, "memory_list", Role::List, MEMORY_LABEL);
    if let Some(index) = clicked {
        app.select_memory_row(index);
        ui.ctx().request_repaint();
    }
    if let Some(index) = edited {
        // The dialog edits the memory this card draws, by its id and creation
        // stamp: a refresh that reordered the list between the click and this
        // frame cannot open another one, and a memory deleted while the dialog
        // is open cannot hand its id to a replacement the edit then overwrites.
        if let Some(row) = app.memory_cache_entries.get(index) {
            crate::dialogs::memory_edit::open(
                ui.ctx(),
                MemoryIdentity::of(row),
                &summary(&row.category, row.id),
                &row.content,
            );
        }
        ui.ctx().request_repaint();
    }
    if let Some(index) = deleted {
        app.prompt_memory_delete_row(index);
        ui.ctx().request_repaint();
    }
}
