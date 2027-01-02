//! codemason CLI binary.
//!
//! Entry point for the codemason terminal AI coding agent. Parses CLI arguments,
//! loads configuration, initialises storage and the event bus, and dispatches
//! to the requested sub-command (desktop GUI, headless run, HTTP server,
//! session management, auth, or config display).

#![deny(unsafe_code)]

use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use tracing_subscriber::fmt::writer::BoxMakeWriter;

use codemason_agent::backend::hosted::janitor::SandboxJanitor;
use codemason_agent::cost::ollama_account::OLLAMA_CLOUD_URL;
use codemason_agent::cost::{self, RefreshSource, catalog_file};
use codemason_agent::scheduled::{ConfigSource, JobEngine, service_config};
use codemason_agent::{
    Config, ModelInfo, StartupTimings, agent,
    event::EventBus,
    permission::PermissionChecker,
    provider,
    session::{SessionManager, processor::SessionProcessor},
    storage::Storage,
    tool,
};
use codemason_app_core::app::StartupSession;
use codemason_app_core::log_channel::tui_log_channel;
use codemason_connectors::{ConnectorSession, store_dirs};

mod cli;
mod cli_out;
use crate::cli_out::{cliprint, cliprintln, cliprintln_err};

mod cli_surface;
mod connectors;
mod crash_dump;
mod interactive_mode;
mod panic_hook;
mod plugins;
mod scheduled_cli;
mod workflow_cli;
mod workflow_form;

use crate::interactive_mode::{InteractiveArgs, Mode};

/// ACP server endpoint on stdio for IDE clients (spec `openhands` T-008;
/// FR-022, FR-028).
mod acp_server;

/// Top-level CLI arguments parsed by clap.
#[derive(Parser)]
#[command(
    name = "cdmn",
    about = "A Rust AI coding agent for the terminal",
    disable_version_flag = true
)]
struct Cli {
    /// Print the codemason version and exit
    #[arg(long, short = 'V')]
    version: bool,

    /// Print the per-provider wire matrix (the declared tool-calling contract)
    /// and exit without contacting any provider or running any tool
    #[arg(long, global = true)]
    wire_matrix: bool,

    #[command(subcommand)]
    command: Option<Commands>,

    /// Override model (provider/model format)
    #[arg(long, global = true)]
    model: Option<String>,

    /// Override agent
    #[arg(long, global = true, default_value = "general")]
    agent: String,

    /// Log level (trace, debug, info, warn, error, or all = trace everything)
    #[arg(long, global = true, default_value = "info")]
    log_level: String,

    /// Start a fresh session instead of reopening the sessions that were
    /// open when codemason last exited
    #[arg(long = "new")]
    new_session: bool,

    /// The interactive frontend flags (`--no-tui`, `--gui`).
    #[command(flatten)]
    interactive: InteractiveArgs,

    /// Auto-approve all permissions
    #[arg(long, alias = "no-prompt", global = true)]
    yes: bool,

    /// Show the log panel in the GUI
    #[arg(long, global = true)]
    log: bool,

    /// Path to config file
    #[arg(long, global = true)]
    config: Option<String>,

    /// Maximum number of agentic loop steps (default: 500)
    #[arg(long, global = true)]
    maxsteps: Option<u32>,

    /// Run a readiness check without invoking any model or tool.
    #[arg(long, global = true)]
    dry_run: bool,

    /// Emit the dry-run readiness report as JSON.
    #[arg(long, global = true)]
    json: bool,

    /// Disable automatic git context injection
    #[arg(long, global = true)]
    no_git_context: bool,

    /// Disable automatic README context injection
    #[arg(long, global = true)]
    no_readme_context: bool,
}

/// Available top-level sub-commands.
#[derive(Subcommand)]
#[allow(clippy::large_enum_variant)]
enum Commands {
    /// Execute agent with prompt
    Run {
        /// The prompt to send
        prompt: String,
    },
    /// Start HTTP server only
    Serve {
        /// Address to bind to
        #[arg(long, default_value = codemason_server::DEFAULT_LISTEN_ADDR)]
        addr: String,
    },
    /// Run a small orchestration example (demonstrates multi-agent coordinator)
    Orchestrate,
    /// Manage sessions
    Session {
        #[command(subcommand)]
        command: SessionCommands,
    },
    /// Manage projects (a local checkout with a base model and remote)
    Project {
        #[command(subcommand)]
        command: ProjectCommands,
    },

    /// Inspect and compact the session database
    Db {
        #[command(subcommand)]
        command: DbCommands,
    },

    /// Show usage and cost per model across sessions (the `/stats` command)
    Stats {
        /// Only count runs from the last N days (default: all time)
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
        days: Option<u32>,
        /// Only count sessions of the current directory's project
        #[arg(long)]
        project: bool,
        /// Emit JSON instead of a table
        #[arg(long)]
        json: bool,
    },

    /// Manage persistent memory (list)
    Memory {
        #[command(subcommand)]
        command: MemoryCommands,
    },
    /// Configure provider authentication
    Auth {
        /// Provider name
        provider: String,
        /// API key
        key: String,
    },
    /// List available models
    Models {
        /// Filter by provider (e.g. "ollama", "openai", "anthropic")
        #[arg(short, long)]
        provider: Option<String>,
        /// Discover models from a remote Ollama server URL
        #[arg(long)]
        ollama_url: Option<String>,
    },
    /// Show resolved configuration
    Config {
        #[command(subcommand)]
        command: Option<ConfigCommands>,
    },
    /// Manage research items under `research/`
    Research {
        #[command(subcommand)]
        command: Box<cli::ResearchCommands>,
    },
    /// Run spec commands from the CLI (the `/spec` slash-command parity surface)
    Spec {
        #[command(subcommand)]
        command: cli::SpecCommands,
    },
    /// Manage plugins (the `/plugins` slash-command parity surface)
    #[command(name = "plugins")]
    Plugins {
        /// Subcommand and arguments: `list|add|remove|enable|disable|test|help`
        #[arg(value_name = "ARGS", trailing_var_arg = true, num_args = 0..)]
        args: Vec<String>,
    },
    /// Manage connectors (the `/connectors` slash-command parity surface)
    #[command(name = "connectors")]
    Connectors {
        /// Subcommand and arguments:
        /// `list|search|add|remove|enable|disable|connect|disconnect|auth|test|stores|help`
        #[arg(value_name = "ARGS", trailing_var_arg = true, num_args = 0..)]
        args: Vec<String>,
    },
    /// Emit the OpenAPI 3.1 document (or `--client` for the generated typed client)
    #[command(name = "openapi")]
    Openapi {
        /// Emit the generated typed TypeScript client instead of the document
        #[arg(long)]
        client: bool,
    },
    /// List and run the jobs that run an agent or a workflow on a schedule
    Scheduled {
        /// Subcommand and arguments: `list|run <id>|log [id]|help`
        #[arg(value_name = "ARGS", trailing_var_arg = true, num_args = 0..)]
        args: Vec<String>,
    },
    /// Run multi-agent workflows (the `/workflow` slash-command parity surface)
    Workflow {
        #[command(subcommand)]
        command: workflow_cli::WorkflowCommand,
    },
    /// Serve the ACP endpoint on stdio for IDE clients (Zed, VS Code, JetBrains)
    ///
    /// Feature-gated and disabled by default: requires a build with the
    /// `acp-server` feature and `acp.server_enabled: true` in the configuration
    /// (spec `openhands` FR-022, FR-028).
    #[command(name = "acp-server")]
    AcpServer,
    /// Scaffold a new project in the current directory (the `/new` command)
    New {
        #[command(flatten)]
        scaffold: cli::ScaffoldArgs,
        /// Accepted for parity with the global flags; ignored by `new`
        #[arg(long, value_name = "MODEL", hide = true)]
        model: Option<String>,
        /// Accepted for parity with the global flags; ignored by `new`
        #[arg(long, value_name = "AGENT", hide = true)]
        agent: Option<String>,
        /// Accepted for parity with the global flags; ignored by `new`
        #[arg(long, value_name = "LEVEL", hide = true)]
        log_level: Option<String>,
        /// Accepted for parity with the global flags; ignored by `new`
        #[arg(long, hide = true)]
        no_tui: bool,
        /// Accepted for parity with the global flags; ignored by `new`
        #[arg(long, hide = true)]
        yes: bool,
        /// Accepted for parity with the global flags; ignored by `new`
        #[arg(long, hide = true)]
        log: bool,
        /// Accepted for parity with the global flags; ignored by `new`
        #[arg(long, value_name = "CONFIG", hide = true)]
        config: Option<String>,
        /// Accepted for parity with the global flags; ignored by `new`
        #[arg(long, value_name = "MAXSTEPS", hide = true)]
        maxsteps: Option<u32>,
        /// Accepted for parity with the global flags; ignored by `new`
        #[arg(long, hide = true)]
        dry_run: bool,
        /// Accepted for parity with the global flags; ignored by `new`
        #[arg(long, hide = true)]
        json: bool,
        /// Accepted for parity with the global flags; ignored by `new`
        #[arg(long, hide = true)]
        no_git_context: bool,
        /// Accepted for parity with the global flags; ignored by `new`
        #[arg(long, hide = true)]
        no_readme_context: bool,
    },
}

/// CLI dispatcher for the flattened `codemason new ...` form: rebuilds the
/// `/new` token list from the parsed [`cli::ScaffoldArgs`] and reuses the
/// `codemason new scaffold ...` handler, keeping both spellings on one path.
fn dispatch_new_command(scaffold: cli::ScaffoldArgs) -> Result<()> {
    cli::handle_new_command(cli::NewCommands::Scaffold(scaffold))
}

/// Sub-commands for the `config` namespace.
#[derive(Subcommand)]
enum ConfigCommands {
    /// Print the resolved configuration
    Show,
    /// Run a dry-run readiness check
    Check {
        /// Output the readiness report as JSON
        #[arg(long)]
        json: bool,
    },
}

/// Sub-commands for the `project` namespace.
#[derive(Subcommand)]
enum ProjectCommands {
    /// List projects
    List,
    /// Show one project
    Show {
        /// Project name, id or id prefix
        name: String,
    },
    /// Register the project that contains a directory
    Add {
        /// A directory inside the project's checkout
        path: String,
    },
    /// Remove a project with no live sessions from the list (files are kept)
    Remove {
        /// Project name, id or id prefix
        name: String,
    },
}

/// Sub-commands for the `session` namespace.
#[derive(Subcommand)]
enum SessionCommands {
    /// List sessions grouped by project
    List {
        /// Only list the sessions of this project (name, id or id prefix)
        #[arg(long)]
        project: Option<String>,
        /// Output the grouped listing as JSON
        #[arg(long)]
        json: bool,
    },
    /// Resume an existing session
    Resume {
        /// Session ID
        id: String,
    },
    /// Export a session to a portable archive
    ExportArchive {
        /// Session ID
        id: String,
        /// Output path for the archive file
        #[arg(long, short = 'o', default_value = "session_archive.tar.gz")]
        output: String,
        /// Exclude trigger rules from the archive
        #[arg(long)]
        no_triggers: bool,
        /// Exclude scheduled jobs from the archive
        #[arg(long)]
        no_scheduled: bool,
        /// Exclude loop state files from the archive
        #[arg(long)]
        no_loop_state: bool,
        /// Include what the turns cost, as cost.json (without the costs of sub-agents)
        #[arg(long)]
        include_cost: bool,
    },
    /// Import a session from file
    Import {
        /// Path to session file
        file: String,
    },
}

/// Sub-commands for the `memory` namespace.
#[derive(Subcommand)]
enum MemoryCommands {
    /// List structured memory statistics for the current project
    List,
}

/// Sub-commands for the `db` namespace.
#[derive(Subcommand)]
enum DbCommands {
    /// Delete messages older than a retention window (sessions are kept)
    ///
    /// Deleting rows returns their pages to SQLite's freelist; the file does
    /// not shrink until a `VACUUM`, which needs exclusive access. Stop every
    /// other codemason process first.
    Prune {
        /// Retention window in days (default: `storage.retention.message_days`)
        #[arg(long)]
        days: Option<u32>,
        /// Report how many messages would be deleted without deleting them
        #[arg(long)]
        dry_run: bool,
    },
}

/// Return the global-state directory for codemason (`~/.config/codemason/`).
///
/// All codemason global state - databases, logs, history, tokens - lives under
/// this single root. Supersedes the legacy `~/.local/share/codemason/` location.
fn data_dir() -> PathBuf {
    codemason_config::user_dirs::global_state_dir()
        .unwrap_or_else(|| PathBuf::from(".").join("codemason"))
}

/// Return the process working directory, falling back to `.` when the OS
/// cannot report it.
///
/// Centralises the previously divergent fallbacks (three different forms
/// across six call sites) on one consistent behaviour.
fn working_dir() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// Install `storage` as the process-wide provider credential sink (spec
/// `codexauth` D-5).
///
/// Every front end shares this startup, so a provider that rotates its refresh
/// token mid-turn (including the headless `run`, `serve` and ACP paths) can
/// persist the rotated credential without holding a storage handle.
fn install_provider_auth_sink(storage: &Arc<Storage>) {
    let concrete: Arc<Storage> = Arc::clone(storage);
    let sink: Arc<dyn codemason_types::provider_auth::ProviderAuthSink> = concrete;
    codemason_types::provider_auth::set_provider_auth_sink(Some(sink));
}

/// The provider an entry point should health-check at startup: the active
/// model's provider when there is one, otherwise the remembered selected model
/// or the configured provider detected from storage.
fn startup_provider_id(storage: &Storage, model: Option<&agent::ModelRef>) -> Option<String> {
    if let Some(model) = model {
        return Some(model.provider_id.clone());
    }
    let selected = match storage.get_setting("selected_model") {
        Ok(value) => value,
        Err(error) => {
            tracing::debug!(error = %error, "could not read the selected_model setting");
            None
        }
    };
    if let Some(selected) = selected
        && let Some((provider_id, _)) = selected.split_once('/')
    {
        return Some(provider_id.to_string());
    }
    codemason_app_core::app::App::detect_provider(storage).map(|provider| provider.id)
}

/// FR-021: when `openai_account` is the configured provider, request its model
/// list with the stored credential inside the eight-second health budget and
/// report it unavailable when the check fails. Other providers are left to
/// their own health paths.
async fn check_entry_provider_health(
    storage: &Arc<Storage>,
    config: &Config,
    provider_id: Option<&str>,
) {
    if provider_id != Some(provider::openai_account::OPENAI_ACCOUNT_PROVIDER_ID) {
        return;
    }
    let stored =
        match storage.get_provider_auth(provider::openai_account::OPENAI_ACCOUNT_PROVIDER_ID) {
            Ok(value) => value,
            Err(error) => {
                tracing::debug!(
                    error = %error,
                    "could not read the openai_account credential for the health check"
                );
                None
            }
        };
    let setting = match storage.get_setting("openai_account_api_base") {
        Ok(value) => value,
        Err(error) => {
            tracing::debug!(error = %error, "could not read the openai_account_api_base setting");
            None
        }
    };
    let base_url = setting.filter(|url| !url.trim().is_empty()).or_else(|| {
        config
            .provider
            .get(provider::openai_account::OPENAI_ACCOUNT_PROVIDER_ID)
            .and_then(|provider| provider.api.as_ref())
            .and_then(|api| api.base_url.clone())
            .filter(|url| !url.trim().is_empty())
    });
    let started = Instant::now();
    let available = provider::openai_account::check_openai_account_health(
        stored.as_deref(),
        base_url.as_deref(),
    )
    .await;
    if available {
        tracing::info!(
            provider = provider::openai_account::OPENAI_ACCOUNT_PROVIDER_ID,
            available = true,
            elapsed_ms = started.elapsed().as_millis(),
            "Provider health check completed"
        );
    } else {
        tracing::warn!(
            provider = provider::openai_account::OPENAI_ACCOUNT_PROVIDER_ID,
            available = false,
            elapsed_ms = started.elapsed().as_millis(),
            "provider unavailable: OpenAI account model-list health check failed"
        );
    }
}

/// Run the dry-run readiness check and exit the process.
///
/// This helper is intentionally terminal: it prints the report and calls
/// `std::process::exit` with the readiness-derived exit code.
async fn run_dry_run_and_exit(
    config_path: Option<String>,
    agent_name: &str,
    model_override: Option<&str>,
    json_output: bool,
    provider_registry: Arc<codemason_agent::provider::ProviderRegistry>,
    tool_registry: Arc<codemason_agent::tool::ToolRegistry>,
) {
    let config_path = config_path.map(PathBuf::from);
    let working_dir = crate::working_dir();
    let inputs = codemason_agent::dry_run::DryRunInputs {
        config_path,
        agent_name: agent_name.to_string(),
        model_override: model_override.map(std::string::ToString::to_string),
        provider_registry,
        tool_registry,
        working_dir,
    };

    let (report, exit_code) = codemason_agent::dry_run::run_dry_run(inputs).await;

    if json_output {
        match report.to_json() {
            Ok(json) => cliprintln!("{json}"),
            Err(e) => {
                cliprintln_err!("Failed to serialise readiness report: {e}");
                std::process::exit(2);
            }
        }
    } else {
        cliprint!("{}", report.to_human_string());
    }

    std::process::exit(i32::from(exit_code));
}

/// Parse CLI args, set up infrastructure, and dispatch to the selected command.
///
/// # Errors
///
/// Returns an error on configuration, storage, network, or I/O failures.
async fn async_main(gui_launcher: codemason_gui::GuiLauncher) -> Result<()> {
    let working_dir = crate::working_dir();

    // `--version` / `-V` is answered before any side effect: no panic hook, no
    // crash marker, no previous-crash warning, no TUI. Running `codemason -V` on a
    // fresh checkout must print the version and exit cleanly, not stamp a
    // session marker the next start would report as an unclean exit.
    let cli = Cli::parse();
    if cli.version {
        cliprintln!("codemason {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    // `--wire-matrix` (FR-016, spec `uniformtools` T-022) is answered here, with
    // `--version`, and before every side effect below: the panic hook, the crash
    // marker, the config load, `Storage::open`, the secret-registry seed and the
    // MCP connect loop. FR-016 requires the table to print without contacting any
    // provider and without executing any tool, and the only way to guarantee that
    // by construction is to return before the code that could do either runs.
    if cli.wire_matrix {
        return cli::handle_wire_matrix_command();
    }

    install_crash_handling(&working_dir);

    let mut startup = StartupTimings::new();
    let t0 = Instant::now();
    startup.record("CLI parse", t0.elapsed());

    apply_prompt_context_flags(&cli);

    // Initialize tracing.
    //
    // For GUI mode: install a channel-based layer so all tracing output is
    // captured by the GUI's log panel.
    //
    // For non-GUI modes (--no-tui, headless run, server, etc.): fall back to
    // the normal fmt subscriber so logs appear in the terminal as usual.
    let t0 = Instant::now();
    let (gui_log_rx, gui_will_run) = init_tracing(&cli)?;
    startup.record("Tracing init", t0.elapsed());
    tracing::info!(log_level = %cli.log_level, gui_mode = gui_will_run, "Tracing initialized");

    let config = load_and_apply_config(&cli, &mut startup)?;

    let agent_services = AgentServiceSettings::from_config(&config);

    let (db_path, storage) = open_storage(&config, &mut startup)?;

    // Spec `codexauth` D-5: install the process-wide credential sink for every
    // entry point (headless `run`, `serve`, ACP and the GUI) so a mid-turn
    // refresh persists the rotated refresh token.
    install_provider_auth_sink(&storage);

    let (event_bus, provider_registry, tool_registry) =
        create_event_bus_and_registries(&storage, &config, &mut startup);

    let permission_checker = create_permission_checker(&config, &mut startup);

    let resolved_agent =
        resolve_startup_agent(&cli, &config, &provider_registry, &storage, &mut startup)?;

    let stream_config = config.stream.clone();

    let retention = config.storage.retention;
    let config = Arc::new(tokio::sync::RwLock::new(config));

    // Create session manager and processor
    let t0 = Instant::now();
    let (session_manager, session_processor) = build_session_processor(
        &cli,
        &storage,
        &event_bus,
        &provider_registry,
        &tool_registry,
        permission_checker,
        stream_config,
    );
    tracing::info!(auto_approve = cli.yes, "Session processor initialized");
    startup.record("Session manager & processor", t0.elapsed());

    start_agent_services(
        &session_processor,
        agent_services,
        &event_bus,
        &storage,
        &mut startup,
    );

    // Connect MCP servers from config in the background so the TUI (or
    // headless run) appears immediately.  Each MCP connection spawns a child
    // process and performs a handshake + tool-list round-trip; doing this
    // sequentially on the main task can add 5-15 seconds to startup when one
    // or more servers are slow to start.
    //
    // FR-030 MCP bridge: enabled plugins also contribute MCP servers (their
    // manifest `mcpServers` section). Configured servers take precedence on an
    // id collision; the merged set connects exactly like before.
    //
    // Enable state: whether a server is started is a durable, global choice
    // recorded in the MCP enable-state ledger. A server absent from the ledger
    // is enabled, so a newly added server starts connected.
    // Connector bridge (spec `connectors` T-008; FR-008, FR-020): an enabled
    // connector's servers are resolved into bridged ids (`<connector>.<server>`)
    // and connect through the same loop as the configured servers, so their tools
    // surface as the ordinary `mcp_<server>_<tool>` tools of the shared client.
    // `scan_connector_bridge` is the read-only half (store scan + collision
    // refusal, no connection); the connect loop applies the durable per-server
    // enable ledger to the bridged ids exactly as it does for configured servers.
    connect_mcp_servers(&config, &session_processor).await;

    init_spec_manager(&session_processor, &mut startup);
    if cli.dry_run {
        run_cli_dry_run(&cli, cli.json, &provider_registry, &tool_registry).await;
    }

    // Wire the activity-log store into the session processor.
    //
    // The handle is set unconditionally; recording is gated at each call site
    // by `codemason_config::activity_log::is_enabled()` so `/alog off` suppresses
    // writes without unwiring the handle. A failure to open the log is
    // non-fatal - the agent loop simply skips recording (best-effort).
    //
    // The open is off-loaded to a background thread: it opens a *separate*
    // SQLite database (`activity_log.db`) and runs its schema migration, so
    // doing it synchronously here would stall the TUI's first frame. The
    // handle is wired via `OnceLock` (`set_activity_log`) once the open
    // completes; recording only begins after the session starts, by which
    // time the background open has finished.
    //
    // This is intentionally placed *after* the `dry_run` early-return so a
    // readiness check does not open (or create) the activity-log database.
    spawn_activity_log_open(&db_path, &session_processor, retention);
    spawn_snapshot_expiry(retention);

    // R-23: the command dispatch below moves `storage` into the TUI (and into
    // several handlers), so keep a handle for the graceful-shutdown WAL
    // checkpoint at the end of this function.
    let storage_for_shutdown = Arc::clone(&storage);
    let ctx = CommandContext {
        event_bus,
        storage,
        provider_registry,
        tool_registry,
        session_manager: &session_manager,
        session_processor,
        resolved_agent,
        config,
        db_path,
        gui_log_rx,
        startup,
        gui_launcher,
        working_dir,
    };
    if dispatch_command(cli, ctx).await? == AfterCommand::SkipWalCheckpoint {
        return Ok(());
    }
    // R-23: on a graceful exit, truncate the WAL so the next start does not
    // inherit a file that grew to the high-water mark of this session's
    // largest write burst. Best-effort: a failure here must never turn a
    // successful command into an error exit.
    if let Err(e) = storage_for_shutdown.checkpoint_wal() {
        tracing::warn!(error = %e, "Failed to checkpoint WAL on shutdown");
    }
    Ok(())
}

/// What [`async_main`] does after a command returns successfully.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AfterCommand {
    /// Run the graceful-shutdown WAL checkpoint.
    CheckpointWal,
    /// Return at once, skipping the checkpoint (the `run "/new"` path).
    SkipWalCheckpoint,
}

/// The services and startup state a sub-command runs with, moved out of
/// [`async_main`] into [`dispatch_command`].
struct CommandContext<'a> {
    /// The process event bus.
    event_bus: Arc<EventBus>,
    /// The main storage connection.
    storage: Arc<Storage>,
    /// The provider registry.
    provider_registry: Arc<provider::ProviderRegistry>,
    /// The tool registry.
    tool_registry: Arc<tool::ToolRegistry>,
    /// The session manager, owned by [`async_main`].
    session_manager: &'a Arc<SessionManager>,
    /// The session processor.
    session_processor: Arc<SessionProcessor>,
    /// The agent the session starts with.
    resolved_agent: Arc<agent::AgentInfo>,
    /// The shared runtime configuration.
    config: Arc<tokio::sync::RwLock<Config>>,
    /// Path of the main database.
    db_path: PathBuf,
    /// The GUI log-panel receiver, when the GUI will run.
    gui_log_rx: Option<codemason_app_core::log_channel::TuiLogReceiver>,
    /// Startup timings handed to the GUI.
    startup: StartupTimings,
    /// Launcher for the desktop GUI.
    gui_launcher: codemason_gui::GuiLauncher,
    /// The process working directory.
    working_dir: PathBuf,
}

/// The configuration values [`wire_agent_services`] runs with.
struct AgentServiceSettings {
    /// Memory auto-extraction settings.
    auto_extract_config: codemason_config::AutoExtractConfig,
    /// Maximum concurrent background agents.
    max_background_agents: usize,
    /// Background agent timeout.
    background_agent_timeout: u64,
}

impl AgentServiceSettings {
    /// Read the agent-service settings from the configuration.
    ///
    /// # Arguments
    /// * `config` - the loaded configuration.
    ///
    /// # Returns
    /// The memory auto-extraction and background-agent settings.
    fn from_config(config: &Config) -> Self {
        Self {
            auto_extract_config: config.memory.auto_extract.clone(),
            max_background_agents: config.experimental.max_background_agents,
            background_agent_timeout: config.experimental.background_agent_timeout,
        }
    }
}

/// Start the agent manager and background services on the session processor.
///
/// # Arguments
/// * `session_processor` - the processor the services attach to.
/// * `settings` - the agent-service settings from the configuration.
/// * `event_bus` - the process event bus.
/// * `storage` - the main storage connection.
/// * `startup` - startup timings; records `Agent mgr & bg service`.
fn start_agent_services(
    session_processor: &Arc<SessionProcessor>,
    settings: AgentServiceSettings,
    event_bus: &Arc<EventBus>,
    storage: &Arc<Storage>,
    startup: &mut StartupTimings,
) {
    let t0 = Instant::now();
    wire_agent_services(
        session_processor,
        settings.auto_extract_config,
        event_bus,
        storage,
        settings.max_background_agents,
        settings.background_agent_timeout,
    );
    startup.record("Agent mgr & bg service", t0.elapsed());
}

/// Install the panic hook and the crash marker, and register the forced-exit
/// stamp.
///
/// # Arguments
/// * `working_dir` - the session's working directory, which names its crash
///   marker.
fn install_crash_handling(working_dir: &std::path::Path) {
    // Install the panic hook first so panics during startup are also captured.
    panic_hook::install();

    check_and_stamp_crash_marker(working_dir);
    // The GUI's quit safety net ends the process with `process::exit`, which
    // skips the `clean exit` stamp in `main_body`; stamp the marker first so
    // a deliberate forced exit is not reported as a crash on the next start.
    codemason_app_core::app::quit::set_force_exit_hook(stamp_forced_exit);
}

/// Apply the `--no-git-context` and `--no-readme-context` flags.
///
/// # Arguments
/// * `cli` - the parsed command line.
fn apply_prompt_context_flags(cli: &Cli) {
    if cli.no_git_context {
        codemason_agent::agent::disable_git_prompt_context();
    }
    if cli.no_readme_context {
        codemason_agent::agent::disable_readme_prompt_context();
    }
}

/// Load the configuration and push its startup settings into the runtime.
///
/// # Arguments
/// * `cli` - the parsed command line (`--config`).
/// * `startup` - startup timings; records `Config load`.
///
/// # Returns
/// The loaded configuration.
///
/// # Errors
/// Returns an error when the configuration cannot be loaded.
fn load_and_apply_config(cli: &Cli, startup: &mut StartupTimings) -> Result<Config> {
    // Load config
    let t0 = Instant::now();
    let config = load_startup_config(cli)?;
    startup.record("Config load", t0.elapsed());
    // Keep the in-memory runtime flags in sync with the loaded config. The
    // helper takes the already-loaded values, so no module reloads the config
    // from disk a second time.
    //
    // This is the value the whole process serves permission prompts from, so an
    // unexpected default here is worth a line: `yolo`/`edit_log`/`gcf` all
    // default to off, and the intermittent "YOLO keeps going off" report is a
    // silent fall back to those defaults (a config that fails to parse, or a
    // global file that lost the key). Logging the effective flag state at
    // startup makes such a fallback attributable instead of invisible.
    codemason_config::sync_runtime_flags(&config);
    // The window starts in the theme this configuration names.
    if let Some(theme) = config.theme.as_deref() {
        codemason_app_core::theme_tokens::set_startup(theme);
    }
    // ... and with the transcript preferences it names.
    codemason_app_core::transcript_prefs::set_startup(
        codemason_app_core::transcript_prefs::TranscriptPrefs::from_config(&config),
    );
    codemason_app_core::shortcuts::set_leader_startup(
        codemason_app_core::shortcuts::LeaderSettings::from_config(&config),
    );
    tracing::info!(
        yolo = config.yolo,
        edit_log = config.edit_log,
        activity_log = config.activity_log,
        gcf = config.gcf.enabled,
        config_paths = ?config.config_paths,
        "Configuration loaded successfully"
    );
    if let Some(warning) = config.unknown_execution_backend_warning() {
        tracing::warn!("{warning}");
    }
    Ok(config)
}

/// Open the main database and start its background maintenance.
///
/// # Arguments
/// * `config` - configuration supplying the retention settings.
/// * `startup` - startup timings; records the storage open and secret seed.
///
/// # Returns
/// The database path and the opened storage.
///
/// # Errors
/// Returns an error when the database cannot be opened.
fn open_storage(config: &Config, startup: &mut StartupTimings) -> Result<(PathBuf, Arc<Storage>)> {
    // Initialize storage
    let db_path = data_dir().join("codemason.db");
    tracing::info!(db_path = %db_path.display(), "Opening database");
    let t0 = Instant::now();
    let storage = Arc::new(Storage::open(&db_path)?);
    startup.record("Storage open", t0.elapsed());
    tracing::info!("Storage initialized successfully");

    // Message-age retention (opt-in via `storage.retention.enabled`).
    //
    // Off-loaded to a blocking thread: the delete is a three-table cascade and
    // must not stall the startup critical path. Session rows are kept, so an
    // expired transcript leaves the session listed but empty rather than
    // vanishing from the session list.
    spawn_message_retention(config, &storage);

    // M5: Warm the session message FTS index in the background so the
    // conversation/session search tools return up-to-date results after
    // startup or schema changes.
    //
    // Open a *separate* Storage connection for the warmup so the background
    // FTS rebuild does not hold the main thread's `Mutex<Connection>` -
    // which would block `get_setting` and other startup queries for the
    // entire duration of the rebuild (10+ seconds on large histories).
    spawn_search_index_warmup(db_path.clone());

    // Seed the secret registry from stored provider credentials so that
    // redact_secrets() can mask them by exact match in all log output.
    //
    // This is a full scan of the `provider_auth` table with per-row
    // deobfuscation. It only feeds log redaction, so it is off-loaded to a
    // background thread to keep it off the startup critical path. The
    // well-known environment variables below are still seeded synchronously
    // so the common credential sources are redacted from the first log line.
    let t0 = Instant::now();
    seed_secret_registry(&storage);
    startup.record("Secret registry seed", t0.elapsed());
    Ok((db_path, storage))
}

/// Create the event bus and the provider and tool registries.
///
/// # Arguments
/// * `storage` - storage the registries read provider settings from.
/// * `startup` - startup timings; records `Provider & tool registries`.
///
/// # Returns
/// The event bus, the provider registry and the tool registry.
fn create_event_bus_and_registries(
    storage: &Arc<Storage>,
    config: &Config,
    startup: &mut StartupTimings,
) -> (
    Arc<EventBus>,
    Arc<provider::ProviderRegistry>,
    Arc<tool::ToolRegistry>,
) {
    // Create event bus
    let t0 = Instant::now();
    let event_bus = Arc::new(EventBus::new(2048));
    tracing::debug!(capacity = 2048, "Event bus created");

    // Create registries
    let (provider_registry, tool_registry) = build_registries(storage, config);
    let provider_count = provider_registry.list().len();
    let tool_count = tool_registry.list().len();
    startup.record("Provider & tool registries", t0.elapsed());
    tracing::info!(
        providers = provider_count,
        tools = tool_count,
        "Registries created"
    );
    (event_bus, provider_registry, tool_registry)
}

/// Build the permission checker from the configured permission rules.
///
/// # Arguments
/// * `config` - configuration supplying the permission rules.
/// * `startup` - startup timings; records `Permission checker`.
///
/// # Returns
/// The shared permission checker.
fn create_permission_checker(
    config: &Config,
    startup: &mut StartupTimings,
) -> Arc<parking_lot::RwLock<PermissionChecker>> {
    let t0 = Instant::now();
    let permission_checker = Arc::new(parking_lot::RwLock::new(PermissionChecker::from_config(
        config,
    )));
    startup.record("Permission checker", t0.elapsed());
    permission_checker
}

/// Install the spec manager on the session processor.
///
/// # Arguments
/// * `session_processor` - the processor that owns the spec manager slot.
/// * `startup` - startup timings; records `Spec manager init`.
fn init_spec_manager(session_processor: &Arc<SessionProcessor>, startup: &mut StartupTimings) {
    // Initialize spec manager for all modes (TUI, serve, run, etc.)
    let t0 = Instant::now();
    let specs_root = crate::working_dir().join("specs");
    let _ = session_processor // INTENTIONAL: fallible wiring/persistence call; the in-memory state is authoritative
        .spec_manager
        .set(Arc::new(codemason_specs::SpecManager::new(&specs_root)));
    startup.record("Spec manager init", t0.elapsed());
}

/// Run the readiness check for the command line's config, agent and model,
/// then exit the process.
///
/// # Arguments
/// * `cli` - the parsed command line (`--config`, `--agent`, `--model`).
/// * `json_output` - emit the report as JSON.
/// * `provider_registry` - the provider registry.
/// * `tool_registry` - the tool registry.
async fn run_cli_dry_run(
    cli: &Cli,
    json_output: bool,
    provider_registry: &Arc<provider::ProviderRegistry>,
    tool_registry: &Arc<tool::ToolRegistry>,
) {
    run_dry_run_and_exit(
        cli.config.clone(),
        &cli.agent,
        cli.model.as_deref(),
        json_output,
        Arc::clone(provider_registry),
        Arc::clone(tool_registry),
    )
    .await;
}

/// Run the sub-command the command line selected (the GUI when none).
///
/// # Arguments
/// * `cli` - the parsed command line; its `command` is taken.
/// * `ctx` - the services the command runs with.
///
/// # Returns
/// Whether [`async_main`] should still run the WAL checkpoint.
///
/// # Errors
/// Returns the selected command's error.
async fn dispatch_command(mut cli: Cli, ctx: CommandContext<'_>) -> Result<AfterCommand> {
    match cli.command.take() {
        None => {
            run_default_mode(&cli, ctx).await?;
        }
        Some(Commands::Run { prompt }) => {
            return run_prompt_command(
                prompt,
                &ctx.resolved_agent,
                &ctx.config,
                &ctx.provider_registry,
                ctx.session_manager,
                &ctx.session_processor,
                &ctx.storage,
                &ctx.event_bus,
            )
            .await;
        }
        Some(Commands::Serve { addr }) => {
            serve(
                addr,
                ctx.event_bus,
                ctx.config,
                ctx.storage,
                ctx.session_processor,
            )
            .await?;
        }
        Some(Commands::Orchestrate) => {
            tracing::info!("Starting orchestration example");
            cli::run_orchestration_example().await?;
        }
        Some(Commands::Project { command }) => {
            run_project_command(command, &ctx.config, &ctx.storage, &ctx.event_bus).await?;
        }
        Some(Commands::Session { command }) => {
            run_session_command(command, &cli, ctx).await?;
        }
        Some(Commands::Db { command }) => match command {
            DbCommands::Prune { days, dry_run } => {
                run_db_prune(days, dry_run, &ctx.config, &ctx.storage).await?;
            }
        },
        Some(Commands::Stats {
            days,
            project,
            json,
        }) => {
            run_stats_command(days, project, json, &ctx.storage)?;
        }
        Some(Commands::Auth { provider, key }) => {
            ctx.storage.set_provider_auth(&provider, &key)?;
            tracing::info!(provider = %provider, "Stored API key");
        }
        Some(Commands::Models {
            provider: filter,
            ollama_url,
        }) => {
            list_models(filter, ollama_url, &ctx.storage, &ctx.provider_registry).await?;
        }
        Some(Commands::Config { command }) => {
            run_config_command(
                command,
                &cli,
                &ctx.config,
                &ctx.provider_registry,
                &ctx.tool_registry,
            )
            .await;
        }
        Some(Commands::Memory { command }) => {
            run_memory_command(command, &ctx.storage)?;
        }
        Some(Commands::Research { command }) => {
            run_research_command(
                command,
                &ctx.config,
                &ctx.resolved_agent,
                &ctx.storage,
                &ctx.provider_registry,
            )
            .await?;
        }
        Some(Commands::New { scaffold, .. }) => {
            dispatch_new_command(scaffold)?;
        }
        Some(Commands::Spec { command }) => {
            run_spec_command(
                command,
                cli.model.clone(),
                &ctx.config,
                ctx.storage,
                ctx.provider_registry,
            )
            .await?;
        }
        Some(Commands::Plugins { args }) => {
            // Sync dispatch: the ephemeral plugin session owns `!Send` rquickjs
            // contexts, so it must not cross an `.await`. `run_cli` is fully
            // synchronous, keeping this future `Send` for the async runtime.
            plugins::run_cli(&args)?;
        }
        Some(Commands::Connectors { args }) => {
            // The connector surface drives an ephemeral lifecycle session over
            // the CLI connection seam and never touches a live TUI client, so it
            // is safe to await on the main task.
            connectors::run_cli(&args).await?;
        }
        Some(Commands::Scheduled { args }) => {
            let scheduled = service_config(&*ctx.config.read().await);
            scheduled_cli::run_cli(&args, ctx.session_processor, scheduled, ctx.working_dir)
                .await?;
        }
        Some(Commands::Workflow { command }) => {
            workflow_cli::run(command, ctx.session_processor, ctx.working_dir).await?;
        }
        Some(Commands::Openapi { client }) => {
            // FR-007 parity surface: emit the OpenAPI 3.1 document, or the
            // generated typed client, from the same route table the server
            // serves. Synchronous stdout writes only.
            write_openapi(client)?;
        }
        Some(Commands::AcpServer) => {
            // Spec `openhands` T-008 (FR-022, FR-028): serve the ACP endpoint on
            // stdio for an IDE client. Off by default - `acp_server::run` refuses
            // unless the feature is compiled in *and* `acp.server_enabled` is set.
            acp_server::run(
                ctx.config.read().await.clone().into(),
                Arc::clone(&ctx.session_processor),
                Arc::clone(&ctx.event_bus),
                ctx.working_dir.clone(),
            )
            .await?;
        }
    }
    Ok(AfterCommand::CheckpointWal)
}

/// Run the default mode: plain stdio with `--no-tui`, otherwise the desktop
/// GUI.
///
/// # Arguments
/// * `cli` - the parsed command line (interactive mode, `--log`, `--new`).
/// * `ctx` - the services the session runs with.
///
/// # Errors
/// Returns the interactive session's or the GUI's error.
async fn run_default_mode(cli: &Cli, ctx: CommandContext<'_>) -> Result<()> {
    // Default: open the desktop GUI (`--no-tui` keeps plain stdio).
    if cli.interactive.mode() == Mode::Plain {
        run_plain_interactive(
            &ctx.resolved_agent,
            &ctx.config,
            &ctx.provider_registry,
            ctx.session_manager,
            &ctx.session_processor,
            &ctx.storage,
            &ctx.event_bus,
        )
        .await?;
    } else {
        // Loaded in the background; the first turn waits for it (spec `plugins`
        // FR-008). Every other mode opens the host with its first turn.
        ctx.session_processor.open_plugin_host(&ctx.working_dir);
        launch_gui(
            ctx.event_bus,
            ctx.storage,
            ctx.provider_registry,
            ctx.session_processor,
            &ctx.resolved_agent,
            cli.log,
            if cli.new_session {
                StartupSession::New
            } else {
                StartupSession::Restore
            },
            ctx.gui_log_rx,
            ctx.db_path.clone(),
            &ctx.config,
            cli.config.is_some(),
            ctx.startup,
            ctx.gui_launcher,
        )
        .await?;
    }
    Ok(())
}

/// Run `codemason run <prompt>`: a `/new` prompt goes to the scaffolder,
/// anything else to a headless agent turn.
///
/// # Arguments
/// * `prompt` - the prompt text.
/// * `resolved_agent` - the agent the turn runs as.
/// * `config` - the shared runtime configuration.
/// * `provider_registry` - the provider registry.
/// * `session_manager` - the session manager.
/// * `session_processor` - the session processor.
///
/// # Returns
/// [`AfterCommand::SkipWalCheckpoint`] for a `/new` prompt, otherwise
/// [`AfterCommand::CheckpointWal`].
///
/// # Errors
/// Returns the scaffolder's or the headless run's error.
async fn run_prompt_command(
    prompt: String,
    resolved_agent: &Arc<agent::AgentInfo>,
    config: &Arc<tokio::sync::RwLock<Config>>,
    provider_registry: &Arc<provider::ProviderRegistry>,
    session_manager: &Arc<SessionManager>,
    session_processor: &Arc<SessionProcessor>,
    storage: &Arc<Storage>,
    event_bus: &Arc<EventBus>,
) -> Result<AfterCommand> {
    // FR-013 CLI parity: a `/new` prompt is executed by the same
    // scaffold engine as `codemason new`, not sent to the LLM. The
    // scaffolder is a deterministic local operation; there is no
    // agent turn to run.
    let trimmed = prompt.trim();
    if trimmed == "/new" || trimmed.starts_with("/new ") {
        cli::handle_new_prompt(trimmed.trim_start_matches("/new"))?;
        return Ok(AfterCommand::SkipWalCheckpoint);
    }
    run_headless(
        prompt,
        resolved_agent,
        config,
        provider_registry,
        session_manager,
        session_processor,
        storage,
        event_bus,
    )
    .await?;
    Ok(AfterCommand::CheckpointWal)
}

/// Run a `codemason session` sub-command.
///
/// # Arguments
/// * `command` - the session sub-command.
/// * `cli` - the parsed command line (`--log` for a resumed GUI).
/// * `ctx` - the services the command runs with.
///
/// # Errors
/// Returns an error when a resumed session does not exist, or the
/// sub-command's error.
async fn run_session_command(
    command: SessionCommands,
    cli: &Cli,
    ctx: CommandContext<'_>,
) -> Result<()> {
    match command {
        SessionCommands::List { project, json } => {
            run_session_list(&ctx.storage, project, json)?;
        }
        SessionCommands::Resume { id } => {
            // Verify session exists before launching the GUI
            if ctx.storage.get_session(&id)?.is_none() {
                anyhow::bail!("Session not found: {id}");
            }
            tracing::info!(session_id = %id, "Resuming session");
            launch_gui(
                ctx.event_bus,
                ctx.storage,
                ctx.provider_registry,
                ctx.session_processor,
                &ctx.resolved_agent,
                cli.log,
                StartupSession::Resume(id),
                ctx.gui_log_rx,
                ctx.db_path.clone(),
                &ctx.config,
                cli.config.is_some(),
                ctx.startup,
                ctx.gui_launcher,
            )
            .await?;
        }
        SessionCommands::ExportArchive {
            id,
            output,
            no_triggers,
            no_scheduled,
            no_loop_state,
            include_cost,
        } => {
            let config = codemason_agent::session::archive::ArchiveConfig {
                include_triggers: !no_triggers,
                include_jobs: !no_scheduled,
                include_loop_state: !no_loop_state,
                include_cost,
            };
            run_session_export(&ctx.storage, &id, &output, &config)?;
        }
        SessionCommands::Import { file } => {
            run_session_import(&ctx.storage, file).await?;
        }
    }
    Ok(())
}

/// Run `codemason stats`: print the usage and cost report.
///
/// # Arguments
/// * `days` - only count runs from the last N days.
/// * `project` - only count sessions of the current directory's project.
/// * `json` - emit JSON instead of a table.
/// * `storage` - the storage the report reads.
///
/// # Errors
/// Returns an error when the report cannot be built or written.
fn run_stats_command(
    days: Option<u32>,
    project: bool,
    json: bool,
    storage: &Arc<Storage>,
) -> Result<()> {
    let args = codemason_app_core::usage_stats::StatsArgs {
        days,
        project,
        json,
    };
    let cwd = std::env::current_dir()?;
    let report = codemason_app_core::usage_stats::usage_stats_report(storage, &args, &cwd)?;
    writeln!(std::io::stdout(), "{report}")?;
    Ok(())
}

/// Run `codemason config`: `check` runs the readiness check and exits,
/// anything else prints the loaded configuration.
///
/// # Arguments
/// * `command` - the config sub-command, if any.
/// * `cli` - the parsed command line (`--config`, `--agent`, `--model`, `--json`).
/// * `config` - the shared runtime configuration.
/// * `provider_registry` - the provider registry.
/// * `tool_registry` - the tool registry.
async fn run_config_command(
    command: Option<ConfigCommands>,
    cli: &Cli,
    config: &Arc<tokio::sync::RwLock<Config>>,
    provider_registry: &Arc<provider::ProviderRegistry>,
    tool_registry: &Arc<tool::ToolRegistry>,
) {
    match command {
        Some(ConfigCommands::Check { json }) => {
            run_cli_dry_run(cli, cli.json || json, provider_registry, tool_registry).await;
        }
        _ => {
            let config = config.read().await;
            cliprintln!("{:#?}", *config);
            drop(config);
        }
    }
}

/// Run a `codemason research` sub-command with the startup configuration.
///
/// # Arguments
/// * `command` - the research sub-command.
/// * `config` - the shared runtime configuration.
/// * `resolved_agent` - the agent whose model the research runs with.
/// * `storage` - the main storage connection.
/// * `provider_registry` - the provider registry.
///
/// # Errors
/// Returns the research command's error.
async fn run_research_command(
    command: Box<cli::ResearchCommands>,
    config: &Arc<tokio::sync::RwLock<Config>>,
    resolved_agent: &Arc<agent::AgentInfo>,
    storage: &Arc<Storage>,
    provider_registry: &Arc<provider::ProviderRegistry>,
) -> Result<()> {
    // Use the startup config, so `--config <file>` settings apply.
    let startup_config = Arc::new(config.read().await.clone());
    Box::pin(cli::handle_research_command_with_model(
        *command,
        startup_config,
        resolved_agent.model.clone(),
        Some(storage.clone()),
        Some(provider_registry.clone()),
    ))
    .await?;
    Ok(())
}

/// Stamp the crash marker as `forced exit` (not reported as unclean): run by
/// the quit safety net just before it calls `process::exit`.
fn stamp_forced_exit() {
    let _ = crash_dump::write_record(&data_dir(), &crate::working_dir(), "forced exit"); // INTENTIONAL: best-effort crash-marker stamp; the process is about to exit
}

/// Report a previous unclean exit, then stamp this process's crash marker.
fn check_and_stamp_crash_marker(working_dir: &std::path::Path) {
    // Read the PREVIOUS marker FIRST. `write_record` truncates and replaces the
    // marker with this process's pid, so checking afterwards could never see the
    // stale record (its pid would always be this live process) and the warning
    // below was unreachable (ANTIPAT A-01).
    let state_dir = data_dir();
    match crash_dump::previous_unclean_exit(&state_dir, working_dir) {
        Ok(Some(prev)) => {
            cliprintln_err!(
                "warning: previous codemason session (pid {}, started {}) exited without unwinding \
                 - check {} and any panic reports in log/panics/",
                prev.pid,
                prev.updated_at,
                crash_dump::record_path(&state_dir, working_dir).display()
            );
            cliprintln_err!("         {}", prev.core_dump_hint);
        }
        Ok(None) => {}
        Err(e) => cliprintln_err!("warning: could not read previous crash marker: {e}"),
    }

    // Stamp the crash marker before anything else can die: an abort (stack
    // overflow) or SIGKILL leaves the marker as "running", which the next
    // start reports. A clean return overwrites it with "clean exit".
    if let Err(e) = crash_dump::write_record(&state_dir, working_dir, "running") {
        cliprintln_err!("warning: failed to write crash marker: {e}");
    }
}

/// Install the global tracing subscriber for the selected command.
///
/// Returns the GUI log receiver (GUI mode only) and whether the GUI will run.
///
/// # Errors
///
/// Returns an error when the GUI will run but no display is reachable.
fn init_tracing(
    cli: &Cli,
) -> Result<(
    Option<codemason_app_core::log_channel::TuiLogReceiver>,
    bool,
)> {
    let filter = match codemason_app_core::tracing_layer::log_filter(&cli.log_level) {
        Ok(filter) => filter,
        Err(_) => {
            // Surface the fallback: a typo'd --log-level would otherwise be
            // silently downgraded to `warn` with no hint to the user.
            // SEC-078: `--log-level` is untrusted argv; neutralise control chars
            // and escape sequences before echoing it to the terminal.
            cliprintln_err!(
                "warning: invalid log level '{}' - falling back to 'warn'",
                codemason_types::sanitize_terminal::sanitize_terminal(&cli.log_level)
            );
            codemason_app_core::tracing_layer::log_filter("warn")?
        }
    };
    let gui_will_run = cli.interactive.mode() == Mode::Gui
        && matches!(
            cli.command,
            None | Some(Commands::Session {
                command: SessionCommands::Resume { .. }
            })
        );
    // An interactive run with no reachable display fails here, before the
    // tracing layer takes over, so the reason is visible on the terminal.
    if gui_will_run {
        codemason_gui::check_display()?;
    }
    // Commands whose stdout is a machine-readable document or report (`openapi`
    // emits the OpenAPI JSON or the generated TypeScript client; `models` prints
    // a `provider/model` line per model that both humans and the `--wire-matrix`
    // test parse; the parity subcommands `plugins`, `connectors`, `scheduled`,
    // `workflow`, `session`, `config`, `new`, `spec`, and `research` print a
    // report the CLI tests parse) must not have tracing log lines interleave
    // with that output. Route tracing to stderr for those commands so the stdout
    // stream stays pure.
    let machine_output = matches!(
        cli.command,
        Some(
            Commands::Openapi { .. }
                | Commands::Models { .. }
                | Commands::Plugins { .. }
                | Commands::Connectors { .. }
                | Commands::Scheduled { .. }
                | Commands::Workflow { .. }
                | Commands::New { .. }
                | Commands::Spec { .. }
                | Commands::Session { .. }
                | Commands::Project { .. }
                | Commands::Db { .. }
                | Commands::Stats { .. }
                | Commands::Config { .. }
                | Commands::Research { .. }
        )
    );
    let gui_log_rx = if gui_will_run {
        use tracing_subscriber::layer::SubscriberExt as _;
        use tracing_subscriber::util::SubscriberInitExt as _;
        let (tx, rx) = codemason_app_core::tracing_layer::tui_log_channel(512);
        tracing_subscriber::registry()
            .with(filter)
            .with(codemason_app_core::tracing_layer::TuiTracingLayer::new(tx))
            .init();
        Some(rx)
    } else if machine_output {
        use tracing_subscriber::layer::SubscriberExt as _;
        use tracing_subscriber::util::SubscriberInitExt as _;
        let layer = tracing_subscriber::fmt::layer().with_target(false);
        let layer = if matches!(cli.command, Some(Commands::Workflow { .. })) {
            // The log names commands from workflow files, which are untrusted.
            layer
                .with_ansi(false)
                .with_writer(BoxMakeWriter::new(|| workflow_cli::CleanStderr))
        } else {
            layer.with_writer(BoxMakeWriter::new(std::io::stderr))
        };
        tracing_subscriber::registry()
            .with(filter)
            .with(layer)
            .init();
        None
    } else {
        use tracing_subscriber::layer::SubscriberExt as _;
        use tracing_subscriber::util::SubscriberInitExt as _;
        tracing_subscriber::registry()
            .with(filter)
            .with(tracing_subscriber::fmt::layer().with_target(false))
            .init();
        None
    };
    Ok((gui_log_rx, gui_will_run))
}

/// Load the configuration from `--config <path>`, or the layered default.
///
/// # Errors
///
/// Returns an error when the file cannot be read or parsed.
fn load_startup_config(cli: &Cli) -> Result<Config> {
    let config = if let Some(ref path_str) = cli.config {
        let path = PathBuf::from(path_str);
        tracing::info!(config_path = %path.display(), "Loading config from file");
        // SEC-078: `--config <path>` is untrusted argv; neutralise control
        // characters before the path is echoed to the terminal.
        let raw_path = path.display().to_string();
        let safe_path = codemason_types::sanitize_terminal::sanitize_terminal(&raw_path);
        let content = std::fs::read_to_string(&path)
            .map_err(|e| anyhow::anyhow!("Failed to read config file '{safe_path}': {e}"))?;

        let mut parsed: Config = serde_json::from_str(&content).map_err(|e| {
            let line = e.line();
            let column = e.column();
            let problematic_line = content
                .lines()
                .nth(line.saturating_sub(1))
                .unwrap_or("<line not found>");
            // SEC-codemason-config-007 (SECTASKS T-061): the echoed source line can
            // contain a credential; redact it before it reaches the terminal/log.
            let problematic_line = codemason_types::sanitize::redact_secrets(problematic_line);
            // SEC-078: the echoed source line is untrusted file content; strip
            // control characters and escape sequences before printing.
            let problematic_line =
                codemason_types::sanitize_terminal::sanitize_terminal(&problematic_line);

            anyhow::anyhow!(
                "Failed to parse config file '{safe_path}':\n\
                           Error at line {}, column {}:\n\
                           {}\n\
                           Problematic line:\n\
                           {}\n\
                           {}^\n\
                           Parse error: {}",
                line,
                column,
                "─".repeat(80),
                problematic_line,
                " ".repeat(column.saturating_sub(1)),
                e
            )
        })?;
        // The explicit file is the only config this process loaded, so a
        // runtime-flag toggle (`/yolo`, Alt+Y) must write back to it; the
        // user-global `codemason.json` is never read in `--config` mode and a write
        // there would never round-trip (the "/yolo does not persist" report).
        codemason_config::Config::set_config_write_target(Some(path.clone()));
        // As a loaded config file has it, so that the app can name the file.
        if let Some(scheduled) = parsed.scheduled.as_mut() {
            scheduled.file = std::path::absolute(&path).ok();
        }
        parsed.config_paths.push(path);
        parsed
    } else {
        Config::load()?
    };
    Ok(config)
}

/// Prune messages past the opt-in retention window on a blocking thread, and
/// the Auto-fix bookkeeping that shares the pass.
fn spawn_message_retention(config: &Config, storage: &Arc<Storage>) {
    {
        let retention = config.storage.retention;
        let days = retention.message_days;
        if let Some(window) = retention.message_window() {
            let storage = Arc::clone(&storage);
            tokio::task::spawn_blocking(move || match storage.prune_messages_older_than(window) {
                Ok(0) => {
                    tracing::debug!(days, "Message retention: no messages older than the window")
                }
                Ok(deleted) => {
                    tracing::info!(deleted, days, "Expired messages past the retention window");
                }
                Err(e) => {
                    tracing::warn!(error = %e, days, "Message retention failed");
                }
            });
        } else if retention.enabled {
            // A zero-day window would delete every message on every start.
            tracing::warn!(
                days,
                "Message retention skipped: storage.retention.message_days must be >= 1"
            );
        }
        // Auto-fix bookkeeping is pruned whether or not message retention is
        // on: it is machine-written dedup and history, never a transcript, so
        // it has no reason to wait for the user to opt in to message expiry.
        let days = i64::from(retention.autofix_days);
        let keep = usize::try_from(retention.autofix_commits).unwrap_or(usize::MAX);
        let storage = Arc::clone(storage);
        tokio::task::spawn_blocking(move || {
            match chrono::Duration::try_days(days)
                .ok_or_else(|| {
                    anyhow::anyhow!("autofix retention window out of range: {days} days")
                })
                .and_then(|window| storage.prune_autofix_history(window, keep))
            {
                Ok((0, 0)) => tracing::debug!(days, keep, "Auto-fix history: nothing to prune"),
                Ok((events, history)) => {
                    tracing::info!(events, history, days, keep, "Pruned Auto-fix history");
                }
                Err(e) => tracing::warn!(error = %e, days, "Auto-fix history prune failed"),
            }
        });
    }
}

/// Remove `/undo` workspace snapshots older than
/// `storage.retention.snapshot_days` in the background.
///
/// Runs whether or not message retention is on; see
/// [`codemason_config::retention::RetentionConfig::snapshot_days`].
fn spawn_snapshot_expiry(retention: codemason_config::retention::RetentionConfig) {
    let Some(window) = retention.snapshot_window() else {
        return;
    };
    let days = retention.snapshot_days;
    tokio::spawn(async move {
        match codemason_agent::session::turn_snapshot::expire_older_than(window).await {
            Ok(report) if report.turns == 0 && report.stores == 0 => {
                tracing::debug!(days, "Undo snapshots: nothing older than the window");
            }
            Ok(report) => tracing::info!(
                turns = report.turns,
                stores = report.stores,
                days,
                "Expired undo snapshots past the retention window"
            ),
            Err(e) => tracing::warn!(error = %e, days, "Undo snapshot expiry failed"),
        }
    });
}

/// Warm the session message FTS index on a separate connection, off-thread.
fn spawn_search_index_warmup(db_path_warm: PathBuf) {
    tokio::task::spawn_blocking(move || match Storage::open(&db_path_warm) {
        Ok(warm_storage) => match warm_storage.warm_message_search_index() {
            Ok(count) => tracing::info!(indexed_messages = count, "Warmed message search index"),
            Err(e) => tracing::warn!(error = %e, "Failed to warm message search index"),
        },
        Err(e) => tracing::warn!(error = %e, "Failed to open storage for FTS warmup"),
    });
}

/// Seed the secret registry from stored credentials and well-known env vars.
fn seed_secret_registry(storage: &Arc<Storage>) {
    {
        let storage = Arc::clone(&storage);
        tokio::task::spawn_blocking(move || {
            if let Err(e) = storage.seed_secret_registry() {
                tracing::warn!(error = %e, "Failed to seed secret registry from database");
            }
        });
    }

    // Also seed from well-known environment variables.
    //
    // SEC-codemason-types-004 (SECTASKS T-046): the GitLab / GitHub / Tavily
    // credentials the tools accept from the environment were never
    // registered, so a token echoed by a failing command could reach the log or
    // the SSE stream in cleartext - the pattern layer does not know
    // `glpat-...` shapes in every position.
    for var in [
        "ANTHROPIC_API_KEY",
        "OPENAI_API_KEY",
        "GENERIC_OPENAI_API_KEY",
        "OLLAMA_API_KEY",
        "GITLAB_TOKEN",
        "GITHUB_TOKEN",
        "GH_TOKEN",
        "TAVILY_API_KEY",
        "LANGSEARCH_API_KEY",
        "PERPLEXITY_API_KEY",
        "EXA_API_KEY",
        "SERPER_API_KEY",
        // Audit high/medium findings: these live credentials were absent from
        // the seed, so a value a child process echoed reached the log or the SSE
        // stream in cleartext unless it happened to match a generic pattern. A
        // bare 32-hex Azure key matches no pattern at all.
        "GEMINI_API_KEY",
        "GOOGLE_API_KEY",
        "XAI_API_KEY",
        "OPENROUTER_API_KEY",
        "HF_TOKEN",
        "AZURE_AI_FOUNDRY_API_KEY",
        "AWS_ACCESS_KEY_ID",
        "AWS_SECRET_ACCESS_KEY",
        "AWS_SESSION_TOKEN",
        // The HTTP server's own bearer token: read at startup below, and until now
        // registered nowhere, so an echo of it survived redaction (audit medium
        // finding).
        "CODEMASON_TOKEN",
    ] {
        if let Ok(val) = std::env::var(var) {
            codemason_agent::sanitize::register_secret(&val);
        }
    }
}

/// Build the provider and tool registries and wire storage into providers.
fn build_registries(
    storage: &Arc<Storage>,
    config: &Config,
) -> (Arc<provider::ProviderRegistry>, Arc<tool::ToolRegistry>) {
    let provider_registry = Arc::new(provider::create_default_registry());
    // Attach the provider registry to the router so it can delegate to
    // concrete providers at chat time.
    if let Some(router_provider) = provider_registry
        .get_as_any("router")
        .and_then(|p| p.downcast_ref::<codemason_llm::providers::router::RouterProvider>())
    {
        router_provider.set_registry(Arc::clone(&provider_registry));
        router_provider.set_storage(Arc::clone(&storage));
    }
    // Attach storage to the OpenRouter provider so chat clients can resolve
    // the encrypted credential stored via `codemason auth openrouter <key>`.
    if let Some(openrouter_provider) = provider_registry
        .get_as_any("openrouter")
        .and_then(|p| p.downcast_ref::<codemason_llm::providers::openrouter::OpenRouterProvider>())
    {
        openrouter_provider.set_storage(Arc::clone(&storage));
    }
    // Attach storage and the configured Codex base URL to the OpenAI account
    // provider so model discovery resolves the stored credential (FR-015,
    // NFR-003).
    if let Some(account_provider) = provider_registry
        .get_as_any("openai_account")
        .and_then(|p| {
            p.downcast_ref::<codemason_llm::providers::openai_account::OpenAiAccountProvider>()
        })
    {
        account_provider.set_storage(Arc::clone(&storage));
        let base_url = config
            .provider
            .get("openai_account")
            .and_then(|provider| provider.api.as_ref())
            .and_then(|api| api.base_url.as_deref());
        account_provider.set_base_url(base_url);
    }
    let tool_registry = Arc::new(tool::create_default_registry());
    (provider_registry, tool_registry)
}

/// Resolve the startup agent and apply the `--maxsteps` / model overrides.
///
/// # Errors
///
/// Returns an error for an unknown agent or a malformed `--model`.
fn resolve_startup_agent(
    cli: &Cli,
    config: &Config,
    provider_registry: &Arc<provider::ProviderRegistry>,
    storage: &Arc<Storage>,
    startup: &mut StartupTimings,
) -> Result<Arc<agent::AgentInfo>> {
    // Resolve the active agent
    let agent_name = &cli.agent;
    tracing::info!(agent = %agent_name, "Resolving agent");
    let t0 = Instant::now();
    let mut resolved_agent =
        agent::resolve_agent_with_model(agent_name, &config, provider_registry.as_ref())?;
    startup.record("Agent resolve", t0.elapsed());
    tracing::info!(agent = %resolved_agent.name, model = ?resolved_agent.model, "Agent resolved");

    // Apply CLI --maxsteps override if provided
    if let Some(max) = cli.maxsteps {
        Arc::make_mut(&mut resolved_agent).max_steps = Some(max);
    }

    // Apply model selection with priority:
    //   1. --model CLI flag (provider/model format)
    //   2. storage selected_model (saved by TUI /provider or /model command)
    //   3. registry default order (local/self-hosted providers registered first)
    //
    // Skip override when the agent has model_pinned=true (custom agents that
    // explicitly fix a model should not be overridden by global selection).
    let t0 = Instant::now();
    if let Some(ref model_str) = cli.model {
        if let Some((provider, model)) = model_str.split_once('/') {
            Arc::make_mut(&mut resolved_agent).model = Some(agent::ModelRef {
                provider_id: provider.to_string(),
                model_id: model.to_string(),
            });
            Arc::make_mut(&mut resolved_agent).model_pinned = true;
        } else {
            anyhow::bail!(
                "Invalid --model format '{model_str}'. Expected 'provider/model' (e.g. 'copilot/claude-sonnet-4.5')"
            );
        }
    } else if !resolved_agent.model_pinned || resolved_agent.model.is_none() {
        // Fall back to the user's stored provider/model preference
        if let Ok(Some(model_str)) = storage.get_setting("selected_model")
            && let Some((provider, model)) = model_str.split_once('/')
        {
            Arc::make_mut(&mut resolved_agent).model = Some(agent::ModelRef {
                provider_id: provider.to_string(),
                model_id: model.to_string(),
            });
        }
    }
    startup.record("Model selection", t0.elapsed());
    Ok(resolved_agent)
}

/// Create the session manager and the session processor that drives it.
fn build_session_processor(
    cli: &Cli,
    storage: &Arc<Storage>,
    event_bus: &Arc<EventBus>,
    provider_registry: &Arc<provider::ProviderRegistry>,
    tool_registry: &Arc<tool::ToolRegistry>,
    permission_checker: Arc<parking_lot::RwLock<PermissionChecker>>,
    stream_config: codemason_agent::StreamConfig,
) -> (Arc<SessionManager>, Arc<SessionProcessor>) {
    // Per-turn workspace snapshots for `/undo` and `/redo`.
    codemason_agent::session::turn_snapshot::enable(data_dir().join("snapshots"));

    let session_manager = Arc::new(SessionManager::new(storage.clone(), event_bus.clone()));
    tracing::debug!("Session manager created");
    let session_processor = Arc::new(SessionProcessor {
        session_manager: session_manager.clone(),
        provider_registry: provider_registry.clone(),
        tool_registry: tool_registry.clone(),
        permission_checker,
        event_bus: event_bus.clone(),
        agent_manager: std::sync::OnceLock::new(),
        team_managers: Default::default(),
        team_context_cache: std::sync::Arc::new(parking_lot::RwLock::new(
            std::collections::HashMap::new(),
        )),
        tool_repeat_guard: std::sync::Arc::new(parking_lot::Mutex::new(
            std::collections::HashMap::new(),
        )),
        mcp_client: std::sync::OnceLock::new(),
        connector_session: tokio::sync::RwLock::new(None),
        connector_statuses: tokio::sync::RwLock::new(None),
        code_index: std::sync::OnceLock::new(),
        project_code_indexes: Default::default(),
        project_tool_registries: Default::default(),
        plugin_hosts: codemason_agent::plugin_host::PluginHosts::new(
            codemason_app_core::app::SLASH_COMMANDS
                .iter()
                .map(|c| c.trigger.to_string())
                .collect(),
        ),
        mcp_notifications: Default::default(),
        mcp_launch: Default::default(),
        bg_service: std::sync::OnceLock::new(),
        active_spec: tokio::sync::RwLock::new(None),
        spec_manager: std::sync::OnceLock::new(),
        cached_tool_definitions: parking_lot::RwLock::new(None),
        cached_tool_names: parking_lot::RwLock::new(None),
        cached_tool_definition_bytes: parking_lot::RwLock::new(None),
        llm_client_cache: parking_lot::RwLock::new(std::collections::HashMap::new()),
        cached_config: parking_lot::Mutex::new(None),
        extraction_engine: std::sync::OnceLock::new(),
        stream_config,
        auto_approve: cli.yes,
        system_prompt_cache: parking_lot::RwLock::new(None),
        skill_body_cache: std::sync::Arc::new(std::sync::RwLock::new(
            std::collections::HashMap::new(),
        )),
        read_timestamps: std::sync::Arc::new(std::sync::RwLock::new(
            std::collections::HashMap::new(),
        )),
        activity_log: std::sync::OnceLock::new(),
        activity_log_tx: tokio::sync::Mutex::new(None),
        skill_registry_cache: parking_lot::Mutex::new(None),
        active_loops: tokio::sync::RwLock::new(std::collections::HashMap::new()),
        active_loop_specs: tokio::sync::RwLock::new(std::collections::HashMap::new()),
        active_loop_interrupts: parking_lot::RwLock::new(std::collections::HashMap::new()),
        active_loop_captures: tokio::sync::RwLock::new(std::collections::HashMap::new()),
        last_message_end_reason: std::sync::RwLock::new(std::collections::HashMap::new()),
        pending_verdicts: codemason_agent::session::pending::PendingVerdicts::new(),
        loop_store: Default::default(),
    });
    (session_manager, session_processor)
}

/// Store the files from before each `/loop` in the data directory, and remove
/// those that no loop needs any more.
fn wire_loop_captures(session_processor: &Arc<SessionProcessor>, storage: &Arc<Storage>) {
    let Some(data_dir) = codemason_config::user_dirs::data_dir() else {
        return;
    };
    let dir = data_dir.join("codemason").join("loops");
    session_processor.loop_store.set_capture_dir(dir);
    let (processor, storage) = (Arc::clone(session_processor), Arc::clone(storage));
    tokio::task::spawn_blocking(move || {
        if let Err(e) = processor.loop_store.sweep_captures(&storage) {
            tracing::warn!(error = %e, "old loop files not removed");
        }
    });
}

/// Wire the memory extractor, agent manager and background task service.
fn wire_agent_services(
    session_processor: &Arc<SessionProcessor>,
    auto_extract_config: codemason_config::AutoExtractConfig,
    event_bus: &Arc<EventBus>,
    storage: &Arc<Storage>,
    max_background_agents: usize,
    background_agent_timeout: u64,
) {
    wire_loop_captures(session_processor, storage);
    if auto_extract_config.enabled {
        let extraction_engine = Arc::new(codemason_agent::memory::ExtractionEngine::new(
            auto_extract_config,
        ));
        let _ = session_processor.extraction_engine.set(extraction_engine); // INTENTIONAL: OnceLock set race is benign
    }
    // Create AgentManager and wire it into the processor (breaks circular dep via OnceLock)
    let agent_manager = Arc::new(codemason_agent::task::AgentManager::new(
        event_bus.clone(),
        session_processor.clone(),
        max_background_agents,
        background_agent_timeout,
    ));
    let _ = session_processor.agent_manager.set(agent_manager); // INTENTIONAL: OnceLock set race is benign
    tracing::debug!(max_background_agents, "Agent manager initialized");

    // Wire the background task service into the processor (M3).
    let bg_service = Arc::new(codemason_agent::background::BackgroundTaskService::new(
        Arc::clone(&storage),
        event_bus.clone(),
    ));
    let _ = session_processor.bg_service.set(bg_service); // INTENTIONAL: OnceLock set race is benign
    tracing::debug!("Background task service initialized");
}

/// Publish the shared MCP client and connect the configured, plugin and
/// connector-bridged MCP servers on a background task.
async fn connect_mcp_servers(
    config: &Arc<tokio::sync::RwLock<Config>>,
    session_processor: &Arc<SessionProcessor>,
) {
    let (mcp_configs, connector_session) = {
        let working_dir = crate::working_dir();
        let guard = config.read().await;
        let mut merged = codemason_agent::plugin::plugin_mcp_servers(&working_dir, &guard.mcp);
        let connector_session = merge_connector_bridge(&working_dir, &guard, &mut merged);
        (merged, connector_session)
    };
    let mcp_server_count = mcp_configs.len();
    if mcp_server_count > 0 {
        tracing::info!(
            mcp_servers = mcp_server_count,
            "Connecting MCP servers (background)"
        );

        let sp = Arc::clone(&session_processor);
        // Publish the client *before* connecting any server: `/mcp`, the startup
        // report and the tool registry all read it, and the first server's
        // connect can block for seconds. The client is shared, so connecting
        // through a second handle still publishes every server the caller sees.
        // Its servers' notifications join the processor's queue (piegap FR-003).
        let mut launch_client = codemason_agent::mcp::McpClient::new();
        launch_client.set_notification_sink(sp.mcp_notification_sink());
        let shared_client = Arc::new(tokio::sync::RwLock::new(launch_client));
        sp.set_mcp_client(Arc::clone(&shared_client)).await;
        // Hand the live session its lifecycle owner before the connect loop
        // publishes any status: `/connectors enable|connect` drives this
        // session, so a connector enabled after startup is tracked by the same
        // object `/connectors list` reports from, and the status snapshot
        // loaded here is what the list overlays onto the store scan (FR-009).
        if let Some(session) = connector_session {
            // Wrap the session in a mutex so the TUI's `/connectors` surface can
            // mutate the same tracked session through a shared `Arc` (an
            // `Arc::get_mut` would always fail once the processor holds a handle).
            let session = Arc::new(tokio::sync::Mutex::new(session));
            sp.set_connector_statuses(Some(Arc::new(session.lock().await.statuses())))
                .await;
            sp.set_connector_session(session).await;
        }
        sp.connect_launch_mcp_servers(shared_client, mcp_configs);
    }
}

/// Open the activity-log store off-thread, expire runs past the opt-in
/// retention window (FR-016), and wire the store into the processor.
fn spawn_activity_log_open(
    db_path: &std::path::Path,
    session_processor: &Arc<SessionProcessor>,
    retention: codemason_config::retention::RetentionConfig,
) {
    let alog_path = codemason_agent::storage::ActivityLog::default_path(&db_path);
    {
        let sp = Arc::clone(&session_processor);
        tokio::task::spawn_blocking(move || {
            match codemason_agent::storage::ActivityLog::open(&alog_path) {
                Ok(log) => {
                    // Expire before the writer starts, so no run recorded by
                    // this process can be caught by the pass.
                    expire_activity_runs(&log, retention);
                    sp.set_activity_log(Arc::new(log));
                    // PERF-040: start the single background writer that batches
                    // all activity-log appends from every session.
                    let rt = tokio::runtime::Handle::current();
                    let sp_writer = Arc::clone(&sp);
                    rt.spawn(async move { sp_writer.start_activity_writer().await });
                    tracing::info!(
                        path = %alog_path.display(),
                        "Activity log store initialized"
                    );
                }
                Err(e) => {
                    tracing::warn!(
                        error = %e,
                        path = %alog_path.display(),
                        "Failed to open activity log at startup; activity logging will be disabled"
                    );
                }
            }
        });
    }
}

/// Expire activity-log runs whose last event is older than
/// `storage.retention.activity_days`, when retention is enabled (FR-016).
fn expire_activity_runs(
    log: &codemason_agent::storage::ActivityLog,
    retention: codemason_config::retention::RetentionConfig,
) {
    let days = retention.activity_days;
    let Some(window) = retention.activity_window() else {
        if retention.enabled {
            tracing::warn!(
                days,
                "Activity retention skipped: storage.retention.activity_days must be >= 1"
            );
        }
        return;
    };
    match log.expire_runs_older_than(window) {
        Ok(expired) if expired.is_empty() => {
            tracing::debug!(days, "Activity retention: no runs older than the window");
        }
        Ok(expired) => {
            tracing::info!(
                expired = expired.len(),
                days,
                "Expired activity runs past the retention window"
            );
        }
        Err(e) => tracing::warn!(error = %e, days, "Activity retention failed"),
    }
}

/// Run the plain (no GUI) interactive loop: one agent turn per stdin line.
///
/// # Errors
///
/// Returns an error on stdin, session or stdout failures.
async fn run_plain_interactive(
    resolved_agent: &Arc<agent::AgentInfo>,
    config: &Arc<tokio::sync::RwLock<Config>>,
    provider_registry: &Arc<provider::ProviderRegistry>,
    session_manager: &Arc<SessionManager>,
    session_processor: &Arc<SessionProcessor>,
    storage: &Arc<Storage>,
    event_bus: &Arc<EventBus>,
) -> Result<()> {
    tracing::info!("Starting interactive mode (plain, no GUI)");
    use tokio::io::AsyncBufReadExt;

    let mut resolved_agent = resolved_agent.clone();
    let config_guard = config.read().await;
    let health_provider = startup_provider_id(storage, resolved_agent.model.as_ref());
    let health_storage = Arc::clone(storage);
    let health_config = config_guard.clone();
    tokio::spawn(async move {
        check_entry_provider_health(&health_storage, &health_config, health_provider.as_deref())
            .await;
    });
    // No `App` is built on this path either, so the watcher is started here:
    // a request bound from the plain interactive mode is polled like any
    // other. It is started with its consumer in the same step, because a
    // watcher nobody listens to records a wake-up as handled and the
    // corrective turn never happens (`start_headless_autofix`).
    let _autofix = codemason_app_core::app::start_headless_autofix(
        Arc::clone(storage),
        Arc::clone(event_bus),
        &config_guard,
        session_processor,
    )
    .map(|watcher| watcher.spawn_consumer(Arc::clone(session_processor)));
    agent::apply_fallback_thinking(
        Arc::make_mut(&mut resolved_agent),
        &config_guard,
        provider_registry.as_ref(),
    );

    tracing::info!("Starting codemason interactive mode (plain)");
    let dir = std::fs::canonicalize(".")?;
    let session = session_manager.create_session(dir)?;
    let reader = tokio::io::BufReader::new(tokio::io::stdin());
    let mut lines = reader.lines();
    while let Some(line) = lines.next_line().await? {
        if line.is_empty() {
            continue;
        }
        match session_processor
            .process_message(
                &session.id,
                &line,
                &resolved_agent,
                Arc::new(AtomicBool::new(false)),
            )
            .await
        {
            Ok(msg) => {
                if !crate::cli_out::writeln_io_log(
                    std::io::stdout().lock(),
                    format_args!("{}", msg.text_content()),
                ) {
                    return Err(cli::CliExit::failure().into());
                }
                report_cut_off(session_processor, &session.id);
            }
            Err(e) => tracing::error!(error = %e, "Failed to process message"),
        }
    }
    Ok(())
}

/// Launch the desktop GUI with `startup` as its first session.
///
/// # Errors
///
/// Returns an error when the GUI fails to start or exits with an error.
async fn launch_gui(
    event_bus: Arc<EventBus>,
    storage: Arc<Storage>,
    provider_registry: Arc<provider::ProviderRegistry>,
    session_processor: Arc<SessionProcessor>,
    resolved_agent: &agent::AgentInfo,
    show_log: bool,
    startup: StartupSession,
    gui_log_rx: Option<codemason_app_core::log_channel::TuiLogReceiver>,
    db_path: PathBuf,
    config: &tokio::sync::RwLock<Config>,
    is_explicit_config: bool,
    timings: StartupTimings,
    launcher: codemason_gui::GuiLauncher,
) -> Result<()> {
    let (config_paths, scheduled, desk) = {
        let config = config.read().await;
        // The app reads the config files again when they change, but never the
        // one that `--config` names.
        let scheduled = is_explicit_config.then(|| service_config(&config));
        (config.config_paths.clone(), scheduled, config.desk.clone())
    };
    // `run_gui`'s future is large; box it so it is heap-allocated
    // rather than inlined into this caller's future
    // (clippy::large_futures).
    let result = Box::pin(codemason_gui::run_gui(codemason_gui::GuiOptions {
        event_bus,
        storage,
        provider_registry,
        session_processor,
        agent: resolved_agent.clone(),
        show_log,
        startup,
        log_rx: gui_log_rx.unwrap_or_else(|| tui_log_channel(1).1),
        db_path,
        desk,
        config_paths,
        scheduled,
        price_source: Some(RefreshSource::default()),
        ollama_account_url: Some(OLLAMA_CLOUD_URL.to_string()),
        timings,
        launcher,
    }))
    .await;
    window_end(result)
}

/// What the end of the window means for the program, which is told here when the display
/// was lost.
fn window_end(result: Result<()>) -> Result<()> {
    let Err(e) = result else { return Ok(()) };
    match e.downcast_ref() {
        // The app has saved and stopped what it does when its window is closed. That is
        // no failure of the program.
        Some(codemason_gui::GuiLaunchError::DisplayLost { saved: true, .. }) => {
            cliprintln_err!("codemason: {e}");
            Ok(())
        }
        // Said here, as `main` may not get to it: when libX11 calls `exit`, the process
        // ends as soon as the program has. `program_end` does not say it again.
        Some(codemason_gui::GuiLaunchError::DisplayLost { saved: false, .. }) => {
            cliprintln_err!("codemason: {e}");
            Err(e)
        }
        _ => Err(e),
    }
}

/// Run one headless agent turn for `prompt` and print the reply.
///
/// A `!cmd` prompt runs the validated shell command first and asks the
/// model to review its output.
///
/// # Errors
///
/// Returns an error on session, shell-task or stdout failures.
async fn run_headless(
    prompt: String,
    resolved_agent: &Arc<agent::AgentInfo>,
    config: &Arc<tokio::sync::RwLock<Config>>,
    provider_registry: &Arc<provider::ProviderRegistry>,
    session_manager: &Arc<SessionManager>,
    session_processor: &Arc<SessionProcessor>,
    storage: &Arc<Storage>,
    event_bus: &Arc<EventBus>,
) -> Result<()> {
    tracing::info!("Starting headless run mode");
    let mut resolved_agent = resolved_agent.clone();
    let config_guard = config.read().await;
    let health_provider = startup_provider_id(storage, resolved_agent.model.as_ref());
    let health_storage = Arc::clone(storage);
    let health_config = config_guard.clone();
    tokio::spawn(async move {
        check_entry_provider_health(&health_storage, &health_config, health_provider.as_deref())
            .await;
    });
    // A headless run builds no `App`, so this is the only place the Auto-fix
    // watcher can start for it: a request bound by a tool call in this run is
    // then polled like any other (see `start_headless_autofix`). Its consumer
    // runs the corrective turns a wake-up asks for, and the drain below gives
    // them their chance to finish before this one-shot process exits - a
    // wake-up taken during the turn would otherwise be dropped, with its item
    // already recorded as handled.
    let autofix = codemason_app_core::app::start_headless_autofix(
        Arc::clone(storage),
        Arc::clone(event_bus),
        &config_guard,
        session_processor,
    )
    .map(|watcher| watcher.spawn_consumer(Arc::clone(session_processor)));
    agent::apply_fallback_thinking(
        Arc::make_mut(&mut resolved_agent),
        &config_guard,
        provider_registry.as_ref(),
    );
    let dir = std::fs::canonicalize(".")?;
    let session = session_manager.create_session(dir.clone())?;

    // If the prompt starts with `!`, run it as a shell command first
    // and ask the model to review the output.
    let final_prompt = if let Some(cmd) = prompt.strip_prefix('!') {
        let cmd = cmd.trim();
        if cmd.is_empty() {
            prompt.clone()
        } else {
            // SEC-077: the bang command must pass the same 7-layer bash
            // validation the `Bash` tool applies; otherwise
            // `codemason run "!<cmd>"` bypassed every guard (banned tools,
            // directory escape, denied patterns, obfuscation).
            if let Err(e) = codemason_tools_core::bash::validate_shell_command(cmd, &dir).await {
                cliprintln_err!("command rejected: {e}");
                std::process::exit(2);
            }
            // Async context: spawn_blocking keeps a slow/hanging shell
            // command from stalling the tokio worker thread (the bash
            // tool applies the same principle via kill_on_drop).
            let owned_cmd = cmd.to_string();
            let output = tokio::task::spawn_blocking(move || {
                std::process::Command::new(codemason_tools_core::bash::posix_shell())
                    .arg("-c")
                    .arg(&owned_cmd)
                    .output()
            })
            .await
            .map_err(|e| anyhow::anyhow!("bang command task failed: {e}"))?;
            codemason_agent::bang_command::bang_command_prompt_from_output(cmd, &output)
        }
    } else {
        prompt.clone()
    };

    let cut_off = match session_processor
        .process_message(
            &session.id,
            &final_prompt,
            &resolved_agent,
            Arc::new(AtomicBool::new(false)),
        )
        .await
    {
        Ok(msg) => {
            if !crate::cli_out::writeln_io_log(
                std::io::stdout(),
                format_args!("{}", msg.text_content()),
            ) {
                return Err(cli::CliExit::failure().into());
            }
            report_cut_off(session_processor, &session.id)
        }
        Err(e) => {
            tracing::error!(error = %e, "Run failed");
            // Kill any stdio MCP server children before exiting: a
            // leaked child outlives this one-shot run as an orphan.
            session_processor.shutdown_mcp().await;
            std::process::exit(1);
        }
    };
    // Tear down MCP connections so the stdio server children codemason
    // spawned are killed before this short-lived process exits.
    session_processor.shutdown_mcp().await;
    drain_headless_autofix(autofix.as_ref()).await;
    if cut_off {
        // A script must not take the printed text for the whole answer.
        return Err(cli::CliExit::failure().into());
    }
    Ok(())
}

/// Says on stderr that the last reply of `session_id` was cut off, when it was,
/// and returns whether that is so.
fn report_cut_off(session_processor: &SessionProcessor, session_id: &str) -> bool {
    let reason = session_processor.last_message_end_reason(session_id);
    let Some(reason) = reason.filter(|reason| reason.cut_off().is_some()) else {
        return false;
    };
    cliprintln_err!("the reply was cut off ({reason}); the text above may be incomplete");
    true
}

/// How long a one-shot `cdmn run` waits for the turns its Auto-fix wake-ups
/// started before it exits.
///
/// It is a ceiling on patience, not a turn timeout: the point is to let a
/// wake-up taken during the run finish what it started, not to hold the process
/// open indefinitely. Whatever is still running when this passes is reported,
/// because its item is already recorded as handled and nothing else will.
const HEADLESS_AUTOFIX_DRAIN: std::time::Duration = std::time::Duration::from_secs(300);

/// Waits for the one-shot run's Auto-fix wake-ups to finish.
///
/// A process that exits with a wake-up halfway through has already had the
/// watcher record the item as reported, so no later run would retry it. This is
/// the drain [`run_headless`] needs and a long-lived front end does not.
async fn drain_headless_autofix(
    autofix: Option<&codemason_app_core::app::HeadlessAutofixConsumer>,
) {
    let Some(autofix) = autofix else {
        return;
    };
    let unfinished = autofix.drain(HEADLESS_AUTOFIX_DRAIN).await;
    if unfinished > 0 {
        tracing::warn!(
            unfinished,
            ran = autofix.turns_started(),
            "autofix: exiting with wake-up turns still running; \
             their items are recorded as reported and will not be retried"
        );
    } else if autofix.turns_started() > 0 {
        tracing::info!(
            ran = autofix.turns_started(),
            "autofix: wake-up turns finished before exit"
        );
    }
}

/// Serve the HTTP API on `addr` until the server exits.
///
/// # Errors
///
/// Returns an error when the OpenAI surface is enabled without a token, or
/// when the server fails.
async fn serve(
    addr: String,
    event_bus: Arc<EventBus>,
    config: Arc<tokio::sync::RwLock<Config>>,
    storage: Arc<Storage>,
    session_processor: Arc<SessionProcessor>,
) -> Result<()> {
    tracing::info!(address = %addr, "Starting HTTP server");
    // FR-021: health-check the configured OpenAI account provider at startup
    // without delaying the listener; a failure logs the provider unavailable.
    let health_provider = startup_provider_id(&storage, None);
    let health_storage = Arc::clone(&storage);
    let health_config = { config.read().await.clone() };
    tokio::spawn(async move {
        check_entry_provider_health(&health_storage, &health_config, health_provider.as_deref())
            .await;
    });
    // FR-012, FR-024, FR-032: when the OpenAI-compatible surface is
    // explicitly enabled, its bearer token must be configured. The token
    // is the server's one bearer token (FR-024) - codemason does not run a
    // second credential - resolved from `openai.token` then the ambient
    // `CODEMASON_TOKEN`, instead of the ephemeral generated one. When the
    // surface is enabled without one, refuse to start rather than serve
    // it unauthenticated (FR-032).
    let (openai_enabled, openai_token) = {
        let guard = config.read().await;
        let enabled = guard.openai_surface_enabled();
        let token = guard.openai_surface_token().or_else(|| {
            // Route the ambient fallback through the canonical
            // credential reader so blank/whitespace handling matches
            // the rest of the workspace (audit T-111).
            codemason_config::credential_env::read_credential_env("CODEMASON_TOKEN")
        });
        (enabled, token)
    };
    let auth_token = if openai_enabled {
        match openai_token {
            Some(token) => token,
            None => anyhow::bail!(
                "the OpenAI-compatible surface is enabled (openai.enabled: true) \
                         but no bearer token is configured; set `openai.token` or \
                         CODEMASON_TOKEN, or disable the surface"
            ),
        }
    } else if let Some(token) = openai_token {
        token
    } else {
        // No configured token: generate one for this run and print it,
        // or every protected route would answer 401 with no way to
        // learn the credential (SI-02; owner decision O-04). stderr,
        // so it never mixes with piped stdout.
        let token = uuid::Uuid::new_v4().to_string();
        eprintln!(
            "cdmn serve: no bearer token configured (openai.token or CODEMASON_TOKEN); \
                     using a token generated for this run:\n  {token}\n\
                     Send it as `Authorization: Bearer <token>`."
        );
        token
    };
    // The scheduled job engine (spec `openhands` T-016; FR-014) keeps the
    // config the server was started with, including `--config <file>`. It is
    // started below, once the port is bound.
    let job_engine = JobEngine::new(
        Arc::clone(&session_processor),
        ConfigSource::Fixed(service_config(&*config.read().await)),
        crate::working_dir(),
    );
    job_engine.register(Arc::new(
        codemason_app_core::app::research_job::ResearchUpdates::new(Arc::clone(&session_processor)),
    ));
    let orchestrator_registry = codemason_agent::orchestrator::AgentRegistry::new();
    let coordinator = codemason_agent::orchestrator::Coordinator::new(orchestrator_registry);
    // Auto-fix is a per-process background task, not a window feature: a bound
    // request is watched wherever a session runs. The GUI reaches the watcher
    // through `App`, but this front end builds none, so without this call
    // Auto-fix never polled at all under `cdmn serve`. Its consumer runs the
    // corrective turns a wake-up asks for: a watcher nobody listens to records
    // the item as handled and the turn never happens.
    let autofix = {
        let guard = config.read().await;
        codemason_app_core::app::start_headless_autofix(
            Arc::clone(&storage),
            Arc::clone(&event_bus),
            &guard,
            &session_processor,
        )
    }
    .map(|watcher| watcher.spawn_consumer(Arc::clone(&session_processor)));
    if autofix.is_none() {
        tracing::warn!("Auto-fix watcher not started: no async runtime for this front end");
    }
    // The config the tools of a session read, so its sandboxes are found.
    let (processor, sandbox_sessions) = (Arc::clone(&session_processor), Arc::clone(&storage));
    let state = codemason_server::routes::AppState {
        event_bus,
        config,
        storage,
        session_processor,
        job_engine: Arc::clone(&job_engine),
        auth_token,
        rate_limiter: Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new())),
        coordinator: Some(coordinator),
        research_runs: Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new())),
        research_finished: Arc::new(tokio::sync::Mutex::new(
            codemason_server::routes::research::FinishedRuns::new(),
        )),
        research_root: Arc::new(crate::working_dir().join("research")),
        worktree_root: Arc::new(
            codemason_agent::project::worktree::default_worktree_root()
                .unwrap_or_else(|| crate::working_dir().join(".codemason/worktrees")),
        ),
    };
    let listener = codemason_server::routes::bind(&addr).await?;
    // Only now: the engine claims due jobs at once, and a claimed due time is
    // lost if the process then ends because the port is taken.
    let _job_engine_handle = job_engine.start();
    let _sandbox_janitor =
        SandboxJanitor::start(move || processor.load_config_in_force(), sandbox_sessions);
    let price_refresh = catalog_file().map(|file| cost::start(RefreshSource::default(), file));
    let served = codemason_server::routes::serve_on(listener, state).await;
    if let Some(refresh) = price_refresh {
        refresh.abort();
    }
    served
}

/// Run a `codemason project` subcommand.
///
/// # Errors
///
/// Returns an error on an unknown project, storage or stdout failure.
async fn run_project_command(
    command: ProjectCommands,
    config: &Arc<tokio::sync::RwLock<Config>>,
    storage: &Arc<Storage>,
    event_bus: &Arc<EventBus>,
) -> Result<()> {
    use codemason_agent::project::{ProjectManager, report};
    let github_hosts = config.read().await.vcs.github.hosts.clone();
    let manager = ProjectManager::new(Arc::clone(&storage), Arc::clone(&event_bus))
        .with_github_hosts(github_hosts);
    let find = |name: &str| {
        manager
            .find(name)?
            .ok_or_else(|| anyhow::anyhow!("no project named '{name}'"))
    };
    let mut stdout = std::io::stdout().lock();
    match command {
        ProjectCommands::List => write!(stdout, "{}", report::projects_text(&storage)?)?,
        ProjectCommands::Show { name } => {
            let project = find(&name)?;
            let live = storage.list_project_sessions(&project.id, false)?.len();
            write!(stdout, "{}", report::project_text(&project, live))?;
        }
        ProjectCommands::Add { path } => {
            let dir = std::path::Path::new(&path)
                .canonicalize()
                .with_context(|| format!("cannot use '{path}'"))?;
            anyhow::ensure!(dir.is_dir(), "'{path}' is not a directory");
            let project = manager.resolve_for_dir(&dir)?;
            write!(stdout, "{}", report::project_text(&project, 0))?;
        }
        ProjectCommands::Remove { name } => {
            let project = find(&name)?;
            manager.remove(&project.id)?;
            writeln!(
                stdout,
                "Removed project {} from the list; its files are untouched.",
                project.name
            )?;
        }
    }
    Ok(())
}

/// Print the session list, grouped by project, as text or JSON.
///
/// # Errors
///
/// Returns an error on storage, serialisation or stdout failures.
fn run_session_list(storage: &Arc<Storage>, project: Option<String>, json: bool) -> Result<()> {
    use codemason_agent::project::report;
    let mut stdout = std::io::stdout().lock();
    if json {
        let listing = report::grouped_sessions_json(&storage, project.as_deref())?;
        writeln!(stdout, "{}", serde_json::to_string_pretty(&listing)?)?;
    } else {
        write!(
            stdout,
            "{}",
            report::grouped_sessions_text(&storage, project.as_deref())?
        )?;
    }
    Ok(())
}

/// Export session `id` to an archive at `output`; exits 1 on failure.
///
/// # Errors
///
/// Returns an error when stdout cannot be written.
fn run_session_export(
    storage: &Arc<Storage>,
    id: &str,
    output: &str,
    config: &codemason_agent::session::archive::ArchiveConfig,
) -> Result<()> {
    use codemason_agent::session::archive::export_session_archive;
    use std::path::Path;

    match export_session_archive(storage, id, Path::new(output), config) {
        Ok(archive_path) => {
            writeln!(
                std::io::stdout(),
                "Exported session {} to {}",
                id,
                archive_path.display()
            )?;
        }
        Err(e) => {
            cliprintln_err!("codemason session export: {e}");
            std::process::exit(1);
        }
    }
    Ok(())
}

/// Import a session archive from `file`; exits 1 on failure.
///
/// # Errors
///
/// Returns an error when stdout cannot be written.
async fn run_session_import(storage: &Arc<Storage>, file: String) -> Result<()> {
    use codemason_agent::session::archive::{ImportConfig, import_session_archive};
    use std::path::Path;

    let archive_path = Path::new(&file);
    let config = ImportConfig {
        verify_checksums: true,
        import_triggers: false,
        activate_triggers: false,
        activate_jobs: false,
        restore_loop_state: true,
    };

    match import_session_archive(&storage, archive_path, &config).await {
        Ok(result) => {
            writeln!(
                std::io::stdout(),
                "Imported session {} ({} messages, {} triggers, {} scheduled jobs, {} loop state files)",
                result.session_id,
                result.messages_imported,
                result.triggers_imported,
                result.jobs_imported,
                result.loop_state_files_restored
            )?;
        }
        Err(e) => {
            cliprintln_err!("codemason session import: {e}");
            std::process::exit(1);
        }
    }
    Ok(())
}

/// Delete (or with `dry_run`, count) messages older than the window.
///
/// # Errors
///
/// Returns an error on an out-of-range window, storage or stdout failure.
async fn run_db_prune(
    days: Option<u32>,
    dry_run: bool,
    config: &Arc<tokio::sync::RwLock<Config>>,
    storage: &Arc<Storage>,
) -> Result<()> {
    let days = match days {
        Some(0) => {
            cliprintln_err!("codemason db prune: --days must be at least 1");
            std::process::exit(2);
        }
        Some(days) => days,
        None => config.read().await.storage.retention.message_days,
    };
    let window = chrono::Duration::try_days(i64::from(days))
        .ok_or_else(|| anyhow::anyhow!("retention window out of range: {days} days"))?;

    if dry_run {
        let n = storage.count_messages_older_than(window)?;
        writeln!(
            std::io::stdout(),
            "Would delete {n} message(s) older than {days} day(s); sessions are kept."
        )?;
    } else {
        let deleted = storage.prune_messages_older_than(window)?;
        writeln!(
            std::io::stdout(),
            "Deleted {deleted} message(s) older than {days} day(s); sessions are kept."
        )?;
        writeln!(
            std::io::stdout(),
            "The database file does not shrink until a VACUUM, which needs \
                         exclusive access - stop every other codemason process first."
        )?;
    }
    Ok(())
}

/// Print the models of every provider, or of the `filter` provider.
///
/// # Errors
///
/// Returns an error when the listing cannot be formatted or written.
async fn list_models(
    filter: Option<String>,
    ollama_url: Option<String>,
    storage: &Arc<Storage>,
    provider_registry: &Arc<provider::ProviderRegistry>,
) -> Result<()> {
    // Buffer the model listing in a `String` first: the stdout lock is
    // not `Send`, so it must not be held across the `.await` calls
    // below (a `future_not_send` error otherwise). The buffer is
    // flushed to a single stdout lock once all awaits are done, so a
    // piped consumer such as `codemason models | head` still sees a single
    // writer.
    use std::fmt::Write as _;
    let mut out = String::new();
    if filter.as_deref() == Some("ollama_cloud") {
        let api_key = storage
            .get_provider_auth("ollama_cloud")
            .ok()
            .flatten()
            .filter(|k| !k.is_empty())
            .or_else(|| {
                codemason_config::credential_env::read_credential_env("OLLAMA_CLOUD_API_KEY")
            })
            .or_else(|| codemason_config::credential_env::read_credential_env("OLLAMA_API_KEY"))
            .unwrap_or_default();

        match codemason_agent::provider::ollama_cloud::list_ollama_cloud_models(
            &api_key,
            ollama_url.as_deref(),
        )
        .await
        {
            Ok(models) if models.is_empty() => {
                writeln!(out, "No models found on Ollama Cloud.")?;
            }
            Ok(models) => {
                writeln!(out, "ollama_cloud models:")?;
                for m in &models {
                    writeln!(out, "  ollama_cloud/{:<28} {}", m.id, m.name)?;
                }
                if api_key.is_empty() {
                    writeln!(
                        out,
                        "\nNote: Chat requires an API key. Run `codemason auth \
                                 ollama_cloud <key>` or set OLLAMA_API_KEY."
                    )?;
                }
            }
            Err(e) => {
                writeln!(out, "Could not connect to Ollama Cloud: {e}")?;
            }
        }
    } else if filter.as_deref() == Some("openrouter") {
        let api_key = storage
            .get_provider_auth("openrouter")
            .ok()
            .flatten()
            .filter(|k| !k.is_empty())
            .or_else(|| codemason_config::credential_env::read_credential_env("OPENROUTER_API_KEY"))
            .unwrap_or_default();

        if let Some(provider) = provider_registry.get("openrouter") {
            match provider.discover_models().await {
                Ok(models) if models.is_empty() => {
                    writeln!(out, "No models found on OpenRouter.")?;
                }
                Ok(models) => {
                    writeln!(out, "openrouter models:")?;
                    for ModelInfo { id, name, .. } in &models {
                        writeln!(out, "  openrouter/{:<28} {}", id, name)?;
                    }
                    if api_key.is_empty() {
                        writeln!(
                            out,
                            "\nNote: Chat requires an API key. Run `codemason auth \
                                     openrouter <key>` or set OPENROUTER_API_KEY."
                        )?;
                    }
                }
                Err(e) => {
                    writeln!(out, "Could not connect to OpenRouter: {e}")?;
                }
            }
        } else {
            writeln!(out, "OpenRouter provider is not registered.")?;
        }
    } else if filter.as_deref() == Some("ollama") || ollama_url.is_some() {
        match codemason_agent::provider::ollama::list_ollama_models(ollama_url.as_deref()).await {
            Ok(models) if models.is_empty() => {
                writeln!(
                    out,
                    "No models found on Ollama server. Pull models with: ollama pull <model>"
                )?;
            }
            Ok(models) => {
                writeln!(out, "ollama models:")?;
                for m in &models {
                    writeln!(out, "  ollama/{:<28} {}", m.id, m.name)?;
                }
            }
            Err(e) => {
                writeln!(out, "Could not connect to Ollama: {e}")?;
                writeln!(out, "Is Ollama running? Start with: ollama serve")?;
            }
        }
        if filter.as_deref() != Some("ollama") {
            let providers = provider_registry.list();
            for p in &providers {
                if p.id == "ollama" || p.id == "ollama_cloud" {
                    continue;
                }
                for m in &p.models {
                    writeln!(out, "{}/{}", p.id, m.id)?;
                }
            }
        }
    } else {
        let providers = provider_registry.list();
        let providers: Vec<_> = if let Some(ref f) = filter {
            providers.into_iter().filter(|p| p.id == *f).collect()
        } else {
            providers
        };

        if providers.is_empty() {
            writeln!(out, "No providers found matching filter")?;
        } else {
            for p in &providers {
                for m in &p.models {
                    writeln!(out, "{}/{}", p.id, m.id)?;
                }
            }
        }
    }
    // Flush stdout before the runtime is shut down so a closed pipe
    // (e.g. `codemason models | head`) cannot race the print and turn into
    // a `Broken pipe` panic (see the note on `main`'s bounded shutdown).
    // The `write_io_log` helper classifies EPIPE as benign and logs it at
    // `debug` rather than propagating a
    // `failed printing to stdout` panic.
    let mut stdout = std::io::stdout().lock();
    if !crate::cli_out::write_io_log(&mut stdout, format_args!("{out}"), false) {
        return Err(cli::CliExit::failure().into());
    }
    Ok(())
}

/// Run a `codemason memory` subcommand.
///
/// # Errors
///
/// Returns an error on storage or stdout failures.
fn run_memory_command(command: MemoryCommands, storage: &Arc<Storage>) -> Result<()> {
    let project_dir = crate::working_dir();
    match command {
        MemoryCommands::List => {
            let mut stdout = std::io::stdout().lock();

            // List structured memory stats for the project the working
            // directory belongs to: the same scope `memory_store` writes under,
            // so a run from a worktree sees the checkout's memories.
            let scope = storage.memory_scope(&project_dir);
            let memory_count = storage.count_memories_in_scope(&scope)?;
            writeln!(stdout, "Structured memories: {memory_count}")?;

            if memory_count == 0 {
                writeln!(
                    stdout,
                    "
No memories stored for this project yet."
                )?;
            } else {
                writeln!(
                    stdout,
                    "
Use the TUI Memory panel (Alt+M or /memory) to browse entries."
                )?;
            }
        }
    }
    Ok(())
}

/// Run a `codemason spec` subcommand.
///
/// # Errors
///
/// Returns an error when the cwd cannot be read or the command fails.
async fn run_spec_command(
    command: cli::SpecCommands,
    cli_model: Option<String>,
    config: &Arc<tokio::sync::RwLock<Config>>,
    storage: Arc<Storage>,
    provider_registry: Arc<provider::ProviderRegistry>,
) -> Result<()> {
    match command {
        cli::SpecCommands::GovCreate(args) => {
            let model_str =
                cli_model.or_else(|| storage.get_setting("selected_model").ok().flatten());
            let Some(model_ref) =
                model_str
                    .as_deref()
                    .and_then(|s| s.split_once('/'))
                    .map(|(provider, model)| agent::ModelRef {
                        provider_id: provider.to_string(),
                        model_id: model.to_string(),
                    })
            else {
                cliprintln_err!(
                    "codemason spec govcreate: no model configured \
                         - pass --model provider/model or set one via /model in the TUI"
                );
                std::process::exit(2);
            };
            let cwd =
                std::env::current_dir().map_err(|e| anyhow::anyhow!("cannot read cwd: {e}"))?;
            let tokens = args.to_token_string();
            cli::handle_govcreate_command(&tokens, model_ref, provider_registry, storage, cwd)
                .await?;
        }
        cli::SpecCommands::Status { spec_id, status } => {
            let cwd =
                std::env::current_dir().map_err(|e| anyhow::anyhow!("cannot read cwd: {e}"))?;
            // Use the startup config, so `--config <file>` gates apply.
            let sdd = config.read().await.sdd.clone();
            cli::handle_spec_status_command(&cwd, &spec_id, status.as_deref(), &sdd).await?;
        }
    }
    Ok(())
}

/// Write the OpenAPI document, or with `client` the TypeScript client.
///
/// # Errors
///
/// Returns an error when stdout cannot be written.
fn write_openapi(client: bool) -> Result<()> {
    let mut stdout = std::io::stdout().lock();
    if client {
        stdout.write_all(codemason_server::routes::openapi::typescript_client().as_bytes())?;
    } else {
        let doc = serde_json::to_string_pretty(&codemason_server::routes::openapi::document())?;
        stdout.write_all(doc.as_bytes())?;
        stdout.write_all(b"\n")?;
    }
    Ok(())
}

/// Resolve the enabled connectors into bridged MCP server configs, append them
/// to `merged`, and return the unconnected lifecycle session owner for the
/// caller's shared connect loop (T-008; FR-008, FR-012, FR-018, FR-020, FR-026,
/// FR-032, FR-033).
///
/// Returns `None` when the connector subsystem is switched off
/// (`connectors.enabled: false`, FR-021); the call then creates no connector
/// session and connects nothing.
///
/// The bridge's accepted `(bridged_id, config)` pairs are appended to the MCP
/// server set the existing background connect loop will start, so a connector's
/// tools surface as the ordinary `mcp_<server>_<tool>` tools of the shared
/// client (FR-020) without a second connection path. A bridged id that collides
/// with a configured `codemason.json` server (or another connector's server) is
/// refused by the bridge and reported rather than silently overwriting (FR-033).
///
/// The bridge itself never connects; the returned [`ConnectorSession`] is the
/// lifecycle owner the connect loop drives with the live per-server enable
/// ledger consulted through [`McpConnect`], so a server switched off in `/mcp`
/// is not started here (FR-018). The session must be kept alive for the process
/// lifetime: dropping it would drop every connection it owns.
///
/// [`McpConnect`]: codemason_connectors::lifecycle::McpConnect
fn merge_connector_bridge(
    working_dir: &std::path::Path,
    config: &codemason_agent::Config,
    merged: &mut Vec<(String, codemason_agent::McpServerConfig)>,
) -> Option<ConnectorSession> {
    let connectors = config.connectors.clone().unwrap_or_default();
    if !connectors.is_enabled() {
        return None;
    }

    let dirs = store_dirs(working_dir, connectors.store_dir.as_deref());
    let configured_ids: Vec<&str> = merged.iter().map(|(id, _)| id.as_str()).collect();
    let plan = codemason_connectors::scanned_bridge(&dirs, configured_ids);
    for refused in &plan.refused {
        // FR-033: a refused bridged id is dropped with a one-line cause, never
        // silently overwriting the server it collides with.
        tracing::warn!(
            connector = %refused.connector_id,
            "bridged connector server {}",
            refused.describe()
        );
    }

    // The resolved servers are queued for the caller's shared connect loop, so
    // the session is built over the no-op connect seam: letting the session
    // connect through it too would open every bridged server twice.
    let session = ConnectorSession::new(dirs, connectors, Vec::new());
    for server in &plan.servers {
        merged.push((server.server_id.clone(), server.config.clone()));
    }

    Some(session)
}

/// The OS stack the program body runs on, sized well above the Windows MSVC
/// linker default (1 MiB for the main thread): config parsing, tool
/// registration and the first TUI render all execute on this thread via
/// `block_on`, and the Linux ~8 MiB rlimit headroom was sufficient there
/// while the 1 MiB Windows reserve overflowed.
const MAIN_THREAD_STACK_BYTES: usize = 32 * 1024 * 1024;

/// Process entry point: run [`main_body`] on an explicitly sized OS thread.
///
/// The Windows MSVC linker gives the main thread a 1 MiB stack reserve while
/// Linux grows the main thread stack to the ~8 MiB rlimit, so codemason aborted
/// at startup on Windows with `thread '<main>' has overflowed its stack`.
/// Spawning the program body on its own thread with an explicit large stack
/// gives every platform the same headroom; a panic payload raised on that
/// thread is re-raised here with `resume_unwind` so the panic-hook output and
/// the 101 exit code are unchanged.
///
/// The process main thread stays free for the `--gui` window: eframe must own
/// it (macOS refuses any other thread), so the program thread hands a built
/// GUI session back here through the `codemason_gui` launcher and this thread
/// serves it. In every other mode no launch arrives and `serve` returns as
/// soon as the program thread finishes and drops its launcher.
fn main() -> Result<()> {
    let (gui_launcher, gui_host) = codemason_gui::main_thread_channel();
    let body = std::thread::Builder::new()
        .name("codemason-main".to_string())
        .stack_size(MAIN_THREAD_STACK_BYTES)
        .spawn(move || main_body(gui_launcher))
        .map_err(|e| anyhow::anyhow!("failed to spawn program body thread: {e}"))?;
    gui_host.serve();
    let result = body.join().unwrap_or_else(|payload| {
        std::panic::resume_unwind(payload);
    });
    program_end(result)
}

/// The end of `main`, which prints an error that it returns. [`window_end`] has already
/// told of a display that was lost without a save.
fn program_end(result: Result<()>) -> Result<()> {
    if !is_clean_exit(&result) {
        std::process::exit(1);
    }
    result
}

/// Whether the program has ended as it should, so that the next start has nothing to
/// report. An error is no crash; a display that was lost before the app could save is.
fn is_clean_exit(result: &Result<()>) -> bool {
    let error = result.as_ref().err().and_then(|e| e.downcast_ref());
    !matches!(
        error,
        Some(codemason_gui::GuiLaunchError::DisplayLost { saved: false, .. })
    )
}

/// Wrap the tokio entrypoint so the runtime is shut down with a bounded
/// grace period instead of the default unbounded drop.
///
/// By default, dropping the multi-thread runtime at end of main blocks until
/// every in-flight `spawn_blocking` task completes. A stray long-running
/// blocking task (e.g. an abandoned code-index reindex join) therefore kept
/// the process alive burning CPU after the TUI had already exited. Arming a
/// `shutdown_timeout` bounds that wait so the prompt returns promptly.
///
/// `gui_launcher` reaches the main thread's GUI host; it is dropped at the very end,
/// which lets the main thread stop serving. After the loss of the display that thread
/// waits for it before it ends the process, so that the crash marker is written.
fn main_body(gui_launcher: codemason_gui::GuiLauncher) -> Result<()> {
    let working_dir = crate::working_dir();
    let runtime = tokio::runtime::Runtime::new()
        .map_err(|e| anyhow::anyhow!("failed to create tokio runtime: {e}"))?;
    let result = runtime.block_on(async_main(gui_launcher.clone()));
    // A normal return (including an error propagated out of `async_main`)
    // clears the crash marker so the next start does not report a phantom
    // abort. Process-wide state only; failure to mark is not worth failing on.
    if is_clean_exit(&result) {
        let _ = crate::crash_dump::write_record(&data_dir(), &working_dir, "clean exit"); // INTENTIONAL: best-effort crash-marker cleanup on a normal exit
    }
    // Give leftover blocking tasks 2 seconds, then abandon (not abort) them
    // and return: outstanding blocking tasks finish in the background while
    // the process exits normally.
    runtime.shutdown_timeout(std::time::Duration::from_secs(2));
    // ANTIPAT A-04/I-05: a CLI handler's typed exit request becomes the single
    // process exit here, *after* the clean-exit marker and the bounded runtime
    // shutdown have run. Handlers no longer call `process::exit` directly.
    if let Err(e) = &result
        && let Some(exit) = e.downcast_ref::<cli::CliExit>()
    {
        std::process::exit(exit.code);
    }
    result
}

#[cfg(test)]
#[path = "../tests/inline/main_tests.rs"]
mod main_tests;
