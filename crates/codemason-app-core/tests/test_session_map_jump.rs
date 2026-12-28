//! Which session the session map goes to: the one that shows a question, and the
//! next one that waits.

use codemason_agent::task::TaskStatus;
use codemason_agent::team::{MemberStatus, TeamMember};
use codemason_app_core::app::App;

use std::sync::Arc;
use std::time::Instant;

use codemason_app_core::session_map::{Snapshot, Waiting};

use crate::test_session_map::{app_with, edit, fresh, permission, question, task};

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

/// Has the map show that the sessions `ids` wait, in this order.
fn waits(app: &mut App, ids: &[&str]) {
    app.read_session_map(Instant::now());
    let map = app.session_map.snapshot.as_ref().expect("a map");
    let mut map = Snapshot::clone(map);
    let wait = |id: &&str| Waiting::Session { id: id.to_string() };
    map.waiting = ids.iter().map(wait).collect();
    app.session_map.snapshot = Some(Arc::new(map));
}

/// Where the next press goes.
fn next(app: &mut App) -> String {
    app.reveal_next_waiting();
    app.take_reveal_request().unwrap_or_default()
}

#[test]
fn next_goes_on_after_the_last_one() {
    let (_temp, mut app) = open_app();
    app.reveal_next_waiting();
    assert_eq!(app.take_reveal_request(), None, "no map was read");
    waits(&mut app, &["a", "b", "c"]);
    let round = [(); 4].map(|()| next(&mut app));
    assert_eq!(round, ["a", "b", "c", "a"]);

    waits(&mut app, &["b", "c"]);
    assert_eq!(next(&mut app), "b", "the one it went to is gone");
    // `b` is gone, and `a` waits again since then.
    waits(&mut app, &["c", "a", "d"]);
    assert_eq!(next(&mut app), "c");
    waits(&mut app, &["a", "d"]);
    assert_eq!(next(&mut app), "a");
    waits(&mut app, &[]);
    assert_eq!(next(&mut app), "", "nothing waits");
}

/// Those before the last one went to are not gone to again before the later ones.
#[test]
fn next_goes_on_where_the_last_one_was() {
    let (_temp, mut app) = open_app();
    waits(&mut app, &["a", "b", "c", "d"]);
    let gone_to = [(); 3].map(|()| next(&mut app));
    assert_eq!(gone_to, ["a", "b", "c"]);
    waits(&mut app, &["a", "d"]);
    assert_eq!(next(&mut app), "d");
}

#[test]
fn every_kind_of_wait_leads_to_its_session() {
    let (_temp, mut app) = open_app();
    let key = ("host".to_string(), "repo".to_string(), 1);
    let session_id = "a".to_string();
    edit(&mut app, "b", |view| view.questions.push(question("sub")));
    waits(&mut app, &["sub"]);
    let map = app.session_map.snapshot.as_ref().expect("a map");
    let mut map = Snapshot::clone(map);
    map.waiting.extend([
        Waiting::SpecRun {
            session_id: session_id.clone(),
        },
        Waiting::LoopEnd {
            session_id: "b".to_string(),
        },
        Waiting::Request { key, session_id },
    ]);
    app.session_map.snapshot = Some(Arc::new(map));
    let round = [(); 4].map(|()| next(&mut app));
    assert_eq!(round, ["b", "a", "b", "a"]);
}

/// One that was answered and asks again waits since then, behind the others.
#[test]
fn next_does_not_go_on_after_one_that_asks_again() {
    let (_temp, mut app) = app_with(&["a", "b", "c", "d"]);
    let ask = |app: &mut App, id: &str| {
        edit(app, id, |view| view.questions.push(question(id)));
        app.read_session_map(Instant::now());
    };
    for id in ["a", "b", "c"] {
        ask(&mut app, id);
    }
    assert_eq!([next(&mut app), next(&mut app)], ["a", "b"]);
    for id in ["a", "b"] {
        edit(&mut app, id, |view| view.questions.clear());
    }
    app.read_session_map(Instant::now());
    ask(&mut app, "a");
    ask(&mut app, "d");
    let round = [(); 3].map(|()| next(&mut app));
    assert_eq!(round, ["c", "a", "d"]);
}

/// A paused map keeps its list, so its order counts, not what has changed since.
#[test]
fn next_goes_on_in_a_paused_map_after_one_that_was_answered() {
    let (_temp, mut app) = app_with(&["a", "b", "c"]);
    for id in ["a", "b", "c"] {
        edit(&mut app, id, |view| view.questions.push(question(id)));
        app.read_session_map(Instant::now());
    }
    assert_eq!([next(&mut app), next(&mut app)], ["a", "b"]);
    app.session_map.is_paused = true;
    edit(&mut app, "b", |view| view.questions.clear());
    // The clock goes on, as in every housekeeping pass.
    let filters = app.session_map.filters;
    assert_eq!(fresh(&mut app, filters).waiting.len(), 2);
    assert_eq!(next(&mut app), "c");
}
