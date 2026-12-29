//! Where each card and line of the session map goes.
//!
//! A box holds one column of sessions, each with its loop, spec and agent cards
//! below it, and one column of requests at its right. A line between
//! neighbours is straight. A session's line to another of its requests
//! branches off in the gap between the two columns, unless a run card is in the
//! way. Every other line runs where no card can be: in a gutter at the side of
//! its box, in the gap above a session's block, below the cards of a box,
//! between two columns of boxes or below all boxes.
//!
//! Dependencies: `codemason_app_core::session_map` for the snapshot, and egui's
//! geometry types. Nothing here draws or reads anything.

use std::collections::{HashMap, HashSet};

use codemason_app_core::session_map::{
    MapAgent, MapProject, MapSession, RequestStatus, Snapshot, SpecRunState, Work, needs_answer,
};
use codemason_storage::RequestKey;
use egui::{Pos2, Rect, Vec2, pos2, vec2};

/// Size of a session's card.
pub const SESSION_CARD: Vec2 = vec2(250.0, 74.0);
/// Size of a loop or spec card.
pub const RUN_CARD: Vec2 = vec2(400.0, 74.0);
/// Size of one with two buttons, which would leave its last line little room.
pub const HIGH_RUN_CARD: Vec2 = vec2(400.0, 108.0);
/// Size of an agent's card.
pub const AGENT_CARD: Vec2 = vec2(222.0, 32.0);
/// What the button of an agent that asks takes right of its card, with the gap.
pub const ANSWER_ROOM: f32 = 90.0;
/// Size of a request's card.
pub const REQUEST_CARD: Vec2 = vec2(236.0, 74.0);
/// How far a card stands right of the one it hangs below.
pub const INDENT: f32 = 28.0;
/// Room at the sides of a box, and the least at its bottom.
pub const LANE_PADDING: f32 = 26.0;
/// Room at the top of a box, for its title and the lines above the first block.
pub const LANE_HEADER: f32 = 48.0;
/// The least room between two boxes; more between columns that lines run in.
pub const LANE_GAP: f32 = 16.0;
/// Room between a session and the request column, for the label `opened`.
const OPENED_GAP: f32 = 86.0;
/// Room between a session and the cards below it, and between those.
const STACK_GAP: f32 = 12.0;
/// Room between two sessions' blocks and between two requests, for a label.
const BLOCK_GAP: f32 = 54.0;
/// The least part of the gap above a block in which lines run level.
const ROUTE_CHANNEL: f32 = 14.0;
/// The least distance between two lines that run side by side.
const LINE_SPACING: f32 = 4.0;
/// How far left of the request column a session's line branches off.
const TRUNK_INSET: f32 = 16.0;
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
    /// Down a trunk in the gap between the columns to a session's own request.
    Branch,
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

/// The width of a channel in which `lines` lines run side by side.
fn channel(least: f32, lines: usize) -> f32 {
    least.max(LINE_SPACING * (lines + 1) as f32)
}

/// How many of `session`'s lines to requests run in the gap above its block:
/// those to requests that are not its own, and, past a run card, those to its
/// own requests but the first.
fn lines_above(project: &MapProject, session: &MapSession, known: &HashSet<&RequestKey>) -> usize {
    let has_runs = session.loop_run.is_some() || session.spec_run.is_some();
    let beside = if has_runs { 1 } else { usize::MAX };
    let own = project.requests.iter().filter(|r| r.owner == session.id);
    let direct: HashSet<&RequestKey> = own.take(beside).map(|r| &r.key).collect();
    session
        .requests
        .iter()
        .filter(|key| known.contains(key) && !direct.contains(key))
        .count()
}

/// Whether the card of `agent` has a button that leads to its question. An agent
/// without a session has none, as there is nowhere to go.
pub(super) const fn has_answer(agent: &MapAgent) -> bool {
    agent.session_id.is_some() && needs_answer(agent.work)
}

/// Whether a spec run is over, so that its card has the buttons for that.
pub(super) const fn has_ended(state: &SpecRunState) -> bool {
    match state {
        SpecRunState::Running | SpecRunState::Paused => false,
        SpecRunState::Stopped(_) | SpecRunState::Finished(_) => true,
    }
}

/// Puts the cards of `project`, box number `lane`, into `placed` and `order`.
/// `known` are the requests of all boxes.
fn place_cards(
    lane: usize,
    project: &MapProject,
    known: &HashSet<&RequestKey>,
    placed: &mut HashMap<CardId, Placed>,
    order: &mut Vec<CardId>,
) -> Content {
    // Requests stand right of every agent card, however deep it is nested.
    // One that asks has a button beside it.
    let agents = project.sessions.iter().flat_map(|s| &s.agents);
    let agents_right = agents.fold(0.0_f32, |right, agent| {
        let button = if has_answer(agent) { ANSWER_ROOM } else { 0.0 };
        right.max((agent.depth.max(1) as f32).mul_add(INDENT, AGENT_CARD.x) + button)
    });
    // Room for the trunk of the session's lines right of those cards.
    let request_x = (SESSION_CARD.x + OPENED_GAP).max(2.0f32.mul_add(STACK_GAP, agents_right));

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
        // A gap with many lines in it is higher.
        block += channel(ROUTE_CHANNEL, lines_above(project, session, known)) - ROUTE_CHANNEL;
        let top = Rect::from_min_size(pos2(0.0, block), SESSION_CARD);
        put(CardId::Session(session.id.clone()), top, row, block);
        let mut y = top.bottom() + STACK_GAP;
        let runs_top = y;
        let runs = [
            session
                .loop_run
                .as_ref()
                .map(|run| (CardId::Loop(session.id.clone()), run.can_resume())),
            session
                .spec_run
                .as_ref()
                .map(|run| (CardId::Spec(session.id.clone()), has_ended(&run.state))),
        ];
        for (id, has_two_buttons) in runs.into_iter().flatten() {
            let size = if has_two_buttons {
                HIGH_RUN_CARD
            } else {
                RUN_CARD
            };
            put(id, Rect::from_min_size(pos2(INDENT, y), size), row, block);
            y += size.y + STACK_GAP;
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
    content.right = content.right.max(agents_right);
    content
}

/// The lines below the session of `session` to its run cards and agents.
fn tree_links(session: &MapSession, links: &mut Vec<Link>) {
    let top = CardId::Session(session.id.clone());
    let working = session.work == Work::Working;
    // With each run card, whether its run goes on.
    let runs = [
        session
            .loop_run
            .as_ref()
            .map(|run| (CardId::Loop(session.id.clone()), run.is_running())),
        session.spec_run.as_ref().map(|run| {
            let goes_on = run.state == SpecRunState::Running;
            (CardId::Spec(session.id.clone()), goes_on)
        }),
    ];
    links.extend(runs.into_iter().flatten().map(|(to, goes_on)| Link {
        from: top.clone(),
        to,
        kind: LineKind::Agent,
        is_live: working && goes_on,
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
    // Of two lines that point at each other, one goes around.
    let is_second = || {
        from.row > to.row
            && links.iter().any(|other| {
                other.kind == link.kind && (&other.from, &other.to) == (&link.to, &link.from)
            })
    };
    match link.kind {
        LineKind::Agent => false,
        LineKind::Opened => (from.rect.top() - to.rect.top()).abs() < 0.5,
        LineKind::ForkedFrom => {
            let upper = &snapshot.projects[from.lane].sessions[from.row.min(to.row)];
            from.row.abs_diff(to.row) == 1
                && upper.loop_run.is_none()
                && upper.spec_run.is_none()
                && upper.agents.is_empty()
                && !is_second()
        }
        LineKind::WaitsFor => from.row.abs_diff(to.row) == 1 && !is_second(),
    }
}

/// Whether `link` goes from a session to a request in its own block with no run
/// card between them.
fn is_branch(snapshot: &Snapshot, link: &Link, from: Placed, to: Placed) -> bool {
    if link.kind != LineKind::Opened || from.lane != to.lane {
        return false;
    }
    let session = &snapshot.projects[from.lane].sessions[from.row];
    (from.block - to.block).abs() < 0.5 && session.loop_run.is_none() && session.spec_run.is_none()
}

/// How far below the middle of a card's side a routed line meets it, so that
/// lines that go different ways do not lie on each other.
const fn port_offset(kind: LineKind, is_end: bool) -> f32 {
    match (kind, is_end) {
        (LineKind::Opened, true) => -16.0,
        (LineKind::WaitsFor, true) => 16.0,
        (LineKind::ForkedFrom, false) => -12.0,
        (LineKind::ForkedFrom, true) => 12.0,
        (LineKind::Opened | LineKind::WaitsFor, false) | (LineKind::Agent, _) => 0.0,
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
    /// The room right of each column.
    column_gap: f32,
}

/// Puts each box of `sizes` below the shortest of `columns` columns, which
/// stand `column_gap` apart.
fn stack_boxes(sizes: &[Vec2], columns: usize, column_gap: f32) -> Boxes {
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
        x += width + column_gap;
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
        column_gap,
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
    /// The corners from the card at `end` to track `track` of the gutter,
    /// leaving its side `offset` below the middle. `over_top` instead leaves a
    /// session through the gap above it, because a card stands between it and
    /// the right gutter.
    fn to_gutter(
        &self,
        end: Placed,
        rect: Rect,
        side: Side,
        track: usize,
        offset: f32,
        over_top: bool,
        above: &mut HashMap<(usize, u32), usize>,
    ) -> Vec<Pos2> {
        let origin = self.origins[end.lane];
        match side {
            Side::Left => {
                let x = origin - track_offset(track);
                let y = rect.center().y + offset;
                vec![pos2(rect.left(), y), pos2(x, y)]
            }
            Side::Right => {
                let x = origin + self.contents[end.lane].right + track_offset(track);
                if over_top {
                    let block = (end.lane, end.block.to_bits());
                    let used = above.entry(block).or_default();
                    let top = self.boxes.rects[end.lane].top() + end.block;
                    let count = self.tracks.above[&block];
                    let height = channel(ROUTE_CHANNEL, count);
                    let y = spread(top - height, height, *used, count);
                    *used += 1;
                    let start = pos2(rect.right() - TOP_EXIT, rect.top());
                    vec![start, pos2(start.x, y), pos2(x, y)]
                } else {
                    let y = rect.center().y + offset;
                    vec![pos2(rect.right(), y), pos2(x, y)]
                }
            }
        }
    }

    /// The level line below the cards of box `lane` for crossing line `n`.
    fn below_cards(&self, lane: usize, n: usize) -> f32 {
        let top = self.boxes.rects[lane].top() + self.contents[lane].bottom;
        let height = channel(LANE_PADDING, self.tracks.cross);
        spread(top, height, n, self.tracks.cross)
    }

    /// The upright line at the right of box `lane`'s column for crossing line
    /// `n`.
    fn beside_column(&self, lane: usize, n: usize) -> f32 {
        let right = self.boxes.column_right[self.boxes.column[lane]];
        spread(right, self.boxes.column_gap, n, self.tracks.cross)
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
    let known: HashSet<&RequestKey> = snapshot
        .projects
        .iter()
        .flat_map(|project| project.requests.iter().map(|r| &r.key))
        .collect();
    let contents: Vec<Content> = snapshot
        .projects
        .iter()
        .enumerate()
        .map(|(lane, project)| place_cards(lane, project, &known, &mut placed, &mut order))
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
        } else if is_branch(snapshot, link, from, to) {
            Route::Branch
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

    let below = channel(LANE_PADDING, tracks.cross);
    let sizes: Vec<Vec2> = contents
        .iter()
        .zip(&tracks.gutters)
        .map(|(content, [left, right])| {
            vec2(
                width_of(left + right) + 2.0f32.mul_add(LANE_PADDING, content.right),
                content.bottom + below,
            )
        })
        .collect();
    let column_gap = channel(LANE_GAP, tracks.cross);
    let boxes = stack_boxes(&sizes, columns, column_gap);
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

    // The button of a paused request hangs over the middle of its lower edge.
    let requests = snapshot.projects.iter().flat_map(|p| &p.requests);
    let paused: HashSet<&RequestKey> = requests
        .filter(|request| request.status == RequestStatus::AutofixPaused)
        .map(|request| &request.key)
        .collect();
    let has_button = |id: &CardId| matches!(id, CardId::Request(key) if paused.contains(key));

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
                    _ => {
                        let is_down = start.top() < end.top();
                        let (upper, card) = if is_down {
                            (&link.from, start)
                        } else {
                            (&link.to, end)
                        };
                        let x = if has_button(upper) {
                            card.left() + card.width() / 4.0
                        } else {
                            card.center().x
                        };
                        if is_down {
                            vec![pos2(x, start.bottom()), pos2(x, end.top())]
                        } else {
                            vec![pos2(x, start.top()), pos2(x, end.bottom())]
                        }
                    }
                },
                Route::Branch => {
                    let trunk = end.left() - TRUNK_INSET;
                    vec![
                        start.right_center(),
                        pos2(trunk, start.center().y),
                        pos2(trunk, end.center().y),
                        end.left_center(),
                    ]
                }
                Route::Gutter {
                    side,
                    tracks: (first, second),
                    cross,
                } => {
                    let over_top = link.kind == LineKind::Opened;
                    let leave = port_offset(link.kind, false);
                    let mut points =
                        plan.to_gutter(from, start, side, first, leave, over_top, &mut above);
                    // It enters the target from the gutter, at its side.
                    let enter = port_offset(link.kind, true);
                    let mut back = plan.to_gutter(to, end, side, second, enter, false, &mut above);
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
                            let bus = spread(boxes.bottom, column_gap, n, tracks.cross);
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
