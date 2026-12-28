//! Tests for `codemason_gui::panels::workflow_canvas`: dragging cards and
//! exits, selecting links, and a view-only canvas that does none of it.

#[path = "support/mod.rs"]
mod support;
#[path = "support_material.rs"]
mod support_material;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use codemason_app_core::workflow_pane::{Exit, Graph, GraphLink, Link};
use codemason_gui::Shell;
use codemason_gui::icons::Icon;
use codemason_gui::keys::default_keymap;
use codemason_gui::material::step_card::{SIZE, StepCard, StepTone};
use codemason_gui::panels::workflow_canvas::{Canvas, CanvasEvent, canvas};
use codemason_gui::shell::PROMPT_LABEL;
use craft_keymap::Platform;
use egui::accesskit::Role;
use egui::epaint::CubicBezierShape;
use egui::{Event, Key, PointerButton, Pos2, Rect, Vec2, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// The names of the panes that the tests draw.
const PANES: [&str; 2] = ["left", "right"];

/// What the tests show, and what the canvases reported.
struct State {
    shown: String,
    graph: Graph,
    selected: Option<String>,
    selected_link: Option<Link>,
    fit: bool,
    reveal: bool,
    exits: Option<Vec<Exit>>,
    /// How many panes there are, beside each other.
    panes: usize,
    /// Something that floats over the panes.
    cover: Option<Rect>,
    events: Vec<(&'static str, CanvasEvent)>,
}

fn link(from: &str, on: Exit, to: &str) -> Link {
    Link {
        from: from.to_string(),
        on,
        to: to.to_string(),
    }
}

fn graph(cards: &[(&str, [f64; 2])], links: &[Link]) -> Graph {
    let links = links.iter().map(|link| GraphLink {
        from: link.from.clone(),
        to: link.to.clone(),
        label: link.on.as_str().to_string(),
        repeat: false,
    });
    Graph {
        positions: cards.iter().map(|(id, at)| (id.to_string(), *at)).collect(),
        links: links.collect(),
    }
}

/// `build`, `test` right of it and `ship` below that. `build` leads to both.
fn three() -> Graph {
    graph(
        &[
            ("build", [0.0, 0.0]),
            ("ship", [300.0, 200.0]),
            ("test", [300.0, 0.0]),
        ],
        &[
            link("build", Exit::Done, "test"),
            link("build", Exit::Failed, "ship"),
        ],
    )
}

/// [`three`] and a card so far away that all of it is only visible zoomed out.
fn zoomed_out() -> Graph {
    let mut graph = three();
    graph.positions.insert("zfar".to_string(), [1500.0, 1000.0]);
    graph
}

/// An editor over `graph` in which `build` is selected.
fn editor(graph: Graph) -> State {
    State {
        shown: "file".to_string(),
        graph,
        selected: Some("build".to_string()),
        selected_link: None,
        fit: false,
        reveal: false,
        exits: Some(vec![Exit::Done, Exit::Failed]),
        panes: 1,
        cover: None,
        events: Vec::new(),
    }
}

/// Draws the canvas `slot` of `state` into `pane`.
fn draw(ui: &mut egui::Ui, state: &mut State, slot: &'static str, pane: Rect) {
    let cards = state.graph.positions.keys().map(|id| {
        let card = StepCard {
            title: id,
            kind: "agent",
            state: "ready",
            icon: Icon::Check,
            tone: StepTone::Idle,
            selected: state.selected.as_ref() == Some(id),
        };
        (id.as_str(), card)
    });
    let shown = Canvas {
        slot,
        shown: &state.shown,
        graph: &state.graph,
        cards: cards.collect(),
        selected: state.selected.as_deref(),
        selected_link: state.selected_link.as_ref(),
        fit: state.fit,
        reveal: state.reveal,
        keeps_arrows: state.exits.is_some(),
        exits: state.exits.as_deref(),
    };
    let event = ui
        .scope_builder(egui::UiBuilder::new().max_rect(pane), |ui| {
            canvas(ui, &support_material::palette(), &shown)
        })
        .inner;
    state.events.extend(event.map(|event| (slot, event)));
}

/// Draws something that floats over `rect` and takes the pointer there.
fn cover(ctx: &egui::Context, rect: Rect) {
    egui::Area::new(egui::Id::unique("cover"))
        .order(egui::Order::Foreground)
        .fixed_pos(rect.min)
        .show(ctx, |ui| {
            ui.allocate_exact_size(rect.size(), egui::Sense::click_and_drag());
        });
}

fn show(state: State) -> Harness<'static, State> {
    let size = vec2(900.0 * state.panes as f32, 600.0);
    let mut harness = support_material::builder().with_size(size).build_ui_state(
        move |ui, state: &mut State| {
            let area = ui.max_rect();
            let size = vec2(area.width() / state.panes as f32, area.height());
            for (n, slot) in PANES.into_iter().take(state.panes).enumerate() {
                let corner = area.min + vec2(size.x * n as f32, 0.0);
                draw(ui, state, slot, Rect::from_min_size(corner, size));
            }
            if let Some(rect) = state.cover {
                cover(ui.ctx(), rect);
            }
        },
        state,
    );
    harness.run_steps(3);
    harness
}

/// Where each card is on screen, in the first pane.
fn cards(harness: &Harness<'_, State>) -> BTreeMap<String, Rect> {
    let ids = harness.state().graph.positions.keys();
    ids.map(|id| {
        let name = format!("{id}, agent, ready");
        let card = harness.get_all_by_label(&name).next().expect("a card");
        (id.clone(), card.rect())
    })
    .collect()
}

/// Where the port of `exit` is on screen.
fn port(harness: &Harness<'_, State>, exit: Exit) -> Rect {
    let name = format!("{}, exit", exit.as_str());
    harness.get_by_label(&name).rect()
}

/// The links painted as curves, in the order they are painted.
fn curves(harness: &Harness<'_, State>) -> Vec<CubicBezierShape> {
    let shapes = harness.output().shapes.iter();
    shapes
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::CubicBezier(curve) => Some(curve.clone()),
            _ => None,
        })
        .collect()
}

/// How many rings are painted around the card `target`.
fn rings(harness: &Harness<'_, State>, target: &str) -> usize {
    let around = cards(harness)[target];
    let is_ring = |rect: Rect| {
        let width = around.width()..around.width() * 1.2;
        rect.contains_rect(around) && width.contains(&rect.width()) && rect != around
    };
    let shapes = harness.output().shapes.iter();
    let rings = shapes.filter(
        |clipped| matches!(&clipped.shape, egui::Shape::Rect(shape) if is_ring(shape.rect)),
    );
    rings.count()
}

/// The events since the last call, of all panes.
fn events(harness: &mut Harness<'_, State>) -> Vec<CanvasEvent> {
    let events = std::mem::take(&mut harness.state_mut().events);
    events.into_iter().map(|(_, event)| event).collect()
}

/// Presses at `from` and moves to `to` in a few frames, without a release.
fn pull(harness: &mut Harness<'_, State>, from: Pos2, to: Pos2) {
    harness.hover_at(from);
    harness.drag_at(from);
    for part in [0.3, 0.6, 1.0] {
        harness.hover_at(from.lerp(to, part));
    }
    harness.step();
    harness.step();
}

fn release<S>(harness: &mut Harness<'_, S>, at: Pos2) {
    harness.drop_at(at);
    harness.run_steps(3);
}

fn click(harness: &mut Harness<'_, State>, at: Pos2) {
    harness.hover_at(at);
    harness.drag_at(at);
    release(harness, at);
}

/// The new place in the only event, which moves `step`.
fn moved(harness: &mut Harness<'_, State>, step: &str) -> [f64; 2] {
    let events = events(harness);
    match events.as_slice() {
        [CanvasEvent::Move { id, to }] if id == step => *to,
        _ => panic!("not one move of {step}: {events:?}"),
    }
}

fn near(a: [f64; 2], b: [f64; 2]) -> bool {
    (a[0] - b[0]).abs() < 0.5 && (a[1] - b[1]).abs() < 0.5
}

#[test]
fn dragging_a_card_reports_its_new_place() {
    for (graph, is_small) in [(three(), false), (zoomed_out(), true)] {
        let mut harness = show(editor(graph));
        // Not the selected card: it can be dragged at once.
        let card = cards(&harness)["test"];
        let zoom = card.width() / SIZE.x;
        assert_eq!(zoom < 0.9, is_small, "{zoom}");
        let from = card.min + vec2(10.0, 8.0);
        let to = from + vec2(60.0, 35.0);
        pull(&mut harness, from, to);
        let shown = cards(&harness)["test"];
        assert!(
            (shown.min - card.min - vec2(60.0, 35.0)).length() < 0.5,
            "it follows the pointer: {card} {shown}"
        );
        assert_eq!(events(&mut harness), [], "only the release reports it");
        release(&mut harness, to);
        let to = moved(&mut harness, "test");
        let zoom = f64::from(zoom);
        let wanted = [300.0 + 60.0 / zoom, 35.0 / zoom];
        assert!(near(to, wanted), "{to:?} {wanted:?}");
    }
}

#[test]
fn the_view_stays_while_a_card_is_dragged() {
    let mut harness = show(editor(three()));
    let before = cards(&harness);
    let from = before["test"].center();
    // Far enough to need another view if it were fitted again.
    let to = from + vec2(150.0, -150.0);
    pull(&mut harness, from, to);
    let mut during = cards(&harness);
    assert_ne!(during["test"], before["test"]);
    during.insert("test".to_string(), before["test"]);
    assert_eq!(during, before);

    release(&mut harness, to);
    let place = moved(&mut harness, "test");
    let graph = &mut harness.state_mut().graph;
    graph.positions.insert("test".to_string(), place);
    harness.run_steps(3);
    let mut after = cards(&harness);
    let dropped = after["test"].center();
    assert!((dropped - to).length() < 0.5, "it stays where it is put");
    after.insert("test".to_string(), before["test"]);
    assert_eq!(after, before, "the move does not fit the graph again");

    // Another file does.
    harness.state_mut().shown = "other".to_string();
    harness.run_steps(3);
    assert_ne!(cards(&harness)["build"], before["build"]);
}

#[test]
fn a_dragged_card_takes_only_its_own_links_along() {
    let mut harness = show(editor(three()));
    let before = curves(&harness);
    assert_eq!(before.len(), 2);
    let from = cards(&harness)["test"].center();
    pull(&mut harness, from, from + vec2(40.0, 60.0));
    let during = curves(&harness);
    assert_eq!(during.len(), 2);
    let end = cards(&harness)["test"].left_center();
    assert!((during[0].points[3] - end).length() < 0.5, "{during:?}");
    assert_eq!(during[1], before[1], "the other link stays");
}

#[test]
fn dragging_an_exit_to_a_card_connects_them() {
    for graph in [three(), zoomed_out()] {
        // An exit can also be dropped on its own card.
        for target in ["ship", "test", "build"] {
            let mut harness = show(editor(graph.clone()));
            let from = port(&harness, Exit::Failed).center();
            let to = cards(&harness)[target].center();
            assert_eq!(rings(&harness, target), 0);
            pull(&mut harness, from, to);
            assert_eq!(rings(&harness, target), 1, "{target} is marked");
            assert_eq!(events(&mut harness), []);
            release(&mut harness, to);
            let connect = CanvasEvent::Connect {
                from: "build".to_string(),
                on: Exit::Failed,
                to: target.to_string(),
            };
            assert_eq!(events(&mut harness), [connect]);
            assert_eq!(rings(&harness, target), 0);
        }
    }
}

#[test]
fn dropping_an_exit_on_nothing_does_nothing() {
    let mut harness = show(editor(three()));
    let before = cards(&harness);
    let from = port(&harness, Exit::Done).center();
    let to = before["build"].center_bottom() + vec2(0.0, 120.0);
    pull(&mut harness, from, to);
    release(&mut harness, to);
    // A press on a port is no press on the background either.
    click(&mut harness, from);
    assert_eq!(events(&mut harness), []);
    assert_eq!(cards(&harness), before);
}

#[test]
fn a_card_outside_the_pane_takes_no_exit() {
    let mut state = editor(three());
    state.panes = 2;
    let mut harness = show(state);
    // Pan the left pane until `test` is under the right one.
    let from = cards(&harness)["build"].center_top() - vec2(0.0, 40.0);
    let by = vec2(900.0 - cards(&harness)["test"].left() + 30.0, 0.0);
    pull(&mut harness, from, from + by);
    release(&mut harness, from + by);
    let hidden = cards(&harness)["test"].center();
    assert!(hidden.x > 900.0);
    let name = format!("{}, exit", Exit::Done.as_str());
    let from = harness.get_all_by_label(&name).next().expect("a port");
    let from = from.rect().center();
    pull(&mut harness, from, hidden);
    release(&mut harness, hidden);
    assert_eq!(events(&mut harness), []);
}

#[test]
fn a_card_under_something_else_takes_no_exit() {
    let mut harness = show(editor(three()));
    let ship = cards(&harness)["ship"];
    harness.state_mut().cover = Some(ship.expand(20.0));
    harness.run_steps(3);
    let from = port(&harness, Exit::Done).center();
    pull(&mut harness, from, ship.center());
    assert_eq!(rings(&harness, "ship"), 0, "it is not marked");
    release(&mut harness, ship.center());
    assert_eq!(events(&mut harness), []);

    // A card can be put there, as it can be put outside the pane.
    let from = cards(&harness)["test"].center();
    pull(&mut harness, from, ship.center());
    release(&mut harness, ship.center());
    assert!(near(moved(&mut harness, "test"), [300.0, 200.0]));

    // The canvas itself can float as well.
    let mut harness = support_material::builder()
        .with_size(vec2(900.0, 600.0))
        .build_ui_state(
            |ui, state: &mut State| {
                let pane = ui.max_rect();
                egui::Area::new(egui::Id::unique("float"))
                    .fixed_pos(pane.min)
                    .show(ui.ctx(), |ui| draw(ui, state, PANES[0], pane));
            },
            editor(three()),
        );
    harness.run_steps(20);
    let from = port(&harness, Exit::Done).center();
    let to = cards(&harness)["ship"].center();
    pull(&mut harness, from, to);
    release(&mut harness, to);
    let connect = CanvasEvent::Connect {
        from: "build".to_string(),
        on: Exit::Done,
        to: "ship".to_string(),
    };
    assert_eq!(events(&mut harness), [connect]);
}

#[test]
fn a_press_without_movement_is_a_click() {
    let mut harness = show(editor(three()));
    let at = cards(&harness)["test"].center();
    let select = CanvasEvent::Select("test".to_string());
    click(&mut harness, at);
    assert_eq!(events(&mut harness), std::slice::from_ref(&select));
    // egui takes a long press for a drag.
    harness.drag_at(at);
    harness.run_steps(20);
    harness.hover_at(at + vec2(1.0, 1.0));
    harness.step();
    release(&mut harness, at + vec2(1.0, 1.0));
    assert_eq!(events(&mut harness), [select]);
}

#[test]
fn an_abandoned_drag_does_nothing() {
    let escape = Event::Key {
        key: Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    for stop in [escape, Event::PointerGone, Event::WindowFocused(false)] {
        let mut harness = show(editor(three()));
        let before = cards(&harness);
        let to = before["ship"].center();
        let starts = [before["test"].center(), port(&harness, Exit::Done).center()];
        for from in starts {
            pull(&mut harness, from, to);
            harness.event(stop.clone());
            harness.step();
            assert_eq!(cards(&harness), before, "{stop:?} puts the card back");
            harness.hover_at(to + vec2(5.0, 5.0));
            harness.step();
            release(&mut harness, to);
            assert_eq!(events(&mut harness), [], "{stop:?}");
            assert_eq!(cards(&harness), before, "{stop:?}");
        }
    }
}

#[test]
fn a_finger_lifted_from_the_screen_ends_the_drag_well() {
    let mut harness = show(editor(three()));
    let from = cards(&harness)["test"].center();
    let to = from + vec2(30.0, 30.0);
    pull(&mut harness, from, to);
    // A touch screen reports both in one frame.
    let up = Event::PointerButton {
        pos: to,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    };
    harness.input_mut().events.extend([up, Event::PointerGone]);
    harness.step();
    assert!(near(moved(&mut harness, "test"), [330.0, 30.0]));
}

#[test]
fn a_drag_goes_on_over_other_cards_and_changes() {
    let mut harness = show(editor(three()));
    let before = cards(&harness);
    // The background, over a card: it pans.
    let from = before["test"].center_top() - vec2(0.0, 40.0);
    let by = vec2(0.0, 80.0);
    pull(&mut harness, from, from + by);
    release(&mut harness, from + by);
    assert_eq!(events(&mut harness), []);
    let panned = cards(&harness);
    for (id, card) in &before {
        assert!((panned[id].min - card.min - by).length() < 0.5, "{id}");
    }

    // A card, over another one, while a step is added before it.
    let from = panned["test"].center();
    let to = panned["ship"].center();
    pull(&mut harness, from, to);
    let graph = &mut harness.state_mut().graph;
    graph.positions.insert("added".to_string(), [0.0, 200.0]);
    harness.run_steps(2);
    release(&mut harness, to);
    assert!(near(moved(&mut harness, "test"), [300.0, 200.0]));
}

#[test]
fn a_drag_ends_quietly_when_its_card_is_gone() {
    let mut harness = show(editor(three()));
    let before = cards(&harness);
    let to = before["ship"].center();
    let whole = three();
    let starts = [
        ("test", before["test"].center()),
        ("build", port(&harness, Exit::Done).center()),
    ];
    for (step, from) in starts {
        pull(&mut harness, from, to);
        harness.state_mut().graph.positions.remove(step);
        harness.step();
        // It is back before the release, as after an undo.
        harness.state_mut().graph = whole.clone();
        harness.step();
        harness.hover_at(to + vec2(4.0, 4.0));
        harness.step();
        release(&mut harness, to);
        assert_eq!(events(&mut harness), [], "{step}");
        assert_eq!(cards(&harness), before, "{step}");
    }
}

#[test]
fn clicking_a_link_selects_it() {
    for graph in [three(), zoomed_out()] {
        let mut harness = show(editor(graph));
        for (n, wanted) in [
            link("build", Exit::Done, "test"),
            link("build", Exit::Failed, "ship"),
        ]
        .into_iter()
        .enumerate()
        {
            let on = curves(&harness)[n].sample(0.2);
            let label = curves(&harness)[n].sample(0.5);
            for at in [on, on + vec2(0.0, 4.0), on - vec2(0.0, 4.0), label] {
                click(&mut harness, at);
                let select = CanvasEvent::SelectLink(wanted.clone());
                assert_eq!(events(&mut harness), [select], "{at}");
            }
        }
        let away = cards(&harness)["build"].center_bottom() + vec2(0.0, 60.0);
        click(&mut harness, away);
        assert_eq!(events(&mut harness), [CanvasEvent::SelectNothing]);
    }
}

#[test]
fn a_card_wins_over_a_link_behind_it() {
    let mut graph = three();
    // Walled in, so that the link has to run behind `wall`.
    for (id, y) in [("wall0", -72.0), ("wall1", 0.0), ("wall2", 72.0)] {
        graph.positions.insert(id.to_string(), [178.0, y]);
    }
    graph.positions.insert("test".to_string(), [356.0, 0.0]);
    graph.links.truncate(1);
    let mut harness = show(editor(graph));
    let curve = curves(&harness)[0].clone();
    let at = curve.sample(0.5);
    let card = cards(&harness)["wall1"];
    assert!(card.contains(at), "{card} {at}");
    click(&mut harness, at);
    let select = CanvasEvent::Select("wall1".to_string());
    assert_eq!(events(&mut harness), [select]);
}

#[test]
fn clicking_a_repeat_selects_no_link() {
    let mut state = editor(three());
    state.graph.links = vec![GraphLink {
        from: "test".to_string(),
        to: "build".to_string(),
        label: "contradicted, max 3".to_string(),
        repeat: true,
    }];
    let mut harness = show(state);
    let shapes = harness.output().shapes.iter();
    let mut label = shapes.filter_map(|clipped| match &clipped.shape {
        egui::Shape::Text(text) if text.galley.text() == "contradicted, max 3" => {
            Some(text.visual_bounding_rect().center())
        }
        _ => None,
    });
    let at = label.next_back().expect("the label");
    click(&mut harness, at);
    assert_eq!(events(&mut harness), [CanvasEvent::SelectNothing]);
}

#[test]
fn exits_leave_the_label_of_a_repeat_readable() {
    let repeat = |from: &str, to: &str| GraphLink {
        from: from.to_string(),
        to: to.to_string(),
        label: "contradicted, max 3".to_string(),
        repeat: true,
    };
    // The places of the automatic layout.
    let mut row = graph(
        &[
            ("a", [0.0, 0.0]),
            ("b", [240.0, 0.0]),
            ("c", [480.0, 0.0]),
            ("d", [240.0, 120.0]),
        ],
        &[],
    );
    let mut far = row.clone();
    far.positions.insert("zfar".to_string(), [1500.0, 1000.0]);
    for graph in [&mut row, &mut far] {
        // Beside each other, past a card, and two that share a row.
        for links in [
            vec![repeat("b", "a")],
            vec![repeat("c", "a")],
            vec![repeat("d", "a")],
            vec![repeat("c", "b"), repeat("b", "a")],
            vec![repeat("c", "a"), repeat("b", "a")],
        ] {
            graph.links.clone_from(&links);
            for selected in ["a", "b", "c", "d"] {
                let mut state = editor(graph.clone());
                state.selected = Some(selected.to_string());
                state.exits = Some(vec![Exit::Confirmed, Exit::Contradicted, Exit::Uncertain]);
                state.fit = true;
                let harness = show(state);
                let shapes = harness.output().shapes.iter();
                let labels: Vec<Rect> = shapes
                    .filter_map(|clipped| match &clipped.shape {
                        egui::Shape::Text(text) if text.galley.text() == links[0].label => {
                            Some(text.visual_bounding_rect())
                        }
                        _ => None,
                    })
                    .collect();
                assert_eq!(labels.len(), links.len());
                if links.len() == 1 {
                    let shapes = harness.output().shapes.iter();
                    let mut dashes = shapes.filter_map(|clipped| match &clipped.shape {
                        egui::Shape::LineSegment { points, .. } => Some(points),
                        _ => None,
                    });
                    let at = labels[0].center().y;
                    let is_on = dashes.any(|dash| dash.iter().all(|p| (p.y - at).abs() < 2.0));
                    assert!(is_on, "the label is on its line: {links:?}");
                }
                for exit in [Exit::Confirmed, Exit::Contradicted, Exit::Uncertain] {
                    let port = port(&harness, exit);
                    let free = labels.iter().all(|label| !label.intersects(port));
                    let what = format!("{exit:?} of {selected} with {links:?}");
                    assert!(free, "{what}: {port:?} is over one of {labels:?}");
                }
            }
        }
    }
}

#[test]
fn a_click_on_a_repeat_selects_no_link_beside_it() {
    let mut state = editor(three());
    // The link from `build` to `ship` crosses the repeat's lane, right of the
    // repeat's label.
    state
        .graph
        .positions
        .insert("ship".to_string(), [420.0, 200.0]);
    state.graph.links.push(GraphLink {
        from: "test".to_string(),
        to: "build".to_string(),
        label: "x".to_string(),
        repeat: true,
    });
    state.selected = None;
    state.exits = Some(Vec::new());
    let mut harness = show(state);
    let shapes = harness.output().shapes.iter();
    let dashes: Vec<[Pos2; 2]> = shapes
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::LineSegment { points, .. } => Some(*points),
            _ => None,
        })
        .collect();
    // On the dashes, and as near to the other link as it gets.
    let lines = curves(&harness);
    let away = |at: Pos2| {
        let near = |curve: &CubicBezierShape| {
            let points = (0..=200).map(|n| curve.sample(n as f32 / 200.0));
            points.map(|p| p.distance(at)).fold(f32::MAX, f32::min)
        };
        lines.iter().map(near).fold(f32::MAX, f32::min)
    };
    let parts = [0.1, 0.3, 0.5, 0.7, 0.9];
    let beside = dashes
        .iter()
        .flat_map(|dash| parts.map(|part| dash[0].lerp(dash[1], part)));
    let at = beside
        .filter(|at| away(*at) > 1.5)
        .min_by(|a, b| away(*a).total_cmp(&away(*b)))
        .expect("a dash");
    assert!(away(at) < 6.0, "a link is in reach: {}", away(at));
    click(&mut harness, at);
    assert_eq!(events(&mut harness), [CanvasEvent::SelectNothing]);
}

#[test]
fn links_that_share_a_line_can_each_be_selected() {
    // Both run around `b` along one lane and part before `c` and `d`.
    let links = [link("a", Exit::Done, "c"), link("a", Exit::Done, "d")];
    let places = [
        ("a", [0.0, 0.0]),
        ("b", [240.0, 0.0]),
        ("c", [480.0, 0.0]),
        ("d", [720.0, 0.0]),
    ];
    let mut state = editor(graph(&places, &links));
    state.selected = None;
    state.exits = Some(Vec::new());
    let mut harness = show(state);
    let shapes = harness.output().shapes.iter();
    let ways: Vec<Vec<Pos2>> = shapes
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Path(path) if !path.closed && path.points.len() > 4 => {
                Some(path.points.clone())
            }
            _ => None,
        })
        .collect();
    let shared = ways[0][0].lerp(ways[0][1], 0.5);
    assert_eq!(ways.len(), 2, "{ways:?}");
    assert_eq!(shared, ways[1][0].lerp(ways[1][1], 0.5));
    for wanted in [&links[0], &links[1], &links[0]] {
        click(&mut harness, shared);
        let select = CanvasEvent::SelectLink(wanted.clone());
        assert_eq!(events(&mut harness), [select]);
        harness.state_mut().selected_link = Some(wanted.clone());
        harness.step();
    }
}

#[test]
fn a_selected_link_is_wider() {
    let mut state = editor(three());
    let plain = curves(&show(editor(three())));
    state.selected_link = Some(link("build", Exit::Done, "test"));
    let drawn = curves(&show(state));
    // It is drawn last, over the lines it crosses.
    assert_eq!(drawn[0], plain[1]);
    assert_eq!(drawn[1].points, plain[0].points);
    assert!(drawn[1].stroke.width >= 1.5 * plain[0].stroke.width);
    assert_ne!(drawn[1].stroke.color, plain[0].stroke.color);
}

#[test]
fn selecting_a_card_brings_its_exits_into_view() {
    let mut state = editor(three());
    state.selected = None;
    state.exits = Some(Vec::new());
    let mut harness = show(state);
    let card = cards(&harness)["ship"];
    let from = cards(&harness)["build"].center_top() - vec2(0.0, 40.0);
    // The card ends right above the lower edge.
    let by = vec2(0.0, 598.0 - card.bottom());
    pull(&mut harness, from, from + by);
    release(&mut harness, from + by);
    harness.state_mut().selected = Some("ship".to_string());
    harness.state_mut().exits = Some(vec![Exit::Approved, Exit::Rejected]);
    harness.run_steps(3);
    for exit in [Exit::Approved, Exit::Rejected] {
        let port = port(&harness, exit);
        assert!(port.bottom() < 600.0, "{port}");
        assert!(port.top() >= cards(&harness)["ship"].bottom(), "{port}");
    }
}

#[test]
fn view_only_canvas_drags_nothing() {
    let mut state = editor(three());
    state.exits = None;
    let mut harness = show(state);
    assert!(harness.query_by_label("done, exit").is_none());
    let before = cards(&harness);
    let on_link = curves(&harness)[0].sample(0.2);
    click(&mut harness, on_link);
    click(&mut harness, before["build"].center_top() - vec2(0.0, 20.0));
    assert_eq!(events(&mut harness), []);

    // A drag that starts on a card pans, as on the background.
    let from = before["test"].center();
    let by = vec2(40.0, 30.0);
    pull(&mut harness, from, from + by);
    release(&mut harness, from + by);
    assert_eq!(events(&mut harness), []);
    for (id, card) in cards(&harness) {
        assert!((card.min - before[&id].min - by).length() < 0.5, "{id}");
    }
    let at = cards(&harness)["test"].center();
    click(&mut harness, at);
    let select = CanvasEvent::Select("test".to_string());
    assert_eq!(events(&mut harness), [select]);
}

#[test]
fn the_other_buttons_pan_from_a_card_and_an_exit() {
    let by = vec2(40.0, 30.0);
    // Where `ship` is after a drag with `button` that starts at `from`.
    let drag = |harness: &mut Harness<'_, State>, button: PointerButton, from: Pos2| {
        let press = |pressed, pos| Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        harness.hover_at(from);
        harness.event(press(true, from));
        for part in [0.3, 0.6, 1.0] {
            harness.hover_at(from + by * part);
        }
        harness.event(press(false, from + by));
        harness.step();
        harness.run_steps(3);
        cards(harness)["ship"]
    };
    for button in [PointerButton::Middle, PointerButton::Secondary] {
        let mut state = editor(three());
        state.exits = None;
        let mut live = show(state);
        let from = cards(&live)["test"].center();
        let before = cards(&live)["ship"];
        let wanted = drag(&mut live, button, from);
        assert_ne!(wanted, before);

        let mut harness = show(editor(three()));
        let starts = [from, port(&harness, Exit::Done).center()];
        for from in starts {
            harness.state_mut().fit = true;
            harness.run_steps(2);
            harness.state_mut().fit = false;
            let panned = drag(&mut harness, button, from);
            assert!(
                (panned.min - wanted.min).length() < 0.1,
                "{panned} {wanted}"
            );
            assert_eq!(events(&mut harness), []);
        }
    }
}

#[test]
fn two_panes_do_not_share_view_or_drag() {
    let mut state = editor(three());
    state.panes = 2;
    let mut harness = show(state);
    let places = |harness: &Harness<'_, State>| -> Vec<Rect> {
        let cards = harness.get_all_by_label("test, agent, ready");
        cards.map(|card| card.rect()).collect()
    };
    let before = places(&harness);
    assert_eq!(before.len(), 2);
    let from = before[1].center();
    let to = from + vec2(30.0, 40.0);
    pull(&mut harness, from, to);
    let during = places(&harness);
    assert_eq!(during[0], before[0]);
    assert_ne!(during[1], before[1]);
    release(&mut harness, to);
    let reported = std::mem::take(&mut harness.state_mut().events);
    assert_eq!(reported.len(), 1, "{reported:?}");
    assert_eq!(reported[0].0, PANES[1]);

    // Panning one leaves the other.
    let from = before[0].center_top() - Vec2::new(0.0, 40.0);
    pull(&mut harness, from, from + vec2(20.0, 20.0));
    release(&mut harness, from + vec2(20.0, 20.0));
    let after = places(&harness);
    assert_ne!(after[0], before[0]);
    assert_eq!(after[1], before[1]);
}

#[test]
fn cards_are_pressed_by_keyboard_and_stay_focused() {
    let mut harness = show(editor(three()));
    let select = CanvasEvent::Select("test".to_string());
    harness.get_by_label("test, agent, ready").focus();
    harness.step();
    // Keys act on the selected step, which is the one with the focus.
    assert_eq!(events(&mut harness), std::slice::from_ref(&select));
    let graph = &mut harness.state_mut().graph;
    graph.positions.insert("added".to_string(), [0.0, 200.0]);
    harness.run_steps(2);
    assert!(harness.get_by_label("test, agent, ready").is_focused());
    harness.key_press(Key::Enter);
    harness.run_steps(2);
    assert_eq!(events(&mut harness), [select]);
    assert_eq!(
        harness
            .get_by_label("build, agent, ready")
            .accesskit_node()
            .is_selected(),
        Some(true)
    );
}

#[test]
fn an_arrow_stays_in_a_canvas_that_can_be_changed() {
    let mut harness = show(editor(three()));
    harness.get_by_label("ship, agent, ready").focus();
    harness.run_steps(2);
    events(&mut harness);
    for (key, on, selects) in [
        (Key::ArrowDown, "ship", None),
        (Key::ArrowRight, "ship", None),
        (Key::ArrowUp, "test", Some("test")),
        (Key::ArrowUp, "test", None),
        (Key::ArrowLeft, "build", Some("build")),
        (Key::ArrowDown, "build", None),
    ] {
        harness.key_press(key);
        harness.run_steps(3);
        let label = format!("{on}, agent, ready");
        let card = harness.get_by_label(&label);
        assert!(card.is_focused(), "{key:?} leads to {on}");
        let selected = selects.map(|id| CanvasEvent::Select(id.to_string()));
        let selected: Vec<CanvasEvent> = selected.into_iter().collect();
        assert_eq!(events(&mut harness), selected, "{key:?}");
    }

    // The card is selected as well when the focus was moved between two frames,
    // which egui does not report as gained.
    let ship = harness.get_by_label("ship, agent, ready");
    ship.focus();
    harness.step();
    let ship = harness.ctx.memory(|m| m.focused()).expect("a focus");
    harness.key_press(Key::ArrowUp);
    harness.run_steps(3);
    events(&mut harness);
    harness.ctx.memory_mut(|m| m.request_focus(ship));
    harness.run_steps(2);
    let select = CanvasEvent::Select("ship".to_string());
    assert_eq!(events(&mut harness), [select]);

    // One that only shows a workflow leaves the arrows to egui.
    let mut state = editor(three());
    state.exits = None;
    let mut harness = show(state);
    harness.get_by_label("build, agent, ready").focus();
    harness.run_steps(2);
    harness.key_press(Key::ArrowRight);
    harness.run_steps(3);
    assert!(harness.get_by_label("test, agent, ready").is_focused());
    assert_eq!(events(&mut harness), []);
}

#[test]
fn an_empty_canvas_takes_its_first_card() {
    let mut state = editor(graph(&[], &[]));
    state.selected = None;
    state.exits = Some(Vec::new());
    let mut harness = show(state);
    let state = harness.state_mut();
    state.graph = graph(&[("first", [0.0, 0.0])], &[]);
    harness.run_steps(3);
    let pane = Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 600.0));
    assert!(pane.contains_rect(cards(&harness)["first"]));
}

// --------------------------------------------------------------- in the window

/// The window with a canvas that can be changed floating over it. No pane of
/// the window has one yet; the canvas is drawn in the same frame and context,
/// after the window, as a pane is.
struct Window {
    shell: Shell,
    canvas: State,
    /// Whether the canvas is drawn.
    open: bool,
}

/// A window with the keyboard in the prompt, while a turn runs that sets
/// `stopped` when it is stopped.
fn window(stopped: &Arc<AtomicBool>) -> (tokio::runtime::Runtime, Harness<'static, Window>) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app = {
        let _enter = runtime.enter();
        let mut app = support::make_app();
        app.session.is_processing = true;
        app.session.cancel_flag = Some(Arc::clone(stopped));
        app
    };
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = codemason_app_core::log_channel::tui_log_channel(16);
    let window = Window {
        shell: Shell::new(app)
            .with_keymap(default_keymap(Platform::Linux))
            .with_sources(events, logs, runtime.handle().clone()),
        canvas: editor(three()),
        open: true,
    };
    let mut harness = Harness::builder()
        .with_size(vec2(1000.0, 900.0))
        .allow_missing_glyphs()
        .build_ui_state(
            |ui, window: &mut Window| {
                window.shell.update(ui);
                if window.open {
                    let pane = Rect::from_min_size(pos2(20.0, 20.0), vec2(900.0, 500.0));
                    egui::Area::new(egui::Id::unique("float"))
                        .fixed_pos(pane.min)
                        .show(ui.ctx(), |ui| {
                            draw(ui, &mut window.canvas, PANES[0], pane);
                        });
                }
            },
            window,
        );
    harness.run_steps(20);
    harness
        .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
        .focus();
    harness.run_steps(3);
    (runtime, harness)
}

/// Presses on the card `test` and drags it. Returns where the pointer is.
fn drag_test(harness: &mut Harness<'_, Window>) -> Pos2 {
    let from = harness.get_by_label("test, agent, ready").rect().center();
    let to = from + vec2(40.0, 50.0);
    harness.hover_at(from);
    harness.drag_at(from);
    harness.hover_at(from + vec2(20.0, 20.0));
    harness.hover_at(to);
    harness.step();
    harness.step();
    let now = harness.get_by_label("test, agent, ready").rect().center();
    assert!((now - to).length() < 1.0, "it is dragged: {now} {to}");
    to
}

#[test]
fn escape_ends_a_drag_and_not_the_turn() {
    let stopped = Arc::new(AtomicBool::new(false));
    let (_runtime, mut harness) = window(&stopped);
    let before = harness.get_by_label("test, agent, ready").rect();
    let at = drag_test(&mut harness);
    harness.key_press(Key::Escape);
    harness.run_steps(3);
    assert_eq!(harness.get_by_label("test, agent, ready").rect(), before);
    assert!(!stopped.load(Ordering::Relaxed), "the turn goes on");

    // The button is still down, but there is no drag any more.
    harness.key_press(Key::Escape);
    harness.run_steps(3);
    assert!(stopped.load(Ordering::Relaxed), "the next one stops it");
    harness.drop_at(at);
    harness.run_steps(3);
    assert_eq!(harness.state().canvas.events, []);
}

#[test]
fn escape_after_a_drag_stops_the_turn() {
    // Released; released in the frame of the key; the pointer lost; the pane
    // closed.
    for end in 0..4 {
        let stopped = Arc::new(AtomicBool::new(false));
        let (_runtime, mut harness) = window(&stopped);
        let at = drag_test(&mut harness);
        let up = Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        };
        match end {
            0 => harness.event(up),
            1 => harness.input_mut().events.push(up),
            2 => harness.remove_cursor(),
            _ => {
                harness.state_mut().open = false;
                harness.step();
            }
        }
        harness.key_press(Key::Escape);
        harness.run_steps(3);
        assert!(stopped.load(Ordering::Relaxed), "ended by {end}");
    }
}

/// Escape, held down when `pressed`. egui finds out itself what is a repeat.
fn escape(pressed: bool) -> Event {
    Event::Key {
        key: Key::Escape,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

#[test]
fn a_held_escape_ends_a_drag_and_not_the_turn() {
    // The button is released while the key is held, or stays down.
    for released in [true, false] {
        let stopped = Arc::new(AtomicBool::new(false));
        let (_runtime, mut harness) = window(&stopped);
        let at = drag_test(&mut harness);
        harness.event(escape(true));
        harness.step();
        if released {
            release(&mut harness, at);
        }
        for _ in 0..5 {
            harness.event(escape(true));
            harness.step();
            harness.step();
        }
        let is_stopped = || stopped.load(Ordering::Relaxed);
        assert!(!is_stopped(), "the key was not pressed for the turn");

        harness.event(escape(false));
        harness.step();
        harness.event(escape(true));
        harness.run_steps(3);
        assert!(is_stopped(), "a fresh press stops the turn");
        assert_eq!(harness.state().canvas.events, []);
    }
}

#[test]
fn a_held_escape_is_not_ignored_after_the_window_was_left() {
    let stopped = Arc::new(AtomicBool::new(false));
    let (_runtime, mut harness) = window(&stopped);
    let at = drag_test(&mut harness);
    harness.event(escape(true));
    release(&mut harness, at);
    // The release of the key goes to another window.
    harness.event(Event::WindowFocused(false));
    harness.event(Event::WindowFocused(true));
    harness.step();
    harness.event(escape(true));
    harness.run_steps(3);
    assert!(stopped.load(Ordering::Relaxed), "it is a fresh press");
}

#[test]
fn tab_stops_only_at_the_cards() {
    let mut harness = show(editor(three()));
    for _ in 0..8 {
        harness.key_press(Key::Tab);
        harness.run_steps(2);
        let mut buttons = harness.get_all_by_role(Role::Button);
        assert!(
            buttons.any(|node| node.is_focused()),
            "a card has the focus"
        );
    }
}
