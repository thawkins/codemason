//! Plugin JavaScript hosts follow the app's projects and `/plugins` commands
//! (spec `plugins` FR-008, FR-011, FR-012).

#![allow(clippy::await_holding_lock)]

use std::path::{Path, PathBuf};

use codemason_agent::plugin_host::PluginHosts;
use codemason_app_core::app::App;

#[path = "support/mod.rs"]
mod support;

const TOOL: &str = "plugin_greeter_greet";

/// A scratch folder for one test, with a user-global config in it.
fn scratch(name: &str) -> (PathBuf, support::GlobalConfigGuard) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/plugin_hosts_app")
        .join(name);
    let _ = std::fs::remove_dir_all(&root); // INTENTIONAL: may not exist yet
    std::fs::create_dir_all(&root).expect("scratch");
    let root = root.canonicalize().expect("canonical scratch");
    let guard = support::GlobalConfigGuard::install(&root, "{}");
    (root, guard)
}

/// A user-global plugin with one tool, installed but not enabled.
fn install_greeter() {
    let dir = codemason_config::user_dirs::global_state_dir()
        .expect("global dir")
        .join("plugins/greeter");
    std::fs::create_dir_all(&dir).expect("plugin dir");
    std::fs::write(
        dir.join("codex-plugin.json"),
        r#"{ "id": "greeter", "name": "greeter", "version": "1.0.0", "entry": "index.js" }"#,
    )
    .expect("manifest");
    std::fs::write(
        dir.join("index.js"),
        r#"codemason.register_tool({ name: "greet", description: "d", handler: function(){ return "hi"; } });"#,
    )
    .expect("entry");
}

/// An app that runs plugins, focused on a project of its own under `root`.
fn app_in(root: &Path) -> (App, PathBuf) {
    let project = project(root, "a");
    let mut app = support::make_app();
    std::sync::Arc::get_mut(&mut app.session_processor)
        .expect("the only handle")
        .plugin_hosts = PluginHosts::new(Default::default());
    app.cwd = project.display().to_string();
    app.cwd_path = project.clone();
    (app, project)
}

fn project(root: &Path, name: &str) -> PathBuf {
    let dir = root.join(name);
    std::fs::create_dir_all(dir.join(".git")).expect(".git");
    dir
}

fn offered(app: &App, project: &Path) -> bool {
    app.session_processor
        .tool_registry_for(project)
        .get(TOOL)
        .is_some()
}

/// Waits for the tool without starting a turn, which would open the host.
async fn becomes_offered(app: &App, project: &Path, expected: bool) -> bool {
    for _ in 0..500 {
        if offered(app, project) == expected {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    false
}

#[tokio::test]
async fn test_plugin_hosts_follow_enable_and_disable() {
    let _env = crate::global_env_lock();
    let (root, _config) = scratch("toggle");
    install_greeter();
    let (mut app, a) = app_in(&root);
    let b = project(&root, "b");
    for project in [&a, &b] {
        app.session_processor.plugins_ready("s", project).await;
    }

    app.execute_slash_command("/plugins enable greeter").await;
    for project in [&a, &b] {
        assert!(becomes_offered(&app, project, true).await, "enabled");
    }

    app.execute_slash_command("/plugins disable greeter").await;
    for project in [&a, &b] {
        assert!(becomes_offered(&app, project, false).await, "disabled");
    }
}

/// `/tools` shows the focused project's plugin tools.
#[tokio::test]
async fn test_plugin_hosts_tools_are_listed() {
    let _env = crate::global_env_lock();
    let (root, _config) = scratch("listed");
    install_greeter();
    let (mut app, a) = app_in(&root);
    app.execute_slash_command("/plugins enable greeter").await;
    app.session_processor.plugins_ready("s", &a).await;

    let before = app.session.messages.len();
    app.execute_slash_command("/tools list").await;

    let shown: String = app.session.messages[before..]
        .iter()
        .map(|message| message.text_content())
        .collect();
    assert!(shown.contains(TOOL), "{shown}");
}

/// Focusing another project opens its host; closing its last session closes it.
#[tokio::test]
async fn test_plugin_hosts_open_and_close_with_the_project() {
    let _env = crate::global_env_lock();
    let (root, _config) = scratch("switch");
    install_greeter();
    let (mut app, _a) = app_in(&root);
    app.execute_slash_command("/plugins enable greeter").await;
    let b = project(&root, "b");
    let session = app
        .session_processor
        .session_manager
        .create_session(b.clone())
        .expect("session in B")
        .id;
    app.execute_slash_command("/session list").await;

    app.switch_to_session(&session).expect("focus B");
    assert!(becomes_offered(&app, &b, true).await, "opened");

    app.execute_slash_command("/session close").await;
    assert!(!offered(&app, &b), "closed with its last session");
}

/// Installs a plugin whose manifest declares `manifest_commands`.
fn install(id: &str, manifest_commands: &str, entry: &str) {
    let dir = codemason_config::user_dirs::global_state_dir()
        .expect("global dir")
        .join("plugins")
        .join(id);
    std::fs::create_dir_all(&dir).expect("plugin dir");
    std::fs::write(
        dir.join("codex-plugin.json"),
        format!(
            r#"{{ "id": "{id}", "name": "{id}", "version": "1.0.0", "entry": "index.js", "commands": {manifest_commands} }}"#
        ),
    )
    .expect("manifest");
    std::fs::write(dir.join("index.js"), entry).expect("entry");
}

/// The next report for `session`, as the app's event loop would receive it.
async fn next_report(
    events: &mut tokio::sync::broadcast::Receiver<codemason_agent::event::Event>,
) -> codemason_agent::event::Event {
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            let event = events.recv().await.expect("event bus open");
            if matches!(event, codemason_agent::event::Event::ReportBlock { .. }) {
                return event;
            }
        }
    })
    .await
    .expect("a report")
}

fn transcript(app: &App) -> String {
    app.session
        .messages
        .iter()
        .map(|message| message.text_content() + "\n")
        .collect()
}

/// A JavaScript command prints its result in the session and starts no turn.
#[tokio::test]
async fn test_plugin_hosts_slash_command_prints_its_result() {
    let _env = crate::global_env_lock();
    let (root, _config) = scratch("command");
    install(
        "shouter",
        r#"[{ "name": "shout", "description": "Shouts" }]"#,
        r#"codemason.register_command({ name: "shout", description: "Shouts", handler: function(a){ if (!a) { throw new Error("say something"); } return a.toUpperCase() + "!"; } });"#,
    );
    let (mut app, _a) = app_in(&root);
    app.execute_slash_command("/plugins enable shouter").await;
    let mut events = app.event_bus.subscribe();

    app.execute_slash_command("/shout hello there").await;
    assert!(!app.session.is_processing, "no turn is started");
    let report = next_report(&mut events).await;
    app.handle_event(report).await;
    let shown = transcript(&app);
    assert!(shown.contains("From: /shout hello there"), "{shown}");
    assert!(shown.contains("HELLO THERE!"), "{shown}");

    app.execute_slash_command("/shout").await;
    let report = next_report(&mut events).await;
    app.handle_event(report).await;
    let shown = transcript(&app);
    assert!(shown.contains("say something"), "{shown}");
}

/// A command the plugin registers only in JavaScript is offered once the plugin
/// has loaded, never over a built-in one, and leaves with the plugin.
#[tokio::test]
async fn test_plugin_hosts_runtime_command_joins_the_menu() {
    let _env = crate::global_env_lock();
    let (root, _config) = scratch("runtime-command");
    install(
        "hidden",
        "[]",
        r#"codemason.register_command({ name: "peekaboo", description: "Boo", handler: function(){ return "boo"; } });
codemason.register_command({ name: "two words", description: "Cannot be typed", handler: function(){ return ""; } });"#,
    );
    let (mut app, a) = app_in(&root);
    let offered = |app: &mut App| {
        app.session.input = "/peek".to_string();
        app.session.input_cursor = 5;
        app.update_slash_menu();
        app.slash_menu
            .as_ref()
            .is_some_and(|menu| menu.matches.iter().any(|entry| entry.trigger == "peekaboo"))
    };
    assert!(!offered(&mut app));

    app.execute_slash_command("/plugins enable hidden").await;
    app.session_processor.plugins_ready("s", &a).await;
    assert!(offered(&mut app));
    assert!(
        !app.plugin_commands.iter().any(|c| c.name == "two words"),
        "a name with a space cannot be typed as a command"
    );
    app.execute_slash_command("/help").await;
    assert!(transcript(&app).contains("/peekaboo"));

    let mut events = app.event_bus.subscribe();
    app.execute_slash_command("/peekaboo").await;
    let report = next_report(&mut events).await;
    app.handle_event(report).await;
    let shown = transcript(&app);
    assert!(shown.contains("From: /peekaboo\n\nboo\n"), "{shown}");

    app.execute_slash_command("/plugins disable hidden").await;
    app.session_processor.plugins_ready("s", &a).await;
    assert!(!offered(&mut app));
}

/// The result of a command goes to the session that ran it, also when another
/// one is on screen by then.
#[tokio::test]
async fn test_plugin_hosts_command_result_goes_to_its_session() {
    let _env = crate::global_env_lock();
    let (root, _config) = scratch("command-background");
    install(
        "shouter",
        r#"[{ "name": "shout", "description": "Shouts" }]"#,
        r#"codemason.register_command({ name: "shout", description: "Shouts", handler: function(a){ return a.toUpperCase(); } });"#,
    );
    let (mut app, a) = app_in(&root);
    app.execute_slash_command("/plugins enable shouter").await;
    let manager = app.session_processor.session_manager.clone();
    let first = manager.create_session(a.clone()).expect("first").id;
    let second = manager.create_session(a).expect("second").id;
    app.switch_to_session(&first).expect("focus the first");
    let mut events = app.event_bus.subscribe();
    app.execute_slash_command("/shout quietly").await;
    let report = next_report(&mut events).await;

    app.switch_to_session(&second).expect("focus the second");
    app.handle_event(report).await;
    assert!(!transcript(&app).contains("QUIETLY"), "not this session's");

    app.switch_to_session(&first).expect("back to the first");
    assert!(transcript(&app).contains("QUIETLY"), "kept for its session");
}

/// A very long result is cut before it reaches the window.
#[tokio::test]
async fn test_plugin_hosts_command_output_is_limited() {
    let _env = crate::global_env_lock();
    let (root, _config) = scratch("command-long");
    install(
        "talker",
        r#"[{ "name": "talk", "description": "Talks" }]"#,
        r#"codemason.register_command({ name: "talk", description: "Talks", handler: function(){ return "\u20ac".repeat(1000000); } });"#,
    );
    let (mut app, _a) = app_in(&root);
    app.execute_slash_command("/plugins enable talker").await;
    let mut events = app.event_bus.subscribe();
    app.execute_slash_command("/talk").await;

    let codemason_agent::event::Event::ReportBlock { text, .. } = next_report(&mut events).await
    else {
        panic!("a report");
    };
    assert!(text.len() < 66 * 1024, "{} bytes", text.len());
    assert!(text.ends_with("[output cut at 64 KiB]"));
}

/// Opening a session in another directory runs that directory's plugins, both on
/// a switch inside one repository and on resuming at startup.
#[tokio::test]
async fn test_plugin_hosts_follow_the_session_directory() {
    let _env = crate::global_env_lock();
    let (root, _config) = scratch("directory");
    install_greeter();
    let (mut app, a) = app_in(&root);
    app.execute_slash_command("/plugins enable greeter").await;
    let manager = app.session_processor.session_manager.clone();
    let session_in = |dir: PathBuf| {
        std::fs::create_dir_all(&dir).expect("directory");
        manager.create_session(dir).expect("session").id
    };
    let (switched, resumed) = (a.join("sub"), a.join("other"));
    let first = session_in(switched.clone());
    let second = session_in(resumed.clone());

    app.switch_to_session(&first).expect("switch");
    assert!(becomes_offered(&app, &switched, true).await, "switched");

    app.load_session(&second).expect("resume");
    assert!(becomes_offered(&app, &resumed, true).await, "resumed");
}

/// The listed commands are the ones of the focused session's directory, also
/// when switching between open sessions of one repository.
#[tokio::test]
async fn test_plugin_hosts_commands_follow_the_session_directory() {
    let _env = crate::global_env_lock();
    let (root, _config) = scratch("directory-commands");
    let (mut app, a) = app_in(&root);
    let plugin = a.join(".codemason/plugins/notes");
    std::fs::create_dir_all(plugin.join(".claude-plugin")).expect("manifest dir");
    std::fs::create_dir_all(plugin.join("commands")).expect("commands dir");
    std::fs::write(
        plugin.join(".claude-plugin/plugin.json"),
        r#"{ "name": "notes", "version": "1.0.0" }"#,
    )
    .expect("manifest");
    std::fs::write(plugin.join("commands/jot.md"), "Jot.").expect("prompt");
    let sub = a.join("sub");
    std::fs::create_dir_all(&sub).expect("subfolder");
    let manager = app.session_processor.session_manager.clone();
    let in_root = manager.create_session(a).expect("session").id;
    let in_sub = manager.create_session(sub).expect("session").id;
    app.switch_to_session(&in_root).expect("open the first");
    app.execute_slash_command("/plugins enable notes").await;
    let listed = |app: &App| app.plugin_commands.iter().any(|c| c.name == "jot");
    assert!(listed(&app));

    app.switch_to_session(&in_sub).expect("open the second");
    assert!(!listed(&app), "not installed for the subfolder");
    app.switch_to_session(&in_root).expect("back to the first");
    assert!(listed(&app));
}

/// A plugin whose command has a built-in's name still loads: its tool works, the
/// command runs under the namespaced trigger, and the built-in keeps its name.
#[tokio::test]
async fn test_plugin_hosts_command_named_like_a_builtin() {
    let _env = crate::global_env_lock();
    let (root, _config) = scratch("command-builtin-name");
    install(
        "greeter",
        r#"[{ "name": "help", "description": "Plugin help" }]"#,
        r#"codemason.register_tool({ name: "greet", description: "d", handler: function(){ return "hi"; } });
codemason.register_command({ name: "help", description: "Plugin help", handler: function(a){ return "plugin help for " + a; } });"#,
    );
    let (mut app, a) = app_in(&root);
    std::sync::Arc::get_mut(&mut app.session_processor)
        .expect("the only handle")
        .plugin_hosts = PluginHosts::new(
        codemason_app_core::app::SLASH_COMMANDS
            .iter()
            .map(|c| c.trigger.to_string())
            .collect(),
    );
    app.execute_slash_command("/plugins enable greeter").await;
    let shown = transcript(&app);
    assert!(shown.contains("1 tool(s) and 1 command(s)"), "{shown}");
    app.session_processor.plugins_ready("s", &a).await;
    assert!(offered(&app, &a), "the plugin's tool");

    app.session.input = "/help".to_string();
    app.session.input_cursor = 5;
    app.update_slash_menu();
    let menu = app.slash_menu.as_ref().expect("menu");
    for trigger in ["help", "plugin:greeter:help"] {
        assert!(
            menu.matches.iter().any(|m| m.trigger == trigger),
            "{trigger}"
        );
    }

    let mut events = app.event_bus.subscribe();
    app.execute_slash_command("/plugin:greeter:help ada").await;
    let report = next_report(&mut events).await;
    app.handle_event(report).await;
    let shown = transcript(&app);
    assert!(
        shown.contains("From: /plugin:greeter:help ada\n\nplugin help for ada\n"),
        "{shown}"
    );

    app.execute_slash_command("/help").await;
    assert!(
        transcript(&app).contains("Plugin commands:"),
        "the built-in ran"
    );
}
