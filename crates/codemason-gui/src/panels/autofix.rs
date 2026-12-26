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
//!   lines, and a blank pane never says "nothing watched" twice. The header is
//!   pinned above the list rather than scrolled with it: it describes what the
//!   list is showing, so it must not scroll out of sight;
//! - under the last-poll strip, a [`CHECK_NOW`] button that scans every watched
//!   request at once (`App::check_autofix_now`) instead of waiting for the
//!   watcher's next scheduled tick. It is pinned with the header, because the
//!   pane's one action may not scroll away from the reader;
//! - one section per project ([`codemason_app_core::autofix_panel::AutofixSection`]),
//!   headed by the project's name and how many requests it holds, in a body
//!   whose entries are laid out up front (`PaneLayout`) and drawn only where
//!   they are on screen, so a pane watching two hundred requests lays out the
//!   handful the reader can see;
//! - one card per request Auto-fix is engaged with, built from Material card
//!   and badge anatomy: a status line of a state dot, the request's label and
//!   its Auto-fix mode (or `Merged`, `Closed` once it has ended) as a badge at
//!   the card's right edge, then the request's
//!   title, where it is, and the rest of its facts on their own supporting
//!   lines. A click on the card opens the request's page in the browser through
//!   `App::open_url`, the same way the sessions sidebar's request list opens
//!   one, and a right-click anywhere on the card opens its menu: [`OPEN_SESSION`]
//!   focuses the request's session, [`RESUME`] (on a paused request; a
//!   switched-off one has no card) turns Auto-fix back on (`App::resume_autofix`), and [`REMOVE`]
//!   stops Auto-fix watching the request behind a confirmation
//!   (`App::open_autofix_remove`);
//! - under each card, the request's wake-ups ([`WAKEUPS_LABEL`]): one dense
//!   row per wake-up saying how long ago it fired and why
//!   (`AutofixRow::wakeup_lines`), newest first. A request that was never woken
//!   has no such section, so the same line does not repeat under every card;
//! - the watcher's poll problems, when its last poll had any, under a count
//!   line that names them once instead of repeating a prefix on every row;
//! - what the pane could not read, when the bindings read failed: the rows of
//!   the read before it are no longer current, so it states that it could not
//!   read them ([`READ_ERROR_TEXT`]) rather than drawing them, or drawing an
//!   empty pane that would say nothing is watched.
//!
//! With nothing watched it says what will fill the panel ([`EMPTY_TEXT`],
//! [`EMPTY_HINT`]) and offers the one action that gets a request there: a
//! Material chip that puts [`EMPTY_ACTION`] (`/autofix bind`) in the prompt,
//! or [`EMPTY_RESUME_ACTION`] (`/autofix on`) when the open session is already
//! bound with Auto-fix off, as the Messages pane's starter actions do, leaving
//! the sending to the reader.
//!
//! Dependencies: `codemason-app-core` and `egui`.

use codemason_app_core::app::App;
use codemason_app_core::autofix_panel::{
    AutofixMode, AutofixRow, AutofixSection, AutofixWatcherView, READ_ERROR_TEXT,
};
// The wake-up copy belongs to the view that also renders it as plain text
// (`AutofixPanelView::text_lines`), because that text is what bounds this
// pane's scroll offset; taking it from there keeps the two in step.
pub use codemason_app_core::autofix_panel::WAKEUPS_LABEL;
use egui::{
    Align, Color32, CursorIcon, FontId, Layout, Rect, Response, RichText, Role, Sense, Vec2,
    WidgetInfo,
};

use super::rows::label_panel;
use super::sessions::{state_tone, state_word};
use crate::material::badge::{BadgeTone, badge_at};
use crate::material::button::focusable_small_button;
use crate::material::card::{self, CardKind, paint_card};
use crate::material::chip::{self, ChipKind};
use crate::material::feedback::plain_tooltip;
use crate::material::list::{DENSE_HEIGHT, Disclosure, dense_item};
use crate::material::menu::menu_item;
use crate::material::strip;
use crate::material::{elided_galley, label_font, paint_focus_ring, paint_state_layer, type_scale};
use crate::metrics::{space, text_size};
use crate::palette::{Palette, rgb};

/// Accessible label of the Auto-fix panel's list.
pub const AUTOFIX_LABEL: &str = "Auto-fix";

/// Shown while Auto-fix watches nothing.
pub const EMPTY_TEXT: &str = "No pull or merge request is watched";

/// The line under [`EMPTY_TEXT`]: where a request comes from.
pub const EMPTY_HINT: &str = "Open a PR/MR, then bind it in its session to watch it.";

/// The empty pane's action when the open session has no bound request: the
/// command that binds the session's PR/MR, which also turns Auto-fix on
/// (`vcs.autofix.default_on`), offered as a chip that puts it in the prompt.
///
/// It used to be `/autofix on`, which refuses an unbound session - and an
/// empty pane is, most of the time, exactly that session.
pub const EMPTY_ACTION: &str = "/autofix bind";

/// The empty pane's action when the open session is bound but Auto-fix is
/// off, so the pane lists nothing: the command that turns it back on.
pub const EMPTY_RESUME_ACTION: &str = "/autofix on";

/// The button that polls the watched requests now, under the last-poll strip.
pub const CHECK_NOW: &str = "Check now";

/// [`CHECK_NOW`]'s label while a poll runs: the pane says what it is doing and
/// offers no second scan, because a click mid-tick is either folded into the
/// running one or dropped without a word.
pub const CHECKING_NOW: &str = "Checking...";

/// The one entry of a card's right-click menu: stop watching the request.
///
/// It is the panel's own verb for `/autofix unbind`, so the pane and the
/// command can never drift apart; the dialog it opens
/// (`App::open_autofix_remove`) says what stays behind.
pub const REMOVE: &str = "Remove";

/// The card menu's entry that focuses the request's session, where the fixing
/// happens; the card's own click opens the request's page instead.
pub const OPEN_SESSION: &str = "Open session";

/// The card menu's entry on a paused request: turn Auto-fix
/// back on, as `/autofix on` does in that session.
pub const RESUME: &str = "Resume Auto-fix";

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
    // A paused request is still Auto-fix's, and it is the one that needs the
    // user: leaving it out made a pane with only paused requests read `(0)`.
    let count = app.sidebar.watched_requests.len() + app.sidebar.paused_requests.len();
    format!("{AUTOFIX_LABEL} ({count})")
}

/// The colour of the Auto-fix state a row reports: the `primary` role while
/// the watcher polls the request, the `tertiary` role while Auto-fix waits on
/// the user, and `on_surface_variant` once it is not watched at all.
///
/// The roles are the ones the request rows of the sessions sidebar paint the
/// same state in (`sessions::autofix_colour`), so "Auto-fix is on" and
/// "Auto-fix is waiting on you" read in one colour wherever they are drawn.
/// A container role would be a shade of the state rather than the state, and
/// the swatch has to be legible on the card's own surface.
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
    if archived || !watched && !paused {
        rgb(palette.m3.on_surface_variant)
    } else if paused {
        rgb(palette.m3.tertiary)
    } else {
        rgb(palette.m3.primary)
    }
}

/// The watcher's cadence and attempt cap, e.g. `every 60s, pauses after 3`.
///
/// The cap is left out when it is not known: `pauses after 0` was a setting
/// the watcher never had.
///
/// # Returns
///
/// The settings, or an empty string when the watcher never ran.
#[must_use]
pub fn cadence(watcher: &AutofixWatcherView) -> String {
    let Some(poll_secs) = watcher.poll_secs else {
        return String::new();
    };
    match watcher.max_attempts {
        Some(attempts) => format!("every {poll_secs}s, pauses after {attempts}"),
        None => format!("every {poll_secs}s"),
    }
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
    // `primary` while the watcher runs, `tertiary` while it ran and stopped,
    // `on_surface_variant` when it never started: the same three roles the
    // pane's rows report the same states in, so a colour means one thing here.
    let colour = match (&watcher.started_at, watcher.running) {
        (None, _) => rgb(palette.m3.on_surface_variant),
        (Some(_), true) => rgb(palette.m3.primary),
        (Some(_), false) => rgb(palette.m3.tertiary),
    };
    // A watcher that never ran has no cadence, so the strip is its state
    // alone rather than a state with a dangling separator.
    let state = watcher.state().replace('_', " ");
    let cadence = cadence(watcher);
    strip::strip(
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
    strip::strip(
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
    //
    // The pane's one action is reachable without a pointer: the button takes
    // the focus, so `Tab` reaches it and `Enter` or `Space` presses it, and the
    // pane records it so that the same `Enter` presses this button instead of
    // also sending the prompt's draft.
    //
    // While a poll runs the button is disabled and says so: a click then is
    // folded into the running tick or dropped (`App::check_autofix_now`), and a
    // button that looks pressable while nothing happens is a button that lies.
    let scanning = app.autofix_scanning();
    let asked = if view.watched_count > 0 {
        let mut pressed = false;
        ui.add_enabled_ui(!scanning, |ui| {
            let label = if scanning { CHECKING_NOW } else { CHECK_NOW };
            let check = focusable_small_button(ui, palette, label, None);
            crate::panels::keyboard_owner::register(ui.ctx(), check.id);
            pressed = check.clicked();
        });
        pressed
    } else {
        false
    };
    // The count strip only says something once there is a request to count:
    // with nothing watched the body's own empty state already says so, and
    // two lines stating the same fact on a near-blank pane is one too many.
    if !view.rows.is_empty() {
        let counts = view.counts();
        strip::strip(
            ui,
            palette,
            "Requests",
            &counts,
            if view.paused_count > 0 {
                rgb(palette.m3.tertiary)
            } else {
                rgb(palette.m3.on_surface)
            },
        );
    }
    // The scan is asked for only after the view's borrow ends, because it needs
    // the App mutably. It runs on the watcher's own task, so the frame is not
    // held while the forge APIs are queried.
    if asked {
        app.status = check_now_status(app.check_autofix_now());
    }
}

/// The status line a press on [`CHECK_NOW`] leaves, from what the scan did.
///
/// # Arguments
///
/// * `asked` - whether [`App::check_autofix_now`] could ask for the scan.
///
/// # Returns
///
/// The line for the status bar.
#[must_use]
pub fn check_now_status(asked: bool) -> String {
    if asked {
        format!("autofix: checking the watched requests now ({CHECK_NOW})")
    } else {
        // The only way the wake handle stays absent after a start is that
        // there is no async runtime to run the watcher on, so name that: "no
        // watcher is running" described a watcher that may well be running
        // and sent the reader looking in the wrong place.
        "autofix: no async runtime in this window, so nothing was checked".to_string()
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
    strip::line(
        ui,
        palette,
        &format!("{} {noun} on the last poll", problems.len()),
        text_size::SMALL,
        rgb(palette.m3.error),
        strip::Weight::Strong,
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
///
/// One line whatever the project is called: a wrapped heading broke the rhythm
/// of the sections, so a long name is cut with an ellipsis and the hover gives
/// it back whole.
fn section_heading(ui: &mut egui::Ui, project: &str, count: usize, palette: &Palette) {
    let text = format!("{project} ({count})");
    strip::line(
        ui,
        palette,
        &text,
        text_size::BODY,
        rgb(palette.m3.on_surface),
        strip::Weight::Strong,
    );
}

/// The facts about one request, in reading order: whether it is waiting on the
/// reader, whether it will be auto-merged, where it is, the state it is in once
/// it is no longer open, what woke it last and its wake-up counts.
///
/// These are the card's accessible description, in the order the card draws
/// them: the flags the reader must not lose first, then where the request
/// lives, then what has happened to it. A paused mode's *explanation* is here
/// rather than on the card's status line, which shares its width with the
/// request's label and its mode badge.
///
/// # Arguments
///
/// * `request` - the row to describe.
///
/// # Returns
///
/// The parts, e.g. `["waiting on you", "auto-merge on",
/// "github.com/acme/app - fix/1", "merged", "CI failed", "ci 2"]`. Where the
/// request lives is always one part, so the list is never empty.
fn facts(request: &AutofixRow) -> Vec<String> {
    let mut parts = request.lead_facts();
    parts.push(request.location());
    parts.extend(request.status_facts());
    parts.extend(request.trail_facts());
    parts
}

/// The card's Auto-merge indicator, the same word every other surface prints.
pub use codemason_types::autofix_text::AUTOMERGE_FACT;

/// Space between the lines of a card, in points.
const LINE_GAP: f32 = space::XS;

/// One card's line heights, its inset and the fonts those lines are painted
/// in, in points, every one of them measured from the window.
///
/// The heights are the fonts' own rows, so a line is exactly as tall as the
/// text it holds, and [`CardGeometry::new`] reads them from the ui that draws
/// the card: the surface and its text come from one measurement and cannot
/// disagree.
#[derive(Debug, Clone)]
struct CardGeometry {
    /// Between the card's edge and its content: the Material card inset.
    inset: f32,
    /// Between one line and the next.
    gap: f32,
    /// The status line, which also holds the mode badge at its right edge.
    status: f32,
    /// The title line.
    title: f32,
    /// One supporting line.
    support: f32,
    /// The state dot that leads the status line.
    dot: f32,
    /// The font the request's label is painted in, on the status line.
    status_font: FontId,
    /// The font the request's title is painted in.
    title_font: FontId,
    /// The font the supporting lines are painted in.
    support_font: FontId,
}

impl CardGeometry {
    /// Measure a card's lines from `ctx`'s type size and its Material card
    /// inset.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the window's context, for its style and its fonts.
    ///
    /// # Returns
    ///
    /// The geometry every card of the pane is laid out and drawn with.
    fn new(ctx: &egui::Context) -> Self {
        let scale = type_scale(ctx);
        let status_font = label_font(ctx, text_size::SMALL * scale);
        let title_font = label_font(ctx, text_size::BODY * scale);
        let support_font = FontId::proportional(text_size::SMALL * scale);
        let row = |font: &FontId| ctx.fonts_mut(|fonts| fonts.row_height(font));
        let support = row(&support_font);
        Self {
            inset: card::padding(),
            gap: LINE_GAP,
            // Never shorter than the badge that shares the line.
            status: support.max(crate::material::badge::HEIGHT),
            title: row(&title_font),
            support,
            dot: support / 2.0,
            status_font,
            title_font,
            support_font,
        }
    }

    /// How tall the card for `request` is: its inset twice, the status line,
    /// where the request lives, and the title and facts lines it has anything
    /// for.
    ///
    /// [`row`] allocates exactly this, and [`PaneLayout`] places every card in
    /// the body with it, so the layout's arithmetic and the drawn cards are
    /// one rule.
    ///
    /// # Arguments
    ///
    /// * `request` - the row to measure.
    ///
    /// # Returns
    ///
    /// The card's height; [`Self::max_height`] is the tallest it can be.
    fn height(&self, request: &AutofixRow) -> f32 {
        let mut height = self.inset.mul_add(2.0, self.status);
        if !request.title.trim().is_empty() {
            height += self.gap + self.title;
        }
        height += self.gap + self.support;
        if !request.status_facts().is_empty() {
            height += self.gap + self.support;
        }
        if has_others_line(request) {
            height += self.gap + self.support;
        }
        height
    }

    /// How tall `request`'s wake-up rows are: the [`WAKEUPS_LABEL`] line and one
    /// [`DENSE_HEIGHT`] row per wake-up, or the one row that says the history
    /// could not be read.
    ///
    /// [`wakeups`] draws exactly this, and [`PaneLayout`] places the rows with
    /// it, so the layout's arithmetic and the drawn rows are one rule.
    ///
    /// # Arguments
    ///
    /// * `request` - the row whose wake-ups are measured.
    ///
    /// # Returns
    ///
    /// The rows' height in points.
    fn wakeups_height(&self, request: &AutofixRow) -> f32 {
        let rows = (request.wakeups.len() + usize::from(request.more_wakeups)).max(1);
        (rows as f32).mul_add(DENSE_HEIGHT, self.support)
    }

    /// The height of the tallest card: the one with every line it can have.
    ///
    /// A card omits the title, forge-status or facts line it has nothing for;
    /// this is the height of one that has all three, and the pane's scroll
    /// unit is half of it.
    ///
    /// # Returns
    ///
    /// The tallest card's height, in points.
    fn max_height(&self) -> f32 {
        2.0f32.mul_add(
            self.inset,
            self.status + self.title + self.gap.mul_add(4.0, 3.0 * self.support),
        )
    }
}

/// The height of the tallest card the pane can draw, in points: the surface
/// [`card`] reserves for a request that has every line, measured from `ctx`.
///
/// A card omits the title, forge-status or facts line it has nothing for; this
/// is the height of one that has all three, so a caller can reserve the room for the tallest card
/// without drawing one.
///
/// # Arguments
///
/// * `ctx` - the window's context, for its style and its fonts.
///
/// # Returns
///
/// The tallest card's height, in points: `CardGeometry::max_height`.
#[must_use]
pub fn card_max_height(ctx: &egui::Context) -> f32 {
    CardGeometry::new(ctx).max_height()
}

/// The height one row of `App::autofix_scroll_offset` scrolls, in points: half
/// the tallest card.
///
/// The pane reports its own scroll offset and the furthest it can go back in
/// these rows, so the keyboard's step and the wheel move the same list by the
/// same measure. Half a card keeps a `Ctrl+PageDown` scan travelling the same
/// distance over the list as it did when app-core counted a request as two
/// dense rows - which is the estimate a headless run still uses, where no frame
/// has measured the pane.
///
/// # Arguments
///
/// * `geometry` - the card geometry this frame was laid out with.
///
/// # Returns
///
/// One scroll row, in points.
fn scroll_unit(geometry: &CardGeometry) -> f32 {
    geometry.max_height() / 2.0
}

/// Whether the card draws its line of remaining facts, past where the request
/// lives: [`trail_facts`] and [`lead_facts`] have something to say.
///
/// [`CardGeometry::height`] and [`card`] both ask this one predicate, so the
/// surface a card reserves and the lines it paints cannot disagree.
///
/// # Arguments
///
/// * `request` - the row to measure.
///
/// # Returns
///
/// `true` when the card has a facts line.
fn has_others_line(request: &AutofixRow) -> bool {
    request.mode == AutofixMode::Paused
        || request.automerge
        || request.last_trigger.is_some()
        || !request.attempts_text().is_empty()
        || request.archived
}

/// Where a request lives: `host/repo - branch`.
///
/// # Arguments
///
/// * `request` - the row to locate.
///
/// # Returns
///
/// The one fact that always earns a supporting line of its own, so it can be
/// read whole rather than cut behind the flags that lead the [`facts`].
/// The card's Auto-fix mode as a badge tone: the primary container while the
/// watcher polls it, the tertiary container while it waits on the reader, and
/// the neutral role once it is off.
///
/// Each tone is the container of the content role its row's swatch is drawn in
/// ([`row_colour`]), so the dot and the badge of one card report one state in
/// one colour family.
///
/// # Arguments
///
/// * `mode` - the request's Auto-fix mode.
///
/// # Returns
///
/// The badge's colour family.
fn mode_tone(mode: AutofixMode) -> BadgeTone {
    match mode {
        AutofixMode::On => BadgeTone::Primary,
        AutofixMode::Paused => BadgeTone::Tertiary,
        AutofixMode::Off => BadgeTone::Neutral,
    }
}

/// The card's badge: the request's Auto-fix mode while the request is live,
/// else what ended it.
///
/// The mode is what the user set and is never cleared when a request lands, so
/// a merged request kept saying `on` beside a watcher that no longer polls it.
/// A merged or closed request names that state instead, in the tone the session
/// card's badge has for it.
///
/// # Arguments
///
/// * `request` - the row to describe.
///
/// # Returns
///
/// The badge's word and its colour family.
fn badge_of(request: &AutofixRow) -> (String, BadgeTone) {
    if request.state == "open" || request.state.is_empty() {
        (request.mode.word().to_string(), mode_tone(request.mode))
    } else {
        (state_word(&request.state), state_tone(&request.state))
    }
}

/// Paint one line of a card: `text` in `font`, cut with an ellipsis at `right`
/// and vertically centred on `centre_y`.
///
/// The line is painted, not added as a label: its words are already the card's
/// accessible name or description, so a label would put the same text in the
/// accessibility tree a second time and browse navigation would announce it
/// again. [`crate::material::list::list_item_with`] paints its own supporting
/// line for the same reason.
///
/// # Arguments
///
/// * `ui` - the ui to paint in.
/// * `text` - what the line says.
/// * `font` - the line's font.
/// * `colour` - the line's colour.
/// * `left` - the x the line starts at.
/// * `right` - the x the line may not pass.
/// * `centre_y` - the y of the line's vertical centre.
///
/// # Returns
///
/// Whether the line had to be cut.
fn paint_line(
    ui: &egui::Ui,
    text: &str,
    font: FontId,
    colour: Color32,
    left: f32,
    right: f32,
    centre_y: f32,
) -> bool {
    let galley = elided_galley(ui, text, font, colour, (right - left).max(0.0));
    let cut = galley.elided;
    let pos = egui::pos2(left, centre_y - galley.size().y / 2.0);
    ui.painter().galley(pos, galley, colour);
    cut
}

/// What one request's card asks the frame to do once it has been drawn.
///
/// The card cannot act itself: it is drawn while the panel's rows are
/// borrowed, and opening a page or arming a dialog needs the App mutably. So
/// it returns what it wants and the pane acts after the rows are released.
#[derive(Debug, Default)]
struct RowOutcome {
    /// The card was clicked: open the request's page.
    opened: bool,
    /// The card's menu chose *Remove*: the session whose request to unbind.
    remove: Option<String>,
    /// The card's menu chose *Open session*: the session to focus.
    open_session: Option<String>,
    /// The card's menu chose *Resume Auto-fix*: the session to resume.
    resume: Option<String>,
}

/// An entry of a card's menu, chosen this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CardChoice {
    /// [`OPEN_SESSION`].
    OpenSession,
    /// [`RESUME`].
    Resume,
    /// [`REMOVE`].
    Remove,
}

/// Draw one watched request as a Material card, returning what the frame must
/// do about it.
///
/// The card is drawn inside [`egui::Ui::push_id`] keyed by the request itself
/// (`session_id` plus its URL), not by its position in the pane. Every id a card
/// allocates (its response, and the menu popup egui derives from that response)
/// is a child of that scope, so a refresh that reorders or drops cards (the
/// watcher's poll re-reads the panel every two seconds) cannot move an open
/// menu onto a different request. Without it the ids are position-based and a
/// reorder while a menu is open would make *Remove* act on the card that took
/// the original's place.
///
/// # Arguments
///
/// * `ui` - the pane's body.
/// * `request` - the request to draw.
/// * `geometry` - the line heights and fonts the pane was laid out with.
/// * `palette` - the colours to draw with.
///
/// # Returns
///
/// What the frame must do: open the request, or arm its removal.
fn row(
    ui: &mut egui::Ui,
    request: &AutofixRow,
    geometry: &CardGeometry,
    palette: &Palette,
) -> RowOutcome {
    ui.push_id((request.session_id.as_str(), request.url.as_str()), |ui| {
        card(ui, request, geometry, palette)
    })
    .inner
}

/// Draw one card's surface and contents inside the caller's id scope.
///
/// The card is one link to the request's page, laid out as Material card
/// anatomy rather than as a list row:
///
/// - a status line: a state dot in the watcher's colour, the request's label
///   (the card's eyebrow) and, at the right edge, its Auto-fix mode as a
///   [badge](crate::material::badge) - so the mode is a labelled state the eye
///   can find at a fixed place, never a column of running text;
/// - the request's title as the card's headline, on its own line, where a long
///   title can be cut against the card's edge instead of against a mode column;
/// - where the request lives, on a supporting line of its own;
/// - the rest of its facts (waiting on you, Auto-merge, last wake-up,
///   wake-up counts, archived) on a second supporting line.
///
/// The surface, corners and outline come from
/// [`crate::material::card::paint_card`], and the card draws the Material state
/// layer and focus ring, so it behaves like every other Material surface in the
/// window.
///
/// The whole card is one response, so the menu hangs off it rather than off the
/// text: a right-click on the status line, the title or a supporting line is the
/// same gesture on the same request, which is what a card means to a pointer.
/// The card keeps its own primary click, so opening the request is unchanged.
///
/// # Arguments
///
/// * `ui` - the caller's id scope.
/// * `request` - the request to draw.
/// * `geometry` - the line heights and fonts the pane was laid out with.
/// * `palette` - the colours to draw with.
///
/// # Returns
///
/// What the frame must do: open the request, or arm its removal.
fn card(
    ui: &mut egui::Ui,
    request: &AutofixRow,
    geometry: &CardGeometry,
    palette: &Palette,
) -> RowOutcome {
    let accent = row_colour(
        request.watched,
        request.mode == AutofixMode::Paused,
        request.archived,
        palette,
    );
    let title = request.title.trim();
    let location = request.location();
    // The forge's view of the request: merge state, checks, open threads.
    let status = request.status_facts().join("  -  ");
    // What the card says beside where the request lives: the flags that lead
    // the description, then what has happened to it. The line is drawn from
    // [`has_others_line`], the same predicate [`CardGeometry::height`] laid the
    // card out with, so the surface and its text can never disagree about
    // whether that line exists.
    let others = has_others_line(request).then(|| {
        let mut others = request.lead_facts();
        others.extend(request.trail_facts());
        others.join("  -  ")
    });
    let height = geometry.height(request);
    let (rect, mut response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
    // The card acts from the keyboard: `Enter` or `Space` on the focused card
    // opens the request, so the pane records it and the same `Enter` does not
    // also send the prompt's draft.
    crate::panels::keyboard_owner::register(ui.ctx(), response.id);
    // The card is one link with one name: the request and its mode. Everything
    // else it draws is the link's description, so a screen reader hears one
    // node and one action, and the painted lines are never announced twice.
    let (badge_word, badge_tone) = badge_of(request);
    let name = format!("{}  {badge_word}", request.headline());
    response.widget_info(|| WidgetInfo::labeled(Role::Link, ui.is_enabled(), &name));
    let description = facts(request).join(" - ");
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_description(description.clone());
    });
    if !ui.is_rect_visible(rect) {
        return RowOutcome::default();
    }
    paint_card(ui, CardKind::Outlined, palette, rect);
    let content = rgb(palette.m3.on_surface);
    let variant = rgb(palette.m3.on_surface_variant);
    let corners = card::corner_radius();
    paint_state_layer(ui, &response, corners, content);
    paint_focus_ring(ui, &response, corners, palette);
    response = response.on_hover_cursor(CursorIcon::PointingHand);

    let left = rect.left() + geometry.inset;
    let right = rect.right() - geometry.inset;
    let mut y = rect.top() + geometry.inset;
    // The status line: the state dot, the label, and the mode badge at the
    // right edge.
    let centre = y + geometry.status / 2.0;
    ui.painter().circle_filled(
        egui::pos2(left + geometry.dot / 2.0, centre),
        geometry.dot / 2.0,
        accent,
    );
    let badge = badge_at(ui, palette, badge_tone, &badge_word, right, centre);
    let mut cut = paint_line(
        ui,
        &request.label,
        geometry.status_font.clone(),
        variant,
        left + geometry.dot + space::SM,
        badge.left() - space::SM,
        centre,
    );
    y += geometry.status;
    if !title.is_empty() {
        cut |= paint_line(
            ui,
            title,
            geometry.title_font.clone(),
            content,
            left,
            right,
            y + geometry.gap + geometry.title / 2.0,
        );
        y += geometry.gap + geometry.title;
    }
    let small = geometry.support_font.clone();
    cut |= paint_line(
        ui,
        &location,
        small.clone(),
        variant,
        left,
        right,
        y + geometry.gap + geometry.support / 2.0,
    );
    y += geometry.gap + geometry.support;
    if !status.is_empty() {
        cut |= paint_line(
            ui,
            &status,
            small.clone(),
            variant,
            left,
            right,
            y + geometry.gap + geometry.support / 2.0,
        );
        y += geometry.gap + geometry.support;
    }
    if let Some(others) = &others {
        cut |= paint_line(
            ui,
            others,
            small,
            variant,
            left,
            right,
            y + geometry.gap + geometry.support / 2.0,
        );
    }
    if cut {
        // Hovering reveals what the cut hid. The card's name carries the
        // request's full headline and its mode, which the description (the
        // facts) does not repeat, so the two together are the whole card.
        response = plain_tooltip(response, palette, &format!("{name}\n{description}"));
    }
    // The menu's contents are drawn only while it is open, so a closed menu
    // costs one hover-and-secondary-click check per card.
    // A switched-off request has no card (`autofix_view` leaves it out), so
    // paused is the only state a card can be resumed from.
    let resumable = request.mode == AutofixMode::Paused;
    let chosen = card_menu(ui, &response, rect, resumable, palette);
    let session = |choice| (chosen == Some(choice)).then(|| request.session_id.clone());
    RowOutcome {
        opened: response.clicked(),
        remove: session(CardChoice::Remove),
        open_session: session(CardChoice::OpenSession),
        resume: session(CardChoice::Resume),
    }
}

/// The card's menu ([`OPEN_SESSION`], [`RESUME`] on a paused request, [`REMOVE`]), opened the same way by the pointer and by the
/// keyboard.
///
/// A right-click opens it at the pointer. `Shift+F10` on the focused card opens
/// it at the card and gives its first item the focus, so every entry is
/// reachable without a pointer: `Enter` chooses the focused one (`Remove` asks
/// before it acts), and `Esc` closes the menu. Both paths draw the same items,
/// so they cannot drift apart.
///
/// # Arguments
///
/// * `ui` - the ui the card was drawn in, for its input and its context.
/// * `response` - the card's response, which is what the menu belongs to.
/// * `rect` - the card's rectangle, the anchor a key-opened menu uses.
/// * `resumable` - whether the request is paused, so [`RESUME`] is offered.
/// * `palette` - the colours.
///
/// # Returns
///
/// The entry chosen this frame, if any.
fn card_menu(
    ui: &egui::Ui,
    response: &Response,
    rect: Rect,
    resumable: bool,
    palette: &Palette,
) -> Option<CardChoice> {
    let ctx = ui.ctx();
    // The keyboard path the session rows have (spec SESSIONMENU, SPEC.md 6.1c):
    // the menu that a right-click opens is the menu `Shift+F10` opens. The press
    // is read from the frame's events, so the modifier that opened the menu is
    // the one the event carries rather than the keyboard's current state.
    let held = response.id.with("autofix_menu_by_key");
    let focus_pending = response.id.with("autofix_menu_focus_pending");
    let mut by_key = ctx.data(|d| d.get_temp::<bool>(held).unwrap_or(false));
    if response.has_focus()
        && ui.input(|i| {
            i.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Key {
                        key: egui::Key::F10,
                        pressed: true,
                        modifiers,
                        ..
                    } if modifiers.shift
                )
            })
        })
    {
        by_key = true;
        // The first item takes the focus once, when the menu opens; asking on
        // every frame would pull it back from an item the arrow keys reached.
        ctx.data_mut(|d| d.insert_temp(focus_pending, true));
    }
    // A click anywhere, and `Esc`, dismiss a menu the keyboard opened, as they
    // dismiss the session rows' menu. The popup closes by itself as well, but
    // the pane keeps the state that opened it, so it says so here instead of
    // reopening the menu on the next frame.
    if by_key && ui.input(|i| i.key_pressed(egui::Key::Escape) || i.pointer.any_click()) {
        by_key = false;
    }
    ctx.data_mut(|d| {
        if by_key {
            d.insert_temp(held, true);
        } else {
            d.remove::<bool>(held);
        }
    });
    // A right-click opens the menu and a primary click closes it, as it did
    // through `container_context_menu`; a key press says which way it goes.
    let open = if by_key || response.container_secondary_clicked() {
        Some(egui::SetOpenCommand::Bool(true))
    } else if response.clicked() {
        Some(egui::SetOpenCommand::Bool(false))
    } else {
        None
    };
    // A menu the keyboard opened is anchored to the card, because there is no
    // pointer to follow: anchored to the pointer instead, it would draw not at
    // all with the pointer outside the window. The pointer's own menu opens
    // where it was clicked.
    let popup = if by_key {
        egui::Popup::menu(response).anchor(egui::PopupAnchor::Position(rect.left_bottom()))
    } else {
        egui::Popup::menu(response).at_pointer_fixed()
    };
    let chosen = popup
        .open_memory(open)
        .frame(crate::material::menu::menu_frame(palette))
        .show(|ui| {
            let mut entries = vec![(CardChoice::OpenSession, OPEN_SESSION)];
            if resumable {
                entries.push((CardChoice::Resume, RESUME));
            }
            entries.push((CardChoice::Remove, REMOVE));
            let mut chosen = None;
            for (index, (choice, label)) in entries.into_iter().enumerate() {
                let item = menu_item(ui, palette, None, label, None);
                // The menu the keyboard opened gives its first item the focus,
                // so `Enter` presses it. Every item is registered with the pane
                // so that the same `Enter` presses the item rather than also
                // sending the prompt's draft.
                if index == 0
                    && by_key
                    && ui.ctx().data(|d| d.get_temp(focus_pending)) == Some(true)
                {
                    item.request_focus();
                    ui.ctx().data_mut(|d| d.remove::<bool>(focus_pending));
                }
                crate::panels::keyboard_owner::register(ui.ctx(), item.id);
                if item.clicked() {
                    chosen = Some(choice);
                }
            }
            chosen
        })
        .and_then(|done| done.inner);
    if chosen.is_some() {
        // The item is chosen: the menu has done its work, and the next frame
        // must not reopen it.
        ctx.data_mut(|d| d.remove::<bool>(held));
    }
    chosen
}

/// One entry of the pane's scrollable body.
#[derive(Clone, Copy)]
enum Slot<'a> {
    /// A project's heading, with how many requests are listed under it.
    Heading {
        /// The project's name.
        project: &'a str,
        /// How many requests the section lists.
        count: usize,
    },
    /// One request's card.
    Card(&'a AutofixRow),
    /// The wake-ups recorded for one request, under its card.
    Wakeups(&'a AutofixRow),
}

/// One entry of the body and where it sits in the scroll.
struct Laid<'a> {
    /// What to draw.
    slot: Slot<'a>,
    /// The entry's place in the body, counted from the first: what its widget
    /// ids are salted with, so an entry keeps its identity while the set of
    /// entries on screen changes.
    index: usize,
    /// Distance from the top of the body's content, in points.
    top: f32,
    /// How much room it takes, in points.
    height: f32,
}

/// Where every entry of the pane's body sits, so a frame draws only the
/// entries it can show instead of laying out the whole list.
///
/// The body used to be drawn by walking every section and every card each
/// frame, so a pane watching two hundred requests drew two hundred cards to
/// show the ten that fit (E-08). The card heights come from the same rule the
/// cards are drawn with ([`CardGeometry::height`]) and the headings from the
/// font they are set in, so an entry is placed where it would have landed
/// anyway.
struct PaneLayout<'a> {
    /// Every entry, in drawing order, with its place in the scroll.
    items: Vec<Laid<'a>>,
    /// How tall the whole body is, in points.
    total: f32,
}

impl<'a> PaneLayout<'a> {
    /// Place every entry of `sections`, one under the last.
    ///
    /// The gaps are the ones the body has always had: one [`space::XS`] above
    /// the first section and one [`space::LG`] between sections, one
    /// [`space::SM`] under a heading and between two cards.
    ///
    /// # Arguments
    ///
    /// * `ui` - the ui whose fonts give a heading its height.
    /// * `geometry` - the card geometry the frame draws with.
    /// * `sections` - the sections to place, in drawing order.
    ///
    /// # Returns
    ///
    /// The layout, ready to clip to a viewport.
    fn new(ui: &egui::Ui, geometry: &CardGeometry, sections: &[AutofixSection<'a>]) -> Self {
        // A heading is one line set at `text_size::BODY` with an ellipsis, so
        // its height is that font's row.
        let heading_height = ui
            .ctx()
            .fonts_mut(|fonts| fonts.row_height(&FontId::proportional(text_size::BODY)));
        let mut items = Vec::new();
        let mut top = 0.0;
        for (index, section) in sections.iter().enumerate() {
            top += if index > 0 { space::LG } else { space::XS };
            items.push(Laid {
                slot: Slot::Heading {
                    project: section.project,
                    count: section.rows.len(),
                },
                index: items.len(),
                top,
                height: heading_height,
            });
            top += heading_height + space::SM;
            for (position, request) in section.rows.iter().enumerate() {
                if position > 0 {
                    top += space::SM;
                }
                let height = geometry.height(request);
                items.push(Laid {
                    slot: Slot::Card(request),
                    index: items.len(),
                    top,
                    height,
                });
                top += height;
                // The request's wake-ups are an entry of their own, one
                // [`space::XS`] under its card, so the frame draws only the
                // rows on screen exactly as it does the cards. A request that
                // was never woken has no section.
                if !request.has_wakeup_section() {
                    continue;
                }
                top += space::XS;
                let height = geometry.wakeups_height(request);
                items.push(Laid {
                    slot: Slot::Wakeups(request),
                    index: items.len(),
                    top,
                    height,
                });
                top += height;
            }
        }
        Self { items, total: top }
    }

    /// How tall the body is, in points.
    ///
    /// # Returns
    ///
    /// The content height the scroll area is given.
    fn total(&self) -> f32 {
        self.total
    }

    /// The entries that `viewport` shows, in drawing order.
    ///
    /// # Arguments
    ///
    /// * `viewport` - the visible rectangle, in body coordinates from `0`.
    ///
    /// # Returns
    ///
    /// An iterator over the entries that overlap it.
    fn visible<'b>(&'b self, viewport: &'b Rect) -> impl Iterator<Item = &'b Laid<'a>> {
        self.items.iter().filter(move |item| {
            item.top < viewport.bottom() && item.top + item.height > viewport.top()
        })
    }
}

/// Put the pane's scroll back at the top when there is nothing to scroll.
///
/// The offset and its bound are the last frame's measurement of a list, so
/// emptying the pane - its last binding removed, or a read that failed - has to
/// clear them: an offset left standing would let the scroll keys walk down a
/// pane with no content, and the next request to arrive would open the pane
/// part-way down it.
///
/// # Arguments
///
/// * `app` - the App whose pane scroll is reset.
fn reset_scroll(app: &mut App) {
    app.autofix_scroll_offset = 0;
    app.autofix_scroll_max = Some(0);
}

/// Draw the pane's unreadable state: what could not be read, and why.
///
/// The pane's rows come from one read, and a read that failed leaves none of
/// them current. Drawing the previous read's cards, or the empty state's "no
/// request is watched", would both state a fact the pane cannot check, so it
/// says what happened instead: the row names the read that failed and the next
/// line carries the error the read returned.
///
/// # Arguments
///
/// * `ui` - the pane's body.
/// * `error` - why the bindings could not be read.
/// * `palette` - the colours to draw with.
fn read_failure(ui: &mut egui::Ui, error: &str, palette: &Palette) {
    strip::paragraph(ui, READ_ERROR_TEXT, text_size::BODY, rgb(palette.m3.error));
    dense_item(
        ui,
        palette,
        0.0,
        Disclosure::None,
        Some(palette.error),
        error,
        &[],
    );
}

/// Draw the pane's empty state: what will fill it, and the one action that gets
/// a request there.
///
/// The action is a Material assist chip carrying [`EMPTY_ACTION`] (or
/// [`EMPTY_RESUME_ACTION`] for a bound session), the step [`EMPTY_HINT`] has
/// just named. Pressing it puts that command in the prompt
/// and moves the focus there, as the Messages pane's starter actions do, so the
/// reader sends it rather than retyping it. It does not run the command itself:
/// `/autofix on` acts on the open session, which the pane may not be describing
/// the same way the prompt will.
///
/// The chip takes the keyboard focus and is registered as the frame's keyboard
/// owner, so `Tab` reaches it, `Enter` or `Space` presses it, and the same
/// `Enter` does not also send the prompt's draft.
///
/// # Arguments
///
/// * `ui` - the pane's body.
/// * `app` - the App whose prompt the action fills.
/// * `palette` - the colours to draw with.
fn empty_state(ui: &mut egui::Ui, app: &mut App, palette: &Palette) {
    strip::paragraph(ui, EMPTY_TEXT, text_size::BODY, rgb(palette.m3.on_surface));
    strip::paragraph(
        ui,
        EMPTY_HINT,
        text_size::SMALL,
        rgb(palette.m3.on_surface_variant),
    );
    ui.add_space(space::SM);
    // The sidebar's cached binding set answers without a database read in the
    // frame: an unbound session needs a bind, a bound one only needs Auto-fix
    // turned back on.
    let command = match app.session.session_id.as_deref() {
        Some(id) if app.sidebar.is_bound(id) => EMPTY_RESUME_ACTION,
        _ => EMPTY_ACTION,
    };
    let action = chip::chip(ui, palette, ChipKind::Assist, None, command);
    crate::panels::keyboard_owner::register(ui.ctx(), action.id);
    if action.clicked() {
        app.session.input = command.to_string();
        // The cursor goes to the end of what was put there, and the completion
        // menus are rebuilt, so a menu opened for the old draft cannot act on
        // the next `Enter`.
        app.input_edited(command.chars().count());
        let prompt = crate::panels::prompt::prompt_id(ui.ctx());
        ui.ctx().memory_mut(|memory| memory.request_focus(prompt));
    }
}

/// Draw the wake-ups recorded for `request` under its card: [`WAKEUPS_LABEL`],
/// then one dense row per wake-up (`5m - auto-fix: CI failed (attempt 1/3)`),
/// newest first, or the one line that says the history could not be read. It is
/// drawn only for a request with a section
/// ([`AutofixRow::has_wakeup_section`]).
///
/// The rows are drawn outside the card rather than painted inside it, so each
/// wake-up is a row of its own that assistive technology reads separately and
/// announces whole (a painted line could only be cut at the card's edge). The
/// card stays the one link to the request, and the rows are indented by the
/// card's own inset so they line up under its text.
///
/// # Arguments
///
/// * `ui` - the entry [`PaneLayout`] placed for these rows.
/// * `request` - the request whose card was just drawn.
/// * `now` - the instant the wake-ups' ages are measured at.
/// * `geometry` - the card geometry the frame draws with, for its inset and the
///   label's type size.
/// * `palette` - the colours to draw with.
fn wakeups(
    ui: &mut egui::Ui,
    request: &AutofixRow,
    now: chrono::DateTime<chrono::Utc>,
    geometry: &CardGeometry,
    palette: &Palette,
) {
    let lines = request.wakeup_lines(now);
    ui.label(
        RichText::new(WAKEUPS_LABEL)
            .size(geometry.support_font.size)
            .strong()
            .color(rgb(palette.m3.on_surface_variant)),
    );
    if lines.is_empty() {
        dense_item(
            ui,
            palette,
            geometry.inset,
            Disclosure::None,
            None,
            request.no_wakeups_text(),
            &[],
        );
        return;
    }
    for line in &lines {
        dense_item(
            ui,
            palette,
            geometry.inset,
            Disclosure::None,
            None,
            line,
            &[],
        );
    }
}

/// Draw the Auto-fix panel into `ui`.
///
/// The watcher's header and the pane's one action are pinned above the body;
/// the sections and their cards scroll under them. The body is placed once
/// (`PaneLayout`) and only the entries the viewport shows are drawn, so the
/// cost of a frame follows the pane's height rather than the number of requests
/// Auto-fix watches.
///
/// # Arguments
///
/// * `ui` - the Auto-fix pane's body.
/// * `app` - the App whose read view is drawn.
/// * `palette` - the colours to draw with.
pub fn autofix_ui(ui: &mut egui::Ui, app: &mut App, palette: &Palette) {
    let mut to_open: Option<String> = None;
    let mut to_remove: Option<String> = None;
    let mut to_focus: Option<String> = None;
    let mut to_resume: Option<String> = None;
    let frame = egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(space::SM as i8, space::SM as i8))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = space::XS / 2.0;
            // The header is drawn outside the scroll area: it describes what
            // the list is showing, and it holds the pane's only button, so
            // neither may scroll away from the reader.
            header(ui, app, palette);
            ui.add_space(space::SM);
            problems(ui, app, palette);
            // A read that failed leaves no rows current, so the pane states
            // that instead of an empty list or the cards of the read before it.
            if let Some(error) = app.autofix_panel.read_error.clone() {
                reset_scroll(app);
                read_failure(ui, &error, palette);
                return;
            }
            if app.autofix_panel.rows.is_empty() {
                reset_scroll(app);
                empty_state(ui, app, palette);
                return;
            }
            // One scroll position, not two. The scroll area owns the wheel, its
            // bar and its own clamping; app-core owns the keyboard. The App's
            // offset is pushed into the area only when app-core moved it, and
            // wherever the area settles is written back below, so the next
            // Ctrl+PageDown continues from where the pointer left off (E-10).
            let geometry = CardGeometry::new(ui.ctx());
            let unit = scroll_unit(&geometry);
            let offset_id = egui::Id::unique("codemason_autofix_scroll_offset");
            let offset = app.autofix_scroll_offset;
            // What the area was last told to show: a difference means the offset
            // moved under it, which only the keyboard does.
            let pushed = ui.ctx().data(|d| d.get_temp::<u16>(offset_id));
            let mut area = egui::ScrollArea::vertical()
                .id_salt("autofix_rows")
                .auto_shrink([false, false]);
            if pushed != Some(offset) {
                area = area.vertical_scroll_offset(f32::from(offset) * unit);
            }
            // The rows are sectioned by project, so a session's request sits
            // with the other requests of the same checkout.
            let sections = app.autofix_panel.sections();
            let layout = PaneLayout::new(ui, &geometry, &sections);
            // One clock for the frame, so two requests woken at the same
            // instant never disagree about how long ago that was.
            let now = chrono::Utc::now();
            let output = area.show_viewport(ui, |ui, viewport| {
                ui.set_height(layout.total());
                for item in layout.visible(&viewport) {
                    let top = ui.max_rect().top() + item.top;
                    let mut child = ui.new_child(
                        egui::UiBuilder::new()
                            .id_salt(("autofix_slot", item.index))
                            .max_rect(Rect::from_min_size(
                                egui::pos2(ui.max_rect().left(), top),
                                egui::vec2(ui.available_width(), item.height),
                            ))
                            .layout(Layout::top_down(Align::Min)),
                    );
                    let ui = &mut child;
                    match item.slot {
                        Slot::Heading { project, count } => {
                            section_heading(ui, project, count, palette);
                        }
                        Slot::Card(request) => {
                            let outcome = row(ui, request, &geometry, palette);
                            if outcome.opened {
                                to_open = Some(request.url.clone());
                            }
                            if let Some(session_id) = outcome.remove {
                                to_remove = Some(session_id);
                            }
                            if let Some(session_id) = outcome.open_session {
                                to_focus = Some(session_id);
                            }
                            if let Some(session_id) = outcome.resume {
                                to_resume = Some(session_id);
                            }
                        }
                        Slot::Wakeups(request) => {
                            wakeups(ui, request, now, &geometry, palette);
                        }
                    }
                }
            });
            // Where the area settled is the pane's offset, and how far it can go
            // is its content less what fits - the same `content - viewport` the
            // area itself clamps to. One position, reported back to the code
            // that owns the keyboard, and the only exact bound there is.
            let settled = (output.state.clamped_offset().y / unit).round() as u16;
            let room = ((output.content_size.y - output.inner_rect.height()).max(0.0) / unit)
                .round() as u16;
            app.autofix_scroll_offset = settled;
            app.autofix_scroll_max = Some(room);
            ui.ctx().data_mut(|d| d.insert_temp(offset_id, settled));
        });
    // The pane is one list region for a screen reader: its header names what
    // the rows are, so the region covers both rather than only the rows that
    // happen to be scrolled into view.
    label_panel(
        ui,
        frame.response.rect,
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
    if let Some(session_id) = to_focus
        && let Err(e) = app.switch_to_session(&session_id)
    {
        app.status = e;
    }
    if let Some(session_id) = to_resume {
        app.resume_autofix(&session_id);
    }
}
