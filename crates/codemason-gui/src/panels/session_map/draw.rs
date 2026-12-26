//! Draws the session map: the boxes, the lines, the cards and what has just
//! happened, in an [`egui::Scene`] that a person pans and zooms.
//!
//! The view, the layout and the cards on their way to a new place are egui
//! state. The layout is worked out once per snapshot, and the view is fitted
//! when the map is first shown and on request only.
//!
//! Dependencies: `egui`, [`super::layout`], [`super::words`] and the cards of
//! [`crate::material`].

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use codemason_app_core::agent_rows::RowTip;
use codemason_app_core::message_blocks::{SpecTaskRow, SpecTaskState};
use codemason_app_core::session_map::{
    MapAgent, MapEvent, MapProject, MapRequest, MapSession, Snapshot, SpecRunState,
};
use codemason_storage::RunKind;
use egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Id, Pos2, Rangef, Rect, Response, Role,
    Scene, Sense, Shape, Stroke, StrokeKind, UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};

use super::Moment;
use super::layout::{CardId, LANE_PADDING, Line, LineKind, MapLayout, best_columns, lay_out};
use super::words::{self, Run, State};
use crate::icons::Icon;
use crate::material::feedback::{card_divider, card_surface, rested_for_tooltip};
use crate::material::map_card::{MapCard, MapTone, map_card};
use crate::material::run_card::{RunAction, RunCard, run_card};
use crate::material::{
    elided_galley, label_font, motion_time, one_line, standard_easing, text_galley,
};
use crate::metrics::{radius, text_size};
use crate::palette::{Palette, readable_text, rgb};
use crate::panels::keyboard_owner;
use crate::panels::workflow_canvas::{draw_arrow, place_node, reveal};

/// The zoom a person can choose. A map that does not fit at the lower end can
/// be zoomed out until it does.
const ZOOM: Rangef = Rangef { min: 0.1, max: 1.5 };

/// Room kept around the map when it is fitted.
const MARGIN: f32 = 16.0;

/// Seconds between two frames while something moves: 30 frames a second.
const FRAME: Duration = Duration::from_millis(33);

/// Seconds a dot takes along a line, and how many there are on one.
const DOT_PERIOD: f64 = 2.0;
const DOTS: usize = 2;

/// Radius of a dot.
const DOT: f32 = 4.0;

/// Seconds of one turn of an icon, or of one pulse of a card.
const PULSE_PERIOD: f64 = 1.6;

/// Width of a line, of one to an agent or a run, and of an event.
const LINE: f32 = 1.8;
const THIN_LINE: f32 = 1.5;
const EVENT_LINE: f32 = 2.5;

/// The dashes of a line to the source of a fork, and the gaps between them.
const DASH: f32 = 5.0;
const DASH_GAP: f32 = 4.0;

/// Room around the label of a line.
const LABEL_ROOM: Vec2 = vec2(5.0, 1.0);

/// Padding of the label of an event, and its gap to the card below it.
const EVENT_PADDING: Vec2 = vec2(11.0, 5.0);
const EVENT_GAP: f32 = 8.0;

/// Width of the outline around the cards of an event.
const OUTLINE: f32 = 4.0;

/// Height of a line of a tooltip's task list, and what the rest of the tooltip
/// and the edges of the window need.
const TASK_ROW: f32 = 18.0;
const TIP_ROOM: f32 = 180.0;

/// What a person did on the map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MapAction {
    /// Pressed the request with this address.
    Open(String),
    /// Has seen how the run of this kind in this session ended.
    Acknowledge(RunKind, String),
    /// Asks what the ended spec run of this session covers.
    Coverage { session_id: String, spec_id: String },
}

/// An event that is drawn on the map.
#[derive(Debug, Clone)]
pub(super) struct ShownEvent {
    /// What happened.
    pub event: MapEvent,
    /// The egui time from which on it is no longer drawn.
    pub until: f64,
}

/// What stays between frames.
#[derive(Debug, Clone)]
struct View {
    snapshot: Arc<Snapshot>,
    layout: Arc<MapLayout>,
    /// How many boxes stand side by side.
    columns: usize,
    /// The part of the map that is shown.
    scene: Rect,
    /// The size of the area it is shown in.
    outer: Vec2,
    /// Whether nobody has moved the view since it was fitted.
    is_fitted: bool,
    slide: Option<Slide>,
}

/// Cards and boxes on their way to a new place.
#[derive(Debug, Clone)]
struct Slide {
    /// Where they were.
    cards: Arc<HashMap<CardId, Rect>>,
    lanes: Arc<HashMap<String, Rect>>,
    /// The egui time at which they left.
    start: f64,
}

impl Slide {
    /// How far they have come at `time`, 0 to 1.
    fn progress(&self, ctx: &egui::Context, time: f64) -> f32 {
        let duration = motion_time(ctx);
        if duration <= 0.0 {
            return 1.0;
        }
        standard_easing((((time - self.start) as f32) / duration).clamp(0.0, 1.0))
    }
}

/// The projects of `snapshot`, by id.
fn projects(snapshot: &Snapshot) -> Vec<&str> {
    snapshot.projects.iter().map(|p| p.id.as_str()).collect()
}

impl View {
    /// The view of a map that is shown for the first time.
    fn new(snapshot: &Arc<Snapshot>, outer: Vec2) -> Self {
        let columns = best_columns(snapshot, outer);
        Self {
            snapshot: Arc::clone(snapshot),
            layout: Arc::new(lay_out(snapshot, columns)),
            columns,
            scene: Rect::ZERO,
            outer: Vec2::ZERO,
            is_fitted: true,
            slide: None,
        }
    }

    /// Everything on the map, with room around it, at a zoom of 1 at most.
    fn whole(&self, outer: Vec2) -> Rect {
        let map = Rect::from_min_size(Pos2::ZERO, self.layout.size);
        Rect::from_center_size(
            map.center(),
            (map.size() + Vec2::splat(2.0 * MARGIN)).max(outer),
        )
    }

    /// Takes over a new `snapshot`. The view stays where it is; the cards slide.
    fn follow(&mut self, snapshot: &Arc<Snapshot>, ctx: &egui::Context, moment: &Moment) {
        if Arc::ptr_eq(&self.snapshot, snapshot) {
            return;
        }
        if projects(&self.snapshot) != projects(snapshot) {
            self.columns = best_columns(snapshot, self.outer);
        }
        self.snapshot = Arc::clone(snapshot);
        let layout = lay_out(snapshot, self.columns);
        self.replace(layout, ctx, moment);
    }

    /// Shows `layout` from now on.
    fn replace(&mut self, layout: MapLayout, ctx: &egui::Context, moment: &Moment) {
        let is_moved = layout.cards != self.layout.cards || layout.lanes != self.layout.lanes;
        if is_moved && moment.has_motion {
            let far = self.slide.as_ref().map(|s| s.progress(ctx, moment.time));
            let at = |now, before: Option<&Rect>| between(before, now, far.unwrap_or(1.0));
            let slide = self.slide.as_ref();
            let cards = (self.layout.cards.iter())
                .map(|(id, rect)| (id.clone(), at(*rect, slide.and_then(|s| s.cards.get(id)))));
            let lanes = self.layout.lanes.iter().map(|lane| {
                let before = slide.and_then(|s| s.lanes.get(&lane.project));
                (lane.project.clone(), at(lane.rect, before))
            });
            self.slide = Some(Slide {
                cards: Arc::new(cards.collect()),
                lanes: Arc::new(lanes.collect()),
                start: moment.time,
            });
        }
        self.layout = Arc::new(layout);
    }

    /// Shows the whole map in an area of size `outer`.
    fn fit(&mut self, outer: Vec2, ctx: &egui::Context, moment: &Moment) {
        let columns = best_columns(&self.snapshot, outer);
        if columns != self.columns {
            self.columns = columns;
            let layout = lay_out(&self.snapshot, columns);
            self.replace(layout, ctx, moment);
        }
        self.scene = self.whole(outer);
        self.is_fitted = true;
    }
}

/// The place `progress` of the way from `from` to `to`; `to` without a `from`.
fn between(from: Option<&Rect>, to: Rect, progress: f32) -> Rect {
    from.map_or(to, |from| from.lerp_towards(&to, progress))
}

/// Draw the map, filling `ui`.
///
/// # Arguments
///
/// * `ui` - the ui to fill.
/// * `palette` - the colours.
/// * `snapshot` - what to show; it has a project.
/// * `events` - what has just happened, newest first.
/// * `moment` - the time, and whether anything may move.
/// * `fit` - whether the person asked to see the whole map.
///
/// # Returns
///
/// What the person did, if anything.
pub(super) fn draw_map(
    ui: &mut egui::Ui,
    palette: &Palette,
    snapshot: &Arc<Snapshot>,
    events: &[ShownEvent],
    moment: &Moment,
    fit: bool,
) -> Option<MapAction> {
    let area = ui.available_rect_before_wrap();
    let outer = area.size().max(Vec2::splat(1.0));
    ui.painter().rect(
        area,
        f32::from(radius::MD),
        rgb(palette.m3.surface),
        Stroke::new(1.0, rgb(palette.m3.outline_variant)),
        StrokeKind::Inside,
    );
    let slot = Id::unique("codemason_session_map");
    let kept = ui.data(|d| d.get_temp::<View>(slot));
    let mut view = kept.unwrap_or_else(|| View::new(snapshot, outer));
    view.follow(snapshot, ui.ctx(), moment);
    if fit || (view.is_fitted && view.outer != outer) {
        view.fit(outer, ui.ctx(), moment);
    } else if view.outer != outer {
        // An area of another size shows more or less at the same zoom.
        let size = view.scene.size() * outer / view.outer;
        view.scene = Rect::from_center_size(view.scene.center(), size);
    }
    view.outer = outer;

    let slid = view.slide.as_ref();
    let slid = slid.map_or(1.0, |slide| slide.progress(ui.ctx(), moment.time));
    if slid >= 1.0 || !moment.has_motion {
        view.slide = None;
    }
    let layout = Arc::clone(&view.layout);
    let mut content = Content {
        palette,
        snapshot,
        layout: &layout,
        slide: view.slide.clone(),
        slid,
        moment,
        slot,
        moves: view.slide.is_some(),
        action: None,
        focused: None,
    };
    let whole = view.whole(outer);
    let fitting = (outer / whole.size()).min_elem();
    let zoom = Rangef::new(ZOOM.min.min(fitting), ZOOM.max);
    let before = view.scene;
    // Only its cards take the keyboard: the background does nothing with it.
    let scene = (Scene::new().zoom_range(zoom)).sense(Sense::CLICK | Sense::DRAG);
    // Ids that depend on nothing drawn before them.
    let own = UiBuilder::new().scope_id(slot);
    let drawn = ui
        .scope_builder(own, |ui| {
            scene.show(ui, &mut view.scene, |ui| content.show(ui, events))
        })
        .inner;
    let is_moved = view.scene != before;
    view.is_fitted &= !is_moved;
    if let Some(card) = content.focused
        && reveal(&mut view.scene, card)
    {
        view.is_fitted = false;
        ui.ctx().request_repaint();
    }
    // The wheel has moved the map; it must not scroll the pane as well.
    if drawn.response.contains_pointer() {
        ui.input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO);
    }
    if content.moves {
        ui.ctx().request_repaint_after(FRAME);
    }
    let action = content.action;
    ui.data_mut(|d| d.insert_temp(slot, view));
    action
}

/// What is drawn in the scene, and what came of it.
struct Content<'a> {
    palette: &'a Palette,
    snapshot: &'a Snapshot,
    layout: &'a MapLayout,
    slide: Option<Slide>,
    /// How far the slide has come, 0 to 1.
    slid: f32,
    moment: &'a Moment,
    /// The map's own id.
    slot: Id,
    /// Whether something that can be seen moves.
    moves: bool,
    action: Option<MapAction>,
    /// The card that was reached by keyboard in this frame.
    focused: Option<Rect>,
}

impl Content<'_> {
    /// Draw everything, from the back to the front.
    fn show(&mut self, ui: &mut egui::Ui, events: &[ShownEvent]) {
        let snapshot = self.snapshot;
        for project in &snapshot.projects {
            self.lane(ui, project);
        }
        self.lines(ui, events);
        let places: HashMap<&CardId, Rect> =
            (self.layout.cards.iter().map(|(id, rect)| (id, *rect))).collect();
        for project in &snapshot.projects {
            for session in &project.sessions {
                self.session(ui, &places, session);
            }
            for request in &project.requests {
                self.request(ui, &places, request);
            }
        }
        self.events(ui, &places, events);
    }

    /// Where the card `id`, whose place is `to`, is now.
    fn at(&self, id: &CardId, to: Rect) -> Rect {
        let from = self.slide.as_ref().and_then(|slide| slide.cards.get(id));
        between(from, to, self.slid)
    }

    /// Whether the card `id` is still on its way.
    fn is_sliding(&self, id: &CardId) -> bool {
        let from = self.slide.as_ref().and_then(|slide| slide.cards.get(id));
        from.is_some_and(|from| {
            let mut cards = self.layout.cards.iter();
            cards.any(|(card, to)| card == id && to != from)
        })
    }

    /// How far a motion that takes `period` seconds has come, 0 to 1 and again.
    fn phase(&self, period: f64) -> f32 {
        if self.moment.has_motion {
            (self.moment.time / period).fract() as f32
        } else {
            0.0
        }
    }

    /// Draw the box of `project` with its name.
    fn lane(&self, ui: &egui::Ui, project: &MapProject) {
        let Some(lane) = (self.layout.lanes.iter()).find(|lane| lane.project == project.id) else {
            return;
        };
        let from = self.slide.as_ref().and_then(|s| s.lanes.get(&project.id));
        let rect = between(from, lane.rect, self.slid);
        if !ui.is_rect_visible(rect) {
            return;
        }
        let m3 = &self.palette.m3;
        ui.painter().rect(
            rect,
            f32::from(radius::MD),
            rgb(m3.surface_container_low),
            Stroke::new(1.0, rgb(m3.outline_variant)),
            StrokeKind::Inside,
        );
        let ink = rgb(m3.on_surface);
        let left = rect.left() + LANE_PADDING - 10.0;
        let width = rect.right() - LANE_PADDING - left;
        let font = label_font(ui.ctx(), text_size::LARGE);
        let name = elided_galley(ui, &one_line(&project.name), font, ink, width);
        let baseline = rect.top() + 24.0;
        let at = pos2(left, baseline - name.size().y / 2.0);
        let after = at.x + name.size().x + 8.0;
        ui.painter().galley(at, name, ink);
        if let Some(remote) = &project.remote {
            let ink = rgb(m3.on_surface_variant);
            let font = FontId::proportional(text_size::SMALL);
            let room = rect.right() - LANE_PADDING - after;
            let remote = elided_galley(ui, &one_line(remote), font, ink, room);
            let at = pos2(after, baseline - remote.size().y / 2.0 + 1.0);
            ui.painter().galley(at, remote, ink);
        }
    }

    /// Draw all lines, the ones along which work goes on over the others, but not
    /// one that an event of `events` runs along.
    fn lines(&mut self, ui: &egui::Ui, events: &[ShownEvent]) {
        let layout = self.layout;
        let is_taken = |line: &Line| {
            self.slide.is_none()
                && line.kind == LineKind::Opened
                && events.iter().any(|ShownEvent { event, .. }| {
                    let (from, to) = (&line.from, &line.to);
                    matches!(from, CardId::Session(id) if *id == event.session_id)
                        && matches!(to, CardId::Request(key) if Some(key) == event.request.as_ref())
                })
        };
        let taken: Vec<bool> = layout.lines.iter().map(is_taken).collect();
        // Several lines of a session share their start: one label says it.
        let mut labelled = HashSet::new();
        for is_live in [false, true] {
            for (line, is_taken) in layout.lines.iter().zip(&taken) {
                if line.is_live != is_live || *is_taken {
                    continue;
                }
                let bounds = Rect::from_points(&line.points).expand(DOT);
                if !ui.is_rect_visible(bounds) {
                    continue;
                }
                let is_sliding = self.slide.is_some()
                    && (self.is_sliding(&line.from) || self.is_sliding(&line.to));
                // A line goes to where its cards will be, so it comes with them.
                let opacity = if is_sliding { self.slid } else { 1.0 };
                self.line(ui, line, opacity);
                if line.kind != LineKind::Opened || labelled.insert(&line.from) {
                    self.line_label(ui, line, opacity);
                }
            }
        }
    }

    /// Draw one line with its arrow head and its dots.
    fn line(&mut self, ui: &egui::Ui, line: &Line, opacity: f32) {
        let m3 = &self.palette.m3;
        let colour = match line.kind {
            LineKind::Opened | LineKind::Agent if line.is_live => rgb(m3.primary),
            LineKind::Opened | LineKind::Agent => rgb(m3.outline),
            LineKind::ForkedFrom => rgb(m3.on_surface_variant),
            LineKind::WaitsFor => self.palette.done,
        }
        .gamma_multiply(opacity);
        let width = match line.kind {
            LineKind::Agent => THIN_LINE,
            LineKind::Opened | LineKind::ForkedFrom | LineKind::WaitsFor => LINE,
        };
        let stroke = Stroke::new(width, colour);
        if line.kind == LineKind::ForkedFrom {
            let dashes = Shape::dashed_line(&line.points, stroke, DASH, DASH_GAP);
            ui.painter().extend(dashes);
        } else {
            ui.painter().line(line.points.clone(), stroke);
        }
        arrow_head(ui, &line.points, stroke);
        if line.is_live && self.moment.has_motion {
            self.dots(ui, &line.points, colour);
        }
    }

    /// Draw the dots that run along `points`.
    fn dots(&mut self, ui: &egui::Ui, points: &[Pos2], colour: Color32) {
        self.moves = true;
        let phase = self.phase(DOT_PERIOD);
        for dot in 0..DOTS {
            let far = (phase + dot as f32 / DOTS as f32).fract();
            if let Some(at) = point_along(points, far) {
                ui.painter().circle_filled(at, DOT, colour);
            }
        }
    }

    /// Say what `line` is, where there is room for it.
    fn line_label(&self, ui: &egui::Ui, line: &Line, opacity: f32) {
        let text = match line.kind {
            LineKind::Agent => return,
            LineKind::Opened => "opened",
            LineKind::ForkedFrom => "forked from",
            LineKind::WaitsFor => "waits for",
        };
        let ink = rgb(self.palette.m3.on_surface_variant).gamma_multiply(opacity);
        let font = FontId::proportional(text_size::SMALL);
        let label = text_galley(ui, text, font, ink);
        let room = label.size() + 2.0 * LABEL_ROOM;
        // A line that has to go around the cards has its level parts between
        // two of them, and its upright ones where there is no room for a word.
        let is_straight = line.points.len() == 2;
        let part = line.points.windows(2).filter_map(|ends| {
            let [from, to] = [ends[0], ends[1]];
            let is_level = (from.y - to.y).abs() < 0.5;
            let length = from.distance(to);
            let needed = DASH.mul_add(2.0, if is_level { room.x } else { room.y });
            ((is_level || is_straight) && length >= needed).then_some((length, from.lerp(to, 0.5)))
        });
        let part = if line.kind == LineKind::Opened {
            // The first part is the one all lines of the session share.
            part.take(1).next()
        } else {
            part.max_by(|a, b| a.0.total_cmp(&b.0))
        };
        let Some((_, middle)) = part else {
            return;
        };
        let behind = rgb(self.palette.m3.surface_container_low);
        let rect = Rect::from_center_size(middle, room);
        ui.painter().rect_filled(rect, 0.0, behind);
        ui.painter().galley(rect.min + LABEL_ROOM, label, ink);
    }

    /// Draw one card with `add`, which says what it is called, in an id of its
    /// own, and see to the keyboard.
    fn card<R>(
        &mut self,
        ui: &mut egui::Ui,
        id: &CardId,
        add: impl FnOnce(&mut egui::Ui) -> (R, Vec<Response>),
    ) -> R {
        let own = UiBuilder::new().scope_id(self.slot.with(id));
        let to_window = ui
            .ctx()
            .layer_transform_to_global(ui.layer_id())
            .unwrap_or_default();
        let (drawn, controls) = ui.scope_builder(own, add).inner;
        for control in controls {
            keyboard_owner::register(ui.ctx(), control.id);
            place_node(ui, &control, to_window);
            if control.gained_focus() {
                self.focused = Some(control.rect);
            }
        }
        drawn
    }

    /// The pulse of a card in `tone`, which moves if it can be seen.
    fn pulse(&mut self, ui: &egui::Ui, rect: Rect, tone: MapTone, has_glow: bool) -> f32 {
        let moves = tone == MapTone::Working || (tone == MapTone::Waiting && has_glow);
        if !moves || !self.moment.has_motion || !ui.is_rect_visible(rect) {
            return 0.0;
        }
        self.moves = true;
        self.phase(PULSE_PERIOD)
    }

    /// Draw the card of `session` with those below it.
    fn session(
        &mut self,
        ui: &mut egui::Ui,
        places: &HashMap<&CardId, Rect>,
        session: &MapSession,
    ) {
        let id = CardId::Session(session.id.clone());
        if let Some(place) = places.get(&id) {
            let State { words, icon, tone } = words::session_state(session, self.moment.now);
            let rect = self.at(&id, *place);
            let pulse = self.pulse(ui, rect, tone, true);
            let palette = self.palette;
            self.card(ui, &id, |ui| {
                let card = MapCard {
                    title: &session.title,
                    detail: session.branch.as_deref().unwrap_or_default(),
                    state: &words,
                    icon,
                    tone,
                    is_small: false,
                    is_round: false,
                    action: None,
                };
                ((), vec![map_card(ui, palette, rect, &card, pulse).card])
            });
        }
        if let Some(run) = &session.loop_run {
            let words = words::loop_words(run, session.work);
            let id = CardId::Loop(session.id.clone());
            let pressed = self.run(ui, places, &id, &words, &[]);
            if pressed == Some(ACKNOWLEDGED) {
                let id = session.id.clone();
                self.action = Some(MapAction::Acknowledge(RunKind::Loop, id));
            }
        }
        if let Some(run) = &session.spec_run {
            let words = words::spec_words(run, session.work);
            let id = CardId::Spec(session.id.clone());
            let pressed = self.run(ui, places, &id, &words, &run.tasks);
            let session_id = session.id.clone();
            self.action = match pressed {
                Some(ACKNOWLEDGED) => Some(MapAction::Acknowledge(RunKind::Spec, session_id)),
                Some(_) => Some(MapAction::Coverage {
                    session_id,
                    spec_id: run.spec_id.clone(),
                }),
                None => self.action.take(),
            };
            debug_assert!(
                words.has_ended
                    || matches!(run.state, SpecRunState::Running | SpecRunState::Paused)
            );
        }
        for agent in &session.agents {
            self.agent(ui, places, agent);
        }
    }

    /// Draw the card of a run, with the `tasks` of a spec in its tooltip.
    /// Returns the label of the button that was pressed.
    fn run(
        &mut self,
        ui: &mut egui::Ui,
        places: &HashMap<&CardId, Rect>,
        id: &CardId,
        run: &Run,
        tasks: &[SpecTaskRow],
    ) -> Option<&'static str> {
        let rect = self.at(id, *places.get(id)?);
        let pulse = self.pulse(ui, rect, run.tone, false);
        let coverage = RunAction {
            label: CHECK_COVERAGE,
            icon: None,
            is_outlined: true,
        };
        let acknowledged = RunAction {
            label: ACKNOWLEDGED,
            icon: Some(Icon::Check),
            is_outlined: false,
        };
        let actions: &[RunAction<'static>] = match id {
            CardId::Spec(_) if run.has_ended => &[coverage, acknowledged],
            CardId::Loop(_) if run.has_ended => &[acknowledged],
            CardId::Spec(_)
            | CardId::Loop(_)
            | CardId::Session(_)
            | CardId::Agent(_)
            | CardId::Request(_) => &[],
        };
        let palette = self.palette;
        let (card, pressed) = self.card(ui, id, |ui| {
            let card = RunCard {
                title: &run.title,
                detail: &run.detail,
                progress: run.progress,
                facts: &run.facts,
                tone: run.tone,
                actions,
            };
            let drawn = run_card(ui, palette, rect, &card, pulse);
            let mut buttons = drawn.actions.iter().zip(actions);
            let pressed = buttons.find(|(button, _)| button.clicked());
            let pressed = pressed.map(|(_, action)| action.label);
            let mut controls = vec![drawn.card.clone()];
            controls.extend(drawn.actions);
            ((drawn.card, pressed), controls)
        });
        run_tooltip(ui, palette, &card, &run.tip, tasks);
        pressed
    }

    /// Draw the card of `agent`.
    fn agent(&mut self, ui: &mut egui::Ui, places: &HashMap<&CardId, Rect>, agent: &MapAgent) {
        let id = CardId::Agent(agent.key.clone());
        let Some(place) = places.get(&id) else {
            return;
        };
        let State { words, icon, tone } = words::agent_state(agent);
        let rect = self.at(&id, *place);
        let pulse = self.pulse(ui, rect, tone, false);
        let palette = self.palette;
        self.card(ui, &id, |ui| {
            let card = MapCard {
                title: &agent.name,
                detail: "",
                state: &words,
                icon,
                tone,
                is_small: true,
                is_round: false,
                action: None,
            };
            ((), vec![map_card(ui, palette, rect, &card, pulse).card])
        });
    }

    /// Draw the card of `request`, which opens it in the browser.
    fn request(
        &mut self,
        ui: &mut egui::Ui,
        places: &HashMap<&CardId, Rect>,
        request: &MapRequest,
    ) {
        let id = CardId::Request(request.key.clone());
        let Some(place) = places.get(&id) else {
            return;
        };
        let State { words, icon, tone } = words::request_state(request);
        let rect = self.at(&id, *place);
        let pulse = self.pulse(ui, rect, tone, false);
        let palette = self.palette;
        let card = self.card(ui, &id, |ui| {
            let title = format!("#{} {}", request.key.2, request.title);
            let card = MapCard {
                title: &title,
                detail: &request.detail,
                state: &words,
                icon,
                tone,
                is_small: false,
                is_round: true,
                action: None,
            };
            let card = map_card(ui, palette, rect, &card, pulse).card;
            (card.clone(), vec![card])
        });
        if card.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            self.action = Some(MapAction::Open(request.url.clone()));
        }
    }

    /// Draw what has just happened, the newest event of each session: its pulse,
    /// the outlines of its cards and its label.
    fn events(
        &mut self,
        ui: &mut egui::Ui,
        places: &HashMap<&CardId, Rect>,
        events: &[ShownEvent],
    ) {
        let colour = self.palette.info;
        let mut told = HashSet::new();
        for ShownEvent { event, .. } in events {
            let session = CardId::Session(event.session_id.clone());
            let Some(place) = places.get(&session) else {
                continue;
            };
            if !told.insert(&event.session_id) {
                continue;
            }
            let card = self.at(&session, *place);
            outline(ui, card, radius::MD, colour);
            if let Some(key) = &event.request {
                let request = CardId::Request(key.clone());
                if let Some(place) = places.get(&request) {
                    outline(ui, self.at(&request, *place), radius::LG, colour);
                }
                let line = self.layout.lines.iter().find(|line| {
                    line.kind == LineKind::Opened && line.from == session && line.to == request
                });
                if let Some(line) = line.filter(|_| self.slide.is_none()) {
                    let points: Vec<Pos2> = line.points.iter().rev().copied().collect();
                    let stroke = Stroke::new(EVENT_LINE, colour);
                    ui.painter().line(points.clone(), stroke);
                    arrow_head(ui, &points, stroke);
                    if self.moment.has_motion {
                        self.dots(ui, &points, colour);
                    }
                }
            }
            self.event_label(ui, event, card);
        }
    }

    /// Draw the label of `event` above the `card` of its session.
    fn event_label(&self, ui: &mut egui::Ui, event: &MapEvent, card: Rect) {
        let mut text = one_line(&event.text);
        if let Some(outcome) = words::outcome(event.outcome) {
            text = format!("{text}: {outcome}");
        }
        let fill = self.palette.info;
        let ink = readable_text(fill, rgb(self.palette.m3.surface));
        let font = label_font(ui.ctx(), text_size::BODY - 1.0);
        let label = text_galley(ui, &text, font, ink);
        let size = label.size() + 2.0 * EVENT_PADDING;
        let at = pos2(card.right(), card.top() - EVENT_GAP);
        // Centred on the gap to the requests, but not left of its own card.
        let left = (at.x - size.x / 2.0).max(card.left());
        let rect = Rect::from_min_size(pos2(left, at.y - size.y), size);
        let own = UiBuilder::new().scope_id(self.slot.with(("event", event.nr)));
        ui.scope_builder(own, |ui| {
            let response = ui.allocate_rect(rect, Sense::hover());
            response.widget_info(|| WidgetInfo::labeled(Role::Status, true, &text));
        });
        let corner = CornerRadius::same(radius::SM);
        ui.painter().rect_filled(rect, corner, fill);
        ui.painter().galley(rect.min + EVENT_PADDING, label, ink);
    }
}

/// The label of the button that takes the card of an ended run away.
const ACKNOWLEDGED: &str = "Acknowledged";

/// The label of the button that shows what an ended spec run covers.
const CHECK_COVERAGE: &str = "Check coverage";

/// Draw an outline around a card that something has just happened to.
fn outline(ui: &egui::Ui, card: Rect, corner: u8, colour: Color32) {
    let corner = CornerRadius::same(corner);
    ui.painter()
        .rect_stroke(card, corner, Stroke::new(1.5, colour), StrokeKind::Inside);
    let soft = Stroke::new(OUTLINE, colour.gamma_multiply(0.25));
    ui.painter()
        .rect_stroke(card, corner, soft, StrokeKind::Outside);
}

/// Draw the arrow head at the end of `points`.
fn arrow_head(ui: &egui::Ui, points: &[Pos2], stroke: Stroke) {
    if let [.., before, tip] = points {
        draw_arrow(ui, *tip, (*before - *tip).normalized(), stroke);
    }
}

/// The point `far` along `points`, 0 to 1.
fn point_along(points: &[Pos2], far: f32) -> Option<Pos2> {
    let parts = || points.windows(2).map(|ends| (ends[0], ends[1]));
    let mut left = far * parts().map(|(from, to)| from.distance(to)).sum::<f32>();
    for (from, to) in parts() {
        let length = from.distance(to);
        if left <= length && length > 0.0 {
            return Some(from.lerp(to, left / length));
        }
        left -= length;
    }
    points.last().copied()
}

/// Show all there is to say about a run while the pointer rests on its `card`,
/// or while that has the keyboard.
fn run_tooltip(
    ui: &egui::Ui,
    palette: &Palette,
    card: &Response,
    tip: &RowTip,
    tasks: &[SpecTaskRow],
) {
    let ctx = ui.ctx();
    let pointer = ctx.pointer_latest_pos().filter(|_| card.hovered());
    let anchor = match pointer {
        Some(at) if rested_for_tooltip(ctx) => at + vec2(12.0, 16.0),
        None if card.has_focus() => {
            let to_window = ctx.layer_transform_to_global(ui.layer_id());
            // Clear of the focus ring.
            to_window.unwrap_or_default() * card.rect.left_bottom() + vec2(0.0, 8.0)
        }
        Some(_) | None => return,
    };
    let id = Id::unique("codemason_session_map_tip");
    card_surface(ctx, id, tip, anchor, palette, false, |ui| {
        if !tasks.is_empty() {
            card_divider(ui, palette);
            task_list(ui, palette, tasks);
        }
    });
}

/// List `tasks` with their states, in as many columns as the window's height
/// asks for.
fn task_list(ui: &mut egui::Ui, palette: &Palette, tasks: &[SpecTaskRow]) {
    let room = ui.ctx().content_rect().height() - TIP_ROOM;
    let rows = ((room / TASK_ROW) as usize).max(4);
    let width = if tasks.len() > rows {
        ui.spacing().tooltip_width * 0.75
    } else {
        ui.available_width()
    };
    let ink = rgb(palette.m3.on_surface);
    let muted = rgb(palette.m3.on_surface_variant);
    ui.horizontal_top(|ui| {
        for column in tasks.chunks(rows) {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for task in column {
                    let text = format!("{} {}", task.id, one_line(&task.title));
                    let state = task.state.label();
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(width, TASK_ROW - 2.0), Sense::hover());
                    let name = format!("{text}: {state}");
                    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &name));
                    let small = FontId::proportional(text_size::SMALL);
                    let tone = match task.state {
                        SpecTaskState::Done => muted,
                        SpecTaskState::Current | SpecTaskState::Pending => ink,
                    };
                    let state = ui.painter().text(
                        rect.right_center(),
                        Align2::RIGHT_CENTER,
                        state,
                        small.clone(),
                        muted,
                    );
                    let room = state.left() - 8.0 - rect.left();
                    let text = elided_galley(ui, &text, small, tone, room);
                    let at = rect.left_center() - vec2(0.0, text.size().y / 2.0);
                    ui.painter().galley(at, text, tone);
                }
            });
        }
    });
}
