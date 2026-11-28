//! The row controls of the Sessions pane (`codemason_gui::panels::sessions`):
//! every agent row - principal session, sub-agent, leader, teammate - and
//! every shell task row draws a run/pause toggle and a trash can at its
//! right edge; the toggle shows Pause while the agent runs and Run
//! otherwise, is disabled where neither applies, and a click on either
//! opens the yes/no confirmation instead of acting.
//!
//! The team is written under the git-ignored `target/temp/` tree only.

#[path = "support/mod.rs"]
mod support;

use std::path::PathBuf;

use codemason_agent::task::{ReportStatus, TaskEntry, TaskStatus};
use codemason_agent::team::{MemberStatus, TeamMember, TeamStore};
use codemason_app_core::agent_rows::{AgentVerb, Toggle};
use codemason_app_core::app::{BgTaskView, RowAction};
use codemason_app_core::log_channel::tui_log_channel;
use codemason_gui::Shell;
use codemason_gui::keys::default_keymap;
use codemason_gui::material::icon_button::PaintedIcon;
use codemason_gui::panels::sessions::toggle_icon;
use codemason_storage::SessionKind;
use craft_keymap::Platform;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// A running window and its runtime.
struct Rig {
    _runtime: tokio::runtime::Runtime,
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
    app.sidebar.dirty = true;
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(64);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    harness.run();
    Rig {
        _runtime: runtime,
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
