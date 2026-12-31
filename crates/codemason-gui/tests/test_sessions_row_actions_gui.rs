//! The row controls of the Sessions pane (`codemason_gui::panels::sessions`):
//! every agent row - principal session, sub-agent, leader, teammate - and
//! every shell task row draws a run/pause toggle and a trash can at its
//! right edge; the toggle shows Pause while the agent runs and Run
//! otherwise, is disabled where neither applies, and a click on either
//! opens the yes/no confirmation instead of acting.
//!
//! The team is written under the git-ignored `target/temp/` tree only.

// Layout values are compared exactly on purpose: the drawing is
// deterministic, and a tolerance would hide an off-by-a-fraction drift.
#![allow(clippy::float_cmp)]

#[path = "support/mod.rs"]
mod support;

use std::path::PathBuf;

use codemason_agent::task::{ReportStatus, TaskEntry, TaskStatus};
use codemason_agent::team::{MemberStatus, TeamMember, TeamStore};
use codemason_app_core::agent_rows::{AgentVerb, Toggle};
use codemason_app_core::app::{BgTaskView, RowAction};
use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::theme_tokens::contrast_ratio;
use codemason_config::permission::PermissionRequest;
use codemason_gui::Shell;
use codemason_gui::keys::default_keymap;
use codemason_gui::material::icon_button::PaintedIcon;
use codemason_gui::palette::{palette_for, rgb, to_rgb};
use codemason_gui::panels::sessions::{AWAITING_LABEL, toggle_icon};
use codemason_storage::SessionKind;
use craft_keymap::Platform;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// A running window and its runtime.
struct Rig {
    _runtime: tokio::runtime::Runtime,
    /// The agent-event queue the window drains each frame, so a test can send
    /// an event exactly as the event bridge does.
    events: tokio::sync::mpsc::UnboundedSender<codemason_agent::event::Event>,
    harness: Harness<'static, Shell>,
}

/// A running task of `agent` in `child` under `parent`.
fn task(parent: &str, child: &str, agent: &str) -> TaskEntry {
    TaskEntry {
        id: format!("task-{child}"),
        parent_session_id: parent.to_string(),
        child_session_id: child.to_string(),
        agent_name: agent.to_string(),
        task_prompt: "scan the docs".to_string(),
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
    }
}

/// A window whose idle open session has a running `explore` sub-agent, a
/// running shell task and a running leader of team `alpha` with an idle
/// teammate `rev-1`: five rows with controls.
fn rig(test: &str) -> Rig {
    rig_with(test, |_, _| {})
}

/// [`rig`] at `size`, with the open session titled `title` (so a narrow
/// sidebar can be driven with a row wider than its column).
fn rig_sized(test: &str, size: egui::Vec2, title: &str) -> Rig {
    let mut rig = rig_at(test, size, |_, _| {});
    let id = rig
        .harness
        .state()
        .app()
        .session
        .session_id
        .clone()
        .expect("the open session");
    rig.harness
        .state()
        .app()
        .storage
        .update_session(&id, title)
        .expect("title");
    rig.harness.state_mut().app_mut().sidebar.dirty = true;
    rig.harness.run();
    rig
}

/// [`rig`], with `extra` given the app and the primary session id before
/// the window opens.
fn rig_with(test: &str, extra: impl FnOnce(&mut codemason_app_core::app::App, &str)) -> Rig {
    rig_at(test, egui::vec2(1400.0, 900.0), extra)
}

/// [`rig_with`] at window `size`.
fn rig_at(
    test: &str,
    size: egui::Vec2,
    extra: impl FnOnce(&mut codemason_app_core::app::App, &str),
) -> Rig {
    let ws = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/test_sessions_row_actions_gui")
        .join(test);
    let _ = std::fs::remove_dir_all(&ws); // INTENTIONAL: may not exist yet
    std::fs::create_dir_all(ws.join(".codemason")).expect("workspace");
    let ws = ws.canonicalize().expect("canonical workspace");
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    app.cwd_path = ws.clone();
    app.cwd = ws.display().to_string();
    app.sidebar.visible = true;
    let sessions = &app.session_processor.session_manager;
    let primary = sessions.create_session(ws.clone()).expect("primary").id;
    let sub = sessions
        .create_child_session(ws.clone(), &primary, SessionKind::Subagent)
        .expect("sub-agent")
        .id;
    let leader = sessions
        .create_child_session(ws.clone(), &primary, SessionKind::Subagent)
        .expect("leader")
        .id;
    let mate = sessions
        .create_child_session(ws.clone(), &leader, SessionKind::Teammate)
        .expect("teammate")
        .id;
    let mut store = TeamStore::create("alpha", &leader, &ws, true).expect("team");
    let mut member = TeamMember::new("rev-1", "tm-001", "general");
    member.session_id = Some(mate);
    member.status = MemberStatus::Idle;
    store.config.members.push(member);
    store.save().expect("save team");
    app.switch_to_session(&primary).expect("open the primary");
    app.active_tasks.push(task(&primary, &sub, "explore"));
    app.active_tasks
        .push(task(&primary, &leader, "team-leader"));
    app.bg_tasks.push(BgTaskView {
        id: "bg-1".to_string(),
        session_id: primary.clone(),
        command: "cargo build".to_string(),
        status: "running".to_string(),
        created_at: chrono::Utc::now(),
        completed_at: None,
        exit_code: None,
    });
    extra(&mut app, &primary);
    app.sidebar.dirty = true;
    let (events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(64);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let mut harness = Harness::builder()
        .with_size(size)
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    harness.run();
    Rig {
        _runtime: runtime,
        events: events_tx,
        harness,
    }
}

#[test]
fn test_sessions_row_actions_gui_every_row_has_both_controls() {
    let rig = rig("both");
    // Session, sub-agent, leader, teammate: a trash can each; the shell
    // task's reads Kill.
    assert_eq!(rig.harness.query_all_by_label("Delete").count(), 4);
    assert_eq!(rig.harness.query_all_by_label("Kill").count(), 1);
    // Running sub-agent, leader and teammate pause; the idle session and the
    // shell task cannot be paused or run.
    assert_eq!(rig.harness.query_all_by_label("Pause").count(), 3);
    let disabled: Vec<_> = rig
        .harness
        .query_all_by_label("Run (not available)")
        .collect();
    assert_eq!(disabled.len(), 2);
    assert!(disabled.iter().all(|n| n.accesskit_node().is_disabled()));
}

#[test]
fn test_sessions_row_actions_gui_toggle_glyph_follows_state() {
    let pause = Toggle {
        verb: AgentVerb::Pause,
        enabled: true,
    };
    let run = Toggle {
        verb: AgentVerb::Run,
        enabled: true,
    };
    let off = Toggle {
        verb: AgentVerb::Run,
        enabled: false,
    };
    assert_eq!(toggle_icon(pause), PaintedIcon::Pause);
    assert_eq!(toggle_icon(run), PaintedIcon::Play);
    assert_eq!(toggle_icon(off), PaintedIcon::Play);
}

#[test]
fn test_sessions_row_actions_gui_icon_click_opens_confirmation() {
    let mut rig = rig("click");
    rig.harness.get_by_label("Kill").click();
    rig.harness.run();
    let pending = rig
        .harness
        .state()
        .app()
        .row_action_confirm
        .as_ref()
        .map(|p| p.action.clone());
    assert!(
        matches!(
            pending,
            Some(RowAction::Agent {
                verb: AgentVerb::Delete,
                ..
            })
        ),
        "{pending:?}"
    );
    assert_eq!(
        rig.harness.state().app().bg_tasks.len(),
        1,
        "nothing runs before Yes"
    );
    // The confirmation is drawn, titled with the question.
    assert!(
        rig.harness
            .query_all_by_label_contains("Kill shell: cargo build?")
            .next()
            .is_some()
    );

    rig.harness
        .state_mut()
        .app_mut()
        .row_action_confirm_cancel();
    rig.harness.run();
    rig.harness
        .query_all_by_label("Pause")
        .next()
        .expect("a Pause control")
        .click();
    rig.harness.run();
    assert!(matches!(
        rig.harness
            .state()
            .app()
            .row_action_confirm
            .as_ref()
            .map(|p| &p.action),
        Some(RowAction::Agent {
            verb: AgentVerb::Pause,
            ..
        })
    ));
}

#[test]
fn test_sessions_row_actions_gui_shell_row_is_labelled_shell() {
    let rig = rig("shell");
    assert!(
        rig.harness
            .query_by_label_contains("shell: cargo build")
            .is_some()
    );
}

/// A long, unbroken description: without truncation it is wider than the
/// whole pane.
const LONG: &str = "summarise the entire connector catalogue and every provider \
                     integration in the repository, then write a report";

/// Every agent row's trailing controls stay inside the Sessions pane, even
/// when its description is far wider than the pane.
///
/// egui's atom layout shrinks exactly one atom per row and, left to itself,
/// picks the first text atom - the icon glyph on an agent row. A long task
/// then kept its full width and pushed the run/pause and trash slots past the
/// pane's right edge.
fn long_descriptions(app: &mut codemason_app_core::app::App, _primary: &str) {
    for task in &mut app.active_tasks {
        task.task_prompt = LONG.to_string();
    }
    for bg in &mut app.bg_tasks {
        bg.command = LONG.to_string();
    }
}

#[test]
fn test_sessions_row_actions_gui_long_description_keeps_controls_on_the_row() {
    let rig = rig_with("long_description", long_descriptions);
    let pane = rig
        .harness
        .get_by_role_and_label(Role::List, codemason_gui::panels::sessions::SESSIONS_LABEL)
        .rect();
    let controls: Vec<_> = rig
        .harness
        .query_all_by_label("Pause")
        .chain(rig.harness.query_all_by_label("Delete"))
        .chain(rig.harness.query_all_by_label("Kill"))
        .collect();
    assert!(!controls.is_empty(), "some rows carry controls");
    for node in controls {
        let rect = node.rect();
        assert!(
            rect.right() <= pane.right() + 0.5,
            "{} ends at {} past the pane's {}",
            node.accesskit_node().label().unwrap_or_default(),
            rect.right(),
            pane.right()
        );
        assert!(rect.left() >= pane.left() - 0.5);
    }
}

/// Adds a finished `explore` sub-agent under `primary` to the history.
fn add_finished(app: &mut codemason_app_core::app::App, primary: &str) {
    let ws = app.cwd_path.clone();
    let done = app
        .session_processor
        .session_manager
        .create_child_session(ws, primary, SessionKind::Subagent)
        .expect("finished sub-agent")
        .id;
    let now = chrono::Utc::now();
    app.agents_history
        .push_front(codemason_app_core::app::CompletedTaskRow {
            id: format!("task-{done}"),
            child_session_id: done,
            parent_session_id: primary.to_string(),
            agent_name: "finder".to_string(),
            task_prompt: "find it".to_string(),
            model: None,
            status: TaskStatus::Completed,
            background: false,
            detached: false,
            created_at: now - chrono::Duration::seconds(30),
            completed_at: now,
            report_status: ReportStatus::default(),
            output_file: None,
        });
}

#[test]
fn test_sessions_row_actions_gui_finished_subagent_has_both_controls() {
    let rig = rig_with("finished", add_finished);
    // Session, sub-agent, leader, teammate and the finished sub-agent.
    assert_eq!(rig.harness.query_all_by_label("Delete").count(), 5);
    // Idle session, shell task and finished sub-agent: disabled toggles.
    assert_eq!(
        rig.harness
            .query_all_by_label("Run (not available)")
            .count(),
        3
    );
}

#[test]
fn test_sessions_row_actions_gui_disabled_toggle_click_keeps_the_row() {
    let mut rig = rig_with("disabled_click", add_finished);
    let before = rig.harness.state().app().session.session_id.clone();
    // The finished sub-agent's greyed toggle: the disabled one on its row.
    let row = rig.harness.get_by_label_contains("finder").rect();
    let toggle = rig
        .harness
        .query_all_by_label("Run (not available)")
        .map(|n| n.rect())
        .find(|r| row.y_range().contains(r.center().y))
        .expect("the finished row's toggle");
    rig.harness.hover_at(toggle.center());
    rig.harness.run();
    rig.harness.event(egui::Event::PointerButton {
        pos: toggle.center(),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    rig.harness.run();
    rig.harness.event(egui::Event::PointerButton {
        pos: toggle.center(),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    rig.harness.run();
    assert_eq!(
        rig.harness.state().app().session.session_id,
        before,
        "a click on a disabled icon does not open the row under it"
    );
    assert!(rig.harness.state().app().row_action_confirm.is_none());
}

// -- activity indicator --------------------------------------------------------

#[test]
fn test_sessions_activity_gui_indicator_on_every_row_kind() {
    let rig = rig_with("activity", add_finished);
    // Running sub-agent, running leader and running shell task are active;
    // the idle session, the idle teammate and the finished sub-agent not.
    let active: Vec<_> = rig.harness.query_all_by_label("Active").collect();
    let idle: Vec<_> = rig.harness.query_all_by_label("Idle").collect();
    assert_eq!(active.len(), 3);
    assert_eq!(idle.len(), 3);
    // One fixed slot: every indicator sits at the same x, at the start of its
    // row, left of both the row's text and its run/pause toggle.
    let left = active[0].rect().left();
    for node in active.iter().chain(idle.iter()) {
        assert!((node.rect().left() - left).abs() < 0.5, "fixed slot");
    }
    let toggle = rig
        .harness
        .query_all_by_label("Pause")
        .next()
        .expect("a toggle")
        .rect();
    assert!(active[0].rect().right() <= toggle.left() + 0.5);
    // The sub-agent's row leads with its indicator, before the row's indent
    // and text: it sits in the first quarter of the row, not at its end.
    let row = rig.harness.get_by_label_contains("explore").rect();
    let indicator = active
        .iter()
        .map(|node| node.rect())
        .find(|rect| row.y_range().contains(rect.center().y))
        .expect("the sub-agent row's indicator");
    assert!(
        indicator.left() < row.width().mul_add(0.25, row.left()),
        "the indicator starts the row: {indicator:?} in {row:?}"
    );
    // It is drawn a fifth larger than the row's own icons.
    let ratio = indicator.height() / toggle.height();
    assert!((ratio - 1.2).abs() < 0.05, "20% larger: {ratio}");
}

#[test]
fn test_sessions_activity_gui_angle_turns_only_when_active() {
    use codemason_gui::panels::sessions::activity_angle;
    assert_eq!(activity_angle(0.25, false), activity_angle(0.0, false));
    let quarter = activity_angle(0.25, true) - activity_angle(0.0, true);
    assert!(
        (quarter - std::f32::consts::FRAC_PI_2).abs() < 1e-3,
        "about one turn per second: {quarter}"
    );
}

/// Whether the last frame asked for a repaint from the Sessions pane.
fn sessions_repaint(rig: &Rig) -> bool {
    rig.harness.ctx.repaint_causes().iter().any(|cause| {
        cause
            .file
            .replace('\\', "/")
            .ends_with("panels/sessions.rs")
    })
}

#[test]
fn test_sessions_activity_gui_repaints_only_while_active() {
    let mut rig = rig("repaint_active");
    rig.harness.run();
    assert!(sessions_repaint(&rig), "an active row animates");

    let mut rig = rig_with("repaint_idle", |app, _| {
        app.active_tasks.clear();
        app.bg_tasks.clear();
    });
    rig.harness.run();
    assert!(
        !sessions_repaint(&rig),
        "nothing active: no continuous repaint"
    );
}

/// The drawn slot of the activity indicator on `y`'s line, so a mark can be
/// matched to the row it belongs to.
fn indicator_on(rig: &Rig, y: f32) -> egui::Rect {
    rig.harness
        .query_all_by_label("Idle")
        .chain(rig.harness.query_all_by_label("Active"))
        .map(|node| node.rect())
        .find(|rect| (rect.center().y - y).abs() < 2.0)
        .expect("the row's activity indicator")
}

#[test]
fn test_sessions_awaiting_gui_mark_sits_beside_the_spinner_only_when_waiting() {
    // A permission request pending on the open session makes it wait on the
    // user; the sub-agent, leader, teammate and shell rows do not wait.
    let mut rig = rig_with("awaiting", |app, primary| {
        app.session.permission_queue.push_back(PermissionRequest {
            id: "perm-awaiting".to_string(),
            session_id: primary.to_string(),
            permission: "bash".to_string(),
            patterns: vec!["rm -rf target/temp/x".to_string()],
            metadata: serde_json::Value::Null,
            tool_call_id: None,
        });
    });
    rig.harness.run();
    assert_eq!(
        rig.harness.query_all_by_label(AWAITING_LABEL).count(),
        1,
        "only the session waiting on the user is marked"
    );
    // The mark is beside the spinner: on the same line, just to its right.
    let app = rig.harness.state().app();
    let id = app.session.session_id.clone().expect("the open session");
    let title = codemason_app_core::sessions_sidebar_state::build_rows(app)
        .iter()
        .find_map(|row| match row {
            codemason_app_core::sessions_sidebar_state::SidebarRow::Session {
                id: row_id,
                title,
                ..
            } if *row_id == id => Some(title.clone()),
            _ => None,
        })
        .expect("the session's row");
    let row = rig.harness.get_by_label(title.as_str()).rect();
    let indicator = indicator_on(&rig, row.center().y);
    let mark = rig.harness.get_by_label(AWAITING_LABEL).rect();
    assert!(
        (mark.center().y - indicator.center().y).abs() < 2.0,
        "the mark is on the spinner's line: {mark:?} beside {indicator:?}"
    );
    assert!(
        mark.left() >= indicator.right() - 1.0 && mark.left() <= indicator.right() + 8.0,
        "the mark sits immediately right of the spinner: {mark:?} beside {indicator:?}"
    );
}

#[test]
fn test_sessions_awaiting_gui_marks_a_pending_ask_user_question() {
    // The reported case: a session blocked on `AskUserQuestion` (not a
    // permission request) must be marked too. The question arrives the way the
    // tool publishes it, through the event queue the window drains.
    let mut rig = rig("awaiting_question");
    let primary = rig
        .harness
        .state()
        .app()
        .session
        .session_id
        .clone()
        .expect("the open session");
    rig.events
        .send(codemason_agent::event::Event::QuestionRequested {
            session_id: primary,
            request_id: "q-awaiting".to_string(),
            question: "Which branch?".to_string(),
            options: vec!["main".to_string()],
            default_index: Some(0),
            secret: false,
        })
        .expect("send the question");
    rig.harness.run();
    assert_eq!(
        rig.harness.state().app().session.questions.len(),
        1,
        "the question reached the app"
    );
    assert_eq!(
        rig.harness.query_all_by_label(AWAITING_LABEL).count(),
        1,
        "a session waiting on a question is marked"
    );
    // The glyph must actually reach the frame, in a bright colour: an
    // accesskit node with nothing painted behind it is not a visible mark.
    let (text, colour) = painted_mark(&rig).expect("the mark is painted");
    assert_eq!(text, "!");
    let (r, g, b, _) = colour.to_tuple();
    let (r, g, b) = (f32::from(r), f32::from(g), f32::from(b));
    let luma = 0.299f32.mul_add(r, 0.587f32.mul_add(g, 0.114 * b));
    assert!(luma > 120.0, "the mark is bright: {colour:?}");
    assert!(
        r >= b && g >= b,
        "the mark is yellow rather than grey or blue: {colour:?}"
    );
}

/// The painted `!` of the awaiting-user mark in the last frame: its text and
/// colour.
fn painted_mark(rig: &Rig) -> Option<(String, egui::Color32)> {
    rig.harness
        .output()
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.job.text == "!" => {
                let colour = text.galley.job.sections.first()?.format.color;
                Some(("!".to_string(), colour))
            }
            _ => None,
        })
}

#[test]
fn test_sessions_awaiting_gui_mark_is_painted_in_a_narrow_sidebar() {
    // The real Sessions pane is the left column of the dock, a fifth to a
    // third of the window wide, and a session title is frequently long. The
    // mark's slot must survive a row with no spare width, so this pins a
    // window narrow enough that the row is tighter than its own text.
    let mut rig = rig_sized(
        "awaiting_narrow",
        egui::vec2(420.0, 700.0),
        "a session title long enough to fill the whole narrow sidebar",
    );
    let primary = rig
        .harness
        .state()
        .app()
        .session
        .session_id
        .clone()
        .expect("the open session");
    rig.events
        .send(codemason_agent::event::Event::QuestionRequested {
            session_id: primary,
            request_id: "q-narrow".to_string(),
            question: "Which branch?".to_string(),
            options: vec!["main".to_string()],
            default_index: Some(0),
            secret: false,
        })
        .expect("send the question");
    rig.harness.run();
    assert!(
        painted_mark(&rig).is_some(),
        "the mark is painted in a narrow sidebar"
    );
    // It must be visible, not painted under the row's own title: the `!`
    // rectangle has to sit clear of the title text and inside the row.
    let mark = rig.harness.get_by_label(AWAITING_LABEL).rect();
    let title = painted_text(&rig, "a session");
    assert!(
        mark.right() <= title.left() + 0.5,
        "the mark {mark:?} is clear of the title {title:?}"
    );
}

#[test]
fn test_sessions_awaiting_gui_subagent_question_marks_the_asking_row() {
    // A sub-agent's own `AskUserQuestion` arrives while the parent session is
    // focused, so the question is filed in the window's queue. The mark must
    // land on the row of the session that asked - the blocked `explore`
    // sub-agent - and its spinner must stop, not on the parent's row.
    let mut rig = rig("awaiting_subagent");
    let sub = rig
        .harness
        .state()
        .app()
        .active_tasks
        .iter()
        .find(|t| t.agent_name == "explore")
        .map(|t| t.child_session_id.clone())
        .expect("the sub-agent's session");
    rig.events
        .send(codemason_agent::event::Event::QuestionRequested {
            session_id: sub,
            request_id: "q-sub".to_string(),
            question: "Which file?".to_string(),
            options: vec!["main.rs".to_string()],
            default_index: Some(0),
            secret: false,
        })
        .expect("send the question");
    rig.harness.run();
    assert_eq!(
        rig.harness.query_all_by_label(AWAITING_LABEL).count(),
        1,
        "exactly one row is marked: the one that asked"
    );
    let mark = rig.harness.get_by_label(AWAITING_LABEL).rect();
    // The mark is on the `explore` sub-agent row's line, beside its indicator.
    let agent = painted_text(&rig, "explore");
    assert!(
        (mark.center().y - agent.center().y).abs() < 2.0,
        "the mark {mark:?} sits on the asking sub-agent's row {agent:?}"
    );
    let indicator = indicator_on(&rig, agent.center().y);
    assert!(
        mark.left() >= indicator.right() - 1.0 && mark.left() <= indicator.right() + 8.0,
        "the mark sits immediately right of the sub-agent's spinner: \
         {mark:?} beside {indicator:?}"
    );
    // Its spinner is idle: a blocked agent is not working.
    assert_eq!(
        rig.harness
            .query_all_by_label("Active")
            .map(|node| node.rect())
            .filter(|rect| (rect.center().y - agent.center().y).abs() < 2.0)
            .count(),
        0,
        "the blocked sub-agent's row does not spin"
    );
}

/// The rectangle of the text drawn for `needle` in the last frame, matched by
/// its start (a row's atoms are painted as one string).
fn painted_text(rig: &Rig, needle: &str) -> egui::Rect {
    rig.harness
        .output()
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.job.text.starts_with(needle) => {
                Some(text.galley.rect.translate(text.pos.to_vec2()))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("{needle:?} is painted"))
}

#[test]
fn test_sessions_row_actions_gui_finished_agent_name_is_readable() {
    // A finished agent's row is still opened and read. It used to be painted at
    // the Material disabled opacity, about 2.3:1 on the light theme.
    let rig = rig_with("finished_ink", add_finished);
    let faint: Vec<(String, egui::Color32)> = rig
        .harness
        .output()
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.job.text.contains("finder") => Some(text),
            _ => None,
        })
        .flat_map(|text| {
            let name = text.galley.job.text.clone();
            text.galley
                .job
                .sections
                .iter()
                .map(move |section| (name.clone(), section.format.color))
                .collect::<Vec<_>>()
        })
        .collect();
    assert!(!faint.is_empty(), "the finished row was not painted");
    for (name, colour) in faint {
        assert_eq!(colour.a(), 255, "{name} is painted see-through: {colour:?}");
    }
}

/// The colour of the row text that starts with `start`.
fn text_colour(rig: &Rig, start: &str) -> egui::Color32 {
    let shapes = rig.harness.output().shapes.iter();
    let mut colours = shapes.filter_map(|clipped| match &clipped.shape {
        egui::Shape::Text(text) if text.galley.job.text.starts_with(start) => {
            let own = text.galley.job.sections.first()?.format.color;
            Some(if own == egui::Color32::PLACEHOLDER {
                text.fallback_color
            } else {
                own
            })
        }
        _ => None,
    });
    colours.next().unwrap_or_else(|| panic!("no text {start}"))
}

#[test]
fn test_sessions_row_actions_gui_finished_subagent_is_dimmer() {
    let mut rig = rig_with("dimmer", add_finished);
    // No row is under the pointer.
    rig.harness.hover_at(egui::pos2(1300.0, 500.0));
    rig.harness.run();
    let palette = palette_for(rig.harness.state().app(), &rig.harness.ctx);
    let list = rgb(palette.m3.surface_container_low);
    let contrast = |colour| contrast_ratio(to_rgb(colour), to_rgb(list));
    // Of a running one the task is muted.
    let running = contrast(text_colour(&rig, " scan the docs"));
    for text in ["finder (done)", " find it"] {
        let finished = contrast(text_colour(&rig, text));
        assert!(finished < running * 0.85, "{text}: {finished} {running}");
    }
}
