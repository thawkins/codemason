//! The session map in the app: as a tab and in a window of its own, when it reads
//! the sessions there, what its title says, and who gets the keys.
//!
//! That its tab leaves the dock and comes back is tested with the other panes
//! (`test_panel_windows_gui`, `test_tab_tear_off`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use codemason_app_core::app::SpecOutcome;
use codemason_app_core::message_blocks::SpecTaskState;
use codemason_app_core::session_map::{Snapshot, SpecRunState, Work};
use codemason_gui::dialogs::spec_coverage;
use codemason_gui::dock::PaneId;
use codemason_gui::panel_windows::{PanelWindows, viewport_id};
use codemason_gui::panels::workflow_editor::NAME_LABEL;
use codemason_gui::shell::PROMPT_LABEL;
use craft_ui::docking::PanelState;
use craft_window::policy::Frame;
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, ViewportCommand, ViewportId, vec2};
use egui_kittest::kittest::Queryable;

use crate::test_session_map_gui::{a_spec, map, session, tasks, with_spec};

#[path = "support/panel_windows.rs"]
#[allow(dead_code)]
mod rig;
#[path = "support/mod.rs"]
mod support;

use rig::{Rig, STEP, press, rig};

const MAP: PaneId = PaneId::SessionMap;

/// The button on the card of [`ended_spec`].
const COVERAGE: &str = "Check coverage Spec stopped: sample";

/// The title of its report.
const REPORT: &str = "Coverage of sample";

/// Has the map show `snapshot`, which no update replaces.
fn show(rig: &mut Rig, snapshot: Snapshot) {
    let mut app = rig.app_mut();
    app.session_map.snapshot = Some(Arc::new(snapshot));
    app.session_map.read_at = Some(Instant::now() + Duration::from_secs(3600));
    drop(app);
    rig.steps(4);
}

/// Has the next frame of the map replace `snapshot` by what is there.
fn show_until_read(rig: &mut Rig, snapshot: Snapshot) {
    let mut app = rig.app_mut();
    app.session_map.snapshot = Some(Arc::new(snapshot));
    app.session_map.read_at = Instant::now().checked_sub(Duration::from_secs(60));
}

/// A session that works, so that dots run and icons turn.
fn working() -> Snapshot {
    map(vec![session("s", Work::Working)], Vec::new())
}

/// A map on which `count` sessions wait for a person.
fn waiting(count: usize) -> Snapshot {
    let mut snapshot = map(vec![session("s", Work::NeedsAnswer)], Vec::new());
    snapshot.counts.needs_you = count;
    snapshot
}

/// A session whose spec run was stopped, with the button [`COVERAGE`].
fn ended_spec() -> Snapshot {
    let end = SpecRunState::Finished(SpecOutcome::Stopped("no more".to_string()));
    with_spec(Work::SpecEnded, a_spec(end, tasks(&[SpecTaskState::Done])))
}

fn read_at(rig: &Rig) -> Option<Instant> {
    rig.app().session_map.read_at
}

/// How long the main window can wait for its next frame.
fn main_sleeps(rig: &Rig) -> Duration {
    rig.harness.output().viewport_output[&ViewportId::ROOT].repaint_delay
}

/// Whether the window of the map shows the report of [`COVERAGE`].
fn shows_report(rig: &Rig) -> bool {
    rig.windows.has_label(viewport_id(MAP), REPORT)
}

fn focus_prompt(rig: &mut Rig) {
    let prompt = rig
        .harness
        .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL);
    prompt.focus();
    rig.steps(3);
}

/// A turn that runs, and whether it was stopped.
fn run_turn(rig: &mut Rig) -> Arc<AtomicBool> {
    let cancel = Arc::new(AtomicBool::new(false));
    rig.app_mut().session.is_processing = true;
    rig.app_mut().session.cancel_flag = Some(Arc::clone(&cancel));
    cancel
}

// ------------------------------------------------------------ when it goes on

#[test]
fn the_map_goes_on_while_the_main_window_is_minimized() {
    let mut rig = rig();
    rig.tear_off(MAP);
    let mut before = read_at(&rig).expect("it has read");
    for _ in 0..3 {
        for _ in 0..3 {
            rig.wait_without_main();
        }
        let now = read_at(&rig).expect("it has read");
        assert!(now >= before + Duration::from_secs(2), "it reads on");
        before = now;
    }
    // While it shows nothing at all, it reads nothing.
    for _ in 0..5 {
        rig.wait_hidden();
    }
    assert_eq!(read_at(&rig), Some(before));
}

#[test]
fn the_map_goes_on_beside_any_tab_of_the_main_window() {
    let mut rig = rig();
    rig.tear_off(MAP);
    for key in [Key::Num1, Key::Num2] {
        rig.press_with(Modifiers::ALT, key);
        let before = read_at(&rig).expect("it has read");
        rig.steps(16);
        let now = read_at(&rig).expect("it has read");
        assert!(now >= before + Duration::from_secs(2), "{key:?}");
    }
}

#[test]
fn a_map_that_is_not_shown_reads_nothing() {
    let mut rig = rig();
    rig.steps(20);
    assert_eq!(read_at(&rig), None, "not even for the title of its tab");
    assert!(rig.app().session_map.snapshot.is_none());

    rig.run("view.session_map");
    let before = read_at(&rig).expect("it reads once it is shown");
    rig.steps(20);
    assert!(read_at(&rig) > Some(before), "and goes on");

    rig.press_with(Modifiers::ALT, Key::Num1);
    let before = read_at(&rig);
    rig.steps(40);
    assert_eq!(read_at(&rig), before, "covered by the transcript");
}

#[test]
fn a_map_that_is_not_shown_asks_for_no_frames() {
    let mut rig = rig();
    let ctx = rig.harness.ctx.clone();
    ctx.all_styles_mut(|style| {
        style.visuals.text_cursor.blink = false;
        // The harness turns the animations off.
        style.animation_time = 1.0 / 12.0;
    });
    let moves = Duration::from_millis(40);
    rig.run("view.session_map");
    show(&mut rig, working());
    // Past the fade of a tab that has come up.
    rig.steps(10);
    assert!(main_sleeps(&rig) <= moves, "something moves on the map");

    rig.press_with(Modifiers::ALT, Key::Num1);
    rig.steps(10);
    assert!(main_sleeps(&rig) > moves, "{:?}", main_sleeps(&rig));

    // In its own window, it is that one which is drawn.
    rig.tear_off(MAP);
    rig.steps(10);
    assert!(rig.windows.repaint_delay(viewport_id(MAP)) <= moves);
    assert!(main_sleeps(&rig) > moves, "{:?}", main_sleeps(&rig));
}

// ------------------------------------------------------------------ the title

#[test]
fn the_title_says_how_many_wait() {
    let mut rig = rig();
    assert_eq!(rig.find_tab(MAP).as_deref(), Some("Session map"));
    rig.run("view.session_map");
    show(&mut rig, waiting(3));
    let title = Some("Session map (3 waiting)");
    assert_eq!(rig.find_tab(MAP).as_deref(), title);
    // Covered, it says what was read last.
    rig.press_with(Modifiers::ALT, Key::Num1);
    assert_eq!(rig.find_tab(MAP).as_deref(), title);

    rig.tear_off(MAP);
    assert_eq!(Some(&*rig.windows.title(viewport_id(MAP))), title);
    show(&mut rig, waiting(0));
    assert_eq!(rig.windows.title(viewport_id(MAP)), "Session map");
}

/// The number changes with an update, after which nothing else may draw the title
/// for as long as the next one takes.
#[test]
fn the_title_follows_an_update_at_once() {
    let mut rig = rig();
    rig.run("view.session_map");
    show(&mut rig, waiting(3));
    rig.steps(10);
    show_until_read(&mut rig, waiting(3));
    rig.steps(1);
    let counts = |rig: &Rig| rig.app().session_map.snapshot.as_ref().map(|it| it.counts);
    assert_eq!(counts(&rig).map(|it| it.needs_you), Some(0), "it has read");
    assert_eq!(main_sleeps(&rig), Duration::ZERO, "the tab is drawn again");
    rig.steps(1);
    assert_eq!(rig.find_tab(MAP).as_deref(), Some("Session map"));

    // In its window, while nothing happens in the main one.
    let id = viewport_id(MAP);
    rig.tear_off(MAP);
    show(&mut rig, waiting(3));
    rig.windows.commands(id);
    show_until_read(&mut rig, waiting(3));
    rig.windows.push(id, Event::PointerGone);
    rig.windows.draw_waiting(&rig.harness.ctx, STEP);
    assert_eq!(counts(&rig).map(|it| it.needs_you), Some(0), "it has read");
    let commands = rig.windows.commands(id);
    let title = ViewportCommand::Title("Session map".to_string());
    assert!(commands.contains(&title), "{commands:?}");
}

// ------------------------------------------------------------------- the keys

#[test]
fn escape_closes_the_report_in_the_window_and_nothing_else() {
    let mut rig = rig();
    rig.tear_off(MAP);
    show(&mut rig, ended_spec());
    rig.act(|app| {
        app.sidebar.focused = true;
        app.show_log = false;
    });
    rig.click_in(MAP, COVERAGE);
    assert!(shows_report(&rig));

    // The keys of the window are the report's.
    rig.app_mut().sidebar.focused = true;
    rig.press_in(MAP, Modifiers::ALT, Key::L);
    assert!(!rig.app().show_log, "no shortcut");
    assert!(shows_report(&rig));
    rig.press_in(MAP, Modifiers::NONE, Key::Escape);
    assert!(!shows_report(&rig), "it is closed");
    assert!(rig.app().sidebar.focused, "the App has not got the key");
    assert_eq!(rig.windows.open(), [viewport_id(MAP)]);

    // Without it, both keys get there.
    rig.press_in(MAP, Modifiers::ALT, Key::L);
    assert!(rig.app().show_log);
    rig.app_mut().sidebar.focused = true;
    rig.press_in(MAP, Modifiers::NONE, Key::Escape);
    assert!(!rig.app().sidebar.focused);
}

#[test]
fn a_report_in_the_window_leaves_the_main_window_its_keys() {
    let mut rig = rig();
    rig.tear_off(MAP);
    show(&mut rig, ended_spec());
    rig.click_in(MAP, COVERAGE);
    assert!(shows_report(&rig));

    focus_prompt(&mut rig);
    rig.type_text("draft");
    assert_eq!(rig.app().session.input, "draft");
    rig.press_with(Modifiers::ALT, Key::I);
    assert!(rig.app().show_tasks_panel, "a shortcut");
    focus_prompt(&mut rig);
    let cancel = run_turn(&mut rig);
    rig.press_with(Modifiers::NONE, Key::Escape);
    assert!(cancel.load(Ordering::Relaxed), "Esc stops the turn");
    assert!(shows_report(&rig), "and leaves the report");
}

#[test]
fn a_report_over_the_tab_takes_escape_until_the_tab_is_covered() {
    let mut rig = rig();
    rig.run("view.session_map");
    show(&mut rig, ended_spec());
    let press_coverage = |rig: &mut Rig| {
        rig.harness.get_by_label(COVERAGE).click();
        rig.steps(3);
        assert!(spec_coverage::is_open(&rig.harness.ctx));
    };
    focus_prompt(&mut rig);
    let cancel = run_turn(&mut rig);
    press_coverage(&mut rig);
    rig.press_with(Modifiers::NONE, Key::Escape);
    assert!(rig.harness.query_by_label(REPORT).is_none());
    assert!(!cancel.load(Ordering::Relaxed), "the turn goes on");

    // Something else brings the transcript to the front meanwhile.
    press_coverage(&mut rig);
    rig.act(|app| app.open_new_session().expect("a session"));
    rig.steps(5);
    assert_eq!(rig.state_of(MAP), PanelState::Open);
    rig.type_text("x");
    assert_eq!(rig.app().session.input, "x", "nobody sees the report");
}

// ----------------------------------------------------------------- going there

#[test]
fn the_command_brings_the_map_to_the_front() {
    let mut rig = rig();
    rig.press_with(Modifiers::ALT, Key::Num2);
    rig.step_until("the workflows are listed", |app| {
        !app.workflow_editor_reading()
    });
    let name = rig
        .harness
        .get_by_role_and_label(Role::TextInput, NAME_LABEL);
    assert!(name.is_focused(), "the workflow has the keyboard");
    rig.run("view.session_map");
    assert_eq!(rig.state_of(MAP), PanelState::Front);
    rig.type_text("a");
    assert_eq!(rig.app().session.input, "a", "the prompt has it now");

    // In its window, that one comes to the front.
    rig.tear_off(MAP);
    rig.press_with(Modifiers::ALT, Key::Num2);
    rig.steps(5);
    let is_focused = |rig: &Rig| {
        let name = rig
            .harness
            .get_by_role_and_label(Role::TextInput, NAME_LABEL);
        name.is_focused()
    };
    assert!(is_focused(&rig));
    rig.times_raised(viewport_id(MAP));
    rig.run("view.session_map");
    assert_eq!(rig.times_raised(viewport_id(MAP)), 1);
    assert!(!rig.is_docked(MAP));
    assert_eq!(rig.state_of(PaneId::Workflow), PanelState::Front);
    assert!(is_focused(&rig), "the main window keeps its keyboard");
}

/// Also one from a screen reader, which presses nothing that takes the keyboard from
/// a workflow in sight.
#[test]
fn a_click_on_the_tab_gives_the_prompt_the_keyboard() {
    for has_pointer in [true, false] {
        let mut rig = rig::rig_with(&rig::beside());
        rig.press_with(Modifiers::ALT, Key::Num2);
        rig.step_until("the workflows are listed", |app| {
            !app.workflow_editor_reading()
        });
        let name = rig
            .harness
            .get_by_role_and_label(Role::TextInput, NAME_LABEL);
        assert!(name.is_focused(), "the workflow has the keyboard");
        let title = rig.find_tab(MAP).expect("a tab");
        let tab = rig.harness.get_by_role_and_label(Role::Tab, &title);
        if has_pointer {
            tab.click();
        } else {
            tab.click_accesskit();
        }
        rig.steps(3);
        assert_eq!(rig.state_of(MAP), PanelState::Front);
        rig.type_text("a");
        assert_eq!(rig.app().session.input, "a", "pointer: {has_pointer}");
    }
}

/// A key for it, chosen by the person, works in a window while the main one is
/// minimized, and does not call for that.
#[test]
fn the_command_needs_no_main_window_for_a_torn_off_map() {
    let dir = crate::scratch_tempdir("panel-windows-");
    let keys = r#"{ "view.session_map": "Alt+3" }"#;
    std::fs::write(dir.path().join("keys.json"), keys).expect("write");
    let mut rig = rig::rig_over(dir, Frame::Native);
    rig.tear_off(PaneId::Log);
    rig.tear_off(MAP);
    rig.wait_without_main();
    rig.times_raised(viewport_id(MAP));
    rig.times_raised(ViewportId::ROOT);
    let log = viewport_id(PaneId::Log);
    rig.windows.push(log, press(Modifiers::ALT, Key::Num3));
    rig.wait_without_main();
    assert_eq!(rig.times_raised(viewport_id(MAP)), 1);
    assert_eq!(rig.times_raised(ViewportId::ROOT), 0);
}

#[test]
fn its_window_opens_as_large_as_that_of_a_workflow() {
    let ctx = egui::Context::default();
    let mut windows = PanelWindows::default();
    windows.open(&ctx, &MAP.into(), None);
    let builder = windows.builder(&MAP.into(), "Session map", &Frame::Native);
    let builder = builder.expect("it is open");
    assert_eq!(builder.inner_size, Some(vec2(900.0, 700.0)));
    assert_eq!(builder.min_inner_size, Some(vec2(320.0, 240.0)));
}
