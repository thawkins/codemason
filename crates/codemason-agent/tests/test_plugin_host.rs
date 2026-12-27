//! Plugin JavaScript in chat sessions, one host per project (spec `plugins`
//! FR-005, FR-008, FR-011, FR-012, FR-015).
//!
//! Every test gets its own project roots and its own user-global config folder
//! under `target/temp`, so no real plugin or ledger is read or written.

#![allow(unsafe_code, clippy::await_holding_lock)]

#[path = "support/processor_fixture.rs"]
mod processor_fixture;
#[path = "support/scripted_llm.rs"]
mod scripted_llm;
#[path = "support/tool_context.rs"]
mod tool_context;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use codemason_agent::agent::{AgentInfo, ModelRef};
use codemason_agent::event::{Event, EventBus};
use codemason_agent::permission::PermissionChecker;
use codemason_agent::plugin_host::PluginHosts;
use codemason_agent::provider::ProviderRegistry;
use codemason_agent::session::SessionManager;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::tool::{ToolContext, create_default_registry};
use codemason_config::{Config, LazyLoadMode, PluginsConfig};
use codemason_plugins::StoreLedger;
use scripted_llm::{ScriptedProvider, ScriptedReply};

const GREET: &str = r#"
let calls = 0;
codemason.message.info("greeter ready");
codemason.register_tool({ name: "greet", description: "Greet", parameters: { type: "object" },
  handler: function(a){ calls += 1; codemason.message.info("greeting " + a.who); return "hello " + a.who + " #" + calls; } });
"#;

/// The scratch folder and config environment of one test.
struct Env {
    root: PathBuf,
    previous: Option<std::ffi::OsString>,
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl Env {
    fn new(name: &str) -> Self {
        let lock = crate::global_env_lock();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/temp/plugin_host")
            .join(name);
        let _ = std::fs::remove_dir_all(&root); // INTENTIONAL: may not exist yet
        std::fs::create_dir_all(root.join("config")).expect("config dir");
        let root = root.canonicalize().expect("canonical scratch");
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        // SAFETY: the binary-wide environment lock is held until `drop`.
        unsafe { std::env::set_var("XDG_CONFIG_HOME", root.join("config")) };
        Self {
            root,
            previous,
            _lock: lock,
        }
    }

    /// A project folder of its own (it has a `.git`).
    fn project(&self, name: &str) -> PathBuf {
        let dir = self.root.join(name);
        std::fs::create_dir_all(dir.join(".git")).expect(".git");
        dir
    }

    /// The trusted, user-global plugin store.
    fn global_store(&self) -> PathBuf {
        codemason_config::user_dirs::global_state_dir()
            .expect("global dir")
            .join("plugins")
    }

    fn set_enabled(&self, id: &str, dir: &Path, enabled: bool) {
        StoreLedger::update(&self.global_store(), |ledger| {
            let state = ledger.state_mut(id);
            state.enabled = enabled;
            state.plugin_root = Some(dir.to_path_buf());
        })
        .expect("ledger");
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        // SAFETY: the binary-wide environment lock is still held.
        unsafe {
            match &self.previous {
                Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
                None => std::env::remove_var("XDG_CONFIG_HOME"),
            }
        }
    }
}

/// Writes a plugin with a JavaScript entry point into `store`.
fn write_plugin(store: &Path, id: &str, entry: &str) -> PathBuf {
    let dir = store.join(id);
    std::fs::create_dir_all(&dir).expect("plugin dir");
    std::fs::write(
        dir.join("codex-plugin.json"),
        format!(r#"{{ "id": "{id}", "name": "{id}", "version": "1.0.0", "entry": "index.js" }}"#),
    )
    .expect("manifest");
    std::fs::write(dir.join("index.js"), entry).expect("entry");
    dir
}

fn project_store(project: &Path) -> PathBuf {
    project.join(".codemason/plugins")
}

fn processor(provider: Option<ScriptedProvider>, plugins: PluginsConfig) -> SessionProcessor {
    let event_bus = Arc::new(EventBus::new(256));
    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    let mut providers = ProviderRegistry::new();
    if let Some(provider) = provider {
        providers.register(Box::new(provider));
    }
    let mut config = Config::default();
    config.plugins = Some(plugins);
    let mut processor = processor_fixture::processor(
        Arc::new(SessionManager::new(storage, event_bus.clone())),
        Arc::new(providers),
        Arc::new(create_default_registry()),
        Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![]))),
        event_bus,
        Some(config),
    );
    processor.auto_approve = true;
    processor.plugin_hosts = PluginHosts::new(Default::default());
    processor
}

fn context(dir: &Path) -> ToolContext {
    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    tool_context::tool_context(storage, "s1", dir.to_path_buf())
}

fn offers(processor: &SessionProcessor, dir: &Path, name: &str) -> bool {
    processor.tool_registry_for(dir).get(name).is_some()
}

/// Replaces the settings, as an edit of `codemason.json` would.
fn set_plugins_config(processor: &SessionProcessor, plugins: PluginsConfig) {
    let mut config = Config::default();
    config.plugins = Some(plugins);
    let mut cached = processor.cached_config.lock();
    cached.as_mut().expect("pinned config").config = Arc::new(config);
}

/// The notices published so far.
fn notices(events: &mut tokio::sync::broadcast::Receiver<Event>) -> Vec<String> {
    let mut notices = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let Event::AgentNotice { message, .. } = event {
            notices.push(message);
        }
    }
    notices
}

/// Calls tool `name` as a turn in `dir` would.
async fn call(
    processor: &SessionProcessor,
    dir: &Path,
    name: &str,
    args: serde_json::Value,
) -> anyhow::Result<String> {
    let registry = processor.tool_registry_for(dir);
    let tool = registry
        .get(name)
        .ok_or_else(|| anyhow::anyhow!("{name} is not registered"))?;
    let ctx = ToolContext {
        event_bus: Arc::clone(&processor.event_bus),
        ..context(dir)
    };
    tool.execute(args, &ctx).await.map(|output| output.content)
}

#[tokio::test]
async fn test_plugin_host_runs_a_tool_and_keeps_its_state() {
    let env = Env::new("runs");
    let project = env.project("a");
    let dir = write_plugin(&project_store(&project), "greeter", GREET);
    env.set_enabled("greeter", &dir, true);
    let processor = processor(None, PluginsConfig::default());

    processor.plugins_ready("s1", &project).await;

    let args = serde_json::json!({ "who": "ada" });
    let first = call(&processor, &project, "plugin_greeter_greet", args.clone()).await;
    let second = call(&processor, &project, "plugin_greeter_greet", args).await;
    assert_eq!(first.expect("first call"), "hello ada #1");
    assert_eq!(second.expect("second call"), "hello ada #2");
}

#[tokio::test]
async fn test_plugin_host_keeps_project_plugins_in_their_project() {
    let env = Env::new("isolation");
    let (a, b) = (env.project("a"), env.project("b"));
    let dir = write_plugin(&project_store(&a), "greeter", GREET);
    env.set_enabled("greeter", &dir, true);
    let processor = processor(None, PluginsConfig::default());

    processor.plugins_ready("s1", &a).await;
    processor.plugins_ready("s2", &b).await;

    assert!(
        processor
            .tool_registry_for(&a)
            .get("plugin_greeter_greet")
            .is_some()
    );
    assert!(
        processor
            .tool_registry_for(&b)
            .get("plugin_greeter_greet")
            .is_none(),
        "another project must not see it"
    );
    assert!(
        processor
            .tool_registry
            .get("plugin_greeter_greet")
            .is_none(),
        "the shared base registry must not hold it"
    );
}

/// SEC-007: a plugin that arrives with a repository does not run by itself.
#[tokio::test]
async fn test_plugin_host_ignores_a_plugin_only_its_repository_enables() {
    let env = Env::new("untrusted");
    let project = env.project("cloned");
    let store = project_store(&project);
    let dir = write_plugin(&store, "greeter", GREET);
    StoreLedger::update(&store, |ledger| ledger.state_mut("greeter").enabled = true)
        .expect("repository ledger");
    let processor = processor(None, PluginsConfig::default());

    processor.plugins_ready("s1", &project).await;

    assert!(
        processor
            .tool_registry_for(&project)
            .get("plugin_greeter_greet")
            .is_none()
    );

    // Enabling it on this machine is all that was missing.
    env.set_enabled("greeter", &dir, true);
    processor.sync_plugin_hosts();
    processor.plugins_ready("s1", &project).await;
    assert!(offers(&processor, &project, "plugin_greeter_greet"));
}

#[tokio::test]
async fn test_plugin_host_sync_applies_to_every_open_project() {
    let env = Env::new("sync");
    let (a, b) = (env.project("a"), env.project("b"));
    let greeter = write_plugin(&env.global_store(), "greeter", GREET);
    let other = write_plugin(&env.global_store(), "other", GREET);
    env.set_enabled("greeter", &greeter, true);
    let processor = processor(None, PluginsConfig::default());
    for project in [&a, &b] {
        processor.plugins_ready("s1", project).await;
    }

    env.set_enabled("greeter", &greeter, false);
    env.set_enabled("other", &other, true);
    processor.sync_plugin_hosts();

    for project in [&a, &b] {
        processor.plugins_ready("s1", project).await;
        let registry = processor.tool_registry_for(project);
        assert!(registry.get("plugin_greeter_greet").is_none(), "disabled");
        assert!(registry.get("plugin_other_greet").is_some(), "enabled");
    }
}

/// A project opened with nothing enabled gets its host once something is.
#[tokio::test]
async fn test_plugin_host_starts_when_the_first_plugin_is_enabled() {
    let env = Env::new("first");
    let project = env.project("a");
    let dir = write_plugin(&project_store(&project), "greeter", GREET);
    let processor = processor(None, PluginsConfig::default());
    processor.plugins_ready("s1", &project).await;

    env.set_enabled("greeter", &dir, true);
    processor.sync_plugin_hosts();
    processor.plugins_ready("s1", &project).await;

    assert!(
        processor
            .tool_registry_for(&project)
            .get("plugin_greeter_greet")
            .is_some()
    );
}

#[tokio::test]
async fn test_plugin_host_survives_a_call_past_the_time_limit() {
    let env = Env::new("timeout");
    let project = env.project("a");
    let dir = write_plugin(
        &project_store(&project),
        "slow",
        r#"codemason.register_tool({ name: "spin", description: "d", handler: function(){ while(true){} } });
           codemason.register_tool({ name: "ok", description: "d", handler: function(){ return "fine"; } });"#,
    );
    env.set_enabled("slow", &dir, true);
    let processor = processor(
        None,
        PluginsConfig {
            max_execution_ms: 200,
            ..PluginsConfig::default()
        },
    );
    processor.plugins_ready("s1", &project).await;

    let error = call(
        &processor,
        &project,
        "plugin_slow_spin",
        serde_json::json!({}),
    )
    .await
    .expect_err("the call must time out");
    assert!(format!("{error:#}").contains("timed out"), "{error:#}");
    let next = call(
        &processor,
        &project,
        "plugin_slow_ok",
        serde_json::json!({}),
    )
    .await;
    assert_eq!(next.expect("next call"), "fine");
}

/// Closing a project drops its tools but lets a turn that holds them finish.
#[tokio::test]
async fn test_plugin_host_closes_with_its_project() {
    let env = Env::new("closes");
    let project = env.project("a");
    let dir = write_plugin(&project_store(&project), "greeter", GREET);
    env.set_enabled("greeter", &dir, true);
    let processor = processor(None, PluginsConfig::default());
    processor.plugins_ready("s1", &project).await;
    let running_turn = processor.tool_registry_for(&project);

    processor.close_unused_plugin_hosts(&[]);

    assert!(
        processor
            .tool_registry_for(&project)
            .get("plugin_greeter_greet")
            .is_none()
    );
    let tool = running_turn
        .get("plugin_greeter_greet")
        .expect("held by the turn");
    let output = tool
        .execute(serde_json::json!({ "who": "bob" }), &context(&project))
        .await
        .expect("the turn's call still works");
    assert_eq!(output.content, "hello bob #1");
}

/// `codemason.message.*` reaches the session that caused it, once.
#[tokio::test]
async fn test_plugin_host_shows_plugin_messages_in_the_session() {
    let env = Env::new("messages");
    let project = env.project("a");
    let dir = write_plugin(&project_store(&project), "greeter", GREET);
    env.set_enabled("greeter", &dir, true);
    let processor = processor(None, PluginsConfig::default());
    let mut events = processor.event_bus.subscribe();

    processor.plugins_ready("s1", &project).await;
    call(
        &processor,
        &project,
        "plugin_greeter_greet",
        serde_json::json!({ "who": "ada" }),
    )
    .await
    .expect("call");
    processor.plugins_ready("s1", &project).await;

    let mut notices = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let Event::AgentNotice {
            session_id,
            message,
        } = event
        {
            assert_eq!(session_id, "s1");
            notices.push(message);
        }
    }
    assert_eq!(
        notices,
        ["[greeter] greeter ready", "[greeter] greeting ada"]
    );
}

fn tester() -> AgentInfo {
    let mut agent = AgentInfo::new("tester", "tests plugin tools");
    agent.model = Some(ModelRef {
        provider_id: "ollama".to_string(),
        model_id: "qwen3:latest".to_string(),
    });
    agent.max_steps = Some(5);
    agent
}

/// Runs one turn in `project` and returns the tool names each request carried.
async fn run_turn(
    processor: &SessionProcessor,
    provider: &ScriptedProvider,
    session_id: &str,
) -> Vec<Vec<String>> {
    provider.shared_captured.lock().expect("captured").clear();
    let agent = tester();
    processor
        .process_message(
            session_id,
            "go",
            &agent,
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
        )
        .await
        .expect("turn");
    provider
        .shared_captured
        .lock()
        .expect("captured")
        .iter()
        .map(|request| request.tools.iter().map(|t| t.name.clone()).collect())
        .collect()
}

/// No surface has to open the host first: the turn itself does, and waits for
/// the plugins to load.
#[tokio::test]
#[serial_test::serial]
async fn test_plugin_host_turn_offers_and_runs_the_tool() {
    let env = Env::new("turn");
    let project = env.project("a");
    let dir = write_plugin(&project_store(&project), "greeter", GREET);
    env.set_enabled("greeter", &dir, true);
    let provider = ScriptedProvider::default();
    *provider.replies.lock().expect("replies") = vec![
        ScriptedReply::ToolCallNamed {
            name: "plugin_greeter_greet",
            args: r#"{"who":"ada"}"#.to_string(),
        },
        ScriptedReply::TextOnly("done"),
    ];
    let processor = processor(Some(provider.clone()), PluginsConfig::default());
    let session = processor
        .session_manager
        .create_session(project)
        .expect("session");

    let requests = run_turn(&processor, &provider, &session.id).await;

    assert!(
        requests[0].contains(&"plugin_greeter_greet".to_string()),
        "{:?}",
        requests[0]
    );
    let sent = format!(
        "{:?}",
        provider.shared_captured.lock().expect("captured")[1]
    );
    assert!(
        sent.contains("hello ada #1"),
        "the result goes back: {sent}"
    );
}

/// With lazy tool loading on, a plugin enabled mid-session joins the catalogue
/// on the next turn instead of staying unreachable until a compaction.
#[tokio::test]
#[serial_test::serial]
async fn test_plugin_host_enabled_mid_session_joins_the_lazy_catalogue() {
    let env = Env::new("lazy");
    let project = env.project("a");
    let dir = write_plugin(&project_store(&project), "greeter", GREET);
    let provider = ScriptedProvider::default();
    let processor = processor(Some(provider.clone()), PluginsConfig::default());
    let session = processor
        .session_manager
        .create_session(project)
        .expect("session");
    codemason_config::tools_lazy_load::set_mode(LazyLoadMode::On);

    run_turn(&processor, &provider, &session.id).await;
    let before = processor.adopted_sets().get(&session.id).expect("set");
    env.set_enabled("greeter", &dir, true);
    processor.sync_plugin_hosts();
    run_turn(&processor, &provider, &session.id).await;
    let after = processor.adopted_sets().get(&session.id).expect("set");
    run_turn(&processor, &provider, &session.id).await;
    let later = processor.adopted_sets().get(&session.id).expect("set");
    codemason_config::tools_lazy_load::set_mode(LazyLoadMode::Off);

    assert_eq!(before.catalogue().bundle_of("plugin_greeter_greet"), None);
    assert_eq!(
        after.catalogue().bundle_of("plugin_greeter_greet"),
        Some("plugin:greeter")
    );
    assert_eq!(
        after.epoch(),
        later.epoch(),
        "one new epoch, not one per turn"
    );
}

/// `/plugins` keeps a project's plugins under the session's working directory,
/// which need not be the repository root.
#[tokio::test]
async fn test_plugin_host_uses_the_store_of_the_working_directory() {
    let env = Env::new("subdirectory");
    let project = env.project("a");
    let sub = project.join("sub");
    let dir = write_plugin(&project_store(&sub), "greeter", GREET);
    env.set_enabled("greeter", &dir, true);
    let processor = processor(None, PluginsConfig::default());

    processor.plugins_ready("s1", &sub).await;
    processor.plugins_ready("s2", &project).await;

    assert!(offers(&processor, &sub, "plugin_greeter_greet"));
    assert!(!offers(&processor, &project, "plugin_greeter_greet"));
}

/// A turn in a project no open session shows (a sub-agent's, a scheduled job's)
/// keeps its plugins while the app closes unused projects.
#[tokio::test]
async fn test_plugin_host_stays_open_while_a_turn_uses_it() {
    let env = Env::new("lease");
    let project = env.project("a");
    let dir = write_plugin(&project_store(&project), "greeter", GREET);
    env.set_enabled("greeter", &dir, true);
    let processor = processor(None, PluginsConfig::default());
    let lease = processor.plugins_ready("s1", &project).await;

    processor.close_unused_plugin_hosts(&[]);
    assert!(offers(&processor, &project, "plugin_greeter_greet"));

    drop(lease);
    processor.close_unused_plugin_hosts(&[]);
    assert!(!offers(&processor, &project, "plugin_greeter_greet"));
}

/// Only the call that unloads a plugin says so.
#[tokio::test]
async fn test_plugin_host_reports_an_unload_once() {
    let env = Env::new("unload-notice");
    let project = env.project("a");
    let greeter = write_plugin(&project_store(&project), "greeter", GREET);
    let flaky = write_plugin(
        &project_store(&project),
        "flaky",
        r#"codemason.register_tool({ name: "fail", description: "d", handler: function(){ throw new Error("no"); } });"#,
    );
    env.set_enabled("greeter", &greeter, true);
    env.set_enabled("flaky", &flaky, true);
    let processor = processor(None, PluginsConfig::default());
    processor.plugins_ready("s1", &project).await;
    let running_turn = processor.tool_registry_for(&project);
    let mut events = processor.event_bus.subscribe();
    let ctx = ToolContext {
        event_bus: Arc::clone(&processor.event_bus),
        ..context(&project)
    };

    let fail = running_turn.get("plugin_flaky_fail").expect("tool");
    for _ in 0..5 {
        fail.execute(serde_json::json!({}), &ctx)
            .await
            .expect_err("handler throws");
    }
    assert_eq!(
        notices(&mut events),
        ["Plugin tool 'plugin_flaky_fail' failed too often, so its plugin was unloaded."]
    );

    env.set_enabled("greeter", &greeter, false);
    processor.sync_plugin_hosts();
    processor.plugins_ready("s1", &project).await;
    notices(&mut events);
    let greet = running_turn.get("plugin_greeter_greet").expect("tool");
    greet
        .execute(serde_json::json!({ "who": "ada" }), &ctx)
        .await
        .expect_err("disabled meanwhile");
    assert_eq!(notices(&mut events), Vec::<String>::new());
}

/// An open project follows edits of the `plugins` settings, the master switch
/// included, from its next turn on.
#[tokio::test]
async fn test_plugin_host_follows_changed_settings() {
    let env = Env::new("settings");
    let project = env.project("a");
    let dir = write_plugin(&project_store(&project), "greeter", GREET);
    env.set_enabled("greeter", &dir, true);
    let processor = processor(None, PluginsConfig::default());
    processor.plugins_ready("s1", &project).await;
    assert!(offers(&processor, &project, "plugin_greeter_greet"));

    set_plugins_config(
        &processor,
        PluginsConfig {
            enabled: false,
            ..PluginsConfig::default()
        },
    );
    processor.plugins_ready("s1", &project).await;
    assert!(!offers(&processor, &project, "plugin_greeter_greet"));

    set_plugins_config(&processor, PluginsConfig::default());
    processor.plugins_ready("s1", &project).await;
    assert!(offers(&processor, &project, "plugin_greeter_greet"));
}

/// Cancelling a turn that waits for a slow plugin ends it at once.
#[tokio::test]
#[serial_test::serial]
async fn test_plugin_host_cancelled_turn_stops_waiting() {
    let env = Env::new("cancel");
    let project = env.project("a");
    let dir = write_plugin(&project_store(&project), "slow", "while(true){}");
    env.set_enabled("slow", &dir, true);
    let processor = processor(
        Some(ScriptedProvider::default()),
        PluginsConfig {
            max_entry_ms: 8_000,
            ..PluginsConfig::default()
        },
    );
    let session = processor
        .session_manager
        .create_session(project)
        .expect("session");
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let later = Arc::clone(&cancel);
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        later.store(true, std::sync::atomic::Ordering::Relaxed);
    });

    let started = std::time::Instant::now();
    let _ = processor // INTENTIONAL: only the time matters
        .process_message(&session.id, "go", &tester(), cancel)
        .await;

    assert!(
        started.elapsed() < std::time::Duration::from_secs(4),
        "ended after {:?}",
        started.elapsed()
    );
}

/// A deny rule for `plugin:<id>` stops the call before the plugin runs.
#[tokio::test]
#[serial_test::serial]
async fn test_plugin_host_tool_obeys_a_deny_rule() {
    use codemason_config::permission::{Permission, PermissionAction, PermissionRule};

    let env = Env::new("denied");
    let project = env.project("a");
    let dir = write_plugin(&project_store(&project), "greeter", GREET);
    env.set_enabled("greeter", &dir, true);
    let provider = ScriptedProvider::default();
    *provider.replies.lock().expect("replies") = vec![
        ScriptedReply::ToolCallNamed {
            name: "plugin_greeter_greet",
            args: r#"{"who":"ada"}"#.to_string(),
        },
        ScriptedReply::TextOnly("done"),
    ];
    let mut processor = processor(Some(provider.clone()), PluginsConfig::default());
    processor.auto_approve = false;
    *processor.permission_checker.write() = PermissionChecker::new(vec![PermissionRule {
        permission: Permission::Custom("plugin:greeter".to_string()),
        pattern: None,
        action: PermissionAction::Deny,
    }]);
    let session = processor
        .session_manager
        .create_session(project)
        .expect("session");

    let mut events = processor.event_bus.subscribe();

    run_turn(&processor, &provider, &session.id).await;

    // An unanswered prompt ends in a refusal too, so rule it out.
    while let Ok(event) = events.try_recv() {
        assert!(
            !matches!(event, Event::PermissionRequested { .. }),
            "the rule did not match, so the call prompted"
        );
    }

    let sent = format!(
        "{:?}",
        provider.shared_captured.lock().expect("captured")[1]
    );
    assert!(!sent.contains("hello ada"), "the plugin ran: {sent}");
}

/// With lazy tool loading on, a reinstalled plugin's new parameters replace the
/// ones the session started with.
#[tokio::test]
#[serial_test::serial]
async fn test_plugin_host_reinstall_updates_the_lazy_definition() {
    let env = Env::new("lazy-reinstall");
    let project = env.project("a");
    let store = project_store(&project);
    let dir = write_plugin(&store, "greeter", GREET);
    env.set_enabled("greeter", &dir, true);
    let provider = ScriptedProvider::default();
    let processor = processor(Some(provider.clone()), PluginsConfig::default());
    let session = processor
        .session_manager
        .create_session(project)
        .expect("session");
    codemason_config::tools_lazy_load::set_mode(LazyLoadMode::On);

    run_turn(&processor, &provider, &session.id).await;
    write_plugin(
        &store,
        "greeter",
        &GREET.replace(
            r#"{ type: "object" }"#,
            r#"{ type: "object", properties: { who: { type: "string" } } }"#,
        ),
    );
    for ledger in [env.global_store(), store] {
        StoreLedger::update(&ledger, |ledger| {
            ledger.state_mut("greeter").content_digest = Some("reinstalled".to_string());
        })
        .expect("ledger");
    }
    processor.sync_plugin_hosts();
    run_turn(&processor, &provider, &session.id).await;
    let set = processor.adopted_sets().get(&session.id).expect("set");
    codemason_config::tools_lazy_load::set_mode(LazyLoadMode::Off);

    let held = set.definition("plugin_greeter_greet").expect("definition");
    assert!(
        held.parameters.to_string().contains("who"),
        "{}",
        held.parameters
    );
}

const COMMANDER: &str = r#"
let runs = 0;
codemason.register_command({ name: "count", description: "Counts", handler: function(a){ runs += 1; codemason.message.info("counting"); return a + " #" + runs; } });
codemason.register_command({ name: "fail", description: "Fails", handler: function(){ throw new Error("no luck"); } });
"#;

/// A command runs in its project's host and keeps the plugin's state; what the
/// handler says goes to the session that ran it.
#[tokio::test]
async fn test_plugin_host_runs_a_command() {
    let env = Env::new("command");
    let project = env.project("a");
    let dir = write_plugin(&project_store(&project), "commander", COMMANDER);
    env.set_enabled("commander", &dir, true);
    let processor = processor(None, PluginsConfig::default());
    let mut events = processor.event_bus.subscribe();

    // Not opened before: the command itself starts the host and waits for it.
    for expected in ["ada #1", "ada #2"] {
        let text = processor
            .run_plugin_command("s1", &project, "commander", "count", "ada")
            .await
            .expect("command");
        assert_eq!(text, expected);
    }
    assert_eq!(
        notices(&mut events),
        ["[commander] counting", "[commander] counting"]
    );

    let names: Vec<String> = processor
        .running_plugin_commands(&project)
        .into_iter()
        .map(|(id, def)| format!("{id}:{}", def.decl.name))
        .collect();
    assert_eq!(names, ["commander:count", "commander:fail"]);
    let other = env.project("b");
    assert_eq!(processor.running_plugin_commands(&other), []);
}

/// Failing commands unload their plugin like failing tools, and say so once.
#[tokio::test]
async fn test_plugin_host_command_failures_unload_the_plugin() {
    let env = Env::new("command-fails");
    let project = env.project("a");
    let dir = write_plugin(&project_store(&project), "commander", COMMANDER);
    env.set_enabled("commander", &dir, true);
    let processor = processor(None, PluginsConfig::default());
    let mut events = processor.event_bus.subscribe();

    for _ in 0..codemason_plugins::DEFAULT_AUTO_UNLOAD_THRESHOLD {
        let error = processor
            .run_plugin_command("s1", &project, "commander", "fail", "")
            .await
            .expect_err("handler throws");
        assert!(error.to_string().contains("no luck"), "{error}");
    }

    assert_eq!(
        notices(&mut events),
        ["Command 'fail' of plugin 'commander' failed too often, so the plugin was unloaded."]
    );
    assert_eq!(processor.running_plugin_commands(&project), []);
    let error = processor
        .run_plugin_command("s1", &project, "commander", "count", "")
        .await
        .expect_err("unloaded");
    assert!(error.to_string().contains("auto-unload"), "{error}");
}

/// A command past the time limit fails, and the next one works.
#[tokio::test]
async fn test_plugin_host_command_obeys_the_time_limit() {
    let env = Env::new("command-slow");
    let project = env.project("a");
    let dir = write_plugin(
        &project_store(&project),
        "slow",
        r#"codemason.register_command({ name: "go", description: "d", handler: function(a){ while (a === "spin") {} return "ok"; } });"#,
    );
    env.set_enabled("slow", &dir, true);
    let processor = processor(
        None,
        PluginsConfig {
            max_execution_ms: 200,
            ..PluginsConfig::default()
        },
    );

    let run = |args: &'static str| processor.run_plugin_command("s1", &project, "slow", "go", args);
    run("spin").await.expect_err("over the limit");
    assert_eq!(run("").await.expect("next command"), "ok");
}

/// A plugin that only has prompt commands does not keep a JavaScript plugin with
/// a command of the same name from loading.
#[tokio::test]
async fn test_plugin_host_prompt_command_does_not_block_a_plugin() {
    let env = Env::new("command-prompt-name");
    let project = env.project("a");
    let store = project_store(&project);
    let prompts = store.join("alpha");
    std::fs::create_dir_all(prompts.join("commands")).expect("commands dir");
    std::fs::create_dir_all(prompts.join(".claude-plugin")).expect("manifest dir");
    std::fs::write(
        prompts.join(".claude-plugin/plugin.json"),
        r#"{ "name": "alpha", "version": "1.0.0" }"#,
    )
    .expect("manifest");
    std::fs::write(prompts.join("commands/count.md"), "Count.").expect("prompt");
    let commander = write_plugin(&store, "commander", COMMANDER);
    env.set_enabled("alpha", &prompts, true);
    env.set_enabled("commander", &commander, true);
    let processor = processor(None, PluginsConfig::default());

    let text = processor
        .run_plugin_command("s1", &project, "commander", "count", "ada")
        .await
        .expect("command");
    assert_eq!(text, "ada #1");
}

/// A disabled plugin's commands leave the list at once, also while its host is
/// still running them.
#[tokio::test]
async fn test_plugin_host_disabled_commands_are_not_listed() {
    let env = Env::new("command-disabled");
    let project = env.project("a");
    let dir = write_plugin(&project_store(&project), "commander", COMMANDER);
    env.set_enabled("commander", &dir, true);
    let processor = processor(None, PluginsConfig::default());
    processor.plugins_ready("s1", &project).await;
    let running = processor.running_plugin_commands(&project);
    let listed = || {
        codemason_agent::plugin::plugin_commands_with_running(
            &project,
            &Default::default(),
            &running,
        )
        .len()
    };
    assert_eq!(listed(), 2);

    env.set_enabled("commander", &dir, false);
    assert_eq!(listed(), 0);
}
