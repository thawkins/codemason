//! The cards of loops that can be resumed: what they say, their buttons, and what
//! `Resume` does in the window that shows the session.

#[path = "support/panel_windows.rs"]
#[allow(dead_code)]
mod rig;
#[path = "support/mod.rs"]
mod support;

use std::sync::Arc;
use std::time::Instant;

use codemason_agent::session::loop_state::LoopSpec;
use codemason_app_core::app::{App, ConfiguredProvider, ProviderSource};
use codemason_app_core::session_map::{LoopEnd, MapLoop, Work};
use codemason_app_core::status_text;
use codemason_gui::dock::PaneId;
use codemason_gui::panel_windows::viewport_id;
use codemason_gui::panels::session_map::layout::lay_out;
use codemason_storage::{LoopRunState, RunOwner, SavedLoop};
use egui::{Key, Modifiers, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use rig::{Rig, open_sessions, rig, selected, view};

use crate::test_session_map_gui::{app_with, harness_with, has, map, names, says, session};

const MAP: PaneId = PaneId::SessionMap;
const RESUME: &str = "Resume Loop paused: all tests pass";

fn spec() -> LoopSpec {
    let mut spec = LoopSpec::new("coder", "all tests pass");
    spec.max_steps = Some(512);
    spec
}

fn a_loop(paused: Option<&str>, status: Option<&str>) -> MapLoop {
    MapLoop {
        spec: Arc::new(spec()),
        steps: 41,
        tokens: Some(182_000),
        end: status.map(|status| LoopEnd {
            status: status.to_string(),
            verification: None,
            reason: None,
        }),
        paused: paused.map(str::to_string),
        last_check: Some("3 tests still fail".to_string()),
    }
}

/// The map alone, with one session that has `run`.
fn harness_of(work: Work, run: MapLoop) -> (tempfile::TempDir, Harness<'static, App>) {
    let (temp, mut app) = app_with(&[]);
    let mut session = session("s", work);
    session.loop_run = Some(run);
    app.session_map.snapshot = Some(Arc::new(map(vec![session], Vec::new())));
    let later = Instant::now() + std::time::Duration::from_secs(3600);
    app.session_map.read_at = Some(later);
    (temp, harness_with(app, false, vec2(1400.0, 1000.0), 0.25))
}

#[tokio::test]
async fn test_paused_loop_card() {
    let run = a_loop(Some("codemason was closed"), None);
    let (_temp, mut harness) = harness_of(Work::LoopPaused, run);
    let card = "Loop paused: all tests pass, codemason was closed, \
                step 41 of 512 - 182k tokens";
    for label in [
        card,
        "s, needs you: loop paused",
        "Open session Loop paused: all tests pass",
        RESUME,
    ] {
        assert!(has(&harness, label), "{label}: {:#?}", names(&harness));
    }
    assert!(!says(&harness, "Acknowledged"));

    let at = harness.get_by_label(card).rect().center();
    harness.event(egui::Event::PointerMoved(at));
    harness.run_steps(8);
    assert!(says(&harness, "3 tests still fail"), "in its tooltip");

    let open = "Open session Loop paused: all tests pass";
    harness.get_by_label(open).click();
    harness.run_steps(4);
    let app = harness.state_mut();
    assert_eq!(app.take_reveal_request().as_deref(), Some("s"));
    assert_eq!(app.take_loop_resume_request(), None, "it only opens it");
}

/// The person can write in the session of a paused loop, and then no loop runs there.
#[tokio::test]
async fn test_a_turn_beside_a_paused_loop_is_no_loop() {
    for (paused, state) in [
        (None, "working in a loop"),
        (Some("paused by you"), "working"),
    ] {
        let (_temp, harness) = harness_of(Work::Working, a_loop(paused, None));
        let label = format!("s, {state}");
        assert!(has(&harness, &label), "{label}: {:#?}", names(&harness));

        let mut session = session("s", Work::Working);
        session.loop_run = Some(a_loop(paused, None));
        let layout = lay_out(&map(vec![session], Vec::new()), 1);
        let is_live = layout.lines.iter().any(|line| line.is_live);
        assert_eq!(is_live, paused.is_none(), "{state}");
    }
}

/// Nothing says what such a loop is for, so it cannot go on.
#[tokio::test]
async fn test_paused_loop_without_a_goal_has_no_resume() {
    let mut run = a_loop(Some("it could not be read"), None);
    run.spec = Arc::new(LoopSpec::new("coder", ""));
    let (_temp, harness) = harness_of(Work::LoopPaused, run);
    assert!(says(&harness, "Open session"), "{:#?}", names(&harness));
    assert!(!says(&harness, "Resume"), "{:#?}", names(&harness));
}

#[tokio::test]
async fn test_ended_loop_buttons() {
    for (status, title, can_resume) in [
        ("interrupted", "Loop stopped", true),
        ("error", "Loop failed", true),
        ("budget_exhausted", "Loop finished: budget used up", true),
        ("completed", "Loop finished: goal reached", false),
    ] {
        let run = a_loop(None, Some(status));
        let (_temp, mut harness) = harness_of(Work::LoopEnded, run);
        assert!(has(&harness, &format!("Acknowledged {title}")), "{status}");
        let resume = format!("Resume {title}");
        assert_eq!(has(&harness, &resume), can_resume, "{status}");
        if can_resume {
            harness.get_by_label(&resume).click();
            harness.run_steps(4);
            let asked = harness.state_mut().take_loop_resume_request();
            assert_eq!(asked.as_deref(), Some("s"), "{status}");
        }
    }
}

#[tokio::test]
async fn test_resume_by_keyboard() {
    let run = a_loop(Some("paused by you"), None);
    let (_temp, mut harness) = harness_of(Work::LoopPaused, run);
    let mut reached = Vec::new();
    for _ in 0..40 {
        harness.key_press_modifiers(Modifiers::NONE, Key::Tab);
        harness.run_steps(3);
        let focused = egui_kittest::kittest::By::new().predicate(|n| n.is_focused());
        let node = harness.query_all(focused).last();
        let name = node.and_then(|n| n.accesskit_node().label());
        reached.extend(name.clone());
        if name.as_deref() == Some(RESUME) {
            break;
        }
    }
    let open = "Open session Loop paused: all tests pass".to_string();
    assert!(reached.contains(&open), "{reached:#?}");
    assert_eq!(reached.last().map(String::as_str), Some(RESUME));
    harness.key_press_modifiers(Modifiers::NONE, Key::Enter);
    harness.run_steps(3);
    let asked = harness.state_mut().take_loop_resume_request();
    assert_eq!(asked.as_deref(), Some("s"));
}

/// Stores a paused loop for session `id`.
fn store_paused(app: &App, id: &str) {
    let run = SavedLoop {
        session_id: id.to_string(),
        spec: serde_json::to_string(&spec()).expect("JSON"),
        state: LoopRunState::Running,
        steps: 41,
        tokens: 182_000,
        goal_checks: 0,
        pause_reason: None,
        last_check: None,
        started_at: 1,
        changed_at: 1,
    };
    let owner = RunOwner {
        token: "gone",
        now_ms: 1,
        stale_before_ms: 0,
    };
    assert!(app.storage.begin_loop(&run, owner).expect("stored"));
    let paused = app.storage.pause_loop(id, "gone", "codemason was closed");
    assert!(paused.expect("paused"));
}

/// The map in a window of its own, beside a session with a window, one that is open
/// without one, one that is selected and one that is closed; each has a paused loop.
fn rig_with_loops() -> (Rig, [String; 4]) {
    let mut rig = rig();
    let [windowed, open, chosen] = open_sessions(&mut rig, ["a", "b", "c"]);
    rig.tear_off_session(&windowed);
    let closed = "closed-session".to_string();
    rig.act(|app| {
        let folder = app.cwd.clone();
        app.storage
            .create_session(&closed, &folder)
            .expect("a session");
        app.configured_provider = Some(ConfiguredProvider {
            id: "none".to_string(),
            name: "None".to_string(),
            source: ProviderSource::AutoDiscovered,
        });
    });
    let ids = [windowed, open, chosen, closed];
    for id in &ids {
        rig.act(|app| store_paused(app, id));
    }
    rig.tear_off(MAP);
    read(&mut rig);
    (rig, ids)
}

/// Has the map read the sessions now.
fn read(rig: &mut Rig) {
    rig.app_mut().sidebar.dirty = true;
    rig.act(|app| app.read_session_map(Instant::now()));
    rig.harness.ctx.request_repaint_of(viewport_id(MAP));
    rig.steps(4);
}

/// Leaves only the loop of session `id` on the map.
fn keep_only(rig: &mut Rig, id: &str) {
    rig.act(|app| {
        let conn = app.storage.conn_lock_for_test().expect("connection");
        let others = "DELETE FROM session_loops WHERE session_id <> ?1";
        conn.execute(others, [id]).expect("deleted");
    });
    read(rig);
}

/// The model of every session: no request can leave the test.
fn use_no_model(rig: &mut Rig, ids: &[String]) {
    rig.act(|app| {
        for id in ids {
            let model = Some("none/none".to_string());
            if app.session.session_id.as_deref() == Some(id) {
                app.session.selected_model = model;
            } else if let Some(at) = app.background.position(id) {
                app.background.view_mut_for_test(at).selected_model = model;
            }
        }
    });
}

fn resumed(rig: &Rig, id: &str) -> usize {
    view(rig, id, |view| {
        let messages = view.messages.iter();
        let shown = "[loop resumed] all tests pass";
        messages.filter(|m| m.text_content() == shown).count()
    })
}

#[test]
fn test_resume_from_the_map() {
    for at in 0..4 {
        let (mut rig, ids) = rig_with_loops();
        use_no_model(&mut rig, &ids);
        let (id, chosen) = (&ids[at], &ids[2]);
        keep_only(&mut rig, id);
        rig.click_in(MAP, RESUME);
        assert_eq!(resumed(&rig, id), 1, "session {at}: {}", rig.app().status);
        let is_windowed = at == 0;
        let in_main = if is_windowed { chosen } else { id };
        assert_eq!(selected(&rig).as_ref(), Some(in_main), "session {at}");
    }
}

#[test]
fn test_resume_pressed_twice_starts_one_turn() {
    let (mut rig, ids) = rig_with_loops();
    use_no_model(&mut rig, &ids);
    let id = &ids[1];
    // Both are asked for before the first turn can say anything.
    rig.act(|app| {
        app.switch_to_session(id).expect("open");
        app.resume_shown_loop(id);
        app.resume_shown_loop(id);
    });
    assert_eq!(resumed(&rig, id), 1);
}

#[test]
fn test_resume_without_a_provider() {
    let (mut rig, ids) = rig_with_loops();
    use_no_model(&mut rig, &ids);
    let id = &ids[2];
    keep_only(&mut rig, id);
    rig.act(|app| app.configured_provider = None);
    rig.click_in(MAP, RESUME);
    assert_eq!(rig.app().status, status_text::LOOP_NEEDS_PROVIDER);
    assert_eq!(resumed(&rig, id), 0);
    read(&mut rig);
    assert!(rig.windows.has_label(viewport_id(MAP), RESUME), "it stays");
}

/// The dialog comes first, and the loop stays paused.
#[test]
fn test_resume_waits_for_an_open_dialog() {
    let (mut rig, ids) = rig_with_loops();
    use_no_model(&mut rig, &ids);
    rig.act(|app| {
        app.quit_confirm_open = true;
        app.request_loop_resume(&ids[2]);
    });
    rig.steps(4);
    assert_eq!(resumed(&rig, &ids[2]), 0);
    let loops = rig.app().storage.saved_loops().expect("loops");
    let paused = loops.iter().filter(|l| l.state == LoopRunState::Paused);
    assert_eq!(paused.count(), 4);
}
