//! The Code Index dialog: what the code index is doing, how big its index is
//! and where it lives on disk.
//!
//! The Home tab's **Resources > CodeIndex** ([`crate::ribbon`]) opens it
//! ([`open`]); [`show`] draws it in a Material dialog until the Close button,
//! Esc or a click outside dismisses it. While it is open the shell sends no
//! keys or menu commands to the App ([`is_open`] and
//! [`crate::dialogs::overlay_open`]), so nothing acts on the session behind it.
//!
//! The report ([`report`]) is read with the same lock-free probes
//! `/codeindex show` uses - `CodeIndex::try_status`, `graph_busy` and
//! `reindex_progress` - so a background reindex or graph build leaves the
//! window answering rather than frozen, and the dialog says what that
//! background work is doing instead of showing figures it cannot read. The
//! graph's totals come from the status that same probe returned, not from a
//! second graph query, so drawing the dialog runs no uncached scan per frame.
//!
//! Whether it is open is GUI state (egui memory), not App state: no other
//! frontend draws it.
//!
//! Every row is a Material list item, its caption as the headline and its value
//! as the supporting line: that line is elided when it does not fit and shows
//! whole on hover, so a long language breakdown or a reindex's progress can
//! always be read. The index's path is drawn separately, as a wrapped line
//! under its own caption, because it is long enough that an ellipsis would hide
//! all of it.
//!
//! Dependencies: `egui`, `codemason-app-core` (the App and the code index it
//! holds), `codemason-codeindex` (the status it reports), `codemason-storage`
//! (the project root an unopened index would live under), `codemason-types`
//! (sizes), and this crate's Material components and palette.

use codemason_app_core::app::App;
use codemason_codeindex::CodeIndex;
use codemason_codeindex::types::IndexStats;
use codemason_types::strutil::format_size;
use egui::Id;

use crate::dialogs::{material_hint, material_modal_response};
use crate::material::button::{ButtonKind, button};
use crate::material::dialog::dialog_actions;
use crate::material::list::list_item;
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};

/// Title of the dialog, also its accessible name.
pub const CODE_INDEX_TITLE: &str = "Code Index";

/// The button that closes the dialog.
pub const CLOSE_CODE_INDEX: &str = "Close";

/// The caption over the index's location.
pub const LOCATION_LABEL: &str = "Location";

/// The project-relative folder the index keeps its database and its full-text
/// index in ([`codemason_codeindex::types::CodeIndexConfig::index_dir`]).
const INDEX_DIR: [&str; 2] = [".codemason", "codeindex"];

/// Width of the dialog's content, in points.
const WIDTH: f32 = 560.0;

/// How a stored instant is written: sortable, and unambiguous about its zone.
const STAMP: &str = "%Y-%m-%d %H:%M UTC";

/// The report the dialog draws, and what `/codeindex status` says in words.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// The table: what each row names, and what it says.
    pub rows: Vec<(String, String)>,
    /// Where the index keeps its files, whether or not it is open.
    pub location: String,
    /// What to do about what the report shows, when there is something to do
    /// (the index is off, locked by a background run, or its search index is
    /// empty).
    pub hint: Option<String>,
}

/// Read the App's code index into the report the dialog shows.
///
/// # Arguments
///
/// * `app` - the App; its `code_index` and `code_index_enabled` are the index
///   this project runs with.
///
/// # Returns
///
/// What the index reports now, or why it reports nothing.
#[must_use]
pub fn report(app: &App) -> Report {
    let enabled = if app.code_index_enabled { "Yes" } else { "No" };
    let Some(index) = app.code_index.as_deref() else {
        // No index is open for this project: say where it would live and how
        // to open one. The root is the checkout's, not the session
        // directory's - a session may run in a subdirectory of it - because
        // that is the root `/codeindex on` and the project services open the
        // index under.
        let root = codemason_storage::project_root(&app.cwd_path.display().to_string());
        let hint = if app.code_index_enabled {
            "The index is enabled but is not open. Open or retry it with \
             /codeindex on."
        } else {
            "The code index is off. Turn it on with /codeindex on."
        };
        return Report {
            rows: vec![
                (String::from("Status"), String::from("Not active")),
                (String::from("Enabled"), String::from(enabled)),
            ],
            location: location(&root),
            hint: Some(String::from(hint)),
        };
    };
    let mut rows = vec![(String::from("Enabled"), String::from(enabled))];
    let hint = match index.try_status() {
        Some(stats) => {
            rows.insert(0, (String::from("Status"), status(index)));
            rows.extend(stats_rows(&stats));
            rows.push((String::from("Graph"), graph(index, &stats)));
            fts_warning(&stats)
        }
        // The store or FTS lock is held by a background run: report what the
        // lock-free counters say instead of waiting for it.
        None => {
            rows.insert(0, (String::from("Status"), busy(index)));
            Some(String::from(
                "The index is held by a background operation. Wait for it to \
                 finish, then open this dialog again for its size and \
                 statistics.",
            ))
        }
    };
    Report {
        rows,
        location: location(&index.project_root().to_string_lossy()),
        hint,
    }
}

/// The rows of an index that answered: what it holds, how big it is and when
/// it last ran.
///
/// # Arguments
///
/// * `stats` - the index's status.
///
/// # Returns
///
/// The rows, in the order the dialog draws them.
fn stats_rows(stats: &IndexStats) -> Vec<(String, String)> {
    let mut rows = vec![
        (String::from("Files indexed"), count(stats.files_indexed)),
        (String::from("Symbols"), count(stats.total_symbols)),
        (String::from("References"), count(stats.total_references)),
        (
            String::from("Full-text documents"),
            count(stats.fts_doc_count),
        ),
        (
            String::from("Indexed source"),
            format_size(stats.total_bytes),
        ),
        (
            String::from("Index size"),
            format_size(stats.index_size_bytes),
        ),
    ];
    if !stats.languages.is_empty() {
        let languages: Vec<String> = stats
            .languages
            .iter()
            .map(|(language, files)| format!("{language} ({})", count(*files)))
            .collect();
        rows.push((String::from("Languages"), languages.join(", ")));
    }
    if let Some(stamp) = stats.last_full_index {
        rows.push((
            String::from("Last full index"),
            stamp.format(STAMP).to_string(),
        ));
    }
    if let Some(stamp) = stats.last_incremental_update {
        rows.push((
            String::from("Last incremental update"),
            stamp.format(STAMP).to_string(),
        ));
    }
    rows
}

/// What the index is doing now, for the status row of an index that answered.
///
/// A reindex parses its chunks without holding the store lock and yields between
/// them, so the status probe can answer all the way through one: the running
/// operation is reported from the progress counters even when the figures came
/// back.
///
/// # Arguments
///
/// * `index` - the code index.
///
/// # Returns
///
/// `Active`, or the background run that is still working.
fn status(index: &CodeIndex) -> String {
    activity(index).unwrap_or_else(|| String::from("Active"))
}

/// What the index is doing now, when it could not answer: which background run
/// holds it.
///
/// # Arguments
///
/// * `index` - the code index.
///
/// # Returns
///
/// The status row's value.
fn busy(index: &CodeIndex) -> String {
    activity(index).unwrap_or_else(|| String::from("Busy - a background operation holds the index"))
}

/// The background operation the index is running, read from its lock-free
/// counters.
///
/// # Arguments
///
/// * `index` - the code index.
///
/// # Returns
///
/// The reindex in progress, else the graph build, or `None` when neither runs.
fn activity(index: &CodeIndex) -> Option<String> {
    let (done, total) = index.reindex_progress();
    if total > 0 && done < total {
        return Some(format!("Reindexing ({done} of {total} files)"));
    }
    graph_progress(index).map(|progress| format!("Building the code graph ({progress})"))
}

/// The graph build's progress, when one is running.
///
/// # Arguments
///
/// * `index` - the code index.
///
/// # Returns
///
/// `done of total files`, or `in progress` before the file count is known.
fn graph_progress(index: &CodeIndex) -> Option<String> {
    if !index.graph_busy() {
        return None;
    }
    let (done, total) = index.graph_build_progress();
    Some(if total > 0 {
        format!("{done} of {total} files")
    } else {
        String::from("in progress")
    })
}

/// The graph row: what the semantic edge graph holds, or that it has not been
/// built.
///
/// The totals come from the status the caller already read rather than from
/// [`CodeIndex::try_graph_status`], which aggregates them with a dozen separate
/// COUNT queries - including the de-duplicated union behind the node count - on
/// every call: the dialog is redrawn each frame, so that would stall it
/// repeatedly on a large graph. [`IndexStats`] carries the same three totals,
/// computed once per status probe.
///
/// # Arguments
///
/// * `index` - the code index, for whether a build is running.
/// * `stats` - the status the index just reported.
///
/// # Returns
///
/// The row's value.
fn graph(index: &CodeIndex, stats: &IndexStats) -> String {
    let building = graph_progress(index);
    if stats.graph_total_edges == 0 {
        return building.unwrap_or_else(|| String::from("Not built - run /codeindex graph build"));
    }
    let mut value = format!(
        "{} edges, {} nodes, {} communities",
        count(stats.graph_total_edges),
        count(stats.graph_nodes),
        count(stats.graph_communities)
    );
    if let Some(progress) = building {
        value.push_str(&format!(" - rebuilding ({progress})"));
    }
    value
}

/// What to do when the full-text index does not match the symbols it should
/// search, as `/codeindex show` warns.
///
/// # Arguments
///
/// * `stats` - the index's status.
///
/// # Returns
///
/// The warning, when there is one.
#[must_use]
pub fn fts_warning(stats: &IndexStats) -> Option<String> {
    if stats.total_symbols == 0 {
        return None;
    }
    if stats.fts_doc_count == 0 {
        return Some(String::from(
            "The full-text index is empty, so code search will not work. \
             Rebuild it with /codeindex rebuild.",
        ));
    }
    if (stats.fts_doc_count as f64 / stats.total_symbols as f64) < 0.5 {
        return Some(format!(
            "The full-text index may be out of sync ({} documents for {} \
             symbols). Rebuild it with /codeindex rebuild.",
            count(stats.fts_doc_count),
            count(stats.total_symbols)
        ));
    }
    None
}

/// Where the index keeps its files, under project root `root`.
///
/// # Arguments
///
/// * `root` - the project's root directory.
///
/// # Returns
///
/// `<root>/.codemason/codeindex`.
fn location(root: &str) -> String {
    let mut path = std::path::PathBuf::from(root);
    for part in INDEX_DIR {
        path.push(part);
    }
    path.display().to_string()
}

/// `n` with thousands separators, so a symbol count reads at a glance.
///
/// # Arguments
///
/// * `n` - the count.
///
/// # Returns
///
/// The count, e.g. `1,234,567`.
#[must_use]
pub fn count(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// The egui memory slot of whether the dialog is open.
fn open_id() -> Id {
    Id::unique("codemason_code_index")
}

/// Open the Code Index dialog.
///
/// # Arguments
///
/// * `ctx` - the window's context.
pub fn open(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(open_id(), true));
}

/// Whether the Code Index dialog is open.
///
/// # Arguments
///
/// * `ctx` - the window's context.
#[must_use]
pub fn is_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(open_id())).unwrap_or(false)
}

/// Draw the dialog while it is open.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App whose code index is reported.
/// * `palette` - the colours.
///
/// # Returns
///
/// `true` while the dialog is open.
pub fn show(ctx: &egui::Context, app: &App, palette: &Palette) -> bool {
    if !is_open(ctx) {
        return false;
    }
    let report = report(app);
    let mut close = false;
    let modal = material_modal_response(
        ctx,
        palette,
        "codemason_code_index_modal",
        CODE_INDEX_TITLE,
        WIDTH,
        |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            // The value is the supporting line, which is elided and shows whole
            // on hover; as trailing text it would be cut and give no way to
            // read the rest, and it would squeeze the caption to do it.
            for (label, value) in &report.rows {
                list_item(ui, palette, label, Some(value.as_str()), None, false);
            }
            ui.add_space(space::MD);
            // An ellipsis would hide most of a path, so it is a wrapped line of
            // its own under its caption.
            ui.label(
                egui::RichText::new(LOCATION_LABEL)
                    .size(text_size::SMALL)
                    .color(rgb(palette.m3.on_surface_variant)),
            );
            ui.label(
                egui::RichText::new(&report.location)
                    .monospace()
                    .size(text_size::SMALL)
                    .color(rgb(palette.m3.on_surface)),
            );
            ui.add_space(space::LG);
            dialog_actions(ui, |ui| {
                close = button(ui, palette, ButtonKind::Text, None, CLOSE_CODE_INDEX).clicked();
            });
            if let Some(hint) = &report.hint {
                ui.add_space(space::MD);
                material_hint(ui, palette, hint);
            }
        },
    );
    // Esc or a click outside closes it too.
    if close || modal.should_close() {
        ctx.data_mut(|d| d.remove::<bool>(open_id()));
    }
    true
}
