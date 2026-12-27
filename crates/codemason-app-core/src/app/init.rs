//! `App::new` and provider-setup helpers for the TUI and GUI.
use std::collections::{HashMap, HashSet, VecDeque};
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::Instant;

use lru::LruCache;

use codemason_agent::{
    StartupTimings,
    agent::AgentInfo,
    event::EventBus,
    provider::ProviderRegistry,
    scheduled::{ConfigSource, JobEngine},
    session::processor::SessionProcessor,
    storage::Storage,
};

// State types from app/state.rs
use crate::app::research_job::ResearchUpdates;
use crate::app::state::{App, LogLevel};

// Theme status types
use crate::status::StatusHistory;

impl App {
    /// Collapse `$HOME` at the front of `path` to `~` for display.
    ///
    /// The inverse of [`expand_home_path`]; used wherever a real path is
    /// rendered to the user. Paths are never collapsed for filesystem use.
    pub(crate) fn collapse_home_path(path: &std::path::Path) -> String {
        if let Some(home) = std::env::var_os("HOME")
            && let Ok(rest) = path.strip_prefix(std::path::Path::new(&home))
        {
            // Component-wise: with `HOME=/home/tim`, `/home/timothy/app` is
            // not under it and must not become `~othy/app`.
            return if rest.as_os_str().is_empty() {
                "~".to_string()
            } else {
                format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display())
            };
        }
        path.display().to_string()
    }

    /// Builds the theme catalog and the startup selection.
    ///
    /// Built-in themes come first, then the user's
    /// `~/.config/codemason/themes/*.json`, then the project's
    /// `.codemason/themes/*.json`; a later theme of the same name wins. The
    /// selection is the launch configuration's `theme`, or `system`.
    ///
    /// Returns the catalog, the selection and one warning per skipped theme
    /// file, contrast failure or unknown startup theme.
    pub(crate) fn load_themes(
        cwd_path: &std::path::Path,
    ) -> (
        crate::theme_tokens::ThemeCatalog,
        crate::theme_tokens::ThemeSelection,
        Vec<String>,
    ) {
        let mut themes = crate::theme_tokens::ThemeCatalog::builtin();
        let mut warnings = Vec::new();
        if let Some(dir) = crate::theme_tokens::user_themes_dir() {
            warnings.extend(themes.load_dir(&dir));
        }
        warnings.extend(themes.load_dir(&cwd_path.join(".codemason").join("themes")));
        let theme = match crate::theme_tokens::startup() {
            None => crate::theme_tokens::ThemeSelection::System,
            Some(name) => themes.parse(name).unwrap_or_else(|| {
                warnings.push(format!(
                    "config `theme`: unknown theme `{name}`, using system"
                ));
                crate::theme_tokens::ThemeSelection::System
            }),
        };
        (themes, theme, warnings)
    }

    /// Expand a leading `~` to `$HOME` and return the real filesystem path.
    ///
    /// Defensive guard for display-derived strings (restored sessions,
    /// persisted settings): a literal `~/...` value joined onto the process
    /// cwd would create a bogus `~/` directory tree on disk.
    pub(crate) fn expand_home_path(path: &std::path::Path) -> std::path::PathBuf {
        let s = path.display().to_string();
        if let Some(rest) = s.strip_prefix("~") {
            if rest.starts_with('/') || rest.is_empty() {
                if let Some(home) = std::env::var_os("HOME") {
                    if !home.is_empty() {
                        return std::path::PathBuf::from(home).join(rest.trim_start_matches('/'));
                    }
                }
            }
        }
        path.to_path_buf()
    }
    /// Construct a new `App` instance wired to the supplied event bus,
    /// storage, provider registry, and session processor.
    ///
    /// Resolves the current working directory (collapsing `$HOME` to `~`),
    /// seeds the initial agent info, and prepares default UI state.
    pub fn new(
        event_bus: Arc<EventBus>,
        storage: Arc<Storage>,
        provider_registry: Arc<ProviderRegistry>,
        session_processor: Arc<SessionProcessor>,
        mut agent_info: AgentInfo,
        show_log: bool,
        db_path: std::path::PathBuf,
    ) -> Self {
        let mut sub = StartupTimings::new();

        let cwd_path = std::env::current_dir().unwrap_or_default();
        let cwd = Self::collapse_home_path(&cwd_path);
        let launch_root = codemason_storage::project_root(&cwd_path.display().to_string());

        // `Live`, so that a config change applies at the next tick.
        let processor = Arc::clone(&session_processor);
        let job_engine = JobEngine::new(processor, ConfigSource::Live, cwd_path.clone());
        // Before the engine is started: without it a due update would fail.
        let updates = ResearchUpdates::new(Arc::clone(&session_processor));
        job_engine.register(Arc::new(updates));

        let t0 = Instant::now();
        let git_branch = Self::detect_git_branch(&cwd_path);
        sub.record("App: git branch detect", t0.elapsed());

        let configured_provider = Self::detect_startup_provider(&storage, &mut sub);
        Self::resolve_initial_agent_model(&mut agent_info, &provider_registry, &mut sub);

        let agent_name = agent_info.name.clone();

        let log_window_path = Self::new_log_window_path();

        let AgentRoster {
            cycleable_agents,
            current_agent_index,
            custom_defs,
            all_diagnostics,
            agent_diag_logs,
        } = Self::load_agent_roster(&cwd_path, &agent_info.name, &mut sub);

        let app_config = Self::load_startup_config(&mut sub);
        let model_settings = Self::load_model_settings(&storage, &mut sub);
        let t0 = Instant::now();
        let sidebar = crate::sessions_sidebar_state::SidebarState::load(&storage);
        let session_map = crate::session_map::SessionMapState::new(&storage);
        let (themes, theme, theme_warnings) = Self::load_themes(&cwd_path);
        let mut app = Self {
            session: Self::initial_session_view(
                agent_name,
                agent_info,
                current_agent_index,
                &cwd_path,
                model_settings,
                &app_config,
            ),
            background: crate::app::SessionRegistry::default(),
            sidebar,
            session_map,
            request_counts: Arc::new(
                codemason_agent::project::requests::PullRequestCounts::new(
                    Arc::clone(&storage),
                    Arc::clone(&event_bus),
                )
                .with_github_hosts(app_config.vcs.github.hosts.clone()),
            ),
            pending_project_sessions: Arc::new(std::sync::Mutex::new(Vec::new())),
            wrap_it_check: Arc::new(std::sync::Mutex::new(None)),
            merge_it_check: Arc::new(std::sync::Mutex::new(None)),
            check_it_check: Arc::new(std::sync::Mutex::new(None)),
            merge_it_confirm: None,
            last_request_sweep: None,
            autofix_wake: None,
            autofix_polling: None,
            autofix_status: std::collections::HashMap::new(),
            autofix_reviewer_wired: false,
            pr_reviewer: std::sync::OnceLock::new(),
            worktree_root: None,
            project_services: std::collections::HashMap::new(),
            bench_origin_session: None,
            newproj_origin_session: None,
            govcreate_origin_session: None,
            code_index_origin_session: None,
            startup_session: None,
            github_login: None,
            is_running: true,
            event_bus,
            storage,
            status: crate::status_text::READY.to_string(),
            status_set_at: None,
            research_alert: None,
            research_ask: Default::default(),
            research_extract: Default::default(),
            research_documents: Default::default(),
            research_opening: Default::default(),
            research_plan: None,
            research_plans_waiting: Default::default(),
            research_plan_gates: Default::default(),
            research_reviews: Vec::new(),
            research_review_desk: Default::default(),
            status_snapshot: String::new(),
            in_background_swap: false,
            main_requests: Vec::new(),
            main_outcome: None,
            session_windows: Box::new(super::session_windows::SessionWindows::new(
                cwd_path.clone(),
            )),
            quota_percent: None,
            model_loading_state: None,
            model_download_state: None,
            cwd,
            plugin_commands: crate::app::state::plugin_commands_for_surface(&cwd_path),
            running_plugin_commands: Vec::new(),
            user_commands: crate::app::state::user_commands_for_surface(&cwd_path),
            cwd_path: cwd_path.clone(),
            launch_root,
            git_branch,
            provider_setup: None,
            openai_account_device_flow: None,
            openai_account_device_flow_id: None,
            review_model_pick: false,
            review_model_pick_result: None,
            configured_provider,
            provider_registry,
            session_processor,
            cycleable_agents,
            slash_menu: None,
            cached_skill_registry: None,
            file_menu: None,
            file_listing: None,
            file_menu_show_hidden: false,
            project_files_cache: None,
            project_files_cache_cwd: None,
            project_files_cache_count: 0,
            input_history: Vec::new(),
            input_queue_capacity: app_config.effective_input_queue_capacity(),
            queue_menu_open: false,
            queue_menu_selected: 0,
            queue_show_open: false,
            queue_show_selected: 0,
            queue_clear_confirm_open: false,
            queue_clear_confirm_selected: crate::app::QUEUE_CLEAR_CONFIRM_NO,
            notice_open: false,
            notice_title: String::new(),
            notice_message: String::new(),
            notice_detail: None,
            memory_clear_confirm_open: false,
            memory_clear_confirm_selected: crate::app::MEMORY_CLEAR_CONFIRM_NO,
            db_prune_confirm_open: false,
            db_prune_confirm_selected: crate::app::DB_PRUNE_CONFIRM_NO,
            db_prune_confirm_days: None,
            compact_prune_confirm_open: false,
            compact_prune_confirm_selected: crate::app::COMPACT_PRUNE_CONFIRM_NO,
            db_retention_days: app_config.storage.retention.message_days,
            plugin_store: None,
            plugin_store_view: None,
            plugin_store_install_result: Arc::new(std::sync::Mutex::new(Vec::new())),
            plugin_store_probe_result: Arc::new(std::sync::Mutex::new(Vec::new())),
            plugin_store_fetcher: codemason_plugins::default_fetcher(),
            store_cache: crate::app::SharedStoreCache::default(),
            store_manifest_source: std::sync::Arc::new(
                codemason_plugins::NetworkManifestSource::new(),
            ),
            connector_store: None,
            connector_store_view: None,
            connector_catalogue_install_result: Arc::new(std::sync::Mutex::new(Vec::new())),
            catalogue_manifest_source: std::sync::Arc::new(
                codemason_connectors::catalogue_enrich::NetworkManifestSource::new(),
            ),
            backend_panel: None,
            sandbox_panel: None,
            sandbox_jobs: Box::default(),
            show_log,
            show_tasks_panel: false,
            show_memory: false,
            show_context_panel: false,
            show_autofix_panel: false,
            panels_in_windows: Default::default(),
            autofix_panel: crate::autofix_panel::AutofixPanelView::default(),
            autofix_panel_read: std::sync::Arc::new(std::sync::Mutex::new(None)),
            autofix_panel_read_at: None,
            workflow_pane: Box::default(),
            workflow_editor: Box::default(),
            workflow_side: Default::default(),
            workflow_windows: Default::default(),
            quitting: Default::default(),
            workflow_approvals: Default::default(),
            transcript_request: None,
            log_entries: Vec::new(),
            log_line_cache: Vec::new(),
            log_seq: 0,
            log_spooled: 0,
            log_window_path,
            log_scroll_offset: 0,
            tasks_scroll_offset: 0,
            memory_scroll_offset: 0,
            context_scroll_offset: 0,
            autofix_scroll_offset: 0,
            autofix_scroll_max: None,
            scrollbar_drag: None,
            text_selection: None,
            memory_cache_entries: Vec::new(),
            memory_cache_tags: std::collections::HashMap::new(),
            memory_cache_count: 0,
            memory_cache_dirty: true,
            memory_cursor: 0,
            memory_row_count: 0,
            memory_view: None,
            pending_memory_delete: None,
            context_content_lines: Vec::new(),
            mcp_servers: crate::app::slash::mcp_display_servers(
                &[],
                &app_config.mcp,
                &cwd_path,
                &std::collections::HashMap::new(),
            ),
            mcp_status_map: std::collections::HashMap::new(),
            mcp_client_adopted: false,
            mcp_startup_reported: false,
            mcp_enabled_map: codemason_agent::mcp::McpEnableLedger::load().to_map(),
            mcp_discover: None,
            plugins_list: None,
            loop_setup: None,
            loop_setup_draft: None,
            tool_step_map: HashMap::new(),
            pending_tool_args: HashMap::new(),
            last_step_per_session: HashMap::new(),
            substep_counter_per_session: HashMap::new(),
            active_tasks: Vec::new(),
            subagent_parents: HashMap::new(),
            workflow_runs: HashMap::new(),
            workflow_steps: HashMap::new(),
            finished_subagent_views: Vec::new(),
            leader_resumes: HashSet::new(),
            leader_resume_outcomes: Default::default(),
            agents_history: VecDeque::new(),
            agents_history_cap: app_config.effective_agents_completed_history(),
            pending_agent_deletes: Vec::new(),
            row_action_errors: Default::default(),
            tui_event_lag: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            seen_event_lag: 0,
            active_tasks_reconcile_result: Arc::new(std::sync::Mutex::new(None)),
            active_tasks_reconcile_last: std::time::Instant::now(),
            active_tasks_reconcile_inflight: false,
            bg_tasks: Vec::new(),
            show_shortcuts: false,
            external_editor_open: false,
            esc_stops_turn: true,
            external_editor_owner: None,
            shortcuts_panel_enabled: true,
            quit_armed: false,
            quit_confirm_open: false,
            quit_confirm_selected: crate::app::QUIT_CONFIRM_CANCEL,
            quit_confirm_openings: 0,
            quit_questions: 0,
            permission_clock: None,
            context_menu: None,
            context_menu_message: None,
            history_file_path: None,
            history_picker: None,
            theme_picker: None,
            theme_editor: None,
            palette: None,
            frontend_actions: std::collections::VecDeque::new(),
            config_save_picker: None,
            custom_agent_defs: custom_defs,
            custom_agent_diagnostics: all_diagnostics,
            show_teams: false,
            subagent_launches: Vec::new(),
            subagent_launch_results: Arc::new(std::sync::Mutex::new(Vec::new())),
            startup_notices: Arc::new(std::sync::Mutex::new(Vec::new())),
            subagent_launch_cap: app_config.effective_agents_max_launching(),
            next_subagent_launch_id: 1,
            bench_result: Arc::new(std::sync::Mutex::new(None)),
            output_view: None,
            research_view: None,
            research_list_rows: None,
            research_list_scan: Arc::new(std::sync::Mutex::new(None)),
            research_list_live: Default::default(),
            research_list_claimed: Vec::new(),
            active_bench_task_id: None,
            active_bench_summary: None,
            active_bench_started_at: None,
            active_bench_cancel: None,
            active_bench_progress: None,
            bench_last_summary: None,
            bench_last_workbooks: Vec::new(),
            bench_last_finished_at: None,
            bench_mock_outputs: None,
            newproj_progress: Arc::new(std::sync::Mutex::new(Vec::new())),
            newproj_progress_text: None,
            newproj_progress_slug: None,
            newproj_result: Arc::new(std::sync::Mutex::new(None)),
            newproj_running: false,
            govcreate_progress: Arc::new(std::sync::Mutex::new(Vec::new())),
            govcreate_progress_text: None,
            govcreate_progress_slug: None,
            govcreate_result: Arc::new(std::sync::Mutex::new(None)),
            govcreate_running: false,
            govcreate_cancel: Arc::new(std::sync::Mutex::new(None)),
            websearch_test_result: Arc::new(std::sync::Mutex::new(Vec::new())),
            db_path,
            history_dirty: false,
            suppress_next_history_entry: false,
            history_sync: Arc::default(),
            history_save_deadline: None,
            md_render_cache: LruCache::new(NonZeroUsize::new(256).expect("256 > 0")),
            md_worker: crate::app::MdWorker::new(),
            jobs_last_poll: std::time::Instant::now(),
            housekeeping_runs: 0,
            sid_to_display_name: HashMap::new(),
            webapi_server: None,
            webapi_addr: codemason_server::DEFAULT_LISTEN_ADDR.to_string(),
            webapi_token: None,
            theme,
            transcript_prefs: crate::transcript_prefs::startup(),
            diff_pane: crate::diff_view::DiffPaneState::default(),
            themes,
            mouse_enabled: true,
            status_history: StatusHistory::new(),
            code_index: None,
            code_index_enabled: app_config.code_index.enabled,
            code_index_stats_last_refresh: std::time::Instant::now(),
            code_index_busy: false,
            code_index_graph_busy: false,
            code_index_graph_spawned: false,
            code_index_reindex_spawned: false,
            research_manager: None,
            code_index_bg_result: Arc::new(std::sync::Mutex::new(None)),
            code_index_watch_session: None,
            code_index_startup_rx: None,
            code_index_fallback_thread: None,
            mcp_notification_rx: None,
            mcp_notification_runs: std::collections::HashMap::new(),
            mcp_notification_runtime: codemason_agent::trigger::TriggerRuntime::new(
                codemason_agent::trigger::TriggerRuntimeConfig::default(),
            ),
            trigger_poller: None,
            job_engine,
            job_engine_handle: None,
            sandbox_janitor: None,
            spec_manager: None,
            startup_timings: Some(sub),
            config_paths: app_config.config_paths.clone(),
            router_enabled: false,
            router_draft_config: None,
            router_draft_providers: Vec::new(),
            router_draft_selected_ids: Vec::new(),
            pending_router_save: None,
            row_action_confirm: None,
            research_progress: Vec::new(),
            research_live_runs: std::sync::Arc::default(),
            research_cancels: std::sync::Arc::default(),
            research_runs_launched: std::sync::atomic::AtomicU64::new(0),
        }; // end Self { ... }
        app.log_startup_warnings(theme_warnings, t0, agent_diag_logs);
        app.run_post_init();

        app
    }

    /// Detect the configured provider and drop stale discovered models.
    ///
    /// # Arguments
    /// * `storage` - the application storage.
    /// * `sub` - startup timings; records `App: provider detect`.
    ///
    /// # Returns
    /// The provider detected from storage, if any.
    fn detect_startup_provider(
        storage: &Storage,
        sub: &mut StartupTimings,
    ) -> Option<crate::app::state::ConfiguredProvider> {
        let t0 = Instant::now();
        let configured_provider = Self::detect_provider(storage);
        // Best-effort startup cleanup; failure leaves stale rows only.
        if let Err(e) = storage.delete_discovered_models("huggingface") {
            tracing::warn!(error = %e, "stale huggingface model cleanup failed");
        }
        sub.record("App: provider detect", t0.elapsed());
        configured_provider
    }

    /// Give the initial agent a default model when it has none.
    ///
    /// # Arguments
    /// * `agent_info` - the initial agent; its `model` is set when resolved.
    /// * `provider_registry` - registry used to resolve the default model.
    /// * `sub` - startup timings; records `App: model resolution`.
    fn resolve_initial_agent_model(
        agent_info: &mut AgentInfo,
        provider_registry: &ProviderRegistry,
        sub: &mut StartupTimings,
    ) {
        // Ensure the initial agent_info has a model if none was provided.
        let t0 = Instant::now();
        if agent_info.model.is_none() {
            if let Some(model_ref) =
                codemason_agent::agent::resolve_default_model(agent_info, provider_registry)
            {
                tracing::info!(
                    agent = %agent_info.name,
                    provider = %model_ref.provider_id,
                    model = %model_ref.model_id,
                    "Auto-assigned default model to initial agent in TUI"
                );
                agent_info.model = Some(model_ref);
            }
        }
        sub.record("App: model resolution", t0.elapsed());
    }

    /// Create the log-window directory and name this run's log-window file.
    ///
    /// # Returns
    /// The timestamped log-window file path.
    fn new_log_window_path() -> Option<std::path::PathBuf> {
        let log_dir = crate::app::helpers::log_root().join("logwindow");
        // Best-effort directory creation; failure only disables the
        // per-session log window file.
        if let Err(e) = std::fs::create_dir_all(&log_dir) {
            tracing::debug!(error = %e, "log window directory creation failed");
        }
        let ts = chrono::Utc::now().format("%Y%m%d-%H%M%S");
        Some(log_dir.join(format!("logwindow-{ts}.log")))
    }

    /// Load the built-in and custom agents and build the cycle order.
    ///
    /// # Arguments
    /// * `cwd_path` - project directory searched for custom agents.
    /// * `initial_agent` - name of the initial agent, used for the start index.
    /// * `sub` - startup timings; records the built-in and custom agent loads.
    ///
    /// # Returns
    /// The agent roster: cycleable agents, the start index, the custom agent
    /// definitions, their diagnostics and the pre-formatted warning log lines.
    fn load_agent_roster(
        cwd_path: &std::path::Path,
        initial_agent: &str,
        sub: &mut StartupTimings,
    ) -> AgentRoster {
        let t0 = Instant::now();
        let builtin_agents = codemason_agent::agent::create_builtin_agents();
        sub.record("App: builtin agents", t0.elapsed());

        let t0 = Instant::now();
        let builtin_names: std::collections::HashSet<String> =
            builtin_agents.iter().map(|a| a.name.clone()).collect();

        let (custom_defs, mut all_diagnostics) =
            codemason_agent::agent::custom::load_custom_agents(cwd_path);
        sub.record("App: custom agent loading", t0.elapsed());

        let cycleable_agents: Vec<AgentInfo> = builtin_agents
            .into_iter()
            .filter(|a| !a.hidden)
            .chain(
                custom_defs
                    .iter()
                    .filter(|d| !d.agent_info.hidden)
                    .map(|d| {
                        let mut info = d.agent_info.as_ref().clone();
                        if builtin_names.contains(&info.name) {
                            let new_name = format!("custom:{}", info.name);
                            all_diagnostics.push(format!(
                          "custom agent '{}' collides with a built-in agent name - loaded as '{}'",
                          info.name, new_name
                      ));
                            info.name = new_name;
                        }
                        info
                    }),
            )
            .collect();
        let current_agent_index = cycleable_agents
            .iter()
            .position(|a| a.name == initial_agent)
            .unwrap_or(0);

        // Pre-format the custom-agent warning log entries so
        // `all_diagnostics` can be moved (not cloned) into the struct below.
        let agent_diag_logs: Vec<String> = all_diagnostics
            .iter()
            .map(|diag| format!("[custom agents] {}", diag))
            .collect();

        AgentRoster {
            cycleable_agents,
            current_agent_index,
            custom_defs,
            all_diagnostics,
            agent_diag_logs,
        }
    }

    /// Load the configuration and report retired hook-matcher spellings.
    ///
    /// # Arguments
    /// * `sub` - startup timings; records `App: config reload`.
    ///
    /// # Returns
    /// The loaded configuration, or the defaults when loading fails.
    fn load_startup_config(sub: &mut StartupTimings) -> codemason_agent::Config {
        // Load persisted model selection
        let t0 = Instant::now();
        let app_config = match codemason_agent::Config::load() {
            Ok(cfg) => cfg,
            Err(e) => {
                tracing::warn!(error = %e, "config load failed, using defaults");
                Default::default()
            }
        };
        // FR-028: report a hook whose `matcher` names only a retired tool
        // spelling. The interactive surface's load is here - immediately after
        // the configuration is read and before any turn runs - so the warning
        // is in the log window before the first prompt, which is what TC-023
        // step 4 asks for. The matcher is not rewritten: the file belongs to
        // its author, and a load-time rewrite would leave the on-disk text
        // disagreeing with the running session.
        let _reported_stale_matchers =
            codemason_agent::hooks::report_retired_matcher_spellings_once(
                &codemason_agent::hooks::parse_hook_configs(&app_config.hooks),
            );
        sub.record("App: config reload", t0.elapsed());
        app_config
    }

    /// Read the persisted model selection settings.
    ///
    /// # Arguments
    /// * `storage` - the application storage.
    /// * `sub` - startup timings; records `App: settings load`.
    ///
    /// # Returns
    /// The selected model, its context window and the thinking level.
    fn load_model_settings(storage: &Storage, sub: &mut StartupTimings) -> ModelSettings {
        let t0 = Instant::now();
        let selected_model = storage.get_setting("selected_model").ok().flatten();
        let selected_model_ctx_window = storage
            .get_setting("selected_model_ctx_window")
            .ok()
            .flatten()
            .and_then(|s| s.parse::<usize>().ok());
        let selected_thinking_level = Self::load_persisted_thinking_level(storage);
        sub.record("App: settings load", t0.elapsed());
        ModelSettings {
            model: selected_model,
            ctx_window: selected_model_ctx_window,
            thinking_level: selected_thinking_level,
        }
    }

    /// Build the focused session's view for a new `App`.
    ///
    /// # Arguments
    /// * `agent_name` - the initial agent's name.
    /// * `agent_info` - the initial agent.
    /// * `current_agent_index` - the agent's index in the cycle order.
    /// * `cwd_path` - the session directory.
    /// * `settings` - the persisted model selection.
    /// * `app_config` - configuration supplying the execution backend.
    ///
    /// # Returns
    /// The initial [`crate::app::SessionView`].
    fn initial_session_view(
        agent_name: String,
        agent_info: AgentInfo,
        current_agent_index: usize,
        cwd_path: &std::path::Path,
        settings: ModelSettings,
        app_config: &codemason_agent::Config,
    ) -> crate::app::SessionView {
        let mut session = crate::app::SessionView::new(agent_name, agent_info, current_agent_index);
        session.directory = cwd_path.to_path_buf();
        session.selected_model = settings.model;
        session.selected_model_ctx_window = settings.ctx_window;
        session.selected_thinking_level = settings.thinking_level;
        session.active_backend = app_config
            .effective_execution_backend()
            .as_str()
            .to_string();
        session
    }

    /// Log the startup theme and custom-agent warnings and record the struct
    /// initialisation time between them.
    ///
    /// # Arguments
    /// * `theme_warnings` - warnings from loading the theme catalog.
    /// * `t0` - when struct initialisation started.
    /// * `agent_diag_logs` - pre-formatted custom-agent warnings.
    fn log_startup_warnings(
        &mut self,
        theme_warnings: Vec<String>,
        t0: Instant,
        agent_diag_logs: Vec<String>,
    ) {
        for warning in theme_warnings {
            self.push_log(crate::app::LogLevel::Warn, warning, None);
        }
        if let Some(ref mut st) = self.startup_timings {
            st.record("App: struct init", t0.elapsed());
        }
        // Log any warnings from custom agent loading into the log panel
        for msg in agent_diag_logs {
            self.push_log_no_agent(LogLevel::Warn, msg);
        }
    }

    /// Run the post-construction initialisation: bash and directory lists,
    /// the GitLab credential migration and the Model Router restore.
    fn run_post_init(&mut self) {
        let t0 = Instant::now();
        // Initialise the bash allowlist/denylist from config
        codemason_agent::bash_lists::load_from_config();

        // Initialise the directory allowlist/denylist from config
        codemason_agent::dir_lists::load_from_config();

        // Migrate legacy file-based GitLab credentials into the database
        codemason_agent::gitlab::auth::migrate_legacy_files(self.storage.as_ref());

        // Restore the Model Router as the active provider if it was the
        // persisted current model when the previous session exited.
        self.restore_router_state();

        if let Some(ref mut st) = self.startup_timings {
            st.record(
                "App: post-init (bash/dir lists, gitlab, router)",
                t0.elapsed(),
            );
        }
    }
}

/// The agents a new `App` starts with, built by [`App::load_agent_roster`].
struct AgentRoster {
    /// Built-in and custom agents in cycle order.
    cycleable_agents: Vec<AgentInfo>,
    /// Index of the initial agent in `cycleable_agents` (0 when absent).
    current_agent_index: usize,
    /// The custom agent definitions that were loaded.
    custom_defs: Vec<codemason_agent::agent::custom::CustomAgentDef>,
    /// Diagnostics from custom agent loading, including name collisions.
    all_diagnostics: Vec<String>,
    /// `all_diagnostics` pre-formatted as log lines.
    agent_diag_logs: Vec<String>,
}

/// The persisted model selection read at startup.
struct ModelSettings {
    /// The `selected_model` setting.
    model: Option<String>,
    /// The `selected_model_ctx_window` setting, parsed.
    ctx_window: Option<usize>,
    /// The persisted thinking level.
    thinking_level: Option<codemason_types::ThinkingLevel>,
}
