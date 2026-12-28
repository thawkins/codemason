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
//! How the links run is worked out once per graph (`routes`) and kept in egui
//! memory with the view.
//!
//! With [`Canvas::keeps_arrows`] a plain arrow key goes from the card with the
//! keyboard to the nearest one in that direction, and never out of the canvas. In a
//! canvas that can be changed the card with the keyboard is selected, however it
//! was reached.
//!
//! Dependencies: `egui`, `codemason-app-core` for the graph, and
//! [`crate::material::step_card`].

use std::sync::Arc;

use codemason_app_core::workflow_pane::{Exit, Graph, Link};
use egui::accesskit::Affine;
use egui::emath::TSTransform;
use egui::{
    CursorIcon, Event, FocusDirection, Id, Key, LayerId, PointerButton, Pos2, Rangef, Rect,
    Response, Scene, Sense, Shape, Stroke, StrokeKind, UiBuilder, Vec2, ViewportId,
};

use super::keyboard_owner;
use crate::material::step_card::{SIZE, StepCard, exit_port, exit_port_size, step_card};
use crate::metrics::radius;
use crate::palette::{Palette, rgb};
use crate::panel_windows::frame_nr;
use crate::workflow_slot::workflow_slot;

mod routes;

use routes::Routes;

/// The zoom a person can choose. A graph that does not fit at the lower end
/// can be zoomed out until it does.
const ZOOM: Rangef = Rangef { min: 0.1, max: 1.5 };

/// Room kept around the graph when it is fitted, and around a card that is
/// brought into view.
const MARGIN: f32 = 24.0;

/// Length and half width of an arrow head.
const ARROW: Vec2 = Vec2::new(8.0, 4.0);

/// Width of a link, of the selected link, and of the line from an exit that is
/// dragged.
const LINE: f32 = 1.5;
const SELECTED_LINE: f32 = 3.0;

/// How far from a link a click still selects it, in points of the screen.
const REACH: f32 = 6.0;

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
    /// Whether to bring the selected card into view although it was selected
    /// before, because a key has moved it.
    pub reveal: bool,
    /// Whether the plain arrow keys go from card to card. Else they are left to
    /// egui, which goes to any control of the window.
    pub keeps_arrows: bool,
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

/// The cards of a canvas when it was last drawn.
#[derive(Debug, Clone, Default)]
struct Drawn {
    /// The id of each step and the egui id of its card, if it could be used.
    cards: Vec<(String, Id)>,
    /// The card that had the keyboard.
    focused: Option<Id>,
}

/// The egui memory slot of the [`Drawn`] cards of the pane `slot`.
fn drawn_slot(ctx: &egui::Context, slot: &'static str) -> Id {
    workflow_slot(ctx, Id::unique(("codemason_workflow_canvas_drawn", slot)))
}

/// The egui memory slot of the [`View`] of the pane `slot`, and the scope of what it
/// draws.
fn view_slot(ctx: &egui::Context, slot: &'static str) -> Id {
    workflow_slot(ctx, Id::unique(("codemason_workflow_canvas", slot)))
}

/// Forget the view of the pane `slot` of the noted workflow, which is closed.
pub(super) fn forget(ctx: &egui::Context, slot: &'static str) {
    let (view, drawn) = (view_slot(ctx, slot), drawn_slot(ctx, slot));
    ctx.data_mut(|d| {
        d.remove::<View>(view);
        d.remove::<Drawn>(drawn);
    });
}

/// Forget the drags in `window`, which is closed for good.
pub(super) fn forget_window(ctx: &egui::Context, window: ViewportId) {
    ctx.data_mut(|d| {
        d.remove::<UnderWay>(UnderWay::slot(window));
        d.remove::<HeldEscape>(HeldEscape::slot(window));
    });
}

/// The [`Drawn`] cards of the pane `slot`.
fn last_drawn(ctx: &egui::Context, slot: &'static str) -> Drawn {
    let slot = drawn_slot(ctx, slot);
    ctx.data(|d| d.get_temp(slot)).unwrap_or_default()
}

/// Whether a widget is a card, and is known to be selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CardFocus {
    /// It is no card.
    NoCard,
    /// It has got the keyboard since the canvas was last drawn. A canvas that
    /// can be changed reports it as selected when it is drawn next.
    New,
    /// It already had the keyboard then.
    Known,
}

/// What the widget `focused`, which has the keyboard, is to a canvas.
///
/// # Arguments
///
/// * `ctx` - the window's context.
/// * `slot` - the canvas's [`Canvas::slot`].
/// * `focused` - the egui id of the widget.
pub(crate) fn card_focus(ctx: &egui::Context, slot: &'static str, focused: Id) -> CardFocus {
    let drawn = last_drawn(ctx, slot);
    if !drawn.cards.iter().any(|(_, card)| *card == focused) {
        CardFocus::NoCard
    } else if drawn.focused == Some(focused) {
        CardFocus::Known
    } else {
        CardFocus::New
    }
}

/// Move the keyboard from card to card with the plain arrow keys of this frame,
/// before the cards are drawn. `drawn` are the cards of the last frame.
fn follow_arrows(ui: &egui::Ui, routes: &Routes, drawn: &Drawn) {
    let ctx = ui.ctx();
    let Some(focused) = ctx.memory(|m| m.focused()).filter(|_| ui.is_enabled()) else {
        return;
    };
    let Some((start, _)) = drawn.cards.iter().find(|(_, card)| *card == focused) else {
        return;
    };
    let mut here = start;
    // egui chose a direction from all keys when the frame began. An arrow would
    // take the keyboard to any widget of the window.
    let mut direction = FocusDirection::None;
    ctx.input(|i| {
        for event in &i.events {
            let Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            else {
                continue;
            };
            if *key == Key::Tab && modifiers.is_none() {
                direction = FocusDirection::Next;
            } else if *key == Key::Tab && modifiers.shift_only() {
                direction = FocusDirection::Previous;
            } else if let Some(to) = arrow(*key).filter(|_| modifiers.is_none())
                // Tab leaves the card when that is drawn.
                && direction == FocusDirection::None
            {
                here = nearest(here, to, routes, drawn).unwrap_or(here);
            }
        }
    });
    let to = drawn.cards.iter().find(|(step, _)| step == here);
    ctx.memory_mut(|m| {
        m.move_focus(direction);
        if let Some((_, card)) = to.filter(|_| here != start) {
            m.request_focus(*card);
        }
    });
}

/// The direction of an arrow key.
const fn arrow(key: Key) -> Option<Vec2> {
    match key {
        Key::ArrowUp => Some(Vec2::UP),
        Key::ArrowDown => Some(Vec2::DOWN),
        Key::ArrowLeft => Some(Vec2::LEFT),
        Key::ArrowRight => Some(Vec2::RIGHT),
        _ => None,
    }
}

/// The step whose card is nearest to that of `from` in the direction `to`, which
/// takes in a quarter of all directions: every card is in one of the four.
fn nearest<'a>(from: &str, to: Vec2, routes: &Routes, drawn: &'a Drawn) -> Option<&'a String> {
    let from = routes.cards.get(from)?.center();
    let offsets = drawn.cards.iter().filter_map(|(step, _)| {
        let offset = routes.cards.get(step)?.center() - from;
        let ahead = offset.dot(to);
        let aside = offset.dot(to.rot90()).abs();
        (ahead > 0.0 && ahead >= aside).then_some((step, offset.length()))
    });
    offsets
        .min_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(b.0)))
        .map(|(step, _)| step)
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

    let slot = view_slot(ui.ctx(), canvas.slot);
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
    let last = last_drawn(ui.ctx(), canvas.slot);
    if canvas.keeps_arrows {
        follow_arrows(ui, &routes, &last);
    }
    let content = Content {
        palette,
        canvas,
        routes: &routes,
        ports: &ports,
        area: area.intersect(ui.clip_rect()),
        layer: ui.layer_id(),
        slot,
        last_focused: last.focused,
    };
    if canvas.reveal || view.revealed.as_deref() != selected {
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
    // Only its cards take the keyboard: the background does nothing with it.
    let scene = (Scene::new().zoom_range(zoom)).sense(Sense::CLICK | Sense::DRAG);
    let drawn = ui
        .scope_builder(own, |ui| {
            scene.show(ui, &mut view.scene, |ui| content.show(ui, drag))
        })
        .inner;
    let Shown {
        mut event,
        focused,
        cards,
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
    let drawn = drawn_slot(ui.ctx(), canvas.slot);
    ui.data_mut(|d| {
        d.insert_temp(slot, view);
        d.insert_temp(drawn, cards);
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
    /// The card that had the keyboard in the last frame.
    last_focused: Option<Id>,
}

/// What came of drawing a [`Content`].
struct Shown {
    event: Option<CanvasEvent>,
    /// The card that was reached by keyboard in this frame.
    focused: Option<Rect>,
    cards: Drawn,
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
            cards: Drawn::default(),
            drag: None,
            pan: Vec2::ZERO,
            to_window,
        };

        // The release selects the card. When another one has the keyboard, that
        // goes along: the keys act on the selected step.
        if canvas.exits.is_some()
            && shown.event.is_some()
            && let Some(Drag { held, widget, .. }) = &drag
            && matches!(held, Held::Card { .. })
        {
            ui.memory_mut(|m| {
                if self.last_focused.is_some() && m.focused() == self.last_focused {
                    m.request_focus(*widget);
                }
            });
        }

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
                keyboard_owner::register_all_keys(ui.ctx(), response.id);
                shown.cards.cards.push(((*id).to_string(), response.id));
                if response.has_focus() {
                    shown.cards.focused = Some(response.id);
                }
            }
            place_node(ui, &response, shown.to_window);
            if response.clicked() {
                shown.event = Some(CanvasEvent::Select((*id).to_string()));
            }
            let is_reached = if self.canvas.exits.is_some() {
                // egui does not say so of every way to get the keyboard.
                response.has_focus() && self.last_focused != Some(response.id)
            } else {
                response.gained_focus()
            };
            if is_reached {
                shown.focused = Some(self.with_ports(id, *place));
                // Keys act on the selected step, which must then be this one.
                if self.canvas.exits.is_some() && shown.event.is_none() {
                    shown.event = Some(CanvasEvent::Select((*id).to_string()));
                }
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
pub(super) fn place_node(ui: &egui::Ui, response: &Response, to_window: TSTransform) {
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
    exits_below(ui, *card, exits)
}

/// Where `exits` go in a row below `card`.
fn exits_below(ui: &egui::Ui, card: Rect, exits: &[Exit]) -> Vec<(Exit, Rect)> {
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

/// The drag of a card or an exit that some canvas had when it was last drawn, or
/// of a tab of the dock, for [`take_escape`].
#[derive(Debug, Clone, Copy)]
struct UnderWay {
    /// The egui id of the card, the port or the tab.
    widget: Id,
    /// The frame it was drawn in.
    frame: u64,
    /// What had the keyboard then.
    focused: Option<Id>,
}

impl UnderWay {
    /// The egui memory slot of the record. There is one pointer, so a window has
    /// one drag, whichever canvas it is on. Each window has a slot of its own.
    fn slot(window: ViewportId) -> Id {
        Id::unique(("codemason_workflow_canvas_drag", window))
    }

    /// Record that `widget` is dragged in this frame.
    fn record(ctx: &egui::Context, widget: Id) {
        let drag = Self {
            widget,
            frame: frame_nr(ctx),
            focused: ctx.memory(|m| m.focused()),
        };
        let slot = Self::slot(ctx.viewport_id());
        ctx.data_mut(|d| d.insert_temp(slot, drag));
    }
}

/// The Escape that ended a drag and is still held down, for [`take_escape`].
#[derive(Debug, Clone, Copy)]
struct HeldEscape {
    /// What had the keyboard when the keys were last read.
    focused: Option<Id>,
}

impl HeldEscape {
    /// The egui memory slot of the record. Each window has its own keyboard focus.
    fn slot(window: ViewportId) -> Id {
        Id::unique(("codemason_workflow_canvas_held_escape", window))
    }
}

/// Record that `widget` is dragged in this frame, so that Escape only ends the
/// drag ([`take_escape`]).
///
/// # Arguments
///
/// * `ctx` - the context of the window with the widget.
/// * `widget` - the egui id of what is dragged.
pub(crate) fn note_drag(ctx: &egui::Context, widget: Id) {
    UnderWay::record(ctx, widget);
}

/// Take the Escape that ends a drag on a canvas, or of a tab, out of the frame's
/// input, and its repeats until the key is released.
///
/// It would also reach the App, which stops a running turn or closes something.
/// egui takes the focus from everything on Escape; it goes back to what had it,
/// as the key was not meant for that either. Call it before anything else reads
/// the keys, with the context of the window that shows the canvas.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
///
/// # Returns
///
/// Whether Escape has ended a drag in this frame.
pub(crate) fn take_escape(ctx: &egui::Context) -> bool {
    let drag = take_escape_of_drag(ctx);
    if let Some(drag) = drag {
        give_focus_back(ctx, drag.focused);
        let held = HeldEscape {
            focused: drag.focused,
        };
        let slot = HeldEscape::slot(ctx.viewport_id());
        ctx.data_mut(|d| d.insert_temp(slot, held));
    }
    take_repeats(ctx);
    drag.is_some()
}

/// Give the focus that egui took on Escape back to `focused`.
fn give_focus_back(ctx: &egui::Context, focused: Option<Id>) {
    if let Some(focused) = focused {
        ctx.memory_mut(|m| m.request_focus(focused));
    }
}

/// Take the Escape that ends a drag in this frame. Returns the drag.
fn take_escape_of_drag(ctx: &egui::Context) -> Option<UnderWay> {
    let slot = UnderWay::slot(ctx.viewport_id());
    let drag = ctx.data(|d| d.get_temp::<UnderWay>(slot))?;
    // A record of an earlier frame is of a drag that has ended, or of a pane that
    // was closed. egui has already ended a drag that ends in this frame.
    let is_held = ctx.is_being_dragged(drag.widget) || ctx.drag_stopped_id() == Some(drag.widget);
    if drag.frame + 1 < frame_nr(ctx) || !is_held {
        return None;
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
    is_taken.then_some(drag)
}

/// Take the repeats of an Escape that ended a drag: the drag has ended when they
/// arrive, but the person still holds the key for it.
fn take_repeats(ctx: &egui::Context) {
    let slot = HeldEscape::slot(ctx.viewport_id());
    let Some(held) = ctx.data(|d| d.get_temp::<HeldEscape>(slot)) else {
        return;
    };
    let (mut is_held, mut is_taken) = (true, false);
    ctx.input_mut(|input| {
        input.events.retain(|event| match event {
            Event::Key {
                key: Key::Escape,
                pressed,
                repeat,
                ..
            } => {
                is_held &= *pressed && *repeat;
                is_taken |= is_held;
                !is_held
            }
            // The release can go to another window.
            Event::WindowFocused(false) => {
                is_held = false;
                true
            }
            _ => true,
        });
    });
    if is_taken && ctx.memory(|m| m.focused()).is_none() {
        give_focus_back(ctx, held.focused);
    }
    let focused = ctx.memory(|m| m.focused());
    ctx.data_mut(|d| {
        if is_held {
            d.insert_temp(slot, HeldEscape { focused });
        } else {
            d.remove::<HeldEscape>(slot);
        }
    });
}

impl View {
    /// Move the view so that `card` is in it. Returns whether it moved.
    fn reveal(&mut self, card: Rect) -> bool {
        let is_moved = reveal(&mut self.scene, card);
        self.fitted &= !is_moved;
        is_moved
    }
}

/// Move `scene`, the part of a canvas that is shown, so that `card` is in it.
/// Returns whether it moved.
pub(super) fn reveal(scene: &mut Rect, card: Rect) -> bool {
    if scene.contains_rect(card) {
        return false;
    }
    let card = card.expand(MARGIN);
    // The near edge wins when the card is larger than the view.
    let shift = |view: Rangef, card: Rangef| {
        if card.min < view.min || card.span() > view.span() {
            card.min - view.min
        } else {
            (card.max - view.max).max(0.0)
        }
    };
    *scene = scene.translate(Vec2::new(
        shift(scene.x_range(), card.x_range()),
        shift(scene.y_range(), card.y_range()),
    ));
    true
}

/// Draw the head of an arrow at `tip`, in the colour of `line` and larger for a
/// wide one. `back` is the direction it comes from.
pub(super) fn draw_arrow(ui: &egui::Ui, tip: Pos2, back: Vec2, line: Stroke) {
    let size = ARROW * (line.width / LINE).sqrt();
    let base = tip + back * size.x;
    let side = back.rot90() * size.y;
    ui.painter().add(Shape::convex_polygon(
        vec![tip, base + side, base - side],
        line.color,
        Stroke::NONE,
    ));
}
