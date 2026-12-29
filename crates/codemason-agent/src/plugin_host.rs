//! Plugin JavaScript in live sessions: one host per open project (spec
//! `plugins` FR-005, FR-008, FR-011, FR-012, FR-015).
//!
//! A [`PluginHost`] is one thread that owns a [`PluginSession`]. The sandbox
//! contexts are `!Send`, so everything that touches them happens on that thread
//! and the rest of the program talks to it over a channel. Calls run one at a
//! time; the sandbox time limit bounds each of them.
//!
//! [`PluginHosts`] keeps the hosts by project and adds a project's plugin tools
//! to the registry its sessions use. The shared base registry never holds them,
//! so a plugin stored in one project is not offered in another. A project here
//! is the directory whose `.codemason/plugins` a session's `/plugins` commands
//! use ([`codemason_plugins::project_store_root`]), so the two always agree.
//!
//! A host stops when nothing refers to it any more: the tools handed to a turn
//! keep it alive, so closing a project does not break a running turn.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};

use codemason_plugins::{
    LoadReport, PluginCommandAdapter, PluginCommandDef, PluginSession, PluginSurface,
    PluginToolAdapter, StoreDirs,
};
use codemason_tools_core::Tool as _;
use parking_lot::Mutex;
use serde_json::Value;
use tokio::sync::{oneshot, watch};

use crate::event::{Event, EventBus};
use crate::tool::{Tool, ToolContext, ToolOutput, ToolRegistry};

/// What a [`PluginHost`]'s thread is asked to do.
enum Request {
    /// Call a tool by its registered name.
    Execute {
        tool: String,
        args: Value,
        reply: oneshot::Sender<anyhow::Result<ToolOutput>>,
    },
    /// Call a slash command by its plugin and its own name.
    Command {
        plugin_id: String,
        name: String,
        args: String,
        reply: oneshot::Sender<anyhow::Result<String>>,
    },
    /// Follow the enable ledger; see [`PluginSession::sync`].
    Sync,
}

/// The names a host's plugins do not get, because something else has them.
#[derive(Debug, Clone, Default)]
struct ReservedNames {
    tools: BTreeSet<String>,
    commands: BTreeSet<String>,
}

/// What the host thread publishes for the rest of the program.
#[derive(Debug, Default)]
struct Published {
    /// The callable tools.
    tools: Vec<Arc<PluginToolAdapter>>,
    /// Raised whenever `tools` changes.
    version: u64,
    /// The slash commands with a JavaScript handler, each with its plugin's id.
    commands: Vec<(String, PluginCommandDef)>,
    /// Plugin messages no session has been shown yet.
    messages: Vec<String>,
}

/// State shared between a [`PluginHost`] and its thread.
#[derive(Debug)]
struct Shared {
    published: Mutex<Published>,
    /// Loads (the first one and every sync) still to finish.
    loading: watch::Sender<usize>,
}

/// Withdraws the tools and wakes waiting turns when the host thread ends for
/// any reason, a panic included.
struct EndOfThread(Arc<Shared>);

impl Drop for EndOfThread {
    fn drop(&mut self) {
        let mut published = self.0.published.lock();
        published.tools.clear();
        published.commands.clear();
        published.version += 1;
        drop(published);
        self.0.loading.send_replace(0);
    }
}

/// The plugins of one project, running on their own thread.
#[derive(Debug)]
pub struct PluginHost {
    requests: mpsc::Sender<Request>,
    shared: Arc<Shared>,
}

impl PluginHost {
    /// Starts the thread, which begins loading the enabled plugins at once.
    fn spawn(
        dirs: StoreDirs,
        config: codemason_config::PluginsConfig,
        reserved: ReservedNames,
    ) -> std::io::Result<Self> {
        let (requests, inbox) = mpsc::channel();
        let shared = Arc::new(Shared {
            published: Mutex::default(),
            loading: watch::Sender::new(1),
        });
        let thread_shared = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("plugin-host".to_string())
            .spawn(move || run_host(dirs, config, reserved, inbox, thread_shared))?;
        Ok(Self { requests, shared })
    }

    /// Waits until every load asked for so far has finished.
    async fn loaded(&self) {
        let mut loading = self.shared.loading.subscribe();
        // An error means the sender is gone, which `self.shared` rules out.
        let _ = loading.wait_for(|pending| *pending == 0).await; // INTENTIONAL: see above
    }

    /// Asks the thread to follow the enable ledger.
    fn sync(&self) {
        self.shared.loading.send_modify(|pending| *pending += 1);
        if self.requests.send(Request::Sync).is_err() {
            // The thread ended, so nothing will count this load down.
            self.shared.loading.send_replace(0);
        }
    }

    /// Sends a session the plugin messages nobody has been shown yet.
    fn show_messages(&self, session_id: &str, event_bus: &EventBus) {
        let messages = std::mem::take(&mut self.shared.published.lock().messages);
        for message in messages {
            event_bus.publish(Event::AgentNotice {
                session_id: session_id.to_string(),
                message,
            });
        }
    }
}

/// The host thread: loads the plugins, then serves requests until the last
/// [`PluginHost`] handle is gone.
fn run_host(
    dirs: StoreDirs,
    config: codemason_config::PluginsConfig,
    reserved: ReservedNames,
    inbox: mpsc::Receiver<Request>,
    shared: Arc<Shared>,
) {
    let end = EndOfThread(shared);
    let shared = &end.0;
    // Dropped before `end`, so that a sync sent while the thread ends either
    // fails or is counted down by `end`; no turn waits for it forever.
    let inbox = inbox;
    let mut surface = HostSurface {
        reserved,
        tools: BTreeMap::new(),
        commands: BTreeSet::new(),
    };
    let mut session = PluginSession::start(dirs, config, &mut surface);
    log_failures(session.reports());
    for refused in session.registrations().iter().filter(|r| r.error.is_some()) {
        tracing::warn!(plugin = %refused.plugin_id, error = ?refused.error, "plugin not registered");
    }
    publish(&session, &surface, shared);
    shared.loading.send_modify(|pending| *pending -= 1);

    while let Ok(request) = inbox.recv() {
        match request {
            Request::Execute { tool, args, reply } => {
                // The turn was cancelled while this call waited its turn.
                if reply.is_closed() {
                    continue;
                }
                let (result, unloaded) = session.execute_tool(&tool, args, &mut surface);
                let result = result
                    .map(|output| ToolOutput {
                        content: output.content,
                        metadata: output.metadata,
                    })
                    .map_err(anyhow::Error::new);
                if unloaded {
                    tracing::warn!(tool, "plugin unloaded after repeated failures");
                    shared.published.lock().messages.push(format!(
                        "Plugin tool '{tool}' failed too often, so its plugin was unloaded."
                    ));
                }
                publish(&session, &surface, shared);
                let _ = reply.send(result); // INTENTIONAL: the turn may have been cancelled
            }
            Request::Command {
                plugin_id,
                name,
                args,
                reply,
            } => {
                let (result, unloaded) =
                    session.execute_command(&plugin_id, &name, &args, &mut surface);
                if unloaded {
                    tracing::warn!(plugin_id, name, "plugin unloaded after repeated failures");
                    shared.published.lock().messages.push(format!(
                        "Command '{name}' of plugin '{plugin_id}' failed too often, \
                         so the plugin was unloaded."
                    ));
                }
                publish(&session, &surface, shared);
                let _ = reply.send(result.map_err(anyhow::Error::new)); // INTENTIONAL: the app may be closing
            }
            Request::Sync => {
                log_failures(&session.sync(&mut surface));
                publish(&session, &surface, shared);
                shared.loading.send_modify(|pending| *pending -= 1);
            }
        }
    }
}

/// Logs each plugin that did not load; the others are unaffected.
fn log_failures(reports: &[LoadReport]) {
    for report in reports {
        if let Some(error) = &report.error {
            tracing::warn!(plugin = %report.id, error, "plugin failed to load");
        }
    }
}

/// Publishes the callable tools and commands, and forwards what the plugins said.
fn publish(session: &PluginSession, surface: &HostSurface, shared: &Shared) {
    let manager = session.manager();
    // A tool declared by a plugin without JavaScript has no handler to run.
    let tools: Vec<Arc<PluginToolAdapter>> = surface
        .tools
        .values()
        .filter(|tool| {
            manager
                .get(tool.plugin_id())
                .is_some_and(|plugin| plugin.context().is_some())
        })
        .cloned()
        .collect();
    let commands = manager
        .tracked_plugins()
        .filter(|plugin| plugin.context().is_some())
        .flat_map(|plugin| {
            plugin
                .commands
                .iter()
                .filter(|command| command.prompt().is_none())
                .map(|command| (plugin.descriptor.id.clone(), command.clone()))
        })
        .collect();
    let mut published = shared.published.lock();
    published.commands = commands;
    let unchanged = published.tools.len() == tools.len()
        && published
            .tools
            .iter()
            .zip(&tools)
            .all(|(old, new)| Arc::ptr_eq(old, new));
    if !unchanged {
        published.tools = tools;
        published.version += 1;
    }
    for plugin in manager.tracked_plugins() {
        let id = &plugin.descriptor.id;
        for line in plugin.calls.take_logs() {
            match line.level.as_str() {
                "error" => tracing::error!(plugin = %id, "{}", line.text),
                "warn" => tracing::warn!(plugin = %id, "{}", line.text),
                "info" => tracing::info!(plugin = %id, "{}", line.text),
                _ => tracing::debug!(plugin = %id, "{}", line.text),
            }
        }
        for message in plugin.calls.take_messages() {
            let level = match message.level.as_str() {
                "info" => String::new(),
                level => format!("{level}: "),
            };
            published
                .messages
                .push(format!("[{id}] {level}{}", message.text));
        }
    }
}

/// The surface a host's [`PluginSession`] registers into.
struct HostSurface {
    reserved: ReservedNames,
    tools: BTreeMap<String, Arc<PluginToolAdapter>>,
    commands: BTreeSet<String>,
}

impl PluginSurface for HostSurface {
    fn existing_tool_names(&self) -> BTreeSet<String> {
        self.reserved
            .tools
            .iter()
            .chain(self.tools.keys())
            .cloned()
            .collect()
    }

    fn existing_command_names(&self) -> BTreeSet<String> {
        self.reserved
            .commands
            .union(&self.commands)
            .cloned()
            .collect()
    }

    fn register_tool(&mut self, adapter: Arc<PluginToolAdapter>) {
        self.tools.insert(adapter.name().to_string(), adapter);
    }

    fn register_command(&mut self, adapter: Arc<PluginCommandAdapter>) {
        self.commands.insert(adapter.name().to_string());
    }

    fn deregister_tool(&mut self, registry_name: &str) {
        self.tools.remove(registry_name);
    }

    fn deregister_command(&mut self, trigger: &str) {
        self.commands.remove(trigger);
    }
}

/// A plugin tool as the agent sees it: the plugin's declaration, with calls
/// sent to the host that runs the plugin.
struct HostedPluginTool {
    declaration: Arc<PluginToolAdapter>,
    host: Arc<PluginHost>,
}

#[async_trait::async_trait]
impl Tool for HostedPluginTool {
    fn name(&self) -> &str {
        self.declaration.name()
    }

    fn description(&self) -> &str {
        self.declaration.description()
    }

    fn parameters_schema(&self) -> Value {
        self.declaration.parameters_schema()
    }

    fn permission_category(&self) -> &str {
        self.declaration.permission_category()
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> anyhow::Result<ToolOutput> {
        let stopped = || {
            anyhow::anyhow!(
                "plugin '{}' is no longer running",
                self.declaration.plugin_id()
            )
        };
        let (reply, result) = oneshot::channel();
        self.host
            .requests
            .send(Request::Execute {
                tool: self.name().to_string(),
                args: input,
                reply,
            })
            .map_err(|_| stopped())?;
        let result = result.await.map_err(|_| stopped())?;
        self.host.show_messages(&ctx.session_id, &ctx.event_bus);
        result
    }
}

/// Keeps a project's plugins running between the lookups of one turn, even when
/// no open session uses the project.
#[derive(Debug)]
pub struct PluginLease(#[allow(dead_code, reason = "held, never read")] Arc<()>);

/// One project's entry in [`PluginHosts`].
#[derive(Debug, Default)]
struct ProjectPlugins {
    /// The settings `host` was decided with; `None` when it must be decided again.
    config: Option<codemason_config::PluginsConfig>,
    /// `None` when the project had no enabled plugin to run.
    host: Option<Arc<PluginHost>>,
    /// Shared with every [`PluginLease`] on the project.
    in_use: Arc<()>,
    /// The last registry built by [`PluginHosts::layer`].
    layered: Option<Layered>,
}

/// A registry with a project's plugin tools, and the versions it was built from.
struct Layered {
    base_version: u64,
    tools_version: u64,
    registry: Arc<ToolRegistry>,
}

impl std::fmt::Debug for Layered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Layered")
            .field("base_version", &self.base_version)
            .field("tools_version", &self.tools_version)
            .finish_non_exhaustive()
    }
}

/// The plugin hosts of the open projects, by plugin store root.
///
/// The `Default` value runs no plugins: a processor that was not given
/// [`PluginHosts::new`] (a test's, say) never executes what the user installed.
#[derive(Debug, Default)]
pub struct PluginHosts {
    projects: Mutex<HashMap<PathBuf, ProjectPlugins>>,
    /// The slash commands a plugin does not replace; `None` runs no plugins.
    reserved_commands: Option<BTreeSet<String>>,
}

impl PluginHosts {
    /// Hosts for a program that runs plugins.
    ///
    /// # Arguments
    ///
    /// * `reserved_commands` - the built-in slash command names; a plugin
    ///   command with one of them gets a namespaced trigger (FR-031).
    #[must_use]
    pub fn new(reserved_commands: BTreeSet<String>) -> Self {
        Self {
            projects: Mutex::default(),
            reserved_commands: Some(reserved_commands),
        }
    }

    /// Opens the host of `working_dir`'s project, unless it is open already with
    /// the same settings. With `replace` unset an open one stays, whatever its
    /// settings. Returns before the plugins have loaded.
    pub(crate) fn open(
        &self,
        working_dir: &Path,
        config: &codemason_config::PluginsConfig,
        base: &ToolRegistry,
        replace: bool,
    ) -> PluginLease {
        let root = codemason_plugins::project_store_root(working_dir);
        // Held while the stores are scanned, so an enable that happens meanwhile
        // finds the project in the map.
        let mut projects = self.projects.lock();
        // A removed checkout has no one to close it.
        projects.retain(|open, _| *open == root || open.exists());
        let project = projects.entry(root.clone()).or_default();
        let open_as_it_is = !replace && project.config.is_some();
        if !open_as_it_is && project.config.as_ref() != Some(config) {
            project.host = self.start(&root, config, base);
            project.layered = None;
            project.config = Some(config.clone());
        }
        PluginLease(Arc::clone(&project.in_use))
    }

    /// Starts a host when a plugin with JavaScript is enabled for `root`.
    fn start(
        &self,
        root: &Path,
        config: &codemason_config::PluginsConfig,
        base: &ToolRegistry,
    ) -> Option<Arc<PluginHost>> {
        let commands = self.reserved_commands.clone()?;
        if !config.is_enabled() {
            return None;
        }
        let dirs = codemason_plugins::store_dirs(root, config.store_dir.as_deref());
        let wanted = codemason_plugins::scan_dirs(dirs.clone())
            .iter()
            .any(|plugin| {
                plugin.enabled
                    && plugin
                        .outcome
                        .as_ref()
                        // An unreadable manifest is loaded too, so it is logged.
                        .map_or(true, |parsed| parsed.descriptor.entry.is_some())
            });
        if !wanted {
            return None;
        }
        let reserved = ReservedNames {
            tools: base.list().into_iter().collect(),
            commands,
        };
        match PluginHost::spawn(dirs, config.clone(), reserved) {
            Ok(host) => Some(Arc::new(host)),
            Err(e) => {
                tracing::warn!(error = %e, project = %root.display(), "plugin host did not start");
                None
            }
        }
    }

    /// Waits for the plugins of `working_dir`'s project, then shows `session_id`
    /// what they said while loading.
    pub(crate) async fn loaded(&self, working_dir: &Path, session_id: &str, event_bus: &EventBus) {
        while let Some(host) = self.host(working_dir) {
            host.loaded().await;
            host.show_messages(session_id, event_bus);
            // Changed settings replace the host; then wait for the new one.
            if self
                .host(working_dir)
                .is_none_or(|now| Arc::ptr_eq(&now, &host))
            {
                return;
            }
        }
    }

    /// Whether `working_dir`'s project has a host.
    pub(crate) fn has_host(&self, working_dir: &Path) -> bool {
        self.host(working_dir).is_some()
    }

    /// The host of `working_dir`'s project.
    fn host(&self, working_dir: &Path) -> Option<Arc<PluginHost>> {
        let root = codemason_plugins::project_store_root(working_dir);
        let projects = self.projects.lock();
        projects.get(&root).and_then(|project| project.host.clone())
    }

    /// The JavaScript slash commands of `working_dir`'s project, each with its
    /// plugin's id; empty while the plugins are still loading.
    pub(crate) fn commands(&self, working_dir: &Path) -> Vec<(String, PluginCommandDef)> {
        self.host(working_dir)
            .map(|host| host.shared.published.lock().commands.clone())
            .unwrap_or_default()
    }

    /// Calls a slash command on the host of `working_dir`'s project, then shows
    /// `session_id` what the plugin said meanwhile.
    pub(crate) async fn run_command(
        &self,
        working_dir: &Path,
        plugin_id: &str,
        name: &str,
        args: &str,
        session_id: &str,
        event_bus: &EventBus,
    ) -> anyhow::Result<String> {
        let stopped = || anyhow::anyhow!("plugin '{plugin_id}' is not running");
        let host = self.host(working_dir).ok_or_else(stopped)?;
        let (reply, result) = oneshot::channel();
        host.requests
            .send(Request::Command {
                plugin_id: plugin_id.to_string(),
                name: name.to_string(),
                args: args.to_string(),
                reply,
            })
            .map_err(|_| stopped())?;
        let result = result.await.map_err(|_| stopped())?;
        host.show_messages(session_id, event_bus);
        result
    }

    /// Makes every open project follow the enable ledger.
    ///
    /// # Returns
    ///
    /// The open projects that have no host; the caller opens them again, since
    /// they may need one now.
    pub(crate) fn sync(&self) -> Vec<PathBuf> {
        let mut without_host = Vec::new();
        for (root, project) in self.projects.lock().iter_mut() {
            match &project.host {
                Some(host) => host.sync(),
                None => {
                    project.config = None;
                    without_host.push(root.clone());
                }
            }
        }
        without_host
    }

    /// Closes every project that none of `open_dirs` is in and no turn is using.
    pub(crate) fn close_unused(&self, open_dirs: &[PathBuf]) {
        let open: BTreeSet<PathBuf> = open_dirs
            .iter()
            .map(|dir| codemason_plugins::project_store_root(dir))
            .collect();
        self.projects
            .lock()
            .retain(|root, project| open.contains(root) || Arc::strong_count(&project.in_use) > 1);
    }

    /// Closes every project.
    pub(crate) fn close_all(&self) {
        self.projects.lock().clear();
    }

    /// `base` plus the plugin tools of `working_dir`'s project, or `base` itself
    /// when there are none. With `settings` they count only if they run with
    /// those.
    pub(crate) fn layer(
        &self,
        working_dir: &Path,
        base: Arc<ToolRegistry>,
        settings: Option<&codemason_config::PluginsConfig>,
    ) -> Arc<ToolRegistry> {
        let mut projects = self.projects.lock();
        if projects.is_empty() {
            return base;
        }
        let Some(project) = projects.get_mut(&codemason_plugins::project_store_root(working_dir))
        else {
            return base;
        };
        if settings.is_some() && project.config.as_ref() != settings {
            return base;
        }
        let Some(host) = &project.host else {
            return base;
        };
        let published = host.shared.published.lock();
        if published.tools.is_empty() {
            return base;
        }
        // Registry versions are unique across registries, so the version alone
        // identifies `base`.
        let base_version = base.version();
        if let Some(layered) = &project.layered
            && layered.base_version == base_version
            && layered.tools_version == published.version
        {
            return Arc::clone(&layered.registry);
        }
        let registry = ToolRegistry::new_sharing_lazy_state(&base);
        for tool in base.all_tools() {
            registry.register(tool);
        }
        for declaration in &published.tools {
            registry.register(Arc::new(HostedPluginTool {
                declaration: Arc::clone(declaration),
                host: Arc::clone(host),
            }));
        }
        let registry = Arc::new(registry);
        project.layered = Some(Layered {
            base_version,
            tools_version: published.version,
            registry: Arc::clone(&registry),
        });
        registry
    }
}
