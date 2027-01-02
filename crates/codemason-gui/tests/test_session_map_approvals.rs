//! Workflow runs that wait for an approval, on the session map: what the card of their
//! session says, and that its button leads to the window that shows the run without
//! deciding anything.

#[path = "support/panel_windows.rs"]
#[allow(dead_code)]
mod rig;
#[path = "support/mod.rs"]
mod support;
#[path = "support_material.rs"]
mod support_material;

use std::time::{Duration, Instant};

use codemason_agent::event::Event as AgentEvent;
use codemason_app_core::app::App;
use codemason_app_core::app::workflow_editor::Answer;
use codemason_app_core::session_map::{MapApproval, MapSession, Work};
use codemason_app_core::workflow_pane::WorkflowSide;
use codemason_gui::dock::PaneId;
use codemason_gui::material::map_card::{MapCard, MapTone, map_card};
use codemason_gui::panel_windows::{WindowKey, viewport_id};
use codemason_gui::panels::session_map::layout::SESSION_CARD;
use codemason_gui::panels::session_map::words::{session_state, short_state};
use codemason_gui::panels::workflow::APPROVE;
use codemason_gui::panels::workflow_editor::dry_run::DRY_RUN_TITLE;
use craft_ui::docking::PanelState;
use egui::accesskit::Role;
use egui::{Key, Modifiers, ViewportId};
use egui_kittest::kittest::Queryable;
use rig::{Rig, open_sessions, press, rig, select, selected, view};

use crate::test_session_map_gui::session;

const MAP: PaneId = PaneId::SessionMap;

/// The sessions `a`, `b` and `c`, the last one selected, and the map in a window of its
/// own. The name of each on its card is `First`, `Second` and `Third`.
fn rig_with_map() -> (Rig, [String; 3]) {
    let mut rig = rig();
    let ids = open_sessions(&mut rig, ["a", "b", "c"]);
    for (id, title) in ids.iter().zip(["First", "Second", "Third"]) {
        rig.act(|app| app.storage.update_session(id, title).expect("title"));
    }
    rig.app_mut()
        .advance_permission_clock_for_tests(Duration::ZERO);
    rig.run("view.session_map");
    rig.tear_off(MAP);
    (rig, ids)
}

/// Runs, in the main tab and for the selected session, a workflow that waits for an
/// approval. Returns the id of the run.
fn wait_in_main(rig: &mut Rig, name: &str) -> String {
    let flow = serde_json::json!({
        "version": 1,
        "name": name,
        "steps": { "accept": { "type": "approval", "message": "Fine?" } },
    });
    let file = format!(".codemason/workflows/{name}.json");
    std::fs::write(rig.dir.path().join(file), flow.to_string()).expect("write");
    rig.open_workflow(name);
    rig.act(App::run_edited_workflow);
    rig.step_until("it asks", |app| app.workflow_question().is_some());
    rig.act(|app| app.answer_workflow_question(Answer::Start));
    rig.step_until("the run waits", |app| {
        let run = app.workflow_pane.run.as_ref();
        run.is_some_and(|run| !run.report.waiting.is_empty())
    });
    let run = rig.app().workflow_pane.selected_run.clone();
    run.expect("it is shown")
}

/// Has the map read everything now, and forgets what the windows were asked for.
fn read(rig: &mut Rig) {
    rig.act(|app| app.read_session_map(Instant::now()));
    rig.harness.ctx.request_repaint_of(viewport_id(MAP));
    rig.steps(4);
    for id in rig.windows.open().into_iter().chain([ViewportId::ROOT]) {
        rig.windows.commands(id);
    }
}

fn has(rig: &Rig, label: &str) -> bool {
    rig.windows.has_label(viewport_id(MAP), label)
}

/// Whether the run `id` still waits for its approval.
fn waits(rig: &Rig, id: &str) -> bool {
    let runs = rig.app().storage.waiting_workflow_runs().expect("read");
    runs.iter().any(|run| run.id == id)
}

/// How often each window was asked to come to the front: the main one, and `windows`.
fn raised<const N: usize>(rig: &Rig, windows: [&WindowKey; N]) -> (usize, [usize; N]) {
    let main = rig.times_raised(ViewportId::ROOT);
    (main, windows.map(|it| rig.times_raised(viewport_id(it))))
}

#[test]
fn a_run_in_a_window_is_shown_there() {
    let (mut rig, [a, _, c]) = rig_with_map();
    select(&mut rig, &a);
    let run = wait_in_main(&mut rig, "flow");
    let window = rig.tear_off_workflow();
    select(&mut rig, &c);
    for side in [WorkflowSide::Run, WorkflowSide::Edit] {
        rig.in_workflow(&window, |app| app.workflow_side = side);
        read(&mut rig);
        assert!(has(&rig, "First, needs you: approval"));
        rig.click_in(MAP, "Open workflow First");
        rig.steps(3);
        assert_eq!(raised(&rig, [&window]), (0, [1]), "{side:?}");
        let shown = rig.in_workflow(&window, |app| {
            (app.workflow_side, app.workflow_pane.selected_run.clone())
        });
        assert_eq!(shown, (WorkflowSide::Run, Some(run.clone())));
        assert_eq!(selected(&rig), Some(c.clone()), "the main one stays");
        assert!(waits(&rig, &run), "nothing is approved");
    }
}

#[test]
fn a_run_without_a_window_is_shown_in_the_main_one() {
    let (mut rig, [a, _, c]) = rig_with_map();
    select(&mut rig, &a);
    let run = wait_in_main(&mut rig, "flow");
    select(&mut rig, &c);
    rig.steps(3);
    assert_eq!(rig.state_of(PaneId::Messages), PanelState::Front);
    read(&mut rig);
    rig.click_in(MAP, "Open workflow First");
    assert_eq!(raised(&rig, []).0, 1);
    assert_eq!(selected(&rig), Some(a), "where the run asks");
    assert_eq!(rig.state_of(PaneId::Workflow), PanelState::Front);
    rig.step_until("the run is read", |app| {
        let shown = app.workflow_pane.run.as_ref();
        shown.is_some_and(|it| it.report.run.id == run && it.own_folder)
    });
    let approve = |rig: &Rig| {
        let button = rig.harness.query_by_role_and_label(Role::Button, APPROVE);
        button.is_some()
    };
    assert!(approve(&rig), "it can be decided here");

    // The key that pressed the button of the map can be held down.
    for repeat in [false, true, true] {
        let egui::Event::Key {
            key,
            physical_key,
            pressed,
            modifiers,
            ..
        } = press(Modifiers::NONE, Key::Enter)
        else {
            panic!("a key");
        };
        rig.harness.event(egui::Event::Key {
            key,
            physical_key,
            pressed,
            repeat,
            modifiers,
        });
        rig.steps(2);
    }
    assert!(waits(&rig, &run), "nothing is approved");
}

/// The run comes in place of a dry run that is open there, which is kept.
#[test]
fn a_run_is_shown_in_place_of_a_dry_run() {
    for has_window in [false, true] {
        let (mut rig, [a, ..]) = rig_with_map();
        select(&mut rig, &a);
        let run = wait_in_main(&mut rig, "flow");
        rig.act(|app| {
            app.workflow_side = WorkflowSide::Edit;
            app.start_workflow_dry_run();
        });
        let window = has_window.then(|| rig.tear_off_workflow());
        rig.steps(3);
        let id = window.as_ref().map_or(ViewportId::ROOT, viewport_id);
        let sees = |rig: &Rig, label: &str| match &window {
            Some(_) => rig.windows.has_label(id, label),
            None => rig.harness.query_by_label(label).is_some(),
        };
        assert!(sees(&rig, DRY_RUN_TITLE), "{has_window}");
        assert!(!sees(&rig, APPROVE), "{has_window}");

        read(&mut rig);
        rig.click_in(MAP, "Open workflow First");
        rig.steps(3);
        assert_eq!(rig.times_raised(id), 1, "{has_window}");
        assert!(sees(&rig, APPROVE), "{has_window}");
        assert!(!sees(&rig, DRY_RUN_TITLE), "{has_window}");
        let check = |app: &mut App| {
            assert_eq!(app.workflow_side, WorkflowSide::Run);
            assert_eq!(app.workflow_pane.selected_run.as_ref(), Some(&run));
            let document = app.workflow_editor.document.as_ref().expect("open");
            assert!(document.dry_run().is_some(), "it is kept for later");
        };
        match &window {
            Some(window) => rig.in_workflow(window, check),
            None => rig.act(check),
        }
        assert!(waits(&rig, &run), "nothing is approved");
    }
}

/// A session with a window is shown nowhere else, so the main one keeps its session.
#[test]
fn the_window_of_a_session_keeps_it() {
    let (mut rig, [a, _, c]) = rig_with_map();
    select(&mut rig, &a);
    let run = wait_in_main(&mut rig, "flow");
    select(&mut rig, &c);
    let window = rig.tear_off_session(&a);
    read(&mut rig);
    rig.click_in(MAP, "Open workflow First");
    assert_eq!(raised(&rig, [&window]), (1, [0]));
    assert_eq!(selected(&rig), Some(c));
    assert_eq!(rig.state_of(PaneId::Workflow), PanelState::Front);
    assert_eq!(rig.app().workflow_pane.selected_run, Some(run));
}

#[test]
fn next_goes_to_a_run_and_a_decision_takes_it_away() {
    let (mut rig, [a, b, c]) = rig_with_map();
    select(&mut rig, &a);
    let run = wait_in_main(&mut rig, "flow");
    let window = rig.tear_off_workflow();
    select(&mut rig, &c);
    rig.act(|app| {
        let at = app.background.position(&b).expect("open");
        let view = app.background.view_mut_for_test(at);
        view.agent_halted = true;
        view.plan_approval_pending = Some(codemason_app_core::app::PlanApprovalState {
            plan_text: "the plan".to_string(),
            anchor: None,
        });
    });
    rig.steps(3);
    read(&mut rig);
    assert!(has(&rig, "Needs you 2"));
    rig.click_in(MAP, "Go to next waiting (2)");
    rig.steps(3);
    assert_eq!(raised(&rig, [&window]), (0, [1]), "the longest wait");
    rig.click_in(MAP, "Go to next waiting (2)");
    assert_eq!(raised(&rig, [&window]), (1, [0]));
    assert_eq!(selected(&rig), Some(b));

    rig.click_button_in(&window, APPROVE);
    rig.step_until("it is decided", |app| {
        let waiting = app.storage.waiting_workflow_runs();
        waiting.expect("read").is_empty()
    });
    assert!(!waits(&rig, &run));
    read(&mut rig);
    assert!(has(&rig, "Go to next waiting (1)"));
    assert!(!has(&rig, "Open workflow First"));
}

#[test]
fn an_open_dialog_is_shown_instead_of_a_run() {
    for has_window in [false, true] {
        let (mut rig, [a, _, c]) = rig_with_map();
        select(&mut rig, &a);
        wait_in_main(&mut rig, "flow");
        let window = has_window.then(|| rig.tear_off_workflow());
        select(&mut rig, &c);
        rig.act(|app| app.quit_confirm_open = true);
        rig.steps(3);
        read(&mut rig);
        rig.act(App::reveal_next_waiting);
        rig.harness.ctx.request_repaint_of(viewport_id(MAP));
        rig.steps(4);
        assert_eq!(rig.times_raised(ViewportId::ROOT), 1, "{has_window}");
        if let Some(window) = &window {
            assert_eq!(rig.times_raised(viewport_id(window)), 0);
        }
        assert_eq!(selected(&rig), Some(c), "{has_window}");
        assert_ne!(rig.state_of(PaneId::Workflow), PanelState::Front);
        assert!(rig.app().quit_confirm_open, "and it is still asked");
    }
}

/// The request of a command is answered in the session, not in the workflow.
#[test]
fn the_request_of_a_command_leads_to_its_session() {
    for has_window in [false, true] {
        let (mut rig, [a, _, c]) = rig_with_map();
        select(&mut rig, &a);
        rig.open_flow();
        let workflow = rig.tear_off_workflow();
        select(&mut rig, &c);
        let home = has_window.then(|| rig.tear_off_session(&a));
        let update = |step: Option<&str>| AgentEvent::WorkflowRunUpdated {
            session_id: a.clone(),
            run_id: "run".to_string(),
            run_session_id: "run-session".to_string(),
            workflow: "flow".to_string(),
            step_id: step.map(ToString::to_string),
            step_session_id: step.map(|step| format!("{step}-session")),
            item: None,
            status: "running".to_string(),
            message: None,
        };
        for event in [
            update(None),
            update(Some("test")),
            AgentEvent::PermissionRequested {
                session_id: "test-session".to_string(),
                request_id: "ask".to_string(),
                permission: "bash".to_string(),
                description: "Bash: echo hi".to_string(),
                options: vec![],
                tool_call: None,
                timeout_secs: None,
            },
        ] {
            rig.agent.send(event).expect("the window listens");
        }
        rig.step_until("the command asks", |app| app.session_map.needs_you() == 1);
        read(&mut rig);
        rig.click_in(MAP, "Answer First");
        let main = usize::from(!has_window);
        assert_eq!(raised(&rig, [&workflow]), (main, [0]), "{has_window}");
        if let Some(home) = &home {
            assert_eq!(rig.times_raised(viewport_id(home)), 1);
            assert_eq!(selected(&rig), Some(c));
        } else {
            assert_eq!(selected(&rig), Some(a.clone()));
        }
        assert_eq!(view(&rig, &a, |view| view.permission_queue.len()), 1);
    }
}

/// The state is in words, with how long the person is waited for.
#[test]
fn a_card_says_that_a_run_waits() {
    let start = Instant::now();
    let now = start + Duration::from_secs(3600);
    let ago = |minutes: u64| start + Duration::from_secs(3600 - minutes * 60);
    let card = |work, since: Option<u64>, runs: &[u64]| MapSession {
        since: since.map(ago),
        approvals: (runs.iter())
            .map(|minutes| MapApproval {
                run_id: format!("run-{minutes}"),
                since: ago(*minutes),
                kind: codemason_types::WaitKind::Approval,
            })
            .collect(),
        ..session("a", work)
    };
    use Work::{Idle, NeedsAnswer, NeedsApproval, Working};
    for (card, words) in [
        (
            card(NeedsApproval, Some(3), &[3]),
            "needs you: approval, 3 min",
        ),
        (
            card(NeedsApproval, Some(9), &[9, 3]),
            "needs you: 2 approvals, 9 min",
        ),
        (
            card(NeedsAnswer, Some(2), &[5]),
            "needs you: question, approval, 5 min",
        ),
        (
            card(NeedsAnswer, Some(7), &[5]),
            "needs you: question, approval, 7 min",
        ),
        (
            card(Working, Some(40), &[5]),
            "working, needs you: approval, 5 min",
        ),
    ] {
        let state = session_state(&card, now);
        assert_eq!(state.words, words);
        assert_eq!(state.tone, MapTone::Waiting, "{words}");
    }
    let state = session_state(&card(Idle, None, &[]), now);
    assert_eq!((&*state.words, state.tone), ("idle", MapTone::Resting));
}

/// Every state that waits for the person can be read to its end on a card. What has no
/// room is said in fewer words, not cut off.
#[test]
fn a_card_has_room_for_all_that_a_session_waits_for() {
    use Work::{LoopEnded, NeedsAnswer, NeedsApproval, NeedsPermission, NeedsPlan, Paused};
    use Work::{SpecEnded, Working};
    let since = Instant::now();
    let now = since + Duration::from_mins(59);
    let mut cards = Vec::new();
    for work in [
        NeedsPermission,
        NeedsAnswer,
        NeedsPlan,
        NeedsApproval,
        LoopEnded,
        SpecEnded,
        Working,
        Paused,
    ] {
        for turn_failed in [false, true] {
            // A session that works has no failed turn, and one whose run has ended says
            // that only when no approval waits.
            let is_busy = matches!(work, Working | Paused);
            let most = if matches!(work, LoopEnded | SpecEnded) {
                0
            } else {
                2
            };
            let least = usize::from(is_busy || work == NeedsApproval);
            for runs in (least..=most).filter(|_| !(is_busy && turn_failed)) {
                let approval = |run: usize| MapApproval {
                    run_id: format!("run-{run}"),
                    since,
                    kind: codemason_types::WaitKind::Approval,
                };
                cards.push(MapSession {
                    turn_failed,
                    since: Some(since),
                    approvals: (0..runs).map(approval).collect(),
                    ..session("a", work)
                });
            }
        }
    }
    for card in cards {
        let case = format!("{card:?}");
        let state = session_state(&card, now);
        assert_eq!(state.tone, MapTone::Waiting, "{case}");
        assert_eq!(state.words.contains("failed"), card.turn_failed, "{case}");
        assert!(state.words.ends_with(", 59 min"), "{case}: {}", state.words);
        let short = short_state(&card);
        let (words, fewer) = (state.words.clone(), short.clone());
        let harness = support_material::builder().build_ui(move |ui| {
            let palette = support_material::palette();
            let card = MapCard {
                title: "a",
                detail: "",
                state: &words,
                short_state: fewer.as_deref(),
                icon: state.icon,
                tone: state.tone,
                is_small: false,
                is_round: false,
                is_pressable: true,
                action: None,
                other_action: None,
            };
            let place = egui::Rect::from_min_size(egui::pos2(40.0, 30.0), SESSION_CARD);
            map_card(ui, &palette, place, &card, 0.0);
        });
        let shapes = harness.output().shapes.iter();
        let lines: Vec<String> = shapes
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => {
                    Some(text.galley.rows.iter().map(|row| row.text()).collect())
                }
                _ => None,
            })
            .collect();
        let is_whole = |line: &String| *line == state.words || Some(line) == short.as_ref();
        assert!(lines.iter().any(is_whole), "{case}: {lines:?}");
        if let Some(short) = short {
            assert_eq!(
                short.contains("failed"),
                card.turn_failed,
                "{case}: {short}"
            );
            let says_approval = short.contains("approval");
            assert_eq!(says_approval, !card.approvals.is_empty(), "{case}: {short}");
        }
    }
}

#[test]
fn a_form_is_called_an_answer_on_the_map() {
    use codemason_types::WaitKind::{Answer, Approval};
    let now = Instant::now();
    for (kinds, words, short) in [
        (&[Answer][..], "needs you: answer", "needs: answer"),
        (
            &[Answer, Approval, Answer],
            "needs you: approval, 2 answers",
            "needs: approval, 2 answers",
        ),
    ] {
        let approvals = kinds.iter().enumerate().map(|(run, kind)| MapApproval {
            run_id: format!("run-{run}"),
            since: now,
            kind: *kind,
        });
        let card = MapSession {
            since: Some(now),
            approvals: approvals.collect(),
            ..session("a", Work::NeedsApproval)
        };
        let state = session_state(&card, now);
        assert_eq!(state.words, words);
        assert_eq!(state.tone, MapTone::Waiting);
        assert_eq!(short_state(&card).as_deref(), Some(short));
    }
}
