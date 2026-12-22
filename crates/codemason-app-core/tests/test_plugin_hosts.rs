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
