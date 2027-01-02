//! Application state and event handling for the TUI and GUI.
//!
//! This module is the entry point for the TUI application logic.  The
//! [`App`] struct and its methods are now split across several submodules
//! (see REMPLAN.md M5).

mod state;
pub use self::state::*;

mod helpers;
mod housekeeping;
mod output_content;
mod panel_windows;
mod pending;
pub mod quit;
mod quit_workflows;
pub use self::panel_windows::PanelsInWindows;
pub use self::quit_workflows::{QuitWorkflows, QuitWorkflowsAnswer};
#[doc(hidden)]
pub use helpers::short_id;
pub use helpers::{hard_break_lines, image_dimensions_or_placeholder, sanitize_for_display};
#[doc(hidden)]
pub use helpers::{set_log_root_override, use_scratch_log_root_for_tests, workspace_scratch_dir};
pub use output_content::OutputViewContent;

pub mod autofix;
pub use self::autofix::{HeadlessAutofix, HeadlessAutofixConsumer, start_headless_autofix};
mod backend_panel;
pub use self::backend_panel::{BackendPanelRow, BackendPanelState};

mod bench;
pub mod cleanup;
mod command_turn;
mod compress;
mod event_handler;
mod init;
mod input_handler;
pub(crate) mod loop_commands;
mod loop_dialog;
pub mod mcp_notifications;
pub mod mcp_servers;
mod theme_editor;
pub mod trigger_poller;
pub use self::md_worker::MdWorker;
pub mod md_worker;

mod connector;
/// Markdown table construction for slash-command reports.
pub use codemason_types::mdtable;
mod dirs_settings;
pub use self::dirs_settings::{DirsSettings, RootTest};
pub use connector::connector_marketplace_mutates;
mod model_favorites;
pub use self::model_favorites::{
    FAVORITE_MODELS_KEY, RECENT_MODELS_KEY, RECENT_MODELS_MAX, RecentModel,
};
mod models;
mod newproj;
mod outcome;
pub use self::outcome::HandleOutcome;
mod plugin;
pub(crate) use self::plugin::toggle_plugin_enabled;
pub use models::model_part_from_selected_model;
pub use plugin::marketplace_mutation_target;
mod app_dialog;
mod command_place;
pub use self::app_dialog::AppDialog;
mod desk;
pub use self::desk::{DeskPicture, DeskView, DeskWindow};
mod dialog_opener;
pub use self::command_place::{
    CommandPlace, MainOutcome, MainRequest, PLACED_COMMANDS, PlacedCommand,
};
pub use self::dialog_opener::DialogOpener;
mod project_delete;
pub use project_delete::{JobToDelete, ProjectContents, SessionToDelete};
mod project_services;
pub(crate) mod projects;
pub mod prompt;
mod research;
mod reverse;
mod review;
pub use self::project_services::ProjectServices;
pub use self::review::ReviewSettings;
mod sandboxes;
pub mod scheduled;
mod scheduled_command;
pub mod scheduled_workflow;
pub use self::sandboxes::{
    SANDBOX_DELETE_WARNING, SANDBOX_OTHER_PROCESSES, SandboxAction, SandboxJobs, SandboxLoad,
    SandboxPanel, SandboxPanelRow,
};
pub mod store_cache;
pub use self::store_cache::{
    CacheSlot, CacheView, CachedIndex, ConnectorSlot, PluginSlot, RefreshError, SharedStoreCache,
    SlotData, StoreCache, StoreCacheKey,
};
mod session_ops;
mod session_origin;
mod session_registry;
mod session_view;
mod session_windows;
pub use self::session_windows::EnteredSession;
pub(crate) mod sessions;
mod side_panels;
pub use self::session_ops::PERMISSION_ANSWER_DELAY;
pub use self::session_origin::{OriginPlace, SessionOrigin};
pub use self::session_registry::SessionRegistry;
pub use self::session_view::{Attention, SessionView};
pub use self::sessions::title_from_prompt;
pub mod check_it;
pub mod job_notice;
pub mod merge_it;
mod ollama_account;
pub mod research_ask;
pub mod research_collection;
pub mod research_documents;
pub mod research_extract;
pub mod research_job;
pub mod research_menu;
pub mod research_plan;
pub mod research_review;
pub mod research_review_edit;
pub mod research_schedule;
pub mod skillgen;
pub(crate) mod slash;
pub mod spec_menu;
mod team_event_routing;
mod ui_command;
mod unstored_costs;
pub use self::ui_command::UiCommand;
pub mod websearch_probe;
pub use self::websearch_probe::{WebsearchEngineProbe, probe_websearch_engines};
pub mod websearch_settings;
pub use self::websearch_settings::{WebsearchEngineSettings, WebsearchSettings};
pub mod wrap_it;

/// Test hook: record `text` in the input history as a submitted prompt does
/// (`App::add_to_history`), so the UI-02 history-merge tests can drive two
/// windows without submitting prompts.
#[doc(hidden)]
pub fn add_to_history_for_tests(app: &mut App, text: &str) {
    app.add_to_history(text.to_string());
}

/// Whether the slash command `line` runs at once even while a turn is
/// executing (UI-01, owner decision O-04). `/quit`, `/exit` and `/cancel`
/// end or leave the turn, and `/drift off` stops drift checks in it (spec
/// `driftwatch` FR-022). `/workflow cancel` stops a run whose steps change
/// files meanwhile, and `/workflow view` is for watching a run meanwhile.
/// `/workflow edit` and `/workflow new` only open a pane. `/desk off` ends the looks at
/// shared windows, and the other `/desk` forms only show something. `/loop pause`, `/loop
/// stop` and `/loop status` are about the loop that the turn runs.
/// Queueing these behind the turn would defeat them; every other command, the
/// other `/drift` and `/workflow` forms included, queues for the next turn
/// boundary.
///
/// # Arguments
/// * `line` - the command text, with or without its leading `/`.
#[must_use]
pub fn slash_runs_mid_turn(line: &str) -> bool {
    let mut words = line.trim_start().trim_start_matches('/').split_whitespace();
    match words.next().unwrap_or_default() {
        "quit" | "exit" | "cancel" | "desk" => true,
        "loop" => {
            let rest: Vec<&str> = words.collect();
            loop_commands::LoopWord::parse(&rest.join(" "))
                .is_some_and(loop_commands::LoopWord::runs_mid_turn)
        }
        "drift" => words
            .next()
            .is_some_and(|sub| sub.eq_ignore_ascii_case("off")),
        "workflow" => words.next().is_some_and(|sub| {
            ["cancel", "view", "edit", "new"]
                .iter()
                .any(|s| sub.eq_ignore_ascii_case(s))
        }),
        _ => false,
    }
}

/// Test hook: expose the `/mcp` display-list builder to the integration test
/// suite (`tests/test_slash_commands.rs`) without widening the production
/// surface. `crate::app::slash::*` is not visible outside the `app` module.
#[doc(hidden)]
pub fn mcp_display_servers_for_tests<S, H>(
    previous: &[codemason_agent::mcp::McpServer],
    configured: &std::collections::HashMap<String, codemason_agent::McpServerConfig, S>,
    working_dir: &std::path::Path,
    live: &std::collections::HashMap<String, codemason_agent::mcp::McpStatus, H>,
) -> Vec<codemason_agent::mcp::McpServer>
where
    S: std::hash::BuildHasher,
    H: std::hash::BuildHasher,
{
    slash::mcp_display_servers(previous, configured, working_dir, live)
}

mod late_results;
mod launch;
pub mod mcp_bridge;
mod spawn;
mod startup;
pub use self::startup::StartupSession;
mod subagent_events;
mod swarm;
mod swarm_team_test;
pub mod toolchain;
pub mod undo;
mod windows;
mod workflow_drafting;
pub use self::workflow_drafting::{
    CardState, CardWorkflow, SETTLED_WORKFLOW_CARDS_MAX, WorkflowCard,
};
pub mod workflow_editor;
mod workflow_pane;
mod workflow_tab;
pub use self::workflow_tab::{TranscriptRequest, WorkflowTabRequest};
mod workflow_windows;
pub use self::workflow_windows::{EnteredWorkflow, WorkflowClosing, WorkflowId};

/// Test hook: whether the task of a workflow editor has ended and waits for the
/// housekeeping pass to adopt what it did, so a GUI test can wait for the work
/// without a frame (`tests/test_panel_windows_keys.rs` of `codemason-gui`).
#[doc(hidden)]
pub fn workflow_work_is_done_for_tests(app: &App) -> bool {
    app.workflow_work_is_done()
}

/// Test hook: take the window of the workflow `id` away, as closing it does
/// (`tests/test_workflow_windows.rs`).
#[doc(hidden)]
pub fn remove_workflow_window_for_tests(app: &mut App, id: WorkflowId) {
    app.remove_workflow_window(id);
}

/// Test hook: drive one pass of the shared sub-agent launch poll
/// (`tests/test_slash_commands.rs`, `tests/test_misc_modules_deep.rs`) without
/// widening the production surface.
#[doc(hidden)]
pub fn poll_spawn_result_for_tests(app: &mut App) {
    app.poll_subagent_launch_results();
}

/// Test hook: seed one completed launch outcome on the shared queue, as the
/// launch worker would, so a test can drive the poll's reporting arms without
/// running a real sub-agent (spec `agentssetup` D3).
#[doc(hidden)]
pub fn seed_spawn_outcome_for_tests(app: &mut App, outcome: Result<String, String>) {
    let launch = app
        .begin_subagent_launch(LaunchOrigin::SpawnCommand, "explore")
        .unwrap_or_else(|_| panic!("test hook: launch set must have room"));
    let mut queue = crate::app::session_ops::recover_poisoned(
        app.subagent_launch_results.lock(),
        "subagent_launch_results",
    );
    queue.push(SubagentLaunchOutcome { launch, outcome });
}

/// Test hook: run `f` with the open session `id` as the selected one, as the
/// delivery of a late result does (`tests/test_late_results.rs`).
#[doc(hidden)]
pub fn with_open_session_for_tests<R>(
    app: &mut App,
    id: &str,
    f: impl FnOnce(&mut App) -> R,
) -> Option<R> {
    app.with_open_session(id, f)
}

/// Test hook: run `job` as the workers of `/new` and `/spec govcreate` do
/// (`tests/test_late_results.rs`).
#[doc(hidden)]
pub fn deposit_result_for_tests<T>(
    slot: &std::sync::Mutex<Option<T>>,
    lost: impl FnOnce() -> T,
    job: impl FnOnce() -> T,
) {
    late_results::deposit_result(slot, lost, job);
}

/// Test hook: how many launches are currently registered as in flight (D3).
#[doc(hidden)]
pub fn pending_spawn_launches_for_tests(app: &App) -> usize {
    app.subagent_launches.len()
}

/// Test hook: register one launch without running it, so a test can occupy the
/// bounded launch set and assert the refusal (spec `agentssetup` D3).
#[doc(hidden)]
pub fn register_spawn_launch_for_tests(app: &mut App, agent: &str) {
    // INTENTIONAL: a refusal here is the very thing the test asserts on.
    let _ = app.begin_subagent_launch(LaunchOrigin::SpawnCommand, agent);
}

/// Test hook: drive the `SubagentComplete` transition with the event's
/// `success`, `status` and `output_file`, so a test can assert that a failed
/// or timed-out run is recorded with its real status and durable report path
/// (`tests/test_subagent_lifecycle_review.rs`).
#[doc(hidden)]
pub fn note_subagent_completed_with_status_for_tests(
    app: &mut App,
    task_id: &str,
    finish_reason: &str,
    success: bool,
    status: &str,
    output_file: Option<&std::path::Path>,
) -> Option<codemason_agent::task::ReportStatus> {
    app.note_subagent_completed(task_id, finish_reason, success, status, output_file, None)
}

/// Test hook: drive the `SubagentKilled` transition without a live run
/// (`tests/test_subagent_lifecycle_review.rs`).
#[doc(hidden)]
pub fn note_subagent_killed_for_tests(app: &mut App, task_id: &str, force: bool) -> bool {
    app.note_subagent_killed(task_id, force)
}

/// Test hook: run one autopilot continuation tick (`poll_autopilot_continue`)
/// from a test, so the settle-or-dispatch decision after `agent_complete` is
/// observable without a live event loop (`tests/test_event_handler_more.rs`).
#[doc(hidden)]
pub fn poll_autopilot_continue_for_tests(app: &mut App) {
    app.poll_autopilot_continue();
}

/// Test hook: drive the `SubagentCancelled` transition (including the snapshot
/// into the completed history) without a live sub-agent run
/// (`tests/test_agents_window_refusals.rs`, spec `agentssetup` FR-032).
#[doc(hidden)]
pub fn note_subagent_cancelled_for_tests(app: &mut App, task_id: &str) -> Option<String> {
    app.note_subagent_cancelled(task_id)
}

/// Test hook: the bridged MCP servers as `(id, origin label, defining file)`
/// rows, so the integration tests can assert that `/mcp discover` offers a
/// plugin- or connector-bridged server with its owner and the manifest that
/// declares it.
#[doc(hidden)]
pub fn bridged_discover_rows_for_tests<S: std::hash::BuildHasher>(
    working_dir: &std::path::Path,
    configured: &std::collections::HashMap<String, codemason_agent::McpServerConfig, S>,
) -> Vec<(String, &'static str, Option<std::path::PathBuf>)> {
    mcp_bridge::bridged_discover_rows(working_dir, configured)
        .into_iter()
        .map(|server| {
            let label = match &server.source {
                codemason_agent::mcp::McpDiscoverySource::Plugin { .. } => "plugin",
                codemason_agent::mcp::McpDiscoverySource::Connector { .. } => "connector",
                codemason_agent::mcp::McpDiscoverySource::SystemPath
                | codemason_agent::mcp::McpDiscoverySource::NpmGlobal { .. }
                | codemason_agent::mcp::McpDiscoverySource::McpRegistry { .. } => "discovered",
            };
            (server.id, label, server.definition_file)
        })
        .collect()
}

/// Test hook: the `/mcp remove` refusal text for a bridged id whose owner is
/// `owner`, as a plugin or a connector.
#[doc(hidden)]
pub fn bridged_removal_refusal_for_tests(server_id: &str, owner: &str, is_plugin: bool) -> String {
    let origin = if is_plugin {
        mcp_bridge::BridgeOrigin::Plugin {
            plugin_id: owner.to_string(),
        }
    } else {
        mcp_bridge::BridgeOrigin::Connector {
            connector_id: owner.to_string(),
        }
    };
    let server = mcp_bridge::BridgedMcpServer {
        id: server_id.to_string(),
        config: codemason_agent::McpServerConfig::default(),
        source_file: None,
        origin,
    };
    mcp_bridge::bridged_removal_refusal(server_id, &server)
}

/// Test hook: render the `/mcp config` report from discovery results, without
/// widening the private slash-command module.
#[doc(hidden)]
pub fn render_mcp_config_for_tests(
    locations: &[codemason_agent::mcp::McpDiscoveryLocation],
) -> String {
    slash::render_mcp_config(locations)
}

/// Test hook: re-render a parsed `/spec reverse` invocation into the
/// `/reverse` argument string, so the integration tests can assert the
/// tokenizer round-trip without widening the production surface.
#[doc(hidden)]
pub fn spec_reverse_args_for_tests(
    repo: String,
    create: Option<String>,
    depth: Option<String>,
    scaffold: Option<codemason_tools_extended::project_scaffold::ScaffoldRequest>,
    folder: Option<String>,
) -> String {
    reverse::render_spec_reverse_args_for_tests(&reverse::build_spec_reverse_args(
        repo, create, depth, scaffold, folder,
    ))
}

/// Test hook: drive the `/reverse` text grammar end to end (the production
/// `/spec reverse` path calls [`App::run_spec_reverse`] with pre-parsed args,
/// so this is the only way to exercise `parse_reverse_args` against a live
/// `App`). Kept reachable for the integration tests without widening the
/// production slash-command surface.
#[doc(hidden)]
pub fn reverse_command_for_tests(app: &mut App, args: &str) {
    app.handle_reverse_command(args);
}

pub use self::loop_dialog::{
    LoopOverrides, LoopSetupField, LoopSetupState, apply_loop_overrides, build_spec_from_state,
    handle_loop_setup_key, open_loop_setup, parse_comma_list, parse_loop_flags, parse_optional_u64,
    show_loop_help,
};

/// Shared helpers for listing installed team blueprints.
pub mod blueprints;

// Re-export the frontend-neutral status types for use in app
pub use crate::status::{StatusCategory, StatusHistory, StatusMessage};

#[cfg(test)]
mod tests;
