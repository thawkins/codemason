//! The Auto-fix panel (the Auto-fix pane): every pull/merge request Auto-fix
//! watches, with its status, and the state of the watcher itself.
//!
//! The pane is a pinned tab beside the sessions sidebar; `Alt+X` (app-core's
//! `ToggleAutofixPanel`) brings it to the front or covers it again, and
//! `App::show_autofix_panel` says whether it is in front. Each frame it
//! draws `App::autofix_panel`, the view
//! `codemason_app_core::autofix_panel::autofix_view` built and
//! `App::refresh_autofix_panel` stored during the housekeeping pass, so a
//! frame never queries the database:
//!
//! - a header with the watcher's state, its last poll and its cadence;
//! - a count line: how many requests are watched and how many are paused;
//! - one section per project ([`codemason_app_core::autofix_panel::AutofixSection`]),
//!   headed by the project's name and how many requests it holds;
//! - one row per request Auto-fix is engaged with, with a state swatch
//!   (running, paused, or archived) and its Auto-fix mode, its repository and
//!   branch, the last wake-up and the wake-up counts. A row is a
//!   [`crate::material::list::dense_link`]: a click opens the request's page in
//!   the browser through `App::open_url`, the same way the sessions sidebar's
//!   request list opens one;
//! - the watcher's poll problems, when its last poll had any.
//!
//! With nothing watched it says what will fill the panel ([`EMPTY_TEXT`],
//! [`EMPTY_HINT`]).
//!
//! Dependencies: `codemason-app-core` and `egui`.

use codemason_app_core::app::App;
use codemason_app_core::autofix_panel::{AutofixMode, AutofixRow};
use egui::{Color32, RichText, Role};

use super::rows::label_panel;
use crate::material::list::{DENSE_HEIGHT, Disclosure, dense_item, dense_link};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};

/// Accessible label of the Auto-fix panel's list.
pub const AUTOFIX_LABEL: &str = "Auto-fix";

/// Shown while Auto-fix watches nothing.
pub const EMPTY_TEXT: &str = "No pull or merge request is watched";

/// The line under [`EMPTY_TEXT`]: where a request comes from.
pub const EMPTY_HINT: &str = "Open a PR/MR, then /autofix on in its session.";

/// The Auto-fix pane's dock tab title: the pane name and how many requests
/// Auto-fix watches, e.g. `Auto-fix (2)`.
///
/// The count is the sessions sidebar's cached watch list
/// (`App::sidebar.watched_requests`), the same set `Storage::autofix_watch_list`
/// returns for the watcher, so the tab needs no query of its own: the sidebar
/// refreshes that cache when a binding changes. The tab title refreshes it
/// first when the sidebar is dirty, because a tab is drawn whether or not the
/// sidebar is in front.
///
/// # Arguments
///
/// * `app` - the App whose watched requests are counted.
///
/// # Returns
///
/// The tab title.
pub fn tab_title(app: &mut App) -> String {
    codemason_app_core::sessions_sidebar_state::refresh_if_dirty(app);
    format!("{AUTOFIX_LABEL} ({})", app.sidebar.watched_requests.len())
}

/// The swatch colour of a row: success while the watcher polls it, warning
/// while Auto-fix waits on the user, muted once it is not watched.
///
/// # Arguments
///
/// * `watched` - whether the watcher polls the request.
/// * `paused` - whether Auto-fix is paused on it.
/// * `archived` - whether its session is archived.
/// * `palette` - the colours to pick from.
///
/// # Returns
///
/// The row's leading swatch colour.
#[must_use]
pub fn row_colour(watched: bool, paused: bool, archived: bool, palette: &Palette) -> Color32 {
    if archived {
        palette.muted
    } else if paused {
        palette.warning
    } else if watched {
        palette.success
    } else {
        palette.muted
    }
}

/// Draw the header: the caption, the watcher's summary and the counts.
fn header(ui: &mut egui::Ui, app: &App, palette: &Palette) {
    let view = &app.autofix_panel;
    let variant = rgb(palette.m3.on_surface_variant);
    ui.label(
        RichText::new("Auto-fix watcher")
            .size(text_size::SMALL)
            .color(variant),
    );
    // Success while the watcher runs, muted when it is stopped or never
    // started.
    let colour = if view.watcher.running {
        palette.success
    } else {
        palette.muted
    };
    ui.label(
        RichText::new(view.watcher.summary())
            .size(text_size::BODY)
            .color(colour),
    );
    ui.label(
        RichText::new(view.counts())
            .size(text_size::SMALL)
            .color(variant),
    );
}

/// Draw the watcher's poll problems, when its last poll had any.
fn problems(ui: &mut egui::Ui, app: &App, palette: &Palette) {
    for problem in &app.autofix_panel.watcher.problems {
        dense_item(
            ui,
            palette,
            0.0,
            Disclosure::None,
            Some(palette.warning),
            &format!("problem: {problem}"),
            &[],
        );
    }
}

/// Draw one project's heading: the project's name and how many requests are
/// listed under it, above that section's rows.
fn section_heading(ui: &mut egui::Ui, project: &str, count: usize, palette: &Palette) {
    ui.label(
        RichText::new(format!("{project} ({count})"))
            .size(text_size::BODY)
            .strong()
            .color(rgb(palette.m3.on_surface)),
    );
}

/// Draw one watched request, returning its response so the caller can open
/// it when it is clicked.
fn row(ui: &mut egui::Ui, request: &AutofixRow, palette: &Palette) -> egui::Response {
    let swatch = row_colour(
        request.watched,
        request.mode == AutofixMode::Paused,
        request.archived,
        palette,
    );
    let attempts = request.attempts_text();
    let response = dense_link(
        ui,
        palette,
        0.0,
        Some(swatch),
        &request.headline(),
        &[request.mode.label(), &attempts],
    );
    ui.label(
        RichText::new(request.details())
            .size(text_size::SMALL)
            .color(rgb(palette.m3.on_surface_variant)),
    );
    response
}

/// Draw the Auto-fix panel into `ui`.
///
/// # Arguments
///
/// * `ui` - the Auto-fix pane's body.
/// * `app` - the App whose read view is drawn.
/// * `palette` - the colours to draw with.
pub fn autofix_ui(ui: &mut egui::Ui, app: &mut App, palette: &Palette) {
    // Follow app-core's scroll offset only when it moves, so the wheel and
    // the scroll bar stay egui's.
    let offset = app.autofix_scroll_offset;
    let offset_id = egui::Id::unique("codemason_autofix_scroll_offset");
    let moved = ui.ctx().data_mut(|d| {
        let last = d.get_temp_mut_or_insert_with(offset_id, || u16::MAX);
        let moved = *last != offset;
        *last = offset;
        moved
    });
    let mut area = egui::ScrollArea::vertical()
        .id_salt("autofix_rows")
        .auto_shrink([false, false]);
    if moved {
        area = area.vertical_scroll_offset(f32::from(offset) * DENSE_HEIGHT);
    }
    let mut to_open: Option<String> = None;
    let output = area.show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = space::XS / 2.0;
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(space::SM as i8, space::SM as i8))
            .show(ui, |ui| {
                header(ui, app, palette);
                ui.add_space(space::SM);
                problems(ui, app, palette);
                if app.autofix_panel.rows.is_empty() {
                    ui.label(
                        RichText::new(EMPTY_TEXT)
                            .size(text_size::BODY)
                            .color(rgb(palette.m3.on_surface)),
                    );
                    ui.label(
                        RichText::new(EMPTY_HINT)
                            .size(text_size::SMALL)
                            .color(rgb(palette.m3.on_surface_variant)),
                    );
                    return;
                }
                // The rows are sectioned by project, so a session's request
                // sits with the other requests of the same checkout.
                for (index, section) in app.autofix_panel.sections().into_iter().enumerate() {
                    if index > 0 {
                        ui.add_space(space::SM);
                    }
                    section_heading(ui, section.project, section.rows.len(), palette);
                    for request in &section.rows {
                        if row(ui, request, palette).clicked() {
                            to_open = Some(request.url.clone());
                        }
                    }
                }
            });
    });
    label_panel(
        ui,
        output.inner_rect,
        "autofix_list",
        Role::List,
        AUTOFIX_LABEL,
    );
    // Opening the request is a side effect of the frame, so it runs after the
    // panel is drawn: a browser launch cannot cut the drawing short.
    if let Some(url) = to_open
        && let Err(e) = app.open_url(&url)
    {
        app.status = e;
    }
}
