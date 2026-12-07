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
//! The list follows app-core's `memory_scroll_offset` (Ctrl+PageUp/PageDown,
//! lines from the top) and keeps the cursor's card in view when the keys move
//! it. It is drawn in the Material side-sheet frame ([`sheet_frame`]), so it is
//! inset from the pane's edges instead of running into them. With no memories
//! it says what the panel will hold ([`EMPTY_TEXT`], [`EMPTY_HINT`]) instead.
//!
//! Dependencies: `codemason-app-core`, `codemason-storage` (the rows) and
//! `egui`.

use codemason_app_core::app::App;
use egui::Role;

use super::item_card::{self, Card, CardLine, Metrics};
use super::rows::{Follow, label_panel};
use crate::material::badge::BadgeTone;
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

/// Draw the Memory panel into `ui`, refreshing app-core's memory cache first
/// when it is dirty, and move the cursor to a clicked card.
///
/// # Arguments
///
/// * `ui` - the Memory pane's body.
/// * `app` - the App whose memories are drawn; a click selects through
///   `App::select_memory_row`.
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
    let info = rgb(m3.tertiary);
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
                            // The tags take the tertiary accent on a card on the
                            // surface; the cursor's card is filled with
                            // `secondary_container`, where that accent is not
                            // guaranteed to stay legible, so its tags take the
                            // ink the rest of that card's small text takes.
                            let tags_colour = if selected { variant } else { info };
                            let mut lines = Vec::new();
                            if let Some(tags) = tags.get(&row.id).filter(|tags| !tags.is_empty()) {
                                lines.push(CardLine::new(
                                    format!("tags: {}", tags.join(", ")),
                                    tags_colour,
                                ));
                            }
                            if !row.source.is_empty() {
                                lines.push(CardLine::new(
                                    format!("source: {}", row.source),
                                    variant,
                                ));
                            }
                            let body = row.content.replace('\n', " ");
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
                            if selected {
                                item_card::keep_in_view(ui, SCROLL_ID, cursor, response.rect);
                            }
                            if response.clicked() {
                                clicked = Some(*index);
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
}
