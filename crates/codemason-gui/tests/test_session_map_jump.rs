//! Going from the session map to a session, in the window that shows it: which window
//! comes to the front, what it shows then, and what stays as it was.

#[path = "support/panel_windows.rs"]
#[allow(dead_code)]
mod rig;
#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use codemason_agent::task::{ReportStatus, TaskEntry, TaskStatus};
use codemason_app_core::app::{App, PendingQuestion, QuestionRequest};
use codemason_app_core::session_map::Filters;
use codemason_config::permission::PermissionRequest;
use codemason_gui::dock::PaneId;
use codemason_gui::panel_windows::{WindowKey, viewport_id};
use craft_ui::docking::PanelState;
use egui::{ViewportCommand, ViewportId};
use rig::{Rig, draft, open_sessions, rig, selected, view};

const MAP: PaneId = PaneId::SessionMap;

/// What a window sends to call for a person when it does not get the focus.
const ATTENTION: ViewportCommand =
    ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational);

/// The sessions `a`, `b` and `c`, the last one selected, with a window for `a`.
/// The map is in front of the transcript.
fn rig_with_map() -> (Rig, [String; 3], WindowKey) {
    let mut rig = rig();
    let ids = open_sessions(&mut rig, ["a", "b", "c"]);
    let window = rig.tear_off_session(&ids[0]);
    rig.app_mut()
        .advance_permission_clock_for_tests(Duration::ZERO);
    rig.run("view.session_map");
    assert_eq!(rig.state_of(MAP), PanelState::Front);
    forget_calls(&rig);
    (rig, ids, window)
}

/// Forgets what every window was asked for so far.
fn forget_calls(rig: &Rig) {
    for id in rig.windows.open().into_iter().chain([ViewportId::ROOT]) {
        rig.windows.commands(id);
    }
}

/// Asks for session `id` as the map does.
fn reveal(rig: &mut Rig, id: &str) {
    rig.act(|app| {
        let answering = app.answering_session(id);
        app.request_reveal(&answering);
    });
    rig.steps(4);
}

fn question(session: &str) -> PendingQuestion {
    PendingQuestion::new(QuestionRequest {
        id: format!("q-{session}"),
        session_id: session.to_string(),
        question: "which one?".to_string(),
        options: vec!["one".to_string()],
        default_index: None,
        expire_at_ms: None,
        secret: false,
    })
}

fn permission(session: &str) -> PermissionRequest {
    PermissionRequest {
        id: format!("p-{session}"),
        session_id: session.to_string(),
        permission: "bash".to_string(),
        patterns: vec!["ls".to_string()],
        metadata: serde_json::Value::Null,
        tool_call_id: None,
    }
}

/// Lets a sub-agent `child` of the session `parent` run.
fn run_agent(app: &mut App, parent: &str, child: &str) {
    app.active_tasks.push(TaskEntry {
        id: format!("task-{child}"),
        parent_session_id: parent.to_string(),
        child_session_id: child.to_string(),
        agent_name: "explore".to_string(),
        task_prompt: "look around".to_string(),
        model: None,
        background: true,
        detached: false,
        status: TaskStatus::Running,
        result: None,
        error: None,
        created_at: chrono::Utc::now(),
        completed_at: None,
        reported: false,
        waiter_count: 0,
        output_file: None,
        report_status: ReportStatus::default(),
        time_bound_secs: None,
    });
}

#[test]
fn a_session_with_a_window_is_raised_there() {
    let (mut rig, [a, _, c], window) = rig_with_map();
    reveal(&mut rig, &a);
    assert_eq!(rig.times_raised(viewport_id(&window)), 1);
    assert_eq!(rig.times_raised(ViewportId::ROOT), 0, "the main one stays");
    assert_eq!(selected(&rig), Some(c), "with its session");
    assert_eq!(rig.state_of(MAP), PanelState::Front, "and its tab");
}

#[test]
fn a_session_without_a_window_opens_in_the_main_one() {
    let (mut rig, [_, b, _], window) = rig_with_map();
    rig.act(|app| app.sidebar.focused = true);
    reveal(&mut rig, &b);
    assert_eq!(rig.times_raised(ViewportId::ROOT), 1);
    assert_eq!(rig.times_raised(viewport_id(&window)), 0);
    assert_eq!(selected(&rig), Some(b));
    assert_eq!(rig.state_of(PaneId::Messages), PanelState::Front);
    assert!(!rig.app().sidebar.focused, "the prompt gets the keys");
}

/// Also the session that is selected already: the map covers its transcript.
#[test]
fn the_selected_session_comes_out_from_under_the_map() {
    let (mut rig, [_, _, c], _) = rig_with_map();
    reveal(&mut rig, &c);
    assert_eq!(selected(&rig), Some(c));
    assert_eq!(rig.state_of(PaneId::Messages), PanelState::Front);
}

#[test]
fn an_agents_question_opens_where_it_is_answered() {
    let (mut rig, [a, b, c], window) = rig_with_map();
    for (parent, child) in [(&a, "sub-a"), (&b, "sub-b")] {
        rig.act(|app| {
            run_agent(app, parent, child);
            let at = app.background.position(parent).expect("open");
            let view = app.background.view_mut_for_test(at);
            view.questions.push(question(child));
        });
    }
    reveal(&mut rig, "sub-a");
    assert_eq!(rig.times_raised(viewport_id(&window)), 1);
    assert_eq!(selected(&rig), Some(c), "it is in a window");

    reveal(&mut rig, "sub-b");
    assert_eq!(selected(&rig), Some(b), "it is in the main one");
}

#[test]
fn a_window_that_gets_no_focus_asks_for_attention() {
    let (mut rig, [a, ..], window) = rig_with_map();
    rig.windows.set_focused(viewport_id(&window), false);
    reveal(&mut rig, &a);
    rig.steps(8);
    let called = rig.windows.commands(viewport_id(&window));
    assert!(called.contains(&ATTENTION), "{called:?}");
    let main = rig.windows.commands(ViewportId::ROOT);
    assert!(!main.contains(&ATTENTION), "{main:?}");
}

#[test]
fn a_deleted_session_is_reported() {
    let (mut rig, [_, b, c], _) = rig_with_map();
    rig.act(|app| {
        let filters = Filters {
            idle: true,
            ..app.session_map.filters
        };
        app.filter_session_map(filters, std::time::Instant::now());
        let at = app.background.position(&b).expect("open");
        app.background.remove(at);
        app.storage.delete_session(&b).expect("delete");
        // An update is not due for an hour.
        let later = std::time::Instant::now() + Duration::from_secs(3600);
        app.session_map.read_at = Some(later);
    });
    let shows = |rig: &Rig| {
        let map = rig.app().session_map.snapshot.clone().expect("a map");
        let mut sessions = map.projects.iter().flat_map(|p| &p.sessions);
        sessions.any(|session| session.id == b)
    };
    assert!(shows(&rig), "it is still on the map");
    reveal(&mut rig, &b);
    let status = rig.app().status.clone();
    assert_eq!(status, format!("[warn] session: session not found: {b}"));
    assert!(!shows(&rig), "the map reads again at once");
    assert_eq!(selected(&rig), Some(c));
    assert_eq!(rig.state_of(MAP), PanelState::Front, "nothing covers it");
    assert_eq!(rig.times_raised(ViewportId::ROOT), 0);
}

#[test]
fn it_works_from_a_torn_off_map_with_the_main_window_minimized() {
    let (mut rig, [_, b, _], _) = rig_with_map();
    rig.tear_off(MAP);
    rig.windows.set_focused(viewport_id(MAP), true);
    forget_calls(&rig);
    rig.act(|app| app.request_reveal(&b));
    rig.harness.ctx.request_repaint_of(viewport_id(MAP));
    rig.wait_without_main();
    assert_eq!(selected(&rig), Some(b.clone()));
    let sent = rig.windows.commands(ViewportId::ROOT);
    let is_restored = sent.contains(&ViewportCommand::Minimized(false));
    assert!(is_restored, "{sent:?}");
    let raised = sent.iter().filter(|it| **it == ViewportCommand::Focus);
    assert_eq!(raised.count(), 1, "once: {sent:?}");

    // What was typed there before it is drawn is not for that session.
    rig.harness.event(egui::Event::Text("x".into()));
    rig.steps(3);
    assert_eq!(draft(&rig, &b), "");
    assert_eq!(rig.state_of(PaneId::Messages), PanelState::Front);
}

#[test]
fn the_map_stays_open() {
    let (mut rig, [a, b, _], _) = rig_with_map();
    reveal(&mut rig, &b);
    assert!(rig.is_docked(MAP), "as a tab behind the transcript");
    rig.tear_off(MAP);
    for id in [&a, &b] {
        reveal(&mut rig, id);
        assert!(rig.windows.open().contains(&viewport_id(MAP)));
    }
}

/// It goes there, and the question is still to be answered.
#[test]
fn nothing_is_answered_by_going_there() {
    let (mut rig, [a, b, _], _) = rig_with_map();
    for id in [&a, &b] {
        rig.act(|app| {
            let at = app.background.position(id).expect("open");
            let view = app.background.view_mut_for_test(at);
            view.permission_queue.push_back(permission(id));
        });
    }
    for id in [&a, &b] {
        reveal(&mut rig, id);
        assert_eq!(view(&rig, id, |view| view.permission_queue.len()), 1);
    }
}

/// A dialog stops every window but its own, so its window comes instead.
#[test]
fn an_open_dialog_is_shown_instead() {
    let (mut rig, [a, b, c], window) = rig_with_map();
    rig.tear_off(MAP);
    rig.act(|app| app.quit_confirm_open = true);
    rig.steps(3);
    for id in [&a, &b] {
        forget_calls(&rig);
        reveal(&mut rig, id);
        assert_eq!(rig.times_raised(ViewportId::ROOT), 1);
        assert_eq!(rig.times_raised(viewport_id(&window)), 0);
        assert_eq!(selected(&rig), Some(c.clone()));
        assert!(rig.app().quit_confirm_open, "and it is still asked");
    }
}
