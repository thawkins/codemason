//! The sessions sidebar (the Sessions pane), over app-core's
//! `sessions_sidebar_state`.
//!
//! [`SessionsView`] lists the rows app-core builds
//! ([`build_rows`]): `New session` and `Search` (each with its icon and its
//! key on the right), the `Pinned` section and one section per project
//! (each a small muted heading followed by a painted solid triangle,
//! pointing right when collapsed and down when open), and each session as
//! its title, an attention dot while it needs a look, then two fixed
//! columns on the right: a pull-request icon with the session's request
//! count (always shown, `0` when it has none; see [`RequestBadge`]) and the icon
//! of the execution backend it runs on ([`backend_name`]: local computer,
//! Docker or Podman container, remote system,
//! Kubernetes cluster). Hovering a session shows
//! its age, backend, branch and requests. The open session is highlighted,
//! and while the sidebar has the keyboard the cursor row is too; sessions in
//! the multi-selection carry an accent bar on their left edge. Team leaders
//! are drawn under their parent session with a disclosure triangle (a click
//! on it hides or shows the teammates, a click elsewhere opens the leader),
//! muted with a hint once not running; teammates,
//! running and finished sub-agents are drawn alike under their parent: the
//! agent icon, the name and the first line of the task, dimmed. Background
//! shell tasks are listed under the session that started them with the
//! terminal icon and a `shell:` label.
//!
//! Every agent row (and shell task row) ends in two controls
//! (`row_controls`, [`painted_icon_button`]): a run/pause toggle (two bars
//! while the agent runs, a play arrow otherwise, disabled where neither
//! applies) and a trash can. A click on either opens app-core's yes/no
//! confirmation (`agent_rows::request`); nothing acts before `Yes`. A
//! disabled control still keeps its clicks from the row under it. Each
//! row's tooltip is its `agent_rows::tip`.
//!
//! At the start of the row, before its text, every agent row has an
//! activity indicator (`material::icon_button::activity_indicator`, a
//! circular arrow): it turns, about once a second in cyan, while
//! `agent_rows::is_active` says the agent's loop is working, and is still
//! otherwise (greyed on a finished sub-agent or an unstarted teammate). Its
//! accessible name is `Active` or `Idle`. Only while a turning indicator is
//! drawn on screen does the pane ask for frames (about 30 a second).
//!
//! Right beside that indicator, a row whose session is waiting on the user (a
//! permission request or a question is pending, `agent_rows::awaits_user`)
//! shows a bright yellow `!` in the theme's warning colour. Its slot is
//! reserved on every agent row, so the mark never shifts the row's text, and
//! it is painted only while it applies. Its accessible name is `Waiting for
//! your input`.
//!
//! The row icons are painted (like the disclosure triangle) rather than
//! drawn from the icon font, whose bundled subset has no pull-request,
//! container, cloud, trash or pause glyphs.
//!
//! Resting the pointer on a session row opens one card beside it, whether or
//! not the session has requests: the card is the Material **rich** tooltip
//! ([`card_surface`]) saying what the row is and what it is doing, and when the
//! session has requests a [`card_divider`] parts those facts from their list at
//! its foot. Each request is a Material list item: its state in a filled round
//! container on the left, its title, then a small state badge beside the
//! repository and number - with one error badge per reason it cannot land - and
//! its diff size (`+120 -7`, GitHub only) in the theme's own added/removed
//! colours once the history refresh has read it. The Material `autorenew` icon
//! marks the request Auto-fix watches, and a click opens it in the browser
//! ([`App::open_url`]).
//! Five requests are shown whole and any more scroll, so a long history costs
//! the same room as a short one. The card's top-left corner sits at the point
//! on the row the pointer rests on, and it stays open while the pointer is on
//! it - which it must be, to scroll that list or click a request - closing once
//! the pointer leaves both it and its row.
//!
//! The card starts at that point rather than at the corner
//! `Response::on_hover_text` anchors to, which on a row filling the pane's
//! width is the pane's own left edge. It waits for the pointer to rest, as
//! egui's own tooltips do, so sweeping down the pane does not flash a card off
//! every row on the way. It says the row's heading, its state on one line - not
//! the three a `Status:`, `Activity:` and attention line used to spend on one
//! fact - then one row per fact that applies, and no fact that only repeats the
//! heading or the row.
//!
//! Every action is app-core's: a click calls
//! [`click_row`] (switches to the session, opens a new one, starts the
//! filter or toggles a section; `Ctrl`+click toggles the selection) and a
//! right-click calls [`open_row_menu`] (the session or project menu, drawn
//! by `crate::dialogs::session_menu`). Keys reach
//! `sessions_sidebar_state::handle_key` through the key router: `Alt+S`
//! shows, focuses and hides the sidebar, and while it is focused the arrows,
//! `Enter`, `m`, `Shift+F10` and the other sidebar keys act on the cursor
//! row, exactly as in the TUI.
//!
//! The session count is in the dock tab's title ([`tab_title`]), not in the
//! panel.
//!
//! The list is virtualised with `ScrollArea::show_viewport` over a table of
//! row heights (one text row per sidebar row), so a long session list costs
//! only the visible rows. `show_rows` is not used because a section's blank
//! row is drawn shorter than a session row, and `show_rows` assumes every row
//! is the same height.
//!
//! Dependencies: `codemason-app-core` (sidebar state and actions),
//! `codemason-config` (backend kinds), `chrono` (relative ages), `egui` and
//! [`crate::palette`].

use codemason_agent::team::MemberStatus;
use codemason_app_core::agent_rows::{
    AgentTarget, AgentVerb, RowRequest, RowTip, TipField, TipTone, Toggle, awaits_user,
    confirm_label, finished_hint, is_active, request, target_of, tip, toggle_of,
};
use codemason_app_core::app::{App, Attention};
use codemason_app_core::autofix_panel::AutofixMode;
use codemason_app_core::geometry::Area;
use codemason_app_core::sessions_sidebar_state::{
    LeaderState, PINNED_KEY, SidebarRow, attention_of, backend_of, build_rows, click_row,
    leader_label, open_row_menu, refresh_if_dirty, relative_age, selectable, shell_label,
    toggle_leader,
};
use codemason_config::ExecutionBackendKind;
use codemason_storage::{DiffStats, RequestProblem, SessionRequest};
use egui::{
    Atom, Atoms, Color32, CornerRadius, Id, IdSalt, IntoAtoms, Painter, Pos2, Rect, RichText, Role,
    ScrollArea, Sense, Stroke, Vec2, WidgetInfo, pos2, vec2,
};

use crate::dialogs::session_menu;
use crate::icons::{Icon, icon_label};
use crate::material::badge::{BadgeTone, badge_colours, badge_size, paint_badge};
use crate::material::feedback::{
    CardInk, card_divider, card_surface, card_tooltip, rested_for_tooltip,
};
use crate::material::icon_button::{
    Activity, PaintedIcon, activity_indicator, painted_icon_button, painted_icon_shapes,
};
use crate::material::{elided_galley, icon_galley, paint_focus_ring, state_opacity};
use crate::metrics::{radius, text_size};
use crate::palette::{Palette, dimmed_text, readable_text, rgb, to_rgb};
use crate::styled_text::drawable;

/// Accessible label of the session list.
pub const SESSIONS_LABEL: &str = "Sessions";

/// Accessible label of the session card's request list.
pub const REQUESTS_LABEL: &str = "Pull and merge requests";

/// How much larger a section heading is drawn than a session row's title.
///
/// The titles are drawn in `TextStyle::Button`; the heading is this factor of
/// that, so it stays a fifth larger whatever the window's font size is.
const HEADING_SCALE: f32 = 1.2;

/// The height of a section's blank row above its heading, as a fraction of a
/// full row: the gap above a project heading is 40% smaller than a blank row
/// used to make it.
const SECTION_GAP_SCALE: f32 = 0.6;

/// The size a section heading is drawn at, given its session titles' size.
///
/// # Arguments
///
/// * `title_size` - the size the session rows' titles are drawn at.
///
/// # Returns
///
/// [`HEADING_SCALE`] of `title_size`.
#[doc(hidden)]
#[must_use]
pub fn heading_size(title_size: f32) -> f32 {
    title_size * HEADING_SCALE
}

/// The height of a section's blank row above its heading.
///
/// # Arguments
///
/// * `row_height` - the height of a full session row.
///
/// # Returns
///
/// [`SECTION_GAP_SCALE`] of `row_height`.
#[doc(hidden)]
#[must_use]
pub fn section_gap_height(row_height: f32) -> f32 {
    row_height * SECTION_GAP_SCALE
}

/// Scroll state the sidebar keeps between frames.
#[derive(Debug, Default)]
pub struct SessionsView {
    /// The cursor row drawn last frame, to scroll it into view once it moves.
    last_cursor: Option<usize>,
    /// The session card that is open, if any.
    card: Option<OpenCard>,
    /// Where that card was drawn last frame.
    card_rect: Option<Rect>,
}

/// Pull/merge request state of a session, as its row's badge shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestState {
    /// The session has had no request.
    None,
    /// The session has had requests, none bound now.
    Past,
    /// The session is bound to a request (Auto-fix may be on or off).
    Active,
    /// The session is bound to a request and Auto-fix waits on the user.
    Paused,
    /// The session's newest request is merged, the same purple the request
    /// list draws a merged request in.
    Merged,
    /// The session's newest request cannot land: CI failed for its head
    /// commit, or it conflicts with its target branch. Drawn red. A paused
    /// binding reads as [`Self::Paused`] instead, and its reasons are named in
    /// the row's tooltip.
    Failing,
    /// The sidebar could not read the session's request state, so whether its
    /// newest request can land is unknown (E-15). Drawn in the theme's
    /// informational colour with `?` where the count goes, and named in the row's
    /// tooltip: a failed read must not read as a healthy request. A merged
    /// request or a paused binding still outranks it, because those are facts
    /// the reads that failed do not carry and the user can act on them.
    Unavailable,
}

/// What the sidebar can say about whether a session's newest request can land.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestLanding {
    /// Nothing is known to be wrong with it: its CI has not failed, it does not
    /// conflict, and either it has been read or there is no request to read.
    Clean,
    /// It cannot land, for these reasons.
    Blocked(RequestProblem),
    /// The request state could not be read, so whether it can land is not
    /// known. Distinct from [`Self::Clean`], which states that it can (E-15).
    Unavailable,
}

/// The pull-request badge of a session row: always drawn, with a count of
/// `0` when the session has had no request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequestBadge {
    /// Requests the session has had (at least 1 while one is bound).
    pub count: usize,
    /// Whether one is bound now, and whether Auto-fix waits on the user.
    pub state: RequestState,
}

/// The text a session row's request-count column shows when the sidebar could
/// not read the request state (E-15).
///
/// A failed read is neither a count nor a clean bill, so the row says the data
/// is unavailable instead of drawing a number it cannot stand behind.
pub const REQUESTS_UNAVAILABLE_TEXT: &str = "data unavailable";

impl RequestBadge {
    /// The text of the row's request-count column: the number of requests, or
    /// `?` when the state is [`RequestState::Unavailable`] and so the count is
    /// not known either.
    ///
    /// # Returns
    ///
    /// e.g. `3`, or `?` when the count is not known.
    #[must_use]
    pub fn count_text(self) -> String {
        if self.state == RequestState::Unavailable {
            "?".to_string()
        } else {
            self.count.to_string()
        }
    }
}

/// The pull-request badge of session `id`, from the sidebar's cached
/// request totals and bound requests.
///
/// # Arguments
///
/// * `app` - the App whose cached sidebar data is read.
/// * `id` - the session id.
///
/// # Returns
///
/// The badge; a session with no request has `count` 0 and
/// [`RequestState::None`].
#[must_use]
pub fn request_badge(app: &App, id: &str) -> RequestBadge {
    let total = app.sidebar.request_totals.get(id).copied().unwrap_or(0);
    // A merged request is terminal, so it colours the badge whatever
    // Auto-fix is doing with it: the watcher stops polling a merged request.
    if newest_request_is_merged(app, id) {
        return RequestBadge {
            count: total.max(1),
            state: RequestState::Merged,
        };
    }
    // A paused binding outranks one that cannot land: paused means the work
    // is waiting on the user, and that is what they have to act on. The
    // reasons it cannot land are still named in the row's tooltip, so the
    // amber badge hides nothing.
    if app.sidebar.is_autofix_paused(id) {
        return RequestBadge {
            count: total.max(1),
            state: RequestState::Paused,
        };
    }
    // A request that cannot land reads red. Its reason is the newest open
    // request's, since a merged or closed one has no CI left to fail. A request
    // whose state could not be read reads as unknown rather than healthy.
    match request_landing(app, id) {
        RequestLanding::Blocked(_) => {
            return RequestBadge {
                count: total.max(1),
                state: RequestState::Failing,
            };
        }
        RequestLanding::Unavailable => {
            return RequestBadge {
                count: total.max(1),
                state: RequestState::Unavailable,
            };
        }
        RequestLanding::Clean => {}
    }
    match (app.sidebar.is_bound(id), total) {
        (true, n) => RequestBadge {
            count: n.max(1),
            state: RequestState::Active,
        },
        (false, 0) => RequestBadge {
            count: 0,
            state: RequestState::None,
        },
        (false, n) => RequestBadge {
            count: n,
            state: RequestState::Past,
        },
    }
}

/// Whether the newest request session `id` has had is merged, which colours
/// its row's pull-request badge purple.
///
/// The newest history row is the request the badge counts towards, and a
/// merge is terminal, so an older merged request behind a newer open one does
/// not colour the badge.
///
/// # Arguments
///
/// * `app` - the App whose cached request history is read.
/// * `id` - the session id.
///
/// # Returns
///
/// `true` when the session's newest request is `merged`.
fn newest_request_is_merged(app: &App, id: &str) -> bool {
    app.sidebar
        .request_history
        .get(id)
        .and_then(|requests| requests.first())
        .is_some_and(|request| request.state == "merged")
}

/// What the sidebar can say about whether session `id`'s newest request can
/// land.
///
/// The newest history row is the request the badge counts towards, so an older
/// request's failed CI does not colour a badge for a newer, healthy one.
///
/// A sidebar whose request state could not be read says [`RequestLanding::
/// Unavailable`] rather than [`RequestLanding::Clean`]: a read that was never
/// made is not evidence that the request is healthy (E-15).
///
/// # Arguments
///
/// * `app` - the App whose cached request history and problems are read.
/// * `id` - the session id.
///
/// # Returns
///
/// [`RequestLanding::Blocked`] with the newest request's problems, [`Clean`] when
/// there is nothing known to be wrong with it or no request to be wrong with,
/// and [`Unavailable`] when the state could not be read.
///
/// [`Clean`]: RequestLanding::Clean
/// [`Unavailable`]: RequestLanding::Unavailable
#[must_use]
pub fn request_landing(app: &App, id: &str) -> RequestLanding {
    let has_request =
        app.sidebar.request_totals.get(id).copied().unwrap_or(0) > 0 || app.sidebar.is_bound(id);
    if !has_request {
        // There is no request, so there is nothing this row could be claiming
        // about one: a failed read hides no badge here.
        return RequestLanding::Clean;
    }
    if app.sidebar.requests_unreadable {
        return RequestLanding::Unavailable;
    }
    let problem = app
        .sidebar
        .request_history
        .get(id)
        .and_then(|requests| requests.first())
        .filter(|request| request.state == "open")
        .and_then(|request| {
            app.sidebar.request_problems.get(&(
                request.host.clone(),
                request.repo.clone(),
                request.number,
            ))
        })
        .copied()
        .unwrap_or_default();
    if problem.is_clean() {
        RequestLanding::Clean
    } else {
        RequestLanding::Blocked(problem)
    }
}

/// The name of an execution backend, as a session row's tooltip and
/// accessible description give it.
///
/// # Arguments
///
/// * `kind` - the backend kind.
///
/// # Returns
///
/// e.g. `Local computer` or `Podman container`.
#[must_use]
pub const fn backend_name(kind: ExecutionBackendKind) -> &'static str {
    match kind {
        ExecutionBackendKind::Local => "Local computer",
        ExecutionBackendKind::Docker => "Docker container",
        ExecutionBackendKind::Podman => "Podman container",
        ExecutionBackendKind::Remote => "Remote system",
        ExecutionBackendKind::Kubernetes => "Kubernetes cluster",
    }
}

/// The colour of a session's attention dot, or `None` when it is idle.
fn attention_colour(attention: Attention, palette: &Palette) -> Option<Color32> {
    match attention {
        Attention::Waiting => Some(palette.warning),
        Attention::Running => Some(palette.accent),
        Attention::Error => Some(palette.error),
        Attention::Unread => Some(palette.info),
        Attention::Idle => None,
    }
}

/// What a session row says beyond its title and agent: how long ago it was
/// last active, and - when they apply - the backend it runs on, its branch and
/// its pull/merge requests.
///
/// A fact that would only restate the row is left out. An idle session is
/// backed by the local machine, which is where the window itself runs, so
/// `Backend` is stated only for a session running somewhere else. A session
/// with no requests says nothing about them, rather than `0` on every row.
///
/// The attention state is not here: the row's tooltip already says what the
/// session is doing on its state line, so `Running`, `Waiting for you` and
/// `Unread` are not stated a second time.
///
/// # Arguments
///
/// * `app` - the App whose cached sidebar data is read.
/// * `id` - the session id.
/// * `updated_at` - the session's RFC 3339 last-activity time.
/// * `branch` - the session's branch, if it has one.
/// * `requests` - requests whose source is `branch`, when known.
///
/// # Returns
///
/// The facts, e.g. `[Updated 3h ago, Branch feature/x, Requests 2]`.
#[must_use]
pub fn session_fields(
    app: &App,
    id: &str,
    updated_at: &str,
    branch: Option<&str>,
    requests: Option<i64>,
) -> Vec<TipField> {
    let age = relative_age(updated_at, chrono::Utc::now());
    let mut fields = vec![TipField::new(
        "Updated",
        if age == "now" {
            "just now".to_string()
        } else {
            format!("{age} ago")
        },
    )];
    let backend = backend_of(app, id);
    if backend != ExecutionBackendKind::Local {
        fields.push(TipField::new("Backend", backend_name(backend)));
    }
    if let Some(branch) = branch {
        // Requests whose source is this branch are worth telling apart from
        // the session's whole history, so they are counted beside it.
        let value = match requests.filter(|n| *n > 0) {
            Some(n) => format!("{branch} ({n} requests from it)"),
            None => branch.to_string(),
        };
        fields.push(TipField::new("Branch", value));
    }
    let badge = request_badge(app, id);
    let landing = request_landing(app, id);
    let state = match badge.state {
        RequestState::None | RequestState::Past => String::new(),
        RequestState::Failing | RequestState::Unavailable => String::new(),
        RequestState::Active => " (one bound)".to_string(),
        RequestState::Paused => format!(
            " (one bound, Auto-fix {})",
            codemason_types::autofix_text::WAITING_FACT
        ),
        RequestState::Merged => " (merged)".to_string(),
    };
    let mut value = format!("{}{state}", badge.count);
    // Name what is wrong, so a request that cannot land says why rather than
    // only that something is - and a paused one says both, because the user
    // needs both facts to act. The reasons are named, never counted: a count of
    // them ("1 (2 cannot land: ...)") reads as two requests failing when it is
    // one request with two reasons.
    match landing {
        RequestLanding::Clean => {}
        RequestLanding::Blocked(problem) => {
            value.push_str(&format!(" (cannot land: {})", problem.labels().join(", ")));
        }
        RequestLanding::Unavailable => {
            // A read that failed is not a clean bill, and the cached count is
            // not one either: the row says the data is unavailable instead of
            // stating a number as though the forge had answered (E-15). What
            // another read did establish - that one is bound, that Auto-fix
            // waits, that it merged - is still said, because the user can act on
            // it and this read failing does not unsay it.
            value = format!("{REQUESTS_UNAVAILABLE_TEXT}{state}");
        }
    }
    // Nothing has happened with a request, and nothing is wrong with one: the
    // row's own request icon already says there are none.
    if badge.count > 0 || landing != RequestLanding::Clean {
        fields.push(TipField::new("Requests", value));
    }
    fields
}

/// The facts of [`session_fields`] as plain `label: value` lines, for a
/// surface that draws text rather than the window's tooltip card.
///
/// # Arguments
///
/// * `app` - the App whose cached sidebar data is read.
/// * `id` - the session id.
/// * `updated_at` - the session's RFC 3339 last-activity time.
/// * `branch` - the session's branch, if it has one.
/// * `requests` - requests whose source is `branch`, when known.
///
/// # Returns
///
/// The lines, e.g. `["Updated: 3h ago", "Branch: feature/x"]`.
#[must_use]
pub fn session_details(
    app: &App,
    id: &str,
    updated_at: &str,
    branch: Option<&str>,
    requests: Option<i64>,
) -> Vec<String> {
    session_fields(app, id, updated_at, branch, requests)
        .iter()
        .map(|field| format!("{}: {}", field.label, field.value))
        .collect()
}

/// The id of a session row's attention-dot slot.
fn attention_id() -> IdSalt {
    IdSalt::new("sessions_attention")
}

/// The id of a session row's pull-request badge slot.
fn pr_id() -> IdSalt {
    IdSalt::new("sessions_pr")
}

/// The id of a session row's backend icon slot.
fn backend_id() -> IdSalt {
    IdSalt::new("sessions_backend")
}

/// The colour a merged request is drawn in: the fill of the badge a merged
/// request carries ([`state_tone`]), so the row's icon and the card's badge
/// are one Material role rather than two shades of one.
///
/// It is read from the badge rather than named again here: a second spelling
/// of the role is exactly how the icon and the badge drifted apart before.
/// The request list and the row badge both draw in it, so "merged" reads the
/// same everywhere.
fn merged_colour(palette: &Palette) -> Color32 {
    badge_colours(palette, state_tone(MERGED_STATE)).0
}

/// The colour of a pull-request badge: muted with no request, accent for
/// past ones, success while one is bound, warning while Auto-fix waits, the
/// tertiary role once the newest request is merged (`merged_colour`, the same
/// role the card's merged badge fills with), error when it cannot land, and the
/// informational colour when the state could not be read - unknown is neither a
/// failure nor a clean bill (E-15).
///
/// # Arguments
///
/// * `state` - the badge's state.
/// * `palette` - the colours to pick from.
///
/// # Returns
///
/// The colour the row's pull-request icon and count are drawn in.
#[must_use]
pub fn request_colour(state: RequestState, palette: &Palette) -> Color32 {
    match state {
        RequestState::None => palette.muted,
        RequestState::Past => palette.accent,
        RequestState::Active => palette.success,
        RequestState::Paused => palette.warning,
        RequestState::Merged => merged_colour(palette),
        RequestState::Failing => palette.error,
        RequestState::Unavailable => palette.info,
    }
}

/// The stroke row icons are painted with, for an icon `size` high.
fn icon_stroke(size: f32, colour: Color32) -> Stroke {
    Stroke::new((size / 12.0).max(1.0), colour)
}

/// The square, `scale` of the shorter side of `slot`, centred in it.
fn icon_square(slot: Rect, scale: f32) -> Rect {
    Rect::from_center_size(
        slot.center(),
        egui::Vec2::splat(slot.height().min(slot.width()) * scale),
    )
}

/// Paint a pull-request icon (two commits on a line, and a branch curling
/// back into it) in the square `q`. Points are fractions of `q`.
fn paint_pr_icon(painter: &Painter, q: Rect, colour: Color32) {
    let at = |x: f32, y: f32| q.lerp_inside(vec2(x, y));
    let stroke = icon_stroke(q.width(), colour);
    let radius = q.width() * 0.13;
    for centre in [at(0.25, 0.17), at(0.25, 0.83), at(0.75, 0.83)] {
        painter.circle_stroke(centre, radius, stroke);
    }
    painter.line_segment([at(0.25, 0.3), at(0.25, 0.7)], stroke);
    // The branch: up from its commit, then left into an arrow head.
    painter.add(egui::Shape::line(
        vec![
            at(0.75, 0.7),
            at(0.75, 0.27),
            at(0.65, 0.17),
            at(0.53, 0.17),
        ],
        stroke,
    ));
    painter.line_segment([at(0.53, 0.17), at(0.65, 0.05)], stroke);
    painter.line_segment([at(0.53, 0.17), at(0.65, 0.29)], stroke);
}

/// Points, as fractions of a square, on the arc of the circle at
/// (`cx`, `cy`) of `radius` from angle `from` to `to` (degrees, clockwise on
/// screen from the +x axis).
fn arc(cx: f32, cy: f32, radius: f32, from: f32, to: f32) -> impl Iterator<Item = egui::Vec2> {
    (0..=8u8).map(move |i| {
        let t = (to - from).mul_add(f32::from(i) / 8.0, from).to_radians();
        vec2(radius.mul_add(t.cos(), cx), radius.mul_add(t.sin(), cy))
    })
}

/// Paint the icon of execution backend `kind` in the square `q`: a monitor
/// for the local computer, a shipping container for Docker, a pod of three
/// containers for Podman, a cloud for a remote system and a seven-spoke wheel
/// for a Kubernetes cluster. Points are
/// fractions of `q`.
fn paint_backend_icon(painter: &Painter, q: Rect, kind: ExecutionBackendKind, colour: Color32) {
    let at = |x: f32, y: f32| q.lerp_inside(vec2(x, y));
    let s = q.width();
    let stroke = icon_stroke(s, colour);
    let outline = |min: Pos2, max: Pos2, rounding: f32| {
        painter.rect_stroke(
            Rect::from_min_max(min, max),
            s * rounding,
            stroke,
            egui::StrokeKind::Middle,
        );
    };
    match kind {
        ExecutionBackendKind::Local => {
            outline(at(0.0, 0.1), at(1.0, 0.68), 0.08);
            painter.line_segment([at(0.5, 0.68), at(0.5, 0.92)], stroke);
            painter.line_segment([at(0.25, 0.92), at(0.75, 0.92)], stroke);
        }
        ExecutionBackendKind::Docker => {
            outline(at(0.0, 0.2), at(1.0, 0.8), 0.06);
            for x in [0.3, 0.5, 0.7] {
                painter.line_segment([at(x, 0.32), at(x, 0.68)], stroke);
            }
        }
        ExecutionBackendKind::Podman => {
            outline(at(0.05, 0.55), at(0.45, 0.95), 0.05);
            outline(at(0.55, 0.55), at(0.95, 0.95), 0.05);
            outline(at(0.3, 0.07), at(0.7, 0.47), 0.05);
        }
        ExecutionBackendKind::Remote => {
            let points: Vec<Pos2> = arc(0.24, 0.63, 0.17, 90.0, 250.0)
                .chain(arc(0.52, 0.48, 0.27, 195.0, 335.0))
                .chain(arc(0.78, 0.6, 0.2, 250.0, 450.0))
                .map(|v| q.lerp_inside(v))
                .collect();
            painter.add(egui::Shape::closed_line(points, stroke));
        }
        ExecutionBackendKind::Kubernetes => {
            let centre = at(0.5, 0.5);
            painter.circle_stroke(centre, s * 0.36, stroke);
            for spoke in 0..7_u8 {
                let angle = std::f32::consts::TAU * f32::from(spoke) / 7.0;
                // The first spoke points up.
                let out = vec2(angle.sin(), -angle.cos());
                painter.line_segment([centre, centre + out * (s * 0.5)], stroke);
            }
        }
    }
}

/// How much room a session row's request count has, in points: its own column
/// less the request icon and the gap the count starts after.
///
/// The count is painted into this room, so a column too narrow for the number
/// elides it rather than letting it run into the backend icon beside it (E-12).
///
/// # Arguments
///
/// * `pr_slot` - the row's request column.
/// * `icon` - the request icon drawn at its left edge.
///
/// # Returns
///
/// The room left for the number; never negative.
#[must_use]
pub fn count_room(pr_slot: Rect, icon: Rect) -> f32 {
    (pr_slot.right() - (icon.right() + COUNT_ICON_GAP)).max(0.0)
}

/// Gap between a session row's request icon and its count, in points.
const COUNT_ICON_GAP: f32 = 2.0;

/// Paint the right-hand columns of a session row: the pull-request icon
/// and count in `pr_slot` and the backend icon in `backend_slot`.
fn paint_session_badges(
    ui: &egui::Ui,
    pr_slot: Rect,
    backend_slot: Rect,
    badge: RequestBadge,
    backend: ExecutionBackendKind,
    palette: &Palette,
) {
    let painter = ui.painter();
    let colour = request_colour(badge.state, palette);
    let icon = Rect::from_min_size(pr_slot.min, egui::Vec2::splat(pr_slot.height()));
    paint_pr_icon(painter, icon_square(icon, 0.85), colour);
    // The count stays inside its own column. The column is sized for the widest
    // count in the list, so this only bites on a row squeezed narrower than that
    // - and then the number is elided rather than spilled over the backend icon
    // beside it. An unknown count is drawn as `?`, never as a number the row
    // cannot stand behind (E-15).
    let font = egui::TextStyle::Small.resolve(ui.style());
    let count = elided_galley(
        ui,
        &badge.count_text(),
        font,
        colour,
        count_room(pr_slot, icon),
    );
    painter.galley(
        pos2(
            icon.right() + COUNT_ICON_GAP,
            pr_slot.center().y - count.size().y / 2.0,
        ),
        count,
        colour,
    );
    paint_backend_icon(
        painter,
        icon_square(backend_slot, 0.9),
        backend,
        palette.muted,
    );
}

/// The id of a section header's disclosure-triangle slot.
fn disclosure_id() -> IdSalt {
    IdSalt::new("sessions_disclosure")
}

/// The id of a scheduled run's session row's clock slot.
fn schedule_id() -> IdSalt {
    IdSalt::new("sessions_schedule")
}

/// The mark a session row draws before its title when a schedule started the
/// session: a clock, so a scheduled run is told apart from a session the user
/// made. `None` for a session the user started.
///
/// The bundled icon font has no clock glyph
/// ([`crate::icons::Icon::ALL`] is the subset it carries), so the mark is
/// painted ([`PaintedIcon::Schedule`]) rather than drawn as a character.
///
/// # Arguments
///
/// * `scheduled` - whether a schedule started the session
///   ([`SidebarRow::Session`]'s flag, from the storage's session kind).
///
/// # Returns
///
/// The icon to paint, or `None`.
#[must_use]
pub fn session_clock(scheduled: bool) -> Option<PaintedIcon> {
    scheduled.then_some(PaintedIcon::Schedule)
}

/// The colour of the section header keyed `key`: the Pinned section stands
/// out, project sections are muted.
fn header_colour(key: &str, palette: &Palette) -> Color32 {
    if key == PINNED_KEY {
        palette.warning
    } else {
        palette.muted
    }
}

/// Paint a solid disclosure triangle in `slot`: pointing right while the
/// section is `collapsed`, down while it is open.
fn paint_disclosure(ui: &egui::Ui, slot: Rect, collapsed: bool, colour: Color32) {
    let r = Rect::from_center_size(slot.center(), slot.size() * 0.4);
    let points = if collapsed {
        vec![r.left_top(), r.right_center(), r.left_bottom()]
    } else {
        vec![r.left_top(), r.right_top(), r.center_bottom()]
    };
    ui.painter().add(egui::Shape::convex_polygon(
        points,
        colour,
        egui::Stroke::NONE,
    ));
}

/// An action row: `icon`, `label`, then `shortcut` pushed to the right edge,
/// as a menu item draws its accelerator.
fn action_row(
    ui: &egui::Ui,
    icon: Icon,
    label: String,
    shortcut: &str,
    colour: egui::Color32,
    palette: &Palette,
) -> Atoms<'static> {
    let size = egui::TextStyle::Button.resolve(ui.style()).size;
    (
        icon_label(ui.ctx(), icon, size, colour),
        RichText::new(label).color(colour),
        Atom::grow(),
        RichText::new(shortcut.to_string()).color(palette.muted),
    )
        .into_atoms()
}

/// The content of one row.
///
/// # Arguments
///
/// * `ui` - the sidebar's ui.
/// * `app` - the App the row describes.
/// * `row` - what the row is.
/// * `palette` - the colours.
/// * `count_width` - how wide the request-count column is
///   ([`count_column`]), so a session row's columns line up with every other
///   one.
fn row_text(
    ui: &egui::Ui,
    app: &App,
    row: &SidebarRow,
    palette: &Palette,
    count_width: f32,
) -> Atoms<'static> {
    let font = egui::TextStyle::Button.resolve(ui.style());
    // Titles, names and descriptions are user text: draw what the font
    // cannot as ASCII stand-ins.
    let shown = |text: &str| drawable(ui.ctx(), &font, text);
    match row {
        SidebarRow::NewSession => action_row(
            ui,
            Icon::Add,
            "New session".to_string(),
            "Ctrl+N",
            palette.text,
            palette,
        ),
        SidebarRow::Spacer => RichText::new(" ").into_atoms(),
        SidebarRow::Search => {
            let state = &app.sidebar;
            if state.filter_editing || !state.filter.is_empty() {
                // The caret marker sits where typing lands, not always at the
                // end: the filter's own caret is moved by `Left`/`Right`/`Home`/
                // `End` and `Delete` edits under it.
                let shown_filter = if state.filter_editing {
                    let at = state.filter_caret.index().min(state.filter.chars().count());
                    let mut marked: String = state.filter.chars().take(at).collect();
                    marked.push('_');
                    marked.extend(state.filter.chars().skip(at));
                    marked
                } else {
                    state.filter.clone()
                };
                let filter = shown(&shown_filter);
                action_row(ui, Icon::Search, filter, "", palette.text, palette)
            } else {
                action_row(
                    ui,
                    Icon::Search,
                    "Search".to_string(),
                    "/",
                    palette.muted,
                    palette,
                )
            }
        }
        SidebarRow::Header {
            key,
            label,
            count,
            collapsed,
            remote,
            description,
        } => {
            // The disclosure triangle is painted into the leading slot
            // (`paint_disclosure`), not drawn as a character.
            let mut text = shown(label);
            if let Some(description) = description {
                text.push_str(&format!(" ({})", shown(description)));
            }
            if *collapsed && *count > 0 {
                text.push_str(&format!(" {count}"));
            }
            if let Some(kind) = remote {
                text.push_str(&format!(" [{kind}]"));
            }
            // A heading is a fifth larger than the titles it heads, so a
            // project's name no longer reads as smaller than its own
            // sessions (egui's `TextStyle::Small`, at 9 pt, sat below both
            // this window's smallest caption and the 13 pt session titles).
            let size = heading_size(font.size);
            (
                RichText::new(text)
                    .size(size)
                    .color(header_colour(key, palette)),
                Atom::custom(disclosure_id(), egui::Vec2::splat(size)),
            )
                .into_atoms()
        }
        SidebarRow::Session {
            id,
            title,
            scheduled,
            ..
        } => session_atoms(ui, app, id, &shown(title), *scheduled, palette, count_width),
        SidebarRow::SubAgent {
            agent,
            task,
            depth,
            suspended,
            ..
        } => subagent_atoms(ui, &shown(agent), &shown(task), *depth, *suspended, palette),
        SidebarRow::FinishedSubAgent {
            agent,
            task,
            status,
            depth,
            ..
        } => finished_atoms(ui, &shown(agent), &shown(task), status, *depth, palette),
        SidebarRow::ShellTask {
            command,
            status,
            depth,
            ..
        } => shell_atoms(ui, &shown(&shell_label(command)), status, *depth, palette),
        SidebarRow::TeamLeader {
            team_name,
            task,
            state,
            suspended,
            ..
        } => leader_atoms(
            ui,
            &shown(&leader_label(team_name)),
            &shown(task),
            *state,
            *suspended,
            palette,
        ),
        SidebarRow::Teammate {
            name,
            status,
            session_id,
            task,
            ..
        } => teammate_atoms(
            ui,
            &shown(name),
            &shown(task),
            *status,
            session_id.is_some(),
            palette,
        ),
    }
}

/// The rotation of a row's activity indicator at time `time` (seconds):
/// one full turn a second while `active`, none otherwise.
#[must_use]
pub fn activity_angle(time: f64, active: bool) -> f32 {
    if active {
        (time.rem_euclid(1.0) * std::f64::consts::TAU) as f32
    } else {
        0.0
    }
}

/// How often a frame is asked for while an active indicator is on screen
/// (about 30 frames a second).
const ACTIVITY_FRAME: std::time::Duration = std::time::Duration::from_millis(33);

/// How often a frame is asked for while the pointer rests on an agent row,
/// so the elapsed time in its tooltip keeps up.
const TOOLTIP_TICK: std::time::Duration = std::time::Duration::from_secs(1);

/// The id of an agent row's activity indicator slot.
fn activity_id() -> IdSalt {
    IdSalt::new("sessions_activity")
}

/// The id of an agent row's awaiting-user mark slot, the place beside the
/// activity indicator where a session waiting on the user shows `!`.
fn awaiting_id() -> IdSalt {
    IdSalt::new("sessions_awaiting")
}

/// The character of the awaiting-user mark.
const AWAITING_MARK: &str = "!";

/// The accessible name of the awaiting-user mark, and its hover text.
pub const AWAITING_LABEL: &str = "Waiting for your input";

/// The colour of the awaiting-user mark: the theme's bright warning yellow,
/// which every theme tunes to stay legible on its own background (pure yellow
/// on white would not be).
fn awaiting_colour(palette: &Palette) -> Color32 {
    palette.warning
}

/// Paint the awaiting-user mark in `slot`: a bold `!` in
/// [`awaiting_colour`], centred in its slot beside the activity indicator. It
/// is labelled for assistive technology and takes no clicks.
fn paint_awaiting(ui: &egui::Ui, id: Id, slot: Rect, palette: &Palette) {
    let response = ui.interact(slot, id, egui::Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Image, true, AWAITING_LABEL));
    if ui.is_rect_visible(slot) {
        let font = crate::material::label_font(ui.ctx(), slot.height() * 0.95);
        ui.painter().text(
            slot.center(),
            egui::Align2::CENTER_CENTER,
            AWAITING_MARK,
            font,
            awaiting_colour(palette),
        );
    }
}

/// The id of an agent row's run/pause toggle slot.
fn toggle_id() -> IdSalt {
    IdSalt::new("sessions_toggle")
}

/// The id of an agent row's Delete slot.
fn delete_id() -> IdSalt {
    IdSalt::new("sessions_delete")
}

/// How much larger an agent row's activity indicator is drawn than the
/// row's trailing icons, so the row's start reads at a glance.
const ACTIVITY_SCALE: f32 = 1.2;

/// `text` as the one atom of its row that shortens when the row does not
/// fit, truncating with an ellipsis.
///
/// egui's atom layout shrinks exactly one atom and, left to itself, picks the
/// *first* text atom. On an agent row the first text atom is the icon glyph,
/// so a long task or command would keep its full width and push the toggle
/// and trash slots past the panel's right edge. Naming the variable-length
/// text here keeps the icon at its glyph width and the trailing controls on
/// the row.
fn truncating(text: RichText) -> Atom<'static> {
    let mut atom = Atom::from(text);
    atom.shrink = true;
    atom
}

/// Reserve an agent row's slots: the activity indicator at the very start of
/// the row (pushed left, before its indent and text), the awaiting-user mark
/// immediately to its right, then the run/pause toggle and the trash can at
/// its right edge, painted (and the last two made clickable) by
/// [`row_controls`]. The slots are fixed, so the row text never shifts, and
/// the mark's slot is always reserved (it is only painted while it applies).
fn push_controls(atoms: &mut Atoms<'static>, size: f32) {
    let indicator = size * ACTIVITY_SCALE;
    // Pushed awaiting first, then the indicator: each `push_left` goes to the
    // very start, so the indicator ends up first and the mark beside it.
    atoms.push_left(Atom::custom(awaiting_id(), egui::Vec2::splat(size)));
    atoms.push_left(Atom::custom(activity_id(), egui::Vec2::splat(indicator)));
    atoms.push_right(Atom::custom(toggle_id(), egui::Vec2::splat(size)));
    atoms.push_right(Atom::custom(delete_id(), egui::Vec2::splat(size)));
}

/// The painted icon of a run/pause toggle: two bars while the agent runs
/// (it pauses it), a play arrow otherwise.
#[must_use]
pub fn toggle_icon(toggle: Toggle) -> PaintedIcon {
    match toggle.verb {
        AgentVerb::Pause => PaintedIcon::Pause,
        AgentVerb::Run | AgentVerb::Delete => PaintedIcon::Play,
    }
}

/// The accessible name of a run/pause toggle.
fn toggle_label(toggle: Toggle) -> &'static str {
    match (toggle.verb, toggle.enabled) {
        (_, false) => "Run (not available)",
        (AgentVerb::Pause, true) => "Pause",
        (AgentVerb::Run | AgentVerb::Delete, true) => "Run",
    }
}

/// The activity indicator state of `row`: turning while its agent works,
/// greyed on a row that cannot work again (a finished sub-agent, a teammate
/// that has not started), still otherwise.
fn row_activity(app: &App, row: &SidebarRow) -> Activity {
    let inert = matches!(
        row,
        SidebarRow::FinishedSubAgent { .. }
            | SidebarRow::Teammate {
                session_id: None,
                ..
            }
    );
    if inert {
        Activity::Inert
    } else if is_active(app, row) {
        Activity::Active
    } else {
        Activity::Idle
    }
}

/// Draw the activity indicator and the two controls of agent row `row`
/// into the slots its atoms reserved, and say which control was clicked.
/// The indicator sits at the start of the row, before its text; the two
/// controls at its right edge. `animating` is set when an active indicator
/// was drawn on screen, so the caller asks for the next frame.
fn row_controls(
    ui: &egui::Ui,
    app: &App,
    response: &egui::WidgetAtomResponse,
    row: &SidebarRow,
    index: usize,
    palette: &Palette,
    animating: &mut bool,
) -> Option<(AgentTarget, RowRequest)> {
    let target = target_of(row)?;
    let toggle = toggle_of(app, &target);
    let mut asked = None;
    if let Some(slot) = response.rect(activity_id()) {
        let activity = row_activity(app, row);
        let active = activity == Activity::Active;
        let angle = activity_angle(ui.input(|i| i.time), active);
        let id = ui.scope_id().with(("sessions_activity", index));
        activity_indicator(ui, id, slot, palette, activity, angle);
        if active && ui.is_rect_visible(slot) {
            *animating = true;
        }
    }
    // Beside the indicator: a bright yellow `!` while the session waits on
    // the user, so a session blocked on a prompt or a question is told apart
    // from one that is merely idle.
    if awaits_user(app, row) {
        if let Some(slot) = response.rect(awaiting_id()) {
            let id = ui.scope_id().with(("sessions_awaiting", index));
            paint_awaiting(ui, id, slot, palette);
        }
    }
    if let Some(slot) = response.rect(toggle_id()) {
        let id = ui.scope_id().with(("sessions_toggle", index));
        let clicked = painted_icon_button(
            ui,
            id,
            slot,
            palette,
            toggle_icon(toggle),
            toggle_label(toggle),
            toggle.enabled,
        )
        .clicked();
        if clicked {
            asked = Some((target.clone(), RowRequest::Toggle));
        }
    }
    if let Some(slot) = response.rect(delete_id()) {
        let id = ui.scope_id().with(("sessions_delete", index));
        let label = confirm_label(AgentVerb::Delete, &target);
        if painted_icon_button(ui, id, slot, palette, PaintedIcon::Trash, label, true).clicked() {
            asked = Some((target, RowRequest::Delete));
        }
    }
    asked
}

/// The colour of an agent row whose work has ended (a crashed or finished
/// team leader, teammate, sub-agent or shell task).
///
/// The row is still information the reader opens and reads, not a disabled
/// control, so it takes the muted text colour, which [`ended_ink`] dims, rather than
/// the Material disabled opacity, which leaves about 2.3:1 on the light theme. Its hint
/// (`(done)`, `(stopped)`) says what the colour alone would not.
const fn ended_colour(palette: &Palette) -> Color32 {
    palette.muted
}

/// `palette` with the colours a row is inked in lifted until they read on the
/// `secondary_container` pill of a highlighted or hovered row.
///
/// The state colours are only checked against the window's background: on the
/// pill the light theme's success green reaches 3.3:1, under the 4.5:1 the
/// small request count needs. A colour that already reads is left unchanged
/// ([`readable_text`]).
///
/// # Arguments
///
/// * `palette` - the theme's colours.
///
/// # Returns
///
/// The palette to draw a row on the pill with.
#[must_use]
pub fn row_ink(palette: &Palette) -> Palette {
    let pill = rgb(palette.m3.secondary_container);
    let lift = |colour| readable_text(pill, colour);
    let mut ink = *palette;
    ink.muted = lift(palette.muted);
    ink.accent = lift(palette.accent);
    ink.success = lift(palette.success);
    ink.warning = lift(palette.warning);
    ink.error = lift(palette.error);
    ink.info = lift(palette.info);
    ink.m3.tertiary = to_rgb(lift(rgb(palette.m3.tertiary)));
    ink
}

/// `palette` with the text and the icons of a row whose work has ended dimmed, as far as
/// they can still be read on `behind`.
fn ended_ink(palette: &Palette, behind: Color32) -> Palette {
    let mut ink = *palette;
    ink.muted = dimmed_text(behind, palette.muted);
    let icons = rgb(palette.m3.on_surface_variant);
    ink.m3.on_surface_variant = to_rgb(dimmed_text(behind, icons));
    ink
}

/// Whether the work of the agent or the shell task in `row` has ended.
fn has_ended(row: &SidebarRow) -> bool {
    match row {
        SidebarRow::FinishedSubAgent { .. } => true,
        SidebarRow::TeamLeader { state, .. } => *state != LeaderState::Running,
        SidebarRow::Teammate { status, .. } => status.is_terminal(),
        SidebarRow::ShellTask { status, .. } => status != "running",
        SidebarRow::Session { .. }
        | SidebarRow::SubAgent { .. }
        | SidebarRow::NewSession
        | SidebarRow::Spacer
        | SidebarRow::Search
        | SidebarRow::Header { .. } => false,
    }
}

/// The dim hint after a team leader's label: none while it runs.
fn leader_hint(state: LeaderState) -> &'static str {
    match state {
        LeaderState::Running => "",
        LeaderState::Crashed => "(stopped)",
        LeaderState::Done => "(done)",
    }
}

/// A team-leader row, indented under the session that spawned it: the
/// disclosure triangle (painted into its slot), the agent icon and
/// `team-leader: <team>`; greyed with a hint once the leader is not
/// running.
fn leader_atoms(
    ui: &egui::Ui,
    label: &str,
    task: &str,
    state: LeaderState,
    suspended: bool,
    palette: &Palette,
) -> Atoms<'static> {
    let size = egui::TextStyle::Button.resolve(ui.style()).size;
    let colour = match (state, suspended) {
        (LeaderState::Running, false) => palette.text,
        (LeaderState::Running, true) => palette.muted,
        (LeaderState::Crashed | LeaderState::Done, _) => ended_colour(palette),
    };
    let mut head = Atom::from(RichText::new(label.to_string()).color(colour));
    let has_task = !task.is_empty();
    if !has_task {
        head.shrink = true;
    }
    let mut atoms = (
        Atom::custom(row_indent_id(), vec2(SESSION_INDENT, size)),
        Atom::custom(disclosure_id(), egui::Vec2::splat(size)),
        icon_label(ui.ctx(), Icon::Agent, size, colour),
        head,
    )
        .into_atoms();
    let hint = if suspended {
        "(paused)"
    } else {
        leader_hint(state)
    };
    if !hint.is_empty() {
        atoms.push_right(RichText::new(hint).color(colour));
    }
    if has_task {
        atoms.push_right(truncating(
            RichText::new(format!(" {task}")).color(palette.muted),
        ));
    }
    atoms.push_right(Atom::grow());
    push_controls(&mut atoms, size);
    atoms
}

/// A teammate row, indented under its leader like a sub-agent row: the
/// agent icon, the teammate's name and the first line of its work, dimmed.
/// A plan awaiting approval shows `(plan)` after the name.
fn teammate_atoms(
    ui: &egui::Ui,
    name: &str,
    task: &str,
    status: MemberStatus,
    started: bool,
    palette: &Palette,
) -> Atoms<'static> {
    let size = egui::TextStyle::Button.resolve(ui.style()).size;
    // A teammate with no session yet (a swarm subtask waiting on its
    // dependencies) is a dimmed placeholder, as is one that has ended.
    let colour = if !started || status.is_terminal() {
        ended_colour(palette)
    } else if status == MemberStatus::Suspended {
        palette.muted
    } else {
        palette.text
    };
    let mut head = Atom::from(RichText::new(name.to_string()).color(colour));
    let has_task = !task.is_empty();
    if !has_task {
        head.shrink = true;
    }
    let mut atoms = (
        Atom::custom(
            row_indent_id(),
            vec2(size.mul_add(2.0, SESSION_INDENT), size),
        ),
        icon_label(ui.ctx(), Icon::Agent, size, colour),
        head,
    )
        .into_atoms();
    if let Some(hint) = teammate_hint(status) {
        atoms.push_right(RichText::new(hint).color(colour));
    }
    if has_task {
        atoms.push_right(truncating(
            RichText::new(format!(" {task}")).color(palette.muted),
        ));
    }
    atoms.push_right(Atom::grow());
    push_controls(&mut atoms, size);
    atoms
}

/// The hint after a teammate's name: what is notable about its state.
#[must_use]
pub fn teammate_hint(status: MemberStatus) -> Option<&'static str> {
    match status {
        MemberStatus::PlanPending => Some("(plan)"),
        MemberStatus::Suspended => Some("(paused)"),
        MemberStatus::Blocked => Some("(blocked)"),
        MemberStatus::Failed => Some("(failed)"),
        MemberStatus::Stopped => Some("(done)"),
        MemberStatus::Spawning
        | MemberStatus::Working
        | MemberStatus::Idle
        | MemberStatus::ShuttingDown => None,
    }
}

/// A finished sub-agent row: greyed like a finished leader, with its
/// `(done)` / `(failed)` / `(cancelled)` hint and its task's first line.
fn finished_atoms(
    ui: &egui::Ui,
    agent: &str,
    task: &str,
    status: &codemason_agent::task::TaskStatus,
    depth: usize,
    palette: &Palette,
) -> Atoms<'static> {
    let size = egui::TextStyle::Button.resolve(ui.style()).size;
    let colour = ended_colour(palette);
    let mut atoms = (
        Atom::custom(
            row_indent_id(),
            vec2(size.mul_add(depth as f32, SESSION_INDENT), size),
        ),
        icon_label(ui.ctx(), Icon::Agent, size, colour),
        RichText::new(format!("{agent} {}", finished_hint(status))).color(colour),
        truncating(RichText::new(format!(" {task}")).color(colour)),
    )
        .into_atoms();
    atoms.push_right(Atom::grow());
    push_controls(&mut atoms, size);
    atoms
}

/// A background shell task row: the terminal icon (never the agent icon)
/// and `shell: <command>`, greyed once the task has finished.
fn shell_atoms(
    ui: &egui::Ui,
    label: &str,
    status: &str,
    depth: usize,
    palette: &Palette,
) -> Atoms<'static> {
    let size = egui::TextStyle::Button.resolve(ui.style()).size;
    let colour = if status == "running" {
        palette.text
    } else {
        ended_colour(palette)
    };
    let mut atoms = (
        Atom::custom(
            row_indent_id(),
            vec2(size.mul_add(depth as f32, SESSION_INDENT), size),
        ),
        icon_label(ui.ctx(), Icon::Command, size, colour),
        truncating(RichText::new(label.to_string()).color(colour)),
    )
        .into_atoms();
    if status != "running" {
        atoms.push_right(RichText::new(format!(" ({status})")).color(colour));
    }
    atoms.push_right(Atom::grow());
    push_controls(&mut atoms, size);
    atoms
}

/// A running sub-agent row, indented under the session that spawned it:
/// the agent icon and name, then the task's first line, dimmed.
fn subagent_atoms(
    ui: &egui::Ui,
    agent: &str,
    task: &str,
    depth: usize,
    suspended: bool,
    palette: &Palette,
) -> Atoms<'static> {
    let size = egui::TextStyle::Button.resolve(ui.style()).size;
    let colour = if suspended {
        palette.muted
    } else {
        palette.text
    };
    let state = if suspended { " (paused)" } else { "" };
    let mut atoms = (
        Atom::custom(
            row_indent_id(),
            vec2(size.mul_add(depth as f32, SESSION_INDENT), size),
        ),
        icon_label(ui.ctx(), Icon::Agent, size, colour),
        RichText::new(format!("{agent}{state}")).color(colour),
        truncating(RichText::new(format!(" {task}")).color(palette.muted)),
    )
        .into_atoms();
    atoms.push_right(Atom::grow());
    push_controls(&mut atoms, size);
    atoms
}

/// How far session rows sit in from their project heading, in points, so
/// sessions and projects are told apart at a glance.
const SESSION_INDENT: f32 = 20.0;

/// Id of the blank slot that indents a session or sub-agent row.
fn row_indent_id() -> IdSalt {
    IdSalt::new("sessions_row_indent")
}

/// The smallest request-count column a session row keeps, as the count it is
/// measured with: two digits, so a list of single-digit counts keeps the column
/// it has always had instead of jittering with every refresh.
const COUNT_COLUMN_FLOOR: usize = 88;

/// The count a session row's column is sized to hold.
///
/// The column is as wide as the widest count the pane's session rows show, so
/// every row's columns line up and the widest number is never squeezed by a
/// neighbour's slot (E-12).
///
/// # Arguments
///
/// * `widest` - the largest request count any session row in the list shows.
///
/// # Returns
///
/// The number to measure the column with, e.g. `1234`.
#[must_use]
pub fn count_column_text(widest: usize) -> String {
    widest.max(COUNT_COLUMN_FLOOR).to_string()
}

/// The width of a session row's request-count column, in points.
///
/// # Arguments
///
/// * `ui` - the ui whose fonts measure the count.
/// * `app` - the App whose cached request totals are read.
/// * `rows` - the rows the pane is drawing.
/// * `palette` - the palette that gives the count its colour.
///
/// # Returns
///
/// The width of [`count_column_text`] for the widest count in `rows`.
fn count_column(ui: &egui::Ui, app: &App, rows: &[SidebarRow], palette: &Palette) -> f32 {
    let widest = rows
        .iter()
        .filter_map(|row| match row {
            SidebarRow::Session { id, .. } => Some(request_badge(app, id).count),
            _ => None,
        })
        .max()
        .unwrap_or(0);
    let small = egui::TextStyle::Small.resolve(ui.style());
    ui.painter()
        .layout_no_wrap(count_column_text(widest), small, palette.text)
        .size()
        .x
}

/// A session row: its leading clock when a schedule started it, its indent,
/// its title (and attention dot), then the fixed-width pull-request and
/// backend columns, painted by [`paint_session_badges`].
///
/// # Arguments
///
/// * `ui` - the sidebar's ui.
/// * `app` - the App the row describes.
/// * `id` - the session's id.
/// * `title` - its title, already made drawable.
/// * `scheduled` - whether a schedule started the session, so its row draws the
///   clock ([`session_clock`]).
/// * `palette` - the colours.
/// * `count_width` - how wide the request-count column is
///   ([`count_column`]).
fn session_atoms(
    ui: &egui::Ui,
    app: &App,
    id: &str,
    title: &str,
    scheduled: bool,
    palette: &Palette,
    count_width: f32,
) -> Atoms<'static> {
    let size = egui::TextStyle::Button.resolve(ui.style()).size;
    let attention = attention_of(app, id);
    let open = app.session.session_id.as_deref() == Some(id);
    let mut text = RichText::new(title.to_string()).color(palette.text);
    if open || matches!(attention, Attention::Unread | Attention::Waiting) {
        text = text.strong();
    }
    let mut atoms = text.into_atoms();
    // A `push_left` goes to the very start of the row, so the clock is pushed
    // first and the indent second: the clock sits between them, at the same
    // place on every session row, and the painted slot is only reserved for a
    // session a schedule started.
    if session_clock(scheduled).is_some() {
        atoms.push_left(Atom::custom(schedule_id(), egui::Vec2::splat(size)));
    }
    atoms.push_left(Atom::custom(row_indent_id(), vec2(SESSION_INDENT, size)));
    if attention_colour(attention, palette).is_some() {
        atoms.push_right(Atom::custom(attention_id(), vec2(size * 0.7, size)));
    }
    atoms.push_right(Atom::grow());
    atoms.push_right(Atom::custom(pr_id(), vec2(size + 2.0 + count_width, size)));
    atoms.push_right(Atom::custom(backend_id(), vec2(size, size)));
    push_controls(&mut atoms, size);
    atoms
}

/// The forge's state word for a request it has merged.
pub const MERGED_STATE: &str = "merged";

/// A request's state as the colour family of its badge and leading container:
/// `Open` in the primary one, `Merged` in the tertiary one the forges show
/// merges in, `Closed` in the error one, and any other state in the neutral
/// one.
///
/// A merged request's tone is [`BadgeTone::TertiarySolid`] rather than
/// [`BadgeTone::Tertiary`], because its colour is the one the session row's
/// icon is stroked in (`merged_colour` reads it from here): the icon and the
/// card's badge must be the same Material role, and a container role is a
/// shade of the role, not the role.
///
/// # Arguments
///
/// * `state` - the forge's state word, e.g. `open`.
///
/// # Returns
///
/// The badge's tone.
#[must_use]
pub fn state_tone(state: &str) -> BadgeTone {
    match state {
        "open" => BadgeTone::Primary,
        MERGED_STATE => BadgeTone::TertiarySolid,
        "closed" => BadgeTone::Error,
        _ => BadgeTone::Neutral,
    }
}

/// A request's state as a word: `Open`, `Merged`, `Closed`, or whatever the
/// forge named with its first letter capitalised.
pub(crate) fn state_word(state: &str) -> String {
    let mut chars = state.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// `#12` on GitHub, `!12` on GitLab.
fn request_number(request: &SessionRequest) -> String {
    let sigil = codemason_agent::project::RemoteKind::parse(&request.forge)
        .map_or('#', |kind| kind.noun().sigil);
    format!("{sigil}{}", request.number)
}

/// Paint a pull-request glyph in the square `rect`: a branch on the left
/// (two rings joined by a line) and, on the right, a ring whose line rises
/// and turns back toward the branch, ending in an arrowhead.
fn paint_pr_glyph(painter: &egui::Painter, rect: Rect, colour: Color32) {
    let s = rect.width();
    let stroke = Stroke::new((s * 0.085).max(1.0), colour);
    let ring = s * 0.1;
    let left = s.mul_add(0.22, rect.left());
    let right = s.mul_add(-0.22, rect.right());
    let top = s.mul_add(0.18, rect.top());
    let bottom = s.mul_add(-0.18, rect.bottom());
    painter.circle_stroke(egui::pos2(left, top), ring, stroke);
    painter.circle_stroke(egui::pos2(left, bottom), ring, stroke);
    painter.circle_stroke(egui::pos2(right, bottom), ring, stroke);
    painter.line_segment(
        [
            egui::pos2(left, top + ring),
            egui::pos2(left, bottom - ring),
        ],
        stroke,
    );
    // The right line rises to the top and turns back to the gap between
    // the columns, where its arrowhead points at the branch.
    let tip = egui::pos2(f32::midpoint(left, right), top);
    painter.add(egui::Shape::line(
        vec![
            egui::pos2(right, bottom - ring),
            egui::pos2(right, top),
            tip,
        ],
        stroke,
    ));
    let barb = s * 0.13;
    painter.line_segment([tip, tip + Vec2::new(barb, -barb)], stroke);
    painter.line_segment([tip, tip + Vec2::new(barb, barb)], stroke);
}

/// Where a row's card is anchored: the point the pointer meets `row`.
///
/// egui's [`egui::Response::on_hover_text`] anchors a tooltip to its widget's
/// bottom-left corner. A session row fills the pane's width, so that corner
/// is the pane's left edge, and the tooltip opened there instead of under the
/// pointer that asked for it. The anchor here is the pointer itself, so the
/// card starts where the row was entered.
///
/// # Arguments
///
/// * `ui` - for this frame's pointer.
/// * `row` - the row the card describes.
///
/// # Returns
///
/// The anchor, clamped onto `row`, or `None` when there is no pointer to
/// anchor to.
fn row_anchor(ui: &egui::Ui, row: Rect) -> Option<Pos2> {
    ui.ctx().pointer_hover_pos().map(|p| {
        pos2(
            p.x.clamp(row.left(), row.right()),
            p.y.clamp(row.top(), row.bottom()),
        )
    })
}

/// Id of the session card's area.
fn card_id() -> Id {
    Id::unique("codemason_sessions_card")
}

/// Width of the request list at the card's foot, in points.
const REQUEST_LIST_WIDTH: f32 = 340.0;

/// How many requests the card shows before its list scrolls. Five covers what
/// a session is expected to list, so a handful of requests is shown whole.
const VISIBLE_REQUESTS: f32 = 5.0;

/// Height of one request row in the card, in points: its title over its badges,
/// with the Material list item's own vertical room, and the room for the state,
/// the repository and number and either reason it cannot land.
#[doc(hidden)]
pub const REQUEST_ENTRY_HEIGHT: f32 = 64.0;

/// Room above and below the divider that separates a card's facts from its
/// requests, in points.
const CARD_SECTION_GAP: f32 = 8.0;

/// The session card that is open between frames.
#[derive(Debug, Clone)]
struct OpenCard {
    /// The session whose row it describes.
    session_id: String,
    /// The point on the row the card's top-left corner is pinned to: where the
    /// pointer was when it opened.
    anchor: Pos2,
    /// Whether the card lists requests, so the pointer can reach them: such a
    /// card stays open while the pointer is on it, which is where its list is
    /// scrolled and its rows clicked.
    interactable: bool,
}

/// Which row's card is open, if any, after this frame's pointer: a card stays
/// open while the pointer is on it (a card with requests) or still on its row;
/// resting on a row opens that row's card (at once while another card is open,
/// otherwise after the tooltip delay), its top-left corner at the point the
/// pointer meets the row.
///
/// # Arguments
///
/// * `ui` - for this frame's pointer.
/// * `hovered` - the session row under the pointer and its rectangle.
/// * `open` - the card that was open last frame.
/// * `card_rect` - where that card was drawn.
///
/// # Returns
///
/// The session and anchor the card should be drawn at, or `None` for no card.
fn card_target(
    ui: &egui::Ui,
    hovered: Option<(String, Rect)>,
    open: Option<&OpenCard>,
    card_rect: Option<Rect>,
) -> Option<(String, Pos2)> {
    let pointer = ui.ctx().pointer_hover_pos();
    let inside = |rect: Rect| pointer.is_some_and(|p| rect.contains(p));
    if let Some(open) = open {
        // A card the reader can reach keeps open while the pointer is on it,
        // even though the card covers the rows underneath: without this the
        // pointer entering the list would open the next row's card instead.
        if open.interactable && card_rect.is_some_and(|card| inside(card.expand(4.0))) {
            return Some((open.session_id.clone(), open.anchor));
        }
        // Still on its own row: the card keeps the corner the pointer rested
        // on, so it does not slide out from under a click.
        if hovered.as_ref().is_some_and(|h| h.0 == open.session_id) {
            return Some((open.session_id.clone(), open.anchor));
        }
    }
    let (session_id, row) = hovered?;
    if open.is_none() && !rested_for_tooltip(ui.ctx()) {
        return None;
    }
    // The pointer's own point on the row; the row's centre when the pointer is
    // not on it (a keyboard-opened row, say).
    let anchor = pointer.map_or_else(
        || row.center(),
        |p| {
            pos2(
                p.x.clamp(row.left(), row.right()),
                p.y.clamp(row.top(), row.bottom()),
            )
        },
    );
    Some((session_id, anchor))
}

/// What a session row's card says: the agent facts [`tip`] reads for it, then
/// the session's own facts under them.
///
/// The session's own facts (its age, backend, branch and requests) join the
/// agent facts the tip already read, so related facts sit together instead of
/// in two appended lists.
///
/// # Arguments
///
/// * `app` - the App whose sidebar holds the row's facts.
/// * `row` - a row from [`build_rows`]; anything else has no card.
///
/// # Returns
///
/// The session's id and its tip, or `None` when `row` is not a session row.
fn row_card_tip(app: &App, row: &SidebarRow) -> Option<(String, RowTip)> {
    let SidebarRow::Session {
        id,
        updated_at,
        branch,
        requests,
        ..
    } = row
    else {
        return None;
    };
    let mut row_tip = tip(app, row).unwrap_or_else(|| RowTip {
        heading: format!("Session {id}"),
        state: String::new(),
        tone: TipTone::Resting,
        fields: Vec::new(),
        hint: None,
    });
    row_tip.fields.extend(session_fields(
        app,
        id,
        updated_at,
        branch.as_deref(),
        *requests,
    ));
    Some((id.clone(), row_tip))
}

/// One request as the card lists it.
#[derive(Debug, Clone)]
struct RequestEntry {
    /// The request.
    request: SessionRequest,
    /// Its diff size, once read.
    stats: Option<DiffStats>,
    /// What Auto-fix is doing with it: polling it, paused waiting on the user,
    /// or neither.
    autofix: AutofixMode,
    /// Why it cannot land, when anything does: the card names it, so a red row
    /// badge is explained by opening the list.
    problem: RequestProblem,
}

/// The requests a session has had, newest first, as the card lists them.
///
/// # Arguments
///
/// * `app` - the App whose sidebar holds the histories and the watcher's state.
/// * `session_id` - the session whose requests to list.
///
/// # Returns
///
/// One entry per request; empty when the session has had none.
fn request_entries(app: &App, session_id: &str) -> Vec<RequestEntry> {
    let Some(requests) = app.sidebar.request_history.get(session_id) else {
        return Vec::new();
    };
    requests
        .iter()
        .map(|request| {
            let key = (request.host.clone(), request.repo.clone(), request.number);
            RequestEntry {
                stats: app.sidebar.request_stats.get(&key).copied(),
                autofix: if app.sidebar.watched_requests.contains(&key) {
                    AutofixMode::On
                } else if app.sidebar.paused_requests.contains(&key) {
                    AutofixMode::Paused
                } else {
                    AutofixMode::Off
                },
                problem: if request.state == "open" {
                    app.sidebar
                        .request_problems
                        .get(&key)
                        .copied()
                        .unwrap_or_default()
                } else {
                    codemason_storage::RequestProblem::default()
                },
                request: request.clone(),
            }
        })
        .collect()
}

/// Draw a session row's card at `anchor` and open the request clicked in it.
///
/// One card says everything the row is: [`card_surface`] draws its heading, its
/// state and its facts on the rich tooltip's `surface_container`, a
/// [`card_divider`] parts those facts from the requests, and under it this adds
/// one [`request_entry`] per request.
///
/// The card the pointer can reach is the one that lists requests: their rows
/// are clicked and their list is scrolled, so such a card is interactive, which
/// is what keeps it open while the pointer walks onto it.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `app` - the App the clicked request is opened through.
/// * `session_id` - the session the card describes, for its list's scroll
///   state.
/// * `tip` - what the card says about the row.
/// * `requests` - the session's requests, newest first.
/// * `anchor` - where the card's top-left corner goes; the window's edge moves
///   it back into view, so a card opened near an edge still shows.
/// * `palette` - the colours.
///
/// # Returns
///
/// The card's rectangle.
fn draw_row_card(
    ctx: &egui::Context,
    app: &mut App,
    session_id: &str,
    tip: &RowTip,
    requests: &[RequestEntry],
    anchor: Pos2,
    palette: &Palette,
) -> Rect {
    let ink = CardInk::new(palette);
    let mut chosen = None;
    let (rect, ()) = card_surface(
        ctx,
        card_id().with("requests"),
        tip,
        anchor,
        palette,
        !requests.is_empty(),
        |ui| {
            if requests.is_empty() {
                return;
            }
            // A rule across the card separates the row's own facts from the
            // requests they belong to, so the two read as two parts of one card
            // rather than as a fact list that happens to end.
            ui.add_space(CARD_SECTION_GAP);
            card_divider(ui, palette);
            ui.add_space(CARD_SECTION_GAP);
            // The list is wider than the tooltip's text column, so it sets the
            // card's own width from here down: a list narrower than its rows
            // would scroll sideways instead of showing them whole.
            ui.set_max_width(REQUEST_LIST_WIDTH);
            let entry = REQUEST_ENTRY_HEIGHT;
            ui.add_space(2.0);
            // The list's room is its own, not what the card has spare: an area
            // sizes itself from the last frame, so a scroll area given "the
            // height left" would come up a few points short every frame and
            // cut the fifth request.
            let viewport = vec2(REQUEST_LIST_WIDTH, entry * VISIBLE_REQUESTS);
            let list = ui.vertical(|ui| {
                ui.allocate_ui(viewport, |ui| {
                    ScrollArea::vertical()
                        // One scroll state per session, so a long history
                        // scrolled in one card does not reopen another
                        // session's card part-way down its list.
                        .id_salt(("sessions_card_scroll", session_id))
                        .max_height(viewport.y)
                        .show(ui, |ui| {
                            ui.set_width(REQUEST_LIST_WIDTH);
                            ui.spacing_mut().item_spacing.y = 0.0;
                            for request in requests {
                                if request_entry(ui, request, palette, ink).clicked() {
                                    chosen = Some(request.request.web_url.clone());
                                }
                            }
                        });
                });
            });
            // The rows are one labelled list, as the rest of the window's item
            // lists are.
            list.response
                .widget_info(|| WidgetInfo::labeled(Role::List, true, REQUESTS_LABEL));
        },
    );
    if let Some(url) = chosen
        && let Err(e) = app.open_url(&url)
    {
        app.status = e;
    }
    rect
}

/// One request in the card, as a Material list item.
///
/// The row reads, left to right: the request's state as a leading icon in a
/// filled circular container (the glyph coloured by the state, the circle
/// filled with that state's container role, as an avatar list item draws its
/// letter), the request's title as the headline, and under it the state as a
/// small filled [`badge`] beside the repository and number - with one more
/// badge per reason the request cannot land, so a red row badge is explained
/// where it is read. The trailing column holds the diff size in the theme's own
/// added/removed colours and, while Auto-fix is engaged with the request, the
/// Material `autorenew` icon in an `m3` role: `primary` while the watcher polls
/// it, `tertiary` while it is paused waiting on the user (E-14).
///
/// Hovering or pressing the row draws the Material state layer over it, so the
/// row answers the pointer the way every other item in the window does. A
/// click opens the request.
///
/// Its accessible name says everything the row shows - the repository and
/// number, the title, the state, the diff size and what Auto-fix is doing with
/// it - and its description carries the supporting line, because the badges,
/// the diff and the icon are painted rather than read from labels.
///
/// # Arguments
///
/// * `ui` - the card's ui.
/// * `entry` - the request to draw.
/// * `palette` - the colours (for the state container and the diff).
/// * `ink` - the card's text colours.
///
/// # Returns
///
/// The item's response: a click opens the request.
fn request_entry(
    ui: &mut egui::Ui,
    entry: &RequestEntry,
    palette: &Palette,
    ink: CardInk,
) -> egui::Response {
    let RequestEntry {
        request,
        stats,
        autofix,
        problem,
    } = entry;
    let number = request_number(request);
    // A request that cannot land says so beside its state, so the card
    // explains the row's red badge where the state is read.
    let labels = problem.labels();
    let pill = state_word(&request.state);
    let tone = state_tone(&request.state);
    let supporting = if labels.is_empty() {
        format!("{pill}  \u{b7}  {} {number}", request.repo)
    } else {
        format!(
            "{pill}  \u{b7}  {} {number}  \u{b7}  {}",
            request.repo,
            labels.join(", ")
        )
    };
    let diff = stats.map(|s| (s.additions, s.deletions));
    let mut name = format!("{} {number}: {}", request.repo, request.title);
    let mut details = request.state.clone();
    if let Some((added, removed)) = diff {
        details.push_str(&format!(", {added} added, {removed} removed"));
    }
    if !labels.is_empty() {
        details.push_str(&format!(", cannot land: {}", labels.join(", ")));
    }
    if *autofix == AutofixMode::On {
        details.push_str(", watched by Auto-fix");
    } else if *autofix == AutofixMode::Paused {
        details.push_str(&format!(
            ", Auto-fix paused, {}",
            codemason_types::autofix_text::WAITING_FACT
        ));
    }
    name.push_str(&format!(" ({details})"));
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), REQUEST_ENTRY_HEIGHT),
        Sense::click(),
    );
    response.widget_info(|| {
        WidgetInfo::selected(Role::ListItem, ui.is_enabled(), false, &request.title)
    });
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_description(supporting.clone()));
    // The state layer goes under everything; it is painted last, once the
    // trailing column's width is known.
    let background = ui.painter().add(egui::Shape::Noop);
    if ui.is_rect_visible(rect) {
        paint_request_entry(
            ui,
            rect,
            EntryPaint {
                request,
                pill: &pill,
                tone,
                labels: &labels,
                number: &number,
                diff,
                autofix: *autofix,
            },
            palette,
            ink,
        );
    }
    ui.painter().set(
        background,
        egui::Shape::rect_filled(
            rect,
            CornerRadius::same(radius::SM),
            ink.content.gamma_multiply(state_opacity(&response)),
        ),
    );
    // A request reached by `Tab` shows the Material focus ring, as the pane's
    // own cards do, so a keyboard reader can see which request `Enter` opens.
    paint_focus_ring(ui, &response, CornerRadius::same(radius::SM), palette);
    // The row acts from the keyboard, so the pane records it: without that the
    // `Enter` that opens the request would also send the prompt's draft.
    crate::panels::keyboard_owner::register(ui.ctx(), response.id);
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(name));
    response
}

/// What one request row paints, gathered so the painter needs one argument
/// instead of six.
struct EntryPaint<'a> {
    /// The request.
    request: &'a SessionRequest,
    /// Its state as the badge's word, e.g. `Open`.
    pill: &'a str,
    /// The badge's colour family, which the leading container shares.
    tone: BadgeTone,
    /// Why it cannot land, when anything does.
    labels: &'a [&'static str],
    /// Its number with the forge's sigil, e.g. `#12`.
    number: &'a str,
    /// Its diff size, once read.
    diff: Option<(u64, u64)>,
    /// What Auto-fix is doing with it: polling it, paused on it, or nothing.
    autofix: AutofixMode,
}

/// Padding inside a request row, in points.
const ENTRY_PADDING: f32 = 10.0;

/// Diameter of a request row's leading state container, in points.
const ENTRY_GLYPH: f32 = 28.0;

/// Gap between a request row's leading container and its text, in points.
const ENTRY_LEADING_GAP: f32 = 12.0;

/// Gap between a request row's text column and its trailing column, in
/// points.
const ENTRY_TRAILING_GAP: f32 = 12.0;

/// Gap between a request row's headline and its supporting line, in points.
const ENTRY_LINE_GAP: f32 = 5.0;

/// Gap between a request row's badges and the repository beside them, in
/// points.
const ENTRY_BADGE_GAP: f32 = 6.0;

/// Gap a request row's supporting line leaves above every row after the first,
/// in points.
const ENTRY_ROW_GAP: f32 = 4.0;

/// Most rows a request row's supporting line takes: the row of facts (the state
/// badge, the reasons and the repository with its number) and one more for
/// reasons that did not fit beside them. A request has at most two reasons, so
/// the line never needs more, and the title over two rows stays inside
/// [`REQUEST_ENTRY_HEIGHT`].
#[doc(hidden)]
pub const REQUEST_ENTRY_MAX_SUPPORTING_ROWS: usize = 2;

/// One run of a request row's supporting line, where it went.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlacedRun {
    /// The row of the supporting line it sits on, `0` being the row of facts.
    pub row: usize,
    /// Its left edge, in points from the start of the text column.
    pub left: f32,
    /// Its width, in points.
    pub width: f32,
}

/// Size of a request row's Auto-fix icon, in points.
const ENTRY_WATCH_ICON: f32 = 14.0;

/// Gap between the diff size and the Auto-fix icon, in points.
const ENTRY_WATCH_GAP: f32 = 8.0;

/// The colour of the Auto-fix icon a request row draws, or `None` when Auto-fix
/// is not engaged with the request at all.
///
/// The icon answers one question - is Auto-fix doing something with this
/// request? - so a paused binding draws it too: it is waiting on the user, not
/// finished, and leaving the icon off was the one place the card could have
/// said "on, but waiting" and said nothing (E-14). The two states are told
/// apart by the Material role they are painted in instead of by one of them
/// drawing nothing.
///
/// # Arguments
///
/// * `mode` - what Auto-fix is doing with the request.
/// * `palette` - the colours to draw with.
///
/// # Returns
///
/// The `primary` role while the watcher polls it, the `tertiary` role while it
/// is paused, and `None` when Auto-fix is off.
fn autofix_colour(mode: AutofixMode, palette: &Palette) -> Option<Color32> {
    match mode {
        AutofixMode::On => Some(rgb(palette.m3.primary)),
        AutofixMode::Paused => Some(rgb(palette.m3.tertiary)),
        AutofixMode::Off => None,
    }
}

/// A request row's supporting line laid out: the state badge and the
/// repository with its number on the first row, one badge per reason the
/// request cannot land below it.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq)]
pub struct SupportingLine {
    /// The state badge.
    pub pill: PlacedRun,
    /// The repository and number, closing the first row. Its slot is reserved
    /// before the reasons are placed, so a reason never takes the room the
    /// number needs.
    pub place: PlacedRun,
    /// One run per reason it cannot land, in the order they are named: every
    /// reason that fits is placed, none is dropped in favour of another.
    pub labels: Vec<PlacedRun>,
    /// How many reasons the line had no room for, and so left to an ellipsis
    /// after the last one it placed.
    pub elided: usize,
    /// How many rows the line takes.
    pub rows: usize,
}

/// Lay a request row's supporting line out across `avail` points.
///
/// The row reads left to right: the state badge, then one badge per reason the
/// request cannot land, then the repository and number. The number is placed
/// before any reason is: its width is reserved out of the first row, so a
/// reason can never take the room the number needs - and a reason that does not
/// fit beside the badge moves down to the next row rather than being dropped.
///
/// A request has at most two reasons (a failed check and a conflict), and the
/// card's text column holds them beside the number, so a row of the request list
/// stays inside [`REQUEST_ENTRY_HEIGHT`]. The widths are still measured and
/// placed rather than assumed: a reason that will not fit beside the number
/// moves down to the next row, which has the whole line, so a narrower column
/// reflows instead of dropping a reason.
///
/// [`REQUEST_ENTRY_MAX_SUPPORTING_ROWS`] is a guarantee, not an expectation: a
/// reason that would need a third row is not placed at all, and is counted in
/// [`SupportingLine::elided`] for the painter to show as an ellipsis. A row that
/// grew a third one would overlap the next request (E-13).
///
/// # Arguments
///
/// * `avail` - the width the supporting line has, in points.
/// * `pill` - the state badge's width.
/// * `labels` - the widths of the reasons it cannot land, in order.
/// * `place` - the width of the repository and number.
/// * `gap` - the gap between two runs on one row.
///
/// # Returns
///
/// Where each run goes, and how many rows the line takes.
#[doc(hidden)]
#[must_use]
pub fn supporting_line(
    avail: f32,
    pill: f32,
    labels: &[f32],
    place: f32,
    gap: f32,
) -> SupportingLine {
    let avail = avail.max(0.0);
    let gap = gap.max(0.0);
    let pill_run = PlacedRun {
        row: 0,
        left: 0.0,
        width: pill.min(avail),
    };
    let place_width = place.min(avail);
    // The room the first row gives its reasons is what the state badge and the
    // number leave between them: the number's slot is reserved before a reason
    // is placed, so nothing can take it. Every later row has the whole line.
    let first_limit = (avail - place_width - gap).max(0.0);
    let mut placed = Vec::with_capacity(labels.len());
    let mut elided = 0;
    let mut row = 0;
    let mut x = pill_run.width + gap;
    let mut limit = first_limit;
    // Where the first row's content ends, which is where the number starts.
    let mut first_end = pill_run.width;
    for (index, width) in labels.iter().enumerate() {
        let width = width.min(avail);
        if x > 0.0 && x + width > limit {
            // The last row the entry has room for: a reason that does not fit
            // there is left to the ellipsis rather than drawn over the request
            // below.
            if row + 1 >= REQUEST_ENTRY_MAX_SUPPORTING_ROWS {
                elided = labels.len() - index;
                break;
            }
            row += 1;
            x = 0.0;
            limit = avail;
        }
        placed.push(PlacedRun {
            row,
            left: x,
            width,
        });
        x += width + gap;
        if row == 0 {
            first_end = x - gap;
        }
    }
    // The repository and number close the first row. They are never nudged
    // right by a reason that wrapped away from it, and never drawn past the
    // line's right edge.
    let place_run = PlacedRun {
        row: 0,
        left: (first_end + gap).min((avail - place_width).max(0.0)),
        width: place_width,
    };
    SupportingLine {
        pill: pill_run,
        place: place_run,
        labels: placed,
        elided,
        rows: row + 1,
    }
}

/// Paint one request row into `rect`.
///
/// # Arguments
///
/// * `ui` - the card's ui, for its fonts and painter.
/// * `rect` - the row's rectangle.
/// * `entry` - what the row says.
/// * `palette` - the colours.
/// * `ink` - the card's text colours.
fn paint_request_entry(
    ui: &egui::Ui,
    rect: Rect,
    entry: EntryPaint<'_>,
    palette: &Palette,
    ink: CardInk,
) {
    let painter = ui.painter();
    // The leading container: the state's container role filled, its glyph in
    // the matching content role, as an avatar list item draws its letter.
    let (fill, glyph_ink) = badge_colours(palette, entry.tone);
    let circle = Rect::from_min_size(
        pos2(
            rect.left() + ENTRY_PADDING,
            rect.center().y - ENTRY_GLYPH / 2.0,
        ),
        Vec2::splat(ENTRY_GLYPH),
    );
    painter.circle_filled(circle.center(), ENTRY_GLYPH / 2.0, fill);
    paint_pr_glyph(painter, icon_square(circle, 0.58), glyph_ink);

    // The trailing column: the diff size in the theme's own added and removed
    // colours, then the Auto-fix icon while Auto-fix is engaged with the
    // request.
    let small = egui::FontId::proportional(text_size::SMALL);
    let mut trailing_left = rect.right() - ENTRY_PADDING;
    if let Some(colour) = autofix_colour(entry.autofix, palette) {
        let icon = Rect::from_min_size(
            pos2(
                trailing_left - ENTRY_WATCH_ICON,
                rect.center().y - ENTRY_WATCH_ICON / 2.0,
            ),
            Vec2::splat(ENTRY_WATCH_ICON),
        );
        let galley = icon_galley(ui, Icon::Autofix, ENTRY_WATCH_ICON, colour);
        painter.galley(icon.left_top(), galley, colour);
        trailing_left = icon.left() - ENTRY_WATCH_GAP;
    }
    if let Some((added, removed)) = entry.diff {
        let plus = elided_galley(
            ui,
            &format!("+{added}"),
            small.clone(),
            palette.diff_added,
            f32::INFINITY,
        );
        let minus = elided_galley(
            ui,
            &format!("-{removed}"),
            small,
            palette.diff_removed,
            f32::INFINITY,
        );
        let width = plus.size().x + ENTRY_BADGE_GAP + minus.size().x;
        let left = trailing_left - width;
        let y = rect.center().y - plus.size().y / 2.0;
        painter.galley(pos2(left, y), plus.clone(), palette.diff_added);
        painter.galley(
            pos2(left + plus.size().x + ENTRY_BADGE_GAP, y),
            minus.clone(),
            palette.diff_removed,
        );
        trailing_left = left - ENTRY_TRAILING_GAP;
    }

    // The text column: the headline over the supporting line of badges and the
    // repository.
    let text_left = circle.right() + ENTRY_LEADING_GAP;
    let text_right = (trailing_left - ENTRY_TRAILING_GAP).max(text_left);
    let clip = Rect::from_min_max(pos2(text_left, rect.top()), pos2(text_right, rect.bottom()));
    let head = elided_galley(
        ui,
        &entry.request.title,
        egui::FontId::proportional(text_size::BODY),
        ink.content,
        clip.width(),
    );
    let pill_size = badge_size(ui, entry.pill);
    let label_widths: Vec<f32> = entry
        .labels
        .iter()
        .map(|label| badge_size(ui, label).x)
        .collect();
    // The repository and number are measured before the reasons are placed, so a
    // request that cannot land still names its number: the reasons wrap under the
    // row of facts rather than taking the number's room, and none is dropped
    // where the line runs out.
    let place = format!("{} {}", entry.request.repo, entry.number);
    let place_font = egui::FontId::proportional(text_size::SMALL);
    let place_width = elided_galley(ui, &place, place_font.clone(), ink.labels, f32::INFINITY)
        .size()
        .x;
    let line = supporting_line(
        clip.width(),
        pill_size.x,
        &label_widths,
        place_width,
        ENTRY_BADGE_GAP,
    );
    // The row of facts - the state badge, the reasons and the number - then one
    // row per reason that did not fit beside them, so a row that says everything
    // stays inside the entry.
    let line_height = pill_size.y;
    let gap_between_rows = line_height + ENTRY_ROW_GAP;
    let block = ENTRY_ROW_GAP.mul_add(
        line.rows.saturating_sub(1) as f32,
        line_height.mul_add(line.rows as f32, head.size().y + ENTRY_LINE_GAP),
    );
    let top = rect.center().y - block / 2.0;
    painter.galley(pos2(text_left, top), head.clone(), ink.content);
    let facts_top = top + head.size().y + ENTRY_LINE_GAP;
    let run_at = |run: PlacedRun| {
        Rect::from_min_size(
            pos2(
                text_left + run.left,
                gap_between_rows.mul_add(run.row as f32, facts_top),
            ),
            Vec2::new(run.width, line_height),
        )
    };
    for (run, label) in line.labels.iter().zip(entry.labels) {
        paint_badge(ui, palette, BadgeTone::Error, label, run_at(*run));
    }
    // A reason the line had no room for is a cut, not a silence: the ellipsis
    // after the last one placed says the row is showing only some of them.
    if line.elided > 0 {
        let row = line.rows.saturating_sub(1);
        let after = line
            .labels
            .iter()
            .rev()
            .find(|run| run.row == row)
            .map_or(0.0, |run| run.left + run.width + ENTRY_BADGE_GAP);
        painter.text(
            pos2(
                text_left + after,
                gap_between_rows.mul_add(row as f32, facts_top) + line_height / 2.0,
            ),
            egui::Align2::LEFT_CENTER,
            "\u{2026}",
            egui::FontId::proportional(text_size::SMALL),
            ink.labels,
        );
    }
    paint_badge(ui, palette, entry.tone, entry.pill, run_at(line.pill));
    // The repository and number close the row of facts. The number is never cut
    // off: a column too narrow for the whole line elides the repository around
    // it, and only a number wider than the column itself is shortened.
    let place_rect = run_at(line.place);
    let rest = elided_galley(ui, &place, place_font, ink.labels, place_rect.width());
    painter.galley(
        pos2(
            place_rect.left() + (place_rect.width() - rest.size().x).max(0.0) / 2.0,
            place_rect.center().y - rest.size().y / 2.0,
        ),
        rest,
        ink.labels,
    );
}

/// The Sessions pane's dock tab title: the pane name and the session count,
/// e.g. `Sessions (12)`. The panel itself draws no heading.
///
/// While the sidebar is shown, its data is refreshed first if it is dirty,
/// so the count is current even when another tab is in front and the panel
/// body (which also refreshes) is not drawn.
///
/// # Arguments
///
/// * `app` - the App whose sidebar groups are counted.
///
/// # Returns
///
/// The tab title.
pub fn tab_title(app: &mut App) -> String {
    if app.sidebar.visible {
        refresh_if_dirty(app);
    }
    let total: usize = app.sidebar.groups.iter().map(|g| g.sessions.len()).sum();
    format!("{SESSIONS_LABEL} ({total})")
}

impl SessionsView {
    /// Draw the sidebar into `ui` and run the clicks on it.
    ///
    /// # Arguments
    ///
    /// * `ui` - the Sessions pane's body.
    /// * `app` - the App whose sidebar is drawn; clicks change it through
    ///   app-core's sidebar actions.
    /// * `palette` - the colours to draw with.
    pub fn show(&mut self, ui: &mut egui::Ui, app: &mut App, palette: &Palette) {
        session_menu::note_home(ui.ctx());
        refresh_if_dirty(app);
        let rows = build_rows(app);
        // The request-count column is measured once, from the widest count the
        // rows above show, so every row's columns line up and the count of the
        // busiest session is not squeezed by a neighbour's narrower slot.
        let count_width = count_column(ui, app, &rows, palette);
        // Rebuilt rows can put a spacer under the cursor; move off it, as
        // the TUI does.
        app.sidebar.cursor = selectable(
            &rows,
            app.sidebar.cursor.min(rows.len().saturating_sub(1)),
            true,
        );
        // Roomy rows, as a navigation list draws them. A section's blank row
        // is drawn shorter than a session row, so the rows are laid out one
        // by one instead of by `ScrollArea::show_rows`, which assumes they
        // are all the same height.
        let row_height = ui.text_style_height(&egui::TextStyle::Button) + 10.0;
        let spacing = ui.spacing().item_spacing.y;
        let layout = RowLayout::new(&rows, row_height, spacing);
        // app-core pages PageUp/PageDown by the painted height in rows, with
        // the border rows of the terminal's box.
        let visible_rows = (ui.available_height() / row_height).floor().max(1.0);
        app.sidebar.area = Area {
            x: 0,
            y: 0,
            width: 0,
            height: u16::try_from(visible_rows as usize)
                .unwrap_or(u16::MAX)
                .saturating_add(2),
        };
        if app.sidebar.menu.is_none() {
            session_menu::forget_anchor(ui.ctx());
        }
        let cursor = app.sidebar.cursor;
        let focused = app.sidebar.focused;
        let mut scroll = ScrollArea::vertical()
            .id_salt("sessions_rows")
            .auto_shrink([false, false]);
        if focused && self.last_cursor != Some(cursor) {
            scroll = scroll_to_row(scroll, ui, &layout, cursor);
        }
        self.last_cursor = focused.then_some(cursor);
        let mut clicked = None;
        // The leader whose disclosure triangle was clicked.
        let mut toggled_leader = None;
        let mut menu = None;
        // The row control clicked (run/pause or Delete), and its row.
        let mut asked = None;
        // The session row under the pointer: its id, its rect and what its card
        // says.
        let mut hovered_card = None;
        // Whether an active indicator was drawn in a visible row.
        let mut animating = false;
        let output = scroll.show_viewport(ui, |ui, viewport| {
            ui.set_height(layout.content_height());
            let on_pill = row_ink(palette);
            let list = rgb(palette.m3.surface_container_low);
            let pill = rgb(palette.m3.secondary_container);
            let ended = ended_ink(palette, list);
            let ended_on_pill = ended_ink(&on_pill, pill);
            for index in layout.visible(&viewport) {
                let Some(row) = rows.get(index) else {
                    continue;
                };
                let top = ui.max_rect().top() + layout.top(index);
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt(("sessions_row", index))
                        .max_rect(Rect::from_min_size(
                            pos2(ui.max_rect().left(), top),
                            vec2(ui.available_width(), layout.height(index)),
                        ))
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                let ui = &mut child;
                if matches!(row, SidebarRow::Spacer) {
                    // A blank row: it is drawn shorter than a session row and
                    // cannot be clicked.
                    continue;
                }
                let open = matches!(
                    row,
                    SidebarRow::Session { id, .. }
                        | SidebarRow::SubAgent { id, .. }
                        | SidebarRow::FinishedSubAgent { id, .. }
                        | SidebarRow::TeamLeader { session_id: id, .. }
                        | SidebarRow::Teammate {
                            session_id: Some(id),
                            ..
                        }
                        if app.session.session_id.as_deref() == Some(id)
                );
                let highlighted = (focused && index == cursor) || open;
                let (palette_here, on_pill) = if has_ended(row) {
                    (&ended, &ended_on_pill)
                } else {
                    (palette, &on_pill)
                };
                let ink = if highlighted { on_pill } else { palette_here };
                let response = row_button(ui, app, row, highlighted, ink, count_width, row_height);
                // A hovered row gets the same pill, and what is painted over
                // the button from here on can follow it.
                let ink = if response.hovered() { on_pill } else { ink };
                if let Some(card) = describe_row(ui, app, row, &response, ink, palette) {
                    hovered_card = Some(card);
                }
                if let Some(control) =
                    row_controls(ui, app, &response, row, index, ink, &mut animating)
                {
                    asked = Some(control);
                }
                // The elapsed time in an agent row's tooltip ticks while the
                // pointer rests on it.
                if response.hovered() && target_of(row).is_some() {
                    ui.ctx().request_repaint_after(TOOLTIP_TICK);
                }
                let toggled = leader_disclosure(ui, row, &response, ink);
                let on_triangle = toggled.is_some();
                if toggled.is_some() {
                    toggled_leader = toggled;
                }
                // A teammate with no session yet cannot be opened: it ignores
                // clicks until it starts (its menu still offers Delete).
                let unstarted = matches!(
                    row,
                    SidebarRow::Teammate {
                        session_id: None,
                        ..
                    }
                );
                if response.clicked() && !on_triangle && !unstarted {
                    let ctrl = ui.input(|i| i.modifiers.ctrl || i.modifiers.mac_cmd);
                    clicked = Some((index, ctrl));
                }
                if index == cursor {
                    session_menu::note_cursor_row(ui.ctx(), response.rect);
                }
                if response.secondary_clicked() {
                    if let Some(pos) = response.interact_pointer_pos() {
                        session_menu::note_pointer(ui.ctx(), pos);
                    }
                    menu = Some(index);
                }
            }
        });
        let list = ui.interact(
            output.inner_rect,
            ui.scope_id().with("sessions_list"),
            egui::Sense::hover(),
        );
        list.widget_info(|| WidgetInfo::labeled(Role::List, true, SESSIONS_LABEL));
        // Only a turning indicator on screen keeps frames coming.
        if animating {
            ui.ctx().request_repaint_after(ACTIVITY_FRAME);
        }
        self.show_row_card(ui, app, &rows, hovered_card, palette);
        if let Some((index, ctrl)) = clicked {
            click_row(app, index, ctrl);
            ui.ctx().request_repaint();
        }
        if let Some(session_id) = toggled_leader {
            toggle_leader(app, &session_id);
            ui.ctx().request_repaint();
        }
        if let Some(index) = menu {
            open_row_menu(app, index);
            ui.ctx().request_repaint();
        }
        if let Some((target, req)) = asked {
            request(app, target, req);
            ui.ctx().request_repaint();
        }
    }
}

/// Draw one sidebar row's selectable button: the open or cursor row
/// (`highlighted`) sits on the navigation drawer's active indicator.
fn row_button(
    ui: &mut egui::Ui,
    app: &App,
    row: &SidebarRow,
    highlighted: bool,
    palette: &Palette,
    count_width: f32,
    row_height: f32,
) -> egui::WidgetAtomResponse {
    // Left-aligned like every other list: `add_sized` would
    // centre the label in the full-width row.
    // The open or cursor row sits on the navigation drawer's
    // active indicator (a `secondary_container` pill, as
    // `material::sheet::drawer_item` draws it); the others draw
    // the same pill only while hovered.
    let mut button =
        egui::Button::selectable(highlighted, row_text(ui, app, row, palette, count_width))
            .frame_when_inactive(highlighted)
            .corner_radius(row_height / 2.0);
    if highlighted {
        button = button.fill(crate::palette::rgb(palette.m3.secondary_container));
    }
    button
        .min_size(egui::vec2(ui.available_width(), row_height))
        // One line per row: the row heights and the cursor
        // scrolling assume a fixed height per row.
        .truncate()
        .atom_ui(ui)
}

/// Paint what a row's atoms leave room for and give assistive technology
/// what the painted parts say: a header's disclosure, a session row's
/// badges, another agent row's status tooltip. What is painted on the row is
/// drawn in `ink` ([`row_ink`] on a pill); its tooltip keeps `palette`.
///
/// # Returns
///
/// The hovered session row's card: its id, rect and what the card says.
fn describe_row(
    ui: &mut egui::Ui,
    app: &App,
    row: &SidebarRow,
    response: &egui::WidgetAtomResponse,
    ink: &Palette,
    palette: &Palette,
) -> Option<(String, Rect, RowTip)> {
    let mut hovered_card = None;
    if let SidebarRow::Header { key, collapsed, .. } = row {
        if let Some(slot) = response.rect(disclosure_id()) {
            paint_disclosure(ui, slot, *collapsed, header_colour(key, ink));
        }
        // The triangle is only painted: tell assistive
        // technology whether the section is open.
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_expanded(!*collapsed);
        });
    }
    if let Some((id, row_tip)) = row_card_tip(app, row) {
        paint_session_row(ui, app, response, &id, ink);
        // The badges are only painted: give assistive
        // technology what they say.
        let description = row_tip.lines().join(", ");
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_description(description);
        });
        // Every session row opens the same card, whether or not it
        // has requests: one surface says what the row is doing and
        // lists what it has opened. The tip goes with it, so the
        // card costs no second pass over the sidebar.
        if response.hovered() {
            hovered_card = Some((id, response.rect, row_tip));
        }
    }
    // Every other agent row (and a shell task) has the status
    // tooltip of `agent_rows`, which is also its description.
    if !matches!(row, SidebarRow::Session { .. })
        && let Some(tip) = tip(app, row)
    {
        let description = tip.lines().join(", ");
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_description(description);
        });
        if response.hovered()
            && let Some(anchor) = row_anchor(ui, response.rect)
        {
            card_tooltip(ui.ctx(), &tip, anchor, palette);
        }
    }
    hovered_card
}

/// Paint a team leader row's disclosure triangle.
///
/// # Returns
///
/// The leader's session id when the click landed on the triangle (or the
/// indent left of it), which shows or hides its teammates.
fn leader_disclosure(
    ui: &mut egui::Ui,
    row: &SidebarRow,
    response: &egui::WidgetAtomResponse,
    palette: &Palette,
) -> Option<String> {
    if let SidebarRow::TeamLeader {
        session_id,
        state,
        collapsed,
        ..
    } = row
    {
        let colour = match state {
            LeaderState::Running => palette.muted,
            LeaderState::Crashed | LeaderState::Done => ended_colour(palette),
        };
        let slot = response.rect(disclosure_id());
        if let Some(slot) = slot {
            paint_disclosure(ui, slot, *collapsed, colour);
        }
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_expanded(!*collapsed);
        });
        // A click on the triangle (or the indent left of it)
        // shows or hides the teammates; anywhere else on the row
        // opens the leader.
        let on_triangle = response.clicked()
            && slot
                .zip(response.interact_pointer_pos())
                .is_some_and(|(slot, pos)| pos.x <= slot.right() + 2.0);
        if on_triangle {
            return Some(session_id.clone());
        }
    }
    None
}

/// Paint what a session row's atoms leave room for: the selection bar on
/// its left edge, the attention dot and the pull-request and backend
/// columns.
fn paint_session_row(
    ui: &egui::Ui,
    app: &App,
    response: &egui::WidgetAtomResponse,
    id: &str,
    palette: &Palette,
) {
    if app.sidebar.selected.contains(id) {
        let rect = response.rect;
        let bar = Rect::from_min_max(
            rect.left_top() + vec2(0.0, 4.0),
            pos2(rect.left() + 3.0, rect.bottom() - 4.0),
        );
        ui.painter().rect_filled(bar, 1.5, palette.accent);
    }
    if let (Some(slot), Some(colour)) = (
        response.rect(attention_id()),
        attention_colour(attention_of(app, id), palette),
    ) {
        ui.painter()
            .circle_filled(slot.center(), slot.height() * 0.16, colour);
    }
    // A scheduled run's session is marked with a clock before its title. Only
    // such a row reserves the slot ([`session_atoms`]), so an absent one is a
    // session the user started.
    if let Some(slot) = response.rect(schedule_id()) {
        ui.painter().extend(painted_icon_shapes(
            icon_square(slot, 0.85),
            PaintedIcon::Schedule,
            palette.muted,
        ));
    }
    if let (Some(pr_slot), Some(backend_slot)) =
        (response.rect(pr_id()), response.rect(backend_id()))
    {
        paint_session_badges(
            ui,
            pr_slot,
            backend_slot,
            request_badge(app, id),
            backend_of(app, id),
            palette,
        );
    }
}

/// Where each row of the sidebar is drawn, and how tall it is.
///
/// Session rows are all `row_height`, but a section's blank row above its
/// heading is [`SECTION_GAP_SCALE`] of that, so the list cannot use
/// `ScrollArea::show_rows`, which assumes a uniform row height. This table
/// gives each row's top and height, so the rows in view are laid out by
/// position and the content height is exact.
#[derive(Debug)]
struct RowLayout {
    /// The top of each row, relative to the top of the scrolled content.
    tops: Vec<f32>,
    /// The height of each row.
    heights: Vec<f32>,
    /// The gap drawn between two rows.
    spacing: f32,
    /// The content height: every row and the gap under it, without the last
    /// gap (as `ScrollArea::show_rows` lays it out).
    content_height: f32,
}

impl RowLayout {
    /// Lay out `rows`: `row_height` for a session or heading row, and
    /// [`SECTION_GAP_SCALE`] of it for a blank row.
    ///
    /// # Arguments
    ///
    /// * `rows` - the rows to lay out, in order.
    /// * `row_height` - the height of a full row.
    /// * `spacing` - the gap drawn under each row.
    ///
    /// # Returns
    ///
    /// The layout.
    fn new(rows: &[SidebarRow], row_height: f32, spacing: f32) -> Self {
        let gap = section_gap_height(row_height);
        let mut tops = Vec::with_capacity(rows.len());
        let mut heights = Vec::with_capacity(rows.len());
        let mut offset = 0.0;
        for row in rows {
            let height = if matches!(row, SidebarRow::Spacer) {
                gap
            } else {
                row_height
            };
            tops.push(offset);
            heights.push(height);
            offset += height + spacing;
        }
        Self {
            tops,
            heights,
            spacing,
            content_height: (offset - spacing).max(0.0),
        }
    }

    /// The number of rows laid out.
    fn len(&self) -> usize {
        self.heights.len()
    }

    /// The top of row `index`.
    fn top(&self, index: usize) -> f32 {
        self.tops.get(index).copied().unwrap_or(0.0)
    }

    /// The height of row `index`.
    fn height(&self, index: usize) -> f32 {
        self.heights.get(index).copied().unwrap_or(0.0)
    }

    /// The top of the scrolled content.
    ///
    /// # Returns
    ///
    /// Every row and the gap under it, without the last gap.
    fn content_height(&self) -> f32 {
        self.content_height
    }

    /// The rows that intersect `viewport`, which is relative to the top of the
    /// scrolled content.
    ///
    /// # Arguments
    ///
    /// * `viewport` - the visible part of the content.
    ///
    /// # Returns
    ///
    /// The index range of the rows to draw, top to bottom.
    fn visible(&self, viewport: &Rect) -> std::ops::Range<usize> {
        if self.len() == 0 {
            return 0..0;
        }
        let min = viewport.min.y;
        let max = viewport.max.y;
        let first = self
            .tops
            .partition_point(|&top| top < min)
            .saturating_sub(1);
        let last = self
            .tops
            .partition_point(|&top| top < max)
            .max(first + 1)
            .min(self.len());
        first..last
    }
}

impl SessionsView {
    /// Open, keep or close the session row's card for this frame's pointer
    /// ([`card_target`]) and draw it.
    ///
    /// A card whose pointer has walked onto it describes the row it came from
    /// as that row is now, not as it was when the card opened: the row can
    /// start running, finish or ask for permission while the pointer is on the
    /// card, and the card would otherwise keep stating the old facts. A row
    /// that has gone closes the card.
    ///
    /// # Arguments
    ///
    /// * `ui` - the Sessions pane's body.
    /// * `app` - the App whose sidebar holds the row's facts and requests; a
    ///   request clicked in the card is opened through it.
    /// * `rows` - this frame's rows, which the open card's own row is read
    ///   from when the pointer is on the card rather than on that row. A row
    ///   scrolled out of the viewport is still in here.
    /// * `hovered` - the session row under the pointer, its rectangle, and what
    ///   its card says.
    /// * `palette` - the colours.
    fn show_row_card(
        &mut self,
        ui: &egui::Ui,
        app: &mut App,
        rows: &[SidebarRow],
        hovered: Option<(String, Rect, RowTip)>,
        palette: &Palette,
    ) {
        let ctx = ui.ctx().clone();
        let open = self.card.take();
        let target = card_target(
            ui,
            hovered.as_ref().map(|(id, rect, _)| (id.clone(), *rect)),
            open.as_ref(),
            self.card_rect,
        );
        let Some((session_id, anchor)) = target else {
            self.card_rect = None;
            return;
        };
        // A card kept open while the pointer is on it reads its tip from the
        // row itself: the loop's tip is this frame's only when the pointer is
        // on that row, and a tip kept from an earlier frame would state what
        // the session was doing then.
        let tip = match hovered.filter(|(id, _, _)| *id == session_id) {
            Some((_, _, tip)) => tip,
            None => match rows
                .iter()
                .find(|row| matches!(row, SidebarRow::Session { id, .. } if *id == session_id))
                .and_then(|row| row_card_tip(app, row))
            {
                Some((_, tip)) => tip,
                // The row has gone (its project was archived, say): nothing
                // is left to describe, so the card closes.
                None => {
                    self.card_rect = None;
                    return;
                }
            },
        };
        let requests = request_entries(app, &session_id);
        let interactable = !requests.is_empty();
        self.card_rect = Some(draw_row_card(
            &ctx,
            app,
            &session_id,
            &tip,
            &requests,
            anchor,
            palette,
        ));
        self.card = Some(OpenCard {
            session_id,
            anchor,
            interactable,
        });
    }
}

/// `scroll` set to bring row `index` into view, given this frame's viewport

/// `scroll` set to bring row `index` into view, using this frame's available
/// viewport height.
fn scroll_to_row(
    scroll: ScrollArea,
    ui: &egui::Ui,
    layout: &RowLayout,
    index: usize,
) -> ScrollArea {
    let stride = layout.height(index) + layout.spacing;
    let top = layout.top(index);
    let id = ui.make_persistent_id("sessions_rows");
    let offset = egui::scroll_area::State::load(ui.ctx(), id).map_or(0.0, |s| s.clamped_offset().y);
    let view = ui.available_height().max(stride);
    if top < offset {
        scroll.vertical_scroll_offset(top)
    } else if top + stride > offset + view {
        scroll.vertical_scroll_offset(top + stride - view)
    } else {
        scroll
    }
}
