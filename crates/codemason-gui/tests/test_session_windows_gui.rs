//! A session in a window of its own, beside the main window, which shows
//! another session or a note where that one was.

#[path = "support/panel_windows.rs"]
#[allow(dead_code)]
mod rig;
#[path = "support/mod.rs"]
mod support;

use codemason_agent::message::Message;
use codemason_app_core::app::{App, PendingQuestion, QuestionRequest};
use codemason_gui::panels::question_widget::{ANSWER_LABEL, held_state_for_test};

use egui_kittest::kittest::Queryable;
use rig::{Rig, rig};

/// Opens a session for each of `names`, each with one message `message of <name>`,
/// and selects the last one.
fn open_sessions<const N: usize>(rig: &mut Rig, names: [&str; N]) -> [String; N] {
    let folder = rig.app().cwd_path.clone();
    let ids = names.map(|name| {
        let mut id = String::new();
        rig.act(|app| {
            app.open_new_session_in(folder.clone()).expect("session");
            id = app.session.session_id.clone().expect("id");
            let text = format!("message of {name}");
            app.session.messages = vec![Message::user_text(&id, text)];
        });
        id
    });
    rig.steps(5);
    ids
}

/// Selects the session `id`.
fn select(rig: &mut Rig, id: &str) {
    rig.act(|app| app.switch_to_session(id).expect("select"));
    rig.steps(5);
}

/// Asks the selected session `id` for a password.
fn ask_password(app: &mut App, id: &str) {
    app.session
        .questions
        .push(PendingQuestion::new(QuestionRequest {
            id: "password".to_string(),
            session_id: id.to_string(),
            question: "The password?".to_string(),
            options: Vec::new(),
            default_index: None,
            expire_at_ms: None,
            secret: true,
        }));
}

// ------------------------------------------------------- half-written answers

/// A session that is asked for a password, with a part of it typed.
fn rig_with_password() -> (Rig, [String; 2]) {
    let mut rig = rig();
    let ids = open_sessions(&mut rig, ["other", "asking"]);
    rig.act(|app| ask_password(app, &ids[1]));
    rig.steps(5);
    rig.harness.get_by_label(ANSWER_LABEL).click();
    rig.steps(3);
    rig.type_text("hunter2");
    assert_eq!(password(&rig, &ids[1]).as_deref(), Some("hunter2"));
    (rig, ids)
}

/// What egui still holds of the password that session `id` was asked for.
fn password(rig: &Rig, id: &str) -> Option<String> {
    held_state_for_test(&rig.harness.ctx, id, "password").0
}

#[test]
fn a_question_that_is_over_leaves_no_password() {
    let (mut rig, [_, asking]) = rig_with_password();
    rig.act(|app| app.session.questions.clear());
    rig.steps(2);
    assert_eq!(password(&rig, &asking), None);
}

#[test]
fn a_closed_session_leaves_no_password() {
    let (mut rig, [other, asking]) = rig_with_password();
    // It is only parked: the person can go on with the answer.
    select(&mut rig, &other);
    assert_eq!(password(&rig, &asking).as_deref(), Some("hunter2"));

    select(&mut rig, &asking);
    rig.act(|app| app.close_focused_session().expect("close"));
    rig.steps(2);
    assert_eq!(password(&rig, &asking), None);
}
