//! The `/spec impl --parallel` driver (SPECKITGAP Phase 6, G6): a group of
//! `[P]` tasks is dispatched in one turn, every task of the group is checked
//! when it ends, and the run advances past the whole group.
#![allow(unsafe_code)]
#![cfg(test)]
#![allow(clippy::await_holding_lock)]

use codemason_agent::event::{Event, FinishReason};
use codemason_app_core::app::{App, SpecImplState};
use codemason_app_core::status_text;

#[path = "slash_support/mod.rs"]
mod slash_support;
#[path = "support/mod.rs"]
mod support;

use slash_support::{app_with_session, enter_project, last_message};

const SPEC_MD: &str = "---\nstatus: in_progress\n---\n# Sample Spec\n\n## Requirements\n\n\
FR-001: The system shall always expose the sample behaviour.\n";

fn plan(t2_status: &str) -> String {
    format!(
        "# Plan\n\n## Tasks\n\n\
| ID | Title | Requirement | Effort | Priority | Status | Dependencies |\n\
|---|---|---|---|---|---|---|\n\
| T-001 | [P] Build the parser | FR-001 | S | High | pending | - |\n\
| T-002 | [P] Build the renderer | FR-001 | S | High | {t2_status} | - |\n\
| T-003 | Wire them up | FR-001 | S | High | pending | T-001, T-002 |\n\n\
## Milestones\n\n### Foundational\n- T-001\n- T-002\n\n### Polish\n- T-003\n"
    )
}

async fn running_app(root: &std::path::Path, t2_status: &str) -> App {
    let specs_root = root.join("specs");
    let dir = specs_root.join("sample");
    std::fs::create_dir_all(&dir).expect("create spec dir");
    std::fs::write(dir.join("SPEC.md"), SPEC_MD).expect("write SPEC.md");
    std::fs::write(dir.join("PLAN.md"), plan(t2_status)).expect("write PLAN.md");
    let runner = codemason_specs::SpecImplRunner::new(
        "sample",
        specs_root.clone(),
        codemason_specs::ImplOptions::new().with_parallel(),
    )
    .await
    .expect("build runner");
    let mut app = support::make_app();
    app.session.session_id = Some("s1".to_string());
    app.session.spec_impl_state = Some(SpecImplState {
        spec_id: "sample".to_string(),
        specs_root,
        task_ids: vec!["T-001".into(), "T-002".into(), "T-003".into()],
        current_rank: 1,
        total: 3,
        runner,
    });
    app
}

async fn end_turn(app: &mut App) {
    app.handle_event(Event::MessageEnd {
        session_id: "s1".to_string(),
        message_id: "m-spec".to_string(),
        reason: FinishReason::Stop,
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn group_rows_are_all_current() {
    let temp = crate::test_temp_dir().expect("tempdir");
    let app = running_app(temp.path(), "pending").await;
    let rows = app.session.spec_impl_state.as_ref().unwrap().task_rows();
    let states: Vec<_> = rows.iter().map(|r| r.state).collect();
    use codemason_app_core::message_blocks::SpecTaskState::{Current, Pending};
    assert_eq!(states, vec![Current, Current, Pending]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn group_end_completes_every_task_and_skips_past_the_group() {
    let temp = crate::test_temp_dir().expect("tempdir");
    let mut app = running_app(temp.path(), "pending").await;
    end_turn(&mut app).await;
    assert_eq!(app.status, status_text::spec_implementing("sample", 3, 3));
    assert_eq!(
        app.session.spec_impl_state.as_ref().map(|s| s.current_rank),
        Some(3)
    );
    let plan = std::fs::read_to_string(temp.path().join("specs/sample/PLAN.md")).unwrap();
    for id in ["T-001", "T-002"] {
        let row = plan.lines().find(|l| l.contains(id)).unwrap();
        assert!(row.contains("completed"), "{row}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_blocked_task_in_the_group_stops_the_run() {
    let temp = crate::test_temp_dir().expect("tempdir");
    let mut app = running_app(temp.path(), "blocked").await;
    end_turn(&mut app).await;
    assert!(app.session.spec_impl_state.is_none(), "the run stops");
    let settled = app.session.spec_settled.as_ref().expect("settled");
    assert!(
        format!("{:?}", settled.outcome).contains("T-002"),
        "{settled:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn impl_parallel_dispatches_the_group_prompt() {
    let (_g, _e, temp) = enter_project(r#"{ "defaultAgent": "general" }"#);
    let dir = temp.path().join("specs/sample");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("SPEC.md"),
        SPEC_MD.replace("in_progress", "approved"),
    )
    .unwrap();
    std::fs::write(dir.join("PLAN.md"), plan("pending")).unwrap();
    let mut app = app_with_session();
    app.execute_slash_command("/spec impl sample --parallel --ignore-checklists")
        .await;
    let prompt = last_message(&app);
    assert!(prompt.contains("new_agent"), "{prompt}");
    assert_eq!(
        app.status,
        status_text::spec_implementing_parallel("sample", 1, 2, 3)
    );
}
