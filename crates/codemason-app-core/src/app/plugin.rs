//! TUI `/plugins` command surface (spec `plugins` T-014; FR-006, FR-014).
//!
//! `/plugins <sub> [args...]` is dispatched here. The heavy lifting lives in the
//! `codemason-plugins` crate: [`run_store_command`] (add/remove),
//! [`run_control_command`] (list/enable/disable), [`run_test_command`] (test),
//! and [`render_help`] (help, a bare `/plugins`, or an unrecognised
//! subcommand). This module adds the TUI-side glue: [`handle_plugins_command`]
//! parses the subcommand, renders usage for the help/bare/unknown cases, and
//! forwards the rest to the shared entry points with an ephemeral
//! [`PluginSession`].
//!
//! ## Scope
//!
//! This module owns the `/plugins` family only (FR-006, FR-014). The JavaScript
//! of enabled plugins runs in the session processor's per-project hosts
//! ([`codemason_agent::plugin_host`]). Every subcommand that changes the store
//! re-resolves the contributed slash surface and has those hosts follow the
//! change ([`App::refresh_plugin_command_surface`](crate::app::App)), so a
//! plugin installed mid-session is usable without a restart.
//!
//! ## `!Send` sandbox contexts
//!
//! The plugin manager owns `rquickjs` sandbox contexts, which are `!Send` and
//! `!Sync`. The [`PluginSession`] a subcommand uses is therefore created, used, and dropped
//! entirely inside one synchronous [`handle_plugins_command`] call - it is
//! never stored on [`App`](crate::app::App) and never crosses an `.await`, so
//! `App` stays `Send + Sync` for the async event loop.

use crate::app::StoreCacheKey;
use codemason_connectors::CategoryFilter;
use codemason_plugins::{
    PLUGIN_SUBCOMMANDS, StoreKind, render_help, run_plugin_subcommand, store_and_config,
    subcommand_of,
};

/// Dispatch a `/plugins <args>` invocation.
///
/// Returns `Some(report)` for a management report to print in the message
/// window, or `None` when the invocation opened the plugin-store browse panel
/// (`/plugins codex`, `/plugins claude`), which owns the screen and prints
/// nothing.
///
/// `app` is borrowed to read the live tool-name set for collision rejection
/// (FR-024) and to open the browse panel (FR-007); nothing is stored on it.
///
/// A bare `/plugins`, `/plugins help`, and an unrecognised subcommand all
/// render the usage block and create no files (FR-014).
#[must_use]
pub(super) fn handle_plugins_command(app: &mut crate::app::App, args: &str) -> Option<String> {
    let result = dispatch_plugins_command(app, args);
    // A marketplace add/remove changes what the store index lists, so the
    // cached index is dropped and refetched whatever the command reported.
    let args = args.trim();
    let sub = subcommand_of(args);
    if sub == "marketplace" {
        let rest = args.strip_prefix(sub).map(str::trim_start).unwrap_or("");
        if let Some(kind) = marketplace_mutation_target(rest) {
            app.marketplace_changed(StoreCacheKey::Plugins(kind));
        }
    }
    // A removal changes what is installed, so an open plugin store re-derives
    // its installed rows (the browser's Uninstall runs this command).
    if sub == "remove"
        && let Some(id) = args
            .strip_prefix(sub)
            .and_then(|rest| rest.split_whitespace().next())
    {
        app.plugin_store_removed(id);
    }
    // Every subcommand that changes what the store contributes - an install, a
    // removal, an enable or a disable - changes the plugin-contributed slash
    // surface, so it is re-resolved before the next `/` menu build. A refused
    // command changes nothing on disk, so the re-read is harmless.
    if matches!(sub, "add" | "remove" | "enable" | "disable") {
        app.refresh_plugin_command_surface();
    }
    result
}

/// The store a `/plugins marketplace <rest>` invocation adds to or removes from.
///
/// `rest` is the text after `marketplace`. Returns `Some(kind)` for
/// `<codex|claude> add|remove ...` and `None` for `show`, `list` and anything
/// else, none of which change the configured marketplaces.
#[must_use]
pub fn marketplace_mutation_target(rest: &str) -> Option<StoreKind> {
    let mut tokens = rest.split_whitespace();
    let kind = StoreKind::from_token(tokens.next()?)?;
    match tokens.next()? {
        "add" | "remove" => Some(kind),
        _ => None,
    }
}

/// Runs the `/plugins` subcommand ladder; see [`handle_plugins_command`].
fn dispatch_plugins_command(app: &mut crate::app::App, args: &str) -> Option<String> {
    let args = args.trim();
    // A bare `/plugins` renders usage (FR-014).
    if args.is_empty() {
        return Some(render_help(""));
    }

    let sub = subcommand_of(args);
    let rest = args.strip_prefix(sub).map(str::trim_start).unwrap_or("");

    // `/plugins codex` and `/plugins claude` open the browse panel (FR-002,
    // FR-007). The launch resolves the effective endpoint for the store at this
    // moment (NFR-002): a non-empty `plugins.stores.<name>.url` wins, otherwise
    // the compiled default applies. A config with no `plugins.stores` block
    // therefore still opens the panel and starts the default-endpoint fetch
    // rather than reporting a configuration error (FR-027, FR-029, FR-030).
    if let Some(kind) = StoreKind::from_token(sub) {
        // A disabled subsystem is inert: report and open no panel (SPEC
        // configuration schema).
        if !store_and_config(&app.cwd_path).1.is_enabled() {
            return Some(codemason_plugins::disabled_subsystem_report(sub));
        }
        let (query, category, refresh) = parse_store_launch(rest);
        app.open_plugin_store_category(kind, &query, refresh, category);
        return None;
    }

    // `/plugins stores --check` contacts each store endpoint to report
    // availability and catalogue size. The fetch must not block the UI thread,
    // so it is spawned off-loop and the finished report is appended by
    // `poll_plugin_store_probe_result` on a later frame; the acknowledgement
    // below renders immediately. A plain `/plugins stores` stays a pure config
    // read and falls through to the shared dispatch ladder unchanged.
    if sub == "stores" && codemason_plugins::stores_check_requested(rest) {
        app.begin_plugin_store_probe();
        return Some("From: /plugins stores\n\nChecking store availability...".to_string());
    }

    let known = PLUGIN_SUBCOMMANDS.contains(&sub);
    // `/plugins marketplace` is only recognised with a valid sub-subcommand
    // (`show`, or `<codex|claude> add|remove|list`); anything else renders the
    // usage block, exactly like an unrecognised subcommand (FR-014, FR-048).
    if sub == "marketplace" && !codemason_plugins::marketplace_command_requested(rest) {
        return Some(render_help(sub));
    }
    // `help` and any unrecognised subcommand both render the usage block
    // (FR-014); a bare `/plugins` is handled above.
    if sub == "help" || !known {
        return Some(render_help(sub));
    }

    let workdir = app.cwd_path.clone();
    // A plugin's `mcpServers` entry is a separate process, so the number of tools
    // it exposes is only known after it connects - never derivable from the
    // manifest. `--mcp` is meaningful on `list` only: gate on the subcommand
    // so `/plugins remove foo --mcp` still executes the removal rather than
    // silently printing the MCP inventory.
    if sub == "list" && parses_mcp_flag(rest) {
        return Some(render_mcp_tool_report(app));
    }
    // `/plugins list [--verbose]` opens the interactive panel (FR-009): the plugin
    // table pinned at the top and the capability blocks listed at the end of the
    // same scrollable body. The disabled-subsystem notice has no table to browse,
    // so it stays a text report (the master-switch guard above renders it).
    if sub == "list" && store_and_config(&workdir).1.is_enabled() {
        let verbose = rest
            .split_whitespace()
            .any(|token| token == "--verbose" || token == "-v");
        let counts = live_mcp_tool_counts(app);
        app.plugins_list = Some(crate::app::state::plugins_list_state(
            &workdir, verbose, &counts,
        ));
        return None;
    }
    // Seed the collision surface (FR-024) from the live session: built-in tool
    // names plus the `SLASH_COMMANDS` triggers, then run the shared dispatch
    // ladder (store / test / control). The control subcommands drive an ephemeral
    // session whose sandbox contexts are dropped on return.
    let report = run_plugin_subcommand(
        &workdir,
        sub,
        rest,
        app.session_processor
            .tool_registry
            .list()
            .into_iter()
            .collect(),
        crate::app::state::SLASH_COMMANDS
            .iter()
            .map(|c| c.trigger.to_string())
            .collect(),
        &live_mcp_tool_counts(app),
    )
    .unwrap_or_else(|| render_help(sub));
    Some(report)
}

/// The live MCP tool count per bridged server id, for the `/plugins list`
/// renderer's `mcp_tool_counts` map (FR-030).
///
/// The count can only come from the live client: a plugin manifest declares
/// which servers to start, never how many tools they advertise. `App::mcp_servers`
/// is the TUI's copy of that client state, keyed by the bridged id
/// (`<plugin-id>.<server>`) - the same key the renderer reports, so no lookup by
/// declared server name is needed. A server with no tools yet is absent, and the
/// renderer prints `?` (unknown), not `0`.
fn live_mcp_tool_counts(app: &crate::app::App) -> std::collections::BTreeMap<String, usize> {
    app.mcp_servers
        .iter()
        .filter(|server| !server.tools.is_empty())
        .map(|server| (server.id.clone(), server.tools.len()))
        .collect()
}

/// The `--mcp` flag, accepted anywhere in the argument tail.
fn parses_mcp_flag(args: &str) -> bool {
    args.split_whitespace().any(|token| token == "--mcp")
}

/// Render the live MCP tool inventory a `/plugins list --mcp` invocation prints.
///
/// The tool list comes from the session's live MCP client (`App::mcp_servers`,
/// kept current by `adopt_mcp_client_state`), keyed by bridged server id, so it
/// covers plugin-contributed servers (`<plugin-id>.<server>`) and configured
/// servers alike.
fn render_mcp_tool_report(app: &crate::app::App) -> String {
    let mut out = String::from("From: /plugins list --mcp\nMCP tool inventory:\n\n");
    if app.mcp_servers.is_empty() {
        out.push_str("  (no MCP servers configured)\n");
        out.push_str(
            "  Enabled plugins that declare an 'mcpServers' section are bridged at startup.\n",
        );
        return out;
    }
    // One row per (server, tool) pair, so the bridged tool name lines up beside
    // the server's own name in the GUI's Markdown viewer.
    let mut rows: Vec<Vec<String>> = Vec::new();
    for server in &app.mcp_servers {
        let tools = crate::text_utils::pluralize(server.tools.len(), "tool", "tools");
        if server.tools.is_empty() {
            rows.push(vec![
                crate::app::mdtable::cell(&server.id),
                crate::app::mdtable::cell(&server.status.to_string()),
                String::new(),
                String::new(),
                tools,
            ]);
            continue;
        }
        for tool in &server.tools {
            rows.push(vec![
                crate::app::mdtable::cell(&server.id),
                crate::app::mdtable::cell(&server.status.to_string()),
                crate::app::mdtable::cell(&tool.name),
                crate::app::mdtable::cell(&crate::app::slash::mcp_codemason_tool_name(
                    &server.id, &tool.name,
                )),
                tools.clone(),
            ]);
        }
    }
    out.push_str(&crate::app::mdtable::table(
        &["Server", "Status", "Tool", "Bridged name", "Tools"],
        rows,
    ));
    let connected = app
        .mcp_servers
        .iter()
        .filter(|s| s.status == codemason_agent::mcp::McpStatus::Connected)
        .count();
    out.push_str(&format!(
        "\n{}/{} server(s) connected\n",
        connected,
        app.mcp_servers.len()
    ));
    out
}

/// Parse the optional trailing arguments of a store-browser launch
/// (`/plugins codex [query] [--category <name>] [--refresh]`).
///
/// Returns the pre-filled search query (FR-020), the category filter requested by
/// `--category` (`ALL` when absent; `catnav` FR-022), and whether a cache-bypassing
/// re-fetch was requested (FR-021). `--refresh` and `--category <name>` are
/// accepted anywhere and are removed from the query tokens, so a pre-filled query
/// may contain spaces. A missing `--category` value degrades to the unfiltered
/// `ALL` selection so a malformed flag never filters everything out. The category
/// value is validated against the categories the fetched index actually carries
/// once the off-loop fetch lands (see [`crate::app::App::poll_store_cache`]),
/// so an unknown value renders the panel's inline refusal rather than an empty list.
#[must_use]
fn parse_store_launch(rest: &str) -> (String, CategoryFilter, bool) {
    let mut refresh = false;
    let mut category = CategoryFilter::all();
    let mut query_tokens: Vec<&str> = Vec::new();
    let mut tokens = rest.split_whitespace();
    while let Some(token) = tokens.next() {
        if token == "--refresh" {
            refresh = true;
        } else if token == "--category" {
            if let Some(name) = tokens.next() {
                category = CategoryFilter::parse(name);
            }
        } else {
            query_tokens.push(token);
        }
    }
    (query_tokens.join(" "), category, refresh)
}

/// Toggle one plugin's enabled state from the `/plugins list` panel (spec
/// `plugins` FR-009, FR-011, FR-012).
///
/// `plugin_id` is the plugin to toggle and `currently_enabled` its state as the
/// panel last rendered it: `true` disables, `false` enables, mirroring the
/// `/mcp discover` dialog's `Space` toggle. The change is persisted through the
/// shared control path ([`codemason_plugins::run_plugin_subcommand`] with
/// `enable`/`disable`) and the panel is rebuilt so the state column and the
/// contributions block reflect the new state, with the cursor kept on the
/// toggled row. An enable/disable also changes the plugin-contributed slash
/// commands, so the session command surface is re-resolved.
///
/// Returns an `[ok]`/`[x]`-prefixed feedback line for the panel's feedback row.
#[must_use]
#[allow(
    clippy::redundant_pub_crate,
    reason = "re-exported crate-wide from `app`; plain `pub` trips `unreachable_pub`"
)]
pub(crate) fn toggle_plugin_enabled(
    app: &mut crate::app::App,
    plugin_id: &str,
    currently_enabled: bool,
) -> String {
    let workdir = app.cwd_path.clone();
    if !store_and_config(&workdir).1.is_enabled() {
        return "[x] plugin subsystem is disabled (plugins.enabled = false)".to_string();
    }

    let sub = if currently_enabled {
        "disable"
    } else {
        "enable"
    };
    let report = run_plugin_subcommand(
        &workdir,
        sub,
        plugin_id,
        app.session_processor
            .tool_registry
            .list()
            .into_iter()
            .collect(),
        crate::app::state::SLASH_COMMANDS
            .iter()
            .map(|c| c.trigger.to_string())
            .collect(),
        &live_mcp_tool_counts(app),
    )
    .unwrap_or_else(|| render_help(sub));
    let ok = !report.contains("[err]");

    // A live enable/disable changes the plugin-contributed slash commands and
    // skill directories; the session command surface must adopt the new set so
    // the `/` menu and help stay in step with the store.
    if ok {
        app.refresh_plugin_command_surface();
    }

    // Rebuild the panel from the persisted state, keeping the cursor where it
    // was so a toggle does not scroll the list.
    let verbose = app.plugins_list.as_ref().is_some_and(|s| s.verbose);
    let selected = app.plugins_list.as_ref().map_or(0, |s| s.selected);
    let counts = live_mcp_tool_counts(app);
    if let Some(state) = app.plugins_list.as_mut() {
        *state = crate::app::state::plugins_list_state(&workdir, verbose, &counts);
        let last = state.view.body.len().saturating_sub(1);
        state.selected = selected.min(last);
    }

    if ok {
        format!(
            "[ok] '{plugin_id}' {}",
            if currently_enabled {
                "disabled"
            } else {
                "enabled"
            }
        )
    } else {
        format!(
            "[x] could not {} '{plugin_id}'",
            if currently_enabled {
                "disable"
            } else {
                "enable"
            }
        )
    }
}

impl crate::app::App {
    /// Re-resolve everything the enabled plugins contribute to the slash
    /// surface (spec `plugins` FR-031).
    ///
    /// A plugin contributes on two surfaces: the `commands/*.md` prompt commands
    /// ([`App::plugin_commands`](crate::app::App)) and the `skills/` directories
    /// skill discovery scans. An install, a removal and an enable/disable can
    /// change either, so both are re-read here, and the cached user-invocable
    /// skill registry is dropped so the next `/` menu build reloads it: without
    /// that, a plugin installed mid-session contributes nothing to the `/` menu
    /// until the project is switched or the app restarted, which reads as
    /// "installed but dead".
    ///
    /// The user commands (`commands/*.md`) are re-resolved with the others
    /// because their set depends on the skills: a command whose name a skill
    /// already holds is excluded when it loads
    /// ([`user_commands_for_surface`](crate::app::state::user_commands_for_surface)).
    /// Leaving that list stale would let dispatch run a user command for a name
    /// the menu now offers as the plugin's skill - `try_user_command` resolves
    /// before `try_plugin_command` - and would keep a command missing after the
    /// plugin holding its name is disabled or removed. This is the same pair the
    /// project-switch path refreshes.
    ///
    /// The plugin JavaScript running in every open project follows the change as
    /// well (FR-011, FR-012).
    pub fn refresh_plugin_command_surface(&mut self) {
        self.resolve_plugin_commands();
        self.user_commands = crate::app::state::user_commands_for_surface(&self.cwd_path);
        self.cached_skill_registry = None;
        self.session_processor.sync_plugin_hosts();
        self.reload_window_menus();
    }

    /// Runs the plugins of `cwd_path` after it changed, and lists what the
    /// menus offer there. Plugin stores and commands go by directory, so two
    /// directories of one repository can differ.
    ///
    /// The menus change together, because they are kept for the session windows
    /// under the directory they belong to.
    pub(crate) fn follow_plugin_directory(&mut self) {
        self.session_processor.open_plugin_host(&self.cwd_path);
        if self.follow_window_menus() {
            return;
        }
        self.cached_skill_registry = None;
        self.resolve_plugin_commands();
        self.user_commands = crate::app::state::user_commands_for_surface(&self.cwd_path);
        let diagnostics = self.reload_custom_agents();
        self.log_agent_diagnostics(&diagnostics);
    }

    /// Logs why custom agents were skipped or renamed.
    pub(crate) fn log_agent_diagnostics(&mut self, diagnostics: &[String]) {
        for diagnostic in diagnostics {
            self.push_log_no_agent(crate::app::LogLevel::Warn, format!("[agents] {diagnostic}"));
        }
    }

    /// Re-reads the focused project's plugin commands from the installed plugins
    /// and from the ones that are running.
    pub(crate) fn resolve_plugin_commands(&mut self) {
        self.running_plugin_commands = self
            .session_processor
            .running_plugin_commands(&self.cwd_path);
        self.plugin_commands = crate::app::state::plugin_commands_with_running(
            &self.cwd_path,
            &self.running_plugin_commands,
        );
    }

    /// Adopts commands that plugins registered, or withdrew, since the last look
    /// (spec `plugins` FR-031). Plugins load in the background, so a command that
    /// exists only in a plugin's JavaScript turns up after the project opened.
    pub(crate) fn adopt_running_plugin_commands(&mut self) {
        let running = self
            .session_processor
            .running_plugin_commands(&self.cwd_path);
        if running != self.running_plugin_commands {
            self.resolve_plugin_commands();
        }
    }
}
