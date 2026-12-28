//! The cursor of a text field stops blinking when nothing is typed or clicked for a
//! while, and then costs no frame. Time is that of the harness.

#[path = "support/panel_windows.rs"]
#[allow(dead_code)]
mod rig;
#[path = "support/mod.rs"]
#[allow(dead_code)]
mod support;

use std::time::Duration;

use codemason_gui::panel_windows::{WindowKey, viewport_id};
use codemason_gui::text_cursor::REST_AFTER;
use egui::{Event, Key, Modifiers, PointerButton, ViewportId, pos2};
use rig::{Rig, STEP, open_sessions, press, rig};

/// How many steps are certainly more than [`REST_AFTER`], and a blink.
const LONG: usize = ((REST_AFTER + 1.0) / STEP) as usize;

/// A window that asks for no frame but for its cursor, which is in the prompt.
fn rig_with_cursor() -> (Rig, [String; 2]) {
    let mut rig = rig();
    // The list looks for new pull requests from time to time.
    rig.app_mut().sidebar.visible = false;
    let ids = open_sessions(&mut rig, ["a", "b"]);
    rig.step_until("nothing runs", |app| !app.has_pending_work());
    type_key(&mut rig, ViewportId::ROOT);
    (rig, ids)
}

/// Lets `event` arrive in `window` and draws one frame.
fn send(rig: &mut Rig, window: ViewportId, event: Event) {
    if window == ViewportId::ROOT {
        rig.harness.input_mut().events.push(event);
    } else {
        rig.windows.push(window, event);
    }
    rig.steps(1);
}

fn type_key(rig: &mut Rig, window: ViewportId) {
    send(rig, window, Event::Text("x".to_string()));
}

/// How long `window` can wait for its next frame, as its last one said.
fn delay(rig: &Rig, window: ViewportId) -> Duration {
    if window == ViewportId::ROOT {
        rig.harness.output().viewport_output[&window].repaint_delay
    } else {
        rig.windows.repaint_delay(window)
    }
}

/// Whether the cursor asks for the next blink.
fn blinks(rig: &Rig, window: ViewportId) -> bool {
    delay(rig, window) <= Duration::from_millis(500)
}

/// Whether the main window has painted the line of the cursor. No other line has its
/// stroke.
fn is_visible(rig: &Rig) -> bool {
    let stroke = rig.harness.ctx.global_style().visuals.text_cursor.stroke;
    let shapes = &rig.harness.output().shapes;
    shapes.iter().any(|it| match &it.shape {
        egui::Shape::LineSegment { stroke: of, .. } => *of == stroke,
        _ => false,
    })
}

#[test]
fn test_text_cursor_rests_visible_and_asks_for_no_frame() {
    let (mut rig, _) = rig_with_cursor();
    let mut seen = [0, 0];
    for step in 1..=LONG {
        rig.steps(1);
        let idle = step as f64 * STEP;
        if idle < REST_AFTER {
            assert!(blinks(&rig, ViewportId::ROOT), "after {idle} s");
            seen[usize::from(is_visible(&rig))] += 1;
        } else if idle > REST_AFTER {
            assert!(!blinks(&rig, ViewportId::ROOT), "after {idle} s");
            assert!(is_visible(&rig), "after {idle} s");
        }
    }
    assert!(seen[0] > 10 && seen[1] > 10, "it was off and on: {seen:?}");
    // Whenever another frame comes, it is still there.
    for _ in 0..10 {
        rig.steps(1);
        assert!(is_visible(&rig) && !blinks(&rig, ViewportId::ROOT));
    }
}

#[test]
fn test_text_cursor_blinks_again_after_input() {
    let (mut rig, _) = rig_with_cursor();
    let field = rig::prompt_center(&rig);
    let pointer = |pressed| Event::PointerButton {
        pos: field,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let inputs = [
        press(Modifiers::NONE, Key::ArrowLeft),
        Event::Text("y".to_string()),
        Event::Paste("z".to_string()),
        pointer(true),
    ];
    for input in inputs {
        rig.steps(LONG);
        assert!(!blinks(&rig, ViewportId::ROOT), "before {input:?}");
        if matches!(input, Event::PointerButton { .. }) {
            send(&mut rig, ViewportId::ROOT, Event::PointerMoved(field));
            rig.steps(4);
            assert!(!blinks(&rig, ViewportId::ROOT), "the pointer only moved");
        }
        let what = format!("{input:?}");
        send(&mut rig, ViewportId::ROOT, input);
        rig.steps(2);
        assert!(blinks(&rig, ViewportId::ROOT), "after {what}");
    }
}

#[test]
fn test_text_cursor_moving_the_pointer_is_no_input() {
    let (mut rig, _) = rig_with_cursor();
    for step in 0..LONG {
        let pos = pos2(300.0 + step as f32, 300.0);
        send(&mut rig, ViewportId::ROOT, Event::PointerMoved(pos));
    }
    rig.steps(4);
    assert!(!blinks(&rig, ViewportId::ROOT));
}

#[test]
fn test_text_cursor_rests_in_each_window_by_itself() {
    let (mut rig, [a, _]) = rig_with_cursor();
    let window = viewport_id(WindowKey::Session(a.clone()));
    rig.tear_off_session(&a);
    rig.windows.set_focused(window, true);
    type_key(&mut rig, window);
    assert!(blinks(&rig, window));
    rig.steps(LONG);
    assert!(!blinks(&rig, window) && !blinks(&rig, ViewportId::ROOT));
    // Typing here starts this cursor, not that of the main window.
    type_key(&mut rig, window);
    rig.steps(4);
    assert!(blinks(&rig, window));
    assert!(!blinks(&rig, ViewportId::ROOT));
    // And the other way round.
    rig.steps(LONG);
    type_key(&mut rig, ViewportId::ROOT);
    rig.steps(4);
    assert!(blinks(&rig, ViewportId::ROOT));
    assert!(!blinks(&rig, window));
    // At rest the app is idle: no window is drawn while nobody does anything.
    rig.steps(LONG);
    let frames = rig.windows.frames(window);
    for second in 0..30 {
        assert_eq!(rig.wait_hidden(), 0, "the main window, {second}");
        rig.wait_without_main();
    }
    assert_eq!(rig.windows.frames(window), frames);
}

/// Who has turned the blinking off in the style gets no blinking cursor from a key.
#[test]
fn test_text_cursor_that_never_blinks_stays_so() {
    let (mut rig, _) = rig_with_cursor();
    let ctx = rig.harness.ctx.clone();
    ctx.all_styles_mut(|style| style.visuals.text_cursor.blink = false);
    for _ in 0..2 {
        type_key(&mut rig, ViewportId::ROOT);
        rig.steps(4);
        assert!(!blinks(&rig, ViewportId::ROOT) && is_visible(&rig));
        rig.steps(LONG);
        assert!(!blinks(&rig, ViewportId::ROOT) && is_visible(&rig));
    }
}

/// `animation_time` of zero turns the animations off. The cursor blinks all the same,
/// as before, until it rests.
#[test]
fn test_text_cursor_does_not_depend_on_animations() {
    let (mut rig, _) = rig_with_cursor();
    let ctx = rig.harness.ctx.clone();
    ctx.all_styles_mut(|style| style.animation_time = 0.0);
    type_key(&mut rig, ViewportId::ROOT);
    rig.steps(4);
    assert!(blinks(&rig, ViewportId::ROOT));
    rig.steps(LONG);
    assert!(!blinks(&rig, ViewportId::ROOT));
}
