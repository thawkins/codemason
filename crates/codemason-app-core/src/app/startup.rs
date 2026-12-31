//! Startup session selection and the frontend-neutral startup sequence.
//!
//! [`StartupSession`] says which session a launch focuses first.
//! [`App::run_startup`] performs the startup work a frontend runs once before
//! its first frame: it attaches the session storage and event bus to the
//! providers that need them, starts the provider health check, adopts the
//! startup MCP connection state, opens the first session (restore, new or
//! resume), starts the Auto-fix watcher, loads the input history, starts the
//! background services (code index, spec manager, scheduled job engine, price
//! refresh),
//! records the open-session list and freezes the startup timings. It also sweeps
//! stale pasted-image temp files once.
//!
//! Depends on `codemason-agent` (session manager, startup timings),
//! `codemason-llm` (router and OpenRouter providers) and `codemason-config`
//! (the input-history path), `codemason-codeindex` and `codemason-specs`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use codemason_agent::StartupTimings;
use codemason_agent::backend::hosted::janitor::SandboxJanitor;
use codemason_llm::providers::openrouter::OpenRouterProvider;
use codemason_llm::providers::router::RouterProvider;

/// Which session a launch focuses first (spec MULTISESSION FR-13).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartupSession {
    /// Reopen the sessions that were open at the last exit; start a fresh
    /// session when none can be reopened. The default for `codemason`.
    Restore,
    /// Always start a fresh session (`codemason --new`).
    New,
    /// Resume this stored session (`codemason session resume <id>`).
    Resume(String),
}

impl super::App {
    /// Attach the event bus to every provider and the session storage to the
    /// router and OpenRouter providers.
    ///
    /// The router resolves database-backed API keys (`codemason auth
    /// ollama_cloud <key>`) for the providers it routes to, and OpenRouter
    /// resolves the credential stored by `codemason auth openrouter <key>`;
    /// neither can do so until the storage is attached.
    pub fn attach_provider_storage(&self) {
        self.provider_registry
            .set_event_bus_all(Some(Arc::clone(&self.event_bus)));
        if let Some(router) = self
            .provider_registry
            .get_as_any("router")
            .and_then(|p| p.downcast_ref::<RouterProvider>())
        {
            router.set_storage(Arc::clone(&self.storage));
        }
        if let Some(openrouter) = self
            .provider_registry
            .get_as_any("openrouter")
            .and_then(|p| p.downcast_ref::<OpenRouterProvider>())
        {
            openrouter.set_storage(Arc::clone(&self.storage));
        }
        if let Some(account) = self
            .provider_registry
            .get_as_any("openai_account")
            .and_then(|p| {
                p.downcast_ref::<codemason_llm::providers::openai_account::OpenAiAccountProvider>()
            })
        {
            account.set_storage(Arc::clone(&self.storage));
            let base_url = match codemason_agent::Config::load_for(&self.cwd_path) {
                Ok(config) => config
                    .provider
                    .get("openai_account")
                    .and_then(|provider| provider.api.as_ref())
                    .and_then(|api| api.base_url.clone()),
                Err(error) => {
                    tracing::debug!(
                        error = %error,
                        "could not load config for openai_account model discovery base URL"
                    );
                    None
                }
            };
            account.set_base_url(base_url.as_deref());
        }
    }

    /// Focus the first session of a launch.
    ///
    /// - [`StartupSession::Resume`] loads the stored session; a load failure
    ///   is logged and leaves no session focused.
    /// - [`StartupSession::Restore`] reopens the saved open sessions
    ///   ([`Self::restore_open_sessions`]).
    /// - [`StartupSession::New`], or a restore that reopened nothing, creates
    ///   a fresh session in the process working directory, maps it to the
    ///   agent name for log display and prints its startup block.
    ///
    /// The resulting open-session list is saved so the next launch can
    /// restore it.
    ///
    /// # Arguments
    ///
    /// * `startup` - which session to focus.
    pub fn open_startup_session(&mut self, startup: &StartupSession) {
        self.open_first_session(startup);
        self.resume_startup_session(startup);
        self.persist_open_sessions();
    }

    /// Restore the saved open sessions, or create a fresh session, as
    /// `startup` asks; a resume is left to [`Self::resume_startup_session`].
    /// The Auto-fix watcher starts between the restore and the create, as in
    /// the terminal UI.
    fn open_first_session(&mut self, startup: &StartupSession) {
        let restored =
            matches!(startup, StartupSession::Restore) && self.restore_open_sessions() > 0;
        self.start_autofix_watcher();
        if matches!(startup, StartupSession::Resume(_)) || restored {
            return;
        }
        let dir = std::env::current_dir().unwrap_or_default();
        match self.session_processor.session_manager.create_session(dir) {
            Ok(session) => {
                self.session.session_id = Some(session.id);
                self.register_primary_session_mapping();
                // The session startup block (banner, id, config files) and
                // the instruction-file announcement.
                self.announce_session_startup();
            }
            Err(e) => {
                tracing::warn!(error = %e, "Failed to auto-create session at startup");
            }
        }
    }

    /// Load the stored session a [`StartupSession::Resume`] names; a failure
    /// is logged and leaves no session focused.
    fn resume_startup_session(&mut self, startup: &StartupSession) {
        if let StartupSession::Resume(id) = startup
            && let Err(e) = self.load_session(id)
        {
            tracing::error!(error = %e, session_id = %id, "Failed to resume session");
        }
    }

    /// Run the startup sequence once, before the frontend's first frame.
    ///
    /// Must be called inside a tokio runtime: the provider health check, the
    /// MCP adoption and the Auto-fix watcher spawn tasks on it. The session
    /// and history reads are blocking, so a frontend calls this from its
    /// runtime thread rather than its UI thread.
    ///
    /// # Arguments
    ///
    /// * `startup` - which session to focus first.
    /// * `config_paths` - config files loaded at launch, shown in a new
    ///   session's startup block.
    /// * `timings` - the launch phase timings recorded so far; the startup
    ///   stages are added and the total is frozen for `/startup`.
    pub async fn run_startup(
        &mut self,
        startup: &StartupSession,
        config_paths: Vec<PathBuf>,
        mut timings: StartupTimings,
    ) {
        // One-time, best-effort sweep of orphaned pasted-image temp files;
        // individual errors are logged. A paste a stored message still refers
        // to is kept: the message holds only its path, so deleting the file
        // would leave that session unable to show (or resend) the image.
        let _ = crate::clipboard::prune_unreferenced_clipboard_temp_files(
            // INTENTIONAL: best-effort cache prune
            &self.storage,
            crate::clipboard::CLIPBOARD_TEMP_MAX_AGE,
        );
        crate::clipboard::sweep_tool_images_in_background(&self.storage);
        if let Some(ref mut app_stages) = self.startup_timings {
            timings.merge_stages(app_stages);
        }
        self.attach_provider_storage();
        self.config_paths = config_paths;

        let t0 = Instant::now();
        self.check_provider_health();
        timings.record("Provider health check", t0.elapsed());

        // The MCP connect loop in `src/main.rs` may have published its
        // per-server events before anything subscribed; the shared client is
        // the authoritative state, so adopt it now (housekeeping re-runs this
        // until the client appears).
        let processor = Arc::clone(&self.session_processor);
        self.adopt_mcp_client_state(&processor).await;

        let t0 = Instant::now();
        self.open_first_session(startup);
        timings.record("Session create", t0.elapsed());

        let t0 = Instant::now();
        let history_path =
            codemason_config::user_dirs::global_history_path().unwrap_or_else(|| {
                PathBuf::from(".")
                    .join("codemason")
                    .join("input_history.txt")
            });
        self.set_history_file(history_path);
        if let Err(e) = self.load_history() {
            tracing::warn!("Failed to load input history: {}", e);
        }
        timings.record("Input history load", t0.elapsed());

        let t0 = Instant::now();
        self.adopt_mcp_client_state(&processor).await;
        timings.record("MCP server status", t0.elapsed());

        let t0 = Instant::now();
        self.start_background_services();
        timings.record(
            "Code index spawn, spec setup & store prefetch",
            t0.elapsed(),
        );

        let t0 = Instant::now();
        self.resume_startup_session(startup);
        // A resumed session is selected only now, after the services started.
        self.startup_session = self.session.session_id.clone();
        // Record the startup session set so the next launch can restore it.
        self.persist_open_sessions();
        // Backfill the context-window cache for models selected before the
        // cache existed.
        self.backfill_model_ctx_window();
        timings.record("Spec mgr & resume & backfill", t0.elapsed());

        // Ask the user for a default provider/model when none is configured
        // yet (first run); the answer is persisted by the dialog's completion.
        self.prompt_for_default_model();

        timings.finish(); // Freeze the wall-clock total so /startup stays stable.
        self.startup_timings = Some(timings);
        // A mistyped backend runs tools on the host, so say it where the user
        // looks; a `[warn]` line does not expire.
        self.status = self
            .session_processor
            .load_config_for(&self.cwd_path)
            .unknown_execution_backend_warning()
            .map_or_else(
                || crate::status_text::READY.to_string(),
                |warning| crate::status_text::startup_warning(&warning),
            );
    }

    /// Whether a default provider/model has been configured.
    ///
    /// This is the same pair of conditions a message send requires: a
    /// provider with usable credentials ([`Self::configured_provider`]) and a
    /// selected default model persisted as `selected_model`
    /// ([`crate::app::SessionView::selected_model`]).
    ///
    /// # Returns
    ///
    /// `true` when the app can send with the configured default, `false` when
    /// the provider or the model still has to be acquired from the user.
    #[must_use]
    pub fn has_default_provider_model(&self) -> bool {
        self.configured_provider.is_some() && self.session.selected_model.is_some()
    }

    /// Open the provider/model setup dialog when no default provider/model is
    /// configured, so the user's answer becomes the persisted default.
    ///
    /// With no provider configured (no credentials found at startup) the
    /// provider picker opens, as `/provider` does, so the user can choose a
    /// provider and enter its key (or pick a local one). When a provider with
    /// credentials is already available but no model is selected, this behaves
    /// as `/model` does and opens that provider's model picker. A dialog
    /// already open is left alone.
    pub fn prompt_for_default_model(&mut self) {
        if self.has_default_provider_model() || self.provider_setup.is_some() {
            return;
        }
        if self.configured_provider.is_some() {
            let _ = self.slash_model_picker();
            // INTENTIONAL: only the picker it opens matters; its flow has no caller here
        } else {
            self.provider_setup = Some(crate::app::ProviderSetupStep::SelectProvider {
                selected: 0,
                force_key_entry: true,
            });
        }
    }

    /// Refreshes the list prices from `source` once a day. Call it before
    /// [`Self::run_startup`], which starts the refresh.
    ///
    /// Without this call an app downloads no prices. Only `main` names the real
    /// source, so a test that starts the services, also by way of `run_gui`,
    /// cannot reach models.dev.
    pub fn refresh_prices_from(&mut self, source: codemason_agent::cost::RefreshSource) {
        self.price_source = Some(source);
    }

    /// Start the background services a launch runs for its lifetime, in
    /// the order the terminal UI started them:
    ///
    /// 1. the code index (when `code_index.enabled` in the config): opened
    ///    and watched on a blocking thread, its result delivered to the App by
    ///    [`Self::poll_code_index_startup`] from housekeeping;
    /// 2. the spec manager over `<cwd>/specs`, on the App and the processor;
    /// 3. the scheduled job engine (spec `openhands` FR-014), which runs the
    ///    jobs of the app and those of the config; also with the service off,
    ///    so that a config change applies at the next tick;
    /// 4. the daily refresh of the list prices, if [`Self::refresh_prices_from`]
    ///    named a source;
    /// 5. the marketplace index prefetch ([`Self::prefetch_store_indexes`]):
    ///    background fetches of the Codex and Claude plugin stores and, when
    ///    connectors are enabled, the connector catalogue into the in-memory
    ///    store cache, so the store browsers open without waiting.
    ///
    /// Must be called inside a tokio runtime.
    pub fn start_background_services(&mut self) {
        // The startup reports arrive later, when another session may be
        // selected.
        self.startup_session = self.session.session_id.clone();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let processor = Arc::clone(&self.session_processor);
        let cwd = std::env::current_dir().unwrap_or_default();
        // The startup index is the launch *project's* index: it is parked under
        // `launch_root()` when the user has focused another project by the time
        // it arrives, and `release_unused_projects` reason about the same root.
        // Building it from the raw `cwd` instead would root the index at a path
        // that is not that project root - on Windows `current_dir()` carries no
        // verbatim (`\\?\`) prefix while `canonicalize()` gives every project
        // root one - so the parked index would name a different project from
        // the one it is parked under. It is also what makes a launch from a
        // subdirectory index the whole project rather than the subdirectory.
        let index_root = super::project_services::launch_root();
        tokio::task::spawn_blocking(move || {
            let result = open_code_index(&processor, index_root);
            let _ = tx.send(result); // INTENTIONAL: the App may be gone at shutdown
        });
        self.code_index_startup_rx = Some(rx);

        let specs_root = cwd.join("specs");
        let _ = self // INTENTIONAL: OnceLock already set by an earlier launch path
            .session_processor
            .spec_manager
            .set(Arc::new(codemason_specs::SpecManager::new(&specs_root)));
        self.spec_manager = Some(Arc::new(codemason_specs::SpecManager::new(&specs_root)));

        // MCP server notifications are drained on the housekeeping tick
        // (piegap FR-003); the app is their one consumer.
        self.mcp_notification_rx = self.session_processor.take_mcp_notification_receiver();
        self.trigger_poller = Some(super::trigger_poller::start_trigger_poller(
            Arc::clone(&self.storage),
            Arc::clone(&self.session_processor),
        ));

        self.job_engine_handle = Some(self.job_engine.start());
        let processor = Arc::clone(&self.session_processor);
        self.sandbox_janitor = Some(SandboxJanitor::start(
            move || processor.load_config_in_force(),
            Arc::clone(&self.storage),
        ));

        self.price_refresh = self
            .price_source
            .clone()
            .zip(codemason_agent::cost::catalog_file())
            .map(|(source, file)| codemason_agent::cost::start(source, file));

        // Warm the marketplace index cache so the store browsers open instantly.
        self.prefetch_store_indexes();
    }

    /// Whether the background code-index startup result is still awaited.
    #[doc(hidden)]
    pub fn code_index_startup_pending(&self) -> bool {
        self.code_index_startup_rx.is_some()
    }

    /// Apply the background code-index startup result if it has arrived:
    /// install the index and its watcher, keep the fallback thread, report
    /// the outcome in the session that was selected at launch and record its
    /// duration in the startup timings. Called from housekeeping; does nothing
    /// once applied.
    pub fn poll_code_index_startup(&mut self) {
        let Some(rx) = self.code_index_startup_rx.as_mut() else {
            return;
        };
        match rx.try_recv() {
            Ok(result) => {
                self.code_index_startup_rx = None;
                self.apply_code_index_startup(result);
            }
            Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {}
            Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                self.code_index_startup_rx = None;
            }
        }
    }

    /// Wait for the background code-index startup result and apply it.
    #[doc(hidden)]
    pub async fn await_code_index_startup(&mut self) {
        let Some(mut rx) = self.code_index_startup_rx.take() else {
            return;
        };
        if let Some(result) = rx.recv().await {
            self.apply_code_index_startup(result);
        }
    }

    /// Wire a code-index startup result into the App.
    ///
    /// The startup thread opens the *launch* project's index. If the user has
    /// already focused a session in another project by the time the result
    /// arrives (a worktree session, typically), the live fields hold that
    /// project's index and watcher: installing the launch index over them would
    /// drop the focused project's watcher and leave `/codeindex` acting on the
    /// launch checkout. The launch project's services are parked - and
    /// registered, so its own sessions still resolve them - instead.
    fn apply_code_index_startup(&mut self, result: CodeIndexStartupResult) {
        let CodeIndexStartupResult {
            index,
            watch_session,
            fallback_thread,
            message,
            elapsed,
        } = result;
        let launch = super::project_services::launch_root();
        if super::project_services::root_of(&self.cwd_path) == launch {
            if let Some(index) = index {
                self.set_code_index(Some(index));
            }
            self.code_index_watch_session = watch_session;
        } else if let Some(index) = index {
            self.session_processor
                .register_project_code_index(launch.clone(), Arc::clone(&index));
            let parked = super::project_services::ProjectServices {
                code_index: Some(index),
                watch_session,
                code_index_enabled: true,
            };
            if let Some(previous) = self.project_services.insert(launch, parked) {
                previous.stop();
            }
        }
        self.code_index_fallback_thread = fallback_thread;
        if !message.is_empty() {
            self.report_startup(&message);
        }
        if let Some(ref mut timings) = self.startup_timings {
            timings.record("Code index (background)", elapsed);
        }
    }
}

/// Result of the background code-index startup, delivered to the App over a
/// channel so the `&mut App` updates happen on the frontend's thread.
pub(super) struct CodeIndexStartupResult {
    /// The opened code index, if any.
    index: Option<Arc<codemason_codeindex::CodeIndex>>,
    /// The watch session, if the watcher started.
    watch_session: Option<codemason_codeindex::WatchSession>,
    /// Fallback one-shot reindex thread, when the watcher failed to start.
    fallback_thread: Option<std::thread::JoinHandle<()>>,
    /// Text to append to the transcript.
    message: String,
    /// Wall-clock duration of the background startup.
    elapsed: std::time::Duration,
}

impl std::fmt::Debug for CodeIndexStartupResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CodeIndexStartupResult")
            .field("has_index", &self.index.is_some())
            .field("watching", &self.watch_session.is_some())
            .field("fallback_reindex", &self.fallback_thread.is_some())
            .field("message", &self.message)
            .field("elapsed", &self.elapsed)
            .finish_non_exhaustive()
    }
}

/// Open and watch the code index for `cwd` when the config enables it
/// (blocking; runs on a blocking thread).
fn open_code_index(
    processor: &codemason_agent::session::processor::SessionProcessor,
    cwd: PathBuf,
) -> CodeIndexStartupResult {
    let start = Instant::now();
    let done = |index, watch_session, fallback_thread, message: &str| CodeIndexStartupResult {
        index,
        watch_session,
        fallback_thread,
        message: message.to_string(),
        elapsed: start.elapsed(),
    };
    let config = match codemason_agent::Config::load() {
        Ok(config) => config,
        Err(e) => {
            tracing::warn!(error = %e, "Failed to load config for code index check");
            return done(None, None, None, "");
        }
    };
    if !config.code_index.enabled {
        tracing::debug!("Code index is disabled in config");
        return done(None, None, None, "\n[ok] Code index: disabled\n");
    }
    let index_config = super::project_services::code_index_config(&cwd);
    let index = match codemason_codeindex::CodeIndex::open(&index_config) {
        Ok(index) => Arc::new(index),
        Err(e) => {
            tracing::warn!(error = %e, "Failed to initialize code index");
            return done(None, None, None, "\n[err] Code index: failed to open\n");
        }
    };
    // start_watching() runs an initial full reindex in the background and
    // then watches the tree for changes.
    let (watch_session, fallback_thread) = match codemason_codeindex::start_watching(
        Arc::clone(&index),
        codemason_codeindex::worker::WorkerConfig::default(),
    ) {
        Ok(session) => {
            tracing::info!("Code index watcher started");
            (Some(session), None)
        }
        Err(e) => {
            tracing::warn!(error = %e, "Failed to start code index watcher, falling back to one-shot reindex");
            let bg = Arc::clone(&index);
            let handle = std::thread::spawn(move || {
                if let Err(e) = bg.full_reindex() {
                    tracing::warn!(error = %e, "Background code index reindex failed");
                }
            });
            (None, Some(handle))
        }
    };
    let _ = processor.code_index.set(Arc::clone(&index)); // INTENTIONAL: OnceLock set race is benign
    tracing::info!("Code index initialized at {:?}", index_config.index_dir);
    done(
        Some(index),
        watch_session,
        fallback_thread,
        "\n[ok] Code index: enabled\n",
    )
}
