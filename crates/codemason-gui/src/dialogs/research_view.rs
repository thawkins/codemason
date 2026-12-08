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
//! clears `research_view`) and the dialog's Close button sends that same Esc
//! through the router ([`crate::dialogs::send_key`]), so a click and a key take
//! one path. PageUp/PageDown and the arrows scroll the report's own app-core
//! offset in the TUI; here the body is an egui scroll area, so the pointer, the
//! wheel and the keyboard all scroll it without a second scroll model.
//!
//! Dependencies: `egui`, `egui_commonmark` (the renderer's cache),
//! `codemason-app-core` (the view state), and this crate's Material components,
//! palette and message renderer.

use codemason_app_core::app::App;
use codemason_app_core::input_event::Key;
use egui::Id;
use egui_commonmark::CommonMarkCache;

use crate::dialogs::{material_actions, material_hint, material_modal_sized, plain};
use crate::material::button::HEIGHT as BUTTON_HEIGHT;
use crate::material::dialog::dialog_headline;
use crate::metrics::{space, text_size};
use crate::palette::palette_for;

/// The dialog's headline, prefixed to the item's name: `Research report:
/// rust-async`.
pub const RESEARCH_VIEW_TITLE: &str = "Research report";

/// What the viewer says while an item has a report file with no body yet.
pub const NO_REPORT_BODY: &str =
    "This item has no report body yet. Run Research > List > Update to write one.";

/// The button that closes the viewer (Esc).
pub const CLOSE_VIEW: &str = "Close";

/// The viewer's key legend.
pub const FOOTER_HINT: &str = "Esc close";

/// Share of the window the viewer takes, each way.
const SIZE_SHARE: egui::Vec2 = egui::vec2(0.86, 0.86);

/// The viewer's footer: the Close button, its gaps and the hint line, which
/// the report leaves free.
const FOOTER_HEIGHT: f32 = BUTTON_HEIGHT + space::LG + space::MD + text_size::SMALL + space::XS;

/// The renderer's cache, kept between frames so a long report is not laid out
/// again on every frame.
type SharedCache = std::sync::Arc<std::sync::Mutex<CommonMarkCache>>;

/// The egui memory slot of the renderer's cache.
fn cache_id() -> Id {
    Id::unique("codemason_research_view_cache")
}

/// Forget the renderer's cache while the viewer is closed.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
pub fn reset(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<SharedCache>(cache_id()));
}

/// Draw the viewer while an item is open in it.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose `research_view` is drawn.
///
/// # Returns
///
/// `true` while the viewer is open.
pub fn show(ctx: &egui::Context, app: &App) -> bool {
    let Some(view) = app.research_view.as_ref() else {
        return false;
    };
    let palette = palette_for(app, ctx);
    let title = format!("{RESEARCH_VIEW_TITLE}: {}", view.name);
    let cache: SharedCache = ctx.data_mut(|d| {
        d.get_temp_mut_or_insert_with::<SharedCache>(cache_id(), Default::default)
            .clone()
    });
    let mut cache = cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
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
            dialog_headline(ui, &palette, &title);
            let width = ui.available_width();
            let body = (ui.available_height() - FOOTER_HEIGHT).max(0.0);
            ui.allocate_ui(egui::vec2(width, body), |ui| {
                // Hold the body's full height, so the actions stay at the
                // dialog's foot rather than under a short report.
                ui.set_min_size(egui::vec2(width, body));
                ui.set_max_width(width);
                egui::ScrollArea::vertical()
                    .id_salt("codemason_research_view_body")
                    .show(ui, |ui| {
                        if view.markdown.trim().is_empty() {
                            material_hint(ui, &palette, NO_REPORT_BODY);
                        } else {
                            crate::panels::messages::markdown_document(
                                ui,
                                &mut cache,
                                &view.markdown,
                                &view.base_dir,
                            );
                        }
                    });
            });
            ui.add_space(space::LG);
            material_actions(ui, &palette, &[(CLOSE_VIEW, plain(Key::Esc))], true);
            ui.add_space(space::MD);
            material_hint(ui, &palette, FOOTER_HINT);
        },
    );
    true
}
