//! In which window a command acts (`app/command_place.rs`): the place of every
//! command and action, and what the main window does when the window of a
//! session asks it to.

use std::collections::BTreeSet;
use std::path::Path;

use codemason_app_core::app::{
    App, CommandPlace, FileMenuState, MainOutcome, PLACED_COMMANDS, PlacedCommand, SLASH_COMMANDS,
    SelectionPane, SessionView, SlashMenuState, TextSelection,
};
use codemason_app_core::shortcuts::{action_catalog, action_place};
use codemason_app_core::status_text;
use codemason_storage::SessionKind;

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
const APP_COMMANDS: &str = "about alog backend config connectors db doctor exit gcf \
     github gitlab help i18n mcp mouse plugins provider provider_reset quit reload router \
     sandboxes scheduled security security-analyzer stats status theme thinking-display update verbosity \
     webapi websearch yolo editlog";

/// The commands of which only some forms leave the window, with these forms.
const SPLIT_COMMANDS: &[(&str, CommandPlace, &str)] = &[
    (
        "session",
        CommandPlace::Selects,
        "new switch close fork archive delete",
    ),
    ("workflow", CommandPlace::Panel, "view edit new run answer"),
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
///
/// The arms are found by the indentation that rustfmt gives all of them; a
/// string in the code of an arm is further in.
fn arms(source: &str, function: &str) -> BTreeSet<String> {
    let body = source.split_once(function).expect("the function").1;
    let body = body.split_once("other =>").expect("the last arm").0;
    let indent = |line: &str| line.len() - line.trim_start().len();
    let starts_arm = |line: &str| line.trim_start().starts_with('"');
    let of_arms = body.lines().find(|line| starts_arm(line)).map(indent);
    let mut names = BTreeSet::new();
    let mut in_pattern = false;
    for line in body.lines() {
        in_pattern |= starts_arm(line) && Some(indent(line)) == of_arms;
        if !in_pattern {
            continue;
        }
        let (pattern, code) = line
            .split_once("=>")
            .map_or((line, None), |(pattern, code)| (pattern, Some(code)));
        let before_guard = format!(" {}", pattern.trim());
        let before_guard = before_guard.split(" if ").next().unwrap_or_default();
        names.extend(
            before_guard
                .split('"')
                .skip(1)
                .step_by(2)
                .map(str::to_string),
        );
        in_pattern = code.is_none();
    }
    names.remove("");
    names
}

/// As rustfmt writes patterns that are too long for one line.
#[test]
fn a_wrapped_pattern_is_read_as_a_whole() {
    let source = r#"
fn handle(sub: &str) {
    match sub {
        "" | "list" => list(),
        "first"
        | "second"
        | "third" => {
            say(
                "not an arm",
            );
        }
        "fourth"
            if rest == "guard" =>
        {
            run()
        }
        "fifth" if rest == "guard" => run(),
        other => unknown(other),
    }
}
"#;
    let expected = ["fifth", "first", "fourth", "list", "second", "third"];
    assert_eq!(
        arms(source, "fn handle("),
        expected.map(str::to_string).into()
    );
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
             workflow.view view.workflow window.workflow window.diff window.sessions \
             window.context window.autofix window.log window.tasks window.memory \
             view.session_map window.session_map",
        ),
        (
            CommandPlace::App,
            "mode.yolo mode.edit_log mode.gcf app.quit",
        ),
        (
            CommandPlace::Session,
            "queue.menu mode.autopilot attach.image teammate.next teammate.prev palette.show \
             picker.model picker.agent model.cycle_recent session.undo session.redo \
             prompt.editor view.transcript window.transcript window.bring_back help.shortcuts",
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
        message.contains(&status_text::session_unmatched("no-such")),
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

/// The selection would be that of the window, so nothing is done.
#[tokio::test]
async fn a_request_is_not_run_while_a_session_is_entered() {
    let root = crate::scratch_tempdir("place-entered-");
    let (mut app, ids) = two_windows_app(root.path(), 3);
    app.open_session_window(&ids[2]).expect("window");
    app.show_log = false;
    let order = parked(&app);
    let asking = app.enter_session(&ids[1]).expect("enter");
    assert!(app.run_action("window.log").await);
    app.execute_slash_command("/log").await;
    app.leave_session(asking);
    let requests = app.take_main_requests();
    assert_eq!(requests.len(), 2);

    // Another window is being drawn.
    let entered = app.enter_session(&ids[2]).expect("enter");
    let status = app.status.clone();
    for request in requests {
        let outcome = app.run_main_request(request).await;
        assert_eq!(outcome, MainOutcome::Unchanged);
        assert_eq!(selected(&app), ids[2], "still entered");
        assert_eq!(app.status, status);
    }
    app.leave_session(entered);
    assert!(app.take_main_requests().is_empty(), "nothing asks again");
    assert_eq!(app.take_frontend_action(), None);
    assert_eq!(selected(&app), ids[0]);
    assert_eq!(parked(&app), order);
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
    assert_eq!(
        window_status(&mut app, &ids[1]),
        status_text::WORKFLOW_ERROR
    );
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

            // It is not typed there: a person who cannot see that the panel is
            // shown already does not mean to hide it.
            app.switch_to_session(&ids[0]).expect("select");
            ask(&mut app).await;
            assert_eq!(run_main_requests(&mut app).await, [MainOutcome::Shown]);
            assert_eq!(shown(&app), 1, "{action}");
            assert_eq!(selected(&app), ids[1], "{action}");

            // In the main window the key hides it.
            let key = KeyEvent::new(KeyCode::Char(key), KeyModifiers::ALT);
            app.handle_key_event(key).await;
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

    // From a window it is never hidden, only by the key in the main window.
    press_in_window(&mut app, &ids[1], alt_s.0, alt_s.1).await;
    assert_eq!(run_main_requests(&mut app).await, [MainOutcome::Shown]);
    assert!(app.sidebar.visible && app.sidebar.focused);
    app.handle_key_event(KeyEvent::new(alt_s.0, alt_s.1)).await;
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

/// The parked sessions, the one `Alt+R` selects first.
fn parked(app: &App) -> Vec<Option<String>> {
    app.background
        .iter()
        .map(|view| view.session_id.clone())
        .collect()
}

/// A git repository with one commit.
fn repository(root: &Path) -> std::path::PathBuf {
    let dir = root.join("repo");
    std::fs::create_dir_all(&dir).expect("repo");
    std::fs::write(dir.join("README.md"), "fixture\n").expect("write");
    for args in [
        &["init", "--quiet", "--initial-branch=main"][..],
        &["add", "README.md"],
        &["commit", "--quiet", "-m", "initial"],
    ] {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(&dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?}");
    }
    dir.canonicalize().expect("canonical")
}

/// Wait until the worktrees that are being made are done.
async fn branch_sessions(app: &mut App, done: impl Fn(&App) -> bool) {
    for _ in 0..1000 {
        app.poll_pending_project_sessions();
        if done(app) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("no session and no failure; status: {}", app.status);
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn a_branch_session_from_a_window_takes_its_model_and_agent() {
    let _env = crate::global_env_lock();
    let root = crate::scratch_tempdir("place-branch-");
    let (one, repo) = (project(root.path(), "one"), repository(root.path()));
    let (mut app, ids) = app_in(&[&one, &repo]);
    let real_root = root.path().canonicalize().expect("root");
    support::allow_session_root(&app, &real_root);
    app.worktree_root = Some(real_root.join("trees"));
    app.open_session_window(&ids[1]).expect("window");
    app.session.selected_model = Some("model-of-the-main-window".to_string());
    let entered = app.enter_session(&ids[1]).expect("enter");
    app.session.selected_model = Some("model-of-the-window".to_string());
    app.session.selected_model_ctx_window = Some(4321);
    app.session.agent_name = "agent-of-the-window".to_string();
    app.leave_session(entered);

    let outcomes = run_in_window(&mut app, &ids[1], "/session new --branch topic").await;
    assert_eq!(outcomes, [MainOutcome::Unchanged]);
    assert_eq!(selected(&app), ids[0]);
    let message = window_status(&mut app, &ids[1]);
    assert!(message.contains("`topic`"), "it has started: {message}");
    assert_eq!(app.status, "ready");

    branch_sessions(&mut app, |app| open(app).len() == 3).await;
    assert!(!ids.contains(&selected(&app).to_string()));
    let model = app.session.selected_model.as_deref();
    assert_eq!(model, Some("model-of-the-window"));
    assert_eq!(app.session.selected_model_ctx_window, Some(4321));
    assert_eq!(app.session.agent_name, "agent-of-the-window");
    assert!(app.session.directory.starts_with(real_root.join("trees")));

    // The branch is taken now: the window that asks is told, and nobody else.
    app.switch_to_session(&ids[0]).expect("select");
    app.status = "of the main window".to_string();
    run_in_window(&mut app, &ids[1], "/session new --branch topic").await;
    let mut message = String::new();
    for _ in 0..1000 {
        app.poll_pending_project_sessions();
        assert_eq!(app.status, "of the main window");
        message = window_status(&mut app, &ids[1]);
        if message.starts_with(&status_text::session_refused("")) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(message.contains("already exists"), "{message}");
}

/// The session that asked has a window too, but the person looks at the main one.
#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn a_branch_that_fails_for_the_main_window_is_reported_there() {
    let _env = crate::global_env_lock();
    let root = crate::scratch_tempdir("place-branch-main-");
    let repo = repository(root.path());
    let (mut app, ids) = app_in(&[&repo, &repo]);
    let real_root = root.path().canonicalize().expect("root");
    support::allow_session_root(&app, &real_root);
    app.worktree_root = Some(real_root.join("trees"));
    app.open_session_window(&ids[0]).expect("window");
    let in_window = window_status(&mut app, &ids[0]);

    // `main` is checked out in the repository itself.
    app.execute_slash_command("/session new --branch main")
        .await;
    branch_sessions(&mut app, |app| {
        app.status.starts_with(&status_text::session_refused(""))
    })
    .await;
    assert_eq!(window_status(&mut app, &ids[0]), in_window);
    assert_eq!(selected(&app), ids[0]);
}

/// The status bar shows that the index of the main window's project is built.
#[tokio::test]
async fn an_unchanged_main_window_still_shows_that_its_index_is_built() {
    let root = crate::scratch_tempdir("place-busy-");
    let (one, two) = (project(root.path(), "one"), project(root.path(), "two"));
    let (mut app, ids) = app_in(&[&one, &two]);
    app.open_session_window(&ids[1]).expect("window");
    app.code_index_busy = true;
    let outcomes = run_in_window(&mut app, &ids[1], "/session switch no-such").await;
    assert_eq!(outcomes, [MainOutcome::Unchanged]);
    assert!(app.code_index_busy);

    // The index of another project is not the one that is built.
    let outcomes = run_in_window(&mut app, &ids[1], "/log").await;
    assert_eq!(outcomes, [MainOutcome::Shown]);
    assert_eq!(selected(&app), ids[1]);
    assert!(!app.code_index_busy);
}

/// What is asked for is on screen already, but the person who asks does not
/// look at the main window.
#[tokio::test]
async fn selecting_the_selected_session_shows_the_main_window() {
    let root = crate::scratch_tempdir("place-same-");
    for from_palette in [false, true] {
        let (mut app, ids) = two_windows_app(root.path(), 2);
        app.take_transcript_request();
        let entered = app.enter_session(&ids[1]).expect("enter");
        if from_palette {
            app.run_palette_entry(&format!("session:{}", ids[0])).await;
        } else {
            let line = format!("/session switch {}", ids[0]);
            app.execute_slash_command(&line).await;
        }
        app.leave_session(entered);
        assert_eq!(run_main_requests(&mut app).await, [MainOutcome::Shown]);
        assert_eq!(selected(&app), ids[0]);
        assert!(app.take_transcript_request().is_some(), "{from_palette}");
    }
}

/// What an earlier request has opened is not what a later one has done.
#[tokio::test]
async fn a_failing_request_after_one_that_opened_something_is_reported() {
    let root = crate::scratch_tempdir("place-pending-");
    for first in ["/workflow view", "window.log", "picker.session"] {
        let (mut app, ids) = two_windows_app(root.path(), 2);
        let entered = app.enter_session(&ids[1]).expect("enter");
        if first.starts_with('/') {
            app.execute_slash_command(first).await;
        } else {
            assert!(app.run_action(first).await);
        }
        app.execute_slash_command("/session switch no-such").await;
        app.leave_session(entered);
        let outcomes = run_main_requests(&mut app).await;
        let expected = [MainOutcome::Shown, MainOutcome::Unchanged];
        assert_eq!(outcomes, expected, "{first}");
        let message = window_status(&mut app, &ids[1]);
        assert!(
            message.contains(&status_text::session_unmatched("no-such")),
            "{first}: {message}"
        );
    }
}

#[tokio::test]
async fn two_actions_of_the_frontend_are_both_done() {
    let root = crate::scratch_tempdir("place-two-");
    let (mut app, ids) = two_windows_app(root.path(), 2);
    let entered = app.enter_session(&ids[1]).expect("enter");
    assert!(app.run_action("window.log").await);
    assert!(app.run_action("window.tasks").await);
    app.leave_session(entered);
    assert_eq!(run_main_requests(&mut app).await, [MainOutcome::Shown; 2]);
    assert_eq!(app.take_frontend_action().as_deref(), Some("window.log"));
    assert_eq!(app.take_frontend_action().as_deref(), Some("window.tasks"));
    assert_eq!(app.take_frontend_action(), None);
}

/// A panel, a question or a palette that is open for another session is shown
/// for this one.
#[tokio::test]
async fn what_is_open_already_is_shown_for_the_session_of_the_window() {
    let root = crate::scratch_tempdir("place-open-");
    type IsShown = fn(&App) -> bool;
    let panels: [(&str, IsShown); 3] = [
        ("/log", |app| app.show_log),
        ("/task", |app| app.show_tasks_panel),
        ("/memory show", |app| app.show_memory),
    ];
    for (line, is_shown) in panels {
        let (mut app, ids) = two_windows_app(root.path(), 2);
        app.show_log = false;
        app.execute_slash_command(line).await;
        assert!(is_shown(&app), "{line}");
        let outcomes = run_in_window(&mut app, &ids[1], line).await;
        assert_eq!(outcomes, [MainOutcome::Shown], "{line}");
        assert!(is_shown(&app), "{line}");
        assert_eq!(selected(&app), ids[1], "{line}");
        // In the main window it is a toggle.
        app.execute_slash_command(line).await;
        assert!(!is_shown(&app), "{line}");
    }

    let (mut app, ids) = two_windows_app(root.path(), 3);
    app.request_delete_session(&ids[2]).expect("ask");
    let line = format!("/session delete {}", ids[1]);
    let outcomes = run_in_window(&mut app, &ids[1], &line).await;
    assert_eq!(outcomes, [MainOutcome::Shown]);
    assert_eq!(selected(&app), ids[0]);

    app.open_palette();
    let entered = app.enter_session(&ids[1]).expect("enter");
    assert!(app.run_action("picker.session").await);
    app.leave_session(entered);
    assert_eq!(run_main_requests(&mut app).await, [MainOutcome::Shown]);
}

/// An app whose main window shows a sub-agent that has finished, or a session
/// that is not stored yet, with a half written prompt; and a window for the
/// session with the returned id.
fn app_with_a_passing_session(dir: &Path, is_stored: bool) -> (Box<App>, String) {
    let (mut app, ids) = app_in(&[dir, dir]);
    if is_stored {
        app.storage
            .create_session_with(
                "finished-child",
                &dir.to_string_lossy(),
                Some(&ids[1]),
                SessionKind::Subagent,
            )
            .expect("store");
        app.switch_to_session("finished-child").expect("select");
    } else {
        app.session.session_id = None;
    }
    app.open_session_window(&ids[1]).expect("window");
    let view: &mut SessionView = &mut app.session;
    view.input = "half a prompt".to_string();
    view.input_cursor = 4;
    view.scroll_offset = 7;
    view.pending_attachments = vec!["picture.png".into()];
    view.input_queue.push_back(queued("later"));
    app.take_transcript_request();
    let id = ids[1].clone();
    (app, id)
}

fn assert_view_is_whole(app: &App, id: Option<&str>) {
    let view = &app.session;
    assert_eq!(view.session_id.as_deref(), id);
    assert_eq!(view.input, "half a prompt");
    assert_eq!(view.input_cursor, 4);
    assert_eq!(view.scroll_offset, 7);
    assert_eq!(view.pending_attachments.len(), 1);
    assert_eq!(view.input_queue.len(), 1);
}

#[tokio::test]
async fn a_command_of_a_window_keeps_what_the_main_window_shows() {
    let root = crate::scratch_tempdir("place-keep-");
    let dir = project(root.path(), "one");
    for is_stored in [true, false] {
        let shown = is_stored.then_some("finished-child");
        for (line, outcome) in [
            ("/session switch no-such", MainOutcome::Unchanged),
            ("/workflow run no-such", MainOutcome::Unchanged),
            ("/session close", MainOutcome::Done),
        ] {
            let (mut app, id) = app_with_a_passing_session(&dir, is_stored);
            let outcomes = run_in_window(&mut app, &id, line).await;
            assert_eq!(outcomes, [outcome], "{line}");
            assert_view_is_whole(&app, shown);
        }
    }

    // It is dropped as before when another session is selected instead.
    let (mut app, id) = app_with_a_passing_session(&dir, true);
    assert_eq!(
        run_in_window(&mut app, &id, "/log").await,
        [MainOutcome::Shown]
    );
    assert_eq!(selected(&app), id);
    assert!(!open(&app).contains(&"finished-child".to_string()));
}

/// Ruling R2: not even a menu or the order of the sessions is changed.
#[tokio::test]
async fn an_unchanged_main_window_keeps_its_menus_and_order() {
    let root = crate::scratch_tempdir("place-menus-");
    for (line, outcome) in [
        ("/session switch no-such", MainOutcome::Unchanged),
        ("/workflow run no-such", MainOutcome::Unchanged),
        ("/session close", MainOutcome::Done),
    ] {
        let (mut app, ids) = two_windows_app(root.path(), 4);
        app.slash_menu = Some(SlashMenuState {
            matches: Vec::new(),
            selected: 0,
            filter: "mo".to_string(),
        });
        app.file_menu = Some(FileMenuState {
            matches: Vec::new(),
            selected: 0,
            scroll_offset: 0,
            query: "main".to_string(),
            current_dir: None,
        });
        app.text_selection = Some(TextSelection {
            pane: SelectionPane::Messages,
            anchor: (1, 2),
            endpoint: (3, 4),
        });
        let mut order = parked(&app);
        assert_ne!(order[0].as_ref(), Some(&ids[1]), "it would not be seen");
        assert_eq!(run_in_window(&mut app, &ids[1], line).await, [outcome]);
        if outcome == MainOutcome::Done {
            order.retain(|id| id.as_ref() != Some(&ids[1]));
        }
        assert_eq!(parked(&app), order, "{line}");
        assert_eq!(selected(&app), ids[0]);
        assert!(app.slash_menu.is_some_and(|menu| menu.filter == "mo"));
        assert!(app.file_menu.is_some_and(|menu| menu.query == "main"));
        assert!(app.text_selection.is_some());
    }

    // After a selection, `Alt+R` leads back to what the main window showed.
    let (mut app, ids) = two_windows_app(root.path(), 4);
    let line = format!("/session switch {}", ids[2]);
    run_in_window(&mut app, &ids[1], &line).await;
    assert_eq!(selected(&app), ids[2]);
    app.handle_key_event(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::ALT))
        .await;
    assert_eq!(selected(&app), ids[0]);
}

/// The main window can show the same words already.
#[tokio::test]
async fn a_message_reaches_the_window_whatever_the_main_window_says() {
    let root = crate::scratch_tempdir("place-words-");
    let (mut app, ids) = two_windows_app(root.path(), 2);
    let words = status_text::session_refused(status_text::session_unmatched("no-such"));
    app.status = words.clone();
    run_in_window(&mut app, &ids[1], "/session switch no-such").await;
    assert_eq!(app.status, words);
    assert_eq!(window_status(&mut app, &ids[1]), words);
}

#[tokio::test]
async fn switching_to_the_session_of_the_window_says_so() {
    let root = crate::scratch_tempdir("place-own-");
    let (mut app, ids) = two_windows_app(root.path(), 2);
    let line = format!("/session switch {}", ids[1]);
    let outcomes = run_in_window(&mut app, &ids[1], &line).await;
    assert_eq!(outcomes, [MainOutcome::Unchanged]);
    assert_eq!(selected(&app), ids[0]);
    let message = window_status(&mut app, &ids[1]);
    assert!(message.contains("this window"), "{message}");
}

#[tokio::test]
async fn a_queue_goes_on_after_its_window_was_closed() {
    let root = crate::scratch_tempdir("place-gone-");
    let (mut app, ids) = two_windows_app(root.path(), 2);
    let entered = app.enter_session(&ids[1]).expect("enter");
    app.session.is_processing = true;
    for line in ["/session switch no-such", "go on", "/about"] {
        app.session.input_queue.push_back(queued(line));
    }
    app.leave_session(entered);
    app.handle_event(turn_ends(&ids[1])).await;
    assert_eq!(view(&app, &ids[1]).input_queue.len(), 2);
    app.close_session_window(&ids[1]);

    assert_eq!(run_main_requests(&mut app).await, [MainOutcome::Unchanged]);
    let text = transcript(view(&app, &ids[1]));
    assert!(
        text.contains(&status_text::session_unmatched("no-such")),
        "{text}"
    );
    assert!(view(&app, &ids[1]).unread);
    assert_eq!(selected(&app), ids[0]);
    assert_eq!(app.status, "ready");

    one_pass(&mut app).await;
    let parked = view(&app, &ids[1]);
    assert!(transcript(parked).contains("go on"), "the prompt is sent");
    assert_eq!(
        parked.input_queue.len(),
        1,
        "a command waits to be selected"
    );
}
