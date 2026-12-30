//! Going from the session map to a session, in the window that shows it: which window
//! comes to the front, what it shows then, and what stays as it was.

#[path = "support/panel_windows.rs"]
#[allow(dead_code)]
mod rig;
#[path = "support/mod.rs"]
mod support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use codemason_agent::event::Event as AgentEvent;
use codemason_agent::task::{ReportStatus, TaskEntry, TaskStatus};
use codemason_app_core::app::{
    App, PendingQuestion, PlanApprovalState, QuestionRequest, SessionView,
};
use codemason_app_core::message_blocks::SpecTaskState;
use codemason_app_core::session_map::{
    Filters, MapAgent, MapSession, Outcome, RequestStatus, Snapshot, SpecRunState, Work,
};
use codemason_app_core::sessions_sidebar_state;
use codemason_app_core::status_text;
use codemason_config::permission::PermissionRequest;
use codemason_gui::dock::PaneId;
use codemason_gui::panel_windows::{WindowKey, viewport_id};
use codemason_gui::panels::session_map::layout::{ANSWER_ROOM, CardId, SESSION_CARD, lay_out};
use codemason_storage::SessionRequest;
use craft_ui::docking::PanelState;
use egui::accesskit::Role;
use egui::{Key, Modifiers, Rect, ViewportCommand, ViewportId, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use rig::{Rig, draft, open_sessions, press, rig, selected, view};

use crate::test_session_map_gui::{
    a_spec, app_with, happens, harness_with, map, painted, place, request, session, tasks,
};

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
        app.filter_session_map(filters, Instant::now());
        let at = app.background.position(&b).expect("open");
        app.background.remove(at);
        app.storage.delete_session(&b).expect("delete");
        // An update is not due for an hour.
        let later = Instant::now() + Duration::from_secs(3600);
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
    assert_eq!(
        status,
        status_text::session_refused(status_text::session_not_found(&b))
    );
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

/// The session list can have the keyboard in a window of its own.
#[test]
fn the_window_of_the_session_list_gives_the_keyboard_away() {
    for has_own_window in [false, true] {
        let (mut rig, [_, b, _], _) = rig_with_map();
        if has_own_window {
            rig.tear_off(MAP);
        }
        let list = PaneId::Sessions;
        rig.tear_off(list);
        rig.press_in(list, Modifiers::NONE, Key::ArrowDown);
        assert!(rig.app().sidebar.focused);
        forget_calls(&rig);
        reveal(&mut rig, &b);
        assert_eq!(rig.times_raised(ViewportId::ROOT), 1);
        assert_eq!(rig.times_raised(viewport_id(list)), 0, "it stays behind");
        assert!(!rig.app().sidebar.focused);
        rig.type_text("x");
        assert_eq!(draft(&rig, &b), "x");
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

/// Also when that is the window of a session.
#[test]
fn a_dialog_of_a_session_window_is_shown_instead() {
    let (mut rig, [a, b, c], window) = rig_with_map();
    let other = rig.tear_off_session(&b);
    rig.tear_off(MAP);
    rig.type_in(&other, "/quit");
    rig.press_in(&other, Modifiers::NONE, Key::Enter);
    assert!(rig.app().quit_confirm_open);
    for id in [&a, &c] {
        forget_calls(&rig);
        reveal(&mut rig, id);
        assert_eq!(rig.times_raised(viewport_id(&other)), 1);
        assert_eq!(rig.times_raised(viewport_id(&window)), 0);
        assert_eq!(rig.times_raised(ViewportId::ROOT), 0);
        assert_eq!(selected(&rig), Some(c.clone()));
        assert!(rig.app().quit_confirm_open, "and it is still asked");
    }
}

// ------------------------------------------------------------ the buttons

/// The map in a window of its own beside the sessions of [`rig_with_map`], so that no
/// jump covers it. The names of the three sessions come too, as the cards say them.
fn rig_with_buttons() -> (Rig, [String; 3], WindowKey, [String; 3]) {
    let (mut rig, ids, window) = rig_with_map();
    rig.tear_off(MAP);
    let filters = Filters {
        idle: true,
        ..rig.app().session_map.filters
    };
    rig.act(|app| app.filter_session_map(filters, Instant::now()));
    let titles = ids.each_ref().map(|id| {
        let title = format!("Session {}", &id[..4]);
        rig.act(|app| app.storage.update_session(id, &title).expect("title"));
        title
    });
    rig.app_mut().sidebar.dirty = true;
    read(&mut rig);
    forget_calls(&rig);
    (rig, ids, window, titles)
}

/// Has the map read the sessions now.
fn read(rig: &mut Rig) {
    rig.act(|app| app.read_session_map(Instant::now()));
    draw(rig);
}

/// Draws the map as it is.
fn draw(rig: &mut Rig) {
    rig.harness.ctx.request_repaint_of(viewport_id(MAP));
    rig.steps(4);
}

/// Has the map show itself with `change`, until it is read again.
fn show(rig: &mut Rig, change: impl FnOnce(&mut Snapshot)) {
    rig.act(|app| {
        let map = app.session_map.snapshot.as_ref().expect("a map");
        let mut map = Snapshot::clone(map);
        change(&mut map);
        app.session_map.snapshot = Some(Arc::new(map));
        app.session_map.read_at = Some(Instant::now() + Duration::from_secs(3600));
    });
    draw(rig);
}

/// The session `id` of the map that is shown.
fn on_map<'a>(map: &'a mut Snapshot, id: &str) -> &'a mut MapSession {
    let mut sessions = map.projects.iter_mut().flat_map(|p| &mut p.sessions);
    let session = sessions.find(|session| session.id == id);
    session.expect("it is on the map")
}

/// Changes the view of the open session `id`, selected or not.
fn edit(rig: &mut Rig, id: &str, change: impl FnOnce(&mut SessionView)) {
    rig.act(|app| {
        if app.session.session_id.as_deref() == Some(id) {
            change(&mut app.session);
        } else {
            let at = app.background.position(id).expect("open");
            change(app.background.view_mut_for_test(at));
        }
    });
}

fn has(rig: &Rig, label: &str) -> bool {
    rig.windows.has_label(viewport_id(MAP), label)
}

fn a_plan() -> PlanApprovalState {
    PlanApprovalState {
        plan_text: "the plan".to_string(),
        anchor: None,
    }
}

/// How much waits in the view of session `id`.
fn waiting_in(rig: &Rig, id: &str) -> usize {
    view(rig, id, |view| {
        let plan = usize::from(view.plan_approval_pending.is_some());
        view.permission_queue.len() + view.questions.len() + plan
    })
}

#[test]
fn answer_goes_to_the_session() {
    let asks: [(&str, fn(&mut SessionView, &str)); 3] = [
        ("permission", |view, id| {
            view.permission_queue.push_back(permission(id));
        }),
        ("question", |view, id| view.questions.push(question(id))),
        ("plan", |view, _| {
            view.plan_approval_pending = Some(a_plan())
        }),
    ];
    for (kind, ask) in asks {
        let (mut rig, [a, b, c], window, titles) = rig_with_buttons();
        for id in [&a, &b] {
            edit(&mut rig, id, |view| ask(view, id));
        }
        read(&mut rig);
        rig.click_in(MAP, &format!("Answer {}", titles[0]));
        assert_eq!(rig.times_raised(viewport_id(&window)), 1, "{kind}");
        assert_eq!(selected(&rig), Some(c), "{kind}: it has a window");
        rig.click_in(MAP, &format!("Answer {}", titles[1]));
        assert_eq!(selected(&rig), Some(b.clone()), "{kind}");
        for id in [&a, &b] {
            assert_eq!(waiting_in(&rig, id), 1, "{kind}: still to be answered");
        }
    }
}

/// A teammate asks in the session that shows its team.
#[test]
fn answer_on_an_agent_goes_to_the_session_that_asks_for_it() {
    let (mut rig, [_, b, _], _, _) = rig_with_buttons();
    edit(&mut rig, &b, |view| view.questions.push(question("mate")));
    show(&mut rig, |map| {
        on_map(map, &b).agents = vec![
            agent("rev", Some("mate"), Work::NeedsAnswer),
            agent("new", None, Work::Working),
        ];
    });
    rig.click_in(MAP, "Answer rev");
    assert_eq!(selected(&rig), Some(b.clone()));
    assert_eq!(waiting_in(&rig, &b), 1);
}

fn agent(name: &str, session: Option<&str>, work: Work) -> MapAgent {
    MapAgent {
        key: name.to_string(),
        session_id: session.map(ToString::to_string),
        name: name.to_string(),
        work,
        prompt: None,
        target: None,
        waits_for: Vec::new(),
        depth: 1,
    }
}

#[test]
fn an_agent_without_a_session_takes_no_press() {
    let (mut rig, [_, b, c], _, _) = rig_with_buttons();
    show(&mut rig, |map| {
        on_map(map, &b).agents = vec![
            agent("rev", None, Work::NeedsAnswer),
            agent("sub", Some(&b), Work::Working),
        ];
    });
    let role = |rig: &Rig, role, label| {
        let window = viewport_id(MAP);
        rig.windows.rect(window, role, label);
    };
    role(&rig, Role::Group, "rev, asks a question");
    role(&rig, Role::Button, "sub, running");
    assert!(!has(&rig, "Answer rev"));
    rig.click_in(MAP, "rev, asks a question");
    assert_eq!(selected(&rig), Some(c));
    rig.click_in(MAP, "sub, running");
    assert_eq!(selected(&rig), Some(b));
}

/// Binds the sessions `ids` to one open request.
fn bind(app: &App, ids: [&String; 2]) {
    for id in ids {
        let request = SessionRequest {
            session_id: id.clone(),
            forge: "github".to_string(),
            host: "github.com".to_string(),
            repo: "acme/app".to_string(),
            number: 7,
            title: "Fix it".to_string(),
            web_url: "https://github.com/acme/app/pull/7".to_string(),
            head_branch: "feat/x".to_string(),
            state: "open".to_string(),
        };
        app.storage.set_session_request(&request).expect("bind");
        app.storage.set_session_autofix(id, true).expect("autofix");
    }
}

#[test]
fn open_session_does_not_resume_autofix() {
    let (mut rig, [a, b, _], _, _) = rig_with_buttons();
    rig.act(|app| {
        bind(app, [&a, &b]);
        app.storage.set_autofix_paused(&b, true).expect("pause");
        app.sidebar.launch_log = Some(Vec::new());
        app.sidebar.dirty = true;
    });
    read(&mut rig);
    // The card stands beside another session than the one that is paused.
    show(&mut rig, |map| {
        let mut requests = map.projects.iter_mut().flat_map(|p| &mut p.requests);
        requests.next().expect("the request").owner = a;
    });
    rig.click_in(MAP, "Open session #7 Fix it");
    assert_eq!(selected(&rig), Some(b.clone()));
    rig.act(|app| {
        app.sidebar.dirty = true;
        sessions_sidebar_state::refresh_if_dirty(app);
    });
    let app = rig.app();
    assert!(app.sidebar.is_autofix_paused(&b));
    let opened = app.sidebar.launch_log.as_ref().expect("a log");
    assert!(opened.is_empty(), "not the browser: {opened:?}");
}

#[test]
fn open_session_does_not_resume_a_spec_run() {
    let (mut rig, [_, b, _], _, _) = rig_with_buttons();
    edit(&mut rig, &b, |view| view.agent_halted = true);
    show(&mut rig, |map| {
        let run = a_spec(SpecRunState::Paused, tasks(&[SpecTaskState::Current]));
        on_map(map, &b).spec_run = Some(run);
    });
    rig.click_in(MAP, "Open session Spec: sample");
    assert_eq!(selected(&rig), Some(b.clone()));
    let is_halted = view(&rig, &b, |view| view.agent_halted && !view.is_processing);
    assert!(is_halted, "the run is still paused");
}

#[test]
fn going_to_an_ended_run_keeps_its_card() {
    let (mut rig, [_, b, _], _, titles) = rig_with_buttons();
    let ended = AgentEvent::LoopTerminated {
        session_id: b.clone(),
        status: "completed".to_string(),
        iterations: 4,
        verification: None,
        reason: None,
    };
    rig.agent.send(ended).expect("the window listens");
    rig.steps(4);
    read(&mut rig);
    let button = "Acknowledged Loop finished: goal reached";
    assert!(has(&rig, button));
    rig.click_in(MAP, "Go to next waiting (1)");
    assert_eq!(selected(&rig), Some(b.clone()));
    let card = format!("{}, needs you: loop finished", titles[1]);
    rig.click_in(MAP, &card);
    read(&mut rig);
    assert!(has(&rig, button), "it waits to be acknowledged");
    assert_eq!(rig.app().session_map.needs_you(), 1);
}

/// Lets each of `ids` ask, one after the other.
fn ask_in_turn(rig: &mut Rig, ids: &[&String]) {
    for id in ids {
        edit(rig, id, |view| view.questions.push(question(id)));
        rig.steps(2);
        read(rig);
    }
}

#[test]
fn next_goes_through_all_and_starts_again() {
    let (mut rig, [a, b, c], window, _) = rig_with_buttons();
    ask_in_turn(&mut rig, &[&b, &a, &c]);
    let next = "Go to next waiting (3)";
    for round in 0..2 {
        rig.click_in(MAP, next);
        assert_eq!(selected(&rig), Some(b.clone()), "{round}: the longest wait");
        assert_eq!(rig.times_raised(viewport_id(&window)), 0);
        rig.click_in(MAP, next);
        assert_eq!(rig.times_raised(viewport_id(&window)), 1, "{round}");
        rig.click_in(MAP, next);
        assert_eq!(selected(&rig), Some(c.clone()), "{round}: the newest");
    }
}

/// What it went to last can be answered by then.
#[test]
fn next_goes_on_after_one_that_is_gone() {
    let (mut rig, [a, b, c], ..) = rig_with_buttons();
    ask_in_turn(&mut rig, &[&a, &b, &c]);
    for _ in 0..2 {
        rig.click_in(MAP, "Go to next waiting (3)");
    }
    assert_eq!(selected(&rig), Some(b.clone()));
    edit(&mut rig, &b, |view| view.questions.clear());
    read(&mut rig);
    rig.click_in(MAP, "Go to next waiting (2)");
    assert_eq!(selected(&rig), Some(c));
}

#[test]
fn next_is_there_while_the_map_is_paused() {
    let (mut rig, [_, b, _], ..) = rig_with_buttons();
    ask_in_turn(&mut rig, &[&b]);
    rig.click_in(MAP, "Pause");
    edit(&mut rig, &b, |view| view.questions.clear());
    draw(&mut rig);
    assert!(has(&rig, "Needs you 1"), "it shows what it has read");
    rig.click_in(MAP, "Go to next waiting (1)");
    assert_eq!(selected(&rig), Some(b));
}

#[test]
fn next_is_gone_when_nothing_waits() {
    let (mut rig, [_, b, _], ..) = rig_with_buttons();
    let has_next = |rig: &Rig| {
        let window = viewport_id(MAP);
        rig.windows.has_label_with(window, "Go to next waiting")
    };
    assert!(!has_next(&rig));
    ask_in_turn(&mut rig, &[&b]);
    assert!(has_next(&rig));
    // Also with nothing on the map, as what it hides waits too.
    let none = Filters {
        working: false,
        needs_you: false,
        waits_for_autofix: false,
        open_requests: false,
        idle: false,
    };
    rig.act(|app| app.filter_session_map(none, Instant::now()));
    draw(&mut rig);
    assert!(has(&rig, "No active sessions") && has_next(&rig));
    edit(&mut rig, &b, |view| view.questions.clear());
    read(&mut rig);
    assert!(!has_next(&rig));
}

#[test]
fn an_answered_question_loses_its_button_with_the_next_update() {
    let (mut rig, [_, b, _], _, titles) = rig_with_buttons();
    ask_in_turn(&mut rig, &[&b]);
    let button = format!("Answer {}", titles[1]);
    assert!(has(&rig, &button));
    edit(&mut rig, &b, |view| view.questions.clear());
    // The map reads by itself every 2 seconds.
    rig.steps(16);
    assert!(!has(&rig, &button));
}

/// `Enter` is also the key that sends the draft.
#[test]
fn a_card_is_pressed_with_enter() {
    let (mut rig, [_, b, c], _, titles) = rig_with_buttons();
    rig.app_mut().session.input = "a draft".to_string();
    rig.windows.set_focused(viewport_id(MAP), true);
    let card = format!("{}, idle", titles[1]);
    for _ in 0..60 {
        rig.press_in(MAP, Modifiers::NONE, Key::Tab);
        if rig.windows.is_focused(viewport_id(MAP), &card) {
            break;
        }
    }
    assert!(rig.windows.is_focused(viewport_id(MAP), &card));
    rig.press_in(MAP, Modifiers::NONE, Key::Enter);
    assert_eq!(selected(&rig), Some(b));
    assert_eq!(draft(&rig, &c), "a draft", "it is not sent");
}

#[test]
fn an_event_line_goes_to_its_session() {
    let (mut rig, [a, b, c], window, titles) = rig_with_buttons();
    rig.act(|app| {
        happens(app, &a, None, "T-001 done", Outcome::Notice);
        happens(app, &b, None, "T-002 done", Outcome::Notice);
    });
    draw(&mut rig);
    rig.click_in(MAP, &format!("now, {}, T-001 done", titles[0]));
    assert_eq!(rig.times_raised(viewport_id(&window)), 1);
    assert_eq!(selected(&rig), Some(c));

    let line = format!("now, {}, T-002 done", titles[1]);
    for _ in 0..60 {
        rig.press_in(MAP, Modifiers::NONE, Key::Tab);
        if rig.windows.is_focused(viewport_id(MAP), &line) {
            break;
        }
    }
    assert!(rig.windows.is_focused(viewport_id(MAP), &line));
    rig.press_in(MAP, Modifiers::NONE, Key::Enter);
    assert_eq!(selected(&rig), Some(b));
}

/// In the main window the keys go to the prompt, but not those that press a control
/// of the map.
#[test]
fn a_key_that_presses_on_the_docked_map_leaves_the_draft() {
    let controls = ["card", "line", "next"];
    let keys = [Key::Enter, Key::Space];
    for (kind, key) in controls.map(|kind| keys.map(|key| (kind, key))).concat() {
        let (mut rig, [_, b, c], _) = rig_with_map();
        rig.act(|app| {
            app.storage.update_session(&b, "Second").expect("title");
            app.sidebar.dirty = true;
            happens(app, &b, None, "T-001 done", Outcome::Notice);
            app.session.input = "a draft".to_string();
        });
        ask_in_turn(&mut rig, &[&b]);
        let label = match kind {
            "card" => "Second, needs you: question",
            "line" => "now, Second, T-001 done",
            _ => "Go to next waiting (1)",
        };
        rig.harness.get_by_label(label).focus();
        rig.steps(3);
        // A desktop sends the text of a key in the same frame.
        let events = &mut rig.harness.input_mut().events;
        events.push(press(Modifiers::NONE, key));
        if key == Key::Space {
            events.push(egui::Event::Text(" ".into()));
        }
        rig.steps(5);
        assert_eq!(selected(&rig), Some(b), "{kind} {key:?}");
        assert_eq!(draft(&rig, &c), "a draft", "{kind} {key:?}");
    }
}

/// From the tab, whose place the transcript takes.
#[test]
fn a_press_on_the_docked_map_shows_the_transcript() {
    let (mut rig, [_, b, _], _) = rig_with_map();
    ask_in_turn(&mut rig, &[&b]);
    let next = rig.harness.get_by_label("Go to next waiting (1)");
    next.click();
    rig.steps(4);
    assert_eq!(selected(&rig), Some(b));
    assert_eq!(rig.state_of(PaneId::Messages), PanelState::Front);
    assert!(rig.is_docked(MAP));
}

// ------------------------------------------------------------ their places

/// Everything that can have a button: a session, two agents, a paused request that
/// another one waits for, and a paused spec run.
fn crowded() -> Snapshot {
    let mut asking = session("asking", Work::NeedsPermission);
    asking.agents = vec![
        agent("reviewer", Some("r"), Work::NeedsAnswer),
        MapAgent {
            depth: 2,
            ..agent("link checker", Some("l"), Work::NeedsPermission)
        },
    ];
    let mut halted = session("halted", Work::SpecEnded);
    let run = a_spec(SpecRunState::Paused, tasks(&[SpecTaskState::Current]));
    halted.spec_run = Some(run);
    let last = session("last", Work::NeedsPlan);
    let paused = request(1, "asking", RequestStatus::AutofixPaused);
    let mut waits = request(2, "asking", RequestStatus::AutofixPaused);
    waits.waits_for = vec![paused.key.clone()];
    let mut map = map(vec![asking, halted, last], vec![paused, waits]);
    map.counts.needs_you = 7;
    map
}

const MAP_BUTTONS: [&str; 7] = [
    "Answer asking",
    "Answer reviewer",
    "Answer link checker",
    "Answer last",
    "Open session #1 Request",
    "Open session #2 Request",
    "Open session Spec: sample",
];

#[tokio::test]
async fn the_buttons_cover_nothing_at_any_width() {
    let toolbar = [
        "Working 0",
        "Needs you 7",
        "Waiting for Auto-fix 0",
        "Open PR 0",
        "Idle 0",
        "Go to next waiting (7)",
        "Fit",
        "Pause",
        "Update every",
    ];
    let cards = [
        "asking, needs you: permission",
        "reviewer, asks a question",
        "link checker, asks for permission",
        "halted, needs you: spec finished",
        "last, needs you: plan",
        "#1 Request, Auto-fix paused",
        "#2 Request, Auto-fix paused",
    ];
    for width in [420.0, 640.0, 900.0, 1400.0] {
        let (_temp, mut app) = app_with(&[]);
        app.session_map.snapshot = Some(Arc::new(crowded()));
        app.session_map.read_at = Some(Instant::now() + Duration::from_secs(3600));
        let harness = harness_with(app, false, vec2(width, 900.0), 0.25);
        let at = |label: &str| place(&harness, label);
        let window = Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 900.0));
        for (n, label) in toolbar.iter().enumerate() {
            assert!(window.contains_rect(at(label)), "{width}: {label}");
            for other in &toolbar[..n] {
                let is_over = at(other).shrink(1.0).intersects(at(label));
                assert!(!is_over, "{width}: {label} is over {other}");
            }
        }
        let rows = at("Idle 0").center().y - at("Working 0").center().y;
        assert!(width < 640.0 || rows < 50.0, "{width}: more than two rows");
        // As small as the map is drawn.
        let zoom = at(cards[0]).width() / SESSION_CARD.x;
        let texts = texts(&harness);
        for (n, button) in MAP_BUTTONS.iter().enumerate() {
            let rect = at(button);
            assert!(window.contains_rect(rect), "{width}: {button}");
            for other in &MAP_BUTTONS[..n] {
                assert!(!at(other).intersects(rect), "{width}: {button} on {other}");
            }
            let (_, subject) = button.split_once(' ').expect("two words");
            let subject = subject.trim_start_matches("session ");
            for card in cards.iter().filter(|card| !card.starts_with(subject)) {
                assert!(!at(card).intersects(rect), "{width}: {button} on {card}");
            }
            let own = |text: &str| button.starts_with(text) || !text.is_ascii();
            for (text, place) in texts.iter().filter(|(text, _)| !own(text)) {
                let is_over = place.shrink(zoom).intersects(rect);
                assert!(!is_over, "{width}: {button} is over {text:?}");
            }
        }
        for agent in ["reviewer", "link checker"] {
            let card = cards.iter().find(|card| card.starts_with(agent));
            let card = at(card.expect("a card"));
            let button = at(&format!("Answer {agent}"));
            let room = ANSWER_ROOM.mul_add(zoom, card.right());
            assert!(button.left() >= card.right() && button.right() <= room);
        }
    }
}

/// Every text of the last frame and its place.
fn texts(harness: &Harness<'_, App>) -> Vec<(String, Rect)> {
    let texts = painted(harness)
        .into_iter()
        .filter_map(|shape| match shape {
            egui::Shape::Text(text) => {
                let rect = text.visual_bounding_rect();
                Some((text.galley.text().to_owned(), rect))
            }
            _ => None,
        });
    texts.collect()
}

/// The whole map is fitted by its boxes, so a button outside of one could be cut off.
#[test]
fn the_button_of_an_agent_is_in_its_box() {
    let mut asking = session("asking", Work::Working);
    asking.agents = vec![agent("reviewer", Some("r"), Work::NeedsAnswer)];
    let layout = lay_out(&map(vec![asking], Vec::new()), 1);
    let (_, card) = layout.cards.last().expect("the agent's card");
    let button = Rect::from_min_max(card.right_top(), card.right_bottom() + ROOM_BESIDE);
    assert!(layout.lanes[0].rect.contains_rect(button), "{layout:?}");
}

/// An arrow head under a button would not say which way the line goes.
#[test]
fn no_line_runs_under_a_button() {
    let map = crowded();
    let layout = lay_out(&map, 1);
    let card = |id: &CardId| {
        let mut cards = layout.cards.iter();
        cards.find(|(card, _)| card == id).expect("a card").1
    };
    let key = |number| ("github.com".to_string(), "acme/app".to_string(), number);
    let mut buttons = Vec::new();
    for agent in ["reviewer", "link checker"] {
        let card = card(&CardId::Agent(agent.to_string()));
        let button = Rect::from_min_max(card.right_top(), card.right_bottom() + ROOM_BESIDE);
        assert!(layout.lanes[0].rect.contains_rect(button), "in the box");
        for (other, rect) in &layout.cards {
            assert!(!rect.intersects(button.shrink(1.0)), "{agent}: {other:?}");
        }
        buttons.push(button);
    }
    for number in [1, 2] {
        // `Open session` takes the right half and a little more.
        let card = card(&CardId::Request(key(number)));
        let at = pos2(card.left() + 100.0, card.bottom() - 17.0);
        buttons.push(Rect::from_min_max(at, card.max + vec2(0.0, 11.0)));
    }
    for line in &layout.lines {
        for ends in line.points.windows(2) {
            let part = Rect::from_two_pos(ends[0], ends[1]);
            for button in &buttons {
                assert!(!part.intersects(*button), "{line:?} under {button:?}");
            }
        }
    }
}

const ROOM_BESIDE: egui::Vec2 = vec2(ANSWER_ROOM, 0.0);
