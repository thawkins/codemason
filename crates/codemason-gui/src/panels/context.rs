//! The Context panel (the Context pane): what fills the model's context.
//!
//! The pane is a pinned tab beside the sessions sidebar; `Alt+C` (app-core's
//! `ToggleContextPanel`) brings it to the front or covers it again, and
//! `App::show_context_panel` says whether it is in front. Each frame it
//! reads `App::context_effective_snapshot` (the background-refreshed cache,
//! so a frame never does disk or database work) and draws the view
//! `codemason_app_core::context_panel::context_view` builds:
//!
//! - a header with the share of the window used and `used / window`; the
//!   share is the provider-reported one (FR-019), so it is the figure the dock
//!   tab and the status bar show, and the rows under it carry the partitions
//!   the provider's count can be attributed to, with any surplus in an
//!   `Unattributed` row;
//! - one stacked bar with a coloured segment per partition;
//! - the tokens sent on the last turn;
//! - one row per partition, with its colour swatch, tokens and share of the
//!   window; a row with items (tools, skills, memories, instruction files,
//!   message roles) opens on a click to list them, largest first;
//! - the free space and the stream I/O counters.
//!
//! Which rows are open is kept in egui's persisted memory, so it survives a
//! restart. Drawing never touches the conversation (FR-016). The plain text
//! of the view is cached on `App::context_content_lines`, the copy source of
//! the panel's text selection. The list scrolls to app-core's
//! `context_scroll_offset` (rows from the top) when that changes.
//!
//! Dependencies: `codemason-app-core` and `egui`.

use codemason_app_core::app::App;
use codemason_app_core::context_panel::{
    ContextCategory, ContextRow, ContextView, context_view, format_percent, format_tokens,
    whole_percent,
};
use egui::{Color32, CornerRadius, Id, Key, RichText, Role};

use super::rows::label_panel;
use crate::material::feedback::stacked_progress;
use crate::material::list::{
    DENSE_HEIGHT, Disclosure, HEADLINE_INDENT, dense_group_heading, dense_item_aligned,
};
use crate::material::paint_focus_ring;
use crate::material::sheet::sheet_frame;
use crate::metrics::{radius, space, text_size};
use crate::palette::{Palette, rgb};

/// Accessible label of the Context panel's list.
pub const CONTEXT_LABEL: &str = "Context";

/// Indent of the rows listed under an open row, in points: one step in from
/// the headline of the row that owns them.
const CHILD_INDENT: f32 = space::LG;

/// Where a child row's headline starts, in points: [`CHILD_INDENT`] on top of
/// the leading slot every dense row keeps ([`HEADLINE_INDENT`]).
///
/// A group heading passes this as its indent, so it sits over the items it
/// names instead of outdenting past the row that opened them.
const CHILD_HEADLINE: f32 = CHILD_INDENT + HEADLINE_INDENT;

/// The Context pane's dock tab title: the pane name and the share of the
/// context window used, e.g. `Context (42%)`. Before the first turn of a
/// session, or while the model's window is unknown, there is no percentage to
/// show and the title is the bare name.
///
/// The figure is [`context_used_percent`], the same one the status bar shows,
/// computed without touching disk (the tab is drawn on every frame).
///
/// # Arguments
///
/// * `app` - the App whose context usage is read.
///
/// # Returns
///
/// The tab title.
#[must_use]
pub fn tab_title(app: &App) -> String {
    match context_used_percent(app) {
        Some(percent) => format!("{CONTEXT_LABEL} ({percent}%)"),
        None => CONTEXT_LABEL.to_string(),
    }
}

/// The share of the model's context window the last request used, in whole
/// percent, or `None` when the model's window is unknown or no request has
/// been sent yet.
///
/// The status bar labels this figure `Context: N%`. It is the
/// provider-reported input token count over the window, not the panel's
/// own estimate of the partitions, and it reads only cached values, so it is
/// cheap enough for a tab title drawn every frame.
///
/// It goes through [`whole_percent`] like the panel header does, so the tab,
/// the status bar and the panel cannot disagree by a rounding point either.
///
/// # Arguments
///
/// * `app` - the App whose context usage is read.
///
/// # Returns
///
/// The percentage, capped at 100, or `None` when there is nothing to report.
#[must_use]
pub fn context_used_percent(app: &App) -> Option<u64> {
    whole_percent(
        app.session.last_input_tokens,
        app.active_context_window_tokens()
            .map(|window| window as u64),
    )
}

/// The swatch and bar colour of `category`.
///
/// # Arguments
///
/// * `category` - the partition.
/// * `palette` - the colours to pick from.
///
/// # Returns
///
/// A colour distinct from the other categories' in the same palette.
#[must_use]
pub fn category_colour(category: ContextCategory, palette: &Palette) -> Color32 {
    match category {
        // The theme's categorical colours are the set it keeps apart. The
        // state and syntax colours are not: several themes give two of them
        // one value, which drew System prompt and Skills as the same swatch.
        // Index 6 is left out because the light themes' orange sits close to
        // their index 2 brown.
        ContextCategory::SystemPrompt => palette.categorical[0],
        ContextCategory::Memory => palette.categorical[1],
        ContextCategory::BuiltInTools => palette.categorical[2],
        ContextCategory::McpTools => palette.categorical[3],
        ContextCategory::Skills => palette.categorical[4],
        ContextCategory::History => palette.categorical[5],
        ContextCategory::Instructions => palette.categorical[7],
        ContextCategory::ToolMetadata => palette.muted,
        ContextCategory::Unattributed => rgb(palette.m3.outline),
    }
}

/// The persisted-memory id of whether `category`'s row is open.
fn open_id(category: ContextCategory) -> Id {
    Id::unique(("codemason_context_row_open", category.label()))
}

/// Draw the header: the caption, the usage summary and the stacked bar.
fn header(ui: &mut egui::Ui, view: &ContextView, palette: &Palette) {
    let variant = rgb(palette.m3.on_surface_variant);
    ui.label(
        RichText::new("Context window")
            .size(text_size::SMALL)
            .color(variant),
    );
    ui.horizontal(|ui| {
        // A known window that nothing has been spent from is `0%`, not
        // `window unknown`: `used_whole_percent` owns that distinction, so the
        // header states the capacity the tab has no figure for yet.
        let used = view
            .used_whole_percent()
            .map_or_else(|| format_tokens(view.used_tokens), |pct| format!("{pct}%"));
        ui.label(
            RichText::new(format!("{used} used"))
                .size(text_size::BODY)
                .strong()
                .color(rgb(palette.m3.on_surface)),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let window = view
                .window_tokens
                .map_or_else(|| "window unknown".to_string(), format_tokens);
            ui.label(
                RichText::new(format!("{} / {window}", format_tokens(view.used_tokens)))
                    .size(text_size::SMALL)
                    .color(variant),
            );
        });
    });
    // Without a window the segments share the used tokens out instead.
    let whole = view.window_tokens.unwrap_or(view.used_tokens).max(1) as f32;
    let segments: Vec<(f32, Color32)> = view
        .rows
        .iter()
        .map(|row| {
            (
                row.tokens as f32 / whole,
                category_colour(row.category, palette),
            )
        })
        .collect();
    stacked_progress(ui, palette, &segments, &view.usage_text());
}

/// A row's share of the window, or nothing at all when there is no window to
/// have a share of.
///
/// The header already says the window is unknown, so a row repeating it buries
/// the figures that are known and does not fit the value column it is drawn in.
fn share_column(percent: Option<f64>) -> String {
    if percent.is_some() {
        format_percent(percent)
    } else {
        String::new()
    }
}

/// Draw `row` and, when it is open, the items under it.
fn partition(ui: &mut egui::Ui, view: &ContextView, row: &ContextRow, palette: &Palette) {
    let id = open_id(row.category);
    let open = ui
        .ctx()
        .data_mut(|d| *d.get_persisted_mut_or_default::<bool>(id));
    let disclosure = match (row.items.is_empty(), open) {
        (true, _) => Disclosure::None,
        (false, false) => Disclosure::Collapsed,
        (false, true) => Disclosure::Expanded,
    };
    let tokens = format_tokens(row.tokens);
    let percent = share_column(row.percent);
    let response = dense_item_aligned(
        ui,
        palette,
        0.0,
        disclosure,
        Some(category_colour(row.category, palette)),
        &row.label(),
        &[&tokens, &percent],
    );
    if disclosure != Disclosure::None {
        // An openable row is a control: the pointer opens it, and so does
        // `Enter` or `Space` while it holds the keyboard, with the focus ring
        // showing where the keyboard is.
        paint_focus_ring(ui, &response, CornerRadius::same(radius::XS), palette);
        let activated = response.has_focus()
            && ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Space));
        if response.clicked() || activated {
            ui.ctx().data_mut(|d| d.insert_persisted(id, !open));
        }
    }
    if row.category == ContextCategory::History {
        dense_item_aligned(
            ui,
            palette,
            CHILD_INDENT,
            Disclosure::None,
            None,
            &view.messages_text(),
            &[],
        );
    }
    if disclosure != Disclosure::Expanded {
        return;
    }
    let mut index = 0;
    while index < row.items.len() {
        let item = &row.items[index];
        if let Some(group) = item.group.as_deref() {
            let count = row.items[index..]
                .iter()
                .take_while(|other| other.group.as_deref() == Some(group))
                .count();
            let noun = if count == 1 { "tool" } else { "tools" };
            dense_group_heading(
                ui,
                palette,
                CHILD_HEADLINE,
                &format!("{group} - {count} {noun}"),
            );
            for entry in &row.items[index..index + count] {
                context_item_ui(ui, entry, palette);
            }
            index += count;
        } else {
            context_item_ui(ui, item, palette);
            index += 1;
        }
    }
}

/// Draw one item row of an expanded partition, with its `sent`/`deferred`
/// marker when it is a tool item.
fn context_item_ui(
    ui: &mut egui::Ui,
    item: &codemason_app_core::app::ContextItem,
    palette: &Palette,
) {
    let tokens = format_tokens(item.tokens);
    let status = match item.sent {
        Some(true) => "sent",
        Some(false) => "deferred",
        None => "",
    };
    dense_item_aligned(
        ui,
        palette,
        CHILD_INDENT,
        Disclosure::None,
        None,
        &item.name,
        &[&tokens, status],
    );
}

/// Draw the rows under the header: the sent tokens, every partition, the
/// free space and the stream counters.
fn body(ui: &mut egui::Ui, view: &ContextView, palette: &Palette) {
    let sent = format_tokens(view.sent_tokens);
    dense_item_aligned(
        ui,
        palette,
        0.0,
        Disclosure::None,
        None,
        "Sent to model",
        &[&sent],
    );
    for row in &view.rows {
        partition(ui, view, row, palette);
    }
    ui.separator();
    // A window that is not advertised has no free space to show. The row says
    // why in its label rather than leaving the word `unknown` in a value column
    // too narrow to hold it, and the share column stays empty because there is
    // no window to have a share of.
    let (free_headline, free_values) = view.free_tokens.map_or_else(
        || ("Free space (no window)".to_string(), Vec::new()),
        |tokens| {
            (
                "Free space".to_string(),
                vec![format_tokens(tokens), share_column(view.free_percent)],
            )
        },
    );
    let free_values: Vec<&str> = free_values.iter().map(String::as_str).collect();
    dense_item_aligned(
        ui,
        palette,
        0.0,
        Disclosure::None,
        Some(rgb(palette.m3.secondary_container)),
        &free_headline,
        &free_values,
    );
    // spec `metatoolspec` FR-018: the deferred tools are not part of the used
    // total; their count and estimated tokens sit beside the tool partitions.
    if view.tool_deferred_count > 0 {
        // The catalogue's size and how much of it is loaded name the row, so
        // the value column is the tokens sending all of it would add - the
        // first column of every other row here. `138 tools` does not fit one.
        let headline = format!(
            "Deferred tools ({}, {} loaded)",
            view.tool_deferred_count, view.tool_loaded_count
        );
        let tokens = format_tokens(view.tool_deferred_tokens);
        dense_item_aligned(
            ui,
            palette,
            0.0,
            Disclosure::None,
            None,
            &headline,
            &[&tokens],
        );
    }
    // The two byte counters are one statement, so they stay one line of text
    // rather than splitting into columns too narrow to hold `1.0 KB up`.
    let streamed = format!("Streamed  {}", view.streamed_text());
    dense_item_aligned(ui, palette, 0.0, Disclosure::None, None, &streamed, &[]);
}

/// Draw the Context panel into `ui`.
///
/// # Arguments
///
/// * `ui` - the Context pane's body.
/// * `app` - the App whose context snapshot is drawn; its
///   `context_content_lines` copy cache is refreshed.
/// * `palette` - the colours to draw with.
pub fn context_ui(ui: &mut egui::Ui, app: &mut App, palette: &Palette) {
    let snapshot = app.context_effective_snapshot();
    let view = context_view(
        &snapshot,
        app.session.stream_out_bytes,
        app.session.stream_in_bytes,
    );
    app.context_content_lines = view.text_lines();

    // Follow app-core's scroll offset only when it moves, so the wheel and
    // the scroll bar stay egui's.
    let offset_id = Id::unique("codemason_context_scroll_offset");
    let offset = app.context_scroll_offset;
    let moved = ui.ctx().data_mut(|d| {
        let last = d.get_temp_mut_or_insert_with(offset_id, || u16::MAX);
        let moved = *last != offset;
        *last = offset;
        moved
    });
    sheet_frame(palette).show(ui, |ui| {
        // The usage figures stay put: the rows are a breakdown of them, so
        // they must not scroll out of sight with the rows they explain.
        header(ui, &view, palette);
        ui.add_space(space::SM);
        let mut area = egui::ScrollArea::vertical()
            .id_salt("context_rows")
            .auto_shrink([false, false]);
        if moved {
            area = area.vertical_scroll_offset(f32::from(offset) * DENSE_HEIGHT);
        }
        let output = area.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = space::XS / 2.0;
            body(ui, &view, palette);
        });
        label_panel(
            ui,
            output.inner_rect,
            "context_list",
            Role::List,
            CONTEXT_LABEL,
        );
    });
}
