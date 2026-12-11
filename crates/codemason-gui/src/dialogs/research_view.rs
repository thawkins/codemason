//! The research markdown viewer: an item's `RESEARCH.md`, drawn as a document.
//!
//! `/research open <name>` (and the Research menu's List dialog, through
//! [`App::research_open_from_menu`](codemason_app_core::app::App::research_open_from_menu))
//! publishes `Event::OpenResearchView`, which app-core turns into
//! [`App::research_view`]: the item's name, the report's path and its markdown
//! body, frontmatter already stripped. [`show`] draws that as a large Material
//! dialog - the item's name as the headline, the report in a scrolling body
//! through the transcript's own markdown renderer
//! ([`crate::panels::messages::markdown_document`]), so a report reads exactly
//! as it reads in a reply: headings, tables, code blocks, links, and images
//! resolved against the item's own folder.
//!
//! Esc closes it, as in the TUI: app-core owns the key (`input::handle_key`
//! clears `research_view`) and the headline's close ("X") button sends that
//! same Esc through the router ([`crate::dialogs::send_key`]), so a click and
//! a key take one path.
//!
//! A report is long, so the keys the TUI pages it with work here too:
//! PageUp/PageDown scroll, Up/Down by a line, and Ctrl+PageUp/PageDown jump to
//! either end. app-core owns that position (`research_view.scroll_offset`,
//! counted in lines from the bottom as the transcript's is, with
//! `max_scroll` as the room); the body is an egui scroll area, which owns the
//! wheel, the bar and its own clamping. The two are kept as one position: the
//! area is told where to go only when app-core's offset changed under it, which
//! only a key does, and wherever the area settles is written back with the room
//! it has - so the next key continues from where the pointer left off. This is
//! the same synchronisation the tool-output overlay does
//! ([`crate::dialogs::output_view`]).
//!
//! Dependencies: `egui`, `egui_commonmark` (the renderer's cache),
//! `codemason-app-core` (the view state), and this crate's Material components,
//! palette and message renderer.

use codemason_app_core::app::App;
use codemason_app_core::input_event::Key;
use egui::Id;
use egui_commonmark::CommonMarkCache;

use crate::dialogs::output_view::lines;
use crate::dialogs::{material_hint, material_modal_sized, plain, send_key};
use crate::material::dialog::dialog_headline_close;
use crate::metrics::{space, text_size};
use crate::palette::palette_for;
use crate::panels::messages::{PreparedDocument, markdown_section, prepare_document};

/// The dialog's headline, prefixed to the item's name: `Research report:
/// rust-async`.
pub const RESEARCH_VIEW_TITLE: &str = "Research report";

/// What the viewer says while an item has a report file with no body yet.
pub const NO_REPORT_BODY: &str =
    "This item has no report body yet. Run Research > List > Update to write one.";

/// The accessible name (and hover text) of the viewer's close button (Esc).
pub const CLOSE_VIEW: &str = "Close";

/// The viewer's key legend.
pub const FOOTER_HINT: &str = "PgUp/PgDn scroll  Ctrl+PgUp/PgDn jump  Esc close";

/// Share of the window the viewer takes, each way.
const SIZE_SHARE: egui::Vec2 = egui::vec2(0.86, 0.86);

/// The viewer's footer: the gap and the hint line, which the report leaves
/// free.
const FOOTER_HEIGHT: f32 = space::LG + space::MD + text_size::SMALL + space::XS;

/// The body's scroll area, whose id its position is read from.
const BODY: &str = "codemason_research_view_body";

/// What the viewer keeps between frames.
#[derive(Default)]
struct Viewer {
    /// The renderer's cache, so a long report is not laid out again on every
    /// frame.
    cache: CommonMarkCache,
    /// The position last written back to app-core - the offset and the room it
    /// had. app-core's offset differing from this next frame means a key moved
    /// the report, which is the only thing that moves it from the outside.
    pushed: Option<(u16, u16)>,
    /// The open report, prepared once (R-25), and the report it was prepared
    /// from: its path and length, since app-core replaces the text when it
    /// opens another report or reloads this one.
    prepared: Option<((std::path::PathBuf, usize), PreparedDocument)>,
    /// Each section's measured height, so a section out of view is skipped
    /// and only its space is kept (R-25).
    layout: SectionLayout,
}

/// The measured height of each section of a prepared report (R-25).
///
/// Heights hold for one wrapping width and text size; a change to either
/// discards them, so a narrowed viewer does not keep heights from its old
/// width for sections it has not redrawn.
#[derive(Debug, Default)]
pub struct SectionLayout {
    /// The width and body text height the heights were measured at.
    key: Option<(f32, f32)>,
    /// Each section's height, spacing after it included, once drawn.
    heights: Vec<Option<f32>>,
}

impl SectionLayout {
    /// Forget every measured height.
    pub fn clear(&mut self) {
        self.key = None;
        self.heights.clear();
    }
}

/// How far beyond the visible part of the report sections are still drawn,
/// so a short scroll does not show a section before it is laid out.
const DRAW_MARGIN: f32 = 400.0;

/// Draw `prepared` into the scroll area's `viewport`, laying out only the
/// sections in or near it and keeping the measured space of the rest.
///
/// Public for tests that measure the laid-out height; the viewer is its only
/// caller.
#[doc(hidden)]
pub fn draw_sections(
    ui: &mut egui::Ui,
    cache: &mut CommonMarkCache,
    prepared: &PreparedDocument,
    layout: &mut SectionLayout,
    viewport: egui::Rect,
    root: &std::path::Path,
) {
    let width = ui.available_width();
    let key = (width, ui.text_style_height(&egui::TextStyle::Body));
    if layout.key != Some(key) {
        layout.key = Some(key);
        layout.heights.clear();
    }
    layout.heights.resize(prepared.sections.len(), None);
    let spacing = ui.spacing().item_spacing.y;
    let visible = viewport.expand2(egui::vec2(0.0, DRAW_MARGIN));
    let mut top = 0.0;
    for (section, height) in prepared.sections.iter().zip(layout.heights.iter_mut()) {
        match *height {
            Some(h) if top + h < visible.min.y || top > visible.max.y => {
                // `allocate_space` adds the item spacing itself, and `h`
                // already counts it.
                ui.allocate_space(egui::vec2(width, (h - spacing).max(0.0)));
                top += h;
            }
            _ => {
                let drawn = ui
                    .scope(|ui| {
                        markdown_section(ui, cache, section, prepared.has_table, root);
                    })
                    .response
                    .rect
                    .height()
                    + spacing;
                *height = Some(drawn);
                top += drawn;
            }
        }
    }
}

/// The viewer's state, kept in egui memory between frames.
type SharedViewer = std::sync::Arc<std::sync::Mutex<Viewer>>;

/// The egui memory slot of the viewer's state.
fn state_id() -> Id {
    Id::unique("codemason_research_view_cache")
}

/// Forget the viewer's state while it is closed.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
pub fn reset(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<SharedViewer>(state_id()));
}

/// Draw the viewer while an item is open in it.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose `research_view` is drawn; its scroll position is
///   read before the drawing and written back from where the body settled.
///
/// # Returns
///
/// `true` while the viewer is open.
pub fn show(ctx: &egui::Context, app: &mut App) -> bool {
    if app.research_view.is_none() {
        return false;
    }
    let palette = palette_for(app, ctx);
    let title = format!(
        "{RESEARCH_VIEW_TITLE}: {}",
        app.research_view
            .as_ref()
            .map_or("", |view| view.name.as_str())
    );
    // app-core's position before this frame moves it, and the room it reported
    // last frame: a key is what changes it, and the area is moved to match.
    let offset_lines = app
        .research_view
        .as_ref()
        .map_or(0, |view| view.scroll_offset);
    let room_lines = app.research_view.as_ref().map_or(0, |view| view.max_scroll);
    let shared: SharedViewer = ctx.data_mut(|d| {
        d.get_temp_mut_or_insert_with::<SharedViewer>(state_id(), Default::default)
            .clone()
    });
    let mut state = shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let pushed = state.pushed.take();
    let key_scrolled = pushed.is_some_and(|(at, _)| at != offset_lines);
    let mut settled = None;
    let mut close = false;
    let window = ctx.content_rect().size();
    let size = egui::vec2(
        (window.x * SIZE_SHARE.x).max(0.0),
        (window.y * SIZE_SHARE.y).max(0.0),
    );
    material_modal_sized(
        ctx,
        &palette,
        "codemason_research_view",
        &title,
        size,
        |ui| {
            close = dialog_headline_close(ui, &palette, &title, CLOSE_VIEW);
            let width = ui.available_width();
            let body = (ui.available_height() - FOOTER_HEIGHT).max(0.0);
            ui.allocate_ui(egui::vec2(width, body), |ui| {
                // Hold the body's full height, so the actions stay at the
                // dialog's foot rather than under a short report.
                ui.set_min_size(egui::vec2(width, body));
                ui.set_max_width(width);
                // A line of the document body, the unit app-core counts its
                // offset in.
                let row = ui.text_style_height(&egui::TextStyle::Body).max(1.0);
                let mut area = egui::ScrollArea::vertical().id_salt(BODY);
                if key_scrolled {
                    // app-core counts from the bottom (0 is the report's last
                    // line), so what the area scrolls from the top is what the
                    // room leaves past that line.
                    let room = f32::from(room_lines);
                    let from_top = (room - f32::from(offset_lines)).max(0.0) * row;
                    area = area.vertical_scroll_offset(from_top);
                }
                let output = area.show_viewport(ui, |ui, viewport| {
                    let Some(view) = app.research_view.as_ref() else {
                        return;
                    };
                    if view.markdown.trim().is_empty() {
                        material_hint(ui, &palette, NO_REPORT_BODY);
                        return;
                    }
                    let key = (view.path.clone(), view.markdown.len());
                    let Viewer {
                        cache,
                        prepared,
                        layout,
                        ..
                    } = &mut *state;
                    if prepared.as_ref().is_none_or(|(k, _)| *k != key) {
                        *prepared = Some((key, prepare_document(&view.markdown)));
                        layout.clear();
                    }
                    if let Some((_, document)) = prepared.as_ref() {
                        draw_sections(ui, cache, document, layout, viewport, &view.base_dir);
                    }
                });
                settled = Some((output, row));
            });
            ui.add_space(space::LG);
            material_hint(ui, &palette, FOOTER_HINT);
        },
    );
    // The close button is Esc's click, so both reach app-core the same way.
    if close {
        send_key(ctx, plain(Key::Esc));
    }
    // Wherever the body settled is the report's position now - the wheel's, the
    // bar's or a key's - and the room it has is how far it can go, which is the
    // bound the next key pages inside.
    if let (Some((output, row)), Some(view)) = (settled, app.research_view.as_mut()) {
        let room = (output.content_size.y - output.inner_rect.height()).max(0.0);
        let max_lines = lines(room / row);
        let at = lines((room - output.state.clamped_offset().y).max(0.0) / row).min(max_lines);
        view.max_scroll = max_lines;
        view.scroll_offset = at;
        state.pushed = Some((at, max_lines));
    }
    true
}
