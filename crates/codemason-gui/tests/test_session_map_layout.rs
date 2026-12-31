//! The session map's layout: cards, boxes and lines.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use codemason_agent::session::loop_state::LoopSpec;
use codemason_app_core::app::SpecOutcome;
use codemason_app_core::session_map::{
    Counts, LoopEnd, MapAgent, MapLoop, MapProject, MapRequest, MapSession, MapSpec, RequestStatus,
    Snapshot, SpecRunState, Work,
};
use codemason_gui::panels::session_map::layout::{
    CardId, Line, LineKind, MapLayout, best_columns, lay_out,
};
use codemason_storage::RequestKey;
use egui::{Rect, vec2};

fn session(id: &str) -> MapSession {
    MapSession {
        id: id.to_string(),
        title: id.to_string(),
        branch: None,
        work: Work::Idle,
        turn_failed: false,
        since: None,
        forked_from: None,
        loop_run: None,
        spec_run: None,
        agents: Vec::new(),
        requests: Vec::new(),
        approvals: Vec::new(),
    }
}

fn agent(key: &str, depth: usize, work: Work) -> MapAgent {
    MapAgent {
        key: key.to_string(),
        session_id: None,
        name: key.to_string(),
        work,
        prompt: None,
        target: None,
        waits_for: Vec::new(),
        depth,
    }
}

fn key(number: u64) -> RequestKey {
    ("host".to_string(), "repo".to_string(), number)
}

fn request(number: u64, owner: &str, waits_for: &[u64]) -> MapRequest {
    MapRequest {
        key: key(number),
        title: String::new(),
        url: String::new(),
        status: RequestStatus::Open,
        detail: String::new(),
        owner: owner.to_string(),
        waits_for: waits_for.iter().map(|n| key(*n)).collect(),
    }
}

fn a_loop() -> MapLoop {
    MapLoop {
        spec: Arc::new(LoopSpec::new("coder", "goal")),
        steps: 1,
        tokens: Some(1),
        end: None,
        paused: None,
        last_check: None,
    }
}

fn a_spec() -> MapSpec {
    MapSpec {
        spec_id: "spec".to_string(),
        specs_root: "specs".into(),
        tasks: Vec::new(),
        state: SpecRunState::Running,
    }
}

fn project(id: &str, sessions: Vec<MapSession>, requests: Vec<MapRequest>) -> MapProject {
    MapProject {
        id: id.to_string(),
        name: id.to_string(),
        remote: None,
        sessions,
        requests,
    }
}

fn snapshot_of(projects: Vec<MapProject>) -> Snapshot {
    Snapshot {
        projects,
        counts: Counts::default(),
        waiting: Vec::new(),
    }
}

/// A xorshift generator, so that the snapshots are the same on every run.
struct Random(u64);

impl Random {
    fn below(&mut self, bound: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % bound
    }

    fn one_in(&mut self, n: u64) -> bool {
        self.below(n) == 0
    }
}

/// A snapshot with every kind of card and link, also between boxes and to
/// cards that are not there.
fn generated(random: &mut Random) -> Snapshot {
    let mut projects = Vec::new();
    let mut next_request = 0;
    let mut next_agent = 0;
    let session_count: Vec<u64> = (0..=random.below(5)).map(|_| 1 + random.below(5)).collect();
    let ids: Vec<String> = session_count
        .iter()
        .enumerate()
        .flat_map(|(p, n)| (0..*n).map(move |s| format!("s{p}-{s}")))
        .collect();
    let mut ids_left = ids.iter();
    for (p, count) in session_count.iter().enumerate() {
        let mut sessions = Vec::new();
        let mut requests = Vec::new();
        for _ in 0..*count {
            let mut s = session(ids_left.next().expect("an id per session"));
            if random.one_in(2) {
                s.work = Work::Working;
            }
            if random.one_in(4) {
                s.loop_run = Some(a_loop());
            }
            if random.one_in(4) {
                s.spec_run = Some(a_spec());
            }
            let mut depth = 0;
            for _ in 0..random.below(5) {
                depth = 1 + random.below(depth + 1);
                if random.one_in(20) {
                    depth = 12;
                }
                next_agent += 1;
                let work = if random.one_in(2) {
                    Work::Working
                } else {
                    Work::Done
                };
                s.agents
                    .push(agent(&format!("a{next_agent}"), depth as usize, work));
            }
            if random.one_in(3) {
                let other = random.below(ids.len() as u64 + 1) as usize;
                s.forked_from = Some(ids.get(other).cloned().unwrap_or("gone".into()));
            }
            for _ in 0..random.below(4) {
                next_request += 1;
                s.requests.push(key(next_request));
                requests.push(request(next_request, &s.id, &[]));
            }
            sessions.push(s);
        }
        projects.push(project(&format!("p{p}"), sessions, requests));
    }
    // Waits, loops among them, and requests that several sessions share.
    for p in &mut projects {
        for r in &mut p.requests {
            while next_request > 0 && random.one_in(3) {
                let other = key(1 + random.below(next_request + 1));
                if other != r.key && !r.waits_for.contains(&other) {
                    r.waits_for.push(other);
                }
            }
        }
        for s in &mut p.sessions {
            if next_request > 0 && random.one_in(5) {
                let shared = key(1 + random.below(next_request));
                if !s.requests.contains(&shared) {
                    s.requests.push(shared);
                }
            }
        }
    }
    snapshot_of(projects)
}

/// Runs `check` over 40 generated snapshots, each with 1 to 4 columns.
fn for_generated(check: impl Fn(&Snapshot, &MapLayout)) {
    let mut random = Random(0x5eed);
    for n in 0..40 {
        let snapshot = generated(&mut random);
        check(&snapshot, &lay_out(&snapshot, 1 + n % 4));
    }
}

fn rect(layout: &MapLayout, id: &CardId) -> Rect {
    let found = layout.cards.iter().find(|(card, _)| card == id);
    found.unwrap_or_else(|| panic!("no card {id:?}")).1
}

fn line<'a>(layout: &'a MapLayout, from: &CardId, to: &CardId) -> &'a Line {
    let found = layout.lines.iter().find(|l| &l.from == from && &l.to == to);
    found.unwrap_or_else(|| panic!("no line {from:?} {to:?}"))
}

fn session_id(id: &str) -> CardId {
    CardId::Session(id.to_string())
}

/// The cards of each project.
fn card_ids(project: &MapProject) -> Vec<CardId> {
    let mut ids = Vec::new();
    for s in &project.sessions {
        ids.push(session_id(&s.id));
        ids.extend(s.loop_run.iter().map(|_| CardId::Loop(s.id.clone())));
        ids.extend(s.spec_run.iter().map(|_| CardId::Spec(s.id.clone())));
        ids.extend(s.agents.iter().map(|a| CardId::Agent(a.key.clone())));
    }
    ids.extend(
        project
            .requests
            .iter()
            .map(|r| CardId::Request(r.key.clone())),
    );
    ids
}

#[test]
fn no_two_cards_overlap() {
    for_generated(|_, layout| {
        for (i, (a, first)) in layout.cards.iter().enumerate() {
            for (b, second) in &layout.cards[i + 1..] {
                assert!(
                    !first.shrink(0.5).intersects(second.shrink(0.5)),
                    "{a:?} {first:?} overlaps {b:?} {second:?}"
                );
            }
        }
        for (i, a) in layout.lanes.iter().enumerate() {
            for b in &layout.lanes[i + 1..] {
                assert!(!a.rect.shrink(0.5).intersects(b.rect.shrink(0.5)));
            }
        }
    });
}

#[test]
fn every_card_is_inside_its_box() {
    for_generated(|snapshot, layout| {
        assert_eq!(layout.lanes.len(), snapshot.projects.len());
        let mut count = 0;
        for (project, lane) in snapshot.projects.iter().zip(&layout.lanes) {
            assert_eq!(lane.project, project.id);
            for id in card_ids(project) {
                count += 1;
                let card = rect(layout, &id);
                assert!(lane.rect.contains_rect(card), "{id:?} {card:?}");
            }
            let size = Rect::from_min_size(egui::Pos2::ZERO, layout.size);
            assert!(size.contains_rect(lane.rect));
        }
        assert_eq!(layout.cards.len(), count);
    });
}

#[test]
fn lines_of_other_cards_cross_no_card() {
    for_generated(|_, layout| {
        let size = Rect::from_min_size(egui::Pos2::ZERO, layout.size);
        for line in &layout.lines {
            let (from, to) = (rect(layout, &line.from), rect(layout, &line.to));
            let ends = (line.points.first(), line.points.last());
            assert!(from.expand(0.5).contains(*ends.0.expect("points")));
            assert!(to.expand(0.5).contains(*ends.1.expect("points")));
            for pair in line.points.windows(2) {
                let step = pair[1] - pair[0];
                assert!(step.x.abs() < 0.1 || step.y.abs() < 0.1);
                assert!(size.contains(pair[0]) && size.contains(pair[1]));
                let segment = Rect::from_two_pos(pair[0], pair[1]);
                for (id, card) in &layout.cards {
                    let inner = card.shrink(0.5);
                    let crosses = segment.min.x < inner.max.x
                        && segment.max.x > inner.min.x
                        && segment.min.y < inner.max.y
                        && segment.max.y > inner.min.y;
                    assert!(!crosses, "{line:?} crosses {id:?} {card:?}");
                }
            }
        }
    });
}

#[test]
fn every_link_of_the_snapshot_has_one_line() {
    for_generated(|snapshot, layout| {
        let cards: HashSet<CardId> = snapshot.projects.iter().flat_map(card_ids).collect();
        let mut expected = 0;
        for project in &snapshot.projects {
            for s in &project.sessions {
                expected += s.agents.len();
                expected += usize::from(s.loop_run.is_some()) + usize::from(s.spec_run.is_some());
                expected += s
                    .forked_from
                    .iter()
                    .filter(|f| **f != s.id && cards.contains(&session_id(f)))
                    .count();
                expected += s
                    .requests
                    .iter()
                    .filter(|k| cards.contains(&CardId::Request((*k).clone())))
                    .count();
            }
            for r in &project.requests {
                expected += r
                    .waits_for
                    .iter()
                    .filter(|k| cards.contains(&CardId::Request((*k).clone())))
                    .count();
            }
        }
        assert_eq!(layout.lines.len(), expected);
    });
}

/// Whether `x` is in the gap between the sessions and the requests of the box of
/// session `from`.
fn is_between_the_columns(layout: &MapLayout, from: &CardId, x: f32) -> bool {
    let session = rect(layout, from);
    let lane = layout
        .lanes
        .iter()
        .find(|lane| lane.rect.contains_rect(session))
        .expect("the box of the session");
    let requests = layout
        .cards
        .iter()
        .filter(|(id, card)| matches!(id, CardId::Request(_)) && lane.rect.contains_rect(*card))
        .map(|(_, card)| card.left())
        .fold(f32::INFINITY, f32::min);
    session.right() < x && x < requests && requests.is_finite()
}

#[test]
fn lines_outside_the_trees_have_tracks_of_their_own() {
    for_generated(|_, layout| {
        let mut upright: HashMap<u32, Vec<(usize, f32, f32)>> = HashMap::new();
        for (n, line) in layout.lines.iter().enumerate() {
            if line.kind == LineKind::Agent {
                continue;
            }
            // The first and last segment leave a card, which lines may share.
            let inner = line.points.windows(2).skip(1);
            for pair in inner.take(line.points.len().saturating_sub(3)) {
                if (pair[0].x - pair[1].x).abs() < 0.1 {
                    let (a, b) = (pair[0].y.min(pair[1].y), pair[0].y.max(pair[1].y));
                    upright
                        .entry(pair[0].x.to_bits())
                        .or_default()
                        .push((n, a, b));
                }
            }
        }
        for (x, runs) in &upright {
            let x = f32::from_bits(*x);
            for (i, a) in runs.iter().enumerate() {
                for b in &runs[i + 1..] {
                    let (&(one, top, bottom), &(two, other_top, other_bottom)) = (a, b);
                    let apart = bottom <= other_top || other_bottom <= top;
                    let (first, second) = (&layout.lines[one], &layout.lines[two]);
                    let trunk = first.kind == LineKind::Opened
                        && second.kind == LineKind::Opened
                        && first.from == second.from
                        && is_between_the_columns(layout, &first.from, x);
                    assert!(one == two || apart || trunk, "{a:?} {b:?} at {x}");
                }
            }
        }
    });
}

#[test]
fn no_request_stands_beside_a_loop_or_spec_card() {
    for_generated(|snapshot, layout| {
        for project in &snapshot.projects {
            let ids = card_ids(project);
            for run in ids
                .iter()
                .filter(|id| matches!(id, CardId::Loop(_) | CardId::Spec(_)))
            {
                let run = rect(layout, run);
                for r in &project.requests {
                    let card = rect(layout, &CardId::Request(r.key.clone()));
                    assert!(card.max.y <= run.min.y || card.min.y >= run.max.y);
                }
            }
        }
    });
}

/// Two buttons take the room of the last line, which goes above them.
#[test]
fn a_run_card_with_two_buttons_is_higher() {
    let mut s = session("s");
    let mut run = a_loop();
    run.paused = Some("paused by you".to_string());
    s.loop_run = Some(run);
    let mut spec = a_spec();
    spec.state = SpecRunState::Stopped("it failed".to_string());
    s.spec_run = Some(spec);
    s.agents = vec![agent("a", 1, Work::Done)];
    let snapshot = snapshot_of(vec![project("p", vec![s], Vec::new())]);
    let layout = lay_out(&snapshot, 1);
    let run = rect(&layout, &CardId::Loop("s".to_string()));
    let spec = rect(&layout, &CardId::Spec("s".to_string()));
    assert_eq!(run.size(), vec2(400.0, 108.0));
    assert_eq!(spec.size(), vec2(400.0, 108.0));
    let agent = rect(&layout, &CardId::Agent("a".to_string()));
    assert!(run.bottom() < spec.top() && spec.bottom() < agent.top());
}

#[test]
fn a_session_has_its_run_cards_and_agents_below_and_requests_beside() {
    let mut s = session("s");
    s.loop_run = Some(a_loop());
    s.spec_run = Some(a_spec());
    s.agents = vec![agent("a", 1, Work::Done), agent("b", 2, Work::Done)];
    s.requests = vec![key(1)];
    let snapshot = snapshot_of(vec![project("p", vec![s], vec![request(1, "s", &[])])]);
    let layout = lay_out(&snapshot, 1);

    let top = rect(&layout, &session_id("s"));
    assert_eq!(top.size(), vec2(250.0, 74.0));
    let run = rect(&layout, &CardId::Loop("s".to_string()));
    let spec = rect(&layout, &CardId::Spec("s".to_string()));
    let a = rect(&layout, &CardId::Agent("a".to_string()));
    let b = rect(&layout, &CardId::Agent("b".to_string()));
    assert_eq!(run.size(), vec2(400.0, 74.0));
    assert_eq!(spec.size(), vec2(400.0, 74.0));
    assert_eq!(a.size(), vec2(222.0, 32.0));
    assert_eq!(run.left(), top.left() + 28.0);
    assert_eq!(a.left(), top.left() + 28.0);
    assert_eq!(b.left(), top.left() + 56.0);
    assert!(top.bottom() < run.top() && run.bottom() < spec.top());
    assert!(spec.bottom() < a.top() && a.bottom() < b.top());

    let card = rect(&layout, &CardId::Request(key(1)));
    assert_eq!(card.size(), vec2(236.0, 74.0));
    assert_eq!(card.top(), top.top());
    let opened = line(&layout, &session_id("s"), &CardId::Request(key(1)));
    assert_eq!(opened.points, vec![top.right_center(), card.left_center()]);
    // The nested agent hangs below its parent agent.
    let below = line(
        &layout,
        &CardId::Agent("a".into()),
        &CardId::Agent("b".into()),
    );
    assert_eq!(below.kind, LineKind::Agent);
}

#[test]
fn neighbours_in_a_column_have_a_straight_line() {
    let mut fork = session("fork");
    fork.forked_from = Some("source".to_string());
    fork.requests = vec![key(2)];
    let mut source = session("source");
    source.requests = vec![key(1)];
    let requests = vec![request(1, "source", &[]), request(2, "fork", &[1])];
    let snapshot = snapshot_of(vec![project("p", vec![source, fork], requests)]);
    let layout = lay_out(&snapshot, 1);

    let forked = line(&layout, &session_id("fork"), &session_id("source"));
    assert_eq!(forked.kind, LineKind::ForkedFrom);
    assert_eq!(
        forked.points,
        vec![
            rect(&layout, &session_id("fork")).center_top(),
            rect(&layout, &session_id("source")).center_bottom(),
        ]
    );
    let waits = line(&layout, &CardId::Request(key(2)), &CardId::Request(key(1)));
    assert_eq!(waits.kind, LineKind::WaitsFor);
    assert_eq!(waits.points.len(), 2);
}

#[test]
fn a_request_has_one_card_and_a_line_from_each_session() {
    let mut first = session("first");
    first.requests = vec![key(1)];
    let mut second = session("second");
    second.requests = vec![key(1)];
    let snapshot = snapshot_of(vec![
        project("p", vec![first], vec![request(1, "first", &[])]),
        project("q", vec![second], Vec::new()),
    ]);
    let layout = lay_out(&snapshot, 2);

    assert_eq!(layout.cards.len(), 3);
    line(&layout, &session_id("first"), &CardId::Request(key(1)));
    line(&layout, &session_id("second"), &CardId::Request(key(1)));
}

#[test]
fn requests_that_wait_for_each_other_have_two_lines_apart() {
    let mut s = session("s");
    s.requests = vec![key(1), key(2)];
    let requests = vec![request(1, "s", &[2]), request(2, "s", &[1])];
    let snapshot = snapshot_of(vec![project("p", vec![s], requests)]);
    let layout = lay_out(&snapshot, 1);

    let one = line(&layout, &CardId::Request(key(1)), &CardId::Request(key(2)));
    let two = line(&layout, &CardId::Request(key(2)), &CardId::Request(key(1)));
    let mut back = two.points.clone();
    back.reverse();
    assert_ne!(one.points, back);
}

#[test]
fn sessions_forked_from_each_other_have_two_lines_apart() {
    let mut one = session("one");
    one.forked_from = Some("two".to_string());
    let mut two = session("two");
    two.forked_from = Some("one".to_string());
    let snapshot = snapshot_of(vec![project("p", vec![one, two], Vec::new())]);
    let layout = lay_out(&snapshot, 1);

    assert_eq!(layout.lines.len(), 2);
    assert_lines_apart(&layout);
}

#[test]
fn a_fork_without_its_source_has_no_line() {
    let mut orphan = session("orphan");
    orphan.forked_from = Some("gone".to_string());
    let mut own = session("own");
    own.forked_from = Some("own".to_string());
    own.requests = vec![key(9)];
    let requests = vec![request(1, "own", &[8])];
    let snapshot = snapshot_of(vec![project("p", vec![orphan, own], requests)]);
    let layout = lay_out(&snapshot, 1);

    assert_eq!(layout.cards.len(), 3);
    assert!(layout.lines.is_empty(), "{:?}", layout.lines);
}

#[test]
fn a_working_session_has_live_lines() {
    let mut busy = session("busy");
    busy.work = Work::Working;
    busy.requests = vec![key(1)];
    busy.loop_run = Some(a_loop());
    busy.agents = vec![
        agent("runs", 1, Work::Working),
        agent("done", 1, Work::Done),
    ];
    let mut idle = session("idle");
    idle.requests = vec![key(2)];
    idle.forked_from = Some("busy".to_string());
    idle.agents = vec![agent("late", 1, Work::Working)];
    let requests = vec![request(1, "busy", &[]), request(2, "idle", &[1])];
    let snapshot = snapshot_of(vec![project("p", vec![busy, idle], requests)]);
    let layout = lay_out(&snapshot, 1);

    let live: HashSet<CardId> = layout
        .lines
        .iter()
        .filter(|l| l.is_live)
        .map(|l| l.to.clone())
        .collect();
    let expected = HashSet::from([
        CardId::Request(key(1)),
        CardId::Loop("busy".to_string()),
        CardId::Agent("runs".to_string()),
        CardId::Agent("late".to_string()),
    ]);
    assert_eq!(live, expected);
}

#[test]
fn a_box_goes_to_the_shortest_column() {
    let tall = (0..4).map(|n| session(&format!("t{n}"))).collect();
    let snapshot = snapshot_of(vec![
        project("tall", tall, Vec::new()),
        project("short", vec![session("a")], Vec::new()),
        project("next", vec![session("b")], Vec::new()),
    ]);
    let layout = lay_out(&snapshot, 2);
    let [tall, short, next] = [0, 1, 2].map(|n| layout.lanes[n].rect);

    assert_eq!(tall.top(), short.top());
    assert!(short.left() > tall.right());
    assert_eq!(next.left(), short.left());
    assert!(next.top() > short.bottom());
}

#[test]
fn any_number_of_columns_gives_a_map() {
    let snapshot = snapshot_of(vec![project("p", vec![session("s")], Vec::new())]);
    let one = lay_out(&snapshot, 1);
    assert_eq!(one.cards.len(), 1);
    assert_eq!(lay_out(&snapshot, 0), one);
    assert_eq!(lay_out(&snapshot, usize::MAX), one);
}

#[test]
fn the_same_snapshot_gives_the_same_layout() {
    for_generated(|snapshot, _| {
        assert_eq!(lay_out(snapshot, 3), lay_out(snapshot, 3));
    });
}

#[test]
fn an_empty_snapshot_has_no_size() {
    let empty = snapshot_of(Vec::new());
    let layout = lay_out(&empty, 3);

    assert_eq!(layout.size, egui::Vec2::ZERO);
    assert!(layout.lanes.is_empty() && layout.cards.is_empty() && layout.lines.is_empty());
    assert_eq!(best_columns(&empty, vec2(800.0, 600.0)), 1);
}

#[test]
fn a_wide_view_gives_more_columns_than_a_tall_one() {
    let projects = (0..6)
        .map(|n| {
            project(
                &format!("p{n}"),
                vec![session(&format!("s{n}"))],
                Vec::new(),
            )
        })
        .collect();
    let snapshot = snapshot_of(projects);

    assert_eq!(best_columns(&snapshot, vec2(4000.0, 300.0)), 6);
    assert_eq!(best_columns(&snapshot, vec2(300.0, 4000.0)), 1);
}

/// Lines of one kind from one card may share a trunk, and into one card may
/// merge at its edge. No others may lie on each other, and no two may run
/// close beside each other.
fn assert_lines_apart(layout: &MapLayout) {
    for (i, one) in layout.lines.iter().enumerate() {
        for two in &layout.lines[i + 1..] {
            let may_merge = one.kind == two.kind && (one.from == two.from || one.to == two.to);
            for a in one.points.windows(2) {
                for b in two.points.windows(2) {
                    let (a, b) = (
                        Rect::from_two_pos(a[0], a[1]),
                        Rect::from_two_pos(b[0], b[1]),
                    );
                    let along_x = a.width().min(b.width());
                    let along_y = a.height().min(b.height());
                    let shared_x = a.max.x.min(b.max.x) - a.min.x.max(b.min.x);
                    let shared_y = a.max.y.min(b.max.y) - a.min.y.max(b.min.y);
                    let level = along_y < 0.1 && along_x > 0.1 && shared_x > 0.5;
                    let upright = along_x < 0.1 && along_y > 0.1 && shared_y > 0.5;
                    let apart = if level {
                        (a.min.y - b.min.y).abs()
                    } else if upright {
                        (a.min.x - b.min.x).abs()
                    } else {
                        continue;
                    };
                    let close = apart < 3.99 && !(may_merge && apart < 0.1);
                    assert!(!close, "{one:?}\nand {two:?}\nat {a:?} {b:?}");
                }
            }
        }
    }
}

#[test]
fn lines_of_different_links_stay_apart() {
    for_generated(|_, layout| assert_lines_apart(layout));
}

#[test]
fn many_lines_in_one_channel_stay_apart() {
    // Every session of two boxes lists the same requests, so that many lines
    // run above the blocks, below the cards and between the columns.
    let shared: Vec<RequestKey> = (1..=12).map(key).collect();
    let sessions = |prefix: &str| {
        (0..4)
            .map(|n| {
                let mut s = session(&format!("{prefix}{n}"));
                s.requests = shared.clone();
                s.loop_run = Some(a_loop());
                s
            })
            .collect()
    };
    let requests = (1..=12).map(|n| request(n, "a0", &[])).collect();
    let snapshot = snapshot_of(vec![
        project("a", sessions("a"), requests),
        project("b", sessions("b"), Vec::new()),
    ]);
    for columns in [1, 2] {
        assert_lines_apart(&lay_out(&snapshot, columns));
    }
}

#[test]
fn a_line_within_a_project_stays_in_its_box() {
    for_generated(|snapshot, layout| {
        for (project, lane) in snapshot.projects.iter().zip(&layout.lanes) {
            let cards: HashSet<CardId> = card_ids(project).into_iter().collect();
            for line in &layout.lines {
                if cards.contains(&line.from) && cards.contains(&line.to) {
                    for point in &line.points {
                        assert!(lane.rect.contains(*point), "{line:?} leaves {lane:?}");
                    }
                }
            }
        }
    });
}

#[test]
fn a_sessions_other_requests_branch_off_in_the_gap() {
    let mut s = session("s");
    s.requests = vec![key(1), key(2), key(3)];
    let requests = (1..=3).map(|n| request(n, "s", &[])).collect();
    let snapshot = snapshot_of(vec![project("p", vec![s], requests)]);
    let layout = lay_out(&snapshot, 1);

    let top = rect(&layout, &session_id("s"));
    for n in [2, 3] {
        let card = rect(&layout, &CardId::Request(key(n)));
        let opened = line(&layout, &session_id("s"), &CardId::Request(key(n)));
        let trunk = opened.points.get(1).expect("a corner").x;
        assert!(top.right() < trunk && trunk < card.left(), "{opened:?}");
        assert_eq!(
            opened.points,
            vec![
                top.right_center(),
                egui::pos2(trunk, top.center().y),
                egui::pos2(trunk, card.center().y),
                card.left_center(),
            ]
        );
    }
}

#[test]
fn lines_into_and_out_of_a_request_meet_it_at_different_heights() {
    let mut s = session("s");
    s.loop_run = Some(a_loop());
    s.requests = vec![key(1), key(2), key(3)];
    let requests = vec![
        request(1, "s", &[]),
        request(2, "s", &[]),
        request(3, "s", &[1]),
    ];
    let snapshot = snapshot_of(vec![project("p", vec![s], requests)]);
    let layout = lay_out(&snapshot, 1);

    let card = CardId::Request(key(3));
    let into = line(&layout, &session_id("s"), &card);
    let out = line(&layout, &card, &CardId::Request(key(1)));
    let (end, start) = (into.points.last().expect("points"), out.points[0]);
    assert_eq!(end.x, rect(&layout, &card).right());
    assert_eq!(start.x, end.x);
    assert!((start.y - end.y).abs() >= 4.0, "{into:?} {out:?}");
}

#[test]
fn an_ended_or_paused_run_has_no_live_line() {
    let mut ended = a_loop();
    ended.end = Some(LoopEnd {
        status: "achieved".to_string(),
        verification: None,
        reason: None,
    });
    for state in [
        SpecRunState::Finished(SpecOutcome::Implemented),
        SpecRunState::Stopped("why".to_string()),
        SpecRunState::Paused,
    ] {
        let mut s = session("s");
        s.work = Work::Working;
        s.loop_run = Some(ended.clone());
        let mut spec = a_spec();
        spec.state = state;
        s.spec_run = Some(spec);
        let snapshot = snapshot_of(vec![project("p", vec![s], Vec::new())]);
        let layout = lay_out(&snapshot, 1);

        assert_eq!(layout.lines.len(), 2);
        assert!(
            layout.lines.iter().all(|l| !l.is_live),
            "{:?}",
            layout.lines
        );
    }
}
