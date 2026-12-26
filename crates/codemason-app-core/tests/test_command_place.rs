//! In which window a command acts (`app/command_place.rs`): the place of every
//! command and action, and what the main window does when the window of a
//! session asks it to.

use std::collections::BTreeSet;
use std::path::Path;

use codemason_app_core::app::{
    App, CommandPlace, MainOutcome, PLACED_COMMANDS, PlacedCommand, SLASH_COMMANDS,
};
use codemason_app_core::shortcuts::{action_catalog, action_place};

use crate::term_events::{CrosstermAppExt, KeyCode, KeyEvent, KeyModifiers};

#[path = "support/mod.rs"]
mod support;
#[path = "window_support/mod.rs"]
mod window_support;

use window_support::{
    app_in, one_pass, open, press, project, queued, run_main_requests, sorted, transcript,
    turn_ends, type_text, view,
};

/// The commands that act on the whole app, whatever follows them.
const APP_COMMANDS: &str = "about alog automation backend config connectors cron db doctor exit gcf \
     github gitlab help i18n mcp mouse plugins provider provider_reset quit reload router \
     sandboxes security security-analyzer stats status theme thinking-display update verbosity \
     webapi websearch yolo editlog";

/// The commands of which only some forms leave the window, with these forms.
const SPLIT_COMMANDS: &[(&str, CommandPlace, &str)] = &[
    (
        "session",
        CommandPlace::Selects,
        "new switch close fork archive delete",
    ),
    ("workflow", CommandPlace::Panel, "view edit new run"),
    ("memory", CommandPlace::Panel, "show"),
    ("init", CommandPlace::App, "config"),
    ("drift", CommandPlace::App, "on off export"),
    ("review", CommandPlace::App, "on off model"),
    ("project", CommandPlace::App, "list add prune remove"),
];

/// The commands that open a panel when nothing follows them.
const PANEL_ALONE: [&str; 3] = ["log", "task", "memory"];

fn placed(name: &str) -> &'static PlacedCommand {
    PLACED_COMMANDS
        .iter()
        .find(|command| command.name == name)
        .unwrap_or_else(|| panic!("/{name} has no place"))
}

/// The subcommands that the first `match` after `function` in `source` has an
/// arm for.
fn arms(source: &str, function: &str) -> BTreeSet<String> {
    let body = source.split_once(function).expect("the function").1;
    let body = body.split_once("other =>").expect("the last arm").0;
    body.lines()
        .map(str::trim)
        .filter(|line| line.starts_with('"') || line.starts_with("| \""))
        .filter_map(|line| line.split_once("=>"))
        .flat_map(|(pattern, _)| {
            let names = pattern.split(" if ").next().unwrap_or_default();
            names.split('"').skip(1).step_by(2)
        })
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect()
}

/// Run `line` in the window of `id`, then what it asks the main window for.
async fn run_in_window(app: &mut App, id: &str, line: &str) -> Vec<MainOutcome> {
    let entered = app.enter_session(id).expect("enter");
    app.execute_slash_command(line).await;
    app.leave_session(entered);
    run_main_requests(app).await
}

async fn press_in_window(app: &mut App, id: &str, code: KeyCode, mods: KeyModifiers) {
    let entered = app.enter_session(id).expect("enter");
    app.handle_key_event(KeyEvent::new(code, mods)).await;
    app.leave_session(entered);
}

fn selected(app: &App) -> &str {
    app.session.session_id.as_deref().expect("a session")
}

/// The status line of the window of `id`.
fn window_status(app: &mut App, id: &str) -> String {
    let entered = app.enter_session(id).expect("enter");
    let status = app.status.clone();
    app.leave_session(entered);
    status
}

fn two_windows_app(root: &Path, count: usize) -> (Box<App>, Vec<String>) {
    let dir = project(root, "one");
    let (mut app, ids) = app_in(&vec![dir.as_path(); count]);
    app.open_session_window(&ids[1]).expect("window");
    (app, ids)
}

#[tokio::test]
async fn every_command_has_a_place() {
    let commands: BTreeSet<&str> = SLASH_COMMANDS
        .iter()
        .map(|command| command.trigger)
        .chain(["compress", "security-analyzer"])
        .collect();
    let named: BTreeSet<&str> = PLACED_COMMANDS.iter().map(|command| command.name).collect();
    assert_eq!(named, commands);
    assert_eq!(PLACED_COMMANDS.len(), named.len(), "each one once");

    let app = support::make_app();
    let whole_app: BTreeSet<&str> = APP_COMMANDS.split_whitespace().collect();
    assert!(whole_app.is_subset(&commands));
    for name in commands {
        let alone = app.command_place(&format!("/{name}"));
        let other = app.command_place(&format!("/{name}  no-such-word x"));
        if whole_app.contains(name) {
            assert_eq!([alone, other], [CommandPlace::App; 2], "/{name}");
            continue;
        }
        let expected = if PANEL_ALONE.contains(&name) {
            CommandPlace::Panel
        } else {
            CommandPlace::Session
        };
        assert_eq!([alone, other], [expected, CommandPlace::Session], "/{name}");
    }
    for (name, place, subcommands) in SPLIT_COMMANDS {
        for sub in subcommands.split_whitespace() {
            assert_eq!(app.command_place(&format!("/{name} {sub}")), *place);
            assert_eq!(app.command_place(&format!("/{name} {sub} x")), *place);
        }
    }
    for line in [
        "/log clear panics",
        "/memory clear",
        "/project rename new",
        "/drift label",
        "/some-skill new",
        "!session new",
        "a prompt",
        "",
    ] {
        assert_eq!(app.command_place(line), CommandPlace::Session, "{line}");
    }
    assert_eq!(app.command_place("/workflow VIEW"), CommandPlace::Panel);
}

#[test]
fn every_session_and_workflow_subcommand_has_a_place() {
    let sources = [
        (
            "session",
            include_str!("../src/app/sessions.rs"),
            "fn handle_session_command(",
        ),
        (
            "workflow",
            include_str!("../src/app/slash/workflow.rs"),
            "fn handle_workflow_command(",
        ),
    ];
    for (name, source, function) in sources {
        let in_code = arms(source, function);
        assert!(in_code.contains("new"), "the arms are found: {in_code:?}");
        let subcommands = placed(name).subcommands.expect("subcommands");
        let in_table: BTreeSet<String> = subcommands
            .iter()
            .map(|(sub, _)| (*sub).to_string())
            .collect();
        assert_eq!(in_table, in_code, "/{name}");
        let (_, place, elsewhere) = SPLIT_COMMANDS
            .iter()
            .find(|command| command.0 == name)
            .expect("expected places");
        for (sub, actual) in subcommands {
            let expected = if elsewhere.split_whitespace().any(|other| other == *sub) {
                *place
            } else {
                CommandPlace::Session
            };
            assert_eq!(*actual, expected, "/{name} {sub}");
        }
    }
}

#[test]
fn every_action_has_a_place() {
    let expected = [
        (CommandPlace::Selects, "session.new picker.session"),
        (
            CommandPlace::Panel,
            "panel.log panel.tasks panel.memory panel.context panel.autofix workflow.edit \
             workflow.view view.workflow window.workflow window.diff window.context \
             window.autofix window.log window.tasks window.memory",
        ),
        (
            CommandPlace::App,
            "mode.yolo mode.edit_log mode.gcf app.quit",
        ),
        (
            CommandPlace::Session,
            "queue.menu mode.autopilot attach.image teammate.next teammate.prev palette.show \
             picker.model picker.agent model.cycle_recent session.undo session.redo \
             prompt.editor view.transcript window.bring_back help.shortcuts",
        ),
        // Alt+S, which the second table names by its key.
        (CommandPlace::Selects, "panel.sessions"),
    ];
    let mut named = BTreeSet::new();
    for (place, ids) in expected {
        for id in ids.split_whitespace() {
            assert_eq!(action_place(id), place, "{id}");
            assert!(named.insert(id), "{id} twice");
        }
    }
    let catalog: BTreeSet<&str> = action_catalog().iter().map(|action| action.id).collect();
    assert_eq!(named, catalog);
}

#[tokio::test]
async fn a_user_command_named_session_runs_in_the_window() {
    let root = crate::scratch_tempdir("place-user-");
    let (mut app, ids) = two_windows_app(root.path(), 2);
    let entered = app.enter_session(&ids[1]).expect("enter");
    let mut command = app.user_commands[0].clone();
    command.name = "session".to_string();
    app.user_commands.push(command);
    assert_eq!(app.command_place("/session new"), CommandPlace::Session);
    app.execute_slash_command("/session new").await;
    assert!(app.session.is_processing, "it is a turn");
    app.leave_session(entered);

    assert!(app.take_main_requests().is_empty());
    assert_eq!(open(&app), sorted(&ids), "no new session");
    assert!(transcript(view(&app, &ids[1])).contains("/session new"));
    assert!(app.session.messages.is_empty());
}

#[tokio::test]
async fn session_new_from_a_window_takes_its_model_and_folder() {
    let root = crate::scratch_tempdir("place-new-");
    let (one, two) = (project(root.path(), "one"), project(root.path(), "two"));
    let (mut app, ids) = app_in(&[&one, &two]);
    app.session.input = "draft of the main window".to_string();
    app.open_session_window(&ids[1]).expect("window");

    let entered = app.enter_session(&ids[1]).expect("enter");
    app.session.selected_model = Some("model-of-the-window".to_string());
    app.session.agent_name = "agent-of-the-window".to_string();
    type_text(&mut app, "/session new").await;
    press(&mut app, KeyCode::Enter).await;
    assert_eq!(app.session.input, "", "the command has left the prompt");
    assert!(app.slash_menu.is_none());
    type_text(&mut app, "next").await;
    app.leave_session(entered);
    assert_eq!(selected(&app), ids[0], "nothing happens before the request");

    codemason_app_core::app::add_to_history_for_tests(&mut app, "typed since");
    let history = app.input_history.clone();
    assert_eq!(run_main_requests(&mut app).await, [MainOutcome::Shown]);
    assert!(!ids.contains(&selected(&app).to_string()), "a new session");
    assert_eq!(app.cwd_path, two);
    assert_eq!(app.session.directory, two);
    assert_eq!(
        app.session.selected_model.as_deref(),
        Some("model-of-the-window")
    );
    assert_eq!(app.session.agent_name, "agent-of-the-window");
    assert_eq!(app.input_history, history, "in the history once");
    assert_eq!(view(&app, &ids[1]).input, "next");
    assert_eq!(view(&app, &ids[0]).input, "draft of the main window");
    assert_eq!(app.session_windows(), [ids[1].clone()]);
    assert_eq!(open(&app).len(), 3);
}

#[tokio::test]
async fn a_switch_without_a_match_changes_no_selection() {
    let root = crate::scratch_tempdir("place-nomatch-");
    let (one, two) = (project(root.path(), "one"), project(root.path(), "two"));
    let (mut app, ids) = app_in(&[&one, &two]);
    app.open_session_window(&ids[1]).expect("window");
    app.status = "of the main window".to_string();
    // The setup has selected a session.
    app.take_transcript_request();

    let outcomes = run_in_window(&mut app, &ids[1], "/session switch no-such").await;
    assert_eq!(outcomes, [MainOutcome::Unchanged]);
    assert_eq!(selected(&app), ids[0]);
    assert_eq!(app.cwd_path, one);
    assert_eq!(app.status, "of the main window");
    assert!(app.take_transcript_request().is_none());
    let message = window_status(&mut app, &ids[1]);
    assert!(
        message.contains("no session matches `no-such`"),
        "{message}"
    );

    // Its own session is in the window already.
    let line = format!("/session switch {}", ids[1]);
    let outcomes = run_in_window(&mut app, &ids[1], &line).await;
    assert_eq!(outcomes, [MainOutcome::Unchanged]);
    assert_eq!(selected(&app), ids[0]);
    assert!(app.take_transcript_request().is_none());

    // One that matches is selected, and the window keeps its session.
    let line = format!("/session switch {}", ids[0]);
    app.switch_to_session(&ids[1]).expect("select the window's");
    let outcomes = run_in_window(&mut app, &ids[1], &line).await;
    assert_eq!(outcomes, [MainOutcome::Shown]);
    assert_eq!(selected(&app), ids[0]);
    assert!(app.has_session_window(&ids[1]));
}

#[tokio::test]
async fn closing_from_a_window_closes_that_session() {
    let root = crate::scratch_tempdir("place-close-");
    for line in ["/session close", "/session archive"] {
        let (mut app, ids) = two_windows_app(root.path(), 3);
        let outcomes = run_in_window(&mut app, &ids[1], line).await;
        assert_eq!(outcomes, [MainOutcome::Done], "{line}");
        assert_eq!(selected(&app), ids[0]);
        assert_eq!(open(&app), sorted(&[ids[0].clone(), ids[2].clone()]));
        assert_eq!(app.session_windows(), [] as [String; 0]);
    }
}

/// A request that comes too late does not open the session again.
#[tokio::test]
async fn a_request_of_a_closed_session_is_dropped() {
    let root = crate::scratch_tempdir("place-closed-");
    let (mut app, ids) = two_windows_app(root.path(), 2);
    app.show_log = false;
    let entered = app.enter_session(&ids[1]).expect("enter");
    app.execute_slash_command("/log").await;
    app.close_focused_session().expect("close");
    app.leave_session(entered);
    assert_eq!(run_main_requests(&mut app).await, [MainOutcome::Unchanged]);
    assert_eq!(open(&app), [ids[0].as_str()]);
    assert!(!app.show_log);
}

/// The question is in the main window, which goes on showing its session.
#[tokio::test]
async fn deleting_from_a_window_asks_in_the_main_window() {
    let root = crate::scratch_tempdir("place-delete-");
    let (mut app, ids) = two_windows_app(root.path(), 2);
    let line = format!("/session delete {}", ids[1]);
    let outcomes = run_in_window(&mut app, &ids[1], &line).await;
    assert_eq!(outcomes, [MainOutcome::Shown]);
    assert!(app.row_action_confirm_open());
    assert_eq!(selected(&app), ids[0]);
}

#[tokio::test]
async fn a_queued_switch_runs_in_the_main_window() {
    let root = crate::scratch_tempdir("place-queue-");
    let (mut app, ids) = two_windows_app(root.path(), 3);
    let entered = app.enter_session(&ids[1]).expect("enter");
    app.session.is_processing = true;
    app.session.input = "a draft".to_string();
    let command = format!("/session switch {}", ids[2]);
    app.session.input_queue.push_back(queued(&command));
    app.session.input_queue.push_back(queued("/about"));
    app.leave_session(entered);

    app.handle_event(turn_ends(&ids[1])).await;
    one_pass(&mut app).await;
    assert_eq!(selected(&app), ids[0], "not before the main window does it");
    let waiting = |app: &App| view(app, &ids[1]).input_queue.len();
    assert_eq!(waiting(&app), 1, "what follows waits for it");

    assert_eq!(run_main_requests(&mut app).await, [MainOutcome::Shown]);
    assert_eq!(selected(&app), ids[2]);
    assert_eq!(view(&app, &ids[1]).input, "a draft");
    one_pass(&mut app).await;
    assert_eq!(waiting(&app), 0);
    assert!(transcript(view(&app, &ids[1])).contains("From: /about"));
    assert!(app.session.messages.is_empty());
}

#[tokio::test]
async fn a_panel_opens_in_the_main_window_for_the_session_of_the_window() {
    let root = crate::scratch_tempdir("place-panel-");
    type IsShown = fn(&App) -> bool;
    let commands: [(&str, IsShown); 5] = [
        ("/log", |app| app.show_log),
        ("/task", |app| app.show_tasks_panel),
        ("/memory", |app| app.show_memory),
        ("/workflow view", App::is_workflow_tab_wanted),
        ("/workflow edit", App::is_workflow_tab_wanted),
    ];
    for (line, is_shown) in commands {
        let (mut app, ids) = two_windows_app(root.path(), 2);
        app.show_log = false;
        let entered = app.enter_session(&ids[1]).expect("enter");
        app.execute_slash_command(line).await;
        // Typed before the main window does it.
        app.session.input = "a draft".to_string();
        app.session.unread = true;
        app.leave_session(entered);
        assert!(!is_shown(&app) && selected(&app) == ids[0], "{line}");
        assert_eq!(
            run_main_requests(&mut app).await,
            [MainOutcome::Shown],
            "{line}"
        );
        assert!(is_shown(&app), "{line}");
        assert_eq!(selected(&app), ids[1], "{line}");
        assert_eq!(app.session.input, "a draft", "{line}");
        assert!(app.session.unread, "nobody has looked at the window");
    }
}

/// A command that opens nothing leaves the main window as it was, and says so
/// in the window.
#[tokio::test]
async fn a_panel_command_that_fails_changes_no_selection() {
    let root = crate::scratch_tempdir("place-panel-fails-");
    let (mut app, ids) = two_windows_app(root.path(), 2);
    let outcomes = run_in_window(&mut app, &ids[1], "/workflow run no-such").await;
    assert_eq!(outcomes, [MainOutcome::Unchanged]);
    assert_eq!(selected(&app), ids[0]);
    assert!(app.session.messages.is_empty());
    assert!(transcript(view(&app, &ids[1])).contains("From: /workflow"));
    assert_eq!(window_status(&mut app, &ids[1]), "workflow: error");
}

#[tokio::test]
async fn the_keys_of_the_panels_act_in_the_main_window() {
    let root = crate::scratch_tempdir("place-panel-keys-");
    for (key, action) in [
        ('l', "panel.log"),
        ('i', "panel.tasks"),
        ('m', "panel.memory"),
        ('c', "panel.context"),
        ('x', "panel.autofix"),
    ] {
        for from_palette in [false, true] {
            let (mut app, ids) = two_windows_app(root.path(), 2);
            app.show_log = false;
            app.set_context_panel_shown(false);
            app.set_autofix_panel_shown(false);
            let shown = |app: &App| {
                [
                    app.show_log,
                    app.show_tasks_panel,
                    app.show_memory,
                    app.show_context_panel,
                    app.show_autofix_panel,
                ]
                .into_iter()
                .filter(|shown| *shown)
                .count()
            };
            let ask = async |app: &mut App| {
                if from_palette {
                    let entered = app.enter_session(&ids[1]).expect("enter");
                    app.run_palette_entry(&format!("action:{action}")).await;
                    app.leave_session(entered);
                } else {
                    press_in_window(app, &ids[1], KeyCode::Char(key), KeyModifiers::ALT).await;
                }
            };
            ask(&mut app).await;
            assert_eq!(shown(&app), 0, "{action}");
            assert_eq!(run_main_requests(&mut app).await, [MainOutcome::Shown]);
            assert_eq!(shown(&app), 1, "{action}");
            assert_eq!(selected(&app), ids[1]);

            // As if it was typed there: the second one closes the panel.
            ask(&mut app).await;
            assert_eq!(run_main_requests(&mut app).await, [MainOutcome::Done]);
            assert_eq!(shown(&app), 0, "{action}");
        }
    }
}

#[tokio::test]
async fn the_keys_that_select_do_not_select_the_session_of_the_window() {
    let root = crate::scratch_tempdir("place-keys-");
    let (one, two) = (project(root.path(), "one"), project(root.path(), "two"));
    let ctrl = KeyModifiers::CONTROL;
    let alt = KeyModifiers::ALT;
    for (code, mods) in [
        (KeyCode::Char('n'), ctrl),
        (KeyCode::Up, ctrl),
        (KeyCode::Down, ctrl),
        (KeyCode::Char('r'), alt),
    ] {
        let (mut app, ids) = app_in(&[&one, &two, &one]);
        app.open_session_window(&ids[1]).expect("window");
        // What the key does in the main window. Cycling follows the list, in
        // which the next one of the window's session is another one.
        let expected = match code {
            KeyCode::Up | KeyCode::Down => {
                app.handle_key_event(KeyEvent::new(code, mods)).await;
                let id = selected(&app).to_string();
                app.switch_to_session(&ids[0]).expect("back");
                Some(id)
            }
            KeyCode::Char('r') => Some(ids[2].clone()),
            _ => None,
        };

        press_in_window(&mut app, &ids[1], code, mods).await;
        assert_eq!(selected(&app), ids[0], "{code:?}");
        assert_eq!(run_main_requests(&mut app).await, [MainOutcome::Shown]);
        match expected {
            Some(id) => assert_eq!(selected(&app), id, "{code:?}"),
            None => {
                assert_eq!(open(&app).len(), 4);
                assert_eq!(app.cwd_path, one, "the folder of the main window");
            }
        }
    }
}

#[tokio::test]
async fn the_session_list_opens_in_the_main_window() {
    let root = crate::scratch_tempdir("place-list-");
    let (mut app, ids) = two_windows_app(root.path(), 2);
    app.sidebar.visible = false;
    let alt_s = (KeyCode::Char('s'), KeyModifiers::ALT);
    press_in_window(&mut app, &ids[1], alt_s.0, alt_s.1).await;
    assert!(!app.sidebar.visible);
    assert_eq!(run_main_requests(&mut app).await, [MainOutcome::Shown]);
    assert!(app.sidebar.visible && app.sidebar.focused);
    assert_eq!(selected(&app), ids[0]);

    // The list has the keyboard of the main window, not that of the others.
    let entered = app.enter_session(&ids[1]).expect("enter");
    type_text(&mut app, "van").await;
    app.leave_session(entered);
    assert_eq!(view(&app, &ids[1]).input, "van");

    press_in_window(&mut app, &ids[1], alt_s.0, alt_s.1).await;
    assert_eq!(run_main_requests(&mut app).await, [MainOutcome::Done]);
    assert!(!app.sidebar.visible);
}

/// The palette is in the window; what it selects is in the main one.
#[tokio::test]
async fn the_palette_selects_in_the_main_window() {
    let root = crate::scratch_tempdir("place-palette-");
    let (mut app, ids) = two_windows_app(root.path(), 3);
    let entered = app.enter_session(&ids[1]).expect("enter");
    app.run_palette_entry(&format!("session:{}", ids[2])).await;
    assert_eq!(selected(&app), ids[1], "the window keeps its session");
    app.leave_session(entered);
    assert_eq!(run_main_requests(&mut app).await, [MainOutcome::Shown]);
    assert_eq!(selected(&app), ids[2]);

    for (action, session) in [
        ("picker.session", &ids[2]),
        ("workflow.view", &ids[1]),
        ("view.workflow", &ids[1]),
    ] {
        app.switch_to_session(&ids[2]).expect("select");
        let entered = app.enter_session(&ids[1]).expect("enter");
        assert!(app.run_action(action).await, "{action}");
        assert!(app.palette.is_none() && !app.is_workflow_tab_wanted());
        app.leave_session(entered);
        assert_eq!(run_main_requests(&mut app).await, [MainOutcome::Shown]);
        assert_eq!(selected(&app), session, "{action}");
        match action {
            "picker.session" => assert!(app.palette.take().is_some()),
            "workflow.view" => assert!(app.take_workflow_tab_request().is_some()),
            // Only the frontend can do this one.
            _ => assert_eq!(app.take_frontend_action().as_deref(), Some(action)),
        }
    }

    // The others run in the window.
    let entered = app.enter_session(&ids[1]).expect("enter");
    assert!(app.run_action("palette.show").await);
    assert!(!app.run_action("view.transcript").await);
    app.leave_session(entered);
    assert!(app.palette.is_some());
    assert!(app.take_main_requests().is_empty());
}

#[tokio::test]
async fn other_commands_and_the_main_window_ask_for_nothing() {
    let root = crate::scratch_tempdir("place-at-once-");
    let (mut app, ids) = two_windows_app(root.path(), 2);
    let entered = app.enter_session(&ids[1]).expect("enter");
    for line in ["/about", "/session list", "/session new-ish"] {
        app.execute_slash_command(line).await;
    }
    app.leave_session(entered);
    let text = transcript(view(&app, &ids[1]));
    assert!(text.contains("From: /about") && text.contains("session list"));
    assert!(app.take_main_requests().is_empty());

    app.show_log = false;
    app.execute_slash_command("/log").await;
    assert!(app.show_log);
    app.execute_slash_command("/session new").await;
    assert_eq!(open(&app).len(), 3);
    assert!(app.take_main_requests().is_empty());
}
