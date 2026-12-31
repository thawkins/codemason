//! The session map in the app: as a tab and in a window of its own, when it reads
//! the sessions there, what its title says, and who gets the keys.
//!
//! That its tab leaves the dock and comes back is tested with the other panes
//! (`test_panel_windows_gui`, `test_tab_tear_off`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use codemason_agent::event::Event as AgentEvent;
use codemason_agent::session::loop_state::LoopSpec;
use codemason_app_core::app::{PendingQuestion, QuestionRequest, SessionView, SpecOutcome};
use codemason_app_core::message_blocks::SpecTaskState;
use codemason_app_core::session_map::{Snapshot, SpecRunState, Work};
use codemason_app_core::sessions_sidebar_state;
use codemason_gui::dialogs::session_menu::SESSION_MENU_TITLE;
use codemason_gui::dialogs::spec_coverage;
use codemason_gui::dock::PaneId;
use codemason_gui::metrics::space;
use codemason_gui::panel_windows::{PanelWindows, viewport_id};
use codemason_gui::panels::workflow_editor::NAME_LABEL;
use codemason_gui::shell::PROMPT_LABEL;
use craft_ui::docking::PanelState;
use craft_window::policy::Frame;
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, ViewportCommand, ViewportId, vec2};
use egui_kittest::kittest::Queryable;
use tokio::runtime::Handle;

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

/// Has the next frame of the map read the sessions.
fn read_soon(rig: &mut Rig) {
    rig.app_mut().session_map.read_at = Instant::now().checked_sub(Duration::from_secs(60));
}

/// A session that works, so that dots run and icons turn.
fn working() -> Snapshot {
    map(vec![session("s", Work::Working)], Vec::new())
}

/// Has the sessions `ids`, open in the background and listed in the sidebar, each ask
/// a question.
fn ask(rig: &mut Rig, ids: &[&str]) {
    rig.act(|app| {
        let folder = app.cwd.clone();
        for id in ids {
            app.storage.create_session(id, &folder).expect("session");
            let mut view = SessionView::new(
                app.session.agent_name.clone(),
                app.session.agent_info.clone(),
                app.session.current_agent_index,
            );
            view.session_id = Some(id.to_string());
            view.questions.push(PendingQuestion::new(QuestionRequest {
                id: format!("q-{id}"),
                session_id: id.to_string(),
                question: "which one?".to_string(),
                options: vec!["a".to_string()],
                default_index: None,
                expire_at_ms: None,
                secret: false,
            }));
            app.background.insert_front(view);
        }
        app.sidebar.dirty = true;
        sessions_sidebar_state::refresh_if_dirty(app);
    });
}

/// Has the questions of all sessions answered.
fn answer(rig: &mut Rig) {
    rig.act(|app| {
        let open = std::iter::from_fn(|| app.background.remove(0));
        for mut view in open.collect::<Vec<_>>() {
            view.questions.clear();
            app.background.insert_front(view);
        }
    });
}

/// Wakes the main window, as an event of an agent does.
fn wake_main(rig: &Rig) {
    rig.harness.ctx.request_repaint_of(ViewportId::ROOT);
}

fn map_tab(rig: &Rig) -> String {
    rig.find_tab(MAP).expect("a tab")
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
    ask(&mut rig, &["a", "b", "c"]);
    rig.steps(4);
    let title = Some("Session map (3 waiting)");
    assert_eq!(rig.find_tab(MAP).as_deref(), title);
    // Covered, it says the same.
    rig.press_with(Modifiers::ALT, Key::Num1);
    assert_eq!(rig.find_tab(MAP).as_deref(), title);

    rig.tear_off(MAP);
    assert_eq!(Some(&*rig.windows.title(viewport_id(MAP))), title);
    answer(&mut rig);
    rig.steps(4);
    assert_eq!(rig.windows.title(viewport_id(MAP)), "Session map");
}

#[test]
fn the_title_of_a_covered_map_follows_the_answers() {
    let mut rig = rig();
    rig.run("view.session_map");
    ask(&mut rig, &["a", "b"]);
    rig.steps(4);
    rig.press_with(Modifiers::ALT, Key::Num1);
    let before = read_at(&rig);
    assert_eq!(map_tab(&rig), "Session map (2 waiting)");
    answer(&mut rig);
    rig.steps(1);
    assert_eq!(map_tab(&rig), "Session map");
    assert_eq!(read_at(&rig), before, "the map has read nothing");
}

#[test]
fn the_title_counts_before_the_map_was_ever_opened() {
    let mut rig = rig();
    ask(&mut rig, &["a"]);
    rig.steps(1);
    assert_eq!(map_tab(&rig), "Session map (1 waiting)");
    assert_eq!(read_at(&rig), None);
    assert!(rig.app().session_map.snapshot.is_none());
}

#[test]
fn the_title_of_a_paused_map_follows_and_the_map_does_not() {
    let mut rig = rig();
    rig.run("view.session_map");
    rig.app_mut().session_map.is_paused = true;
    ask(&mut rig, &["a"]);
    rig.steps(4);
    assert_eq!(map_tab(&rig), "Session map (1 waiting)");
    assert!(rig.harness.query_by_label("Needs you 0").is_some());
    assert!(rig.harness.query_by_label("Needs you 1").is_none());
}

/// The task bar shows the title of the window also while the desktop draws no other
/// one, or none at all.
#[test]
fn the_title_of_the_window_needs_no_main_window() {
    for is_paused in [false, true] {
        let mut rig = rig();
        let id = viewport_id(MAP);
        rig.tear_off(MAP);
        rig.app_mut().session_map.is_paused = is_paused;
        rig.wait_without_main();
        rig.windows.commands(id);
        ask(&mut rig, &["a"]);
        wake_main(&rig);
        rig.wait_without_main();
        let title = |text: &str| ViewportCommand::Title(text.to_string());
        let titles = |rig: &Rig| {
            let commands = rig.windows.commands(id).into_iter();
            let titles = commands.filter(|it| matches!(it, ViewportCommand::Title(_)));
            titles.collect::<Vec<_>>()
        };
        assert_eq!(titles(&rig), [title("Session map (1 waiting)")]);

        answer(&mut rig);
        wake_main(&rig);
        assert!(rig.wait_hidden() > 0);
        assert_eq!(titles(&rig), [title("Session map")], "no window is drawn");
    }
}

#[test]
fn a_number_that_stays_asks_for_no_frames() {
    let mut rig = rig();
    let ctx = rig.harness.ctx.clone();
    ctx.all_styles_mut(|style| style.visuals.text_cursor.blink = false);
    ask(&mut rig, &["a"]);
    // The housekeeping starts work in the background now and then, and looks for its
    // end five times a second. From the first moment without any, no pass is due.
    let deadline = Instant::now() + Duration::from_secs(30);
    while rig.app().has_pending_work() {
        assert!(Instant::now() < deadline, "never quiet");
        std::thread::sleep(Duration::from_millis(5));
        rig.steps(1);
    }
    rig.app_mut().jobs_last_poll = Instant::now() + Duration::from_secs(3600);
    rig.steps(20);
    assert_eq!(map_tab(&rig), "Session map (1 waiting)");
    let moves = Duration::from_millis(500);
    for _ in 0..10 {
        rig.steps(1);
        assert!(main_sleeps(&rig) > moves, "{:?}", main_sleeps(&rig));
    }
    answer(&mut rig);
    rig.steps(1);
    assert_eq!(map_tab(&rig), "Session map");
    assert!(main_sleeps(&rig) > moves, "once: {:?}", main_sleeps(&rig));
}

/// The map can notice a change by itself, after its title was drawn, and nothing else
/// may draw that for as long as the next update takes.
#[test]
fn the_title_follows_an_update_at_once() {
    let mut rig = rig();
    rig.run("view.session_map");
    ask(&mut rig, &["a"]);
    answer(&mut rig);
    let ended = AgentEvent::LoopTerminated {
        session_id: "a".to_string(),
        status: "completed".to_string(),
        iterations: 4,
        verification: None,
        reason: None,
    };
    rig.act(|app| Handle::current().block_on(app.handle_event(ended)));
    rig.steps(10);
    assert_eq!(map_tab(&rig), "Session map (1 waiting)");
    // A new loop takes the end of the last one away. The housekeeping would notice it
    // too, but is not due.
    rig.act(|app| {
        let spec = LoopSpec::new("coder", "goal");
        Handle::current().block_on(app.session_processor.start_loop("a", spec));
        app.jobs_last_poll = Instant::now();
    });
    read_soon(&mut rig);
    rig.steps(1);
    let counts = |rig: &Rig| rig.app().session_map.snapshot.as_ref().map(|it| it.counts);
    assert_eq!(counts(&rig).map(|it| it.needs_you), Some(0), "it has read");
    assert_eq!(main_sleeps(&rig), Duration::ZERO, "the tab is drawn again");
    rig.steps(1);
    assert_eq!(rig.find_tab(MAP).as_deref(), Some("Session map"));

    // In its window, while nothing happens in the main one.
    let id = viewport_id(MAP);
    rig.tear_off(MAP);
    ask(&mut rig, &["b"]);
    rig.steps(4);
    assert_eq!(rig.windows.title(id), "Session map (1 waiting)");
    rig.windows.commands(id);
    answer(&mut rig);
    read_soon(&mut rig);
    rig.windows.push(id, Event::PointerGone);
    rig.windows.draw_waiting(&rig.harness.ctx, STEP);
    assert_eq!(counts(&rig).map(|it| it.needs_you), Some(0), "it has read");
    let commands = rig.windows.commands(id);
    let title = ViewportCommand::Title("Session map".to_string());
    assert!(commands.contains(&title), "{commands:?}");
}

// ------------------------------------------------------------------ its margin

#[test]
fn the_map_keeps_clear_of_the_edges_of_its_pane() {
    let mut rig = rig();
    rig.run("view.session_map");
    show(&mut rig, working());
    let first = "Working 0";
    // The strip of the tabs starts where the pane does.
    let edge = rig
        .harness
        .get_by_role_and_label(Role::Tab, "Transcript")
        .rect();
    let chip = rig.harness.get_by_label(first).rect();
    // The strip is not on whole points.
    let edge = edge.left().round();
    assert!(chip.left().round() >= edge + space::SM, "{chip} {edge}");

    // This one has the title bar of the desktop, so the pane starts at 0.
    rig.tear_off(MAP);
    let chip = rig.windows.rect(viewport_id(MAP), Role::CheckBox, first);
    assert!(chip.left() >= space::SM, "{chip}");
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

/// The list is in the main window, and the menu of a card where the card is.
#[test]
fn the_menu_of_a_card_opens_and_works_in_the_window_of_the_map() {
    let mut rig = rig();
    show(&mut rig, working());
    rig.tear_off(MAP);
    rig.steps(4);
    let id = viewport_id(MAP);
    let opens = |rig: &mut Rig| {
        rig.windows
            .right_click(id, |label| label.starts_with("s, working"));
        rig.steps(3);
        assert!(rig.app().sidebar.menu.is_some());
        assert!(rig.windows.has_label(id, SESSION_MENU_TITLE));
        assert!(rig.harness.query_by_label(SESSION_MENU_TITLE).is_none());
    };
    opens(&mut rig);
    rig.press_in(MAP, Modifiers::NONE, Key::ArrowDown);
    let cursor = rig.app().sidebar.menu.as_ref().map(|menu| menu.cursor);
    assert_eq!(cursor, Some(1), "it gets the keys");
    rig.press_in(MAP, Modifiers::NONE, Key::Escape);
    assert!(rig.app().sidebar.menu.is_none());
    assert!(!rig.app().sidebar.focused, "the list does not get them");

    opens(&mut rig);
    rig.windows.right_click(id, |label| label == "Fit");
    rig.steps(3);
    assert!(
        rig.app().sidebar.menu.is_none(),
        "a press beside it closes it"
    );
    opens(&mut rig);
    rig.windows.click(id, "Move to section");
    rig.steps(3);
    let has_submenu = |rig: &Rig| {
        let app = rig.app();
        app.sidebar
            .menu
            .as_ref()
            .is_some_and(|m| m.submenu.is_some())
    };
    assert!(has_submenu(&rig));

    // A key in the main window closes it, and so does the end of its window.
    rig.type_text("x");
    assert!(rig.app().sidebar.menu.is_none());
    opens(&mut rig);
    rig.close_window(MAP);
    assert!(rig.app().sidebar.menu.is_none());
}
