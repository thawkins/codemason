//! A control of the session map stays the same one while an update adds or takes away
//! what is beside it: the focus stays on it, and a press that began on it ends on it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use codemason_app_core::app::App;
use codemason_app_core::message_blocks::SpecTaskState;
use codemason_app_core::session_map::{Counts, MapAgent, Outcome, Snapshot, SpecRunState, Work};
use egui::{Event as Input, Key, Vec2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

use crate::test_session_map_gui::{
    a_spec, app_with, happens, harness_with, map, place, says, session, tasks, update, with_spec,
};

type Pane = Harness<'static, App>;

/// How a person presses a control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum By {
    Enter,
    Space,
    Mouse,
}

const WAYS: [By; 3] = [By::Enter, By::Space, By::Mouse];

/// Widths with one row of controls, with two, with the button in a row of its own, and
/// two (640 and 440) where that depends on whether the button is there.
const WIDTHS: [f32; 5] = [420.0, 440.0, 500.0, 640.0, 1400.0];

/// Seconds between two frames: a press that takes longer than 0.8 s is no click.
const FRAME: f64 = 1.0 / 64.0;

/// The pane with `map`, `width` wide.
fn pane(map: Snapshot, width: f32) -> (tempfile::TempDir, Pane) {
    let (temp, mut app) = app_with(&["first", "second"]);
    app.session_map.snapshot = Some(Arc::new(map));
    app.session_map.read_at = Some(Instant::now() + Duration::from_secs(3600));
    let size = vec2(width, 900.0);
    (temp, harness_with(app, false, size, FRAME))
}

/// Presses the control whose name has `part`, with `change` in the middle: after the
/// focus or the pointer is on it, before the key or the release.
fn press_during(pane: &mut Pane, part: &str, by: By, change: impl FnOnce(&mut Pane)) {
    let control = pane.get_by_label_contains(part);
    let at = control.rect().center();
    if by == By::Mouse {
        pane.event(Input::PointerMoved(at));
        pane.step();
        pane.drag_at(at);
    } else {
        control.focus();
    }
    pane.run_steps(2);
    change(pane);
    match by {
        By::Enter => pane.key_press(Key::Enter),
        By::Space => pane.key_press(Key::Space),
        By::Mouse => pane.drop_at(at),
    }
    pane.run_steps(3);
}

/// A map where `needs_you` things wait.
fn waiting(needs_you: usize) -> Snapshot {
    let mut map = map(vec![session("s", Work::Working)], Vec::new());
    map.counts = Counts {
        needs_you,
        ..map.counts
    };
    map.waiting = (0..needs_you)
        .map(|_| codemason_app_core::session_map::Waiting::Session {
            id: "s".to_string(),
        })
        .collect();
    map
}

fn jump(pane: &mut Pane) -> Option<String> {
    pane.state_mut().take_reveal_request()
}

#[test]
fn an_event_line_keeps_its_press_while_another_event_comes() {
    for by in WAYS {
        let (_temp, mut pane) = pane(map(Vec::new(), Vec::new()), 900.0);
        happens(pane.state_mut(), "first", None, "one done", Outcome::Notice);
        pane.run_steps(3);
        press_during(&mut pane, "one done", by, |pane| {
            happens(
                pane.state_mut(),
                "second",
                None,
                "two done",
                Outcome::Notice,
            );
            pane.run_steps(3);
        });
        assert_eq!(jump(&mut pane).as_deref(), Some("first"), "{by:?}");
    }
}

#[test]
fn pause_is_pressed_while_the_next_button_comes_or_goes() {
    for (width, by) in WIDTHS.iter().flat_map(|w| WAYS.map(|by| (*w, by))) {
        for (before, after) in [(0, 1), (1, 0)] {
            let (_temp, mut pane) = pane(waiting(before), width);
            press_during(&mut pane, "Pause", by, |pane| update(pane, waiting(after)));
            let what = format!("{width} {by:?} {before} -> {after}");
            assert_eq!(jump(&mut pane), None, "{what}");
            assert!(pane.state().session_map.is_paused, "{what}");
        }
    }
}

#[test]
fn a_press_on_the_next_button_does_nothing_else_when_it_goes() {
    for (width, by) in WIDTHS.iter().flat_map(|w| WAYS.map(|by| (*w, by))) {
        let (_temp, mut pane) = pane(waiting(1), width);
        press_during(&mut pane, "Go to next waiting", by, |pane| {
            update(pane, waiting(0));
        });
        let what = format!("{width} {by:?}");
        assert_eq!(jump(&mut pane), None, "{what}");
        assert!(!pane.state().session_map.is_paused, "{what}");
    }
}

/// Its label changes with the number, and with its width the rows of the toolbar.
#[test]
fn the_next_button_is_pressed_while_more_starts_to_wait() {
    let mut new_rows = 0;
    for width in (720..=780).step_by(5) {
        for by in WAYS {
            let (_temp, mut pane) = pane(waiting(1), width as f32);
            let top = |pane: &Pane| place(pane, "Pause").top();
            let before = top(&pane);
            press_during(&mut pane, "Go to next waiting", by, |pane| {
                update(pane, waiting(100));
            });
            new_rows += usize::from((top(&pane) - before).abs() > 1.0);
            assert_eq!(jump(&mut pane).as_deref(), Some("s"), "{width} {by:?}");
        }
    }
    assert!(new_rows > 0, "none of the widths changes the rows");
}

#[test]
fn the_toolbar_keeps_the_focus_while_the_next_button_comes_or_goes() {
    let controls = ["Working 0", "Idle 0", "Fit", "Pause", "Update every"];
    for (width, name) in WIDTHS.iter().flat_map(|w| controls.map(|c| (*w, c))) {
        for (before, after) in [(0, 1), (1, 0)] {
            let (_temp, mut pane) = pane(waiting(before), width);
            focus(&mut pane, name);
            update(&mut pane, waiting(after));
            let what = format!("{width} {name} {before} -> {after}");
            assert!(has_focus(&pane, name), "{what}");
        }
    }
}

fn focus(pane: &mut Pane, name: &str) {
    pane.get_by_label(name).focus();
    pane.run_steps(2);
    assert!(has_focus(pane, name), "{name}");
}

fn has_focus(pane: &Pane, name: &str) -> bool {
    pane.get_by_label(name).accesskit_node().is_focused()
}

/// The button of the empty map is below the toolbar, whose rows change.
#[test]
fn show_idle_sessions_is_pressed_while_something_starts_to_wait() {
    let empty = |needs_you| Snapshot {
        projects: Vec::new(),
        counts: Counts {
            idle: 2,
            needs_you,
            ..Counts::default()
        },
        waiting: Vec::new(),
    };
    for (width, by) in WIDTHS.iter().flat_map(|w| WAYS.map(|by| (*w, by))) {
        for (before, after) in [(0, 1), (1, 0)] {
            let (_temp, mut pane) = pane(empty(before), width);
            press_during(&mut pane, "Show idle sessions", by, |pane| {
                update(pane, empty(after));
            });
            let filters = pane.state().session_map.filters;
            assert!(filters.idle, "{width} {by:?} {before} -> {after}");
        }
    }
}

/// `Open session` and `Check coverage` are the first button of the same card.
#[test]
fn a_press_on_the_button_of_a_run_is_not_for_the_one_that_replaces_it() {
    let paused = || with_spec(Work::Working, a_spec(SpecRunState::Paused, one_task()));
    let stopped = || {
        let state = SpecRunState::Stopped("it was stopped".to_string());
        with_spec(Work::Working, a_spec(state, one_task()))
    };
    for by in WAYS {
        let (_temp, mut pane) = pane(paused(), 1400.0);
        press_during(&mut pane, "Open session", by, |pane| {
            update(pane, stopped())
        });
        assert!(!says(&pane, "Coverage of"), "{by:?}: the report opened");
        assert_eq!(jump(&mut pane), None, "{by:?}");
    }
    for by in WAYS {
        let (_temp, mut pane) = self::pane(stopped(), 1400.0);
        press_during(&mut pane, "Check coverage", by, |pane| {
            update(pane, paused())
        });
        assert_eq!(jump(&mut pane), None, "{by:?}");
        assert!(!says(&pane, "Coverage of"), "{by:?}");
    }
}

fn one_task() -> Vec<codemason_app_core::message_blocks::SpecTaskRow> {
    tasks(&[SpecTaskState::Current])
}

/// The cards and their buttons, while cards come before them and buttons beside them.
#[test]
fn a_card_and_its_button_keep_their_press_while_others_come() {
    let asking = |id: &str| {
        let mut asking = session(id, Work::NeedsPermission);
        asking.agents = vec![agent(&format!("{id}-agent"), Work::NeedsAnswer)];
        asking
    };
    let few = || map(vec![asking("s")], Vec::new());
    let more = || map(vec![asking("new"), asking("s")], Vec::new());
    for (part, goes_to) in [
        ("Answer s", "s"),
        ("Answer s-agent", "s-agent"),
        ("s, needs you: permission", "s"),
        ("s-agent, asks a question", "s-agent"),
    ] {
        for by in [By::Enter, By::Space] {
            let (_temp, mut pane) = pane(few(), 1400.0);
            focus(&mut pane, part);
            update(&mut pane, more());
            pane.key_press(if by == By::Enter {
                Key::Enter
            } else {
                Key::Space
            });
            pane.run_steps(3);
            assert_eq!(jump(&mut pane).as_deref(), Some(goes_to), "{part} {by:?}");
        }
    }
}

fn agent(name: &str, work: Work) -> MapAgent {
    MapAgent {
        key: name.to_string(),
        session_id: Some(name.to_string()),
        name: name.to_string(),
        work,
        prompt: None,
        target: None,
        waits_for: Vec::new(),
        depth: 1,
    }
}

/// Dragging the map by one of its cards goes nowhere.
#[test]
fn a_drag_that_begins_on_a_card_moves_the_map() {
    let mut asking = session("s", Work::Working);
    asking.agents = vec![agent("explore", Work::Working)];
    let by = Vec2::new(60.0, 40.0);
    for card in ["s, working", "explore, running"] {
        let (_temp, mut pane) = pane(map(vec![asking.clone()], Vec::new()), 1400.0);
        let before = place(&pane, card);
        let from = before.center();
        pane.drag_at(from);
        pane.step();
        for part in [0.5, 1.0] {
            pane.event(Input::PointerMoved(from + by * part));
            pane.step();
        }
        pane.drop_at(from + by);
        pane.run_steps(4);
        assert_eq!(jump(&mut pane), None, "{card} was pressed");
        let moved = place(&pane, card).min - before.min;
        assert!((moved - by).length() < 1.0, "{card} moved by {moved:?}");

        pane.get_by_label(card).click();
        pane.run_steps(3);
        assert!(jump(&mut pane).is_some(), "{card} can still be pressed");
    }
}
