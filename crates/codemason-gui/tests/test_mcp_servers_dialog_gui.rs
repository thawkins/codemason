//! The MCP management dialog (spec `mcpmanage`), drawn.
//!
//! The dialog is one wide Material modal with an `Installed` / `Discover` /
//! `Add` tab bar (FR-002, FR-003), selectable rows that name each server's
//! status as a word (FR-005, NFR-005) and a details pane that names a
//! definition's credentials without ever showing their values (FR-006,
//! FR-023).
//!
//! The state is built directly rather than read from a config file, so the test
//! depends on neither the developer's `codemason.json` nor on the machine's
//! installed servers.

#[path = "support/mod.rs"]
mod support;

use codemason_agent::mcp::McpStatus;
use codemason_app_core::app::mcp_servers::{
    McpAddField, McpAddForm, McpServerRow, McpServersState, McpServersTab,
};
use codemason_app_core::input_field::InputField;
use codemason_gui::Shell;
use codemason_gui::keys::default_keymap;
use craft_keymap::Platform;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// A running window on the built-in light theme.
fn rig() -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = codemason_app_core::log_channel::tui_log_channel(64);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    harness.run();
    (runtime, harness)
}

/// A row for `id` with the given status.
fn row(id: &str, status: McpStatus, enabled: bool) -> McpServerRow {
    McpServerRow {
        id: id.to_string(),
        transport: "stdio".to_string(),
        endpoint: "npx -y @modelcontextprotocol/server-filesystem /tmp".to_string(),
        status,
        enabled,
        tool_count: 2,
        tool_names: vec!["read_file".to_string(), "write_file".to_string()],
        source: "codemason.json".to_string(),
        declaration: Some("/home/me/.config/codemason/codemason.json".to_string()),
        owner: None,
        credential_names: vec!["GITHUB_TOKEN".to_string()],
    }
}

/// Open the dialog on `state`.
fn open(state: McpServersState) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let (runtime, mut harness) = rig();
    harness.state_mut().app_mut().mcp_manager = Some(Box::new(state));
    harness.run();
    (runtime, harness)
}

/// Whether some node carries `label` (a surface's own label is drawn more than
/// once: the dialog node and its headline text both carry it).
fn has_label(harness: &Harness<'static, Shell>, label: &str) -> bool {
    harness.query_all_by_label(label).next().is_some()
}

/// Whether some node carries a label containing `text`.
fn has_label_containing(harness: &Harness<'static, Shell>, text: &str) -> bool {
    harness.query_all_by_label_contains(text).next().is_some()
}

/// FR-002, FR-003: the dialog draws with its headline and its three tabs.
#[test]
fn test_dialog_draws_the_headline_and_the_three_tabs() {
    let state = McpServersState::new(
        vec![row("filesystem", McpStatus::Connected, true)],
        McpServersTab::Installed,
    );
    let (_runtime, harness) = open(state);

    assert!(has_label(&harness, "MCP servers"), "the headline");
    for tab in ["Installed", "Discover", "Add"] {
        assert!(has_label(&harness, tab), "the {tab} tab");
    }
}

/// FR-005, NFR-005: a row names its id and its status as a word.
#[test]
fn test_a_row_names_the_server_and_its_status_as_a_word() {
    let state = McpServersState::new(
        vec![
            row("filesystem", McpStatus::Connected, true),
            row(
                "git",
                McpStatus::Failed {
                    error: "spawn failed".to_string(),
                },
                false,
            ),
        ],
        McpServersTab::Installed,
    );
    let (_runtime, harness) = open(state);

    assert!(has_label_containing(&harness, "filesystem"), "the row id");
    assert!(
        has_label_containing(&harness, "connected"),
        "the status word"
    );
    assert!(has_label_containing(&harness, "git"), "the second row");
    assert!(
        has_label_containing(&harness, "failed: spawn failed"),
        "a failure carries its cause"
    );
    assert!(
        has_label_containing(&harness, "(off)"),
        "a switched-off row says so in words"
    );
}

/// FR-006, FR-023: the details pane names a credential and never shows its
/// value.
#[test]
fn test_details_name_the_credentials_without_their_values() {
    let mut with_secret = row("filesystem", McpStatus::NeedsAuth, true);
    with_secret.credential_names = vec!["GITHUB_TOKEN".to_string()];
    let state = McpServersState::new(vec![with_secret], McpServersTab::Installed);
    let (_runtime, harness) = open(state);

    assert!(has_label(&harness, "Credentials"), "the section heading");
    assert!(
        has_label_containing(&harness, "GITHUB_TOKEN"),
        "the credential is named"
    );
    assert!(
        harness.query_all_by_label_contains("ghp_").next().is_none(),
        "no credential value is drawn"
    );
    assert!(
        has_label(&harness, "read_file"),
        "the advertised tools are listed"
    );
}

/// FR-016: the add tab draws its form.
#[test]
fn test_add_tab_draws_the_form() {
    let mut state = McpServersState::new(Vec::new(), McpServersTab::Add);
    state.form = McpAddForm {
        id: InputField::with_text("files"),
        command: InputField::with_text("npx"),
        ..McpAddForm::default()
    };
    state.form_field = McpAddField::Command;
    let (_runtime, harness) = open(state);

    // A Material text field carries its value inside its accessible name, so
    // the field is matched by the label it starts with.
    for label in ["Server id", "Transport", "Command", "Arguments"] {
        assert!(has_label_containing(&harness, label), "the {label} field");
    }
    assert!(has_label(&harness, "Add server"), "the submit button");
}

/// NFR-002: only the rows intersecting the viewport are laid out.
///
/// A scan of `PATH` + npm global + the registry directories can propose hundreds
/// of servers, and egui culls painting but not layout, so an un-virtualised list
/// would lay out every row on every frame.
#[test]
fn test_only_the_visible_rows_are_laid_out() {
    let rows: Vec<McpServerRow> = (0..200)
        .map(|index| row(&format!("server-{index:03}"), McpStatus::Disabled, true))
        .collect();
    let state = McpServersState::new(rows, McpServersTab::Installed);
    let (_runtime, harness) = open(state);

    // Every row headline carries its tool count, so this counts laid-out rows.
    let laid_out = harness.query_all_by_label_contains("tool(s)").count();
    assert!(laid_out > 0, "the visible rows are drawn");
    assert!(
        laid_out < 200,
        "only the visible rows are laid out, not all 200 (laid out {laid_out})"
    );
}

/// FR-015: an empty Discover tab says what the scan searched, so it reads as
/// "nothing installed" rather than as a failure.
#[test]
fn test_an_empty_discover_tab_names_what_was_searched() {
    let mut state = McpServersState::new(Vec::new(), McpServersTab::Discover);
    state.discover_scanned = true;
    let (_runtime, harness) = open(state);

    assert!(
        has_label_containing(&harness, "Nothing found on PATH"),
        "the tab names what it searched"
    );
}

/// The empty Installed tab points at the two ways to add a server.
#[test]
fn test_an_empty_installed_tab_points_at_discover_and_add() {
    let state = McpServersState::new(Vec::new(), McpServersTab::Installed);
    let (_runtime, harness) = open(state);

    assert!(
        has_label_containing(&harness, "No MCP servers yet"),
        "the empty state"
    );
    assert!(
        has_label_containing(&harness, "/mcp add"),
        "it names the command that adds one"
    );
}
