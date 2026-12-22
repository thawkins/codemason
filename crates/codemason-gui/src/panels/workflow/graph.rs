//! The graph of the Workflow pane: every step as a card, and the links between
//! them.
//!
//! A person pans and zooms it in an [`egui::Scene`]. It is fitted into the pane
//! when a run is first shown and on request, never because the run was read
//! again, so reading the run does not move what someone looks at. Selecting a
//! step whose card is out of view moves the view just enough to show it.
//!
//! How the links run is worked out once per graph ([`Routes`]) and kept in egui
//! memory with the view. A link is a curve from the right edge of a card to the
//! left edge of the next one. When another card is in its way it runs around
//! it instead, along a lane above the cards when there is room. A repeat link
//! is dashed and runs below. Only when saved positions leave no way out of a
//! card, or into one, does a link stay a curve behind the cards. A label is
//! placed where it covers neither a card, another label nor another link.
//!
//! Dependencies: `egui`, `codemason-app-core` for the run, and
//! [`crate::material::step_card`].

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use codemason_app_core::workflow_pane::{Graph, GraphLink, RunView};
use egui::accesskit::Affine;
use egui::epaint::CubicBezierShape;
use egui::{Color32, FontId, Id, Pos2, Rangef, Rect, Scene, Shape, Stroke, Vec2};

use super::{card_of, owns_keys};
use crate::material::step_card::{SIZE, step_card};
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

/// How far from its card a link that runs around others turns: the nearest of
/// these that is free. All fit between two columns.
const TURNS: [f32; 6] = [14.0, 22.0, 30.0, 38.0, 46.0, 54.0];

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

/// How a link runs.
#[derive(Debug, Clone)]
enum Path {
    /// From the right edge of a card to the left edge of another.
    Curve([Pos2; 4]),
    /// From the right edge of a card around others to the left edge of another.
    Around([Pos2; 6]),
    /// From the bottom of a card to the bottom of an earlier one.
    Lane([Pos2; 4]),
}

/// A link with its label.
#[derive(Debug, Clone)]
struct Route {
    path: Path,
    label: String,
    label_rect: Rect,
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
    run_id: String,
    routes: Arc<Routes>,
    /// The part of the graph that is shown.
    scene: Rect,
    /// The size of the area it is shown in.
    outer: Vec2,
    /// Whether nobody has moved the view since it was fitted.
    fitted: bool,
    /// The selected step the view was last moved for.
    revealed: Option<String>,
}

/// Draw the graph of `run`, filling `ui`.
///
/// # Arguments
///
/// * `ui` - the ui to fill.
/// * `palette` - the colours.
/// * `run` - the run, for the state of each step.
/// * `graph` - the run's graph.
/// * `selected` - id of the selected step.
/// * `fit` - whether the person asked to see the whole graph.
///
/// # Returns
///
/// The id of the step whose card was pressed.
pub(super) fn graph_ui(
    ui: &mut egui::Ui,
    palette: &Palette,
    run: &RunView,
    graph: &Graph,
    selected: Option<&str>,
    fit: bool,
) -> Option<String> {
    let area = ui.available_rect_before_wrap();
    let outer = area.size().max(Vec2::splat(1.0));
    let background = rgb(palette.m3.surface);
    ui.painter().rect(
        area,
        f32::from(radius::MD),
        background,
        Stroke::new(1.0, rgb(palette.m3.outline_variant)),
        egui::StrokeKind::Inside,
    );

    let slot = Id::unique("codemason_workflow_graph_view");
    let kept = ui
        .data(|d| d.get_temp::<View>(slot))
        .filter(|view| view.run_id == run.report.run.id && view.routes.graph == *graph);
    let mut view = kept.unwrap_or_else(|| View {
        run_id: run.report.run.id.clone(),
        routes: Arc::new(Routes::new(ui, graph)),
        scene: Rect::ZERO,
        outer,
        fitted: true,
        revealed: None,
    });
    let routes = Arc::clone(&view.routes);
    let whole = Rect::from_center_size(routes.bounds.center(), routes.bounds.size().max(outer));
    view.fitted |= fit;
    if view.fitted {
        view.scene = whole;
    } else if view.outer != outer {
        // A pane of another size shows more or less at the same zoom.
        let size = view.scene.size() * outer / view.outer;
        view.scene = Rect::from_center_size(view.scene.center(), size);
    }
    view.outer = outer;
    if view.revealed.as_deref() != selected {
        view.revealed = selected.map(str::to_string);
        if let Some(card) = selected.and_then(|id| routes.cards.get(id)) {
            view.reveal(*card);
        }
    }

    let fitting = (outer / whole.size()).min_elem();
    let zoom = Rangef::new(ZOOM.min.min(fitting), ZOOM.max);
    let before = view.scene;
    let drawn = Scene::new()
        .zoom_range(zoom)
        .show(ui, &mut view.scene, |ui| {
            for link in &routes.links {
                link.draw(ui, palette, background);
            }
            let to_window = ui.ctx().layer_transform_to_global(ui.layer_id());
            let mut clicked = None;
            let mut focused = None;
            for step in &run.steps {
                let Some(rect) = routes.cards.get(&step.id) else {
                    continue;
                };
                let card = card_of(step, selected == Some(step.id.as_str()));
                let response = ui
                    .push_id(&step.id, |ui| step_card(ui, palette, *rect, &card))
                    .inner;
                owns_keys(ui, &response);
                // egui leaves the zoom and pan of a scene out of what it tells
                // assistive technology, which would look for the card elsewhere.
                if let Some(at) = to_window {
                    ui.ctx().accesskit_node_builder(response.id, |node| {
                        let zoom = f64::from(at.scaling);
                        node.set_transform(Affine::new([
                            zoom,
                            0.0,
                            0.0,
                            zoom,
                            f64::from(at.translation.x),
                            f64::from(at.translation.y),
                        ]));
                    });
                }
                if response.clicked() {
                    clicked = Some(step.id.clone());
                }
                if response.gained_focus() {
                    focused = Some(*rect);
                }
            }
            (clicked, focused)
        });
    view.fitted &= view.scene == before;
    let (clicked, focused) = drawn.inner;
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
    ui.data_mut(|d| d.insert_temp(slot, view));
    clicked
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
            let end = Pos2::new(to.left(), ports.arrive[&index]);
            let bend = Vec2::new(((end.x - start.x).abs() / 2.0).max(MARGIN), 0.0);
            [start, start + bend, end - bend, end]
        };
        // The links that need a way around go to the top of a card's edge, where
        // they cross no other link of that card on their way up.
        let direct = Ports::new(graph, &cards, &BTreeSet::new());
        let around: BTreeSet<usize> = (graph.links.iter().enumerate())
            .filter(|(_, link)| !link.repeat)
            .filter_map(|(index, link)| Some((index, ends(link)?)))
            .filter(|(index, ends)| crosses(&curve(&direct, *index, *ends), *ends, &cards))
            .map(|(index, _)| index)
            .collect();
        let ports = Ports::new(graph, &cards, &around);

        let mut lanes = Lanes::new(&cards, bounds);
        let mut paths = Vec::new();
        for (index, link) in graph.links.iter().enumerate() {
            let Some(ends) = ends(link) else {
                continue;
            };
            let path = if link.repeat {
                Path::Lane(lanes.below(ends.0, ends.1))
            } else {
                let direct = curve(&ports, index, ends);
                let way = if crosses(&direct, ends, &cards) {
                    lanes.around(ends, direct[0], direct[3])
                } else {
                    None
                };
                way.map_or(Path::Curve(direct), Path::Around)
            };
            paths.push((path, &link.label));
        }

        let mut labels: Vec<Rect> = Vec::new();
        let mut links = Vec::new();
        for (index, (path, label)) in paths.iter().enumerate() {
            let others = (paths.iter().enumerate())
                .filter(|(other, _)| *other != index)
                .flat_map(|(_, (path, _))| path.legs());
            let taken: Vec<Rect> = (cards.values().copied())
                .chain(labels.iter().copied())
                .chain(others)
                .collect();
            let size = label_galley(ui, label, Color32::PLACEHOLDER).size();
            let label_rect = place_label(path, size + Vec2::new(space::XS, 0.0), &taken);
            labels.push(label_rect);
            bounds = path.points().iter().fold(bounds, |all, at| {
                all.union(Rect::from_center_size(*at, Vec2::ZERO))
            });
            bounds = bounds.union(label_rect);
            links.push(Route {
                path: path.clone(),
                label: (*label).clone(),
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
}

/// The height at which each link leaves and reaches its cards, by the link's
/// place in the graph. The links of one edge are spread over it, so that two
/// links between the same cards are two lines.
struct Ports {
    leave: BTreeMap<usize, f32>,
    arrive: BTreeMap<usize, f32>,
}

impl Ports {
    /// The ports of every link of `graph`. The links in `first` come before the
    /// others of their card.
    fn new(graph: &Graph, cards: &BTreeMap<String, Rect>, first: &BTreeSet<usize>) -> Self {
        let mut out: BTreeMap<&str, Vec<Port>> = BTreeMap::new();
        let mut into: BTreeMap<&str, Vec<Port>> = BTreeMap::new();
        for (index, link) in graph.links.iter().enumerate() {
            if link.repeat {
                continue;
            }
            if let (Some(from), Some(to)) = (cards.get(&link.from), cards.get(&link.to)) {
                let far = (to.left() - from.left()).abs();
                let height = |card: &Rect| {
                    if first.contains(&index) {
                        f32::NEG_INFINITY
                    } else {
                        card.top()
                    }
                };
                out.entry(&link.from)
                    .or_default()
                    .push((height(to), far, index));
                into.entry(&link.to)
                    .or_default()
                    .push((height(from), far, index));
            }
        }
        Self {
            leave: spread(out, cards),
            arrive: spread(into, cards),
        }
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
    let shape = bezier(curve);
    let at = |n: u8| shape.sample(f32::from(n) / f32::from(PIECES));
    (0..PIECES).any(|n| {
        let piece = Rect::from_two_pos(at(n), at(n + 1));
        near.iter().any(|card| card.intersects(piece))
    })
}

/// `points` as a curve that can be sampled.
fn bezier(points: &[Pos2; 4]) -> CubicBezierShape {
    CubicBezierShape::from_points_stroke(*points, false, Color32::TRANSPARENT, Stroke::NONE)
}

/// The straight ways between the cards that links have taken so far.
struct Lanes<'a> {
    cards: &'a BTreeMap<String, Rect>,
    /// The room of all cards.
    room: Rect,
    /// The room each lane keeps free of others.
    level: Vec<Rect>,
    /// The same for the ways up and down to the lanes.
    upright: Vec<Rect>,
}

impl<'a> Lanes<'a> {
    const fn new(cards: &'a BTreeMap<String, Rect>, room: Rect) -> Self {
        Self {
            cards,
            room,
            level: Vec::new(),
            upright: Vec::new(),
        }
    }

    /// Whether the straight way from `a` to `b` touches no card but `own`.
    fn is_clear(&self, a: Pos2, b: Pos2, own: Option<Rect>) -> bool {
        let way = Rect::from_two_pos(a, b).expand(1.0);
        let mut cards = self.cards.values();
        cards.all(|card| own == Some(*card) || !card.intersects(way))
    }

    /// The room of the lane at height `y` between two places.
    fn lane(y: f32, from: f32, to: f32) -> Rect {
        Rect::from_two_pos(Pos2::new(from, y), Pos2::new(to, y)).expand(LANE / 2.0 - 1.0)
    }

    /// Whether another link has a lane there.
    fn is_free(&self, lane: Rect) -> bool {
        self.level.iter().all(|used| !used.intersects(lane))
    }

    /// The way of a repeat link: down from `from`, along a lane and up to `to`.
    ///
    /// The lane is right below the two cards when it is free there, else below
    /// every card.
    fn below(&mut self, from: Rect, to: Rect) -> [Pos2; 4] {
        let start = Pos2::new(from.center().x + LANE_PORT, from.bottom());
        let end = Pos2::new(to.center().x - LANE_PORT, to.bottom());
        let at = |y: f32| [start, Pos2::new(start.x, y), Pos2::new(end.x, y), end];
        let near = start.y.max(end.y) + LANE;
        let way = at(near);
        // The first and last leg start on the edge of their own card.
        let clear = self.is_clear(way[0], way[1], Some(from))
            && self.is_clear(way[1], way[2], None)
            && self.is_clear(way[2], way[3], Some(to));
        let y = if clear && self.is_free(Self::lane(near, start.x, end.x)) {
            near
        } else {
            self.outside(self.room.bottom(), LANE, start.x, end.x)
        };
        self.level.push(Self::lane(y, start.x, end.x));
        at(y)
    }

    /// The first free height beyond every card, going from `edge` by `step`.
    fn outside(&self, edge: f32, step: f32, from: f32, to: f32) -> f32 {
        // One more than there are lanes: at least one of them is free.
        (1..=self.level.len() + 1)
            .map(|place| step.mul_add(place as f32, edge))
            .find(|y| self.is_free(Self::lane(*y, from, to)))
            .unwrap_or(edge + step)
    }

    /// The way of a link from `start` to `end`, on the edges of the cards
    /// `ends`, that touches no other card: out of the card, up to a lane, along
    /// it, down, and into the other card.
    ///
    /// The lane is right above the two cards, else above every card, else below
    /// one or both of them, else below every card. `None` when a card in the way
    /// blocks each of these.
    fn around(&mut self, ends: (Rect, Rect), start: Pos2, end: Pos2) -> Option<[Pos2; 6]> {
        let (from, to) = ends;
        let above = from.top().min(to.top()) - LANE;
        let below = from.bottom().max(to.bottom()) + LANE;
        let heights = [
            above,
            self.outside(self.room.top(), -LANE, start.x, end.x),
            from.top() - LANE,
            to.top() - LANE,
            from.bottom() + LANE,
            to.bottom() + LANE,
            below,
            self.outside(self.room.bottom(), LANE, start.x, end.x),
        ];
        let way = heights.into_iter().find_map(|y| {
            let out = self.turn(start, y, 1.0, from)?;
            let into = self.turn(end, y, -1.0, to)?;
            let (a, b) = (Pos2::new(out, y), Pos2::new(into, y));
            (self.is_clear(a, b, None) && self.is_free(Self::lane(y, out, into))).then_some([
                start,
                Pos2::new(out, start.y),
                a,
                b,
                Pos2::new(into, end.y),
                end,
            ])
        })?;
        self.level.push(Self::lane(way[2].y, way[2].x, way[3].x));
        self.upright.push(Self::riser(way[1], way[2]));
        self.upright.push(Self::riser(way[3], way[4]));
        Some(way)
    }

    /// The room of the way up or down from `a` to `b`.
    fn riser(a: Pos2, b: Pos2) -> Rect {
        Rect::from_two_pos(a, b).expand(3.0)
    }

    /// Where a link that leaves its card `own` at `port`, to the right for a
    /// `side` of 1 and to the left for -1, can turn towards height `y`.
    fn turn(&self, port: Pos2, y: f32, side: f32, own: Rect) -> Option<f32> {
        TURNS
            .into_iter()
            .map(|away| side.mul_add(away, port.x))
            .find(|x| {
                let (corner, lane) = (Pos2::new(*x, port.y), Pos2::new(*x, y));
                let riser = Self::riser(corner, lane);
                self.is_clear(port, corner, Some(own))
                    && self.is_clear(corner, lane, None)
                    && self.upright.iter().all(|used| !used.intersects(riser))
            })
    }
}

/// The place of a label of `size` on `path`: the middle, or the nearest place
/// to it that covers nothing of what is `taken`.
fn place_label(path: &Path, size: Vec2, taken: &[Rect]) -> Rect {
    let on_path = |t: f32| match path {
        Path::Curve(points) => bezier(points).sample(t),
        Path::Around([_, _, left, right, _, _]) | Path::Lane([_, left, right, _]) => {
            left.lerp(*right, t)
        }
    };
    let free = |rect: &Rect| {
        let clear = rect.expand(1.0);
        taken.iter().all(|r| !r.intersects(clear))
    };
    let middle = Rect::from_center_size(on_path(0.5), size);
    // A label off its link could be taken for another link's, so every place on
    // the link comes first.
    (0..=18_i16)
        .map(|n| f32::from(n) / 40.0)
        .flat_map(|away| [0.5 - away, 0.5 + away])
        .map(|t| Rect::from_center_size(on_path(t), size))
        .chain((1..=LABEL_TRIES).flat_map(|n| {
            let shift = Vec2::new(0.0, f32::from(n) * size.y / 2.0);
            [middle.translate(shift), middle.translate(-shift)]
        }))
        .find(free)
        .unwrap_or(middle)
}

impl Path {
    /// The points that give the path its shape.
    const fn points(&self) -> &[Pos2] {
        match self {
            Self::Curve(points) | Self::Lane(points) => points,
            Self::Around(points) => points,
        }
    }

    /// The straight legs of a path that has them, for labels to stay off. A
    /// curve is left out: between two columns there is no room beside it.
    fn legs(&self) -> impl Iterator<Item = Rect> {
        let points = match self {
            Self::Curve(_) => &[],
            Self::Around(_) | Self::Lane(_) => self.points(),
        };
        points
            .windows(2)
            .map(|leg| Rect::from_two_pos(leg[0], leg[1]))
    }
}

impl Route {
    /// Draw the link and its label.
    fn draw(&self, ui: &egui::Ui, palette: &Palette, background: Color32) {
        let colour = rgb(palette.m3.outline);
        let painter = ui.painter();
        let (tip, back) = match &self.path {
            Path::Curve(points) => {
                painter.add(CubicBezierShape::from_points_stroke(
                    *points,
                    false,
                    Color32::TRANSPARENT,
                    Stroke::new(1.5, colour),
                ));
                (points[3], Vec2::new(-1.0, 0.0))
            }
            Path::Around(points) => {
                painter.add(Shape::line(points.to_vec(), Stroke::new(1.5, colour)));
                (points[5], Vec2::new(-1.0, 0.0))
            }
            Path::Lane(points) => {
                let length: f32 = points.windows(2).map(|leg| leg[0].distance(leg[1])).sum();
                let dash = DASH.max(length / (2.0 * MAX_DASHES));
                painter.extend(Shape::dashed_line(
                    points,
                    Stroke::new(1.5, colour),
                    dash,
                    dash,
                ));
                (points[3], Vec2::new(0.0, 1.0))
            }
        };
        let base = tip + back * ARROW.x;
        let side = back.rot90() * ARROW.y;
        painter.add(Shape::convex_polygon(
            vec![tip, base + side, base - side],
            colour,
            Stroke::NONE,
        ));
        if ui.is_rect_visible(self.label_rect) {
            let ink = rgb(palette.m3.on_surface_variant);
            let label = label_galley(ui, &self.label, ink);
            painter.rect_filled(self.label_rect, 0.0, background);
            painter.galley(self.label_rect.center() - label.size() / 2.0, label, ink);
        }
    }
}

/// A link's label, laid out.
fn label_galley(ui: &egui::Ui, label: &str, colour: Color32) -> Arc<egui::Galley> {
    text_galley(ui, label, FontId::proportional(text_size::SMALL), colour)
}
