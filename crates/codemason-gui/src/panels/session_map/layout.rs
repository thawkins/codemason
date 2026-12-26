//! Where each card and line of the session map goes.
//!
//! A box holds one column of sessions, each with its loop, spec and agent cards
//! below it, and one column of requests at its right. A line between
//! neighbours is straight. Every other line runs where no card can be: in a
//! gutter at the side of its box, in the gap above a session's block, below the
//! cards of a box, between two columns of boxes or below all boxes.
//!
//! Dependencies: `codemason_app_core::session_map` for the snapshot, and egui's
//! geometry types. Nothing here draws or reads anything.

use std::collections::HashMap;

use codemason_app_core::session_map::{MapProject, MapSession, Snapshot, Work};
use codemason_storage::RequestKey;
use egui::{Pos2, Rect, Vec2, pos2, vec2};

/// Size of a session's card.
pub const SESSION_CARD: Vec2 = vec2(250.0, 74.0);
/// Size of a loop or spec card.
pub const RUN_CARD: Vec2 = vec2(400.0, 74.0);
/// Size of an agent's card.
pub const AGENT_CARD: Vec2 = vec2(222.0, 32.0);
/// Size of a request's card.
pub const REQUEST_CARD: Vec2 = vec2(236.0, 74.0);
/// How far a card stands right of the one it hangs below.
pub const INDENT: f32 = 28.0;
/// Room at the sides and the bottom of a box.
pub const LANE_PADDING: f32 = 26.0;
/// Room at the top of a box, for its title and the lines above the first block.
pub const LANE_HEADER: f32 = 48.0;
/// The least room between two boxes.
pub const LANE_GAP: f32 = 16.0;
/// Room between a session and the request column, for the label `opened`.
const OPENED_GAP: f32 = 86.0;
/// Room between a session and the cards below it, and between those.
const STACK_GAP: f32 = 12.0;
/// Room between two sessions' blocks and between two requests, for a label.
const BLOCK_GAP: f32 = 54.0;
/// The part of the gap above a block in which lines run level.
const ROUTE_CHANNEL: f32 = 14.0;
/// Distance between two upright lines in a gutter.
const TRACK: f32 = 12.0;
/// How far left of a session's right edge a line leaves its top.
const TOP_EXIT: f32 = 24.0;

/// Names one card of the map.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CardId {
    /// A session, by its id.
    Session(String),
    /// The loop card of a session, by the session's id.
    Loop(String),
    /// The spec card of a session, by the session's id.
    Spec(String),
    /// An agent, by its key.
    Agent(String),
    /// A pull/merge request.
    Request(RequestKey),
}

/// What a line says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    /// From a session to its request.
    Opened,
    /// From a session or an agent to what runs below it.
    Agent,
    /// From a fork to its source.
    ForkedFrom,
    /// From a request to the one that has to be merged first.
    WaitsFor,
}

/// One line between two cards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// The card it starts at.
    pub from: CardId,
    /// The card it ends at.
    pub to: CardId,
    /// What it says.
    pub kind: LineKind,
    /// Its corners, from `from` to `to`; every segment is level or upright.
    pub points: Vec<Pos2>,
    /// Whether work is going on along it.
    pub is_live: bool,
}

/// One project's box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lane {
    /// The project's id, as in the snapshot.
    pub project: String,
    /// The box, with its title at the top.
    pub rect: Rect,
}

/// The map, with `(0, 0)` at its top left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapLayout {
    /// The boxes, in the order of the snapshot.
    pub lanes: Vec<Lane>,
    /// Every card and where it is.
    pub cards: Vec<(CardId, Rect)>,
    /// The lines.
    pub lines: Vec<Line>,
    /// What all of it takes.
    pub size: Vec2,
}

/// A card within its box, before the box has its place.
#[derive(Debug, Clone, Copy)]
struct Placed {
    /// The index of the box.
    lane: usize,
    /// Relative to the top of the box and the left of its session column.
    rect: Rect,
    /// Its session's or request's place in its column.
    row: usize,
    /// The top of the block of the session it is or hangs below.
    block: f32,
}

/// The cards of one box.
#[derive(Debug, Default)]
struct Content {
    /// The right edge of the rightmost card.
    right: f32,
    /// The bottom edge of the lowest card.
    bottom: f32,
}

/// The side of a box on which a gutter is.
#[derive(Debug, Clone, Copy)]
enum Side {
    /// For forks.
    Left,
    /// For requests.
    Right,
}

/// How a line gets from one card to the other.
#[derive(Debug)]
enum Route {
    /// Down the trunk of a tree and right to the child.
    Tree,
    /// One segment, between neighbours.
    Straight,
    /// Through the gutters on this side, on track `n` of each box; `cross` is
    /// its number among the lines that leave their box.
    Gutter {
        side: Side,
        tracks: (usize, usize),
        cross: Option<usize>,
    },
}

/// A line before it has its corners.
struct Link {
    from: CardId,
    to: CardId,
    kind: LineKind,
    is_live: bool,
}

/// Puts the cards of `project`, box number `lane`, into `placed` and `order`.
fn place_cards(
    lane: usize,
    project: &MapProject,
    placed: &mut HashMap<CardId, Placed>,
    order: &mut Vec<CardId>,
) -> Content {
    // Requests stand right of every agent card, however deep it is nested.
    let deepest = project
        .sessions
        .iter()
        .flat_map(|s| s.agents.iter().map(|a| a.depth.max(1)))
        .max();
    let agents_right = deepest.map_or(0.0, |depth| (depth as f32).mul_add(INDENT, AGENT_CARD.x));
    let request_x = (SESSION_CARD.x + OPENED_GAP).max(agents_right + STACK_GAP);

    let mut content = Content::default();
    let mut put = |id: CardId, rect: Rect, row: usize, block: f32| {
        content.right = content.right.max(rect.right());
        content.bottom = content.bottom.max(rect.bottom());
        order.push(id.clone());
        placed.insert(
            id,
            Placed {
                lane,
                rect,
                row,
                block,
            },
        );
    };
    let mut block = LANE_HEADER;
    let mut request_row = 0;
    let mut request_next = block;
    for (row, session) in project.sessions.iter().enumerate() {
        let top = Rect::from_min_size(pos2(0.0, block), SESSION_CARD);
        put(CardId::Session(session.id.clone()), top, row, block);
        let mut y = top.bottom() + STACK_GAP;
        let runs_top = y;
        let runs = [
            session
                .loop_run
                .as_ref()
                .map(|_| CardId::Loop(session.id.clone())),
            session
                .spec_run
                .as_ref()
                .map(|_| CardId::Spec(session.id.clone())),
        ];
        for id in runs.into_iter().flatten() {
            put(
                id,
                Rect::from_min_size(pos2(INDENT, y), RUN_CARD),
                row,
                block,
            );
            y += RUN_CARD.y + STACK_GAP;
        }
        let runs_bottom = y - STACK_GAP;
        for agent in &session.agents {
            let x = agent.depth.max(1) as f32 * INDENT;
            let rect = Rect::from_min_size(pos2(x, y), AGENT_CARD);
            put(CardId::Agent(agent.key.clone()), rect, row, block);
            y += AGENT_CARD.y + STACK_GAP;
        }

        request_next = request_next.max(block);
        for request in project.requests.iter().filter(|r| r.owner == session.id) {
            // Not beside a run card, which reaches below this column.
            if runs_bottom > runs_top
                && request_next < runs_bottom
                && request_next + REQUEST_CARD.y > runs_top
            {
                request_next = runs_bottom + BLOCK_GAP;
            }
            let rect = Rect::from_min_size(pos2(request_x, request_next), REQUEST_CARD);
            let id = CardId::Request(request.key.clone());
            put(id, rect, request_row, block);
            request_row += 1;
            request_next += REQUEST_CARD.y + BLOCK_GAP;
        }
        block = (y - STACK_GAP + BLOCK_GAP).max(request_next);
    }
    content
}

/// The lines below the session of `session` to its run cards and agents.
fn tree_links(session: &MapSession, links: &mut Vec<Link>) {
    let top = CardId::Session(session.id.clone());
    let working = session.work == Work::Working;
    let runs = [
        session
            .loop_run
            .as_ref()
            .map(|_| CardId::Loop(session.id.clone())),
        session
            .spec_run
            .as_ref()
            .map(|_| CardId::Spec(session.id.clone())),
    ];
    links.extend(runs.into_iter().flatten().map(|to| Link {
        from: top.clone(),
        to,
        kind: LineKind::Agent,
        is_live: working,
    }));
    // The cards an agent can hang below, by depth.
    let mut above: Vec<(usize, CardId)> = Vec::new();
    for agent in &session.agents {
        let depth = agent.depth.max(1);
        above.retain(|(other, _)| *other < depth);
        let to = CardId::Agent(agent.key.clone());
        links.push(Link {
            from: above
                .last()
                .map_or_else(|| top.clone(), |(_, id)| id.clone()),
            to: to.clone(),
            kind: LineKind::Agent,
            is_live: agent.work == Work::Working,
        });
        above.push((depth, to));
    }
}

/// Every line of `snapshot`, also those to cards that are not there.
fn links_of(snapshot: &Snapshot) -> Vec<Link> {
    let mut links = Vec::new();
    for project in &snapshot.projects {
        for session in &project.sessions {
            tree_links(session, &mut links);
            let from = CardId::Session(session.id.clone());
            links.extend(session.requests.iter().map(|key| Link {
                from: from.clone(),
                to: CardId::Request(key.clone()),
                kind: LineKind::Opened,
                is_live: session.work == Work::Working,
            }));
            links.extend(session.forked_from.iter().map(|source| Link {
                from: from.clone(),
                to: CardId::Session(source.clone()),
                kind: LineKind::ForkedFrom,
                is_live: false,
            }));
        }
        for request in &project.requests {
            links.extend(request.waits_for.iter().map(|key| Link {
                from: CardId::Request(request.key.clone()),
                to: CardId::Request(key.clone()),
                kind: LineKind::WaitsFor,
                is_live: false,
            }));
        }
    }
    links
}

/// Whether nothing lies between the two cards of `link`.
fn is_straight(snapshot: &Snapshot, link: &Link, from: Placed, to: Placed, links: &[Link]) -> bool {
    if from.lane != to.lane {
        return false;
    }
    match link.kind {
        LineKind::Agent => false,
        LineKind::Opened => (from.rect.top() - to.rect.top()).abs() < 0.5,
        LineKind::ForkedFrom => {
            let upper = &snapshot.projects[from.lane].sessions[from.row.min(to.row)];
            from.row.abs_diff(to.row) == 1
                && upper.loop_run.is_none()
                && upper.spec_run.is_none()
                && upper.agents.is_empty()
        }
        // Of two requests that wait for each other, one line goes around.
        LineKind::WaitsFor => {
            from.row.abs_diff(to.row) == 1
                && (from.row < to.row
                    || !links.iter().any(|other| {
                        other.kind == link.kind
                            && (&other.from, &other.to) == (&link.to, &link.from)
                    }))
        }
    }
}

/// The room `tracks` upright lines take in a gutter.
fn width_of(tracks: usize) -> f32 {
    tracks as f32 * TRACK
}

/// How far into a gutter track `n` is.
fn track_offset(n: usize) -> f32 {
    width_of(n + 1)
}

/// The `n`-th of `count` places spread over `width` from `start`.
fn spread(start: f32, width: f32, n: usize, count: usize) -> f32 {
    start + width * (n + 1) as f32 / (count + 1) as f32
}

/// How many tracks and channels the routed lines take.
#[derive(Default)]
struct Tracks {
    /// Per box, in its left and right gutter.
    gutters: Vec<[usize; 2]>,
    /// Lines that leave their box.
    cross: usize,
    /// Per block, lines that run in the gap above it, by box and block top.
    above: HashMap<(usize, u32), usize>,
}

impl Tracks {
    /// Takes the next track of `side` in box `lane`.
    fn gutter(&mut self, lane: usize, side: Side) -> usize {
        let used = &mut self.gutters[lane][side as usize];
        *used += 1;
        *used - 1
    }
}

/// The boxes with their places, and the columns they stand in.
struct Boxes {
    rects: Vec<Rect>,
    /// The column of each box.
    column: Vec<usize>,
    /// The right edge of each column.
    column_right: Vec<f32>,
    /// The bottom of the lowest box.
    bottom: f32,
}

/// Puts each box of `sizes` below the shortest of `columns` columns.
fn stack_boxes(sizes: &[Vec2], columns: usize) -> Boxes {
    let columns = columns.clamp(1, sizes.len().max(1));
    let mut heights = vec![0.0_f32; columns];
    let mut widths = vec![0.0_f32; columns];
    let mut spots = Vec::with_capacity(sizes.len());
    for size in sizes {
        let mut shortest = 0;
        for n in 1..columns {
            if heights[n] < heights[shortest] {
                shortest = n;
            }
        }
        spots.push((shortest, heights[shortest]));
        heights[shortest] += size.y + LANE_GAP;
        widths[shortest] = widths[shortest].max(size.x);
    }
    let mut lefts = Vec::with_capacity(columns);
    let mut x = 0.0;
    for width in &widths {
        lefts.push(x);
        x += width + LANE_GAP;
    }
    let rects: Vec<Rect> = spots
        .iter()
        .zip(sizes)
        .map(|(&(n, y), size)| Rect::from_min_size(pos2(lefts[n], y), vec2(widths[n], size.y)))
        .collect();
    Boxes {
        bottom: rects.iter().fold(0.0, |low, r| low.max(r.bottom())),
        column: spots.iter().map(|&(n, _)| n).collect(),
        column_right: lefts.iter().zip(&widths).map(|(l, w)| l + w).collect(),
        rects,
    }
}

/// What the corners of a routed line are measured from.
struct Plan<'a> {
    boxes: &'a Boxes,
    contents: &'a [Content],
    tracks: &'a Tracks,
    /// The left of each box's session column.
    origins: &'a [f32],
}

impl Plan<'_> {
    /// The corners from the card at `end` to track `track` of the gutter;
    /// `over_top` leaves a session through the gap above it, because its own
    /// request stands between it and the right gutter.
    fn to_gutter(
        &self,
        end: Placed,
        rect: Rect,
        side: Side,
        track: usize,
        over_top: bool,
        above: &mut HashMap<(usize, u32), usize>,
    ) -> Vec<Pos2> {
        let origin = self.origins[end.lane];
        match side {
            Side::Left => {
                let x = origin - track_offset(track);
                vec![rect.left_center(), pos2(x, rect.center().y)]
            }
            Side::Right => {
                let x = origin + self.contents[end.lane].right + track_offset(track);
                if over_top {
                    let block = (end.lane, end.block.to_bits());
                    let used = above.entry(block).or_default();
                    let top = self.boxes.rects[end.lane].top() + end.block;
                    let count = self.tracks.above[&block];
                    let y = spread(top - ROUTE_CHANNEL, ROUTE_CHANNEL, *used, count);
                    *used += 1;
                    let start = pos2(rect.right() - TOP_EXIT, rect.top());
                    vec![start, pos2(start.x, y), pos2(x, y)]
                } else {
                    vec![rect.right_center(), pos2(x, rect.center().y)]
                }
            }
        }
    }

    /// The level line below the cards of box `lane` for crossing line `n`.
    fn below_cards(&self, lane: usize, n: usize) -> f32 {
        let top = self.boxes.rects[lane].top() + self.contents[lane].bottom;
        spread(top, LANE_PADDING, n, self.tracks.cross)
    }

    /// The upright line at the right of box `lane`'s column for crossing line
    /// `n`.
    fn beside_column(&self, lane: usize, n: usize) -> f32 {
        let right = self.boxes.column_right[self.boxes.column[lane]];
        spread(right, LANE_GAP, n, self.tracks.cross)
    }
}

/// Lays `snapshot` out with `columns` boxes side by side.
///
/// # Arguments
///
/// * `snapshot` - what the map shows.
/// * `columns` - the number of columns of boxes; 0 counts as 1.
///
/// # Returns
///
/// The boxes, cards and lines. A line to a card that is not in the snapshot is
/// left out.
#[must_use]
pub fn lay_out(snapshot: &Snapshot, columns: usize) -> MapLayout {
    let mut placed = HashMap::new();
    let mut order = Vec::new();
    let contents: Vec<Content> = snapshot
        .projects
        .iter()
        .enumerate()
        .map(|(lane, project)| place_cards(lane, project, &mut placed, &mut order))
        .collect();

    // How each line runs, and so how wide the gutters are.
    let links = links_of(snapshot);
    let mut tracks = Tracks {
        gutters: vec![[0; 2]; contents.len()],
        ..Tracks::default()
    };
    let mut routes: Vec<(&Link, Placed, Placed, Route)> = Vec::new();
    for link in &links {
        let (Some(&from), Some(&to)) = (placed.get(&link.from), placed.get(&link.to)) else {
            continue;
        };
        if link.from == link.to {
            continue;
        }
        let route = if link.kind == LineKind::Agent {
            Route::Tree
        } else if is_straight(snapshot, link, from, to, &links) {
            Route::Straight
        } else {
            let side = if link.kind == LineKind::ForkedFrom {
                Side::Left
            } else {
                Side::Right
            };
            let first = tracks.gutter(from.lane, side);
            let cross = (from.lane != to.lane).then(|| {
                tracks.cross += 1;
                tracks.cross - 1
            });
            let second = match cross {
                Some(_) => tracks.gutter(to.lane, side),
                None => first,
            };
            if link.kind == LineKind::Opened {
                let block = (from.lane, from.block.to_bits());
                *tracks.above.entry(block).or_default() += 1;
            }
            Route::Gutter {
                side,
                tracks: (first, second),
                cross,
            }
        };
        routes.push((link, from, to, route));
    }

    let sizes: Vec<Vec2> = contents
        .iter()
        .zip(&tracks.gutters)
        .map(|(content, [left, right])| {
            vec2(
                width_of(left + right) + 2.0f32.mul_add(LANE_PADDING, content.right),
                content.bottom + LANE_PADDING,
            )
        })
        .collect();
    let boxes = stack_boxes(&sizes, columns);
    let origins: Vec<f32> = boxes
        .rects
        .iter()
        .zip(&tracks.gutters)
        .map(|(rect, [left, _])| rect.left() + LANE_PADDING + width_of(*left))
        .collect();
    let on_map = |card: Placed| {
        card.rect
            .translate(vec2(origins[card.lane], boxes.rects[card.lane].top()))
    };
    let plan = Plan {
        boxes: &boxes,
        contents: &contents,
        tracks: &tracks,
        origins: &origins,
    };

    let mut above = HashMap::new();
    let lines: Vec<Line> = routes
        .into_iter()
        .map(|(link, from, to, route)| {
            let (start, end) = (on_map(from), on_map(to));
            let points = match route {
                Route::Tree => {
                    let x = start.left() + INDENT / 2.0;
                    let y = end.center().y;
                    vec![pos2(x, start.bottom()), pos2(x, y), end.left_center()]
                }
                Route::Straight => match link.kind {
                    LineKind::Opened => vec![start.right_center(), end.left_center()],
                    _ if start.top() < end.top() => {
                        vec![start.center_bottom(), end.center_top()]
                    }
                    _ => vec![start.center_top(), end.center_bottom()],
                },
                Route::Gutter {
                    side,
                    tracks: (first, second),
                    cross,
                } => {
                    let over_top = link.kind == LineKind::Opened;
                    let mut points = plan.to_gutter(from, start, side, first, over_top, &mut above);
                    // It enters the target from the gutter, at its side.
                    let mut back = plan.to_gutter(to, end, side, second, false, &mut above);
                    back.reverse();
                    if let Some(n) = cross {
                        let (x, back_x) = (points[points.len() - 1].x, back[0].x);
                        let (y, back_y) =
                            (plan.below_cards(from.lane, n), plan.below_cards(to.lane, n));
                        let (column, back_column) = (
                            plan.beside_column(from.lane, n),
                            plan.beside_column(to.lane, n),
                        );
                        points.extend([pos2(x, y), pos2(column, y)]);
                        if plan.boxes.column[from.lane] != plan.boxes.column[to.lane] {
                            let bus = spread(boxes.bottom, LANE_GAP, n, tracks.cross);
                            points.extend([pos2(column, bus), pos2(back_column, bus)]);
                        }
                        points.extend([pos2(back_column, back_y), pos2(back_x, back_y)]);
                    }
                    points.extend(back);
                    points
                }
            };
            Line {
                from: link.from.clone(),
                to: link.to.clone(),
                kind: link.kind,
                points,
                is_live: link.is_live,
            }
        })
        .collect();

    let cards: Vec<(CardId, Rect)> = order
        .into_iter()
        .filter_map(|id| placed.get(&id).map(|&card| (id, on_map(card))))
        .collect();
    let lanes: Vec<Lane> = snapshot
        .projects
        .iter()
        .zip(&boxes.rects)
        .map(|(project, &rect)| Lane {
            project: project.id.clone(),
            rect,
        })
        .collect();
    let corners = lines.iter().flat_map(|line| line.points.iter().copied());
    let size = lanes
        .iter()
        .map(|lane| lane.rect.max)
        .chain(corners)
        .fold(Pos2::ZERO, Pos2::max)
        .to_vec2();
    MapLayout {
        lanes,
        cards,
        lines,
        size,
    }
}

/// The number of columns with which the map is largest when fitted into `view`.
///
/// # Arguments
///
/// * `snapshot` - what the map shows.
/// * `view` - the room there is for it.
///
/// # Returns
///
/// At least 1; of equally good numbers the smallest.
#[must_use]
pub fn best_columns(snapshot: &Snapshot, view: Vec2) -> usize {
    let mut best = (1, 0.0);
    for columns in 1..=snapshot.projects.len() {
        let size = lay_out(snapshot, columns).size;
        let scale = (view.x / size.x).min(view.y / size.y);
        if scale > best.1 {
            best = (columns, scale);
        }
    }
    best.0
}
