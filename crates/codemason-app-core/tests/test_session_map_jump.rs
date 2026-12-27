//! Which session the session map goes to: the one that shows a question, and the
//! next one that waits.

use codemason_agent::task::TaskStatus;
use codemason_agent::team::{MemberStatus, TeamMember};
use codemason_app_core::app::App;

use crate::test_session_map::{app_with, edit, permission, question, task};

/// Sessions `a` and `b`, open in the background.
fn open_app() -> (tempfile::TempDir, App) {
    let (temp, mut app) = app_with(&["a", "b"]);
    edit(&mut app, "a", |_| {});
    edit(&mut app, "b", |_| {});
    (temp, app)
}

#[test]
fn a_reveal_request_is_taken_once() {
    let (_temp, mut app) = open_app();
    assert_eq!(app.take_reveal_request(), None);
    app.request_reveal("a");
    app.request_reveal("b");
    assert_eq!(app.take_reveal_request().as_deref(), Some("b"), "the last");
    assert_eq!(app.take_reveal_request(), None);
}

#[test]
fn a_question_is_answered_where_it_is_held() {
    let (_temp, mut app) = open_app();
    // Nothing but the question leads to `b`.
    edit(&mut app, "b", |view| view.questions.push(question("sub")));
    assert_eq!(app.answering_session("sub"), "b");
    edit(&mut app, "b", |view| {
        view.questions.clear();
        view.permission_queue.push_back(permission("sub"));
    });
    assert_eq!(app.answering_session("sub"), "b");
    // Also when the agent has a view of its own.
    edit(&mut app, "sub", |_| {});
    assert_eq!(app.answering_session("sub"), "b");
}

#[test]
fn without_a_question_it_is_the_session_that_shows_the_work() {
    let (_temp, mut app) = open_app();
    app.active_tasks = vec![
        task("b", "sub", "explore", TaskStatus::Running),
        task("sub", "deep", "explore", TaskStatus::Running),
    ];
    edit(&mut app, "a", |view| {
        let mut member = TeamMember::new("rev", "tm-001", "general");
        member.session_id = Some("mate".to_string());
        member.status = MemberStatus::Working;
        view.team_members = vec![member];
    });
    for (id, shown_by) in [
        ("a", "a"),
        ("sub", "b"),
        ("deep", "b"),
        ("mate", "a"),
        ("stored", "stored"),
    ] {
        assert_eq!(app.answering_session(id), shown_by, "{id}");
    }
    edit(&mut app, "sub", |_| {});
    assert_eq!(app.answering_session("sub"), "sub", "it is open itself");
}
