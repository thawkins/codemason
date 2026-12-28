//! The session map over time and in windows of other sizes: its clock when it
//! moves to another window, a slide under way, what an event draws, and a view
//! that only a person or a new size of the pane moves.
//!
//! The scenes and helpers are those of `test_session_map_gui`.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use codemason_agent::autofix::{HEARTBEAT_KEY, WatcherHeartbeat};
use codemason_app_core::app::App;
use codemason_app_core::session_map::{Counts, Outcome, RequestStatus, Snapshot, Work};
use codemason_gui::palette::{Palette, rgb};
use codemason_gui::panels::session_map::session_map_ui;
use egui::{Color32, Event as Input, Key, Pos2, Rect, Shape, Vec2, ViewportId, pos2, vec2};
use egui_kittest::Harness;

use crate::test_session_map_gui::{
    app_with, happens, harness_with, has, map, painted, place, press, request, session, sleeps,
    update, watched,
};

#[path = "support_material.rs"]
mod support_material;

/// Seconds between two frames, but for a slide.
const STEP: f64 = 0.25;

/// Seconds between two frames of the app while something moves.
const FRAME: f64 = 1.0 / 30.0;

/// Shows the pane in `window` from now on, whose egui time is `time`.
fn move_to(harness: &mut Harness<'_, App>, window: ViewportId, time: f64) {
    let size = harness.ctx.content_rect();
    let input = harness.input_mut();
    // As every window, the new one says how large it is.
    input.screen_rect = Some(size);
    let info = input.viewports.values().next().cloned().unwrap_or_default();
    input.viewports.insert(window, info);
    input.viewport_id = window;
    input.time = Some(time);
    harness.step();
    harness.input_mut().time = None;
}

/// The ways to another window: the time in the first one, the second one, and
/// the time there. eframe gives all windows one start time; these are the cases
/// in which egui's time would not go on.
fn moves() -> [(f64, ViewportId, f64); 3] {
    let other = ViewportId::from_hash_of("other window");
    [
        (1000.0, other, 0.0),
        (1000.0, ViewportId::ROOT, 0.0),
        (10.0, other, 1000.0),
    ]
}

#[tokio::test]
async fn reading_goes_on_in_another_window() {
    for (before, window, after) in moves() {
        let (_temp, mut app) = app_with(&["s"]);
        app.session_map.filters.idle = true;
        let mut harness = harness_with(app, true, vec2(1400.0, 1000.0), STEP);
        move_to(&mut harness, ViewportId::ROOT, before);
        harness.run_steps(9);
        move_to(&mut harness, window, after);
        let mut last = harness.state().session_map.read_at;
        let first = last.expect("it has read");
        let mut reads = 0;
        for _ in 0..(20.0 / STEP) as usize {
            harness.step();
            let read_at = harness.state().session_map.read_at;
            reads += usize::from(read_at != last);
            last = read_at;
            assert!(sleeps(&harness) <= Duration::from_secs(2));
        }
        assert_eq!(reads, 10, "{before} s to {after} s in {window:?}");
        let passed = last.expect("it has read") - first;
        assert_eq!(passed, Duration::from_secs(20));
    }
}

/// A window that is opened again has its old id, and egui's time in it can be
/// later than when it was closed. What passed in between shows in the real time
/// only.
#[tokio::test]
async fn time_without_the_map_counts() {
    let (_temp, app) = app_with(&["s"]);
    let mut harness = harness_with(app, true, vec2(1400.0, 1000.0), FRAME);
    let before = harness.state().session_map.read_at.expect("it has read");
    std::thread::sleep(Duration::from_millis(3200));
    harness.step();
    let after = harness.state().session_map.read_at.expect("it has read");
    assert!(
        after - before > Duration::from_secs(3),
        "{:?}",
        after - before
    );
}

#[tokio::test]
async fn an_event_ends_on_time_in_another_window() {
    for (before, window, after) in moves() {
        let (_temp, mut harness) = watched(true);
        move_to(&mut harness, ViewportId::ROOT, before);
        happens(
            harness.state_mut(),
            "s",
            Some(1),
            "CI failed",
            Outcome::Notice,
        );
        harness.run_steps((2.0 / STEP) as usize);
        move_to(&mut harness, window, after);
        let case = format!("{before} s to {after} s in {window:?}");
        harness.run_steps((2.0 / STEP) as usize);
        assert!(has(&harness, "CI failed"), "{case}");
        harness.run_steps((1.5 / STEP) as usize);
        assert!(!has(&harness, "CI failed"), "{case}");
    }
}

/// Sessions of these names below each other.
fn sessions(ids: &[&str]) -> Snapshot {
    let sessions = ids.iter().map(|id| session(id, Work::Idle));
    map(sessions.collect(), Vec::new())
}

/// An app that shows `map`, which no update replaces.
fn app_of(map: Snapshot) -> (tempfile::TempDir, App) {
    let (temp, mut app) = app_with(&[]);
    app.session_map.snapshot = Some(Arc::new(map));
    app.session_map.read_at = Some(Instant::now() + Duration::from_secs(36_000));
    (temp, app)
}

/// How far down `s` slides when a session comes before it, and the pane in
/// which it has just begun to.
fn sliding() -> (tempfile::TempDir, Harness<'static, App>, f32, f32) {
    let size = vec2(1400.0, 1000.0);
    let (_still, app) = app_of(sessions(&["s"]));
    let mut still = harness_with(app, false, size, FRAME);
    let from = place(&still, "s, idle").top();
    update(&mut still, sessions(&["new", "s"]));
    let to = place(&still, "s, idle").top();
    assert!(to > from + 50.0, "{from} to {to}");

    let (temp, app) = app_of(sessions(&["s"]));
    let mut harness = harness_with(app, true, size, FRAME);
    harness.state_mut().session_map.snapshot = Some(Arc::new(sessions(&["new", "s"])));
    harness.step();
    (temp, harness, from, to)
}

#[tokio::test]
async fn a_card_slides_to_its_new_place() {
    let (_temp, mut harness, from, to) = sliding();
    let mut tops = vec![place(&harness, "s, idle").top()];
    assert!((tops[0] - from).abs() < 1.0, "it starts where it was");
    for _ in 0..4 {
        assert!(sleeps(&harness) <= Duration::from_millis(33));
        harness.step();
        tops.push(place(&harness, "s, idle").top());
    }
    assert!(tops.is_sorted_by(|a, b| a < b), "{tops:?}");
    assert!(tops[4] < to, "still on its way after 0.13 s: {tops:?}");
    harness.run_steps(4);
    assert_eq!(place(&harness, "s, idle").top(), to);
    assert!(sleeps(&harness) > Duration::from_secs(60));
}

#[tokio::test]
async fn a_slide_ends_in_another_window() {
    for (_, window, after) in moves() {
        let (_temp, mut harness, from, to) = sliding();
        harness.step();
        let before = place(&harness, "s, idle").top();
        move_to(&mut harness, window, after);
        let top = place(&harness, "s, idle").top();
        assert!(from < before && before <= top && top < to, "{top}");
        harness.run_steps(8);
        assert_eq!(place(&harness, "s, idle").top(), to);
        assert!(sleeps(&harness) > Duration::from_secs(60));
    }
}

/// The colour of an event in the palette of the tests.
fn info() -> Color32 {
    support_material::palette().info
}

/// The outlines of an event in the last frame.
fn outlines(harness: &Harness<'_, App>) -> Vec<Rect> {
    let shapes = painted(harness).into_iter();
    let outlines = shapes.filter_map(|shape| match shape {
        Shape::Rect(r) if r.stroke.color == info() && r.stroke.width > 0.0 => Some(r.rect),
        _ => None,
    });
    outlines.collect()
}

#[tokio::test]
async fn an_event_outlines_its_session_and_its_request() {
    let (_temp, mut app) = app_of(map(
        vec![session("s", Work::Idle), session("other", Work::Idle)],
        vec![
            request(1, "s", RequestStatus::Open),
            request(2, "other", RequestStatus::Open),
        ],
    ));
    app.set_session_map_rate(30);
    for has_motion in [false, true] {
        let mut harness = harness_with(restart(&mut app), has_motion, vec2(1400.0, 1000.0), STEP);
        assert_eq!(outlines(&harness), []);
        happens(
            harness.state_mut(),
            "s",
            Some(1),
            "CI failed",
            Outcome::Notice,
        );
        harness.step();
        let expected = ["s, idle", "#1 Request, open"].map(|card| place(&harness, card));
        let drawn = outlines(&harness);
        assert_eq!(drawn.len(), 2, "{drawn:?}");
        for (drawn, card) in drawn.iter().zip(expected) {
            assert!(drawn.expand(1.0).contains_rect(card), "{drawn:?} {card:?}");
            assert!(card.expand(1.0).contains_rect(*drawn), "{drawn:?} {card:?}");
        }
    }
}

/// A new app that shows the map of `app`.
fn restart(app: &mut App) -> App {
    let (_temp, mut next) = app_with(&[]);
    next.session_map
        .snapshot
        .clone_from(&app.session_map.snapshot);
    next.session_map.read_at = app.session_map.read_at;
    next
}

#[tokio::test]
async fn an_event_runs_from_its_request_to_its_session() {
    let (_temp, mut app) = app_of(map(
        vec![session("s", Work::Idle)],
        vec![request(1, "s", RequestStatus::Open)],
    ));
    // Its arrow points at the session, also without motion.
    for has_motion in [false, true] {
        let mut harness = harness_with(restart(&mut app), has_motion, vec2(1400.0, 1000.0), FRAME);
        happens(
            harness.state_mut(),
            "s",
            Some(1),
            "CI failed",
            Outcome::Woken,
        );
        harness.step();
        let session = place(&harness, "s, idle").right();
        let request = place(&harness, "#1 Request, open").left();
        let heads: Vec<Vec<Pos2>> = painted(&harness)
            .into_iter()
            .filter_map(|shape| match shape {
                Shape::Path(path) if path.closed && path.fill == info() => Some(path.points),
                _ => None,
            })
            .collect();
        let [head] = heads.as_slice() else {
            panic!("one arrow head: {heads:?}");
        };
        assert!((head[0].x - session).abs() < 1.0, "{head:?} at {session}");
        assert!(head[1].x > session && head[1].x < request, "{head:?}");

        // And its dots run there.
        let dots = |harness: &Harness<'_, App>| -> Vec<f32> {
            let shapes = painted(harness).into_iter();
            let dots = shapes.filter_map(|shape| match shape {
                Shape::Circle(dot) if dot.fill == info() => Some(dot.center.x),
                _ => None,
            });
            dots.collect()
        };
        let mut before = dots(&harness);
        assert_eq!(before.len(), if has_motion { 2 } else { 0 });
        for _ in 0..10 {
            harness.step();
            let after = dots(&harness);
            // One that has arrived starts again at the request.
            let went = before.iter().zip(&after).filter(|(a, b)| b < a).count();
            assert!(went + 1 >= before.len(), "{before:?} {after:?}");
            before = after;
        }
    }
}

/// Drags the background of the map from `from` by `by`.
fn drag(harness: &mut Harness<'_, App>, from: Pos2, by: Vec2) {
    harness.drag_at(from);
    harness.step();
    harness.event(Input::PointerMoved(from + by));
    harness.step();
    harness.drop_at(from + by);
    harness.event(Input::PointerGone);
    harness.run_steps(4);
}

#[tokio::test]
async fn an_event_out_of_view_asks_for_no_frames() {
    let (_temp, mut harness) = watched(true);
    drag(&mut harness, pos2(1300.0, 700.0), vec2(-1290.0, 0.0));
    assert!(place(&harness, "#1 Request, open").right() < 0.0);
    happens(
        harness.state_mut(),
        "s",
        Some(1),
        "CI failed",
        Outcome::Woken,
    );
    harness.step();
    let wait = sleeps(&harness);
    assert!(wait > Duration::from_secs(4), "until it ends: {wait:?}");
}

/// A pane `width` wide for one idle session, which reads every 2 s.
fn narrow(width: f32, is_checked: bool) -> (tempfile::TempDir, Harness<'static, App>) {
    let (temp, mut app) = app_with(&["s"]);
    app.session_map.filters.idle = true;
    if is_checked {
        let now = chrono::Utc::now().to_rfc3339();
        let beat = WatcherHeartbeat {
            started_at: now.clone(),
            last_tick_at: now,
            pid: 1,
            poll_secs: 60,
            max_attempts: 3,
            watched: 0,
            triggered: 0,
            problems: Vec::new(),
        };
        let beat = serde_json::to_string(&beat).expect("JSON");
        let stored = app.storage.set_setting(HEARTBEAT_KEY, &beat);
        stored.expect("heartbeat");
    }
    (temp, harness_with(app, true, vec2(width, 700.0), STEP))
}

#[tokio::test]
async fn text_that_changes_does_not_move_the_map() {
    let mut wrapped = 0;
    let widths = [416.0, 788.0, 792.0, 1400.0].map(|width| (width, false));
    let checked = [944.0, 948.0, 952.0].map(|width| (width, true));
    for (width, is_checked) in widths.into_iter().chain(checked) {
        for is_moved in [false, true] {
            let (_temp, mut harness) = narrow(width, is_checked);
            if is_moved {
                let at = pos2(width - 30.0, 420.0);
                harness.event(Input::PointerMoved(at));
                harness.event(Input::Zoom(0.8));
                drag(&mut harness, at, vec2(-20.0, -10.0));
            }
            let card = place(&harness, "s, idle");
            let top = place(&harness, "Events").top();
            let mut has_wrapped = false;
            for _ in 0..(6.0 / STEP) as usize {
                harness.step();
                assert_eq!(place(&harness, "s, idle"), card, "{width} {is_moved}");
                has_wrapped |= (place(&harness, "Events").top() - top).abs() > 1.0;
            }
            wrapped += usize::from(has_wrapped && is_checked);
            assert!(has_wrapped || is_checked || width > 1000.0, "{width}");
        }
    }
    assert!(wrapped >= 1, "the longer line wraps at one of these widths");
}

#[tokio::test]
async fn counts_that_grow_do_not_move_the_map() {
    let of = |working| Snapshot {
        counts: Counts {
            working,
            idle: working,
            ..Counts::default()
        },
        ..sessions(&["s"])
    };
    let mut wrapped = 0;
    for step in 0..10 {
        let width = 8.0f32.mul_add(step as f32, 640.0);
        for is_moved in [false, true] {
            let (_temp, app) = app_of(of(9));
            let mut harness = harness_with(app, true, vec2(width, 700.0), STEP);
            if is_moved {
                drag(&mut harness, pos2(width - 30.0, 420.0), vec2(-20.0, -10.0));
            }
            let card = place(&harness, "s, idle");
            let before = place(&harness, "Idle 9").top();
            update(&mut harness, of(10));
            assert_eq!(place(&harness, "s, idle"), card, "{width} {is_moved}");
            wrapped += usize::from(place(&harness, "Idle 10").top() > before + 1.0);
        }
    }
    assert!(wrapped >= 2, "the chips wrap at one of these widths");
}

/// The names of `count` sessions.
fn names(count: usize) -> Vec<String> {
    (0..count).map(|n| format!("s{n}")).collect()
}

/// `count` sessions below each other, with that number of working ones on the
/// chip.
fn tall(count: usize, working: usize) -> Snapshot {
    let ids = names(count);
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    Snapshot {
        counts: Counts {
            working,
            idle: working,
            ..Counts::default()
        },
        ..sessions(&ids)
    }
}

/// A width at which the chips take another line for 10 sessions than for 9.
const CHIPS_WRAP: f32 = 664.0;

/// Pane widths at which the footer takes another line for `just now` than for
/// `1 s ago`.
const FOOTER_WRAPS: [f32; 3] = [416.0, 788.0, 792.0];

#[tokio::test]
async fn a_map_larger_than_the_pane_stays_put_when_text_wraps() {
    // One that is too high at every width, and one that is only too wide.
    let wide = || {
        let requests = vec![request(1, "s0", RequestStatus::Open)];
        map(vec![session("s0", Work::Idle)], requests)
    };
    let cases = FOOTER_WRAPS.map(|width| (width, tall(12, 9)));
    for (width, map) in cases.into_iter().chain([(416.0, wide())]) {
        let (_temp, mut app) = app_of(map);
        app.set_session_map_rate(30);
        app.session_map.read_at = Some(Instant::now() + Duration::from_secs(3));
        let mut harness = harness_with(app, true, vec2(width, 700.0), STEP);
        let card = place(&harness, "s0, idle");
        assert!(card.width() < 249.0, "the map is larger: {card:?}");
        let top = place(&harness, "Events").top();
        let mut has_wrapped = false;
        for _ in 0..(6.0 / STEP) as usize {
            harness.step();
            let now = place(&harness, "s0, idle");
            let off = (now.min - card.min).length() + (now.max - card.max).length();
            assert!(off < 0.1, "{width}: {card:?} to {now:?}");
            has_wrapped |= (place(&harness, "Events").top() - top).abs() > 1.0;
        }
        assert!(has_wrapped, "{width}");
    }
}

#[tokio::test]
async fn a_view_that_went_to_a_card_keeps_its_zoom() {
    let (_temp, app) = app_of(tall(12, 9));
    let mut harness = harness_with(app, false, vec2(CHIPS_WRAP, 700.0), STEP);
    update(&mut harness, tall(30, 9));
    let last = "s29, idle";
    let events = place(&harness, "Events").top();
    let before = place(&harness, last);
    assert!(before.top() > events, "out of view: {before:?}");
    for _ in 0..60 {
        harness.key_press(Key::Tab);
        harness.run_steps(2);
        if place(&harness, last).bottom() < events {
            break;
        }
    }
    let shown = place(&harness, last);
    assert!(shown.bottom() < events, "it has come into view: {shown:?}");
    let zoom = |harness: &Harness<'_, App>| place(harness, last).width();
    assert!((zoom(&harness) - before.width()).abs() < 0.1);

    let chip = place(&harness, "Idle 9").top();
    update(&mut harness, tall(30, 10));
    assert!(place(&harness, "Idle 10").top() > chip + 1.0, "it wraps");
    let wrapped = place(&harness, last);
    let off = (wrapped.min - shown.min).length() + (wrapped.max - shown.max).length();
    assert!(off < 0.1, "{shown:?} to {wrapped:?}");
    for size in [vec2(1200.0, 700.0), vec2(700.0, 900.0)] {
        harness.set_size(size);
        harness.run_steps(4);
        let off = zoom(&harness) - before.width();
        assert!(off.abs() < 0.1, "{size:?}: {off}");
    }
}

#[tokio::test]
async fn a_new_size_of_the_pane_fits_a_view_that_nobody_moved() {
    let show = |size| {
        let (temp, app) = app_of(tall(12, 0));
        (temp, harness_with(app, false, size, STEP))
    };
    let (small, large) = (vec2(700.0, 600.0), vec2(1300.0, 900.0));
    for (before, after) in [(small, large), (large, small)] {
        let (_temp, mut harness) = show(before);
        harness.set_size(after);
        harness.run_steps(4);
        let (_temp, fresh) = show(after);
        assert_eq!(place(&harness, "s11, idle"), place(&fresh, "s11, idle"));
        // One that somebody moved keeps its zoom.
        let (_temp, mut harness) = show(before);
        let card = place(&harness, "s11, idle").size();
        drag(&mut harness, pos2(before.x - 30.0, 380.0), vec2(-9.0, 5.0));
        harness.set_size(after);
        harness.run_steps(4);
        let kept = place(&harness, "s11, idle").size();
        assert!((kept - card).length() < 0.5, "{card:?} {kept:?}");
        press(&mut harness, "Fit");
        assert_eq!(place(&harness, "s11, idle"), place(&fresh, "s11, idle"));
    }
}

#[tokio::test]
async fn the_strip_has_its_columns_in_every_theme() {
    let columns = |palette: Palette| {
        let (_temp, mut app) = app_of(sessions(&["s"]));
        happens(&mut app, "s", None, "CI failed", Outcome::Notice);
        let mut harness = support_material::builder()
            .with_size(vec2(1400.0, 1000.0))
            .build_ui_state(move |ui, app| session_map_ui(ui, app, &palette), app);
        harness.run_steps(4);
        let strip = place(&harness, "Events").bottom();
        let texts = painted(&harness)
            .into_iter()
            .filter_map(|shape| match shape {
                Shape::Text(text) if text.pos.y > strip && text.pos.y < strip + 60.0 => {
                    Some((text.galley.text().to_string(), text.pos.x))
                }
                _ => None,
            });
        texts.take(3).collect::<Vec<_>>()
    };
    let palette = support_material::palette();
    let mut plain = support_material::palette();
    plain.info = rgb(plain.m3.on_surface_variant);
    let expected = columns(palette);
    assert_eq!(expected[2].0, "CI failed");
    assert_eq!(columns(plain), expected);
}

/// A window can have no size at first, as on Windows while it is minimized.
#[tokio::test]
async fn a_pane_without_a_size_does_not_break_the_map() {
    let full = vec2(1400.0, 1000.0);
    let sessions = || map(vec![session("s", Work::Working)], Vec::new());
    let of_size = |first: Vec2| {
        let (temp, mut app) = app_with(&[]);
        app.session_map.snapshot = Some(Arc::new(sessions()));
        app.session_map.read_at = Some(Instant::now() + Duration::from_secs(3600));
        let palette = support_material::palette();
        let size = Rc::new(Cell::new(first));
        let shown = Rc::clone(&size);
        let mut harness = support_material::builder().with_size(full).build_ui_state(
            move |ui, app: &mut App| {
                let pane = Rect::from_min_size(Pos2::ZERO, shown.get());
                let pane = egui::UiBuilder::new().max_rect(pane);
                ui.scope_builder(pane, |ui| session_map_ui(ui, app, &palette));
            },
            app,
        );
        harness.run_steps(3);
        size.set(full);
        harness.run_steps(8);
        (temp, harness)
    };
    let (_temp, wanted) = of_size(full);
    let wanted = place(&wanted, "s, working");
    for first in [Vec2::ZERO, vec2(0.0, 600.0), vec2(600.0, 0.0)] {
        let (_temp, harness) = of_size(first);
        let card = place(&harness, "s, working");
        assert_eq!(card, wanted, "first {first}: it is fitted by itself");
    }
}
