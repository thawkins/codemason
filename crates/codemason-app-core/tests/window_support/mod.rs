//! Shared helpers for the tests of session windows: an app with sessions in
//! project folders, and what a person and the event loop do with it.
//!
//! Included with `#[path = "window_support/mod.rs"] mod window_support;` next to
//! `mod support;`, whose `make_app` it uses.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use codemason_agent::event::{Event, FinishReason};
use codemason_app_core::app::{
    App, ConfiguredProvider, HOUSEKEEPING_INTERVAL, MainOutcome, MessageOrigin, ProviderSource,
    QueuedInput, SessionView,
};

use super::support;
use crate::term_events::{CrosstermAppExt, KeyCode, KeyEvent, KeyModifiers};

/// A project folder with one user command, `/only-<name>`, and one file.
pub fn project(root: &Path, name: &str) -> PathBuf {
    let dir = root.join(name);
    std::fs::create_dir_all(dir.join(".git")).expect(".git");
    std::fs::create_dir_all(dir.join(".codemason/commands")).expect("commands");
    std::fs::write(
        dir.join(format!(".codemason/commands/only-{name}.md")),
        "Do it.\n",
    )
    .expect("command");
    std::fs::write(dir.join(format!("file-{name}.txt")), "x").expect("file");
    dir.canonicalize().expect("project")
}

/// An app with one session for each of `folders`, the first one selected, and
/// their ids. Boxed, because the futures of these tests would be large.
pub fn app_in(folders: &[&Path]) -> (Box<App>, Vec<String>) {
    let mut app = Box::new(support::make_app());
    app.configured_provider = Some(ConfiguredProvider {
        id: "test".to_string(),
        name: "test".to_string(),
        source: ProviderSource::Database,
    });
    // No provider has it, so a turn that starts sends nothing.
    app.session.selected_model = Some("unregistered-test-model".to_string());
    let ids: Vec<String> = folders
        .iter()
        .map(|folder| {
            app.open_new_session_in(folder.to_path_buf())
                .expect("session");
            app.session.session_id.clone().expect("id")
        })
        .collect();
    app.switch_to_session(&ids[0]).expect("select the first");
    app.status = "ready".to_string();
    (app, ids)
}

/// The open session `id`, selected or parked.
pub fn view<'a>(app: &'a App, id: &str) -> &'a SessionView {
    std::iter::once(&app.session)
        .chain(app.background.iter())
        .find(|view| view.session_id.as_deref() == Some(id))
        .expect("the session is open")
}

/// Every open session's id, sorted.
pub fn open(app: &App) -> Vec<String> {
    let mut ids: Vec<_> = std::iter::once(&app.session)
        .chain(app.background.iter())
        .map(|view| view.session_id.clone().expect("id"))
        .collect();
    ids.sort();
    ids
}

pub fn sorted(ids: &[String]) -> Vec<String> {
    let mut ids = ids.to_vec();
    ids.sort();
    ids
}

pub fn transcript(view: &SessionView) -> String {
    view.messages
        .iter()
        .map(|message| message.text_content())
        .collect::<Vec<_>>()
        .join("\n")
}

pub async fn press(app: &mut App, code: KeyCode) {
    app.handle_key_event(KeyEvent::new(code, KeyModifiers::NONE))
        .await;
}

pub async fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        press(app, KeyCode::Char(c)).await;
    }
}

pub fn queued(text: &str) -> QueuedInput {
    QueuedInput {
        text: text.to_string(),
        image_paths: Vec::new(),
        origin: MessageOrigin::User,
    }
}

/// What the main window does after a window was left, and what came of it.
pub async fn run_main_requests(app: &mut App) -> Vec<MainOutcome> {
    let mut outcomes = Vec::new();
    for request in app.take_main_requests() {
        outcomes.push(app.run_main_request(request).await);
    }
    assert!(app.take_main_requests().is_empty(), "asked only once");
    outcomes
}

/// One housekeeping pass, also right after another one.
pub async fn one_pass(app: &mut App) {
    app.jobs_last_poll = Instant::now()
        .checked_sub(HOUSEKEEPING_INTERVAL)
        .expect("the clock is past the interval");
    let processor = Arc::clone(&app.session_processor);
    app.housekeeping(&processor).await;
}

pub fn turn_ends(id: &str) -> Event {
    Event::MessageEnd {
        session_id: id.to_string(),
        message_id: "m".to_string(),
        reason: FinishReason::Stop,
    }
}
