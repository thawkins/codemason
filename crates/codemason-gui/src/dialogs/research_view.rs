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
//! A comparison has a Comparison tab and a tracker an Updates tab before the others
//! ([`super::research_comparison_tab`], [`super::research_updates_tab`]), which open
//! first with the item's newest file. What they show is read off this thread
//! ([`codemason_app_core::app::research_documents`]). The links of their documents
//! open here only as [`item_link`] allows.
//!
//! Dependencies: `egui`, `egui_commonmark` (the renderer's cache),
//! `codemason-app-core` (the view state), and this crate's Material components,
//! palette and message renderer.

use codemason_app_core::app::research_ask::WebSourceMeta;
use codemason_app_core::app::research_documents::{
    Edition, ItemLink, Reading, Wanted, item_kind, item_link,
};
use codemason_app_core::app::research_menu::{
    ResearchKind, ResearchViewMeta, report_path, research_view_meta, without_escapes,
};
use codemason_app_core::app::research_review_edit::plain_text;
use codemason_app_core::app::{App, ResearchViewFind};
use codemason_app_core::input_event::Key;
use egui::Id;
use egui_commonmark::CommonMarkCache;

use crate::dialogs::output_view::lines;
use crate::dialogs::research_comparison_tab::{ComparisonDraft, comparison_tab};
use crate::dialogs::research_updates_tab::updates_tab;
use crate::dialogs::research_view_tabs::{
    TabAction, ViewerTab, ask_tab, sources_tab, tab_labels, viewer_tabs,
};
use crate::dialogs::{material_hint, material_modal_sized, plain, send_key};
use crate::material::button::focusable_small_button;
use crate::material::dialog::dialog_headline_close;
use crate::material::feedback::{error_banner, linear_progress};
use crate::material::list::dense_item_option;
use crate::material::tabs::primary_tabs;
use crate::material::text_field::outlined_dense_field;
use crate::metrics::{space, text_size};
use crate::palette::palette_for;
use crate::panels::keyboard_owner;
use crate::panels::messages::{PreparedDocument, markdown_section, prepare_document};

/// The dialog's headline for a report, prefixed to the item's name: `Research
/// report: rust-async`.
pub const RESEARCH_VIEW_TITLE: &str = "Research report";

/// The headline for a comparison.
const COMPARISON_VIEW_TITLE: &str = "Research comparison";

/// The headline for a tracker.
const TRACKER_VIEW_TITLE: &str = "Research tracker";

/// What the viewer says while an item has a report file with no body yet.
pub const NO_REPORT_BODY: &str =
    "This item has no report body yet. Run Research > List > Update to write one.";

/// The accessible name (and hover text) of the viewer's close button (Esc).
pub const CLOSE_VIEW: &str = "Close";

/// The viewer's key legend.
pub const FOOTER_HINT: &str = "PgUp/PgDn scroll  Ctrl+PgUp/PgDn jump  Ctrl+F find  Esc close";

/// The key legend on the Comparison tab, which has no document to find text in.
const FOOTER_HINT_NO_FIND: &str = "PgUp/PgDn scroll  Ctrl+PgUp/PgDn jump  Esc close";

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

/// The scroll area of the Comparison tab.
const COMPARISON_BODY: &str = "codemason_research_view_comparison";

/// What the Report tab says while the report is read.
pub const READING_REPORT: &str = "Reading the report";

/// How soon to look again for a file that is being read.
const READING_REPAINT: std::time::Duration = std::time::Duration::from_millis(30);

/// What the viewer says when a link leads nowhere that it opens.
pub const LINK_NOT_OPENED: &str =
    "The link was not opened: it is neither a web page nor a report of this item.";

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
    /// The type of the open item, which says which tabs there are.
    kind: ResearchKind,
    /// The day of the report that was opened; `None` when it is another file.
    day: Option<String>,
    /// The active tab: an index into [`viewer_tabs`].
    tab: usize,
    /// A newsletter was opened, and the report of its item is still being read.
    awaits_report: bool,
    /// The Comparison tab's importance and chosen cell.
    comparison: ComparisonDraft,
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

impl Viewer {
    /// The active tab.
    fn active(&self) -> ViewerTab {
        let tabs = viewer_tabs(self.kind);
        tabs.get(self.tab).copied().unwrap_or_default()
    }

    /// Go to `tab`, if the open item has it.
    fn go_to(&mut self, tab: ViewerTab) {
        if let Some(at) = viewer_tabs(self.kind).iter().position(|t| *t == tab) {
            self.tab = at;
        }
    }
}

/// A tab to open an item on, asked for before the item is open.
#[derive(Debug, Clone, Default)]
struct OpenOn {
    name: String,
    /// The file that is opened; `None` for the item's newest report.
    path: Option<std::path::PathBuf>,
    tab: ViewerTab,
    /// `false` once the file could not be opened.
    opening: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl OpenOn {
    /// Whether the file that was asked for can still come.
    fn is_awaited(&self) -> bool {
        self.opening.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Whether it is `path` of the item `name`. An item's newest report is a report
    /// and never one of its newsletters.
    fn is_for(&self, name: &str, path: &std::path::Path, is_report: bool) -> bool {
        self.name == name
            && match &self.path {
                Some(asked) => asked == path,
                None => is_report,
            }
    }
}

/// The egui memory slot of the tabs to open the next items on: a `Vec<OpenOn>`, the
/// last asked for at its end.
fn open_on_id() -> Id {
    Id::unique("codemason_research_view_open_on")
}

/// Open item `name` on `tab` when its file at `path`, which `app` has just been
/// asked to open, is there. If it cannot be read, the tab is forgotten.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App that opens the file.
/// * `name` - the item.
/// * `path` - the file that is opened; `None` for the item's newest report.
/// * `tab` - the tab. An item that has no such tab opens as usual.
pub fn open_on(
    ctx: &egui::Context,
    app: &App,
    name: &str,
    path: Option<std::path::PathBuf>,
    tab: ViewerTab,
) {
    let asked = OpenOn {
        name: name.to_string(),
        path,
        tab,
        opening: std::sync::Arc::clone(&app.research_opening),
    };
    ctx.data_mut(|d| {
        // A second item can be asked for before the first is there.
        let waiting = d.get_temp_mut_or_default::<Vec<OpenOn>>(open_on_id());
        waiting.retain(OpenOn::is_awaited);
        waiting.push(asked);
    });
}

/// The egui memory slot of the keys kept from the App.
fn kept_keys_id() -> Id {
    Id::unique("codemason_research_view_keys")
}

/// Keep the arrows, `Home`, `End` and the digits for the stars and the grid of the
/// Comparison tab while one of them has the focus. The App pages the report with
/// some of these keys, and it sees a frame's keys before the viewer is drawn.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
pub fn prepare(ctx: &egui::Context) {
    use egui::Key as K;
    const KEPT: [K; 11] = [
        K::ArrowUp,
        K::ArrowDown,
        K::ArrowLeft,
        K::ArrowRight,
        K::Home,
        K::End,
        K::Num1,
        K::Num2,
        K::Num3,
        K::Num4,
        K::Num5,
    ];
    if !keyboard_owner::holds_keyboard(ctx) {
        return;
    }
    let mut kept = Vec::new();
    ctx.input_mut(|input| {
        input.events.retain(|event| {
            let ours = match event {
                egui::Event::Key { key, modifiers, .. } => {
                    modifiers.is_none() && KEPT.contains(key)
                }
                egui::Event::Text(text) => text.chars().all(|c| c.is_ascii_digit()),
                _ => false,
            };
            if ours {
                kept.push(event.clone());
            }
            !ours
        });
    });
    ctx.data_mut(|d| d.insert_temp(kept_keys_id(), kept));
}

/// Start showing the file that `app.research_view` has: which tabs its item has, the
/// one that opens, and what they are to read.
fn open_file(
    ctx: &egui::Context,
    app: &mut App,
    state: &mut Viewer,
    item: &(std::path::PathBuf, String),
) {
    let Some(view) = app.research_view.as_ref() else {
        return;
    };
    let (path, folder) = (view.path.clone(), view.base_dir.clone());
    let file = path.file_name().unwrap_or_default().to_string_lossy();
    let dated = |start: &str| Some(file.strip_prefix(start)?.strip_suffix(".md")?.to_string());
    let edition = dated("UPDATE-").and_then(|edition| edition.parse::<Edition>().ok());
    let newest = report_path(&folder);
    // The type is the item's: the report that a tracker began from still has its own.
    let kind = item_kind(&folder, &path);
    // The Report tab has the item's report, not its newsletter.
    let awaits_report = edition.is_some();
    let of_item = newest.as_deref().and_then(research_view_meta);
    let meta = if awaits_report {
        of_item
    } else {
        // What Update runs again is the item's command, also over an older report.
        research_view_meta(&path).map(|opened| match of_item {
            Some(of_item) => ResearchViewMeta {
                invocation: of_item.invocation,
                topic: of_item.topic,
                ..opened
            },
            None => opened,
        })
    };
    state.kind = kind;
    state.day = dated("RESEARCH-").or_else(|| dated("REPORT-"));
    state.awaits_report = awaits_report;
    state.meta = Some(((path.clone(), view.markdown.len()), meta));
    state.tab = 0;
    // An older report, or the original of a rewritten one, is what was asked for.
    if !awaits_report && newest.as_ref() != Some(&path) {
        state.go_to(ViewerTab::Report);
    }
    let asked = ctx.data_mut(|d| {
        let waiting = d.get_temp_mut_or_default::<Vec<OpenOn>>(open_on_id());
        waiting.retain(OpenOn::is_awaited);
        // Those of other files are still to come. Of two for this one, the last counts.
        let mut found =
            waiting.extract_if(.., |asked| asked.is_for(&item.1, &path, !awaits_report));
        found.by_ref().last()
    });
    if let Some(asked) = asked {
        state.go_to(asked.tab);
    }
    let wanted = Wanted {
        kind,
        day: state.day.clone(),
        edition,
        report: awaits_report,
    };
    if kind != ResearchKind::Report {
        app.research_documents_open(item.0.clone(), &item.1, wanted);
    }
}

/// Show the report of the item whose newsletter was opened, once it is read.
fn take_report(app: &mut App, state: &mut Viewer) {
    let Reading::Ready(report) = &app.research_documents.report else {
        return;
    };
    if let Some(view) = app.research_view.as_mut()
        && state.awaits_report
    {
        view.path.clone_from(&report.path);
        view.markdown.clone_from(&report.markdown);
        state.awaits_report = false;
        if let Some((key, _)) = state.meta.as_mut() {
            *key = (view.path.clone(), view.markdown.len());
        }
    }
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
            | Self::Tab(
                TabAction::ShowSource(_)
                | TabAction::SuggestColumns
                | TabAction::OpenEdition(_)
                | TabAction::OpenLink(_)
                | TabAction::ShowReport,
            ) => false,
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
    for (at, (section, height)) in
        (prepared.sections.iter().zip(layout.heights.iter_mut())).enumerate()
    {
        match *height {
            Some(h) if top + h < visible.min.y || top > visible.max.y => {
                // `allocate_space` adds the item spacing itself, and `h`
                // already counts it.
                ui.allocate_space(egui::vec2(width, (h - spacing).max(0.0)));
                top += h;
            }
            _ => {
                // The renderer numbers the tables of a section from 0, so without an
                // id of its own two sections would share a table's columns.
                let drawn = ui
                    .push_id(at, |ui| {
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

/// Where app-core put the document: its offset and room in lines, and whether a key
/// moved it since the last frame.
#[derive(Clone, Copy)]
struct Paged {
    offset: u16,
    room: u16,
    by_key: bool,
}

impl Paged {
    /// `area`, put where a key moved it to. A line is `row` points high.
    fn apply(self, area: egui::ScrollArea, row: f32) -> egui::ScrollArea {
        if !self.by_key {
            return area;
        }
        // app-core counts from the bottom (0 is the report's last line), so what
        // the area scrolls from the top is what the room leaves past that line.
        let from_top = (f32::from(self.room) - f32::from(self.offset)).max(0.0) * row;
        area.vertical_scroll_offset(from_top)
    }
}

/// The scroll area a body settled in, and the height of its lines.
type Settled = (egui::scroll_area::ScrollAreaOutput<()>, f32);

/// A document of the open item: its file, its text and the folder of its pictures.
struct Document<'a> {
    path: std::path::PathBuf,
    text: &'a str,
    folder: &'a std::path::Path,
    /// Whether the list of its headings is beside it.
    outlined: bool,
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
    // The keys that `prepare` kept from the App are for what is drawn below.
    if let Some(kept) = ctx.data_mut(|d| d.remove_temp::<Vec<egui::Event>>(kept_keys_id())) {
        ctx.input_mut(|input| input.events.extend(kept));
    }
    // The Ask thread and the sources belong to the open item, which can be one
    // of another project than the window's.
    let item = app.research_view.as_ref().map(|view| {
        let root = view.research_root().map(std::path::Path::to_path_buf);
        let root = root.unwrap_or_else(|| app.cwd_path.join("research"));
        (root, view.name.clone())
    });
    // The metadata is read once per report, as the document is prepared.
    let key = (app.research_view.as_ref()).map(|view| (view.path.clone(), view.markdown.len()));
    if let (Some(key), Some(item)) = (key, &item)
        && state.meta.as_ref().is_none_or(|(k, _)| *k != key)
    {
        open_file(ctx, app, &mut state, item);
        state.find_text.clear();
        state.find_at = 0;
        state.confirm_update = false;
        state.refused = None;
        state.comparison.clear();
        state.source = None;
        // A different report (another project's item of the same name, or
        // a newer run) has different captured sources.
        state.sources = None;
    }
    if state.kind != ResearchKind::Report {
        if app.research_documents.poll() {
            ctx.request_repaint_after(READING_REPAINT);
        }
        take_report(app, &mut state);
    }
    if let Some((root, name)) = item.clone() {
        app.research_ask_load_from(root.clone(), &name);
        app.research_extract_load_from(root.clone(), &name);
        if state.sources.as_ref().is_none_or(|(n, _)| *n != name) {
            let sources = App::research_sources(&root, &name);
            state.sources = Some((name, sources));
        }
    }
    let headline = match state.kind {
        ResearchKind::Report => RESEARCH_VIEW_TITLE,
        ResearchKind::Compare => COMPARISON_VIEW_TITLE,
        ResearchKind::Track => TRACKER_VIEW_TITLE,
    };
    let title = format!(
        "{headline}: {}",
        (app.research_view.as_ref()).map_or("", |view| view.name.as_str())
    );
    let mut action = None;
    let paged = Paged {
        offset: offset_lines,
        room: room_lines,
        by_key: pushed.is_some_and(|(at, _)| at != offset_lines),
    };
    let commands = ctx.output(|o| o.commands.len());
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
            if state.active() == ViewerTab::Comparison
                && let Some(view) = app.research_view.as_mut()
            {
                // Its names are in no document, so nothing would be found.
                view.find = ResearchViewFind::default();
            }
            action = tools_rows(ui, &palette, app, &mut state);
            primary_tabs(ui, &palette, &tab_labels(state.kind), &mut state.tab);
            ui.add_space(space::SM);
            let width = ui.available_width();
            let body = (ui.available_height() - FOOTER_HEIGHT).max(0.0);
            let has_find = state.active() != ViewerTab::Comparison;
            // Each item keeps where it was scrolled to by itself.
            let place = Id::unique(("codemason_research_view_item", &item));
            let draw = |ui: &mut egui::Ui| {
                // Hold the body's full height, so the actions stay at the
                // dialog's foot rather than under a short report.
                ui.set_min_size(egui::vec2(width, body));
                ui.set_max_width(width);
                let Some(view) = app.research_view.as_ref() else {
                    return;
                };
                let asked = match state.active() {
                    ViewerTab::Report if state.awaits_report => {
                        if let Reading::Failed(why) = &app.research_documents.report {
                            error_banner(ui, &palette, &plain_text(why), |_| {});
                        } else {
                            material_hint(ui, &palette, READING_REPORT);
                            linear_progress(ui, &palette, None);
                        }
                        None
                    }
                    ViewerTab::Report => {
                        let document = Document {
                            path: view.path.clone(),
                            text: &view.markdown,
                            folder: &view.base_dir,
                            outlined: true,
                        };
                        settled = Some(document_body(ui, &palette, &mut state, &document, paged));
                        None
                    }
                    ViewerTab::Comparison => {
                        // A line of the document body, the unit app-core counts its
                        // offset in.
                        let row = ui.text_style_height(&egui::TextStyle::Body).max(1.0);
                        let area = egui::ScrollArea::vertical()
                            .id_salt(COMPARISON_BODY)
                            .auto_shrink([false, false]);
                        let mut asked = None;
                        let output = paged.apply(area, row).show(ui, |ui| {
                            let saved = &app.research_documents.comparison;
                            let Viewer {
                                comparison: draft,
                                day,
                                ..
                            } = &mut *state;
                            let day = day.as_deref();
                            asked = comparison_tab(ui, &palette, saved, draft, body, day, place);
                        });
                        settled = Some((output, row));
                        asked
                    }
                    ViewerTab::Updates => {
                        let documents = &app.research_documents;
                        let edition = documents.edition.as_ref().map(ToString::to_string);
                        updates_tab(ui, &palette, documents, |ui, text| {
                            let file = format!("UPDATE-{}.md", edition.unwrap_or_default());
                            let document = Document {
                                path: view.base_dir.join(file),
                                text,
                                folder: &view.base_dir,
                                outlined: false,
                            };
                            settled =
                                Some(document_body(ui, &palette, &mut state, &document, paged));
                        })
                    }
                    ViewerTab::Sources => {
                        let Viewer {
                            sources, source, ..
                        } = &mut *state;
                        let rows = sources.as_ref().map(|(_, rows)| rows.as_slice());
                        let rows = rows.unwrap_or_default();
                        sources_tab(ui, &palette, rows, &view.markdown, source);
                        None
                    }
                    ViewerTab::Ask => ask_tab(ui, &palette, &app.research_ask, &mut state.composer),
                    ViewerTab::Table => crate::dialogs::research_table_tab::table_tab(
                        ui,
                        &palette,
                        &app.research_extract,
                        &mut state.table,
                    ),
                };
                if let Some(asked) = asked {
                    action = Some(ViewAction::Tab(asked));
                }
            };
            ui.allocate_ui(egui::vec2(width, body), |ui| ui.push_id(place, draw));
            ui.add_space(space::LG);
            let hint = if has_find {
                FOOTER_HINT
            } else {
                FOOTER_HINT_NO_FIND
            };
            material_hint(ui, &palette, hint);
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
        state.go_to(ViewerTab::Sources);
        state.source = Some(n);
        action = None;
    }
    // So are the tabs, and the edition that the Updates tab shows.
    if let Some(ViewAction::Tab(TabAction::ShowReport)) = action {
        state.go_to(ViewerTab::Report);
        action = None;
    }
    if let Some(ViewAction::Tab(TabAction::OpenEdition(edition))) = action {
        app.research_documents.open_edition(edition);
        ctx.request_repaint();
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
    // Every document here is page and model text, so a link in one is not left to
    // egui, which would open anything, a local file too.
    let mut links = take_links(ctx, commands);
    if let Some(ViewAction::Tab(TabAction::OpenLink(target))) = action {
        links.push(target);
        action = None;
    }
    for target in links {
        follow_link(ctx, app, &mut state, &target);
    }
    if let (Some((output, row)), Some(view)) = (settled, app.research_view.as_mut()) {
        let room = (output.content_size.y - output.inner_rect.height()).max(0.0);
        let max_lines = lines(room / row);
        let at = lines((room - output.state.clamped_offset().y).max(0.0) / row).min(max_lines);
        view.max_scroll = max_lines;
        view.scroll_offset = at;
        state.pushed = Some((at, max_lines));
    }
    let topic = (state.meta.as_ref())
        .and_then(|(_, meta)| Some(meta.as_ref()?.topic.clone()))
        .unwrap_or_default();
    // Export writes the document that is open.
    let edition = (state.active() == ViewerTab::Updates)
        .then(|| app.research_documents.edition.clone())
        .flatten();
    drop(state);
    if let Some(action) = action {
        run_action(ctx, app, action, &topic, edition);
    }
    true
}

/// Take the links that were pressed since the output had `from` commands.
fn take_links(ctx: &egui::Context, from: usize) -> Vec<String> {
    ctx.output_mut(|output| {
        let since = output.commands.split_off(from.min(output.commands.len()));
        let mut links = Vec::new();
        for command in since {
            match command {
                egui::OutputCommand::OpenUrl(open) => links.push(open.url),
                other => output.commands.push(other),
            }
        }
        links
    })
}

/// Open what the link `target` of the open item leads to, or say that it leads
/// nowhere.
fn follow_link(ctx: &egui::Context, app: &mut App, state: &mut Viewer, target: &str) {
    let Some(view) = app.research_view.as_ref() else {
        return;
    };
    let name = view.name.clone();
    state.refused = None;
    match item_link(&view.base_dir, target) {
        ItemLink::Web(url) => {
            if let Err(why) = app.open_url(&url) {
                state.refused = Some(plain_text(&why));
            }
        }
        ItemLink::Report(path) if path == view.path => state.go_to(ViewerTab::Report),
        ItemLink::Report(path) => {
            app.research_open_deck_from_menu(&name, &path);
            open_on(ctx, app, &name, Some(path), ViewerTab::Report);
        }
        ItemLink::Nowhere => state.refused = Some(LINK_NOT_OPENED.to_string()),
    }
}

/// Draw `document` in what is left of `ui`, with the list of its headings beside it
/// when it is to have one.
///
/// # Returns
///
/// Where the document settled.
fn document_body(
    ui: &mut egui::Ui,
    palette: &crate::palette::Palette,
    state: &mut Viewer,
    document: &Document<'_>,
    paged: Paged,
) -> Settled {
    let Viewer {
        cache,
        prepared,
        layout,
        jump,
        ..
    } = state;
    let key = (document.path.clone(), document.text.len());
    if prepared.as_ref().is_none_or(|(k, _)| *k != key) {
        *prepared = Some((key, prepare_document(document.text)));
        layout.clear();
    }
    let sections = (prepared.as_ref())
        .map(|(_, document)| document.sections.as_slice())
        .unwrap_or_default();
    // A line of the document body, the unit app-core counts its offset in.
    let row = ui.text_style_height(&egui::TextStyle::Body).max(1.0);
    let headings = if document.outlined {
        outline(sections)
    } else {
        Vec::new()
    };
    let full = ui.available_rect_before_wrap();
    let mut body_rect = full;
    if headings.len() > 1 {
        // The outline beside the body: a click scrolls the body to the
        // heading's section.
        let column = egui::Rect::from_min_size(full.min, egui::vec2(OUTLINE_WIDTH, full.height()));
        body_rect.min.x += OUTLINE_WIDTH + space::MD;
        let mut column_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(column)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        // The outline's title names the list for a screen reader too.
        material_hint(&mut column_ui, palette, OUTLINE_LABEL);
        egui::ScrollArea::vertical()
            .id_salt("codemason_research_view_outline")
            .show(&mut column_ui, |ui| {
                ui.set_width(OUTLINE_WIDTH - space::MD);
                for (section, level, heading) in &headings {
                    let indent = if *level > 1 { space::MD } else { 0.0 };
                    if dense_item_option(ui, palette, indent, heading, false).clicked() {
                        *jump = Some(*section);
                    }
                }
            });
    }
    let mut body_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(body_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    let area = egui::ScrollArea::vertical();
    // Each document keeps a place of its own.
    let area = area.id_salt((BODY, &document.path));
    let jump_to = jump.take().and_then(|section| {
        let above = layout.heights.get(..section)?;
        above.iter().copied().sum::<Option<f32>>()
    });
    let area = match jump_to {
        Some(top) => area.vertical_scroll_offset(top),
        None => paged.apply(area, row),
    };
    let output = area.show_viewport(&mut body_ui, |ui, viewport| {
        if document.text.trim().is_empty() {
            material_hint(ui, palette, NO_REPORT_BODY);
        } else if let Some((_, prepared)) = prepared.as_ref() {
            draw_sections(ui, cache, prepared, layout, viewport, document.folder);
        }
    });
    (output, row)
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

/// Run an action the viewer's buttons asked for (R-40). `topic` is the open item's,
/// and `edition` the open newsletter, if one is open.
fn run_action(
    ctx: &egui::Context,
    app: &mut App,
    action: ViewAction,
    topic: &str,
    edition: Option<Edition>,
) {
    let Some(view) = app.research_view.as_ref() else {
        return;
    };
    let name = view.name.clone();
    let (folder, open) = (view.base_dir.clone(), view.path.clone());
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
            app.research_run_from_card(&name, topic, &format!("/research deck {name}"));
        }
        ViewAction::Update => {
            app.research_view = None;
            app.research_update_from_menu(&name);
        }
        // The viewer stays open; the transcript line names the written file.
        ViewAction::Export(format) => match edition {
            Some(edition) => app.research_export_edition_from_menu(&name, edition, format),
            None => app.research_export_report_from_menu(&name, &open, format),
        },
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
        ViewAction::Tab(
            TabAction::ShowSource(_)
            | TabAction::SuggestColumns
            | TabAction::OpenEdition(_)
            | TabAction::OpenLink(_)
            | TabAction::ShowReport,
        ) => {}
    }
}
