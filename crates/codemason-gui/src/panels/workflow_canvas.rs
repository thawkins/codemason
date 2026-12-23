//! The canvas of the workflow panes: every step of a graph as a card, and the
//! links between them.
//!
//! A person pans and zooms it in an [`egui::Scene`]. It is fitted into the pane
//! when a workflow is first shown and on request, never because it was read
//! again, so reading it does not move what someone looks at. Selecting a step
//! whose card is out of view moves the view just enough to show it.
//!
//! With [`Canvas::exits`] a person also changes the graph: drags a card to
//! another place, drags an exit of the selected step, which are ports below its
//! card, to a card, and selects a link. The canvas changes nothing itself; it
//! reports a [`CanvasEvent`], a drag once, when it is released. While a card is
//! dragged only its own links follow it, as plain curves.
//!
//! How the links run is worked out once per graph ([`Routes`]) and kept in egui
//! memory with the view. A link is a curve from the right edge of a card to the
//! left edge of the next one. When another card is in its way it runs around
//! it instead ([`Lanes`]): out of its card, along a lane, and down or up into
//! the other card. A repeat link is dashed and runs below.
//!
//! There is no limit to the links of one step, but there is to the lines that
//! fit beside a card. So links that lead to the same step, or that leave the
//! same step on the same exit, share a line where they run together. Lines join
//! and part with a slanted corner in the direction of the arrow, and cross at a
//! right angle otherwise. The label of a link that runs around others is where
//! it turns into its lane; links that share that turn share the label.
//!
//! The columns that the program arranges have free room between them, so there
//! a link always finds a way around. With saved positions the ways that are
//! tried can all be blocked; only then does a link stay a curve behind cards.
//!
//! Dependencies: `egui`, `codemason-app-core` for the graph, and
//! [`crate::material::step_card`].

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use codemason_app_core::workflow_pane::{Exit, Graph, GraphLink, Link};
use egui::accesskit::Affine;
use egui::emath::TSTransform;
use egui::epaint::CubicBezierShape;
use egui::{
    Color32, CursorIcon, Event, FontId, Id, Key, LayerId, PointerButton, Pos2, Rangef, Rect,
    Response, Scene, Sense, Shape, Stroke, StrokeKind, UiBuilder, Vec2,
};

use super::keyboard_owner;
use crate::material::step_card::{SIZE, StepCard, exit_port, exit_port_size, step_card};
use crate::material::text_galley;
use crate::metrics::{radius, space, text_size};
use crate::palette::{Palette, rgb};

/// The zoom a person can choose. A graph that does not fit at the lower end
/// can be zoomed out until it does.
const ZOOM: Rangef = Rangef { min: 0.1, max: 1.5 };

/// Room kept around the graph when it is fitted, and around a card that is
/// brought into view.
const MARGIN: f32 = 24.0;

/// Length and half width of an arrow head.
const ARROW: Vec2 = Vec2::new(8.0, 4.0);

/// How far a lane is from the cards, and from the next lane.
const LANE: f32 = 20.0;

/// How far beside its card a link that runs around others can turn. All of it
/// fits between two columns.
const TURN: Rangef = Rangef {
    min: 14.0,
    max: 54.0,
};

/// How far below its card a repeat link can run, or above it another link. All
/// of it fits between two rows, with a label on the line.
const BAND: Rangef = Rangef {
    min: 10.0,
    max: 40.0,
};

/// How far apart lines beside each other are: the first of these at which
/// there is still a free place.
const GAPS: [f32; 5] = [8.0, 4.0, 2.0, 1.0, 0.5];

/// How much of a corner is cut off where a link turns.
const CORNER: f32 = 6.0;

/// How many straight pieces a curve is taken as when looking for cards on it.
const PIECES: u8 = 64;

/// How far a repeat link leaves and arrives beside the middle of its card.
const LANE_PORT: f32 = 30.0;

/// Dash and gap of a repeat link.
const DASH: f32 = 5.0;

/// The most dashes in one repeat link; a very long one gets longer dashes.
const MAX_DASHES: f32 = 400.0;

/// How many places above and below its link are tried for a label.
const LABEL_TRIES: i16 = 60;

/// How far along its lane the label of a link can be.
const LABEL_REACH: f32 = 200.0;

/// Width of a link, of the selected link, and of the line from an exit that is
/// dragged.
const LINE: f32 = 1.5;
const SELECTED_LINE: f32 = 3.0;

/// How far from a link a click still selects it, in points of the screen.
const REACH: f32 = 6.0;

/// How much nearer one line must be than another, to not count as shared.
const SAME_LINE: f32 = 0.1;

/// Gap between a card and its exits, and between two exits.
const PORT_GAP: f32 = 4.0;

/// Width of the ring around the card that an exit would be dropped on, and its
/// gap to the card.
const RING: f32 = 3.0;

/// What a canvas shows.
#[derive(Debug)]
pub struct Canvas<'a> {
    /// The name of the pane. Each pane keeps its own view under it, so two
    /// canvases that are visible at the same time need two names.
    pub slot: &'static str,
    /// What is shown: a run id or a file path. The graph is fitted into the
    /// pane when this changes.
    pub shown: &'a str,
    /// The positions of the steps and the links between them.
    pub graph: &'a Graph,
    /// The card of each step, by step id. A later card is over an earlier one.
    pub cards: Vec<(&'a str, StepCard<'a>)>,
    /// Id of the selected step.
    pub selected: Option<&'a str>,
    /// The selected link.
    pub selected_link: Option<&'a Link>,
    /// Whether the person asked to see the whole graph.
    pub fit: bool,
    /// The exits of the selected step; `None` is view-only. A canvas that can be
    /// changed but has no step selected has no exits: `Some(&[])`.
    pub exits: Option<&'a [Exit]>,
}

/// What a person did on a canvas.
#[derive(Debug, Clone, PartialEq)]
pub enum CanvasEvent {
    /// Pressed the card of the step with this id.
    Select(String),
    /// Pressed this link.
    SelectLink(Link),
    /// Pressed the background, or a repeat, which is no [`Link`].
    SelectNothing,
    /// Dragged a card to another place.
    Move {
        /// Id of the step.
        id: String,
        /// Where the card is now, in the points of the graph.
        to: [f64; 2],
    },
    /// Dragged an exit of a step to a card.
    Connect {
        /// Id of the step the exit belongs to.
        from: String,
        /// The exit.
        on: Exit,
        /// Id of the step whose card it was dropped on.
        to: String,
    },
}

/// How a link runs.
#[derive(Debug, Clone)]
enum Path {
    /// From the right edge of a card to the left edge of another.
    Curve([Pos2; 4]),
    /// From the right edge of a card around others to the left edge of another.
    Around(Vec<Pos2>),
    /// From the bottom of a card to the bottom of an earlier one.
    Lane(Vec<Pos2>),
}

/// How a link of the graph runs, with its label.
#[derive(Debug, Clone)]
struct Route {
    path: Path,
    link: GraphLink,
    /// Where the label is; `None` when a link with the same start has it.
    label_rect: Option<Rect>,
}

/// Where everything of one graph is, in the graph's own points.
#[derive(Debug)]
struct Routes {
    /// The graph this was worked out for.
    graph: Graph,
    /// The cards, by step id.
    cards: BTreeMap<String, Rect>,
    links: Vec<Route>,
    /// Everything that is drawn.
    bounds: Rect,
}

/// What stays between frames.
#[derive(Debug, Clone)]
struct View {
    /// The run or file the graph belongs to.
    shown: String,
    routes: Arc<Routes>,
    /// The part of the graph that is shown.
    scene: Rect,
    /// The size of the area it is shown in.
    outer: Vec2,
    /// Whether nobody has moved the view since it was fitted.
    fitted: bool,
    /// The selected step the view was last moved for.
    revealed: Option<String>,
    /// The drag that is under way.
    drag: Option<Drag>,
}

/// What a person holds with the pointer.
#[derive(Debug, Clone)]
enum Held {
    /// The card of a step.
    Card {
        id: String,
        /// Where on the card it is held, from its corner.
        grab: Vec2,
    },
    /// An exit of a step.
    Exit { from: String, on: Exit },
}

/// A drag of a card or an exit.
#[derive(Debug, Clone)]
struct Drag {
    held: Held,
    /// The egui id of the card or the port.
    widget: Id,
    /// Where it was pressed, in the window.
    pressed: Pos2,
    /// Where the pointer is, in the window.
    at: Pos2,
    /// Whether the pointer has moved too far for a click.
    moved: bool,
}

/// How far a drag has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Progress {
    /// It goes on.
    Held,
    /// It was released in this frame.
    Released,
    /// There is none, or it was abandoned.
    None,
}

/// The egui memory slot of the card that has the keyboard in the pane `slot`.
fn focused_slot(slot: &'static str) -> Id {
    Id::unique(("codemason_workflow_canvas_focused", slot))
}

/// The card that had the keyboard when a canvas was last drawn.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `slot` - the canvas's [`Canvas::slot`].
///
/// # Returns
///
/// The egui id of the card, or `None` when no card had the keyboard.
pub fn focused_card(ctx: &egui::Context, slot: &'static str) -> Option<Id> {
    ctx.data(|d| d.get_temp(focused_slot(slot)))
}

/// Draw a workflow's graph, filling `ui`.
///
/// # Arguments
///
/// * `ui` - the ui to fill.
/// * `palette` - the colours.
/// * `canvas` - what to show.
///
/// # Returns
///
/// What the person did, if anything.
pub fn canvas(ui: &mut egui::Ui, palette: &Palette, canvas: &Canvas<'_>) -> Option<CanvasEvent> {
    let (graph, selected) = (canvas.graph, canvas.selected);
    let area = ui.available_rect_before_wrap();
    let outer = area.size().max(Vec2::splat(1.0));
    let background = rgb(palette.m3.surface);
    ui.painter().rect(
        area,
        f32::from(radius::MD),
        background,
        Stroke::new(1.0, rgb(palette.m3.outline_variant)),
        StrokeKind::Inside,
    );

    let slot = Id::unique(("codemason_workflow_canvas", canvas.slot));
    let kept = ui
        .data(|d| d.get_temp::<View>(slot))
        .filter(|view| view.shown == canvas.shown);
    let mut view = kept.unwrap_or_else(|| View {
        shown: canvas.shown.to_string(),
        routes: Arc::new(Routes::new(ui, graph)),
        scene: Rect::ZERO,
        outer,
        fitted: true,
        revealed: None,
        drag: None,
    });
    if view.routes.graph != *graph {
        // The same workflow after an edit: everything else stays in its place.
        view.routes = Arc::new(Routes::new(ui, graph));
        view.fitted = false;
    }
    let routes = Arc::clone(&view.routes);
    let whole = Rect::from_center_size(routes.bounds.center(), routes.bounds.size().max(outer));
    view.fitted |= canvas.fit;
    if view.fitted {
        view.scene = whole;
    } else if view.outer != outer {
        // A pane of another size shows more or less at the same zoom.
        let size = view.scene.size() * outer / view.outer;
        view.scene = Rect::from_center_size(view.scene.center(), size);
    }
    view.outer = outer;
    let ports = ports_below(ui, canvas, &routes);
    let content = Content {
        palette,
        canvas,
        routes: &routes,
        ports: &ports,
        area: area.intersect(ui.clip_rect()),
        layer: ui.layer_id(),
        slot,
    };
    if view.revealed.as_deref() != selected {
        view.revealed = selected.map(str::to_string);
        if let Some((id, card)) = selected.and_then(|id| Some((id, routes.cards.get(id)?))) {
            view.reveal(content.with_ports(id, *card));
        }
    }

    let fitting = (outer / whole.size()).min_elem();
    let zoom = Rangef::new(ZOOM.min.min(fitting), ZOOM.max);
    let before = view.scene;
    let drag = view.drag.take();
    // Ids that depend on nothing drawn before them: a card that is dragged or
    // has the keyboard stays the same one when a step is added.
    let own = UiBuilder::new().scope_id(slot);
    let scene = Scene::new().zoom_range(zoom);
    let drawn = ui
        .scope_builder(own, |ui| {
            scene.show(ui, &mut view.scene, |ui| content.show(ui, drag))
        })
        .inner;
    let Shown {
        mut event,
        focused,
        keyboard,
        drag,
        pan,
        to_window,
    } = drawn.inner;
    if pan != Vec2::ZERO {
        view.scene = view.scene.translate(-pan);
        ui.ctx().request_repaint();
    }
    view.fitted &= view.scene == before;
    if let Some(drag) = &drag {
        UnderWay::record(ui.ctx(), drag.widget);
    }
    view.drag = drag;
    if canvas.exits.is_some()
        && event.is_none()
        && drawn.response.clicked_by(PointerButton::Primary)
        && let Some(at) = ui.input(|i| i.pointer.interact_pos())
    {
        let reach = REACH / to_window.scaling;
        let link = routes.link_at(to_window.inverse() * at, reach, canvas.selected_link);
        event = Some(link.map_or(CanvasEvent::SelectNothing, CanvasEvent::SelectLink));
    }
    if let Some(card) = focused {
        ui.scroll_to_rect(area, None);
        if view.reveal(card) {
            ui.ctx().request_repaint();
        }
    }
    // The wheel has moved the graph; it must not scroll the pane as well.
    if drawn.response.contains_pointer() {
        ui.input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO);
    }
    ui.data_mut(|d| {
        d.insert_temp(slot, view);
        if let Some(card) = keyboard {
            d.insert_temp(focused_slot(canvas.slot), card);
        } else {
            d.remove::<Id>(focused_slot(canvas.slot));
        }
    });
    event
}

/// What is drawn in the scene of a canvas.
struct Content<'a> {
    palette: &'a Palette,
    canvas: &'a Canvas<'a>,
    routes: &'a Routes,
    /// Where the exits of the selected step are, below the place of its card.
    ports: &'a [(Exit, Rect)],
    /// The part of the canvas that is not scrolled away, in the window.
    area: Rect,
    /// The layer the canvas is in. The scene has one of its own, right above
    /// it, that egui does not report as being at a place.
    layer: LayerId,
    /// The canvas's own id.
    slot: Id,
}

/// What came of drawing a [`Content`].
struct Shown {
    event: Option<CanvasEvent>,
    /// The card that was reached by keyboard in this frame.
    focused: Option<Rect>,
    /// The egui id of the card that has the keyboard.
    keyboard: Option<Id>,
    /// The drag that goes on or starts.
    drag: Option<Drag>,
    /// How far the graph was panned by its cards and exits, in its own points.
    pan: Vec2,
    /// From the points of the graph to those of the window.
    to_window: TSTransform,
}

impl Content<'_> {
    /// Draw the links, the cards and the exits, and go on with `drag`.
    fn show(&self, ui: &mut egui::Ui, mut drag: Option<Drag>) -> Shown {
        let (canvas, routes) = (self.canvas, self.routes);
        let to_window = ui
            .ctx()
            .layer_transform_to_global(ui.layer_id())
            .unwrap_or_default();
        let progress = (drag.as_mut()).map_or(Progress::None, |d| d.follow(ui, canvas, routes));
        if progress == Progress::None {
            drag = None;
        }
        let moved = drag.as_ref().and_then(|drag| drag.card(to_window));
        let target = (drag.as_ref())
            .filter(|drag| self.is_seen(ui, drag.at))
            .and_then(|drag| drag.target(canvas, routes, to_window));
        let mut shown = Shown {
            event: (drag.as_ref())
                .filter(|_| progress == Progress::Released)
                .and_then(|drag| drag.event(canvas, routes, moved, target)),
            focused: None,
            keyboard: None,
            drag: None,
            pan: Vec2::ZERO,
            to_window,
        };

        routes.draw(ui, self.palette, canvas.selected_link, moved);
        self.show_cards(ui, moved, &mut shown);
        self.show_ports(ui, moved, &mut shown);
        if shown.drag.is_some() {
            // What follows the pointer is drawn from the next frame on.
            ui.ctx().request_repaint();
        }
        if progress == Progress::Held
            && let Some(drag) = &drag
        {
            drag.draw(ui, self.palette, self.ports, target, routes, to_window);
            shown.drag = Some(drag.clone());
        }
        shown
    }

    /// Whether the canvas is what a person sees at `at` in the window: nothing
    /// floats over it there, and it is not scrolled away.
    fn is_seen(&self, ui: &egui::Ui, at: Pos2) -> bool {
        self.area.contains(at) && ui.ctx().layer_id_at(at) == Some(self.layer)
    }

    /// Draw the cards, the one that is `moved` over the others.
    fn show_cards(&self, ui: &mut egui::Ui, moved: Option<(&str, Rect)>, shown: &mut Shown) {
        let is_moved = |id: &str| moved.is_some_and(|(step, _)| step == id);
        let cards = self.canvas.cards.iter();
        let still = cards.clone().filter(|(id, _)| !is_moved(id));
        for (id, card) in still.chain(cards.filter(|(id, _)| is_moved(id))) {
            let Some(place) = self.routes.cards.get(*id) else {
                continue;
            };
            let rect = moved.filter(|_| is_moved(id)).map_or(*place, |(_, at)| at);
            let own = UiBuilder::new().scope_id(self.slot.with(("card", *id)));
            let mut response = ui
                .scope_builder(own, |ui| step_card(ui, self.palette, rect, card))
                .inner;
            if self.canvas.exits.is_some() {
                response = response.interact(Sense::DRAG);
            }
            if response.enabled() {
                keyboard_owner::register(ui.ctx(), response.id);
                if response.has_focus() {
                    shown.keyboard = Some(response.id);
                }
            }
            place_node(ui, &response, shown.to_window);
            if response.clicked() {
                shown.event = Some(CanvasEvent::Select((*id).to_string()));
            }
            if response.gained_focus() {
                shown.focused = Some(self.with_ports(id, *place));
            }
            let grab = |pressed| Held::Card {
                id: (*id).to_string(),
                grab: shown.to_window.inverse() * pressed - rect.min,
            };
            if let Some(drag) = Drag::start(ui, &response, grab) {
                shown.drag = Some(drag);
            }
            shown.pan += pan_by(&response);
        }
    }

    /// Draw the exits of the selected step below its card, also while that is
    /// `moved`.
    fn show_ports(&self, ui: &mut egui::Ui, moved: Option<(&str, Rect)>, shown: &mut Shown) {
        let Some(from) = self.canvas.selected else {
            return;
        };
        let shift = moved
            .filter(|(step, _)| *step == from)
            .and_then(|(_, at)| Some(at.min - self.routes.cards.get(from)?.min))
            .unwrap_or_default();
        for (exit, port) in self.ports {
            let own = UiBuilder::new().scope_id(self.slot.with(("exit", exit.as_str())));
            let port = port.translate(shift);
            let response = ui
                .scope_builder(own, |ui| exit_port(ui, self.palette, port, exit.as_str()))
                .inner;
            place_node(ui, &response, shown.to_window);
            let held = |_| Held::Exit {
                from: from.to_string(),
                on: *exit,
            };
            if let Some(drag) = Drag::start(ui, &response, held) {
                shown.drag = Some(drag);
            }
            shown.pan += pan_by(&response);
        }
    }

    /// The room of the `card` of the step `id` with its exits, which come into
    /// view with it.
    fn with_ports(&self, id: &str, card: Rect) -> Rect {
        let own = self
            .ports
            .iter()
            .filter(|_| self.canvas.selected == Some(id));
        own.fold(card, |all, (_, port)| all.union(*port))
    }
}

/// How far `response` pans the graph in this frame. Only the primary button drags
/// a card or an exit; the others pan there as they do on the background.
fn pan_by(response: &Response) -> Vec2 {
    let is_panned = response.sense.senses_drag()
        && !response.dragged_by(PointerButton::Primary)
        && response.dragged();
    if is_panned {
        response.drag_delta()
    } else {
        Vec2::ZERO
    }
}

/// Tell assistive technology where a control of the scene is: egui leaves the
/// zoom and pan out, and it would look for the control elsewhere.
fn place_node(ui: &egui::Ui, response: &Response, to_window: TSTransform) {
    ui.ctx().accesskit_node_builder(response.id, |node| {
        let zoom = f64::from(to_window.scaling);
        node.set_transform(Affine::new([
            zoom,
            0.0,
            0.0,
            zoom,
            f64::from(to_window.translation.x),
            f64::from(to_window.translation.y),
        ]));
    });
}

/// Where the exits of the selected step go: in a row below its card.
fn ports_below(ui: &egui::Ui, canvas: &Canvas<'_>, routes: &Routes) -> Vec<(Exit, Rect)> {
    let card = canvas.selected.and_then(|id| routes.cards.get(id));
    let (Some(card), Some(exits)) = (card, canvas.exits) else {
        return Vec::new();
    };
    let sizes: Vec<Vec2> = (exits.iter())
        .map(|exit| exit_port_size(ui, exit.as_str()))
        .collect();
    let gaps = PORT_GAP * exits.len().saturating_sub(1) as f32;
    let width = sizes.iter().map(|size| size.x).sum::<f32>() + gaps;
    let mut corner = card.center_bottom() + Vec2::new(-width / 2.0, PORT_GAP);
    let places = exits.iter().zip(sizes).map(|(exit, size)| {
        let port = Rect::from_min_size(corner, size);
        corner.x = port.right() + PORT_GAP;
        (*exit, port)
    });
    places.collect()
}

impl Drag {
    /// The drag that starts in this frame on `response`, if one does.
    fn start(ui: &egui::Ui, response: &Response, held: impl FnOnce(Pos2) -> Held) -> Option<Self> {
        if !response.drag_started_by(PointerButton::Primary) {
            return None;
        }
        let pressed = ui.input(|i| i.pointer.press_origin())?;
        Some(Self {
            held: held(pressed),
            widget: response.id,
            pressed,
            at: pressed,
            moved: false,
        })
    }

    /// Follow the pointer in this frame.
    fn follow(&mut self, ui: &egui::Ui, canvas: &Canvas<'_>, routes: &Routes) -> Progress {
        let is_there = match &self.held {
            Held::Card { id, .. } => {
                canvas.exits.is_some()
                    && canvas.cards.iter().any(|(step, _)| step == id)
                    && routes.cards.contains_key(id)
            }
            Held::Exit { from, on } => {
                canvas.selected == Some(from.as_str())
                    && canvas.exits.is_some_and(|exits| exits.contains(on))
                    && routes.cards.contains_key(from)
            }
        };
        if !is_there || !ui.is_enabled() || is_abandoned(ui) {
            return Progress::None;
        }
        if let Some(at) = ui.input(|i| i.pointer.interact_pos()) {
            self.at = at;
            let click = ui.ctx().options(|o| o.input_options.max_click_dist);
            self.moved |= at.distance(self.pressed) > click;
        }
        if ui.ctx().is_being_dragged(self.widget) {
            return Progress::Held;
        }
        let released = ui.ctx().drag_stopped_id() == Some(self.widget)
            && ui.input(|i| i.pointer.button_released(PointerButton::Primary));
        if released {
            Progress::Released
        } else {
            Progress::None
        }
    }

    /// The step whose card is dragged, and where the card is now.
    fn card(&self, to_window: TSTransform) -> Option<(&str, Rect)> {
        match &self.held {
            Held::Card { id, grab } if self.moved => {
                let corner = to_window.inverse() * self.at - *grab;
                Some((id, Rect::from_min_size(corner, SIZE)))
            }
            Held::Card { .. } | Held::Exit { .. } => None,
        }
    }

    /// The step whose card is under the exit that is dragged.
    fn target<'a>(
        &self,
        canvas: &Canvas<'a>,
        routes: &Routes,
        to_window: TSTransform,
    ) -> Option<&'a str> {
        match &self.held {
            Held::Exit { .. } if self.moved => {
                let at = to_window.inverse() * self.at;
                let is_under = |id: &str| routes.cards.get(id).is_some_and(|c| c.contains(at));
                let mut cards = canvas.cards.iter().rev().map(|(id, _)| *id);
                cards.find(|id| is_under(id))
            }
            Held::Exit { .. } | Held::Card { .. } => None,
        }
    }

    /// What its release does, with the card it `moved` or the step whose card is
    /// its `target`.
    fn event(
        &self,
        canvas: &Canvas<'_>,
        routes: &Routes,
        moved: Option<(&str, Rect)>,
        target: Option<&str>,
    ) -> Option<CanvasEvent> {
        match &self.held {
            Held::Card { id, .. } => {
                let Some((_, rect)) = moved else {
                    // egui takes a long press for a drag.
                    return Some(CanvasEvent::Select(id.clone()));
                };
                let by = rect.min - routes.cards.get(id)?.min;
                let from = canvas.graph.positions.get(id)?;
                (by != Vec2::ZERO).then(|| CanvasEvent::Move {
                    id: id.clone(),
                    to: [from[0] + f64::from(by.x), from[1] + f64::from(by.y)],
                })
            }
            Held::Exit { from, on } => target.map(|to| CanvasEvent::Connect {
                from: from.clone(),
                on: *on,
                to: to.to_string(),
            }),
        }
    }

    /// Draw what shows that the drag is under way: for an exit the line to the
    /// pointer and a ring around the card of `target`.
    fn draw(
        &self,
        ui: &egui::Ui,
        palette: &Palette,
        ports: &[(Exit, Rect)],
        target: Option<&str>,
        routes: &Routes,
        to_window: TSTransform,
    ) {
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        let Held::Exit { on, .. } = &self.held else {
            return;
        };
        let Some((_, port)) = ports.iter().find(|(exit, _)| exit == on) else {
            return;
        };
        let colour = rgb(palette.m3.primary);
        if let Some(card) = target.and_then(|id| routes.cards.get(id)) {
            ui.painter().rect_stroke(
                card.expand(RING),
                f32::from(radius::MD) + RING,
                Stroke::new(RING, colour),
                StrokeKind::Outside,
            );
        }
        let (start, tip) = (port.center_bottom(), to_window.inverse() * self.at);
        let line = Stroke::new(SELECTED_LINE, colour);
        ui.painter().line_segment([start, tip], line);
        draw_arrow(ui, tip, (start - tip).normalized(), line);
    }
}

/// What ends a drag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    /// The button was released.
    Release,
    /// Escape was pressed.
    Escape,
    /// The pointer or the window was lost.
    Lost,
}

impl End {
    /// How `event` ends a drag, if it does.
    const fn of(event: &Event) -> Option<Self> {
        match event {
            Event::PointerButton {
                button: PointerButton::Primary,
                pressed: false,
                ..
            } => Some(Self::Release),
            Event::Key {
                key: Key::Escape,
                pressed: true,
                ..
            } => Some(Self::Escape),
            Event::PointerGone | Event::WindowFocused(false) => Some(Self::Lost),
            _ => None,
        }
    }
}

/// Whether a drag was given up in this frame, before a release: with Escape, or
/// because the pointer or the window was lost.
fn is_abandoned(ui: &egui::Ui) -> bool {
    // From the raw events, as [`take_escape`] has consumed the key. A touch
    // screen loses the pointer with every release.
    let end = ui.input(|i| i.raw.events.iter().find_map(End::of));
    matches!(end, Some(End::Escape | End::Lost))
}

/// The drag of a card or an exit that some canvas had when it was last drawn,
/// for [`take_escape`].
#[derive(Debug, Clone, Copy)]
struct UnderWay {
    /// The egui id of the card or the port.
    widget: Id,
    /// The frame it was drawn in.
    frame: u64,
    /// What had the keyboard then.
    focused: Option<Id>,
}

impl UnderWay {
    /// The egui memory slot of the record. There is one pointer, so there is one
    /// drag, whichever canvas it is on.
    fn slot() -> Id {
        Id::unique("codemason_workflow_canvas_drag")
    }

    /// Record that `widget` is dragged in this frame.
    fn record(ctx: &egui::Context, widget: Id) {
        let drag = Self {
            widget,
            frame: ctx.cumulative_frame_nr(),
            focused: ctx.memory(|m| m.focused()),
        };
        ctx.data_mut(|d| d.insert_temp(Self::slot(), drag));
    }
}

/// Take the Escape that ends a drag on a canvas out of the frame's input.
///
/// It would also reach the App, which stops a running turn or closes something.
/// egui takes the focus from everything on Escape; it goes back to what had it,
/// as the key was not meant for that either. Call it before anything else reads
/// the keys.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
pub(crate) fn take_escape(ctx: &egui::Context) {
    let Some(drag) = ctx.data(|d| d.get_temp::<UnderWay>(UnderWay::slot())) else {
        return;
    };
    // A record of an earlier frame is of a drag that has ended, or of a pane that
    // was closed. egui has already ended a drag that ends in this frame.
    let is_held = ctx.is_being_dragged(drag.widget) || ctx.drag_stopped_id() == Some(drag.widget);
    if drag.frame + 1 < ctx.cumulative_frame_nr() || !is_held {
        return;
    }
    let is_taken = ctx.input_mut(|input| {
        // After a release the key has nothing to do with the drag.
        let end =
            (input.events.iter().enumerate()).find_map(|(at, event)| Some((at, End::of(event)?)));
        let Some((at, End::Escape)) = end else {
            return false;
        };
        input.events.remove(at);
        true
    });
    if is_taken && let Some(focused) = drag.focused {
        ctx.memory_mut(|m| m.request_focus(focused));
    }
}

impl View {
    /// Move the view so that `card` is in it. Returns whether it moved.
    fn reveal(&mut self, card: Rect) -> bool {
        let card = card.expand(MARGIN);
        if self.scene.contains_rect(card.shrink(MARGIN)) {
            return false;
        }
        // The near edge wins when the card is larger than the view.
        let shift = |view: Rangef, card: Rangef| {
            if card.min < view.min || card.span() > view.span() {
                card.min - view.min
            } else {
                (card.max - view.max).max(0.0)
            }
        };
        self.scene = self.scene.translate(Vec2::new(
            shift(self.scene.x_range(), card.x_range()),
            shift(self.scene.y_range(), card.y_range()),
        ));
        self.fitted = false;
        true
    }
}

impl Routes {
    /// Work out how the links of `graph` run and where their labels go.
    fn new(ui: &egui::Ui, graph: &Graph) -> Self {
        let cards: BTreeMap<String, Rect> = graph
            .positions
            .iter()
            .map(|(id, at)| {
                let corner = Pos2::new(at[0] as f32, at[1] as f32);
                (id.clone(), Rect::from_min_size(corner, SIZE))
            })
            .collect();
        let mut bounds = cards.values().fold(Rect::NOTHING, |all, r| all.union(*r));
        let ends = |link: &GraphLink| Some((*cards.get(&link.from)?, *cards.get(&link.to)?));
        let curve = |ports: &Ports, index: usize, (from, to): (Rect, Rect)| {
            let start = Pos2::new(from.right(), ports.leave[&index]);
            curve_between(start, Pos2::new(to.left(), ports.arrive[&index]))
        };
        // The links that need a way around go to the top of a card's edge, where
        // they cross no other link of that card on their way up. That moves the
        // others, which can bring one of them behind a card.
        let mut around = BTreeSet::new();
        let ports = loop {
            let ports = Ports::new(graph, &cards, &around);
            let blocked: Vec<usize> = (graph.links.iter().enumerate())
                .filter(|(index, link)| !link.repeat && !around.contains(index))
                .filter_map(|(index, link)| Some((index, ends(link)?)))
                .filter(|(index, ends)| crosses(&curve(&ports, *index, *ends), *ends, &cards))
                .map(|(index, _)| index)
                .collect();
            if blocked.is_empty() {
                break ports;
            }
            around.extend(blocked);
        };

        let mut lanes = Lanes::new(&cards, bounds);
        let detours = around.iter().filter_map(|&index| {
            let link = &graph.links[index];
            let (from, to) = ends(link)?;
            Some(Detour {
                index,
                link,
                from,
                to,
                start: Pos2::new(from.right(), ports.leave[&index]),
                end: Pos2::new(to.left(), ports.arrive[&index]),
            })
        });
        let mut ways = lanes.around(&detours.collect::<Vec<_>>());
        let below = Ports::below(graph, &cards);
        let mut paths = Vec::new();
        for (index, link) in graph.links.iter().enumerate() {
            let Some(ends) = ends(link) else {
                continue;
            };
            let path = if link.repeat {
                Path::Lane(lanes.below(index, ends, below[&index]))
            } else {
                ways.remove(&index)
                    .map_or_else(|| Path::Curve(curve(&ports, index, ends)), Path::Around)
            };
            paths.push((path, link));
        }

        let mut labels: Vec<Rect> = Vec::new();
        let mut links = Vec::new();
        // Where a line that already has its label leaves its card and turns
        // into its lane.
        let mut named = BTreeSet::new();
        for (path, link) in paths {
            bounds = path.points().iter().fold(bounds, |all, at| {
                all.union(Rect::from_center_size(*at, Vec2::ZERO))
            });
            let shown = match &path {
                Path::Around(way) => {
                    let turn = [way[0].x, way[0].y, way[2].x, way[2].y].map(f32::to_bits);
                    named.insert((turn, &link.label))
                }
                Path::Curve(_) | Path::Lane(_) => true,
            };
            let label_rect = shown.then(|| {
                // Only measured here, so it needs no colour.
                let size = label_galley(ui, &link.label, Color32::TRANSPARENT).size();
                let solid: Vec<Rect> = cards.values().chain(&labels).copied().collect();
                let lines = lanes.others(&path);
                place_label(&path, size + Vec2::new(space::XS, 0.0), &solid, &lines)
            });
            if let Some(rect) = label_rect {
                labels.push(rect);
                bounds = bounds.union(rect);
            }
            let path = match path {
                Path::Curve(_) => path,
                Path::Around(way) => Path::Around(lanes.cut_corners(&way)),
                Path::Lane(way) => Path::Lane(lanes.cut_corners(&way)),
            };
            links.push(Route {
                path,
                link: link.clone(),
                label_rect,
            });
        }
        if cards.is_empty() {
            bounds = Rect::from_min_size(Pos2::ZERO, SIZE);
        }
        Self {
            graph: graph.clone(),
            cards,
            links,
            bounds: bounds.expand(MARGIN),
        }
    }

    /// Draw the links, the `selected` one over the others. Those of the card
    /// that is `moved` lead to its new place, without their labels.
    fn draw(
        &self,
        ui: &egui::Ui,
        palette: &Palette,
        selected: Option<&Link>,
        moved: Option<(&str, Rect)>,
    ) {
        let is_selected = |route: &Route| selected.is_some() && route.link().as_ref() == selected;
        let following = |route: &Route| moved.and_then(|card| self.following(&route.link, card));
        for on_top in [false, true] {
            for route in self.links.iter().filter(|r| is_selected(r) == on_top) {
                let path = following(route);
                path.as_ref()
                    .unwrap_or(&route.path)
                    .draw(ui, palette, on_top);
            }
        }
        // After every line, as links that share one would strike it through.
        for route in &self.links {
            if following(route).is_none() {
                route.draw_label(ui, palette);
            }
        }
    }

    /// The plain curve of `link` while the card of one of its steps is `moved`;
    /// `None` when it has no end there.
    fn following(&self, link: &GraphLink, moved: (&str, Rect)) -> Option<Path> {
        let (step, rect) = moved;
        if link.from != step && link.to != step {
            return None;
        }
        let place = |id: &String| {
            if id == step {
                Some(rect)
            } else {
                self.cards.get(id).copied()
            }
        };
        let (from, to) = (place(&link.from)?, place(&link.to)?);
        if link.repeat {
            let (start, end) = (from.center_bottom(), to.center_bottom());
            let drop = Vec2::new(0.0, 2.0 * LANE);
            return Some(Path::Lane(sampled(&[start, start + drop, end + drop, end])));
        }
        let ends = curve_between(from.right_center(), to.left_center());
        Some(Path::Curve(ends))
    }

    /// The link that a click at `at` means: the one whose label is there, else
    /// the nearest within `reach`. `None` when that is a repeat. Where links share
    /// a line, it is the one after the `selected` one, so that each of them can be
    /// reached.
    fn link_at(&self, at: Pos2, reach: f32, selected: Option<&Link>) -> Option<Link> {
        let labelled = (self.links.iter())
            .find(|route| route.label_rect.is_some_and(|label| label.contains(at)));
        let found: Vec<Link> = if let Some(label) = labelled {
            // Links that leave on one line have one label.
            let shares = |route: &&Route| {
                std::ptr::eq(*route, label)
                    || (route.label_rect.is_none()
                        && route.link.from == label.link.from
                        && route.link.label == label.link.label)
            };
            self.links
                .iter()
                .filter(shares)
                .filter_map(Route::link)
                .collect()
        } else {
            let away = |route: &Route| route.path.distance(at);
            let nearest = (self.links.iter())
                .map(|route| (away(route), route))
                .filter(|(away, _)| *away <= reach)
                .min_by(|a, b| a.0.total_cmp(&b.0));
            let (least, _) = nearest.filter(|(_, route)| !route.link.repeat)?;
            let shares = |route: &&Route| away(route) <= least + SAME_LINE;
            self.links
                .iter()
                .filter(shares)
                .filter_map(Route::link)
                .collect()
        };
        let after = (found.iter().position(|link| Some(link) == selected))
            .map_or(0, |selected| (selected + 1) % found.len());
        found.into_iter().nth(after)
    }
}

/// The points of the curve from `start` on the right edge of a card to `end` on
/// the left edge of another.
fn curve_between(start: Pos2, end: Pos2) -> [Pos2; 4] {
    let bend = Vec2::new(((end.x - start.x).abs() / 2.0).max(MARGIN), 0.0);
    [start, start + bend, end - bend, end]
}

/// A curve as straight pieces.
fn sampled(curve: &[Pos2; 4]) -> Vec<Pos2> {
    let shape = bezier(curve);
    let at = |n: u8| shape.sample(f32::from(n) / f32::from(PIECES));
    (0..=PIECES).map(at).collect()
}

/// The height at which each link leaves and reaches its cards, by the link's
/// place in the graph. The links of one edge are spread over it, so that two
/// links between the same cards are two lines.
struct Ports {
    leave: BTreeMap<usize, f32>,
    arrive: BTreeMap<usize, f32>,
}

impl Ports {
    /// The ports of every link of `graph`. The links `around` others come before
    /// the others of their card. Of these, those with the same start and label
    /// leave at one port, and those with the same end arrive at one.
    fn new(graph: &Graph, cards: &BTreeMap<String, Rect>, around: &BTreeSet<usize>) -> Self {
        let mut out: BTreeMap<&str, Vec<Port>> = BTreeMap::new();
        let mut into: BTreeMap<&str, Vec<Port>> = BTreeMap::new();
        // The link whose port the others use.
        let mut leaving: BTreeMap<(&str, &str), usize> = BTreeMap::new();
        let mut arriving: BTreeMap<&str, usize> = BTreeMap::new();
        for (index, link) in graph.links.iter().enumerate() {
            if link.repeat {
                continue;
            }
            if let (Some(from), Some(to)) = (cards.get(&link.from), cards.get(&link.to)) {
                let far = (to.left() - from.left()).abs();
                let first = around.contains(&index);
                let height = |card: &Rect| if first { f32::NEG_INFINITY } else { card.top() };
                if !first || *leaving.entry((&link.from, &link.label)).or_insert(index) == index {
                    let port = (height(to), far, index);
                    out.entry(&link.from).or_default().push(port);
                }
                if !first || *arriving.entry(&link.to).or_insert(index) == index {
                    let port = (height(from), far, index);
                    into.entry(&link.to).or_default().push(port);
                }
            }
        }
        let mut leave = spread(out, cards);
        let mut arrive = spread(into, cards);
        for &index in around {
            let link = &graph.links[index];
            let port = leave[&leaving[&(link.from.as_str(), link.label.as_str())]];
            leave.insert(index, port);
            let port = arrive[&arriving[link.to.as_str()]];
            arrive.insert(index, port);
        }
        Self { leave, arrive }
    }

    /// Where each repeat link of `graph` arrives below its card: spread over the
    /// left half, as the dashes of two links on one line would fill it.
    fn below(graph: &Graph, cards: &BTreeMap<String, Rect>) -> BTreeMap<usize, f32> {
        let mut into: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (index, link) in graph.links.iter().enumerate() {
            if link.repeat {
                into.entry(&link.to).or_default().push(index);
            }
        }
        let mut places = BTreeMap::new();
        for (id, links) in into {
            let Some(card) = cards.get(id) else {
                continue;
            };
            let half = 2.0 * (card.width() / 2.0 - LANE_PORT);
            let step = half / (links.len() + 1) as f32;
            for (place, link) in links.into_iter().enumerate() {
                places.insert(link, step.mul_add((place + 1) as f32, card.left()));
            }
        }
        places
    }
}

/// One end of a link: the height of the card at its other end, how far away
/// that card is, and the link's place in the graph.
type Port = (f32, f32, usize);

/// Spread the links of each card over its edge, ordered by the height of the
/// card at their other end and then by its distance, so that they cross less.
fn spread(
    edges: BTreeMap<&str, Vec<Port>>,
    cards: &BTreeMap<String, Rect>,
) -> BTreeMap<usize, f32> {
    let mut heights = BTreeMap::new();
    for (id, mut links) in edges {
        let Some(card) = cards.get(id) else {
            continue;
        };
        links.sort_by(|a, b| {
            let by_height = a.0.total_cmp(&b.0);
            by_height.then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2))
        });
        let step = card.height() / (links.len() + 1) as f32;
        for (place, (_, _, link)) in links.into_iter().enumerate() {
            heights.insert(link, step.mul_add((place + 1) as f32, card.top()));
        }
    }
    heights
}

/// Whether a curve between the cards `ends` runs behind another card.
fn crosses(curve: &[Pos2; 4], ends: (Rect, Rect), cards: &BTreeMap<String, Rect>) -> bool {
    let room = Rect::from_points(curve);
    let near: Vec<&Rect> = cards
        .values()
        .filter(|card| **card != ends.0 && **card != ends.1 && card.intersects(room))
        .collect();
    if near.is_empty() {
        return false;
    }
    sampled(curve).windows(2).any(|piece| {
        let piece = Rect::from_two_pos(piece[0], piece[1]);
        near.iter().any(|card| card.intersects(piece))
    })
}

/// `points` as a curve that can be sampled.
fn bezier(points: &[Pos2; 4]) -> CubicBezierShape {
    CubicBezierShape::from_points_stroke(*points, false, Color32::TRANSPARENT, Stroke::NONE)
}

/// A link that has to run around cards.
#[derive(Clone, Copy)]
struct Detour<'a> {
    /// The link's place in the graph.
    index: usize,
    link: &'a GraphLink,
    from: Rect,
    to: Rect,
    /// Where it leaves its card and where it arrives.
    start: Pos2,
    end: Pos2,
}

/// The links that share a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Shared<'a> {
    /// Those that leave a step on an exit.
    From(&'a str, &'a str),
    /// Those that lead to a step.
    To(&'a str),
    /// The link at this place in the graph alone.
    Alone(usize),
}

/// A straight line along an axis.
#[derive(Debug, Clone, Copy)]
struct Track<'a> {
    whose: Shared<'a>,
    /// Its height when it is level, its place from left to right when upright.
    at: f32,
    /// From where to where it runs.
    span: Rangef,
}

impl Track<'_> {
    /// Whether another line at `at` along `span` would be closer than `gap`.
    fn is_near(&self, at: f32, span: Rangef, gap: f32) -> bool {
        (self.at - at).abs() < gap
            && self.span.min < span.max + ARROW.y
            && span.min < self.span.max + ARROW.y
    }

    /// Whether this is the line that runs through `at` and `along`.
    fn is_at(&self, at: f32, along: f32) -> bool {
        (self.at - at).abs() < 0.1 && self.span.expand(0.1).contains(along)
    }
}

/// The distances in `range`, `gap` apart.
fn places(range: Rangef, gap: f32) -> impl Iterator<Item = f32> {
    let count = (range.span() / gap) as u16;
    (0..=count).map(move |place| f32::from(place).mul_add(gap, range.min))
}

/// The span between two places, in either order.
fn between(a: f32, b: f32) -> Rangef {
    Rangef::new(a.min(b), a.max(b))
}

/// Whether a leg of a way around cards runs up or down, not level.
fn is_upright(leg: &[Pos2]) -> bool {
    (leg[0].x - leg[1].x).abs() < 0.1
}

/// The ways between the cards, with the lines that run there so far.
///
/// A link that runs around cards has a lane, which is level, and on each side
/// of it an upright line beside the card. A lane belongs to the links that lead
/// to one step from cards of the same height, or to those that leave one step
/// on the same exit, whichever are more.
struct Lanes<'a> {
    cards: &'a BTreeMap<String, Rect>,
    /// The room of all cards.
    room: Rect,
    level: Vec<Track<'a>>,
    upright: Vec<Track<'a>>,
    /// The short level lines between a card and an upright line.
    stubs: Vec<Track<'a>>,
}

impl<'a> Lanes<'a> {
    const fn new(cards: &'a BTreeMap<String, Rect>, room: Rect) -> Self {
        Self {
            cards,
            room,
            level: Vec::new(),
            upright: Vec::new(),
            stubs: Vec::new(),
        }
    }

    /// Whether the straight way from `a` to `b` touches no card but `own`.
    fn is_clear(&self, a: Pos2, b: Pos2, own: Option<Rect>) -> bool {
        let way = Rect::from_two_pos(a, b).expand(1.0);
        let mut cards = self.cards.values();
        cards.all(|card| own == Some(*card) || !card.intersects(way))
    }

    /// Whether no lane is closer than `gap` to height `y` along `span`.
    fn is_free(&self, y: f32, span: Rangef, gap: f32) -> bool {
        self.level.iter().all(|used| !used.is_near(y, span, gap))
    }

    /// The first free height beyond every card, going from `edge` by `step`.
    fn outside(&self, edge: f32, step: f32, span: Rangef) -> f32 {
        // A lane that is not on this raster blocks two places on it.
        (1..=2 * self.level.len() + 1)
            .map(|place| step.mul_add(place as f32, edge))
            .find(|y| self.is_free(*y, span, LANE - 1.0))
            .unwrap_or(edge + step)
    }

    /// The first free height beside a row of cards along `span`, going from
    /// `edge` in the direction of `side`. `None` when a card blocks them all.
    fn beside(&self, edge: f32, side: f32, span: Rangef) -> Option<f32> {
        let clear = |y: &f32| self.is_clear(Pos2::new(span.min, *y), Pos2::new(span.max, *y), None);
        GAPS.into_iter().find_map(|gap| {
            places(BAND, gap)
                .map(|away| side.mul_add(away, edge))
                .find(|y| self.is_free(*y, span, gap) && clear(y))
        })
    }

    /// The ways of `detours`, by the place of the link in the graph, each on the
    /// edges of its cards and touching no other card. A link is left out when a
    /// card blocks every way that is tried.
    fn around(&mut self, detours: &[Detour<'a>]) -> BTreeMap<usize, Vec<Pos2>> {
        let from = |d: &Detour<'a>| Shared::From(&d.link.from, &d.link.label);
        let to = |d: &Detour<'a>| Shared::To(&d.link.to);
        let mut size: BTreeMap<(Shared<'_>, u32), usize> = BTreeMap::new();
        for d in detours {
            // Of the links to a step, those that can share a lane; of the links
            // from a step, those that can share the upright line into a column.
            for key in [
                (from(d), 0),
                (to(d), 0),
                (to(d), d.from.top().to_bits()),
                (from(d), d.to.left().to_bits()),
            ] {
                *size.entry(key).or_default() += 1;
            }
        }

        // Which upright line a link arrives on.
        let arrives = |d: &Detour<'a>, lane: Shared<'a>| match lane {
            Shared::From(..) if size[&(lane, d.to.left().to_bits())] > size[&(to(d), 0)] => lane,
            Shared::From(..) | Shared::To(_) => to(d),
            Shared::Alone(_) => lane,
        };
        let mut groups: BTreeMap<(Shared<'a>, u32), Vec<Detour<'a>>> = BTreeMap::new();
        for d in detours {
            let row = d.from.top().to_bits();
            let key = if size[&(from(d), 0)] > size[&(to(d), row)] {
                from(d)
            } else {
                to(d)
            };
            groups.entry((key, row)).or_default().push(*d);
        }
        // The short lanes go first, so that they are nearest to the cards.
        let mut groups: Vec<_> = (groups.into_iter())
            .map(|((key, _), links)| (key, Self::span(&links), links))
            .collect();
        groups.sort_by(|a, b| a.1.span().total_cmp(&b.1.span()));

        let mut ways = BTreeMap::new();
        for (lane, _, links) in groups {
            if self.share_lane(lane, &links, &arrives, from, &mut ways) {
                continue;
            }
            for link in links {
                let alone = Shared::Alone(link.index);
                self.share_lane(alone, &[link], &arrives, from, &mut ways);
            }
        }
        ways
    }

    /// The room from left to right that a lane of `links` can need.
    fn span(links: &[Detour<'_>]) -> Rangef {
        links.iter().fold(Rangef::NOTHING, |span, d| {
            let ends = between(d.start.x + TURN.min, d.end.x - TURN.min);
            Rangef::new(span.min.min(ends.min), span.max.max(ends.max))
        })
    }

    /// Lead `links` along one lane. Returns whether a height was found at which
    /// each of them has a way.
    fn share_lane(
        &mut self,
        lane: Shared<'a>,
        links: &[Detour<'a>],
        arrives: &impl Fn(&Detour<'a>, Shared<'a>) -> Shared<'a>,
        leaves: impl Fn(&Detour<'a>) -> Shared<'a>,
        ways: &mut BTreeMap<usize, Vec<Pos2>>,
    ) -> bool {
        let Some(first) = links.first() else {
            return true;
        };
        let (from, to) = (first.from, first.to);
        let span = Self::span(links);
        let turns = |lanes: &Self, d: &Detour<'a>, y: f32| {
            let out = lanes.turn(leaves(d), d.start, y, 1.0, d.from)?;
            let into = lanes.turn(arrives(d, lane), d.end, y, -1.0, d.to)?;
            let (a, b) = (Pos2::new(out, y), Pos2::new(into, y));
            lanes.is_clear(a, b, None).then_some((out, into))
        };
        // Right above the cards the links leave, else above the two cards, else
        // above every card, else beside one of them or below every card.
        let near = |y: f32| self.is_free(y, span, LANE - 1.0).then_some(y);
        let heights = [
            near(from.top() - LANE),
            near(from.top().min(to.top()) - LANE),
            (from.top() > self.room.top())
                .then(|| self.beside(from.top(), -1.0, span))
                .flatten(),
            Some(self.outside(self.room.top(), -LANE, span)),
            near(to.top() - LANE),
            near(from.bottom() + LANE),
            near(to.bottom() + LANE),
            Some(self.outside(self.room.bottom(), LANE, span)),
        ];
        let height = (heights.into_iter().flatten())
            .find(|y| links.iter().all(|d| turns(self, d, *y).is_some()));
        let Some(y) = height else {
            return false;
        };
        let mut used = Rangef::NOTHING;
        for d in links {
            let Some((out, into)) = turns(self, d, y) else {
                continue;
            };
            self.take(leaves(d), d.start, out, y);
            self.take(arrives(d, lane), d.end, into, y);
            let way = vec![
                d.start,
                Pos2::new(out, d.start.y),
                Pos2::new(out, y),
                Pos2::new(into, y),
                Pos2::new(into, d.end.y),
                d.end,
            ];
            let along = between(out, into);
            used = Rangef::new(used.min.min(along.min), used.max.max(along.max));
            ways.insert(d.index, way);
        }
        self.level.push(Track {
            whose: lane,
            at: y,
            span: used,
        });
        true
    }

    /// Where a link that leaves its card `own` at `port`, to the right for a
    /// `side` of 1 and to the left for -1, can turn towards height `y`: on the
    /// line that the links of `whose` have there, else at the nearest place that
    /// is free. `None` when a card blocks every place.
    fn turn(&self, whose: Shared<'a>, port: Pos2, y: f32, side: f32, own: Rect) -> Option<f32> {
        let span = between(port.y, y);
        let clear = |x: &f32| {
            let (corner, lane) = (Pos2::new(*x, port.y), Pos2::new(*x, y));
            self.is_clear(port, corner, Some(own)) && self.is_clear(corner, lane, None)
        };
        let free = |x: f32, gap: f32| {
            let mut others = self.upright.iter().filter(|used| used.whose != whose);
            others.all(|used| !used.is_near(x, span, gap))
        };
        // Links of two neighbours can leave and arrive at the same height.
        let apart = |x: f32| {
            let mut others = self.stubs.iter().filter(|used| used.whose != whose);
            others.all(|used| !used.is_near(port.y, between(port.x, x), 1.0))
        };
        let at = |away: f32| side.mul_add(away, port.x);
        let beside = |x: f32| TURN.contains((x - port.x) * side);
        let shared = (self.upright.iter())
            .filter(|used| used.whose == whose && beside(used.at))
            .map(|used| used.at)
            .find(|x| free(*x, GAPS[4]) && clear(x));
        let find = |fits: &dyn Fn(f32) -> bool| {
            GAPS.into_iter().find_map(|gap| {
                let mut all = places(TURN, gap).map(at);
                all.find(|x| free(*x, gap) && fits(*x) && clear(x))
            })
        };
        shared
            .or_else(|| find(&apart))
            .or_else(|| find(&|_| true))
            .or_else(|| places(TURN, GAPS[0]).map(at).find(clear))
    }

    /// Remember that the links of `whose` turn at `x` between their `port` and
    /// height `y`.
    fn take(&mut self, whose: Shared<'a>, port: Pos2, x: f32, y: f32) {
        let more = between(port.y, y);
        let line =
            (self.upright.iter_mut()).find(|used| used.whose == whose && (used.at - x).abs() < 0.1);
        if let Some(line) = line {
            line.span = Rangef::new(line.span.min.min(more.min), line.span.max.max(more.max));
        } else {
            self.upright.push(Track {
                whose,
                at: x,
                span: more,
            });
        }
        // The same links arrive at several cards of one height, far apart.
        if !(self.stubs.iter()).any(|used| used.whose == whose && used.is_at(port.y, x)) {
            self.stubs.push(Track {
                whose,
                at: port.y,
                span: between(port.x, x),
            });
        }
    }

    /// The way of the repeat link at `index` in the graph between the cards
    /// `ends`: down from the first, along a lane and up to the second, which it
    /// reaches at `arrive`.
    ///
    /// The lane is right below the two cards when it is free there, else below
    /// every card. When cards of another row are in the way, the link changes
    /// rows beside the card it leads to.
    fn below(&mut self, index: usize, ends: (Rect, Rect), arrive: f32) -> Vec<Pos2> {
        let whose = Shared::Alone(index);
        let (from, to) = ends;
        let start = Pos2::new(from.center().x + LANE_PORT, from.bottom());
        let end = Pos2::new(arrive, to.bottom());
        let span = between(start.x, end.x);
        let at = |y: f32| vec![start, Pos2::new(start.x, y), Pos2::new(end.x, y), end];
        // The first and last leg start on the edge of their own card.
        let clear = |lanes: &Self, way: &[Pos2]| {
            let last = way.len() - 2;
            way.windows(2).enumerate().all(|(n, leg)| {
                let own = match n {
                    0 => Some(from),
                    n if n == last => Some(to),
                    _ => None,
                };
                lanes.is_clear(leg[0], leg[1], own)
            })
        };
        let bottom = start.y.max(end.y);
        let near = Some(bottom + LANE).filter(|y| self.is_free(*y, span, LANE - 1.0));
        let outside = self.outside(self.room.bottom(), LANE, span);
        let simple = [near, Some(outside), self.beside(bottom, 1.0, span)];
        let way = (simple.into_iter().flatten())
            .map(at)
            .find(|way| clear(self, way))
            .or_else(|| {
                let first = self.beside(start.y, 1.0, between(start.x, to.right() + TURN.min))?;
                let last = self.beside(end.y, 1.0, between(to.right() + TURN.max, end.x))?;
                let port = Pos2::new(to.right(), last);
                let x = self.turn(whose, port, first, 1.0, to)?;
                let way = vec![
                    start,
                    Pos2::new(start.x, first),
                    Pos2::new(x, first),
                    Pos2::new(x, last),
                    Pos2::new(end.x, last),
                    end,
                ];
                clear(self, &way).then_some(way)
            })
            .unwrap_or_else(|| at(outside));
        for leg in way.windows(2) {
            if is_upright(leg) {
                self.upright.push(Track {
                    whose,
                    at: leg[0].x,
                    span: between(leg[0].y, leg[1].y),
                });
            } else {
                self.level.push(Track {
                    whose,
                    at: leg[0].y,
                    span: between(leg[0].x, leg[1].x),
                });
            }
        }
        way
    }

    /// The lines that `path` does not run on, for its label to stay off.
    ///
    /// Curves are left out: between two columns there is no room beside them.
    fn others(&self, path: &Path) -> Vec<Rect> {
        let points = match path {
            Path::Curve(_) => &[],
            Path::Around(way) | Path::Lane(way) => way.as_slice(),
        };
        let on_path = |track: &Track<'_>, upright: bool| {
            points.windows(2).any(|leg| {
                let middle = leg[0].lerp(leg[1], 0.5);
                if upright {
                    is_upright(leg) && track.is_at(middle.x, middle.y)
                } else {
                    !is_upright(leg) && track.is_at(middle.y, middle.x)
                }
            })
        };
        let level = (self.level.iter())
            .filter(|track| !on_path(track, false))
            .map(|track| Rect::from_x_y_ranges(track.span, Rangef::point(track.at)));
        let upright = (self.upright.iter())
            .filter(|track| !on_path(track, true))
            .map(|track| Rect::from_x_y_ranges(Rangef::point(track.at), track.span));
        let stubs = (self.stubs.iter())
            .map(|track| Rect::from_x_y_ranges(track.span, Rangef::point(track.at)));
        level.chain(upright).chain(stubs).collect()
    }

    /// `way` with its corners cut off where no card is that near, so that one
    /// sees in which direction a line joins another.
    fn cut_corners(&self, way: &[Pos2]) -> Vec<Pos2> {
        let mut cut = Vec::new();
        for (n, at) in way.iter().enumerate() {
            let (Some(before), Some(after)) = (n.checked_sub(1).map(|n| way[n]), way.get(n + 1))
            else {
                cut.push(*at);
                continue;
            };
            let size = CORNER
                .min(at.distance(before) / 2.0)
                .min(at.distance(*after) / 2.0);
            let a = *at + (before - *at).normalized() * size;
            let b = *at + (*after - *at).normalized() * size;
            if self.is_clear(a, b, None) {
                cut.extend([a, b]);
            } else {
                cut.push(*at);
            }
        }
        cut
    }
}

/// The place of a label of `size` that covers nothing `solid`: the middle of a
/// curve or of a repeat link, else the start of the lane, or a place near it.
/// It is on `path` when there is room, and if possible off the other `lines`.
fn place_label(path: &Path, size: Vec2, solid: &[Rect], lines: &[Rect]) -> Rect {
    // A label off its link could be taken for another link's, so every place on
    // the link comes first.
    let from_middle = || {
        (0..=18_i16)
            .map(|n| f32::from(n) / 40.0)
            .flat_map(|away| [0.5 - away, 0.5 + away])
    };
    let on_path: Vec<Pos2> = match path {
        Path::Curve(points) => {
            let curve = bezier(points);
            from_middle().map(|t| curve.sample(t)).collect()
        }
        Path::Lane(way) => from_middle().map(|t| way[1].lerp(way[2], t)).collect(),
        Path::Around(way) => {
            let (from, along) = (way[2], way[3] - way[2]);
            let first = size.x / 2.0 + CORNER;
            let far = (along.x.abs() - first).min(LABEL_REACH).max(first);
            let room = Rangef::new(first, far);
            places(room, GAPS[0])
                .map(|away| from + along.normalized() * away)
                .collect()
        }
    };
    let Some(first) = on_path.first().copied() else {
        return Rect::from_center_size(path.points()[0], size);
    };
    let shifted = (1..=LABEL_TRIES).flat_map(|n| {
        let shift = Vec2::new(0.0, f32::from(n) * size.y / 2.0);
        [first + shift, first - shift]
    });
    let shifted: Vec<Pos2> = shifted.collect();
    let free = |places: &[Pos2], lines: &[Rect]| {
        let mut rects = places.iter().map(|at| Rect::from_center_size(*at, size));
        rects.find(|rect| {
            let clear = rect.expand(1.0);
            solid.iter().chain(lines).all(|r| !r.intersects(clear))
        })
    };
    free(&on_path, lines)
        .or_else(|| free(&on_path, &[]))
        .or_else(|| free(&shifted, lines))
        .or_else(|| free(&shifted, &[]))
        .unwrap_or_else(|| Rect::from_center_size(first, size))
}

impl Path {
    /// The points that give the path its shape.
    fn points(&self) -> &[Pos2] {
        match self {
            Self::Curve(points) => points,
            Self::Around(points) | Self::Lane(points) => points,
        }
    }

    /// How far `at` is from the line.
    fn distance(&self, at: Pos2) -> f32 {
        let pieces = match self {
            Self::Curve(points) => &sampled(points),
            Self::Around(points) | Self::Lane(points) => points,
        };
        let to_piece = |piece: &[Pos2]| {
            let (start, along) = (piece[0], piece[1] - piece[0]);
            let length = along.length_sq().max(f32::MIN_POSITIVE);
            let part = ((at - start).dot(along) / length).clamp(0.0, 1.0);
            at.distance(start + along * part)
        };
        let distances = pieces.windows(2).map(to_piece);
        distances.fold(f32::INFINITY, f32::min)
    }

    /// Draw the line with its arrow. A selected one is wider, not only of
    /// another colour.
    fn draw(&self, ui: &egui::Ui, palette: &Palette, selected: bool) {
        let line = if selected {
            Stroke::new(SELECTED_LINE, rgb(palette.m3.primary))
        } else {
            Stroke::new(LINE, rgb(palette.m3.outline))
        };
        let painter = ui.painter();
        let (tip, back) = match self {
            Self::Curve(points) => {
                painter.add(CubicBezierShape::from_points_stroke(
                    *points,
                    false,
                    Color32::TRANSPARENT,
                    line,
                ));
                (points[3], Vec2::new(-1.0, 0.0))
            }
            Self::Around(points) => {
                painter.add(Shape::line(points.clone(), line));
                (points[points.len() - 1], Vec2::new(-1.0, 0.0))
            }
            Self::Lane(points) => {
                let length: f32 = points.windows(2).map(|leg| leg[0].distance(leg[1])).sum();
                let dash = DASH.max(length / (2.0 * MAX_DASHES));
                painter.extend(Shape::dashed_line(points, line, dash, dash));
                (points[points.len() - 1], Vec2::new(0.0, 1.0))
            }
        };
        draw_arrow(ui, tip, back, line);
    }
}

/// Draw the head of an arrow at `tip`, in the colour of `line` and larger for a
/// wide one. `back` is the direction it comes from.
fn draw_arrow(ui: &egui::Ui, tip: Pos2, back: Vec2, line: Stroke) {
    let size = ARROW * (line.width / LINE).sqrt();
    let base = tip + back * size.x;
    let side = back.rot90() * size.y;
    ui.painter().add(Shape::convex_polygon(
        vec![tip, base + side, base - side],
        line.color,
        Stroke::NONE,
    ));
}

impl Route {
    /// The link of the workflow; `None` for a repeat, which is none.
    fn link(&self) -> Option<Link> {
        let on = Exit::parse(&self.link.label).filter(|_| !self.link.repeat)?;
        Some(Link {
            from: self.link.from.clone(),
            on,
            to: self.link.to.clone(),
        })
    }

    /// Draw the link's label over the lines.
    fn draw_label(&self, ui: &egui::Ui, palette: &Palette) {
        let painter = ui.painter();
        if let Some(rect) = self.label_rect
            && ui.is_rect_visible(rect)
        {
            let ink = rgb(palette.m3.on_surface_variant);
            let label = label_galley(ui, &self.link.label, ink);
            painter.rect_filled(rect, 0.0, rgb(palette.m3.surface));
            painter.galley(rect.center() - label.size() / 2.0, label, ink);
        }
    }
}

/// A link's label, laid out.
fn label_galley(ui: &egui::Ui, label: &str, colour: Color32) -> Arc<egui::Galley> {
    text_galley(ui, label, FontId::proportional(text_size::SMALL), colour)
}
