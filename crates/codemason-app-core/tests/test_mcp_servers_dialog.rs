//! The MCP management dialog (spec `mcpmanage`).
//!
//! One dialog inspects, manages and installs MCP servers. These tests drive it
//! through the public entry points and the key router: `/mcp manage` and the
//! ribbon's `UiCommand::McpServers` open it (FR-001), the tab bar moves with the
//! bracket keys (FR-002), Escape closes it (FR-004), the rows report what
//! `/mcp` would print (FR-005, FR-007), `Space` toggles a server live (FR-008),
//! and the add form validates before it writes (FR-017 - FR-019).
//!
//! Persistence tests redirect cwd + `XDG_CONFIG_HOME` into a tempdir so nothing
//! touches the developer's real config. Env mutation is `unsafe` in edition
//! 2024 and the workspace denies `unsafe_code`, so this target opts back in
//! explicitly (env mutation is contained to the binary).
#![allow(unsafe_code)]
// The test serialiser is intentionally held across the async test bodies so
// cwd/env mutations cannot interleave.
#![allow(clippy::await_holding_lock)]
#![cfg(test)]

use std::sync::MutexGuard;

use crate::term_events::CrosstermAppExt;
use crate::term_events::{KeyCode, KeyEvent, KeyModifiers};

use codemason_app_core::app::App;
use codemason_app_core::app::mcp_servers::{McpServersTab, feedback_line};
use codemason_app_core::app::{AppDialog, UiCommand};

#[path = "support/mod.rs"]
mod support;

/// The process-wide cwd/env lock (see `tests/all.rs`).
fn test_lock() -> MutexGuard<'static, ()> {
    crate::global_env_lock()
}

/// Restores cwd and config env vars on drop.
struct EnvGuard {
    keys: Vec<(&'static str, Option<String>)>,
    cwd: std::path::PathBuf,
}

impl EnvGuard {
    fn new() -> Self {
        Self {
            keys: vec![
                ("XDG_CONFIG_HOME", std::env::var("XDG_CONFIG_HOME").ok()),
                ("CODEMASON_CONFIG", std::env::var("CODEMASON_CONFIG").ok()),
                (
                    "CODEMASON_CONFIG_CONTENT",
                    std::env::var("CODEMASON_CONFIG_CONTENT").ok(),
                ),
            ],
            cwd: std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")),
        }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (k, v) in &self.keys {
            match v {
                Some(val) => unsafe { std::env::set_var(k, val) },
                None => unsafe { std::env::remove_var(k) },
            }
        }
        std::env::set_current_dir(&self.cwd).ok();
    }
}

/// Enter an isolated tempdir project whose user-global config is `config`.
fn enter_project(config: &str) -> (MutexGuard<'static, ()>, EnvGuard, tempfile::TempDir) {
    let guard = test_lock();
    let env_guard = EnvGuard::new();
    let temp = crate::test_temp_dir().expect("tempdir");
    unsafe { std::env::set_var("XDG_CONFIG_HOME", temp.path().join(".config")) };
    unsafe { std::env::remove_var("CODEMASON_CONFIG") };
    unsafe { std::env::remove_var("CODEMASON_CONFIG_CONTENT") };
    std::env::set_current_dir(temp.path()).expect("set cwd");

    // SEC-001: an `mcp` entry is read from the user-global config, which is
    // where discovery writes it too.
    let global_dir = temp.path().join(".config").join("codemason");
    std::fs::create_dir_all(&global_dir).expect("create global config dir");
    std::fs::write(global_dir.join("codemason.json"), config).expect("write global config");
    codemason_agent::Config::invalidate_load_cache();
    (guard, env_guard, temp)
}

/// A project with one stdio server defined.
const ONE_SERVER: &str = r#"{
  "mcp": {
    "filesystem": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "/tmp"]
    }
  }
}"#;

/// Press a key through the full input path.
async fn press(app: &mut App, code: KeyCode) {
    app.handle_key_event(KeyEvent::new(code, KeyModifiers::NONE))
        .await;
}

/// FR-001: the ribbon's MCP entry opens the dialog on Installed.
#[tokio::test]
async fn test_mcp_servers_entry_opens_the_dialog_on_installed() {
    let (_guard, _env, _temp) = enter_project(ONE_SERVER);
    let mut app = support::make_app();
    assert!(app.mcp_manager.is_none());

    app.run_ui_command(UiCommand::McpServers).await;

    let state = app.mcp_manager.as_ref().expect("the dialog is open");
    assert_eq!(state.tab, McpServersTab::Installed);
    assert_eq!(app.open_dialogs().next(), Some(AppDialog::McpServers));
}

/// FR-001, FR-002: `/mcp add` opens the same dialog on its add form.
#[tokio::test]
async fn test_open_on_the_add_tab_shows_the_form() {
    let (_guard, _env, _temp) = enter_project("{}");
    let mut app = support::make_app();

    app.open_mcp_servers(McpServersTab::Add).await;

    let state = app.mcp_manager.as_ref().expect("the dialog is open");
    assert_eq!(state.tab, McpServersTab::Add);
}

/// FR-002: the bracket keys move the tab bar and wrap.
#[tokio::test]
async fn test_bracket_keys_cycle_the_tabs() {
    let (_guard, _env, _temp) = enter_project("{}");
    let mut app = support::make_app();
    app.open_mcp_servers(McpServersTab::Installed).await;

    press(&mut app, KeyCode::Char(']')).await;
    assert_eq!(
        app.mcp_manager.as_ref().expect("open").tab,
        McpServersTab::Discover
    );

    press(&mut app, KeyCode::Char(']')).await;
    assert_eq!(
        app.mcp_manager.as_ref().expect("open").tab,
        McpServersTab::Add
    );

    press(&mut app, KeyCode::Char(']')).await;
    assert_eq!(
        app.mcp_manager.as_ref().expect("open").tab,
        McpServersTab::Installed
    );

    press(&mut app, KeyCode::Char('[')).await;
    assert_eq!(
        app.mcp_manager.as_ref().expect("open").tab,
        McpServersTab::Add
    );
}

/// FR-004: Escape closes the dialog, and the dialog reports closed.
#[tokio::test]
async fn test_escape_closes_the_dialog() {
    let (_guard, _env, _temp) = enter_project(ONE_SERVER);
    let mut app = support::make_app();
    app.open_mcp_servers(McpServersTab::Installed).await;
    assert!(app.has_app_dialog());

    press(&mut app, KeyCode::Esc).await;

    assert!(app.mcp_manager.is_none());
    assert!(!app.has_app_dialog());
}

/// FR-005, FR-007: the rows report the configured server, its transport, its
/// source and its enabled state.
#[tokio::test]
async fn test_rows_report_a_configured_server() {
    let (_guard, _env, _temp) = enter_project(ONE_SERVER);
    let mut app = support::make_app();

    app.open_mcp_servers(McpServersTab::Installed).await;

    let state = app.mcp_manager.as_ref().expect("the dialog is open");
    assert_eq!(state.rows.len(), 1, "one server is configured");
    let row = &state.rows[0];
    assert_eq!(row.id, "filesystem");
    assert_eq!(row.transport, "stdio");
    assert_eq!(row.source, "codemason.json");
    assert!(row.enabled, "a newly defined server is enabled");
    assert!(!row.is_bridged());
    assert!(
        row.endpoint
            .contains("@modelcontextprotocol/server-filesystem"),
        "the endpoint is the whole invocation: {}",
        row.endpoint
    );
    assert!(
        row.declaration.is_some(),
        "the row names the file that declares it"
    );
}

/// FR-008: Space toggles the highlighted server off, and the row follows.
#[tokio::test]
async fn test_space_disables_the_highlighted_server() {
    let (_guard, _env, _temp) = enter_project(ONE_SERVER);
    let mut app = support::make_app();
    app.open_mcp_servers(McpServersTab::Installed).await;
    assert!(app.mcp_manager.as_ref().expect("open").rows[0].enabled);

    press(&mut app, KeyCode::Char(' ')).await;

    let state = app.mcp_manager.as_ref().expect("open");
    assert!(
        !state.rows[0].enabled,
        "the row follows the persisted switch, not a stale copy"
    );
    assert!(
        state.feedback.is_some(),
        "the action reports what it changed (FR-012)"
    );
    let ledger = codemason_agent::mcp::McpEnableLedger::load();
    assert!(
        !ledger.is_enabled("filesystem"),
        "the choice is persisted in the global ledger"
    );
}

/// FR-017: the add form refuses a server with no id.
#[tokio::test]
async fn test_add_form_requires_an_id() {
    let (_guard, _env, _temp) = enter_project("{}");
    let mut app = support::make_app();
    app.open_mcp_servers(McpServersTab::Add).await;

    let error = app
        .mcp_servers_submit_add()
        .await
        .expect_err("an id is required");
    assert!(error.contains("id"), "the error names the field: {error}");
}

/// FR-017: an id that cannot be a config key or a tool prefix is refused.
#[tokio::test]
async fn test_add_form_rejects_an_unusable_id() {
    let (_guard, _env, _temp) = enter_project("{}");
    let mut app = support::make_app();
    app.open_mcp_servers(McpServersTab::Add).await;
    if let Some(state) = app.mcp_manager.as_mut() {
        state.form.id = codemason_app_core::input_field::InputField::with_text("bad!id");
        state.form.command = codemason_app_core::input_field::InputField::with_text("npx");
    }

    let error = app
        .mcp_servers_submit_add()
        .await
        .expect_err("the id is unusable");
    assert!(
        error.contains('!'),
        "the error names the character: {error}"
    );
}

/// FR-016: a stdio definition needs a command, an HTTP one a URL.
#[tokio::test]
async fn test_add_form_requires_the_field_the_transport_needs() {
    let (_guard, _env, _temp) = enter_project("{}");
    let mut app = support::make_app();
    app.open_mcp_servers(McpServersTab::Add).await;
    if let Some(state) = app.mcp_manager.as_mut() {
        state.form.id = codemason_app_core::input_field::InputField::with_text("svc");
    }

    let error = app
        .mcp_servers_submit_add()
        .await
        .expect_err("a stdio server needs a command");
    assert!(error.contains("Command"), "{error}");

    if let Some(state) = app.mcp_manager.as_mut() {
        state.form.transport = codemason_config::McpTransport::Http;
    }
    let error = app
        .mcp_servers_submit_add()
        .await
        .expect_err("an HTTP server needs a URL");
    assert!(error.contains("URL"), "{error}");
}

/// FR-017: a malformed environment entry is reported, not dropped.
#[tokio::test]
async fn test_add_form_reports_a_malformed_environment_entry() {
    let (_guard, _env, _temp) = enter_project("{}");
    let mut app = support::make_app();
    app.open_mcp_servers(McpServersTab::Add).await;
    if let Some(state) = app.mcp_manager.as_mut() {
        state.form.id = codemason_app_core::input_field::InputField::with_text("svc");
        state.form.command = codemason_app_core::input_field::InputField::with_text("npx");
        state.form.env = codemason_app_core::input_field::InputField::with_text("NO_SEPARATOR");
    }

    let error = app
        .mcp_servers_submit_add()
        .await
        .expect_err("the entry has no separator");
    assert!(error.starts_with("Environment:"), "{error}");
    assert!(error.contains("NO_SEPARATOR"), "{error}");
}

/// FR-019: a valid definition is written as an `mcp.<id>` entry, and every other
/// key in the file is preserved.
#[tokio::test]
async fn test_add_writes_the_entry_and_keeps_every_other_key() {
    let (_guard, _env, temp) = enter_project(r#"{"default_provider": "openai"}"#);
    let mut app = support::make_app();
    app.open_mcp_servers(McpServersTab::Add).await;
    if let Some(state) = app.mcp_manager.as_mut() {
        state.form.id = codemason_app_core::input_field::InputField::with_text("files");
        state.form.command = codemason_app_core::input_field::InputField::with_text("npx");
        state.form.args =
            codemason_app_core::input_field::InputField::with_text("-y server-filesystem /tmp");
        state.form.env = codemason_app_core::input_field::InputField::with_text("A=1, B=2");
    }

    app.mcp_servers_submit_add().await.expect("the write");

    let path = temp
        .path()
        .join(".config")
        .join("codemason")
        .join("codemason.json");
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("read the config"))
            .expect("the config is JSON");
    assert_eq!(
        written["default_provider"], "openai",
        "every key the dialog does not own is preserved"
    );
    let entry = &written["mcp"]["files"];
    assert_eq!(entry["command"], "npx");
    assert_eq!(entry["args"][0], "-y");
    assert_eq!(entry["env"]["A"], "1");
    assert_eq!(entry["env"]["B"], "2");

    // FR-020: the dialog switches to Installed with the new row highlighted.
    let state = app.mcp_manager.as_ref().expect("still open");
    assert_eq!(state.tab, McpServersTab::Installed);
    assert_eq!(
        state.rows.get(state.selected).map(|row| row.id.as_str()),
        Some("files")
    );
}

/// FR-019: an id that is already configured is refused rather than overwritten.
#[tokio::test]
async fn test_add_refuses_an_existing_id() {
    let (_guard, _env, _temp) = enter_project(ONE_SERVER);
    let mut app = support::make_app();
    app.open_mcp_servers(McpServersTab::Add).await;
    if let Some(state) = app.mcp_manager.as_mut() {
        state.form.id = codemason_app_core::input_field::InputField::with_text("filesystem");
        state.form.command = codemason_app_core::input_field::InputField::with_text("npx");
    }

    let error = app
        .mcp_servers_submit_add()
        .await
        .expect_err("the id is taken");
    assert!(error.contains("already configured"), "{error}");
}

/// FR-016: the form shows the id, the transport and both credential lists on
/// every transport, and only the fields the transport needs.
///
/// A field filtered out here is a field the reader can never fill in, which is
/// how the id and the credential lists were once lost.
#[test]
fn test_the_form_shows_every_field_a_transport_needs() {
    use codemason_app_core::app::mcp_servers::McpAddField;
    use codemason_config::McpTransport;

    let shown = |transport: McpTransport| -> Vec<McpAddField> {
        McpAddField::ALL
            .into_iter()
            .filter(|field| field.applies_to(transport.clone()))
            .collect()
    };

    assert_eq!(
        shown(McpTransport::Stdio),
        vec![
            McpAddField::Id,
            McpAddField::Transport,
            McpAddField::Command,
            McpAddField::Args,
            McpAddField::Env,
            McpAddField::Headers,
        ],
        "a stdio definition takes a command, and every definition takes an id and credentials"
    );
    for transport in [McpTransport::Http, McpTransport::Sse] {
        let fields = shown(transport.clone());
        assert!(
            fields.contains(&McpAddField::Url),
            "{transport:?} takes a URL"
        );
        assert!(
            !fields.contains(&McpAddField::Command),
            "{transport:?} takes no command"
        );
        assert!(
            !fields.contains(&McpAddField::Args),
            "{transport:?} takes no arguments"
        );
        assert!(
            fields.contains(&McpAddField::Id),
            "{transport:?} takes an id"
        );
        assert!(
            fields.contains(&McpAddField::Env) && fields.contains(&McpAddField::Headers),
            "{transport:?} takes credentials"
        );
    }
}

/// FR-012: a slash report reduces to its one-line result.
#[test]
fn test_feedback_line_extracts_the_result() {
    let report = "From: /mcp\n\n[ok] `a` is connected.";
    assert_eq!(feedback_line(report), "[ok] `a` is connected.");

    let refusal = "From: /mcp remove\n\n[err] could not remove `a`: denied";
    assert_eq!(feedback_line(refusal), "[err] could not remove `a`: denied");

    // A report with no result line is passed through rather than swallowed.
    assert_eq!(feedback_line("plain"), "plain");
}
