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
//! - a header of short named strips: the watcher's state with its cadence, the
//!   age of its last poll with the numbers from that tick, and, once there is
//!   a request to count, how many are watched and paused. Each strip fits the
//!   pane's width, so the header never wraps one long sentence across ragged
//!   lines, and a blank pane never says "nothing watched" twice;
//! - under the last-poll strip, a [`CHECK_NOW`] button that scans every watched
//!   request at once (`App::check_autofix_now`) instead of waiting for the
//!   watcher's next scheduled tick;
//! - one section per project ([`codemason_app_core::autofix_panel::AutofixSection`]),
//!   headed by the project's name and how many requests it holds;
//! - one entry per request Auto-fix is engaged with, as two [`DENSE_HEIGHT`]
//!   rows: a [`crate::material::list::dense_link`] carrying the state swatch
//!   (running, paused, or archived), the request's label and title and its
//!   Auto-fix mode, then a second line indented to the headline's column with
//!   where the request is, the state it is in once it is no longer open, what
//!   woke it last and its wake-up counts. A click on the first line opens the
//!   request's page in the browser through `App::open_url`, the same way the
//!   sessions sidebar's request list opens one, and a right-click anywhere on
//!   the entry opens its menu ([`REMOVE`]), which stops Auto-fix watching the
//!   request behind a confirmation (`App::open_autofix_remove`);
//! - the watcher's poll problems, when its last poll had any, under a count
//!   line that names them once instead of repeating a prefix on every row.
//!
//! With nothing watched it says what will fill the panel ([`EMPTY_TEXT`],
//! [`EMPTY_HINT`]).
//!
//! Dependencies: `codemason-app-core` and `egui`.

use codemason_app_core::app::App;
use codemason_app_core::autofix_panel::{AutofixMode, AutofixRow, AutofixWatcherView};
use egui::{Align, Color32, Label, Layout, RichText, Role};

use super::rows::label_panel;
use crate::material::button::small_button;
use crate::material::elided_galley;
use crate::material::list::{DENSE_HEIGHT, Disclosure, HEADLINE_INDENT, dense_item, dense_link};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};

/// Accessible label of the Auto-fix panel's list.
pub const AUTOFIX_LABEL: &str = "Auto-fix";

/// Shown while Auto-fix watches nothing.
pub const EMPTY_TEXT: &str = "No pull or merge request is watched";

/// The line under [`EMPTY_TEXT`]: where a request comes from.
pub const EMPTY_HINT: &str = "Open a PR/MR, then /autofix on in its session.";

/// The button that polls the watched requests now, under the last-poll strip.
pub const CHECK_NOW: &str = "Check now";

/// The one entry of an entry's right-click menu: stop watching the request.
///
/// It is the panel's own verb for `/autofix unbind`, so the pane and the
/// command can never drift apart; the dialog it opens ([`App::open_autofix_remove`])
/// says what stays behind.
pub const REMOVE: &str = "Remove";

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

/// Draw one header strip: `label` in the caption size on the left, `value`
/// at the right edge. Both fit the pane's width, because the value is cut
/// with an ellipsis rather than wrapped.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the strip fills its available width.
/// * `palette` - the colours.
/// * `label` - the caption, e.g. `Watcher`.
/// * `value` - what the caption names, e.g. `running, every 60s`.
/// * `colour` - the value's colour, carrying the state it reports.
fn strip(ui: &mut egui::Ui, palette: &Palette, label: &str, value: &str, colour: Color32) {
    let variant = rgb(palette.m3.on_surface_variant);
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(text_size::SMALL).color(variant));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add(
                Label::new(RichText::new(value).size(text_size::SMALL).color(colour)).truncate(),
            );
        });
    });
}

/// The watcher's cadence and attempt cap, e.g. `every 60s, pauses after 3`.
///
/// # Returns
///
/// The settings, or an empty string when the watcher never ran.
fn cadence(watcher: &AutofixWatcherView) -> String {
    let Some(poll_secs) = watcher.poll_secs else {
        return String::new();
    };
    format!(
        "every {poll_secs}s, pauses after {}",
        watcher.max_attempts.unwrap_or(0)
    )
}

/// The age of the watcher's last poll, e.g. `12s ago`, and what that poll
/// found, e.g. `12s ago - 2 watched, 1 triggered`.
///
/// # Returns
///
/// `never polled` before the first poll, so the strip does not read
/// `never - 0 watched, 0 triggered`.
fn last_poll(watcher: &AutofixWatcherView) -> String {
    let Some(at) = watcher.last_poll_at.as_deref() else {
        return "never polled".to_string();
    };
    let age = codemason_app_core::sessions_sidebar_state::relative_age(at, chrono::Utc::now());
    let age = match age.as_str() {
        "" => at.to_string(),
        "now" => "just now".to_string(),
        other => format!("{other} ago"),
    };
    format!(
        "{age} - {} watched, {} triggered",
        watcher.polled, watcher.triggered
    )
}

/// Draw the header: a named strip per fact, each of which fits the pane's
/// width, so the watcher's state reads at a glance instead of as one sentence
/// wrapped over ragged lines.
///
/// The pane's dock tab already names the pane, so the header spends no line
/// repeating `Auto-fix`.
///
/// Under the last-poll strip sits [`CHECK_NOW`], which polls the watched
/// requests now rather than at the watcher's next tick
/// (`App::check_autofix_now`). It is drawn once there is a request to poll:
/// with nothing watched a scan would tick an empty list and report the same
/// numbers back, so the pane keeps the shape its empty state describes.
fn header(ui: &mut egui::Ui, app: &mut App, palette: &Palette) {
    let view = &app.autofix_panel;
    let watcher = &view.watcher;
    // Success while the watcher runs, warning while it ran and stopped,
    // muted when it never started.
    let colour = match (&watcher.started_at, watcher.running) {
        (None, _) => palette.muted,
        (Some(_), true) => palette.success,
        (Some(_), false) => palette.warning,
    };
    // A watcher that never ran has no cadence, so the strip is its state
    // alone rather than a state with a dangling separator.
    let state = watcher.state().replace('_', " ");
    let cadence = cadence(watcher);
    strip(
        ui,
        palette,
        "Watcher",
        &if cadence.is_empty() {
            state
        } else {
            format!("{state} - {cadence}")
        },
        colour,
    );
    strip(
        ui,
        palette,
        "Last poll",
        &last_poll(watcher),
        rgb(palette.m3.on_surface),
    );
    // The scan is offered only once a request can actually be polled: the
    // watcher reads `autofix_watch_list`, which skips a paused, archived,
    // merged or closed binding, so a pane holding only those would offer a
    // scan that polls nothing and then report it as done.
    let asked = view.watched_count > 0 && small_button(ui, palette, CHECK_NOW, None).clicked();
    // The count strip only says something once there is a request to count:
    // with nothing watched the body's own empty state already says so, and
    // two lines stating the same fact on a near-blank pane is one too many.
    if !view.rows.is_empty() {
        let counts = view.counts();
        strip(
            ui,
            palette,
            "Requests",
            &counts,
            if view.paused_count > 0 {
                palette.warning
            } else {
                rgb(palette.m3.on_surface)
            },
        );
    }
    // The scan is asked for only after the view's borrow ends, because it needs
    // the App mutably. It runs on the watcher's own task, so the frame is not
    // held while the forge APIs are queried.
    if asked {
        app.status = if app.check_autofix_now() {
            format!("autofix: checking the watched requests now ({CHECK_NOW})")
        } else {
            "autofix: no watcher is running, so nothing was checked".to_string()
        };
    }
}

/// Draw the watcher's poll problems, when its last poll had any: one count
/// line, then one row per problem without a repeated prefix.
fn problems(ui: &mut egui::Ui, app: &App, palette: &Palette) {
    let problems = &app.autofix_panel.watcher.problems;
    if problems.is_empty() {
        return;
    }
    let noun = if problems.len() == 1 {
        "problem"
    } else {
        "problems"
    };
    ui.add_space(space::XS);
    ui.label(
        RichText::new(format!("{} {noun} on the last poll", problems.len()))
            .size(text_size::SMALL)
            .strong()
            .color(palette.warning),
    );
    for problem in problems {
        dense_item(
            ui,
            palette,
            0.0,
            Disclosure::None,
            Some(palette.warning),
            problem,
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

/// The facts about one request worth a second line, in reading order: whether
/// it is waiting on the reader, whether it will be auto-merged, where it is,
/// the state it is in once it is no
/// longer open, what woke it last and its wake-up counts.
///
/// What a paused mode *means* belongs here rather than in the row's mode
/// column: that column is a fixed [`crate::material::list::DENSE_COLUMN`]
/// shared with every other row, so an explanation in it would be cramped
/// against a long title or cut away entirely. The line has the pane's whole
/// width and is cut from the right, so the first fact listed is the one that
/// always survives.
///
/// # Arguments
///
/// * `request` - the row to describe.
///
/// # Returns
///
/// The parts, e.g. `["github.com/acme/app - fix/1", "merged", "CI failed",
/// "ci 2"]`, led by `"waiting on you"` for a paused request. Where the request
/// lives is always one part, so the line is never empty.
fn facts(request: &AutofixRow) -> Vec<String> {
    let mut parts = Vec::new();
    if request.mode == AutofixMode::Paused {
        parts.push("waiting on you".to_string());
    }
    // Early, because the line is cut from the right: a request that will be
    // merged without asking must say so on its card whatever else it says.
    if request.automerge {
        parts.push(AUTOMERGE_FACT.to_string());
    }
    parts.push(format!("{} - {}", request.repo, request.branch));
    if request.state != "open" && !request.state.is_empty() {
        parts.push(request.state.clone());
    }
    if let Some(trigger) = &request.last_trigger {
        parts.push(trigger.clone());
    }
    let attempts = request.attempts_text();
    if !attempts.is_empty() {
        parts.push(attempts);
    }
    if request.archived {
        parts.push("session archived".to_string());
    }
    parts
}

/// The card's Auto-merge indicator.
pub const AUTOMERGE_FACT: &str = "auto-merge on";

/// What one request's entry asks the frame to do once it has been drawn.
///
/// The entry cannot act itself: it is drawn while the panel's rows are
/// borrowed, and opening a page or arming a dialog needs the App mutably. So
/// it returns what it wants and the pane acts after the rows are released.
#[derive(Debug, Default)]
struct RowOutcome {
    /// The entry was clicked: open the request's page.
    opened: bool,
    /// The entry's menu chose *Remove*: the session whose request to unbind.
    remove: Option<String>,
}

/// Draw one watched request, returning what the frame must do about it.
///
/// The entry is two [`DENSE_HEIGHT`] rows: the link (state swatch, label with
/// its title, Auto-fix mode) and, under it, the [`facts`] indented to the
/// headline's column so the pair reads as one block rather than as a row and
/// an unrelated paragraph.
///
/// Both lines sit in one [`egui::Ui::scope`], and the menu hangs off that
/// scope's response rather than off the link. A right-click anywhere on the
/// card - the title, the mode column or the supporting line - is then the same
/// gesture on the same request, which is what a card means to a pointer; a
/// menu on the link alone would do nothing over half the card's height. The
/// link keeps its own primary click, so opening the request is unchanged.
fn row(ui: &mut egui::Ui, request: &AutofixRow, palette: &Palette) -> RowOutcome {
    let swatch = row_colour(
        request.watched,
        request.mode == AutofixMode::Paused,
        request.archived,
        palette,
    );
    let card = ui.scope(|ui| {
        // The mode column is one fixed-width column shared with every other
        // row, so it carries the mode's own word and nothing else: `paused
        // (waiting on you)` would be wider than the column and run under a
        // long title. What the mode means is the first of the [`facts`] below.
        let response = dense_link(
            ui,
            palette,
            0.0,
            Some(swatch),
            &request.headline(),
            &[request.mode.label()],
        );
        let facts = facts(request);
        let details = facts.join("  -  ");
        // The second line is painted beside the link rather than inside it, so
        // a screen reader hears it as the link's description: the row still has
        // one accessible name and one action.
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_description(details.clone());
        });
        supporting(ui, palette, &details);
        response.clicked()
    });
    // The menu's contents are drawn only while it is open, so a closed menu
    // costs the one hover-and-secondary-click check per entry. The popup is a
    // menu with `CloseOnClick`, so choosing the item closes it; nothing here
    // has to.
    let mut remove = false;
    card.response.container_context_menu(|ui| {
        if crate::material::menu::menu_item(ui, palette, None, REMOVE, None).clicked() {
            remove = true;
        }
    });
    RowOutcome {
        opened: card.inner,
        remove: remove.then(|| request.session_id.clone()),
    }
}

/// Paint an entry's supporting line under its link: `details` in the caption
/// size, indented to the headline's column and cut with an ellipsis at the
/// pane's edge.
///
/// The line is painted, not added as a label. Its words are already the
/// link's description, so a label would put the same text in the accessibility
/// tree a second time and browse navigation would announce it again;
/// [`crate::material::list::list_item_with`] paints its own supporting line for
/// the same reason. Nothing is lost to a screen reader, and hovering a cut
/// line still shows it whole.
///
/// # Arguments
///
/// * `ui` - the ui to draw in; the line takes the pane's width.
/// * `palette` - the colours.
/// * `details` - what the line says.
///
/// # Returns
///
/// The line's response; it is inert, and carries the full text as hover text
/// when the line was cut.
fn supporting(ui: &mut egui::Ui, palette: &Palette, details: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        egui::Vec2::new(ui.available_width(), DENSE_HEIGHT),
        egui::Sense::hover(),
    );
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let colour = rgb(palette.m3.on_surface_variant);
    let left = rect.left() + HEADLINE_INDENT;
    let galley = elided_galley(
        ui,
        details,
        egui::FontId::proportional(text_size::SMALL),
        colour,
        (rect.right() - left).max(0.0),
    );
    let cut = galley.elided;
    let pos = egui::pos2(left, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(pos, galley, colour);
    if cut {
        return response.on_hover_text(details);
    }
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
    let mut to_remove: Option<String> = None;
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
                    ui.add_space(if index > 0 { space::MD } else { space::XS });
                    section_heading(ui, section.project, section.rows.len(), palette);
                    // An entry is two rows, so entries take the wider gap and
                    // the pair stays tight.
                    ui.add_space(space::XS);
                    for (position, request) in section.rows.iter().enumerate() {
                        if position > 0 {
                            ui.add_space(space::SM);
                        }
                        let outcome = row(ui, request, palette);
                        if outcome.opened {
                            to_open = Some(request.url.clone());
                        }
                        if outcome.remove.is_some() {
                            to_remove = outcome.remove;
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
    // Both are side effects of the frame, so they run after the panel is
    // drawn: a browser launch cannot cut the drawing short, and arming the
    // dialog cannot re-borrow the rows it was read from.
    if let Some(url) = to_open
        && let Err(e) = app.open_url(&url)
    {
        app.status = e;
    }
    if let Some(session_id) = to_remove {
        app.open_autofix_remove(&session_id);
    }
}
