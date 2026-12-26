//! Sessions with a window of their own (`app/session_windows.rs`): the app
//! works on the session of a window, and every other session, its window and
//! its project stay as they are.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use codemason_agent::event::{Event, FinishReason};
use codemason_agent::plugin::PluginCommand;
use codemason_app_core::app::{
    self, App, ConfiguredProvider, HOUSEKEEPING_INTERVAL, MessageOrigin, PERMISSION_ANSWER_DELAY,
    ProviderSource, QUESTION_COUNTDOWN_TICK, QueuedInput, SessionView, StoreProbeReport,
    WebsearchReport,
};
use codemason_storage::SessionKind;

use crate::term_events::{CrosstermAppExt, KeyCode, KeyEvent, KeyModifiers};

#[path = "support/mod.rs"]
mod support;

/// A project folder with one user command, `/only-<name>`, and one file.
fn project(root: &Path, name: &str) -> PathBuf {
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

/// [`project`] with a code index and a git branch called `branch-<name>`.
fn indexed_project(root: &Path, name: &str) -> PathBuf {
    let dir = project(root, name);
    std::fs::remove_dir(dir.join(".git")).expect("the empty .git");
    std::fs::write(
        dir.join(".codemason/codemason.json"),
        r#"{ "code_index": { "enabled": true } }"#,
    )
    .expect("config");
    let git = |args: &[&str]| {
        let done = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&dir)
            .output()
            .expect("git runs");
        assert!(done.status.success(), "git {args:?}");
    };
    git(&["init", "-q", "-b", &format!("branch-{name}")]);
    git(&["commit", "-q", "--allow-empty", "-m", "first"]);
    dir
}

/// An app with one session for each of `folders`, the first one selected, and
/// their ids. Boxed, because the futures of these tests would be large.
fn app_in(folders: &[&Path]) -> (Box<App>, Vec<String>) {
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

/// Stop the watchers of the code indexes.
fn shut_down(mut app: Box<App>) {
    app.stop_project_services();
    drop(app.code_index_watch_session.take());
}

/// The open session `id`, selected or parked.
fn view<'a>(app: &'a App, id: &str) -> &'a SessionView {
    std::iter::once(&app.session)
        .chain(app.background.iter())
        .find(|view| view.session_id.as_deref() == Some(id))
        .expect("the session is open")
}

/// Every open session's id, sorted.
fn open(app: &App) -> Vec<String> {
    let mut ids: Vec<_> = std::iter::once(&app.session)
        .chain(app.background.iter())
        .map(|view| view.session_id.clone().expect("id"))
        .collect();
    ids.sort();
    ids
}

fn sorted(ids: &[String]) -> Vec<String> {
    let mut ids = ids.to_vec();
    ids.sort();
    ids
}

fn transcript(view: &SessionView) -> String {
    view.messages
        .iter()
        .map(|message| message.text_content())
        .collect::<Vec<_>>()
        .join("\n")
}

async fn press(app: &mut App, code: KeyCode) {
    app.handle_key_event(KeyEvent::new(code, KeyModifiers::NONE))
        .await;
}

async fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        press(app, KeyCode::Char(c)).await;
    }
}

/// The commands that the open `/` menu lists.
fn offered(app: &App) -> Vec<String> {
    app.slash_menu
        .as_ref()
        .expect("the menu is open")
        .matches
        .iter()
        .map(|entry| entry.trigger.clone())
        .collect()
}

fn queued(text: &str) -> QueuedInput {
    QueuedInput {
        text: text.to_string(),
        image_paths: Vec::new(),
        origin: MessageOrigin::User,
    }
}

/// One housekeeping pass, also right after another one.
async fn one_pass(app: &mut App) {
    app.jobs_last_poll = Instant::now()
        .checked_sub(HOUSEKEEPING_INTERVAL)
        .expect("the clock is past the interval");
    let processor = Arc::clone(&app.session_processor);
    app.housekeeping(&processor).await;
}

fn ask_permission(id: &str, request: &str) -> Event {
    Event::PermissionRequested {
        session_id: id.to_string(),
        request_id: request.to_string(),
        permission: "file:write".to_string(),
        description: "write".to_string(),
        options: Vec::new(),
        tool_call: None,
        timeout_secs: None,
    }
}

fn turn_ends(id: &str) -> Event {
    Event::MessageEnd {
        session_id: id.to_string(),
        message_id: "m".to_string(),
        reason: FinishReason::Stop,
    }
}

#[tokio::test]
async fn windows_are_listed_while_their_session_is_open() {
    let root = crate::scratch_tempdir("windows-list-");
    let dir = project(root.path(), "one");
    let (mut app, ids) = app_in(&[&dir, &dir, &dir]);

    assert!(app.open_session_window("no-such-session").is_err());
    for id in [&ids[2], &ids[0], &ids[2]] {
        app.open_session_window(id).expect("window");
    }
    assert_eq!(app.session_windows(), [ids[2].clone(), ids[0].clone()]);
    assert!(app.has_session_window(&ids[0]) && !app.has_session_window(&ids[1]));

    assert!(app.enter_session(&ids[1]).is_none(), "it has no window");
    let entered = app.enter_session(&ids[2]).expect("enter");
    assert!(app.enter_session(&ids[0]).is_none(), "one is entered");
    app.leave_session(entered);

    app.execute_slash_command("/session close").await;
    assert_eq!(app.session_windows(), [ids[2].clone()], "the first closed");
    app.switch_to_session(&ids[0]).expect("open it again");
    assert!(!app.has_session_window(&ids[0]), "without its old window");

    app.close_session_window(&ids[2]);
    assert_eq!(app.session_windows(), [] as [std::string::String; 0]);
    assert!(open(&app).contains(&ids[2]), "its session stays open");
}

#[tokio::test]
async fn typing_sending_and_queueing_touch_one_session() {
    let root = crate::scratch_tempdir("windows-typing-");
    let (one, two) = (project(root.path(), "one"), project(root.path(), "two"));
    let (mut app, ids) = app_in(&[&one, &two]);
    let (a, b) = (ids[0].as_str(), ids[1].as_str());
    type_text(&mut app, "draft of a").await;
    app.open_session_window(b).expect("window");

    let entered = app.enter_session(b).expect("enter");
    assert_eq!(app.cwd_path, two);
    type_text(&mut app, "sent in b").await;
    press(&mut app, KeyCode::Enter).await;
    app.session.is_processing = true;
    type_text(&mut app, "queued in b").await;
    press(&mut app, KeyCode::Enter).await;
    type_text(&mut app, "draft of b").await;
    app.leave_session(entered);

    assert_eq!(app.session.session_id.as_deref(), Some(a));
    assert_eq!(app.cwd_path, one);
    assert_eq!(app.session.input, "draft of a");
    assert!(app.session.messages.is_empty() && app.session.input_queue.is_empty());
    assert!(app.session.cancel_flag.is_none(), "no turn in a");
    let in_b = view(&app, b);
    assert!(transcript(in_b).contains("sent in b"));
    assert_eq!(in_b.input_queue.len(), 1);
    assert_eq!(in_b.input_queue[0].text, "queued in b");
    assert_eq!(in_b.input, "draft of b");
    assert_eq!(open(&app), sorted(&ids));
}

#[tokio::test]
async fn attaching_touches_one_session() {
    let root = crate::scratch_tempdir("windows-attach-");
    let dir = project(root.path(), "one");
    let image = dir.join("shot.png");
    std::fs::write(&image, [0x89, b'P', b'N', b'G', 13, 10, 26, 10]).expect("image");
    let (mut app, ids) = app_in(&[&dir, &dir]);
    app.open_session_window(&ids[1]).expect("window");

    let entered = app.enter_session(&ids[1]).expect("enter");
    assert!(app.attach_image_path(&image), "{}", app.status);
    app.leave_session(entered);

    assert_eq!(
        app.session.pending_attachments,
        [] as [std::path::PathBuf; 0]
    );
    assert_eq!(view(&app, &ids[1]).pending_attachments.len(), 1);
}

#[tokio::test]
async fn stopping_a_turn_touches_one_session() {
    let root = crate::scratch_tempdir("windows-stop-");
    let dir = project(root.path(), "one");
    let (mut app, ids) = app_in(&[&dir, &dir]);
    app.open_session_window(&ids[1]).expect("window");
    let flags: Vec<_> = ids
        .iter()
        .map(|id| {
            let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
            app.switch_to_session(id).expect("select");
            app.session.is_processing = true;
            app.session.cancel_flag = Some(Arc::clone(&flag));
            flag
        })
        .collect();
    app.switch_to_session(&ids[0]).expect("select the first");

    let entered = app.enter_session(&ids[1]).expect("enter");
    press(&mut app, KeyCode::Esc).await;
    app.leave_session(entered);

    let stopped: Vec<bool> = flags
        .iter()
        .map(|flag| flag.load(std::sync::atomic::Ordering::SeqCst))
        .collect();
    assert_eq!(stopped, [false, true]);
}

#[tokio::test]
async fn answering_a_permission_touches_one_session() {
    let root = crate::scratch_tempdir("windows-permission-");
    let dir = project(root.path(), "one");
    let (mut app, ids) = app_in(&[&dir, &dir]);
    app.open_session_window(&ids[1]).expect("window");
    app.advance_permission_clock_for_tests(Duration::ZERO);
    app.handle_event(ask_permission(&ids[0], "for-a")).await;
    app.handle_event(ask_permission(&ids[1], "for-b")).await;
    app.advance_permission_clock_for_tests(PERMISSION_ANSWER_DELAY);

    let entered = app.enter_session(&ids[1]).expect("enter");
    press(&mut app, KeyCode::Char('y')).await;
    app.leave_session(entered);

    assert_eq!(app.session.permission_queue.len(), 1);
    assert_eq!(app.session.permission_queue[0].id, "for-a");
    assert!(view(&app, &ids[1]).permission_queue.is_empty());
}

#[tokio::test]
async fn the_selection_may_change_while_entered() {
    let root = crate::scratch_tempdir("windows-selection-");
    let dir = project(root.path(), "one");
    let (mut app, ids) = app_in(&[&dir, &dir, &dir]);
    let [b, a, c] = [&ids[0], &ids[1], &ids[2]];
    for id in &ids {
        app.switch_to_session(id).expect("select");
        app.session.input = format!("draft {id}");
        app.append_assistant_text(&format!("text {id}"));
    }
    app.switch_to_session(b).expect("select B");
    app.open_session_window(a).expect("window");
    let whole = |app: &App| {
        assert_eq!(open(app), sorted(&ids), "each session once");
        for id in &ids {
            assert_eq!(view(app, id).input, format!("draft {id}"));
            assert_eq!(transcript(view(app, id)), format!("text {id}"));
        }
    };

    let entered = app.enter_session(a).expect("enter");
    app.status = "status of A".to_string();
    app.switch_to_session(c).expect("select C");
    app.leave_session(entered);
    assert_eq!(app.session.session_id.as_ref(), Some(c), "C is selected");
    assert_eq!(app.status, "ready", "the main window's own status");
    whole(&app);

    let entered = app.enter_session(a).expect("enter");
    assert_eq!(app.status, "status of A", "the window kept its status");
    app.leave_session(entered);
    whole(&app);
    // The window's own session is closed inside it: the selection stays.
    let entered = app.enter_session(a).expect("enter");
    app.close_focused_session().expect("close A");
    app.leave_session(entered);
    assert_eq!(app.session.session_id.as_ref(), Some(c));
    assert_eq!(open(&app), sorted(&[b.clone(), c.clone()]));
    assert_eq!(app.session_windows(), [] as [std::string::String; 0]);

    // The selected session disappears while another one is entered.
    app.open_session_window(b).expect("window");
    let entered = app.enter_session(b).expect("enter");
    let at = app.background.position(c).expect("C is parked");
    app.background.remove(at);
    app.leave_session(entered);
    assert_eq!(app.session.session_id.as_ref(), Some(b));
    assert_eq!(open(&app), [b.as_str()]);
}

/// The commands, the folder and the branch are those of the project `name` in
/// `dir`, and the code index and the specs those of `services`.
fn assert_project(app: &App, dir: &Path, name: &str, services: &Path) {
    let index = app.code_index.as_ref().expect("a code index");
    assert_eq!(index.project_root(), services);
    let specs = app.spec_manager.as_ref().expect("a spec manager");
    assert_eq!(specs.root(), services.join("specs"));
    let commands: Vec<&str> = app.user_commands.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(commands, [format!("only-{name}")]);
    assert_eq!(app.cwd_path, dir);
    assert!(app.cwd.ends_with(name), "{}", app.cwd);
    assert_eq!(app.git_branch, Some(format!("branch-{name}")));
    for (root, services) in &app.project_services {
        if let Some(index) = &services.code_index {
            assert_eq!(index.project_root(), root, "parked under its own project");
        }
    }
}

#[tokio::test]
async fn a_selection_change_while_entered_keeps_the_projects_apart() {
    let root = crate::scratch_tempdir("windows-projects-");
    let dirs = ["b", "a", "c"].map(|name| indexed_project(root.path(), name));
    let (mut app, ids) = app_in(&[&dirs[0], &dirs[1], &dirs[2]]);
    let [_b, a, c] = [&ids[0], &ids[1], &ids[2]];
    app.open_session_window(a).expect("window");
    assert_project(&app, &dirs[0], "b", &dirs[0]);

    let entered = app.enter_session(a).expect("enter");
    app.switch_to_session(c).expect("select C");
    app.leave_session(entered);
    assert_eq!(app.session.session_id.as_ref(), Some(c));
    assert_project(&app, &dirs[2], "c", &dirs[2]);

    // By a command, which has A's services loaded meanwhile.
    let entered = app.enter_session(a).expect("enter");
    app.execute_slash_command(&format!("/session switch {}", ids[0]))
        .await;
    app.leave_session(entered);
    assert_project(&app, &dirs[0], "b", &dirs[0]);

    // A late result selects nothing.
    app::with_open_session_for_tests(&mut app, a, |app| app.switch_to_session(c))
        .expect("A is open")
        .expect("select C");
    assert_eq!(app.session.session_id.as_ref(), Some(&ids[0]));
    assert_project(&app, &dirs[0], "b", &dirs[0]);
    assert_eq!(open(&app), sorted(&ids));

    // The window's session itself is selected: its menus were kept.
    app.switch_to_session(a).expect("select A");
    assert_project(&app, &dirs[1], "a", &dirs[1]);
    shut_down(app);
}

#[tokio::test]
async fn each_window_has_its_status_and_menu() {
    let root = crate::scratch_tempdir("windows-status-");
    let dir = project(root.path(), "one");
    let (mut app, ids) = app_in(&[&dir, &dir]);
    // The selected session has a window too: the main window shows a note.
    for id in &ids {
        app.open_session_window(id).expect("window");
    }
    app.status = "main".to_string();
    app.show_memory = true;
    app.queue_menu_open = true;

    for id in &ids {
        let entered = app.enter_session(id).expect("enter");
        assert_eq!(app.status, "ready");
        assert!(app.slash_menu.is_none() && !app.queue_menu_open);
        assert!(!app.show_memory, "Up and Down belong to the prompt");
        assert!(!app.in_background_swap);
        app.status = format!("of {id}");
        type_text(&mut app, "/").await;
        app.show_memory = true;
        app.esc_stops_turn = false;
        app.leave_session(entered);
        assert_eq!(app.status, "main");
        assert!(app.slash_menu.is_none() && app.queue_menu_open);
        assert!(app.show_memory && app.esc_stops_turn);
    }
    for id in &ids {
        let entered = app.enter_session(id).expect("enter");
        assert_eq!(app.status, format!("of {id}"));
        assert!(app.slash_menu.is_some(), "the menu stays open");
        assert!(!app.show_memory && !app.esc_stops_turn);
        app.leave_session(entered);
    }
}

#[tokio::test]
async fn events_and_timers_show_their_status_in_the_window() {
    let root = crate::scratch_tempdir("windows-events-");
    let dir = project(root.path(), "one");
    let (mut app, ids) = app_in(&[&dir, &dir]);
    for id in &ids {
        app.open_session_window(id).expect("window");
    }
    app.status = "main".to_string();
    let status_of = |app: &mut App, id: &str| {
        let entered = app.enter_session(id).expect("enter");
        let status = app.status.clone();
        app.leave_session(entered);
        status
    };
    for id in &ids {
        app.handle_event(ask_permission(id, "p")).await;
        assert_ne!(status_of(&mut app, id), "ready");
        assert_eq!(app.status, "main");
    }

    // The status of a command goes back to "ready" after a while.
    for id in &ids {
        let entered = app.enter_session(id).expect("enter");
        app.status = "done".to_string();
        app.arm_status_expiry();
        app.leave_session(entered);
        assert!(app.next_timer_due().is_some(), "the app wakes for it");
        let entered = app.enter_session(id).expect("enter");
        app.status_set_at = Instant::now().checked_sub(Duration::from_secs(60));
        app.leave_session(entered);
        app.poll_timers();
        assert_eq!(status_of(&mut app, id), "ready");
        assert_eq!(app.status, "main");
        assert!(app.next_timer_due().is_none());
    }

    // The countdown of a question is drawn in the window.
    app.handle_event(Event::QuestionRequested {
        session_id: ids[1].clone(),
        request_id: "q".to_string(),
        question: "which?".to_string(),
        options: vec!["one".to_string()],
        default_index: None,
        secret: false,
    })
    .await;
    assert!(app.next_timer_due() <= Some(QUESTION_COUNTDOWN_TICK));
    app.close_session_window(&ids[1]);
    assert!(app.next_timer_due() > Some(QUESTION_COUNTDOWN_TICK));
}

#[tokio::test]
async fn the_menu_offers_what_the_project_has() {
    let root = crate::scratch_tempdir("windows-menu-");
    let dirs = ["one", "two"].map(|name| project(root.path(), name));
    let (mut app, ids) = app_in(&[&dirs[0], &dirs[1]]);
    for id in &ids {
        app.open_session_window(id).expect("window");
    }
    for dir in &dirs {
        std::fs::remove_dir_all(dir).expect("delete the project");
    }

    // Twice, so that each comes back from being put aside.
    for _ in 0..2 {
        for (id, [own, other]) in ids.iter().zip([["one", "two"], ["two", "one"]]) {
            let entered = app.enter_session(id).expect("enter");
            app.session.input.clear();
            app.session.input_cursor = 0;
            type_text(&mut app, "/").await;
            let offered = offered(&app);
            assert!(offered.contains(&format!("only-{own}")), "{offered:?}");
            assert!(!offered.contains(&format!("only-{other}")), "{offered:?}");

            app.session.input.clear();
            app.session.input_cursor = 0;
            type_text(&mut app, "@file").await;
            let files: Vec<_> = app
                .file_menu
                .as_ref()
                .expect("the file menu is open")
                .matches
                .iter()
                .map(|entry| entry.display.clone())
                .collect();
            assert_eq!(files, [format!("file-{own}.txt")]);
            app.leave_session(entered);
        }
    }
}

/// Opening a stored session of a third project reads that one's menus, and
/// they end up neither in a window's nor in the wrong project's.
#[tokio::test]
async fn opening_a_stored_session_leaves_the_menus_of_the_windows() {
    let root = crate::scratch_tempdir("windows-stored-");
    let dirs = ["one", "two", "three"].map(|name| project(root.path(), name));
    let commands = |app: &App| -> Vec<String> {
        let plugins = app.plugin_commands.iter().map(|c| c.name.clone());
        let user = app.user_commands.iter().map(|c| c.name.clone());
        plugins.chain(user).collect()
    };
    for inside in [false, true] {
        let (mut app, ids) = app_in(&[&dirs[0], &dirs[0], &dirs[1]]);
        app.storage
            .create_session("stored", &dirs[2].to_string_lossy())
            .expect("store");
        app.open_session_window(&ids[1]).expect("window");
        // As if a plugin of the first project had a command.
        app.plugin_commands = vec![PluginCommand {
            plugin_id: "p".to_string(),
            name: "of-plugin".to_string(),
            trigger: "of-plugin".to_string(),
            description: String::new(),
            prompt: Some("Do it.".to_string()),
        }];

        let entered = inside.then(|| app.enter_session(&ids[1]).expect("enter"));
        app.switch_to_session("stored").expect("open it");
        if let Some(entered) = entered {
            app.leave_session(entered);
        }
        assert_eq!(app.session.session_id.as_deref(), Some("stored"));
        assert_eq!(app.cwd_path, dirs[2]);
        assert_eq!(commands(&app), ["only-three"]);

        let entered = app.enter_session(&ids[1]).expect("enter");
        assert_eq!(commands(&app), ["of-plugin", "only-one"]);
        assert_eq!(app.cwd_path, dirs[0]);
        app.leave_session(entered);
        assert_eq!(commands(&app), ["only-three"]);
    }
}

#[tokio::test]
async fn a_reload_reads_the_menus_of_every_window_again() {
    let root = crate::scratch_tempdir("windows-reload-");
    let dirs = ["one", "two"].map(|name| project(root.path(), name));
    let (mut app, ids) = app_in(&[&dirs[0], &dirs[1]]);
    app.open_session_window(&ids[1]).expect("window");
    let new_command = |name: &str| {
        for dir in &dirs {
            std::fs::write(dir.join(format!(".codemason/commands/{name}.md")), "Do.\n")
                .expect("command");
        }
    };
    let has = |app: &App, name: &str| app.user_commands.iter().any(|c| c.name == name);

    new_command("added-first");
    app.execute_slash_command("/reload skills").await;
    let entered = app.enter_session(&ids[1]).expect("enter");
    assert!(has(&app, "added-first"));
    new_command("added-second");
    app.refresh_plugin_command_surface();
    assert!(has(&app, "added-second"));
    app.leave_session(entered);
    assert!(has(&app, "added-second"), "the main window's menus too");
}

#[tokio::test]
async fn a_command_uses_the_services_of_its_project() {
    let root = crate::scratch_tempdir("windows-services-");
    let dirs = ["one", "two"].map(|name| indexed_project(root.path(), name));
    let (mut app, ids) = app_in(&[&dirs[0], &dirs[1]]);
    app.open_session_window(&ids[1]).expect("window");
    let index = app.code_index.clone().expect("the index of the first");
    let specs = app.spec_manager.clone().expect("its specs");
    let index_of_two = |app: &App| {
        app.project_services
            .get(&dirs[1])
            .and_then(|services| services.code_index.clone())
    };
    assert!(index_of_two(&app).is_some(), "the second one's is parked");

    // The last one turns the index of the second project off. The first two
    // fail; the middle one returns early.
    for command in ["/codeindex nonsense", "/no-such-command", "/codeindex off"] {
        let entered = app.enter_session(&ids[1]).expect("enter");
        app.execute_slash_command(command).await;
        app.leave_session(entered);
        let now = app.code_index.as_ref().expect("still there");
        assert!(Arc::ptr_eq(now, &index), "{command}");
        let now = app.spec_manager.as_ref().expect("still there");
        assert!(Arc::ptr_eq(now, &specs), "{command}");
        assert!(app.code_index_enabled, "{command}");
        assert_project(&app, &dirs[0], "one", &dirs[0]);
    }
    assert!(index_of_two(&app).is_none(), "it was the second project's");

    let entered = app.enter_session(&ids[1]).expect("enter");
    app.session.input = "!true".to_string();
    press(&mut app, KeyCode::Enter).await;
    app.leave_session(entered);
    assert!(transcript(view(&app, &ids[1])).contains("$ true"));
    assert_project(&app, &dirs[0], "one", &dirs[0]);
    shut_down(app);
}

#[tokio::test]
async fn a_queued_command_runs_in_an_open_window() {
    let root = crate::scratch_tempdir("windows-queue-");
    let dir = project(root.path(), "one");
    for (selected, has_window) in [(false, false), (false, true), (true, true)] {
        let (mut app, ids) = app_in(&[&dir, &dir]);
        let id = if selected { &ids[0] } else { &ids[1] };
        app.switch_to_session(id).expect("select");
        app.session.is_processing = true;
        app.session.input = "a draft".to_string();
        app.session.input_queue.push_back(queued("/about"));
        app.switch_to_session(&ids[0]).expect("select the first");
        app.status = "main".to_string();
        if has_window {
            app.open_session_window(id).expect("window");
            app.status = "main".to_string();
        }

        app.handle_event(turn_ends(id)).await;
        let ran = |app: &App| view(app, id).input_queue.is_empty();
        assert_eq!(ran(&app), has_window);
        assert_eq!(app.status, "main");

        // One that waited runs when the session gets a window.
        app.open_session_window(id).expect("window");
        one_pass(&mut app).await;
        assert!(ran(&app));
        assert_ne!(transcript(view(&app, id)), "");
        assert_eq!(view(&app, id).input, "a draft");
    }
}

/// A queued command that selects another session leaves both drafts alone.
#[tokio::test]
async fn a_queued_switch_moves_no_draft() {
    let root = crate::scratch_tempdir("windows-switch-");
    let dir = project(root.path(), "one");
    for has_window in [false, true] {
        let (mut app, ids) = app_in(&[&dir, &dir]);
        app.session.input = "draft of the first".to_string();
        app.session.is_processing = true;
        let command = format!("/session switch {}", ids[1]);
        app.session.input_queue.push_back(queued(&command));
        let at = app.background.position(&ids[1]).expect("parked");
        app.background.view_mut_for_test(at).input = "draft of the second".to_string();
        if has_window {
            app.open_session_window(&ids[0]).expect("window");
        }

        app.handle_event(turn_ends(&ids[0])).await;

        assert_eq!(app.session.session_id.as_ref(), Some(&ids[1]));
        assert_eq!(app.session.input, "draft of the second");
        assert_eq!(view(&app, &ids[0]).input, "draft of the first");
        assert_eq!(open(&app), sorted(&ids));
    }
}

/// Lets the notification hook write `<kind>|<session>` lines to `log`.
fn log_notifications(app: &App, log: &Path) {
    let mut config = codemason_config::Config::default();
    config.hooks = vec![serde_json::json!({
        "trigger": "on_notification",
        "command": format!(
            "printf '%s|%s\\n' \"$CODEMASON_NOTIFICATION_KIND\" \"$CODEMASON_SESSION_ID\" >> '{}'",
            log.display()
        ),
    })];
    *app.session_processor.cached_config.lock() =
        Some(codemason_agent::session::processor::CachedConfig {
            config: Arc::new(config),
            file_mtimes: Vec::new(),
            env_overrides_present: false,
            load_error: None,
        });
}

/// The lines of [`log_notifications`] once one names `kind`. The hooks run in
/// the background.
async fn notifications(log: &Path, kind: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut lines = String::new();
    while Instant::now() < deadline && !lines.contains(kind) {
        tokio::time::sleep(Duration::from_millis(20)).await;
        lines = std::fs::read_to_string(log).unwrap_or_default();
    }
    lines
}

/// Whether the session list marks `id` unread after a restart.
fn stored_unread(app: &App, id: &str) -> bool {
    let unread = app.storage.unread_session_ids().expect("unread sessions");
    unread.contains(id)
}

#[tokio::test]
async fn a_focused_window_is_read() {
    let root = crate::scratch_tempdir("windows-read-");
    let dir = project(root.path(), "one");
    let log = root.path().join("hook.log");
    let (mut app, ids) = app_in(&[&dir, &dir]);
    log_notifications(&app, &log);
    for id in &ids {
        app.open_session_window(id).expect("window");
    }
    async fn finish(app: &mut App, id: &str) {
        let entered = app.enter_session(id).expect("enter");
        app.session.is_processing = true;
        app.leave_session(entered);
        app.handle_event(ask_permission(id, "p")).await;
        app.handle_event(turn_ends(id)).await;
    }

    for id in &ids {
        app.note_focused_window(Some(id));
        finish(&mut app, id).await;
        assert!(!view(&app, id).unread);
    }
    app.note_focused_window(None);
    finish(&mut app, &ids[1]).await;
    assert!(view(&app, &ids[1]).unread, "nobody looked at it");
    assert!(stored_unread(&app, &ids[1]));
    app.note_focused_window(Some(&ids[1]));
    assert!(!view(&app, &ids[1]).unread, "it is read now");
    assert!(!stored_unread(&app, &ids[1]), "also in the storage");

    // Only the turn that ended out of focus has a notification.
    let lines = notifications(&log, "finished").await;
    assert_eq!(lines.lines().count(), 1, "{lines}");
    assert!(lines.contains(&ids[1]));
}

#[tokio::test]
async fn a_finished_sub_agent_stays_in_its_window() {
    let root = crate::scratch_tempdir("windows-agent-");
    let dir = project(root.path(), "one");
    let (mut app, ids) = app_in(&[&dir]);
    let parent = &ids[0];
    for child in ["child-with-window", "child-without"] {
        app.storage
            .create_session_with(
                child,
                &dir.to_string_lossy(),
                Some(parent),
                SessionKind::Subagent,
            )
            .expect("store");
        app.active_tasks.push(running_task(parent, child));
        app.switch_to_session(child).expect("select");
        app.session.is_processing = true;
    }
    app.switch_to_session(parent).expect("select the parent");
    let child = "child-with-window";
    app.open_session_window(child).expect("window");

    for id in [child, "child-without"] {
        app.handle_event(Event::SubagentComplete {
            session_id: parent.clone(),
            task_id: format!("task-{id}"),
            child_session_id: id.to_string(),
            summary: "done".to_string(),
            success: true,
            duration_ms: 1,
            finish_reason: "stop".to_string(),
            status: String::new(),
            output_file: None,
        })
        .await;
    }
    assert_eq!(open(&app), sorted(&[parent.clone(), child.to_string()]));
    assert!(!view(&app, child).is_processing);
    assert_eq!(app.session_windows(), [child]);

    // Also when the person selects it and moves away.
    app.switch_to_session(child).expect("select");
    app.switch_to_session(parent).expect("select the parent");
    assert_eq!(app.session_windows(), [child]);

    app.close_session_window(child);
    assert_eq!(open(&app), [parent.as_str()]);
}

fn running_task(parent: &str, child: &str) -> codemason_agent::task::TaskEntry {
    codemason_agent::task::TaskEntry {
        id: format!("task-{child}"),
        parent_session_id: parent.to_string(),
        child_session_id: child.to_string(),
        agent_name: "explore".to_string(),
        task_prompt: "look".to_string(),
        model: None,
        background: true,
        detached: false,
        status: codemason_agent::task::TaskStatus::Running,
        result: None,
        error: None,
        created_at: chrono::Utc::now(),
        completed_at: None,
        reported: false,
        waiter_count: 0,
        output_file: None,
        report_status: codemason_agent::task::ReportStatus::default(),
        time_bound_secs: None,
    }
}

/// A result for the selected session that arrives while another one is
/// current, and one for a session with a window, mark nothing unread.
#[tokio::test]
async fn a_result_for_a_session_on_screen_is_read() {
    let root = crate::scratch_tempdir("windows-report-");
    let dir = project(root.path(), "one");
    let (mut app, ids) = app_in(&[&dir, &dir, &dir]);
    app.open_session_window(&ids[1]).expect("window");
    app.status = "main".to_string();

    // From a parked session to the selected one: its status line is the main
    // window's, and its queue may run commands.
    let hidden = app::with_open_session_for_tests(&mut app, &ids[2], |app| {
        assert!(app.in_background_swap);
        app.status = "dropped".to_string();
        app::with_open_session_for_tests(app, &ids[0], |app| {
            assert!(!app.in_background_swap);
            assert_eq!(app.status, "main");
            app.status = "main, changed".to_string();
        })
        .expect("open");
        app.status.clone()
    });
    assert_eq!(hidden.as_deref(), Some("dropped"));
    assert_eq!(app.status, "main, changed");
    assert_eq!(app.session.session_id.as_ref(), Some(&ids[0]));

    for (id, unread) in ids.iter().zip([false, false, true]) {
        *app.websearch_test_result.lock().expect("slot") = vec![WebsearchReport {
            origin_session: Some(id.clone()),
            status: "done",
            report: "late".to_string(),
        }];
        app.poll_websearch_test_result();
        assert!(transcript(view(&app, id)).contains("late"));
        assert_eq!(view(&app, id).unread, unread);
    }
}

#[tokio::test]
async fn a_window_title_follows_its_session() {
    let root = crate::scratch_tempdir("windows-title-");
    let dir = project(root.path(), "one");
    let (mut app, ids) = app_in(&[&dir, &dir]);
    app.open_session_window(&ids[1]).expect("window");
    let entered = app.enter_session(&ids[1]).expect("enter");
    app.execute_slash_command("/session rename Fix login").await;
    app.leave_session(entered);
    assert_eq!(app.session_window_title(&ids[1]), "codemason - Fix login");
    codemason_app_core::sessions_sidebar_state::refresh_if_dirty(&mut app);
    assert_eq!(app.session_window_title(&ids[1]), "codemason - Fix login");

    app.handle_event(ask_permission(&ids[1], "p")).await;
    assert_eq!(
        app.session_window_title(&ids[1]),
        "codemason - Fix login (answer needed)"
    );
}

/// Drawing and typing enter a session in every frame, so what was read when
/// the window opened is shown, whatever has become of the folder.
#[tokio::test]
async fn entering_reads_nothing() {
    let root = crate::scratch_tempdir("windows-enter-");
    let dirs = ["one", "two"].map(|name| indexed_project(root.path(), name));
    let (mut app, ids) = app_in(&[&dirs[0], &dirs[1]]);
    app.open_session_window(&ids[1]).expect("window");
    for dir in &dirs {
        std::fs::remove_dir_all(dir.join(".codemason/commands")).expect("commands");
        std::fs::write(dir.join(".git/HEAD"), "ref: refs/heads/moved\n").expect("HEAD");
    }

    for _ in 0..2 {
        let entered = app.enter_session(&ids[1]).expect("enter");
        assert_project(&app, &dirs[1], "two", &dirs[0]);
        app.leave_session(entered);
        assert_project(&app, &dirs[0], "one", &dirs[0]);
    }
    shut_down(app);
}

/// A timer of a window whose session is gone would wake the GUI at once, for
/// good, because no poll clears it any more.
#[tokio::test]
async fn a_closed_session_leaves_no_timer() {
    let root = crate::scratch_tempdir("windows-gone-");
    let dir = project(root.path(), "one");
    let arm = |app: &mut App, id: &str| {
        app.open_session_window(id).expect("window");
        let entered = app.enter_session(id).expect("enter");
        app.status = "done".to_string();
        app.arm_status_expiry();
        app.leave_session(entered);
        assert!(app.next_timer_due().is_some());
    };
    let delete = |app: &mut App, id: &str| {
        app.request_delete_session(id).expect("confirmation");
        app.row_action_confirm_accept();
        assert!(!open(app).contains(&id.to_string()), "{}", app.status);
        app.status = "main".to_string();
        app.status_set_at = None;
    };

    // The selected session is closed in the main window.
    let (mut app, ids) = app_in(&[&dir, &dir]);
    arm(&mut app, &ids[0]);
    app.close_focused_session().expect("close");
    assert_eq!(app.next_timer_due(), None, "closed");

    // It is closed in its own window.
    let (mut app, ids) = app_in(&[&dir, &dir]);
    arm(&mut app, &ids[1]);
    let entered = app.enter_session(&ids[1]).expect("enter");
    app.close_focused_session().expect("close");
    app.leave_session(entered);
    assert_eq!(app.next_timer_due(), None, "closed in its window");

    // It is deleted from the session list.
    let (mut app, ids) = app_in(&[&dir, &dir]);
    arm(&mut app, &ids[1]);
    delete(&mut app, &ids[1]);
    assert_eq!(app.next_timer_due(), None, "deleted");

    // It is deleted while it is entered, and while another one is.
    for at in [1, 2] {
        let (mut app, ids) = app_in(&[&dir, &dir, &dir]);
        arm(&mut app, &ids[1]);
        app.open_session_window(&ids[2]).expect("window");
        let entered = app.enter_session(&ids[at]).expect("enter");
        delete(&mut app, &ids[1]);
        app.leave_session(entered);
        assert_eq!(app.next_timer_due(), None, "deleted inside {at}");
        assert_eq!(app.session.session_id.as_ref(), Some(&ids[0]));
        assert_eq!(open(&app), sorted(&[ids[0].clone(), ids[2].clone()]));
        assert_eq!(app.session_windows(), [ids[2].clone()]);
    }

    // Its view goes in any other way while another session is entered.
    let (mut app, ids) = app_in(&[&dir, &dir, &dir]);
    arm(&mut app, &ids[1]);
    app.open_session_window(&ids[2]).expect("window");
    let entered = app.enter_session(&ids[2]).expect("enter");
    let at = app.background.position(&ids[1]).expect("parked");
    app.background.remove(at);
    app.leave_session(entered);
    assert_eq!(app.next_timer_due(), None, "gone");
}

/// The end of a job, delivered as its worker does, and the status it shows.
type EndOfJob = (&'static str, fn(&mut App, &str), &'static str);

const ENDS_OF_JOBS: [EndOfJob; 11] = [
    (
        "[wait] codeindex: reindexing...",
        |app, id| {
            app.code_index_origin_session = Some(id.to_string());
            *app.code_index_bg_result.lock().expect("slot") =
                Some(Ok(("text".to_string(), "codeindex: done".to_string())));
            app.poll_codeindex_bg_result();
        },
        "codeindex: done",
    ),
    (
        "[wait] codeindex: building graph...",
        |app, id| {
            app.code_index_origin_session = Some(id.to_string());
            *app.code_index_bg_result.lock().expect("slot") = Some(Err("broken".to_string()));
            app.poll_codeindex_bg_result();
        },
        "[warn] codeindex: background task failed",
    ),
    (
        "[wait] new: scaffolding demo...",
        |app, id| {
            app.newproj_origin_session = Some(id.to_string());
            *app.newproj_result.lock().expect("slot") = Some(Ok(Default::default()));
            app.poll_newproj_result();
        },
        "new: scaffolded",
    ),
    (
        "[wait] new: scaffolding demo...",
        |app, id| {
            app.newproj_origin_session = Some(id.to_string());
            *app.newproj_result.lock().expect("slot") = Some(Err("broken".to_string()));
            app.poll_newproj_result();
        },
        "new: emission failed",
    ),
    (
        "[wait] bench: running...",
        |app, id| {
            app.active_bench_task_id = Some("bench-1".to_string());
            app.bench_origin_session = Some(id.to_string());
            *app.bench_result.lock().expect("slot") = Some(Ok(codemason_bench::BenchRunOutcome {
                message: "text".to_string(),
                workbook_paths: Vec::new(),
                summaries: Vec::new(),
            }));
            app.poll_pending_bench();
        },
        "bench: done",
    ),
    (
        "[wait] bench: running...",
        |app, id| {
            app.active_bench_task_id = Some("bench-1".to_string());
            app.bench_origin_session = Some(id.to_string());
            *app.bench_result.lock().expect("slot") = Some(Err("broken".to_string()));
            app.poll_pending_bench();
        },
        "[warn] bench failed: broken",
    ),
    (
        "[wait] bench: cancellation requested",
        |app, id| {
            app.active_bench_task_id = Some("bench-1".to_string());
            app.active_bench_started_at = Some(chrono::Utc::now() - chrono::Duration::hours(2));
            app.bench_origin_session = Some(id.to_string());
            app.poll_pending_bench();
        },
        "bench: timed out",
    ),
    (
        "websearch: testing engines...",
        |app, id| {
            let report = WebsearchReport {
                origin_session: Some(id.to_string()),
                status: "websearch: engine test complete",
                report: "text".to_string(),
            };
            app.websearch_test_result.lock().expect("slot").push(report);
            app.poll_websearch_test_result();
        },
        "websearch: engine test complete",
    ),
    (
        "ready",
        |app, id| {
            let report = StoreProbeReport {
                origin_session: Some(id.to_string()),
                report: "text".to_string(),
            };
            app.plugin_store_probe_result
                .lock()
                .expect("slot")
                .push(report);
            app.poll_plugin_store_probe_result();
        },
        "plugins: store check complete",
    ),
    (
        "ready",
        |app, id| {
            use codemason_tools_extended::archdoc::{GovCreateOutcome, GovCreateRunReport};
            app.govcreate_origin_session = Some(id.to_string());
            *app.govcreate_result.lock().expect("slot") = Some(GovCreateRunReport {
                completed: Vec::new(),
                outcome: GovCreateOutcome::StageFailed {
                    stage: "extract",
                    cause: "broken".to_string(),
                },
            });
            app.poll_govcreate_result();
        },
        "spec govcreate: failed",
    ),
    (
        "[wait] spawn: launching explore ...",
        |app, id| {
            // The hook records the current session as the one that asked.
            app::with_open_session_for_tests(app, id, |app| {
                app::seed_spawn_outcome_for_tests(app, Err("broken".to_string()));
            })
            .expect("open");
            app::poll_spawn_result_for_tests(app);
        },
        "[warn] spawn failed: broken",
    ),
];

#[tokio::test]
async fn the_end_of_a_job_is_shown_in_the_window_that_started_it() {
    let root = crate::scratch_tempdir("windows-jobs-");
    let dir = project(root.path(), "one");
    for (running, deliver, ended) in ENDS_OF_JOBS {
        // The job was started in the window, of a parked or the selected one.
        for at in [0, 1] {
            let (mut app, ids) = app_in(&[&dir, &dir]);
            app.open_session_window(&ids[at]).expect("window");
            let entered = app.enter_session(&ids[at]).expect("enter");
            app.status = running.to_string();
            app.leave_session(entered);
            app.status = "main".to_string();
            deliver(&mut app, &ids[at]);
            assert_eq!(app.status, "main", "{ended}");
            assert!(app.status_set_at.is_none(), "{ended}: no timer here");
            let entered = app.enter_session(&ids[at]).expect("enter");
            assert_eq!(app.status, ended);
            let expires = !ended.starts_with("[warn]");
            assert_eq!(app.status_set_at.is_some(), expires, "{ended}");
            app.leave_session(entered);
        }

        // Without a window it is the main window's, whoever is selected.
        for at in [0, 1] {
            let (mut app, ids) = app_in(&[&dir, &dir]);
            app.status = running.to_string();
            deliver(&mut app, &ids[at]);
            assert_eq!(app.status, ended);
        }

        // The window was opened after the job had been started in the main
        // window, which must not wait for good.
        if running.starts_with("[wait]") {
            let (mut app, ids) = app_in(&[&dir, &dir]);
            app.open_session_window(&ids[1]).expect("window");
            app.status = running.to_string();
            deliver(&mut app, &ids[1]);
            assert_eq!(app.status, "ready", "{ended}");
        }
    }
}

#[tokio::test]
async fn the_end_of_a_login_is_shown_in_the_window_that_started_it() {
    let root = crate::scratch_tempdir("windows-login-");
    let dir = project(root.path(), "one");
    let (mut app, ids) = app_in(&[&dir, &dir]);
    app.open_session_window(&ids[1]).expect("window");
    app.status = "main".to_string();
    app.github_login = Some(app::GithubLogin {
        origin_session: Some(ids[1].clone()),
        user_code: "ABCD-1234".to_string(),
        verification_uri: "https://example.invalid/device".to_string(),
        expires_at: Instant::now() + Duration::from_mins(15),
    });
    app.handle_event(Event::GithubDeviceFlowComplete {
        success: false,
        error: Some("denied".to_string()),
    })
    .await;
    assert_eq!(app.status, "main");
    let entered = app.enter_session(&ids[1]).expect("enter");
    assert_eq!(app.status, "GitHub login failed");
    app.leave_session(entered);
}

/// The rows of the open `@` menu.
fn listed(app: &App) -> Vec<String> {
    let menu = app.file_menu.as_ref().expect("the file menu is open");
    menu.matches.iter().map(|e| e.display.clone()).collect()
}

/// Typing in the open `@` browser filters what was read when the folder was
/// entered.
async fn browse(app: &mut App, dir: &Path) {
    std::fs::create_dir(dir.join("sub")).expect("sub");
    std::fs::write(dir.join("sub/old.txt"), "x").expect("file");
    app.session.input.clear();
    app.session.input_cursor = 0;
    type_text(app, "@").await;
    assert_eq!(listed(app), ["file-one.txt", "sub/"]);

    // The project's folder: also after a search in the whole project.
    std::fs::write(dir.join("new.txt"), "x").expect("file");
    type_text(app, "f").await;
    press(app, KeyCode::Backspace).await;
    assert_eq!(listed(app), ["file-one.txt", "sub/"], "read at opening");

    // A folder in it.
    app.file_menu.as_mut().expect("open").selected = 1;
    press(app, KeyCode::Enter).await;
    let of_sub = |app: &App| listed(app).split_off(2);
    assert_eq!(of_sub(app), ["sub/old.txt"]);
    std::fs::write(dir.join("sub/new.txt"), "x").expect("file");
    std::fs::remove_file(dir.join("sub/old.txt")).expect("remove");
    type_text(app, "t").await;
    assert_eq!(of_sub(app), ["sub/old.txt"], "read when it was entered");
    type_text(app, "zz").await;
    assert!(of_sub(app).is_empty(), "the listing is filtered");
    for _ in 0..3 {
        press(app, KeyCode::Backspace).await;
    }
    assert_eq!(of_sub(app), ["sub/old.txt"]);

    // Back in the project's folder, which is entered again.
    app.file_menu.as_mut().expect("open").selected = 1;
    press(app, KeyCode::Enter).await;
    assert_eq!(listed(app), ["file-one.txt", "new.txt", "sub/"]);

    // Closed and opened again.
    std::fs::remove_file(dir.join("new.txt")).expect("remove");
    press(app, KeyCode::Esc).await;
    press(app, KeyCode::Backspace).await;
    type_text(app, "@").await;
    assert_eq!(listed(app), ["file-one.txt", "sub/"]);
    app.file_menu.as_mut().expect("open").selected = 1;
    press(app, KeyCode::Enter).await;
    assert_eq!(of_sub(app), ["sub/new.txt"]);
}

#[tokio::test]
async fn the_file_menu_reads_a_folder_once() {
    for in_window in [false, true] {
        let root = crate::scratch_tempdir("windows-browse-");
        let dir = project(root.path(), "one");
        let (mut app, ids) = app_in(&[&dir, &dir]);
        if in_window {
            app.open_session_window(&ids[1]).expect("window");
            let entered = app.enter_session(&ids[1]).expect("enter");
            browse(&mut app, &dir).await;
            app.leave_session(entered);
        } else {
            browse(&mut app, &dir).await;
        }
    }
}

/// The turn of a window ends and its queue selects another session: nobody
/// looked at the window, so it is unread and the person is told.
#[tokio::test]
async fn a_queued_switch_does_not_hide_the_end_of_the_turn() {
    let root = crate::scratch_tempdir("windows-switch-end-");
    let dir = project(root.path(), "one");
    let log = root.path().join("hook.log");
    let (mut app, ids) = app_in(&[&dir, &dir, &dir]);
    log_notifications(&app, &log);
    app.open_session_window(&ids[1]).expect("window");
    let entered = app.enter_session(&ids[1]).expect("enter");
    app.session.is_processing = true;
    let command = format!("/session switch {}", ids[2]);
    app.session.input_queue.push_back(queued(&command));
    app.leave_session(entered);

    app.handle_event(turn_ends(&ids[1])).await;

    assert_eq!(app.session.session_id.as_ref(), Some(&ids[2]));
    assert!(view(&app, &ids[1]).unread);
    assert!(stored_unread(&app, &ids[1]));
    assert!(!app.session.unread);
    let lines = notifications(&log, "finished").await;
    assert_eq!(lines.trim(), format!("finished|{}", ids[1]));
}

/// Broken agent files are named in the log once for each time they are read,
/// also when only the folder changes and not the project.
#[tokio::test]
async fn broken_agents_are_logged_when_they_are_read() {
    let root = crate::scratch_tempdir("windows-agents-");
    let one = project(root.path(), "one");
    let two = project(root.path(), "two");
    let sub = one.join("sub");
    for (dir, name) in [(&sub, "of-sub"), (&two, "of-two")] {
        let agents = dir.join(".codemason/agents");
        std::fs::create_dir_all(&agents).expect("agents");
        std::fs::write(agents.join(format!("{name}.md")), "no frontmatter").expect("agent");
    }
    let logged = |app: &App, name: &str| {
        let lines = app.log_entries.iter();
        lines.filter(|line| line.message.contains(name)).count()
    };

    // The same project, another folder.
    let (mut app, ids) = app_in(&[&one, &one]);
    app.storage
        .create_session("in-sub", &sub.to_string_lossy())
        .expect("store");
    app.switch_to_session("in-sub").expect("open it");
    assert_eq!(logged(&app, "of-sub"), 1);
    // A session of another project that was not open is read once, too.
    app.storage
        .create_session("in-two", &two.to_string_lossy())
        .expect("store");
    app.switch_to_session("in-two").expect("open it");
    assert_eq!(logged(&app, "of-two"), 1);

    // For a window they are read when it opens, and not again on a switch.
    let (mut app, _) = app_in(&[&one, &two]);
    let before = logged(&app, "of-two");
    let id = app
        .background
        .iter()
        .next()
        .and_then(|v| v.session_id.clone());
    let id = id.expect("the session in two");
    app.open_session_window(&id).expect("window");
    assert_eq!(logged(&app, "of-two"), before + 1);
    app.switch_to_session(&id).expect("select");
    assert_eq!(logged(&app, "of-two"), before + 1);
    drop(ids);
}

/// The GUI asks for the title in every frame, also while the session list
/// waits to be read again.
#[tokio::test]
async fn a_window_title_is_not_read_for_each_frame() {
    let root = crate::scratch_tempdir("windows-title-read-");
    let dir = project(root.path(), "one");
    let (mut app, ids) = app_in(&[&dir, &dir]);
    app.open_session_window(&ids[1]).expect("window");
    let entered = app.enter_session(&ids[1]).expect("enter");
    app.execute_slash_command("/name Fix login").await;
    app.leave_session(entered);
    assert_eq!(app.session_window_title(&ids[1]), "codemason - Fix login");

    app.sidebar.dirty = true;
    app.storage
        .update_session(&ids[1], "Changed elsewhere")
        .expect("store");
    assert_eq!(app.session_window_title(&ids[1]), "codemason - Fix login");
    codemason_app_core::sessions_sidebar_state::refresh_if_dirty(&mut app);
    assert_eq!(
        app.session_window_title(&ids[1]),
        "codemason - Changed elsewhere"
    );
}

/// The first prompt gives a session its title, and its window too.
#[tokio::test]
async fn a_window_shows_the_title_of_the_first_prompt() {
    let root = crate::scratch_tempdir("windows-title-first-");
    let dir = project(root.path(), "one");
    let (mut app, ids) = app_in(&[&dir, &dir]);
    app.open_session_window(&ids[1]).expect("window");
    let entered = app.enter_session(&ids[1]).expect("enter");
    let message = codemason_agent::message::Message::user_text(&ids[1], "Fix login");
    app.session.messages.push(message);
    app.leave_session(entered);
    app.handle_event(turn_ends(&ids[1])).await;
    assert_eq!(app.session_window_title(&ids[1]), "codemason - Fix login");
}

/// `/reload skills` says what it did: the list of the `/` menu is read again.
#[tokio::test]
async fn reload_skills_does_not_deny_the_list_it_cleared() {
    let root = crate::scratch_tempdir("windows-reload-text-");
    let dir = project(root.path(), "one");
    let (mut app, _) = app_in(&[&dir]);
    type_text(&mut app, "/").await;
    app.execute_slash_command("/reload skills").await;
    let text = transcript(&app.session);
    assert!(text.contains("[ok] Skills"), "{text}");
    assert!(!text.contains("no cache"), "{text}");
}
