//! The session map: all active sessions, their agents and pull requests as one
//! picture (`docs/superpowers/specs/2026-12-26-session-map-design.md`).
//!
//! [`session_map_ui`] draws the pane: the filters and controls, the map, the
//! `Events` strip and a legend. It reads the sessions at the chosen rate through
//! `App::update_session_map`, and nothing else reads while it draws. It asks for
//! a frame 30 times a second while something moves, else for the next update
//! only. A press on a session, an agent, an event or what waits only asks to go to
//! its session or its workflow run (`App::request_reveal`,
//! `App::request_run_reveal`); the shell does it, which knows the windows. The secondary
//! button on a session or an agent opens the menu of its row in the session list.
//!
//! - [`layout`] turns a snapshot into the rectangles and lines of the map.
//! - [`words`] says what the cards say.
//! - `draw` draws the map, `view` keeps which part of it is shown, and `tooltip`
//!   shows all there is to say about a run, and the prompt of an active agent.
//!
//! Dependencies: `egui`, `codemason-app-core` for the state, and the components
//! of [`crate::material`].

use std::time::{Duration, Instant};

use codemason_app_core::app::App;
use codemason_app_core::session_map::{Counts, Filters, Snapshot, UPDATE_RATES};
use codemason_app_core::session_menu;
use codemason_storage::RunKind;
use egui::{
    Align, CornerRadius, CursorIcon, Frame, Id, Layout, Margin, Panel, Role, Sense, Stroke,
    StrokeKind, UiBuilder, ViewportId, WidgetInfo, vec2,
};

use crate::dialogs::{self, spec_coverage};
use crate::dock::PaneId;
use crate::icons::Icon;
use crate::material::button::{ButtonKind, button};
use crate::material::chip::{self, ChipKind, chip};
use crate::material::icon_button::{IconButtonKind, icon_button};
use crate::material::map_card::{waiting_button, waiting_button_size};
use crate::material::select::select_sized;
use crate::material::text_field;
use crate::material::{
    FOCUS_RING_WIDTH, elided_galley, label_large, motion_time, one_line, paint_state_layer,
    text_galley,
};
use crate::metrics::{radius, space, text_size};
use crate::palette::{Palette, rgb};
use crate::panels::{empty_state, keyboard_owner};

mod draw;
pub mod layout;
mod tooltip;
mod view;
pub mod words;

use draw::{MapAction, ShownEvent, draw_map};

/// How long an event is drawn on the map.
const EVENT_TIME: Duration = Duration::from_secs(5);

/// Width of the field for the rate, in points, and of all controls at the right.
const RATE_WIDTH: f32 = 128.0;
const CONTROLS_WIDTH: f32 = 260.0;

/// The least room for the filters beside the controls, in points.
const CHIPS_WIDTH: f32 = 300.0;

/// Height of a line of the `Events` strip, in points, and how many it shows.
const EVENT_ROW: f32 = 20.0;
const EVENT_ROWS: f32 = 3.0;

/// Width of the times in the strip, in points.
const TIME_WIDTH: f32 = 56.0;

/// How far the map's clock may be behind the time of day.
const CLOCK_LAG: Duration = Duration::from_secs(1);

/// The time of a frame.
#[derive(Debug, Clone, Copy)]
struct Moment {
    /// By the map's own clock, which is that of the snapshots.
    now: Instant,
    /// By egui's clock, in seconds: only for motion that repeats, since egui
    /// does not promise that all windows have the same clock.
    time: f64,
    /// Whether anything may move: animations are on and the map is not paused.
    has_motion: bool,
}

/// The map's clock as of the last frame.
#[derive(Debug, Clone, Copy)]
struct Clock {
    /// The window of that frame, and its egui time.
    window: ViewportId,
    time: f64,
    now: Instant,
}

impl Moment {
    /// The time of this frame. `now` goes on with egui's clock, so that a test
    /// can set it, and never goes back when the map moves to another window.
    /// eframe gives all windows one start time, but this does not rely on it.
    fn of(ctx: &egui::Context, is_paused: bool) -> Self {
        let time = ctx.input(|i| i.time);
        let window = ctx.viewport_id();
        let real = Instant::now();
        let first = Clock {
            window,
            time,
            now: real,
        };
        let slot = Id::unique("codemason_session_map_clock");
        let now = ctx.data_mut(|d| {
            let clock = d.get_temp_mut_or_insert_with(slot, || first);
            let passed = Duration::try_from_secs_f64(time - clock.time).ok();
            let now = match passed.filter(|_| clock.window == window) {
                Some(passed) => clock.now + passed,
                None => clock.now.max(real),
            };
            // A window that is opened again has its old id, and may be older
            // than it was when it last showed the map.
            let is_behind = real.saturating_duration_since(now) > CLOCK_LAG;
            let now = if is_behind { real } else { now };
            *clock = Clock { now, ..first };
            now
        });
        Self {
            now,
            time,
            has_motion: !is_paused && motion_time(ctx) > 0.0,
        }
    }
}

/// The events that the map has seen.
#[derive(Debug, Clone, Default)]
struct Seen {
    /// The number of the newest one.
    nr: u64,
    /// Those that are still drawn, newest first.
    shown: Vec<ShownEvent>,
}

/// The title of the map's tab and window: its name, with how much waits for a person
/// now. The App keeps that number, so a hidden or paused map reads nothing for it.
///
/// # Arguments
///
/// * `app` - the App with the number.
///
/// # Returns
///
/// E.g. `Session map (3 waiting)`; the bare name when nothing waits.
#[must_use]
pub fn tab_title(app: &App) -> String {
    let name = PaneId::SessionMap.label();
    match app.session_map.needs_you() {
        0 => name.to_string(),
        waiting => format!("{name} ({waiting} waiting)"),
    }
}

/// Draw the session map, filling `ui`.
///
/// # Arguments
///
/// * `ui` - the ui to fill.
/// * `app` - the sessions, and what the map keeps in `App::session_map`.
/// * `palette` - the colours.
pub fn session_map_ui(ui: &mut egui::Ui, app: &mut App, palette: &Palette) {
    let pane = ui.max_rect();
    let now = Moment::of(ui.ctx(), app.session_map.is_paused).now;
    app.update_session_map(now);
    let Some(counts) = app.session_map.snapshot.as_ref().map(|map| map.counts) else {
        return;
    };
    let fit = toolbar(ui, app, palette, counts, now);
    // The person may just have paused the map.
    let moment = Moment::of(ui.ctx(), app.session_map.is_paused);
    let events = new_events(ui.ctx(), app, &moment);

    let bare = |id| {
        let panel = Panel::bottom(id).resizable(false);
        panel.show_separator_line(false).frame(Frame::NONE)
    };
    bare("codemason_session_map_footer").show(ui, |ui| footer(ui, app, palette, &moment));
    let told = bare("codemason_session_map_events").show(ui, |ui| strip(ui, app, palette, &moment));
    if let Some(session_id) = told.inner {
        act(ui.ctx(), app, MapAction::Reveal(session_id), now);
    }
    if let Some(map) = app.session_map.snapshot.clone() {
        if map.projects.is_empty() {
            nothing(ui, app, palette, &map, now);
        } else if let Some(action) = draw_map(ui, palette, &map, &events, pane, &moment, fit) {
            act(ui.ctx(), app, action, now);
        }
    }
    spec_coverage::show(ui.ctx(), palette);

    if let Some(due) = app.session_map.next_update() {
        let wait = due.saturating_duration_since(now);
        ui.ctx().request_repaint_after(wait);
    }
}

/// Do what the person asked for on the map.
fn act(ctx: &egui::Context, app: &mut App, action: MapAction, now: Instant) {
    match action {
        MapAction::Open(url) => {
            if let Err(e) = app.open_url(&url) {
                app.status = format!("[warn] {e}");
            }
        }
        MapAction::Acknowledge(kind, session_id) => {
            match kind {
                RunKind::Loop => app.acknowledge_loop(&session_id),
                RunKind::Spec => app.acknowledge_spec(&session_id),
            }
            // The card goes at once, also while the map is paused.
            app.read_session_map(now);
            ctx.request_repaint();
        }
        MapAction::Coverage {
            session_id,
            spec_id,
        } => {
            let report = app.spec_coverage_report(&session_id);
            spec_coverage::open(ctx, &spec_id, report);
        }
        MapAction::Reveal(session_id) => {
            let answering = app.answering_session(&session_id);
            app.request_reveal(&answering);
        }
        MapAction::SessionMenu(session_id) => {
            note_menu(ctx);
            session_menu::open(app, &session_id, 0);
        }
        MapAction::AgentMenu(target) => {
            note_menu(ctx);
            session_menu::open_agent(app, target, 0);
        }
        MapAction::ResumeLoop(session_id) => app.request_loop_resume(&session_id),
        MapAction::RevealRun(run_id) => app.request_run_reveal(&run_id),
    }
}

/// Have the menu that is about to open come up at the pointer, in this window.
fn note_menu(ctx: &egui::Context) {
    if let Some(at) = ctx.pointer_latest_pos() {
        dialogs::session_menu::note_pointer(ctx, at);
    }
    ctx.request_repaint();
}

/// The events to draw on the map, newest first. One is drawn for
/// [`EVENT_TIME`] from when it happened, but not while the map is paused.
fn new_events(ctx: &egui::Context, app: &App, moment: &Moment) -> Vec<ShownEvent> {
    let slot = Id::unique("codemason_session_map_seen");
    let mut seen = ctx.data(|d| d.get_temp::<Seen>(slot)).unwrap_or_default();
    let new = app.session_map.events.iter();
    let new = new
        .take_while(|event| event.nr > seen.nr)
        .map(|event| ShownEvent {
            event: event.clone(),
            until: moment.now + EVENT_TIME.saturating_sub(event.at.elapsed()),
        });
    let mut shown: Vec<ShownEvent> = new.collect();
    if let Some(newest) = shown.first() {
        seen.nr = newest.event.nr;
    }
    shown.append(&mut seen.shown);
    shown.retain(|event| event.until > moment.now && !app.session_map.is_paused);
    // Without motion nothing else asks for the frame in which one ends.
    let ends = shown.iter().map(|event| event.until - moment.now);
    if let Some(next) = ends.min() {
        ctx.request_repaint_after(next);
    }
    seen.shown = shown.clone();
    ctx.data_mut(|d| d.insert_temp(slot, seen));
    shown
}

/// Draw with `add` in a scope whose ids depend on `name` alone. egui numbers what has no
/// id of its own, so without this a control would take over the focus or the press of
/// another one when an update adds or takes away something before it.
fn with_own_ids<R>(
    ui: &mut egui::Ui,
    name: &'static str,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let id = Id::unique("codemason_session_map_controls").with(name);
    ui.scope_builder(UiBuilder::new().scope_id(id), add).inner
}

/// Draw the filters and the controls, in as many rows as they need. Returns whether
/// `Fit` was pressed.
fn toolbar(
    ui: &mut egui::Ui,
    app: &mut App,
    palette: &Palette,
    counts: Counts,
    now: Instant,
) -> bool {
    ui.add_space(space::SM);
    let width = ui.available_width();
    let next = (counts.needs_you > 0).then(|| format!("Go to next waiting ({})", counts.needs_you));
    let next_width = next.as_ref().map_or(0.0, |label| {
        waiting_button_size(ui, label).x + ui.spacing().item_spacing.x
    });
    let controls_width = CONTROLS_WIDTH + next_width;
    let fit = if width >= CHIPS_WIDTH + controls_width {
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                vec2(width - controls_width, 0.0),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(width - controls_width);
                    // Level with the controls, which are higher.
                    ui.add_space((text_field::HEIGHT - chip::HEIGHT) / 2.0);
                    chips(ui, app, palette, counts, now);
                },
            );
            let right = Layout::right_to_left(Align::Min);
            ui.with_layout(right, |ui| {
                ui.allocate_ui_with_layout(
                    vec2(controls_width - space::SM, text_field::HEIGHT),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        next_button(ui, app, palette, next.as_deref());
                        controls(ui, app, palette)
                    },
                )
                .inner
            })
            .inner
        })
        .inner
    } else {
        chips(ui, app, palette, counts, now);
        ui.add_space(space::SM);
        let row = vec2(width, text_field::HEIGHT);
        let centred = Layout::left_to_right(Align::Center);
        let has_room = width >= controls_width;
        if !has_room {
            next_button(ui, app, palette, next.as_deref());
            ui.add_space(space::SM);
        }
        ui.allocate_ui_with_layout(row, centred, |ui| {
            if has_room {
                next_button(ui, app, palette, next.as_deref());
            }
            controls(ui, app, palette)
        })
        .inner
    };
    ui.add_space(space::SM);
    fit
}

/// Draw the chips that choose which sessions are shown.
fn chips(ui: &mut egui::Ui, app: &mut App, palette: &Palette, counts: Counts, now: Instant) {
    let mut filters = app.session_map.filters;
    let row = |ui: &mut egui::Ui| {
        ui.spacing_mut().item_spacing = vec2(space::SM, space::SM);
        for (label, count, is_on) in [
            ("Working", counts.working, &mut filters.working),
            ("Needs you", counts.needs_you, &mut filters.needs_you),
            (
                "Waiting for Auto-fix",
                counts.waits_for_autofix,
                &mut filters.waits_for_autofix,
            ),
            ("Open PR", counts.open_requests, &mut filters.open_requests),
            ("Idle", counts.idle, &mut filters.idle),
        ] {
            let kind = ChipKind::Filter { selected: *is_on };
            let chip = chip(ui, palette, kind, None, &format!("{label} {count}"));
            keyboard_owner::register(ui.ctx(), chip.id);
            if chip.clicked() {
                *is_on = !*is_on;
            }
        }
    };
    with_own_ids(ui, "chips", |ui| ui.horizontal_wrapped(row));
    if filters != app.session_map.filters {
        app.filter_session_map(filters, now);
    }
}

/// Draw the button with this `label` that goes to what waits next, if there is one.
fn next_button(ui: &mut egui::Ui, app: &mut App, palette: &Palette, label: Option<&str>) {
    let Some(label) = label else {
        return;
    };
    let next = with_own_ids(ui, "next", |ui| waiting_button(ui, palette, label));
    keyboard_owner::register(ui.ctx(), next.id);
    if next.clicked() {
        app.reveal_next_waiting();
    }
}

/// Draw `Fit`, the pause button and the rate. Returns whether `Fit` was pressed.
fn controls(ui: &mut egui::Ui, app: &mut App, palette: &Palette) -> bool {
    let fit = with_own_ids(ui, "fit", |ui| {
        button(ui, palette, ButtonKind::Text, None, "Fit")
    });
    keyboard_owner::register(ui.ctx(), fit.id);
    let (icon, label) = if app.session_map.is_paused {
        (Icon::Resume, "Resume")
    } else {
        (Icon::Pause, "Pause")
    };
    let pause = with_own_ids(ui, "pause", |ui| {
        icon_button(ui, palette, IconButtonKind::Standard, icon, label, None)
    });
    keyboard_owner::register(ui.ctx(), pause.id);
    if pause.clicked() {
        app.session_map.is_paused = !app.session_map.is_paused;
        ui.ctx().request_repaint();
    }
    let rates = UPDATE_RATES.map(|secs| format!("{secs} s"));
    let rates: Vec<&str> = rates.iter().map(String::as_str).collect();
    let before = app.session_map.update_secs();
    let before = UPDATE_RATES.iter().position(|secs| *secs == before);
    let mut chosen = before.unwrap_or_default();
    let id = Id::unique("codemason_session_map_rate");
    let label = "Update every";
    let field = with_own_ids(ui, "rate", |ui| {
        select_sized(ui, palette, id, label, RATE_WIDTH, &rates, &mut chosen)
    });
    keyboard_owner::register(ui.ctx(), field.id);
    if field.changed()
        && let Some(secs) = UPDATE_RATES.get(chosen)
    {
        app.set_session_map_rate(*secs);
        ui.ctx().request_repaint();
    }
    fit.clicked()
}

/// Say that no session is shown, and offer the idle ones.
fn nothing(ui: &mut egui::Ui, app: &mut App, palette: &Palette, map: &Snapshot, now: Instant) {
    let filters = app.session_map.filters;
    let action = (map.counts.idle > 0 && !filters.idle).then_some("Show idle sessions");
    let is_pressed = with_own_ids(ui, "nothing", |ui| {
        empty_state::nothing_ui(ui, palette, "No active sessions", action)
    });
    if is_pressed {
        let filters = Filters {
            idle: true,
            ..filters
        };
        app.filter_session_map(filters, now);
        ui.ctx().request_repaint();
    }
}

/// Draw the `Events` strip: the last events, newest first. Returns the session of the
/// line that was pressed.
fn strip(ui: &mut egui::Ui, app: &App, palette: &Palette, moment: &Moment) -> Option<String> {
    let m3 = &palette.m3;
    let (ink, muted) = (rgb(m3.on_surface), rgb(m3.on_surface_variant));
    let mut pressed = None;
    let frame = Frame::new()
        .outer_margin(Margin {
            top: space::SM as i8,
            ..Margin::ZERO
        })
        .inner_margin(Margin::symmetric(14, 6))
        .corner_radius(radius::MD)
        .stroke(Stroke::new(1.0, rgb(m3.outline_variant)));
    frame.show(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(space::SM, 0.0);
        let title = egui::RichText::new("Events").font(label_large(ui.ctx()));
        ui.label(title.color(ink));
        let height = EVENT_ROW * EVENT_ROWS;
        let list = egui::ScrollArea::vertical()
            .id_salt("codemason_session_map_event_list")
            .max_height(height)
            .min_scrolled_height(height)
            .auto_shrink([false, false]);
        list.show(ui, |ui| {
            for event in app.session_map.events.iter() {
                let age = moment.now.saturating_duration_since(event.at);
                let time = words::age(age).unwrap_or_else(|| "now".to_string());
                let subject = one_line(&app.map_event_subject(event));
                let mut text = one_line(&event.text);
                if let Some(outcome) = words::outcome(event.outcome) {
                    text = format!("{text} -> {outcome}");
                    // The subject is the request then, so this says whose it is.
                    if event.request.is_some() {
                        let title = app.map_session_title(&event.session_id);
                        text = format!("{text}: {}", one_line(&title));
                    }
                }
                let size = vec2(ui.available_width(), EVENT_ROW);
                let (_, rect) = ui.allocate_space(size);
                // A new event comes before the others, so its place does not tell it.
                let id = Id::unique("codemason_session_map_event").with(event.nr);
                let row = ui.interact(rect, id, Sense::click());
                let row = row.on_hover_cursor(CursorIcon::PointingHand);
                keyboard_owner::register(ui.ctx(), row.id);
                if row.gained_focus() {
                    row.scroll_to_me(None);
                }
                if row.clicked() {
                    pressed = Some(event.session_id.clone());
                }
                let name = format!("{time}, {subject}, {text}");
                row.widget_info(|| WidgetInfo::labeled(Role::ListItem, true, &name));
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                let corner = CornerRadius::same(radius::SM);
                paint_state_layer(ui, &row, corner, ink);
                if row.has_focus() {
                    // Inside, as the list cuts off what is around the line.
                    let ring = Stroke::new(FOCUS_RING_WIDTH, rgb(m3.secondary));
                    ui.painter()
                        .rect_stroke(rect, corner, ring, StrokeKind::Inside);
                }
                let font = egui::FontId::proportional(text_size::BODY - 1.0);
                let mut left = rect.left();
                for (words, colour, width, column) in [
                    (time, muted, TIME_WIDTH, Some(TIME_WIDTH)),
                    (subject, palette.info, rect.width() / 3.0, None),
                    (text, ink, f32::INFINITY, None),
                ] {
                    let room = width.min(rect.right() - left);
                    let galley = elided_galley(ui, &words, font.clone(), colour, room);
                    let at = egui::pos2(left, rect.center().y - galley.size().y / 2.0);
                    left += column.unwrap_or(galley.size().x + 10.0);
                    ui.painter().galley(at, galley, colour);
                }
            }
        });
    });
    pressed
}

/// Draw the legend, and when the sessions and the requests were last read.
fn footer(ui: &mut egui::Ui, app: &App, palette: &Palette, moment: &Moment) {
    let m3 = &palette.m3;
    let muted = rgb(m3.on_surface_variant);
    let text = |words: &str| {
        let words = egui::RichText::new(words).size(text_size::SMALL);
        egui::Label::new(words.color(muted)).wrap_mode(egui::TextWrapMode::Extend)
    };
    ui.add_space(space::SM);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(space::SM, space::XS);
        for (colour, is_dashed, words) in [
            (rgb(m3.primary), false, "started / opened"),
            (muted, true, "forked from"),
            (palette.done, false, "PR waits for PR"),
            (palette.info, false, "Auto-fix event"),
        ] {
            let size = vec2(30.0, 16.0);
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            let ends = [rect.left_center(), rect.right_center()];
            let stroke = Stroke::new(2.0, colour);
            if is_dashed {
                ui.painter()
                    .extend(egui::Shape::dashed_line(&ends, stroke, 5.0, 4.0));
            } else {
                ui.painter().line_segment(ends, stroke);
            }
            ui.add(text(words));
            ui.add_space(space::SM);
        }
        ui.add(text("Moving dots: work is going on"));
        // At the right edge, or on a line of its own where that is taken.
        let state = status(app, moment);
        let font = egui::FontId::proportional(text_size::SMALL);
        let width = text_galley(ui, &state, font, muted).size().x;
        ui.add_space((ui.available_size_before_wrap().x - width - space::SM).max(0.0));
        ui.add(text(&state));
    });
    ui.add_space(space::XS);
}

/// When the sessions and the requests were last read, or that the map is paused.
fn status(app: &App, moment: &Moment) -> String {
    let map = &app.session_map;
    let read = map
        .read_at
        .map(|at| moment.now.saturating_duration_since(at));
    let ago = |age: Duration| match (words::age(age), age.as_secs()) {
        (Some(age), _) => format!("{age} ago"),
        (None, 0) => "just now".to_string(),
        (None, secs) => format!("{secs} s ago"),
    };
    let sessions = match read {
        _ if map.is_paused => "Paused".to_string(),
        Some(age) => format!("Sessions updated {}", ago(age)),
        None => String::new(),
    };
    let checked = map.requests_checked.map(|at| {
        // In the future only if the clock was set back.
        let age = (chrono::Utc::now() - at).to_std().unwrap_or_default();
        format!(" - Pull requests checked {}", ago(age))
    });
    sessions + &checked.unwrap_or_default()
}
