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
//! Above the body (R-40) sit the item's metadata (status, sources, when it
//! last changed; from its frontmatter through
//! [`research_view_meta`]),
//! an actions row (Open folder, Copy path, Open or Build deck, and Update,
//! which states the command it will run and asks first), and the find bar
//! Ctrl+F opens. Beside the body an outline lists the report's headings. A
//! heading's click, or Enter in the find bar, scrolls the body to the section
//! that holds it: every section is measured once drawn, so its top is exact.
//! Token use is not shown: a run totals it (R-16) but the item does not
//! record it.
//!
//! Dependencies: `egui`, `egui_commonmark` (the renderer's cache),
//! `codemason-app-core` (the view state), and this crate's Material components,
//! palette and message renderer.

use codemason_app_core::app::App;
use codemason_app_core::app::research_ask::WebSourceMeta;
use codemason_app_core::app::research_menu::{
    ResearchViewMeta, research_view_meta, without_escapes,
};
use codemason_app_core::input_event::Key;
use egui::Id;
use egui_commonmark::CommonMarkCache;

use crate::dialogs::output_view::lines;
use crate::dialogs::research_view_tabs::{
    SOURCES_TAB, TAB_LABELS, TABLE_TAB, TabAction, ask_tab, sources_tab,
};
use crate::dialogs::{material_hint, material_modal_sized, plain, send_key};
use crate::material::button::focusable_small_button;
use crate::material::dialog::dialog_headline_close;
use crate::material::feedback::error_banner;
use crate::material::list::dense_item_option;
use crate::material::tabs::primary_tabs;
use crate::material::text_field::outlined_dense_field;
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
pub const FOOTER_HINT: &str = "PgUp/PgDn scroll  Ctrl+PgUp/PgDn jump  Ctrl+F find  Esc close";

/// The actions row's buttons (R-40).
pub const OPEN_FOLDER_LABEL: &str = "Open folder";
/// Copy the item folder's path.
pub const COPY_PATH_LABEL: &str = "Copy path";
/// Open the item's newest deck in the viewer.
pub const OPEN_DECK_LABEL: &str = "Open deck";
/// Build a deck from the report.
pub const BUILD_DECK_LABEL: &str = "Build deck";
/// Run the item's recorded command again, after a confirmation.
pub const UPDATE_LABEL: &str = "Update";
/// Open the export menu (PDF, DOCX, HTML, BibTeX, RIS).
pub const EXPORT_LABEL: &str = "Export";
/// The confirmation's button that runs the update.
pub const CONFIRM_UPDATE_LABEL: &str = "Run update";
/// The confirmation's button that goes back without running.
pub const BACK_LABEL: &str = "Back";
/// The find bar's field.
pub const FIND_LABEL: &str = "Find in report";
/// The find bar's button that goes to the next match.
pub const NEXT_MATCH_LABEL: &str = "Next match";
/// The title of the heading outline beside the report.
pub const OUTLINE_LABEL: &str = "Report outline";

/// The outline column's width.
const OUTLINE_WIDTH: f32 = 220.0;

/// The find field's width.
const FIND_WIDTH: f32 = 260.0;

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
    /// The open report's metadata, read once per report (R-40).
    meta: Option<((std::path::PathBuf, usize), Option<ResearchViewMeta>)>,
    /// The section the body is to scroll to on the next frame (R-40).
    jump: Option<usize>,
    /// The find bar's text, and which of its matches the body is on.
    find_text: String,
    find_at: usize,
    /// Why the last action was refused, until another one is asked for.
    refused: Option<String>,
    /// Whether the actions row is asking to confirm Update.
    confirm_update: bool,
    /// The active tab: an index into
    /// [`TAB_LABELS`](super::research_view_tabs::TAB_LABELS).
    tab: usize,
    /// The question being typed in the Ask tab.
    composer: String,
    /// The item's sources, read once per item: the item's name and each
    /// source's metadata and text.
    sources: Option<(String, Vec<(WebSourceMeta, String)>)>,
    /// The `[#N]` the Sources tab shows.
    source: Option<usize>,
    /// The Table tab's columns and editor (gap G7).
    table: crate::dialogs::research_table_tab::TableDraft,
}

/// An action the viewer's controls asked for, run once the dialog is drawn
/// (R-40).
enum ViewAction {
    OpenFolder,
    CopyPath,
    OpenDeck(std::path::PathBuf),
    BuildDeck,
    Update,
    Export(codemason_app_core::app::research_menu::ExportFormat),
    /// A Sources or Ask tab action (gap G4).
    Tab(TabAction),
}

impl ViewAction {
    /// Whether the action starts or writes something in the window's project,
    /// where the name of an item of another project is a different item or none.
    const fn acts_in_project(&self) -> bool {
        match self {
            Self::BuildDeck
            | Self::Update
            | Self::Export(_)
            | Self::Tab(
                TabAction::Ask(_)
                | TabAction::ResearchFurther(_)
                | TabAction::Extract(_)
                | TabAction::ExportCsv,
            ) => true,
            Self::OpenFolder
            | Self::CopyPath
            | Self::OpenDeck(_)
            | Self::Tab(TabAction::ShowSource(_) | TabAction::SuggestColumns) => false,
        }
    }
}

/// The headings of `sections` that start one, with the section index, its
/// level (1 or 2) and its text (R-40).
///
/// # Arguments
///
/// * `sections` - a prepared report's sections.
///
/// # Returns
///
/// `(section, level, title)` for each section that opens with a heading.
#[must_use]
pub fn outline(sections: &[String]) -> Vec<(usize, usize, String)> {
    sections
        .iter()
        .enumerate()
        .filter_map(|(index, section)| {
            let line = section.lines().find(|line| !line.trim().is_empty())?;
            let line = line.trim_start();
            let level = line.chars().take_while(|c| *c == '#').count();
            let title = line[level..].trim();
            ((1..=2).contains(&level) && !title.is_empty()).then(|| {
                let title = title.trim_end_matches('#').trim();
                // The rows are plain text, and the heading is Markdown.
                let title = without_escapes(title);
                (index, level, title)
            })
        })
        .collect()
}

/// The sections of `sections` whose text holds `query`, ignoring case
/// (R-40).
///
/// # Returns
///
/// The matching section indices, in order; none for a blank query.
#[must_use]
pub fn find_sections(sections: &[String], query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    sections
        .iter()
        .enumerate()
        .filter(|(_, section)| {
            let shown = without_escapes(section);
            shown.to_lowercase().contains(&query)
        })
        .map(|(index, _)| index)
        .collect()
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
    // The metadata is read once per report, as the document is prepared.
    if let Some(view) = app.research_view.as_ref() {
        let key = (view.path.clone(), view.markdown.len());
        if state.meta.as_ref().is_none_or(|(k, _)| *k != key) {
            state.meta = Some((key, research_view_meta(&view.path)));
            state.find_text.clear();
            state.find_at = 0;
            state.confirm_update = false;
            state.refused = None;
            state.tab = 0;
            state.source = None;
            // A different report (another project's item of the same name, or
            // a newer run) has different captured sources.
            state.sources = None;
        }
    }
    // The Ask thread and the sources belong to the open item, which can be one
    // of another project than the window's.
    let item = app.research_view.as_ref().map(|view| {
        let root = view.research_root().map(std::path::Path::to_path_buf);
        let root = root.unwrap_or_else(|| app.cwd_path.join("research"));
        (root, view.name.clone())
    });
    if let Some((root, name)) = item.clone() {
        app.research_ask_load_from(root.clone(), &name);
        app.research_extract_load_from(root.clone(), &name);
        if state.sources.as_ref().is_none_or(|(n, _)| *n != name) {
            let sources = App::research_sources(&root, &name);
            state.sources = Some((name, sources));
        }
    }
    let mut action = None;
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
            action = tools_rows(ui, &palette, app, &mut state);
            primary_tabs(ui, &palette, &TAB_LABELS, &mut state.tab);
            ui.add_space(space::SM);
            let width = ui.available_width();
            if state.tab != 0 {
                let body = (ui.available_height() - FOOTER_HEIGHT).max(0.0);
                ui.allocate_ui(egui::vec2(width, body), |ui| {
                    ui.set_min_size(egui::vec2(width, body));
                    ui.set_max_width(width);
                    let report = app
                        .research_view
                        .as_ref()
                        .map(|view| view.markdown.clone())
                        .unwrap_or_default();
                    let Viewer {
                        tab,
                        composer,
                        sources,
                        source,
                        table,
                        ..
                    } = &mut *state;
                    if *tab == TABLE_TAB {
                        if let Some(asked) = crate::dialogs::research_table_tab::table_tab(
                            ui,
                            &palette,
                            &app.research_extract,
                            table,
                        ) {
                            action = Some(ViewAction::Tab(asked));
                        }
                    } else if *tab == SOURCES_TAB {
                        let rows = sources.as_ref().map(|(_, rows)| rows.as_slice());
                        sources_tab(ui, &palette, rows.unwrap_or_default(), &report, source);
                    } else if let Some(asked) = ask_tab(ui, &palette, &app.research_ask, composer) {
                        action = Some(ViewAction::Tab(asked));
                    }
                });
                ui.add_space(space::LG);
                material_hint(ui, &palette, FOOTER_HINT);
                return;
            }
            let body = (ui.available_height() - FOOTER_HEIGHT).max(0.0);
            ui.allocate_ui(egui::vec2(width, body), |ui| {
                // Hold the body's full height, so the actions stay at the
                // dialog's foot rather than under a short report.
                ui.set_min_size(egui::vec2(width, body));
                ui.set_max_width(width);
                // A line of the document body, the unit app-core counts its
                // offset in.
                let row = ui.text_style_height(&egui::TextStyle::Body).max(1.0);
                let outline_rows = state
                    .prepared
                    .as_ref()
                    .map(|(_, document)| outline(&document.sections))
                    .unwrap_or_default();
                let full = egui::Rect::from_min_size(
                    ui.available_rect_before_wrap().min,
                    egui::vec2(width, body),
                );
                let mut body_rect = full;
                if outline_rows.len() > 1 {
                    // The outline beside the body: a click scrolls the body
                    // to the heading's section.
                    let column =
                        egui::Rect::from_min_size(full.min, egui::vec2(OUTLINE_WIDTH, body));
                    body_rect.min.x += OUTLINE_WIDTH + space::MD;
                    let mut column_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(column)
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    );
                    // The outline's title names the list for a screen reader too.
                    material_hint(&mut column_ui, &palette, OUTLINE_LABEL);
                    egui::ScrollArea::vertical()
                        .id_salt("codemason_research_view_outline")
                        .show(&mut column_ui, |ui| {
                            ui.set_width(OUTLINE_WIDTH - space::MD);
                            for (section, level, heading) in &outline_rows {
                                let indent = if *level > 1 { space::MD } else { 0.0 };
                                if dense_item_option(ui, &palette, indent, heading, false).clicked()
                                {
                                    state.jump = Some(*section);
                                }
                            }
                        });
                }
                let mut body_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(body_rect)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                let mut area = egui::ScrollArea::vertical().id_salt(BODY);
                if let Some(top) = state.jump.take().and_then(|section| {
                    let heights = &state.layout.heights;
                    heights
                        .get(..section)
                        .and_then(|above| above.iter().copied().sum::<Option<f32>>())
                }) {
                    area = area.vertical_scroll_offset(top);
                } else if key_scrolled {
                    // app-core counts from the bottom (0 is the report's last
                    // line), so what the area scrolls from the top is what the
                    // room leaves past that line.
                    let room = f32::from(room_lines);
                    let from_top = (room - f32::from(offset_lines)).max(0.0) * row;
                    area = area.vertical_scroll_offset(from_top);
                }
                let output = area.show_viewport(&mut body_ui, |ui, viewport| {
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
    // A citation chip switches to the Sources tab on that source; that is the
    // viewer's own state, so it is settled here rather than in `run_action`.
    if let Some(ViewAction::Tab(TabAction::ShowSource(n))) = action {
        state.tab = SOURCES_TAB;
        state.source = Some(n);
        action = None;
    }
    // Suggestions fill the Table tab's own state.
    if let Some(ViewAction::Tab(TabAction::SuggestColumns)) = action {
        if let Some((root, name)) = &item {
            state.table.suggestions = Some(App::research_extract_suggestions(root, name));
        }
        action = None;
    }
    if let (Some(asked), Some(view)) = (&action, app.research_view.as_ref()) {
        let (name, folder) = (view.name.clone(), view.base_dir.clone());
        let refused = asked.acts_in_project() && app.research_refuse_elsewhere(&name, &folder);
        state.refused = refused.then(|| app.status.replacen("research: ", "", 1));
        if refused {
            // The question was not sent, so it stays in its field.
            if let Some(ViewAction::Tab(TabAction::Ask(question))) = action {
                state.composer = question;
            }
            action = None;
        }
    }
    if let (Some((output, row)), Some(view)) = (settled, app.research_view.as_mut()) {
        let room = (output.content_size.y - output.inner_rect.height()).max(0.0);
        let max_lines = lines(room / row);
        let at = lines((room - output.state.clamped_offset().y).max(0.0) / row).min(max_lines);
        view.max_scroll = max_lines;
        view.scroll_offset = at;
        state.pushed = Some((at, max_lines));
    }
    drop(state);
    if let Some(action) = action {
        run_action(ctx, app, action);
    }
    true
}

/// Draw the metadata line, the actions row (with Update's confirmation) and,
/// while open, the find bar (R-40).
///
/// # Returns
///
/// The action a button asked for, run once the dialog is drawn.
fn tools_rows(
    ui: &mut egui::Ui,
    palette: &crate::palette::Palette,
    app: &mut App,
    state: &mut Viewer,
) -> Option<ViewAction> {
    let meta = state.meta.as_ref().and_then(|(_, meta)| meta.clone());
    if let Some(meta) = &meta {
        let sources = if meta.sources == 1 {
            "source"
        } else {
            "sources"
        };
        material_hint(
            ui,
            palette,
            &format!(
                "{} - {} {sources} - updated {}",
                meta.status, meta.sources, meta.updated
            ),
        );
    }
    let mut action = None;
    if state.confirm_update {
        let command = meta
            .as_ref()
            .and_then(|meta| meta.invocation.clone())
            .unwrap_or_else(|| "the item's recorded command".to_string());
        material_hint(ui, palette, &format!("Update runs again: {command}"));
        ui.horizontal(|ui| {
            if focusable_small_button(ui, palette, CONFIRM_UPDATE_LABEL, None).clicked() {
                state.confirm_update = false;
                action = Some(ViewAction::Update);
            }
            if focusable_small_button(ui, palette, BACK_LABEL, None).clicked() {
                state.confirm_update = false;
            }
        });
    } else {
        ui.horizontal_wrapped(|ui| {
            if focusable_small_button(ui, palette, OPEN_FOLDER_LABEL, None).clicked() {
                action = Some(ViewAction::OpenFolder);
            }
            if focusable_small_button(ui, palette, COPY_PATH_LABEL, None).clicked() {
                action = Some(ViewAction::CopyPath);
            }
            // A deck opened in the viewer has no item frontmatter, so the
            // item's own actions are left out.
            if let Some(meta) = &meta {
                match &meta.deck {
                    Some(deck) => {
                        if focusable_small_button(ui, palette, OPEN_DECK_LABEL, None).clicked() {
                            action = Some(ViewAction::OpenDeck(deck.clone()));
                        }
                    }
                    None => {
                        if focusable_small_button(ui, palette, BUILD_DECK_LABEL, None).clicked() {
                            action = Some(ViewAction::BuildDeck);
                        }
                    }
                }
                if focusable_small_button(ui, palette, UPDATE_LABEL, None).clicked() {
                    state.confirm_update = true;
                }
                let export = focusable_small_button(ui, palette, EXPORT_LABEL, None);
                if let Some(format) = egui::Popup::menu(&export)
                    .frame(crate::material::menu::menu_frame(palette))
                    .show(|ui| {
                        codemason_app_core::app::research_menu::ExportFormat::ALL
                            .into_iter()
                            .find(|format| {
                                crate::material::menu::menu_item(
                                    ui,
                                    palette,
                                    None,
                                    format.label(),
                                    None,
                                )
                                .clicked()
                            })
                    })
                    .and_then(|shown| shown.inner)
                {
                    action = Some(ViewAction::Export(format));
                }
            }
        });
    }
    if let Some(refused) = &state.refused {
        ui.add_space(space::XS);
        error_banner(ui, palette, refused, |_| {});
        ui.add_space(space::XS);
    }
    let Some(view) = app.research_view.as_mut() else {
        return action;
    };
    if view.find.open {
        let sections = state
            .prepared
            .as_ref()
            .map(|(_, document)| document.sections.as_slice())
            .unwrap_or_default();
        let id = egui::Id::unique(FIND_LABEL);
        ui.horizontal(|ui| {
            let field = outlined_dense_field(
                ui,
                palette,
                id,
                FIND_LABEL,
                &mut state.find_text,
                FIND_WIDTH,
                false,
            );
            // Enter in the field goes to the next match: egui's single-line
            // field gives up the focus on Enter, so it is taken back to let
            // the reader keep pressing Enter.
            let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if std::mem::take(&mut view.find.focus) || entered {
                field.request_focus();
            }
            let matches = find_sections(sections, &state.find_text);
            let next = focusable_small_button(ui, palette, NEXT_MATCH_LABEL, None).clicked()
                || std::mem::take(&mut view.find.next)
                || entered;
            if field.changed() {
                state.find_at = 0;
                state.jump = matches.first().copied();
            } else if next && !matches.is_empty() {
                state.find_at = (state.find_at + 1) % matches.len();
                state.jump = matches.get(state.find_at).copied();
            }
            let count = match (state.find_text.trim().is_empty(), matches.len()) {
                (true, _) => String::new(),
                (false, 0) => "No matches".to_string(),
                (false, total) => format!("{} of {total} sections", state.find_at + 1),
            };
            material_hint(ui, palette, &count);
        });
    }
    action
}

/// Run an action the viewer's buttons asked for (R-40).
fn run_action(ctx: &egui::Context, app: &mut App, action: ViewAction) {
    let Some(view) = app.research_view.as_ref() else {
        return;
    };
    let name = view.name.clone();
    let folder = view.base_dir.clone();
    let topic = research_view_meta(&view.path)
        .map(|meta| meta.topic)
        .unwrap_or_default();
    match action {
        ViewAction::OpenFolder => {
            ctx.open_url(egui::OpenUrl::new_tab(format!(
                "file://{}",
                folder.display()
            )));
        }
        ViewAction::CopyPath => ctx.copy_text(folder.display().to_string()),
        ViewAction::OpenDeck(path) => app.research_open_deck_from_menu(&name, &path),
        ViewAction::BuildDeck => {
            // The run's card in the transcript shows its progress.
            app.research_view = None;
            app.research_run_from_card(&name, &topic, &format!("/research deck {name}"));
        }
        ViewAction::Update => {
            app.research_view = None;
            app.research_update_from_menu(&name);
        }
        // The viewer stays open; the transcript line names the written file.
        ViewAction::Export(format) => app.research_export_from_menu(&name, format),
        ViewAction::Tab(TabAction::Ask(question)) => app.research_ask_from_menu(&name, &question),
        // The run's card in the transcript shows its progress.
        ViewAction::Tab(TabAction::ResearchFurther(question)) => {
            app.research_view = None;
            app.research_continue_from_menu(&name, Some(&question));
        }
        ViewAction::Tab(TabAction::Extract(columns)) => {
            app.research_extract_from_menu(&name, columns);
        }
        ViewAction::Tab(TabAction::ExportCsv) => app.research_extract_export_csv(&name),
        // Settled in `show`, which owns the tab state.
        ViewAction::Tab(TabAction::ShowSource(_) | TabAction::SuggestColumns) => {}
    }
}
