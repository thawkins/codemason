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
//! A value in a lifecycle state is drawn in that state's colour, so the dialog
//! answers "is the index all right?" before any figure is read: green
//! ([`State::Ready`]) for an index that is answering and a graph that is built,
//! orange ([`State::Working`]) for a reindex, a graph build, or a lock a
//! background run holds, yellow ([`State::Attention`]) for an enabled index that
//! never opened and a graph never built - each row naming the command that fixes
//! it - and red ([`State::Broken`]) for an empty full-text index, which breaks
//! code search. A plain figure (a count, a size, a timestamp) has no state and
//! stays in the ordinary supporting role, as does an index the project turned
//! off on purpose. That colour is lifted to a readable contrast on the dialog's
//! own surface ([`row_colours`]): a state role is picked to read as a dot or a
//! badge, and several themes' roles are too dim to carry 11-point text.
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
use crate::material::list::{ListColors, list_item_inked};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, readable_text, rgb};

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

/// The lifecycle state a row's value is in, which decides its colour.
///
/// These are the window's four state colours, so the dialog reads the same way
/// as the rest of the window: green is ready, orange is work underway, yellow
/// wants you and red is broken. A neutral notice (blue) is never a state, and a
/// figure with no state at all is drawn in the ordinary supporting role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Ready and healthy: the index is answering, or the graph is built.
    Ready,
    /// Work is underway: a reindex, a graph build, or a lock a background run
    /// holds while it works.
    Working,
    /// Something wants attention: nothing is broken, but there is a step to
    /// take, and the row names it.
    Attention,
    /// Broken: a capability will not work until it is rebuilt.
    Broken,
}

impl State {
    /// The colour this state is named by, from the theme's state roles.
    ///
    /// This is the role itself, as the rest of the window draws it on a dot, a
    /// fill or a badge. It is not necessarily readable as small text: see
    /// [`row_colours`], which lifts it for the supporting line that carries it.
    ///
    /// # Arguments
    ///
    /// * `palette` - the colours.
    ///
    /// # Returns
    ///
    /// `success` for [`State::Ready`], `progress` for [`State::Working`],
    /// `warning` for [`State::Attention`] and `error` for [`State::Broken`].
    #[must_use]
    pub fn colour(self, palette: &Palette) -> egui::Color32 {
        match self {
            Self::Ready => palette.success,
            Self::Working => palette.progress,
            Self::Attention => palette.warning,
            Self::Broken => palette.error,
        }
    }
}

/// The list colours one row is drawn in.
///
/// A row in a state takes that state's colour in the supporting line, lifted
/// until it reads at [`crate::palette::TEXT_CONTRAST`] on the dialog's own
/// `surface_container_high` fill: a state role is picked to read as a dot or a
/// badge, and several themes' roles fall under the 4.5:1 small text asks for on
/// that surface (nord's `error` and `progress` reach 2.85:1 and 3.33:1). A row
/// with no state keeps the ordinary supporting role.
///
/// # Arguments
///
/// * `palette` - the colours.
/// * `state` - the state the row's value is in, or `None` for a bare figure.
///
/// # Returns
///
/// The colours of the row's list item.
#[must_use]
pub fn row_colours(palette: &Palette, state: Option<State>) -> ListColors {
    match state {
        Some(state) => ListColors {
            variant: readable_text(
                rgb(palette.m3.surface_container_high),
                state.colour(palette),
            ),
            ..ListColors::normal(palette)
        },
        None => ListColors::normal(palette),
    }
}

/// One row of the report: what it names, what it says, and how to read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The caption, e.g. `Status`.
    pub label: String,
    /// The value, drawn as the supporting line under the caption.
    pub value: String,
    /// The state the value is in, which colours it; `None` for a figure that
    /// has no state - a count, a size, a timestamp, or a deliberate "off".
    pub state: Option<State>,
}

impl Row {
    /// A row whose value is a figure with no lifecycle state.
    ///
    /// # Arguments
    ///
    /// * `label` - the caption.
    /// * `value` - what it says.
    ///
    /// # Returns
    ///
    /// The row, in the ordinary supporting colour.
    fn plain(label: &str, value: impl Into<String>) -> Self {
        Self {
            label: String::from(label),
            value: value.into(),
            state: None,
        }
    }

    /// A row whose value is in `state`, which colours it.
    ///
    /// # Arguments
    ///
    /// * `label` - the caption.
    /// * `value` - what it says.
    /// * `state` - the state to colour it with, or `None` for a plain figure.
    ///
    /// # Returns
    ///
    /// The row.
    fn with_state(label: &str, value: impl Into<String>, state: Option<State>) -> Self {
        Self {
            label: String::from(label),
            value: value.into(),
            state,
        }
    }
}

/// The report the dialog draws, and what `/codeindex status` says in words.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// The table: what each row names, what it says, and its state.
    pub rows: Vec<Row>,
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
                // An index the project turned off is deliberately idle, so its
                // row stays plain; one that is enabled but never opened has a
                // step waiting, which the hint below names.
                Row::with_state(
                    "Status",
                    "Not active",
                    app.code_index_enabled.then_some(State::Attention),
                ),
                Row::plain("Enabled", enabled),
            ],
            location: location(&root),
            hint: Some(String::from(hint)),
        };
    };
    let mut rows = vec![Row::plain("Enabled", enabled)];
    let hint = match index.try_status() {
        Some(stats) => {
            rows.insert(0, status_row(index));
            rows.extend(stats_rows(&stats));
            rows.push(graph(index, &stats));
            fts_warning(&stats)
        }
        // The store or FTS lock is held by a background run: report what the
        // lock-free counters say instead of waiting for it.
        None => {
            rows.insert(0, busy_row(index));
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
fn stats_rows(stats: &IndexStats) -> Vec<Row> {
    let mut rows = vec![
        Row::plain("Files indexed", count(stats.files_indexed)),
        Row::plain("Symbols", count(stats.total_symbols)),
        Row::plain("References", count(stats.total_references)),
        // The only figure that carries a state: an empty full-text index breaks
        // code search, and one holding too little of it degrades it.
        Row::with_state(
            "Full-text documents",
            count(stats.fts_doc_count),
            fts_state(stats),
        ),
        Row::plain("Indexed source", format_size(stats.total_bytes)),
        Row::plain("Index size", format_size(stats.index_size_bytes)),
    ];
    if !stats.languages.is_empty() {
        let languages: Vec<String> = stats
            .languages
            .iter()
            .map(|(language, files)| format!("{language} ({})", count(*files)))
            .collect();
        rows.push(Row::plain("Languages", languages.join(", ")));
    }
    if let Some(stamp) = stats.last_full_index {
        rows.push(Row::plain(
            "Last full index",
            stamp.format(STAMP).to_string(),
        ));
    }
    if let Some(stamp) = stats.last_incremental_update {
        rows.push(Row::plain(
            "Last incremental update",
            stamp.format(STAMP).to_string(),
        ));
    }
    rows
}

/// The status row of an index that answered.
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
/// The row: `Active`, which is ready, or the background run that is still
/// working, which is in progress.
fn status_row(index: &CodeIndex) -> Row {
    match activity(index) {
        Some(activity) => Row::with_state("Status", activity, Some(State::Working)),
        None => Row::with_state("Status", "Active", Some(State::Ready)),
    }
}

/// The status row of an index that could not answer: which background run holds
/// it.
///
/// A run that holds the index holds it to work on it, so the row is in the
/// working state whether or not its counters name it.
///
/// # Arguments
///
/// * `index` - the code index.
///
/// # Returns
///
/// The row.
fn busy_row(index: &CodeIndex) -> Row {
    let value = activity(index)
        .unwrap_or_else(|| String::from("Busy - a background operation holds the index"));
    Row::with_state("Status", value, Some(State::Working))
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
/// The row: ready once the graph holds edges and no build is running, in
/// progress while one builds, and an alert when nothing has been built - the row
/// then names the command that builds it.
fn graph(index: &CodeIndex, stats: &IndexStats) -> Row {
    let building = graph_progress(index);
    if stats.graph_total_edges == 0 {
        return match building {
            Some(progress) => Row::with_state("Graph", progress, Some(State::Working)),
            None => Row::with_state(
                "Graph",
                "Not built - run /codeindex graph build",
                Some(State::Attention),
            ),
        };
    }
    let mut value = format!(
        "{} edges, {} nodes, {} communities",
        count(stats.graph_total_edges),
        count(stats.graph_nodes),
        count(stats.graph_communities)
    );
    let state = match building {
        Some(progress) => {
            value.push_str(&format!(" - rebuilding ({progress})"));
            State::Working
        }
        None => State::Ready,
    };
    Row::with_state("Graph", value, Some(state))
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
    if fts_out_of_step(stats) {
        return Some(format!(
            "The full-text index may be out of sync ({} documents for {} \
             symbols). Rebuild it with /codeindex rebuild.",
            count(stats.fts_doc_count),
            count(stats.total_symbols)
        ));
    }
    None
}

/// Whether the full-text index holds fewer than half the documents its symbol
/// count calls for.
///
/// # Arguments
///
/// * `stats` - the index's status.
///
/// # Returns
///
/// `true` when it is behind, which [`fts_warning`] reports and [`fts_state`]
/// colours as an alert.
fn fts_out_of_step(stats: &IndexStats) -> bool {
    stats.total_symbols > 0 && (stats.fts_doc_count as f64 / stats.total_symbols as f64) < 0.5
}

/// How the full-text document count reads: broken when the index is empty, an
/// alert when it is out of step with the symbols it should search, and plain
/// when it is healthy.
///
/// The judgements are [`fts_warning`]'s, so the figure's colour and the hint
/// under the rows agree.
///
/// # Arguments
///
/// * `stats` - the index's status.
///
/// # Returns
///
/// The state to colour the row with, or `None` when there is nothing to report
/// (no symbols indexed yet, or a full-text index in step).
#[must_use]
pub fn fts_state(stats: &IndexStats) -> Option<State> {
    if stats.total_symbols == 0 {
        return None;
    }
    if stats.fts_doc_count == 0 {
        return Some(State::Broken);
    }
    fts_out_of_step(stats).then_some(State::Attention)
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
            for row in &report.rows {
                // A value in a lifecycle state is drawn in that state's colour,
                // lifted to a readable contrast; a bare figure keeps the
                // ordinary supporting role.
                list_item_inked(
                    ui,
                    palette,
                    &row.label,
                    Some(&row.value),
                    None,
                    false,
                    row_colours(palette, row.state),
                    |_| (),
                );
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
            if let Some(hint) = &report.hint {
                ui.add_space(space::LG);
                material_hint(ui, palette, hint);
            }
            ui.add_space(space::LG);
            dialog_actions(ui, |ui| {
                close = button(ui, palette, ButtonKind::Text, None, CLOSE_CODE_INDEX).clicked();
            });
        },
    );
    // Esc or a click outside closes it too.
    if close || modal.should_close() {
        ctx.data_mut(|d| d.remove::<bool>(open_id()));
    }
    true
}
