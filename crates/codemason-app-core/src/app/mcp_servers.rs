//! The MCP management dialog: state, row building and actions (spec
//! `mcpmanage`).
//!
//! One slot on `App` (`App::mcp_manager`) holds the dialog's tab, its rows, the
//! discovered-server list and the add form. The rows are built from the same
//! merged set `/mcp` prints (through `slash::mcp_display_servers`), so the dialog
//! and the command cannot disagree about which servers exist or what state they
//! are in (FR-007).
//!
//! Every mutation here is a call into the path the slash command already uses -
//! [`App::set_mcp_server_enabled`] for enable/disable, [`App::remove_mcp_server`]
//! for removal and `App::toggle_discovered_mcp_server` for adopting a discovered
//! server - so there is no second implementation of any of them (FR-021). The
//! only new write is the add form's, which reuses
//! [`codemason_config::Config::edit_global_config`] exactly as removal does
//! (FR-019).
//!
//! Keys are routed here by `crate::input::handle_key` while `App::mcp_manager`
//! is `Some`; the GUI draws the state in `codemason_gui::dialogs::mcp_servers`.
//!
//! Dependencies: `codemason-agent` (MCP discovery, config validation, enable
//! ledger), `codemason-config` (`McpTransport`, `McpServerConfig`) and the
//! shared [`InputField`].

use std::collections::HashMap;

use codemason_agent::McpServerConfig;
use codemason_agent::mcp::McpStatus;
use codemason_agent::mcp::discovery::DiscoveredMcpServer;
use codemason_config::McpTransport;

use crate::app::state::App;
use crate::input_event::{Key, KeyInput};
use crate::input_field::InputField;

/// The dialog's tabs, in display order (FR-002).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum McpServersTab {
    /// Every server the session has, configured and bridged (FR-005).
    #[default]
    Installed,
    /// Every server the discovery scan proposes (FR-013).
    Discover,
    /// The form that defines a new server (FR-016).
    Add,
}

impl McpServersTab {
    /// Every tab, in display order.
    pub const ALL: [Self; 3] = [Self::Installed, Self::Discover, Self::Add];

    /// The tab's label, which is also its accessible name.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Installed => "Installed",
            Self::Discover => "Discover",
            Self::Add => "Add",
        }
    }

    /// The tab after this one, wrapping.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Installed => Self::Discover,
            Self::Discover => Self::Add,
            Self::Add => Self::Installed,
        }
    }

    /// The tab before this one, wrapping.
    #[must_use]
    pub const fn previous(self) -> Self {
        match self {
            Self::Installed => Self::Add,
            Self::Discover => Self::Installed,
            Self::Add => Self::Discover,
        }
    }

    /// The tab's index in [`Self::ALL`].
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::Installed => 0,
            Self::Discover => 1,
            Self::Add => 2,
        }
    }
}

/// One row of the Installed tab (FR-005).
#[derive(Debug, Clone)]
pub struct McpServerRow {
    /// The server id the session registers it under.
    pub id: String,
    /// The wire transport (`stdio`, `sse`, `http`).
    pub transport: String,
    /// The command and its arguments for stdio, the URL otherwise.
    pub endpoint: String,
    /// The live connection status.
    pub status: McpStatus,
    /// Whether the server is switched on.
    pub enabled: bool,
    /// How many tools it advertises.
    pub tool_count: usize,
    /// The names of the tools it advertises.
    pub tool_names: Vec<String>,
    /// `codemason.json` for a configured server, `<owner label>: <id>` for a
    /// bridged one.
    pub source: String,
    /// The file that declares it.
    pub declaration: Option<String>,
    /// The owner of a bridged server, as `(label, id)`; `None` when configured.
    pub owner: Option<(String, String)>,
    /// The credential names the definition declares, never their values
    /// (FR-006, FR-023).
    pub credential_names: Vec<String>,
}

impl McpServerRow {
    /// Whether the row's definition belongs to a plugin or a connector
    /// (FR-010).
    #[must_use]
    pub fn is_bridged(&self) -> bool {
        self.owner.is_some()
    }
}

/// The fields of the add form, in display order (FR-016).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum McpAddField {
    /// The server id.
    #[default]
    Id,
    /// The transport switcher.
    Transport,
    /// The stdio command.
    Command,
    /// The stdio arguments, space-separated.
    Args,
    /// The HTTP/SSE URL.
    Url,
    /// The environment variables, `NAME=value` (FR-017).
    Env,
    /// The HTTP headers, `Name: value` (FR-017).
    Headers,
}

impl McpAddField {
    /// Every field, in display order.
    pub const ALL: [Self; 7] = [
        Self::Id,
        Self::Transport,
        Self::Command,
        Self::Args,
        Self::Url,
        Self::Env,
        Self::Headers,
    ];

    /// Whether the field holds editable text (rather than being a switcher).
    #[must_use]
    pub const fn is_text(self) -> bool {
        !matches!(self, Self::Transport)
    }

    /// The field after this one, wrapping.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Id => Self::Transport,
            Self::Transport => Self::Command,
            Self::Command => Self::Args,
            Self::Args => Self::Url,
            Self::Url => Self::Env,
            Self::Env => Self::Headers,
            Self::Headers => Self::Id,
        }
    }

    /// The field before this one, wrapping.
    #[must_use]
    pub const fn previous(self) -> Self {
        match self {
            Self::Id => Self::Headers,
            Self::Transport => Self::Id,
            Self::Command => Self::Transport,
            Self::Args => Self::Command,
            Self::Url => Self::Args,
            Self::Env => Self::Url,
            Self::Headers => Self::Env,
        }
    }

    /// The field's label, which is also its accessible name.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Id => "Server id",
            Self::Transport => "Transport",
            Self::Command => "Command",
            Self::Args => "Arguments",
            Self::Url => "URL",
            Self::Env => "Environment",
            Self::Headers => "Headers",
        }
    }

    /// The field's placeholder, saying what belongs in it.
    #[must_use]
    pub const fn placeholder(self) -> &'static str {
        match self {
            Self::Id => "filesystem",
            Self::Transport => "",
            Self::Command => "npx",
            Self::Args => "-y @modelcontextprotocol/server-filesystem \"/home/me/My Docs\"",
            Self::Url => "https://example.test/mcp",
            Self::Env => "GITHUB_TOKEN=... (one per line; Alt+Enter adds a line)",
            Self::Headers => "Authorization: Bearer ... (one per line; Alt+Enter adds a line)",
        }
    }

    /// Whether the form shows the field for `transport` (FR-016).
    ///
    /// The id, the transport switcher and the two credential lists belong to
    /// every definition, whatever its transport; a stdio definition also takes a
    /// command and its arguments, and an HTTP/SSE one takes a URL instead.
    #[must_use]
    pub const fn applies_to(self, transport: McpTransport) -> bool {
        match self {
            Self::Command | Self::Args => matches!(transport, McpTransport::Stdio),
            Self::Url => matches!(transport, McpTransport::Http | McpTransport::Sse),
            Self::Id | Self::Transport | Self::Env | Self::Headers => true,
        }
    }
}

/// The add form's contents (FR-016).
#[derive(Debug, Clone, Default)]
pub struct McpAddForm {
    /// The server id.
    pub id: InputField,
    /// The transport the definition uses.
    pub transport: McpTransport,
    /// The stdio command.
    pub command: InputField,
    /// The stdio arguments, space-separated.
    pub args: InputField,
    /// The HTTP/SSE URL.
    pub url: InputField,
    /// Environment variables, one `NAME=value` per line or comma-separated.
    pub env: InputField,
    /// HTTP headers, one `Name: value` per line or comma-separated.
    pub headers: InputField,
}

impl McpAddForm {
    /// The editable field `field` names.
    fn field_mut(&mut self, field: McpAddField) -> Option<&mut InputField> {
        match field {
            McpAddField::Id => Some(&mut self.id),
            McpAddField::Transport => None,
            McpAddField::Command => Some(&mut self.command),
            McpAddField::Args => Some(&mut self.args),
            McpAddField::Url => Some(&mut self.url),
            McpAddField::Env => Some(&mut self.env),
            McpAddField::Headers => Some(&mut self.headers),
        }
    }

    /// The editable field `field` names, for a frontend that draws it.
    #[must_use]
    pub fn field_ref(&self, field: McpAddField) -> Option<&InputField> {
        match field {
            McpAddField::Id => Some(&self.id),
            McpAddField::Transport => None,
            McpAddField::Command => Some(&self.command),
            McpAddField::Args => Some(&self.args),
            McpAddField::Url => Some(&self.url),
            McpAddField::Env => Some(&self.env),
            McpAddField::Headers => Some(&self.headers),
        }
    }

    /// The transport after this one, wrapping (FR-016).
    #[must_use]
    pub const fn next_transport(transport: McpTransport) -> McpTransport {
        match transport {
            McpTransport::Stdio => McpTransport::Http,
            McpTransport::Http => McpTransport::Sse,
            McpTransport::Sse => McpTransport::Stdio,
        }
    }

    /// Compose the definition the form describes.
    ///
    /// # Errors
    ///
    /// Returns a sentence naming the field that is wrong (FR-017), so the dialog
    /// can report it against the form rather than a raw parse error.
    pub fn to_config(&self) -> Result<(String, McpServerConfig), String> {
        let id = self
            .id
            .trimmed_text()
            .ok_or_else(|| "Server id is required".to_string())?;
        validate_id(&id)?;
        let mut config = McpServerConfig {
            type_: self.transport.clone(),
            ..McpServerConfig::default()
        };
        match self.transport {
            McpTransport::Stdio => {
                let command = self
                    .command
                    .trimmed_text()
                    .ok_or_else(|| "Command is required for a stdio server".to_string())?;
                config.command = Some(command);
                config.args = split_args(self.args.text());
            }
            McpTransport::Http | McpTransport::Sse => {
                let url = self
                    .url
                    .trimmed_text()
                    .ok_or_else(|| "URL is required for an HTTP or SSE server".to_string())?;
                config.url = Some(url);
            }
        }
        config.env =
            parse_pairs(self.env.text(), '=').map_err(|error| format!("Environment: {error}"))?;
        config.headers =
            parse_pairs(self.headers.text(), ':').map_err(|error| format!("Headers: {error}"))?;
        Ok((id, config))
    }
}

/// Split an argument line into arguments, honouring quotes (FR-016).
///
/// Splitting on whitespace alone turns `-p "/home/me/My Docs"` into three
/// arguments and keeps the quotes as literal characters, so a path with a space
/// cannot be entered at all. A double- or single-quoted run is one argument and
/// the quotes are not part of it; an unterminated quote simply runs to the end.
#[must_use]
fn split_args(raw: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut started = false;
    let mut quote: Option<char> = None;
    for ch in raw.chars() {
        match quote {
            Some(open) if ch == open => quote = None,
            Some(_) => current.push(ch),
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                started = true;
            }
            None if ch.is_whitespace() => {
                if started {
                    out.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            None => {
                current.push(ch);
                started = true;
            }
        }
    }
    if started {
        out.push(current);
    }
    out
}

/// Split a `NAME=value` / `Name: value` field into a map (FR-017).
///
/// Entries are separated by a newline only. A comma is ordinary content, so a
/// header value such as `Accept: text/html,application/xml` or an environment
/// value that carries one survives intact; splitting on commas silently turned
/// `X=a,b` into a wrong pair or a baffling error. A line is added with
/// Alt+Enter, and a pasted block carries its own.
///
/// # Errors
///
/// Returns the offending entry when one has no separator or no name.
fn parse_pairs(raw: &str, separator: char) -> Result<HashMap<String, String>, String> {
    let mut out: HashMap<String, String> = HashMap::new();
    for entry in raw
        .split('\n')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
    {
        let (name, value) = entry
            .split_once(separator)
            .ok_or_else(|| format!("'{entry}' is not of the form NAME{separator}value"))?;
        let name = name.trim();
        if name.is_empty() {
            return Err(format!("'{entry}' has no name"));
        }
        out.insert(name.to_string(), value.trim().to_string());
    }
    Ok(out)
}

/// The field after (or before) `field` that `transport` shows (FR-016).
///
/// [`McpAddField::next`] and [`McpAddField::previous`] cycle all seven fields, so
/// a transport that hides one would otherwise leave the reader focused on a field
/// nothing draws: two dead key presses, no visible focus, and typing that goes
/// into an invisible field.
///
/// Every transport shows `Id`, `Transport`, `Env` and `Headers`, so the walk
/// always terminates before it wraps.
fn shown_neighbour(field: McpAddField, transport: &McpTransport, forward: bool) -> McpAddField {
    let mut candidate = if forward {
        field.next()
    } else {
        field.previous()
    };
    for _ in 0..McpAddField::ALL.len() {
        if candidate.applies_to(transport.clone()) {
            break;
        }
        candidate = if forward {
            candidate.next()
        } else {
            candidate.previous()
        };
    }
    candidate
}

/// Check that a server id is usable as a config key and a tool-name prefix.
///
/// # Errors
///
/// Returns a sentence naming the offending character.
fn validate_id(id: &str) -> Result<(), String> {
    if id.is_empty() {
        return Err("Server id is required".to_string());
    }
    if let Some(bad) = id
        .chars()
        .find(|c| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/')))
    {
        return Err(format!(
            "Server id may use letters, digits, '-', '_', '.' and '/', not '{bad}'"
        ));
    }
    Ok(())
}

/// The dialog's whole state.
#[derive(Debug, Clone)]
pub struct McpServersState {
    /// The tab in front (FR-002).
    pub tab: McpServersTab,
    /// The Installed tab's rows (FR-005).
    pub rows: Vec<McpServerRow>,
    /// The highlighted Installed row.
    pub selected: usize,
    /// The last action's one-line result (FR-012).
    pub feedback: Option<String>,
    /// The servers the discovery scan proposed (FR-013).
    pub discover: Vec<DiscoveredMcpServer>,
    /// Whether each discovered server is enabled, parallel to `discover`.
    pub discover_enabled: Vec<bool>,
    /// The highlighted Discover row.
    pub discover_selected: usize,
    /// Whether the scan has run, so switching back to the tab does not repeat it.
    pub discover_scanned: bool,
    /// The add form's contents (FR-016).
    pub form: McpAddForm,
    /// The add form's focused field.
    pub form_field: McpAddField,
    /// The add form's error, shown against the form (FR-018).
    pub form_error: Option<String>,
    /// The server a first `r` (or Remove click) armed for removal (FR-009).
    ///
    /// Removing a configured server deletes its entry from `codemason.json`,
    /// including the `env` and `headers` values in it, and there is no undo. The
    /// first press therefore only arms the removal, and the second confirms it;
    /// Escape cancels. The id is stored rather than a bool so moving the
    /// highlight cannot confirm a removal the reader aimed at another row.
    pub pending_remove: Option<String>,
}

impl McpServersState {
    /// A state showing `rows`, with every other list empty.
    #[must_use]
    pub fn new(rows: Vec<McpServerRow>, tab: McpServersTab) -> Self {
        Self {
            tab,
            rows,
            selected: 0,
            feedback: None,
            discover: Vec::new(),
            discover_enabled: Vec::new(),
            discover_selected: 0,
            discover_scanned: false,
            form: McpAddForm::default(),
            form_field: McpAddField::Id,
            form_error: None,
            pending_remove: None,
        }
    }

    /// The highlighted Installed row, if any.
    #[must_use]
    pub fn highlighted(&self) -> Option<&McpServerRow> {
        self.rows.get(self.selected)
    }

    /// The highlighted Discover row, if any.
    #[must_use]
    pub fn highlighted_discovered(&self) -> Option<&DiscoveredMcpServer> {
        self.discover.get(self.discover_selected)
    }

    /// Whether the highlighted Discover row is enabled.
    #[must_use]
    pub fn highlighted_discovered_enabled(&self) -> bool {
        self.discover_enabled
            .get(self.discover_selected)
            .copied()
            .unwrap_or(false)
    }

    /// Keep the Installed highlight on a row.
    pub fn clamp(&mut self) {
        self.selected = self.selected.min(self.rows.len().saturating_sub(1));
    }

    /// Keep the Discover highlight on a row.
    pub fn clamp_discovered(&mut self) {
        self.discover_selected = self
            .discover_selected
            .min(self.discover.len().saturating_sub(1));
    }
}

/// Reduce a slash command's report to its one-line result for the dialog.
///
/// `/mcp` actions answer with `From: ...` followed by a blank line and the
/// `[ok]`/`[err]` line. The dialog shows that line alone (FR-012); a report
/// with no such line is passed through unchanged so nothing is swallowed.
#[must_use]
pub fn feedback_line(report: &str) -> String {
    let body = match report.split_once("\n\n") {
        Some((header, rest)) if header.starts_with("From:") => rest,
        _ => report,
    };
    body.lines()
        .map(str::trim)
        .find(|line| line.starts_with("[ok]") || line.starts_with("[err]"))
        .unwrap_or_else(|| body.trim())
        .to_string()
}

/// The credential names a definition declares, never their values (FR-023).
#[must_use]
pub fn credential_names(config: &McpServerConfig) -> Vec<String> {
    let mut names: Vec<String> = config
        .env
        .keys()
        .chain(config.headers.keys())
        .cloned()
        .collect();
    names.sort();
    names.dedup();
    names
}

impl App {
    /// Open the MCP management dialog on `tab` (FR-001, FR-002).
    ///
    /// The rows are built from the live client, so the dialog opens on the same
    /// state `/mcp` would print.
    pub async fn open_mcp_servers(&mut self, tab: McpServersTab) {
        let rows = self.mcp_server_rows().await;
        let mut state = McpServersState::new(rows, tab);
        if tab == McpServersTab::Discover {
            self.mcp_servers_scan(&mut state).await;
        }
        self.mcp_manager = Some(Box::new(state));
    }

    /// Build the Installed tab's rows from the merged, live server set
    /// (FR-005, FR-007).
    async fn mcp_server_rows(&mut self) -> Vec<McpServerRow> {
        // Re-adopt the live client so a status that changed since the last
        // adoption (a connect that finished, a server added by another window)
        // is not shown stale. `adopt_mcp_client_state` is a no-op once latched,
        // so the latch is cleared first; it is a `try_read` and cannot block.
        self.mcp_client_adopted = false;
        let processor = std::sync::Arc::clone(&self.session_processor);
        self.adopt_mcp_client_state(&processor).await;

        let configured = codemason_agent::Config::load_for(&self.cwd_path)
            .map(|cfg| cfg.mcp)
            .unwrap_or_default();
        // Build through the same helper `/mcp` uses, so the two lists agree.
        self.mcp_servers = crate::app::slash::mcp_display_servers(
            &self.mcp_servers,
            &configured,
            &self.cwd_path,
            &self.mcp_status_map,
        );
        let declared = crate::app::slash::mcp_declaration_files(&configured, &self.cwd_path);
        let owners = crate::app::slash::mcp_bridged_owners(&configured, &self.cwd_path);
        self.mcp_servers
            .iter()
            .map(|server| {
                let owner = owners
                    .get(&server.id)
                    .map(|(label, id)| ((*label).to_string(), id.clone()));
                let source = match &owner {
                    Some((label, id)) => format!("{label}: {id}"),
                    None => "codemason.json".to_string(),
                };
                let endpoint = match server.config.type_ {
                    McpTransport::Stdio => {
                        let mut invocation = server.config.command.clone().unwrap_or_default();
                        for arg in &server.config.args {
                            if !arg.is_empty() {
                                invocation.push(' ');
                                invocation.push_str(arg);
                            }
                        }
                        invocation
                    }
                    McpTransport::Sse | McpTransport::Http => {
                        server.config.url.clone().unwrap_or_default()
                    }
                };
                McpServerRow {
                    transport: server.config.type_.to_string(),
                    enabled: crate::app::slash::server_is_enabled(server, &self.mcp_enabled_map),
                    tool_count: server.tools.len(),
                    tool_names: server.tools.iter().map(|tool| tool.name.clone()).collect(),
                    source,
                    declaration: declared.get(&server.id).cloned(),
                    credential_names: credential_names(&server.config),
                    owner,
                    endpoint,
                    status: server.status.clone(),
                    id: server.id.clone(),
                }
            })
            .collect()
    }

    /// Run the discovery scan into `state` (FR-013).
    async fn mcp_servers_scan(&mut self, state: &mut McpServersState) {
        let mut found = codemason_agent::mcp::McpClient::discover().await;
        let configured = codemason_agent::Config::load_for(&self.cwd_path)
            .map(|cfg| cfg.mcp)
            .unwrap_or_default();
        found.extend(crate::app::mcp_bridge::bridged_discover_rows(
            &self.cwd_path,
            &configured,
        ));
        let ledger = codemason_agent::mcp::McpEnableLedger::load();
        state.discover_enabled = found
            .iter()
            .map(|server| {
                crate::app::state::discovered_mcp_enabled(&server.id, &configured, &ledger)
            })
            .collect();
        state.discover = found;
        state.discover_scanned = true;
        state.clamp_discovered();
    }

    /// Switch tabs, scanning for discovery the first time it is shown (FR-002).
    pub(crate) async fn mcp_servers_set_tab(&mut self, tab: McpServersTab) {
        let Some(mut state) = self.mcp_manager.take() else {
            return;
        };
        state.tab = tab;
        state.pending_remove = None;
        if tab == McpServersTab::Discover && !state.discover_scanned {
            self.mcp_servers_scan(&mut state).await;
        }
        self.mcp_manager = Some(state);
    }

    /// Toggle the highlighted Installed server (FR-008).
    ///
    /// A bridged server is toggled through the bridged path, which records only
    /// the enable ledger and never writes a `codemason.json` copy.
    pub(crate) async fn mcp_servers_toggle_selected(&mut self) {
        let Some(row) = self.mcp_manager.as_ref().and_then(|s| s.highlighted()) else {
            return;
        };
        let (id, enabled, bridged) = (row.id.clone(), row.enabled, row.is_bridged());
        if let Some(state) = self.mcp_manager.as_mut() {
            // A toggle is a decision about another action, so it drops an armed
            // removal rather than leaving it to fire on a later press.
            state.pending_remove = None;
        }
        let report = if bridged {
            self.set_bridged_mcp_server_enabled(&id, !enabled).await
        } else {
            self.set_mcp_server_enabled(&id, !enabled).await
        };
        self.mcp_servers_after_change(report).await;
    }

    /// Remove the highlighted Installed server, in two steps (FR-009, FR-010).
    ///
    /// The first call arms the removal and the second performs it: deleting the
    /// entry takes the credentials in its `env` and `headers` with it and there
    /// is no undo, so one stray key press must not do it.
    pub(crate) async fn mcp_servers_remove_selected(&mut self) {
        let Some(row) = self.mcp_manager.as_ref().and_then(|s| s.highlighted()) else {
            return;
        };
        let id = row.id.clone();
        let armed = self
            .mcp_manager
            .as_ref()
            .is_some_and(|state| state.pending_remove.as_deref() == Some(id.as_str()));
        if !armed {
            if let Some(state) = self.mcp_manager.as_mut() {
                state.pending_remove = Some(id.clone());
                state.feedback = Some(format!(
                    "Press r again to remove `{id}` and the credentials in it, or Esc to cancel"
                ));
            }
            self.status = format!("mcp: press r again to remove {id}");
            return;
        }
        if let Some(state) = self.mcp_manager.as_mut() {
            state.pending_remove = None;
        }
        let report = self.remove_mcp_server(&id).await;
        self.mcp_servers_after_change(report).await;
    }

    /// Adopt the highlighted discovered server (FR-014).
    pub(crate) async fn mcp_servers_toggle_discovered(&mut self) {
        let Some(server) = self
            .mcp_manager
            .as_ref()
            .and_then(|s| s.highlighted_discovered().cloned())
        else {
            return;
        };
        let row_enabled = self
            .mcp_manager
            .as_ref()
            .is_some_and(|state| state.highlighted_discovered_enabled());
        let (feedback, enabled) = self
            .toggle_discovered_mcp_server(&server, row_enabled)
            .await;
        let rows = self.mcp_server_rows().await;
        if let Some(state) = self.mcp_manager.as_mut() {
            state.rows = rows;
            state.clamp();
            state.feedback = Some(feedback.clone());
            if let Some(row) = state.discover_enabled.get_mut(state.discover_selected) {
                *row = enabled;
            }
        }
        self.status = feedback;
    }

    /// Apply a slash command's report to the dialog and rebuild its rows
    /// (FR-011, FR-012, FR-022).
    async fn mcp_servers_after_change(&mut self, report: String) {
        let rows = self.mcp_server_rows().await;
        let feedback = feedback_line(&report);
        if let Some(state) = self.mcp_manager.as_mut() {
            state.rows = rows;
            state.clamp();
            state.feedback = Some(feedback.clone());
        }
        self.status = feedback;
    }

    /// Write the add form's definition to the user-global `codemason.json`,
    /// connect it and show it (FR-016 - FR-020).
    ///
    /// # Errors
    ///
    /// Returns the sentence to show against the form: a field that is wrong
    /// (FR-017), a definition that fails validation (FR-018), or an id that is
    /// already in use (FR-019).
    pub async fn mcp_servers_submit_add(&mut self) -> Result<String, String> {
        let Some(state) = self.mcp_manager.as_ref() else {
            return Err("The dialog is closed".to_string());
        };
        let (id, config) = state.form.to_config()?;
        codemason_agent::mcp::validate_mcp_config(&id, &config)
            .map_err(|error| error.to_string())?;

        // FR-019: an existing id is refused, whether it is configured or bridged,
        // rather than silently overwritten.
        let configured = codemason_agent::Config::load_for(&self.cwd_path)
            .map(|cfg| cfg.mcp)
            .unwrap_or_default();
        if configured.contains_key(&id) {
            return Err(format!("`{id}` is already configured"));
        }
        if crate::app::mcp_bridge::find_bridged(&self.cwd_path, &configured, &id).is_some() {
            return Err(format!("`{id}` is declared by a plugin or a connector"));
        }

        let value = serde_json::to_value(&config)
            .map_err(|error| format!("could not encode the definition: {error}"))?;
        let entry_id = id.clone();
        let path = codemason_agent::Config::edit_global_config(|object| {
            let mcp = object
                .entry("mcp".to_string())
                .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
            let Some(map) = mcp.as_object_mut() else {
                anyhow::bail!("the 'mcp' key in codemason.json is not an object");
            };
            if map.contains_key(&entry_id) {
                anyhow::bail!("`{entry_id}` is already configured");
            }
            map.insert(entry_id.clone(), value.clone());
            Ok(true)
        })
        .map_err(|error| format!("could not write the definition: {error}"))?;

        // The write went to the file the client loads from, so both caches must
        // see it before the server is connected.
        codemason_agent::Config::invalidate_load_cache();
        self.session_processor.invalidate_config_cache();

        let report = self.set_mcp_server_enabled(&id, true).await;
        let rows = self.mcp_server_rows().await;
        let message = format!(
            "{} - added `{id}` to {}",
            feedback_line(&report),
            path.display()
        );
        if let Some(state) = self.mcp_manager.as_mut() {
            state.rows = rows;
            state.selected = state
                .rows
                .iter()
                .position(|row| row.id == id)
                .unwrap_or(state.selected);
            state.tab = McpServersTab::Installed;
            state.form = McpAddForm::default();
            state.form_field = McpAddField::Id;
            state.form_error = None;
            state.feedback = Some(message.clone());
            state.clamp();
        }
        self.status = message.clone();
        Ok(message)
    }
}

/// Handle a key while the MCP management dialog is open (FR-004).
///
/// `Ctrl+Tab` and `Ctrl+BackTab` change tab on every tab. They are the tab keys
/// because no character the add form can hold is spent on navigation: `[`, `]`
/// and `,` all type normally, which an IPv6 URL literal such as
/// `http://[::1]:8080/mcp` or a comma-bearing header value needs.
///
/// In `Installed`/`Discover` the arrows (or `j`/`k`) move the highlight, `Space`
/// applies the tab's action, `r` removes the highlighted configured server, and
/// `Tab`/`BackTab` (or the left/right arrows) also change tab. In `Add` the
/// arrows and `Tab`/`BackTab` move between the fields the transport shows,
/// `Enter` submits, `Alt+Enter` starts a new line, and every other key edits the
/// focused field; the transport switcher cycles with the arrows or `Space`.
pub async fn handle_mcp_servers_key(app: &mut App, key: KeyInput) {
    if key.key == Key::Esc {
        // An armed removal is cancelled first: Escape answers the prompt it
        // raised, and only a second Escape closes the dialog.
        if let Some(state) = app.mcp_manager.as_mut()
            && state.pending_remove.take().is_some()
        {
            state.feedback = Some("Removal cancelled".to_string());
            return;
        }
        app.mcp_manager = None;
        return;
    }
    let Some(tab) = app.mcp_manager.as_ref().map(|state| state.tab) else {
        return;
    };
    if key.mods.ctrl {
        match key.key {
            Key::Tab => {
                app.mcp_servers_set_tab(tab.next()).await;
                return;
            }
            Key::BackTab => {
                app.mcp_servers_set_tab(tab.previous()).await;
                return;
            }
            _ => {}
        }
    }
    if tab == McpServersTab::Add {
        handle_add_key(app, key).await;
        return;
    }

    let is_installed = tab == McpServersTab::Installed;
    match key.key {
        Key::Tab | Key::Right => app.mcp_servers_set_tab(tab.next()).await,
        Key::BackTab | Key::Left => app.mcp_servers_set_tab(tab.previous()).await,
        Key::Up | Key::Char('k') => {
            if let Some(state) = app.mcp_manager.as_mut() {
                // Moving the highlight drops an armed removal: it names the row
                // the reader aimed at, and a second `r` elsewhere must not fire it.
                state.pending_remove = None;
                if is_installed {
                    state.selected = state.selected.saturating_sub(1);
                } else {
                    state.discover_selected = state.discover_selected.saturating_sub(1);
                }
            }
        }
        Key::Down | Key::Char('j') => {
            if let Some(state) = app.mcp_manager.as_mut() {
                state.pending_remove = None;
                if is_installed {
                    let last = state.rows.len().saturating_sub(1);
                    if state.selected < last {
                        state.selected += 1;
                    }
                } else {
                    let last = state.discover.len().saturating_sub(1);
                    if state.discover_selected < last {
                        state.discover_selected += 1;
                    }
                }
            }
        }
        Key::Home => {
            if let Some(state) = app.mcp_manager.as_mut() {
                state.pending_remove = None;
                if is_installed {
                    state.selected = 0;
                } else {
                    state.discover_selected = 0;
                }
            }
        }
        Key::End => {
            if let Some(state) = app.mcp_manager.as_mut() {
                state.pending_remove = None;
                if is_installed {
                    state.selected = state.rows.len().saturating_sub(1);
                } else {
                    state.discover_selected = state.discover.len().saturating_sub(1);
                }
            }
        }
        Key::Char(' ') => {
            if is_installed {
                app.mcp_servers_toggle_selected().await;
            } else {
                app.mcp_servers_toggle_discovered().await;
            }
        }
        Key::Char('r') if is_installed => app.mcp_servers_remove_selected().await,
        _ => {}
    }
}

/// Handle a key while the add tab is in front (FR-016 - FR-019).
async fn handle_add_key(app: &mut App, key: KeyInput) {
    let Some(state) = app.mcp_manager.as_ref() else {
        return;
    };
    let field = state.form_field;
    let transport = state.form.transport.clone();
    match key.key {
        // Alt+Enter starts a new line, so the `NAME=value`-per-line entry form
        // FR-017 names first is reachable by typing; plain Enter submits.
        Key::Enter if key.mods.alt => {
            if let Some(state) = app.mcp_manager.as_mut()
                && let Some(text) = state.form.field_mut(field)
            {
                text.insert_char('\n');
                state.form_error = None;
            }
        }
        // A hidden field is skipped rather than focused: the form draws only the
        // fields the transport shows (FR-016).
        Key::Tab | Key::Down => {
            if let Some(state) = app.mcp_manager.as_mut() {
                state.form_field = shown_neighbour(field, &transport, true);
            }
        }
        Key::BackTab | Key::Up => {
            if let Some(state) = app.mcp_manager.as_mut() {
                state.form_field = shown_neighbour(field, &transport, false);
            }
        }
        Key::Left | Key::Right | Key::Char(' ') if field == McpAddField::Transport => {
            let next = McpAddForm::next_transport(transport);
            if let Some(state) = app.mcp_manager.as_mut() {
                state.form.transport = next.clone();
                // The new transport may hide the field that had focus (Command
                // and Arguments for HTTP/SSE, URL for stdio), which would strand
                // it on a field nothing draws.
                if !state.form_field.applies_to(next.clone()) {
                    state.form_field = McpAddField::ALL
                        .into_iter()
                        .find(|candidate| candidate.applies_to(next.clone()))
                        .unwrap_or(McpAddField::Id);
                }
            }
        }
        Key::Enter => match app.mcp_servers_submit_add().await {
            Ok(message) => {
                if let Some(state) = app.mcp_manager.as_mut() {
                    state.feedback = Some(message);
                    state.form_error = None;
                }
            }
            Err(error) => {
                if let Some(state) = app.mcp_manager.as_mut() {
                    state.form_error = Some(error);
                }
            }
        },
        // A paste arrives as its characters, one press each. A newline is the
        // credential lists' separator and has no place in a one-line field, so it
        // becomes a space there (and the line is kept in Env and Headers).
        Key::Char('\n') | Key::Char('\t')
            if !matches!(field, McpAddField::Env | McpAddField::Headers) =>
        {
            if let Some(state) = app.mcp_manager.as_mut()
                && let Some(text) = state.form.field_mut(field)
            {
                text.insert_char(' ');
                state.form_error = None;
            }
        }
        _ => {
            if let Some(state) = app.mcp_manager.as_mut()
                && let Some(text) = state.form.field_mut(field)
            {
                text.handle_key(key);
                state.form_error = None;
            }
        }
    }
}
