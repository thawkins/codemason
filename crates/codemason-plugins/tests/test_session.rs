//! Tests for session-start integration: discover, load enabled plugins,
//! register tools and commands, record telemetry, and deregister on shutdown
//! (spec `plugins` T-016; FR-008, FR-022).

mod support;

use support::TempTree;

use std::collections::BTreeSet;
use std::sync::Arc;

use codemason_plugins::{
    LifecycleState, PluginCommandAdapter, PluginManager, PluginSession, PluginSurface,
    PluginToolAdapter, StoreLedger,
};
use codemason_tools_core::Tool;

/// Write a Codex-dialect plugin with an explicit id so `enable`/load match.
fn write_plugin(tree: &TempTree, id: &str, entry: &str) {
    let plugin_dir = tree.store().join(id);
    std::fs::create_dir_all(&plugin_dir).expect("plugin dir creatable");
    std::fs::write(
        plugin_dir.join("codex-plugin.json"),
        format!(r#"{{ "id": "{id}", "name": "{id}", "version": "1.0.0", "entry": "index.js" }}"#),
    )
    .expect("manifest writable");
    std::fs::write(plugin_dir.join("index.js"), entry).expect("entry writable");
}

/// Mark a plugin enabled in its store ledger so session start loads it.
fn enable_in_ledger(tree: &TempTree, id: &str) {
    let mut ledger = StoreLedger::load(&tree.store());
    ledger.state_mut(id).enabled = true;
    ledger.save(&tree.store()).expect("ledger save");
}

/// A test surface: records registrations/deregistrations and exposes a seeded
/// collision set (built-in names, so a plugin tool can collide on demand).
#[derive(Default)]
struct TestSurface {
    tools: BTreeSet<String>,
    commands: BTreeSet<String>,
    existing_tools: BTreeSet<String>,
    existing_commands: BTreeSet<String>,
    tool_adapters: Vec<Arc<PluginToolAdapter>>,
    command_adapters: Vec<Arc<PluginCommandAdapter>>,
    deregistered_tools: Vec<String>,
    deregistered_commands: Vec<String>,
}

impl PluginSurface for TestSurface {
    fn existing_tool_names(&self) -> BTreeSet<String> {
        let mut set = self.existing_tools.clone();
        set.extend(self.tools.iter().cloned());
        set
    }

    fn existing_command_names(&self) -> BTreeSet<String> {
        let mut set = self.existing_commands.clone();
        set.extend(self.commands.iter().cloned());
        set
    }

    fn register_tool(&mut self, adapter: Arc<PluginToolAdapter>) {
        self.tools.insert(adapter.name().to_string());
        self.tool_adapters.push(adapter);
    }

    fn register_command(&mut self, adapter: Arc<PluginCommandAdapter>) {
        self.commands.insert(adapter.name().to_string());
        self.command_adapters.push(adapter);
    }

    fn deregister_tool(&mut self, registry_name: &str) {
        self.tools.remove(registry_name);
        self.deregistered_tools.push(registry_name.to_string());
    }

    fn deregister_command(&mut self, trigger: &str) {
        self.commands.remove(trigger);
        self.deregistered_commands.push(trigger.to_string());
    }
}

const WEATHER_ENTRY: &str = r#"
codemason.register_tool({ name: "get_weather", description: "Get weather", parameters: { type: "object" }, handler: function(a){ return "sunny"; } });
codemason.register_command({ name: "weather", description: "Weather command" });
codemason.message.info("weather entry ran");
"#;

const TODO_ENTRY: &str = r#"
codemason.register_tool({ name: "add_todo", description: "Add a todo", parameters: { type: "object" }, handler: function(a){ return "ok"; } });
codemason.register_command({ name: "todo-add", description: "Add a todo" });
"#;

/// Session start loads only enabled plugins and registers their contributions.
#[test]
fn session_start_loads_enabled_and_registers_contributions() {
    let tree = TempTree::new("start-basic");
    write_plugin(&tree, "codex-weather", WEATHER_ENTRY);
    write_plugin(&tree, "inert", TODO_ENTRY);
    enable_in_ledger(&tree, "codex-weather");

    let mut surface = TestSurface::default();
    let session = PluginSession::start(
        tree.dirs(),
        codemason_config::PluginsConfig::default(),
        &mut surface,
    );

    // Only the enabled plugin is loaded; the disabled one stays inert (FR-016).
    assert_eq!(session.reports().len(), 1);
    assert_eq!(session.reports()[0].id, "codex-weather");
    assert_eq!(session.reports()[0].state, LifecycleState::Loaded);
    assert_eq!(
        session.manager().state_of("inert"),
        LifecycleState::Disabled
    );

    // Contributions registered into the surface.
    assert!(surface.tools.contains("plugin_codex-weather_get_weather"));
    assert!(surface.commands.contains("weather"));
    assert!(!surface.tools.contains("plugin_inert_add_todo"));

    // Telemetry: loads_ok recorded in the ledger (FR-022).
    let ledger = StoreLedger::load(&tree.store());
    assert_eq!(
        ledger
            .state("codex-weather")
            .expect("row")
            .counters
            .loads_ok,
        1
    );
}

/// A manifest that fails to parse is reported errored and contributes nothing.
#[test]
fn session_start_reports_unparseable_enabled_plugin_as_errored() {
    let tree = TempTree::new("start-bad-manifest");
    write_plugin(&tree, "good", WEATHER_ENTRY);
    enable_in_ledger(&tree, "good");
    // A second enabled plugin whose manifest is truncated JSON.
    let bad_dir = tree.store().join("bad-manifest");
    std::fs::create_dir_all(&bad_dir).expect("dir");
    std::fs::write(bad_dir.join("codex-plugin.json"), "{ \"id\": \"bad\"").expect("manifest");
    std::fs::write(bad_dir.join("index.js"), "// unreachable").expect("entry");
    enable_in_ledger(&tree, "bad-manifest");

    let mut surface = TestSurface::default();
    let session = PluginSession::start(
        tree.dirs(),
        codemason_config::PluginsConfig::default(),
        &mut surface,
    );

    let reports = session.reports();
    assert_eq!(reports.len(), 2);
    let bad = reports
        .iter()
        .find(|r| r.id == "bad-manifest")
        .expect("bad manifest reported");
    assert_eq!(bad.state, LifecycleState::Errored);
    assert!(
        bad.error
            .as_deref()
            .unwrap_or_default()
            .contains("manifest-parse"),
        "cause names manifest-parse; got {:?}",
        bad.error
    );
    // The healthy plugin still loaded.
    assert_eq!(surface.tools.len(), 1);
}

/// A tool name colliding with a built-in is refused; the plugin is errored and
/// contributes nothing (FR-024).
#[test]
fn session_start_rejects_tool_name_collision_with_builtin() {
    let tree = TempTree::new("start-tool-collision");
    write_plugin(&tree, "collider", WEATHER_ENTRY);
    enable_in_ledger(&tree, "collider");

    let mut surface = TestSurface::default();
    // Pre-seed the exact registry name the plugin will contribute, simulating a
    // built-in (or earlier plugin) already holding the slot.
    surface
        .existing_tools
        .insert("plugin_collider_get_weather".to_string());

    let session = PluginSession::start(
        tree.dirs(),
        codemason_config::PluginsConfig::default(),
        &mut surface,
    );

    let outcome = session
        .registrations()
        .iter()
        .find(|r| r.plugin_id == "collider")
        .expect("registration outcome recorded");
    assert!(outcome.error.is_some(), "collision refused");
    assert!(outcome.tools.is_empty() && outcome.commands.is_empty());
    assert!(!surface.tools.contains("plugin_collider_get_weather"));
    assert_eq!(
        session.manager().state_of("collider"),
        LifecycleState::Errored
    );
}

/// A plugin whose command has a built-in's name loads with its tools; only the
/// command's trigger differs (FR-031), and it leaves with the plugin.
#[test]
fn session_start_namespaces_a_builtin_command_name() {
    let tree = TempTree::new("start-cmd-collision");
    write_plugin(&tree, "todo", TODO_ENTRY);
    enable_in_ledger(&tree, "todo");

    let mut surface = TestSurface::default();
    // Simulates a built-in slash command of the same name.
    surface.existing_commands.insert("todo-add".to_string());

    let mut session = PluginSession::start(
        tree.dirs(),
        codemason_config::PluginsConfig::default(),
        &mut surface,
    );

    let outcome = session
        .registrations()
        .iter()
        .find(|r| r.plugin_id == "todo")
        .expect("outcome");
    assert_eq!(outcome.error, None);
    assert_eq!(outcome.commands, ["plugin:todo:todo-add"]);
    assert!(surface.tools.contains("plugin_todo_add_todo"));
    assert_eq!(session.manager().state_of("todo"), LifecycleState::Loaded);

    session.shutdown(&mut surface);
    assert_eq!(surface.deregistered_commands, ["plugin:todo:todo-add"]);
    assert!(surface.tools.is_empty());
}

/// Two plugins with the same command name both load; disabling one leaves the
/// other's command alone.
#[test]
fn session_start_second_plugin_keeps_a_shared_command_name() {
    let tree = TempTree::new("start-cross-collision");
    write_plugin(
        &tree,
        "one",
        r#"codemason.register_command({ name: "shared", description: "one" });"#,
    );
    write_plugin(
        &tree,
        "two",
        r#"codemason.register_command({ name: "shared", description: "two" });"#,
    );
    enable_in_ledger(&tree, "one");
    enable_in_ledger(&tree, "two");

    let mut surface = TestSurface::default();
    let mut session = PluginSession::start(
        tree.dirs(),
        codemason_config::PluginsConfig::default(),
        &mut surface,
    );

    assert!(session.registrations().iter().all(|r| r.error.is_none()));
    let namespaced = session
        .registrations()
        .iter()
        .find(|r| r.commands != ["shared"])
        .expect("one of the two is namespaced")
        .clone();
    let trigger = format!("plugin:{}:shared", namespaced.plugin_id);
    assert_eq!(namespaced.commands, [trigger.as_str()]);
    assert_eq!(
        surface.commands,
        BTreeSet::from(["shared".to_string(), trigger.clone()])
    );

    session
        .disable(&namespaced.plugin_id, &mut surface)
        .expect("disable");
    assert_eq!(surface.deregistered_commands, [trigger]);
    assert_eq!(surface.commands, BTreeSet::from(["shared".to_string()]));
}

/// Shutdown unloads loaded plugins and deregisters what session start added.
#[test]
fn shutdown_deregisters_contributions_and_unloads() {
    let tree = TempTree::new("shutdown");
    write_plugin(&tree, "codex-weather", WEATHER_ENTRY);
    enable_in_ledger(&tree, "codex-weather");

    let mut surface = TestSurface::default();
    let mut session = PluginSession::start(
        tree.dirs(),
        codemason_config::PluginsConfig::default(),
        &mut surface,
    );
    assert!(surface.tools.contains("plugin_codex-weather_get_weather"));

    let unloaded = session.shutdown(&mut surface);
    assert_eq!(unloaded.len(), 1);
    assert_eq!(unloaded[0].plugin_id, "codex-weather");
    assert_eq!(unloaded[0].tools, vec!["plugin_codex-weather_get_weather"]);
    assert_eq!(unloaded[0].commands, vec!["weather"]);

    // Nothing remains registered on the surface.
    assert!(surface.tools.is_empty());
    assert!(surface.commands.is_empty());
    assert!(
        surface
            .deregistered_tools
            .contains(&"plugin_codex-weather_get_weather".to_string())
    );
    assert!(
        surface
            .deregistered_commands
            .contains(&"weather".to_string())
    );

    // The live sandbox is gone: dispatching the tool now fails cleanly.
    let (result, _) = session
        .manager_mut()
        .execute_tool("plugin_codex-weather_get_weather", serde_json::json!({}));
    assert!(result.is_err(), "unloaded plugin cannot dispatch");
}

/// Shutdown is idempotent and leaves the enable flag intact so the plugin loads
/// again next session (FR-008).
#[test]
fn shutdown_is_idempotent_and_preserves_enabled_flag() {
    let tree = TempTree::new("shutdown-idempotent");
    write_plugin(&tree, "codex-weather", WEATHER_ENTRY);
    enable_in_ledger(&tree, "codex-weather");

    let mut surface = TestSurface::default();
    let mut session = PluginSession::start(
        tree.dirs(),
        codemason_config::PluginsConfig::default(),
        &mut surface,
    );
    assert_eq!(session.shutdown(&mut surface).len(), 1);
    assert!(
        session.shutdown(&mut surface).is_empty(),
        "second shutdown no-op"
    );

    // Still enabled in the ledger: a fresh session loads it again.
    let ledger = StoreLedger::load(&tree.store());
    assert!(ledger.state("codex-weather").expect("row").enabled);
    let mut surface2 = TestSurface::default();
    let session2 = PluginSession::start(
        tree.dirs(),
        codemason_config::PluginsConfig::default(),
        &mut surface2,
    );
    assert_eq!(
        session2.manager().state_of("codex-weather"),
        LifecycleState::Loaded
    );
}

/// An entry that throws is errored and contributes no tools, but a healthy
/// sibling still loads.
#[test]
fn session_start_entry_failure_does_not_affect_other_plugins() {
    let tree = TempTree::new("start-entry-fail");
    write_plugin(&tree, "boom", r#"throw new Error("entry blew up");"#);
    write_plugin(&tree, "codex-weather", WEATHER_ENTRY);
    enable_in_ledger(&tree, "boom");
    enable_in_ledger(&tree, "codex-weather");

    let mut surface = TestSurface::default();
    let session = PluginSession::start(
        tree.dirs(),
        codemason_config::PluginsConfig::default(),
        &mut surface,
    );

    let boom = session
        .reports()
        .iter()
        .find(|r| r.id == "boom")
        .expect("boom reported");
    assert_eq!(boom.state, LifecycleState::Errored);
    assert!(boom.error.as_deref().unwrap_or_default().contains("entry"));

    assert_eq!(
        session.manager().state_of("codex-weather"),
        LifecycleState::Loaded
    );
    assert!(surface.tools.contains("plugin_codex-weather_get_weather"));
    // The failed plugin contributes no tool names.
    assert!(!surface.tools.iter().any(|t| t.starts_with("plugin_boom_")));
}

/// No enabled plugins: session start is a quiet no-op.
#[test]
fn session_start_with_no_enabled_plugins_registers_nothing() {
    let tree = TempTree::new("start-empty");
    write_plugin(&tree, "disabled", WEATHER_ENTRY);

    let mut surface = TestSurface::default();
    let session = PluginSession::start(
        tree.dirs(),
        codemason_config::PluginsConfig::default(),
        &mut surface,
    );
    assert_eq!(session.reports(), []);
    assert!(surface.tools.is_empty());
    assert!(surface.commands.is_empty());
}

/// `record_registration_error` marks a plugin errored and drops its context,
/// and is a no-op for an unknown id.
#[test]
fn record_registration_error_marks_errored_and_drops_context() {
    let tree = TempTree::new("record-error");
    write_plugin(&tree, "codex-weather", WEATHER_ENTRY);
    let mut manager = PluginManager::new(tree.dirs(), codemason_config::PluginsConfig::default());
    let report = manager.enable("codex-weather").expect("enable");
    assert_eq!(report.state, LifecycleState::Loaded);
    assert!(
        manager
            .get("codex-weather")
            .expect("tracked")
            .context()
            .is_some()
    );

    manager.record_registration_error("codex-weather", "name-collision: boom".to_string());
    let tracked = manager.get("codex-weather").expect("tracked");
    assert_eq!(tracked.state, LifecycleState::Errored);
    assert!(tracked.context().is_none());
    assert_eq!(tracked.error.as_deref(), Some("name-collision: boom"));
    // Dispatch is refused once the context is gone.
    let (result, _) =
        manager.execute_tool("plugin_codex-weather_get_weather", serde_json::json!({}));
    assert!(result.is_err());

    // Unknown id: no panic, no state change.
    manager.record_registration_error("ghost", "ignored".to_string());
    assert!(manager.get("ghost").is_none());
}

/// Set the ledger's enable flag for `id`, as another session or `/plugins` does.
fn set_ledger_enabled(tree: &TempTree, id: &str, enabled: bool) {
    let mut ledger = StoreLedger::load(&tree.store());
    ledger.state_mut(id).enabled = enabled;
    ledger.save(&tree.store()).expect("ledger save");
}

fn start(tree: &TempTree, surface: &mut TestSurface) -> PluginSession {
    PluginSession::start(
        tree.dirs(),
        codemason_config::PluginsConfig::default(),
        surface,
    )
}

/// `sync` adopts a change made to the ledger elsewhere, in both directions.
#[test]
fn session_sync_follows_the_ledger() {
    let tree = TempTree::new("sync");
    write_plugin(&tree, "weather", WEATHER_ENTRY);
    write_plugin(&tree, "todo", TODO_ENTRY);
    set_ledger_enabled(&tree, "weather", true);
    let mut surface = TestSurface::default();
    let mut session = start(&tree, &mut surface);

    set_ledger_enabled(&tree, "weather", false);
    set_ledger_enabled(&tree, "todo", true);
    let reports = session.sync(&mut surface);

    assert_eq!(reports.len(), 1, "only the newly enabled plugin loads");
    assert_eq!(reports[0].id, "todo");
    assert_eq!(
        surface.tools.iter().collect::<Vec<_>>(),
        ["plugin_todo_add_todo"]
    );
    assert_eq!(surface.commands.iter().collect::<Vec<_>>(), ["todo-add"]);
    assert!(session.sync(&mut surface).is_empty(), "nothing left to do");
}

/// A plugin replaced by a new install runs its new code after `sync`.
#[test]
fn session_sync_reloads_a_reinstalled_plugin() {
    let tree = TempTree::new("sync-reinstall");
    write_plugin(&tree, "weather", WEATHER_ENTRY);
    set_ledger_enabled(&tree, "weather", true);
    let mut surface = TestSurface::default();
    let mut session = start(&tree, &mut surface);

    write_plugin(
        &tree,
        "weather",
        &WEATHER_ENTRY.replace("\"sunny\"", "\"rain\""),
    );
    let mut ledger = StoreLedger::load(&tree.store());
    ledger.state_mut("weather").content_digest = Some("new-content".to_string());
    ledger.save(&tree.store()).expect("ledger save");
    session.sync(&mut surface);

    let output = session
        .execute_tool(
            "plugin_weather_get_weather",
            serde_json::json!({}),
            &mut surface,
        )
        .0
        .expect("call");
    assert_eq!(output.content, "rain");
}

/// Repeated failures unload the plugin and take its tools off the surface, and
/// a later `sync` can load it again without colliding with its old names.
#[test]
fn session_execute_tool_deregisters_an_auto_unloaded_plugin() {
    let tree = TempTree::new("auto-unload");
    write_plugin(
        &tree,
        "broken",
        r#"codemason.register_tool({ name: "boom", description: "d", handler: function(){ throw new Error("boom"); } });"#,
    );
    set_ledger_enabled(&tree, "broken", true);
    let mut surface = TestSurface::default();
    let mut session = start(&tree, &mut surface);

    for _ in 0..codemason_plugins::DEFAULT_AUTO_UNLOAD_THRESHOLD {
        assert!(surface.tools.contains("plugin_broken_boom"));
        session
            .execute_tool("plugin_broken_boom", serde_json::json!({}), &mut surface)
            .0
            .expect_err("handler throws");
    }
    assert!(surface.tools.is_empty(), "auto-unload removes the tool");

    let reports = session.sync(&mut surface);
    assert_eq!(reports[0].state, LifecycleState::Loaded);
    assert!(surface.tools.contains("plugin_broken_boom"));
}

/// A command is called on the plugin that owns it, even when another plugin has
/// one of the same name, and repeated failures unload the plugin.
#[test]
fn session_execute_command_calls_the_named_plugin() {
    let tree = TempTree::new("command-owner");
    write_plugin(
        &tree,
        "alpha",
        r#"codemason.register_command({ name: "go", description: "d", handler: function(a){ return "alpha " + a; } });"#,
    );
    write_plugin(
        &tree,
        "beta",
        r#"
codemason.register_command({ name: "stop", description: "d", handler: function(){ throw new Error("boom"); } });
codemason.register_tool({ name: "t", description: "d", handler: function(){ return "t"; } });"#,
    );
    set_ledger_enabled(&tree, "alpha", true);
    set_ledger_enabled(&tree, "beta", true);
    let mut surface = TestSurface::default();
    let mut session = start(&tree, &mut surface);

    let text = session
        .execute_command("alpha", "go", "x y", &mut surface)
        .0
        .expect("alpha's command");
    assert_eq!(text, "alpha x y");
    let wrong_owner = session
        .execute_command("beta", "go", "", &mut surface)
        .0
        .expect_err("beta has no such command");
    assert!(
        wrong_owner.to_string().contains("no command 'go'"),
        "{wrong_owner}"
    );

    let mut unloaded = false;
    for _ in 0..codemason_plugins::DEFAULT_AUTO_UNLOAD_THRESHOLD {
        assert!(!unloaded, "unloaded too early");
        let (result, now) = session.execute_command("beta", "stop", "", &mut surface);
        assert!(result.expect_err("throws").to_string().contains("boom"));
        unloaded = now;
    }
    assert!(unloaded);
    assert!(surface.tools.is_empty(), "the plugin's tools go too");
    let gone = session
        .execute_command("beta", "stop", "", &mut surface)
        .0
        .expect_err("unloaded");
    assert!(gone.to_string().contains("auto-unload"), "{gone}");
}

/// Calling a declared command of a plugin without JavaScript is refused, and not
/// held against the plugin.
#[test]
fn session_execute_command_without_javascript_is_no_failure() {
    let tree = TempTree::new("command-no-js");
    let dir = tree.store().join("inert");
    std::fs::create_dir_all(&dir).expect("plugin dir");
    std::fs::write(
        dir.join("codex-plugin.json"),
        r#"{ "id": "inert", "name": "inert", "version": "1.0.0", "commands": [{ "name": "x", "description": "d" }] }"#,
    )
    .expect("manifest");
    set_ledger_enabled(&tree, "inert", true);
    let mut surface = TestSurface::default();
    let mut session = start(&tree, &mut surface);

    for _ in 0..=codemason_plugins::DEFAULT_AUTO_UNLOAD_THRESHOLD {
        let (result, unloaded) = session.execute_command("inert", "x", "", &mut surface);
        let error = result.expect_err("nothing to run").to_string();
        assert!(error.contains("no JavaScript to run"), "{error}");
        assert!(!unloaded);
    }
}

/// Draining a plugin's output returns each entry once.
#[test]
fn host_calls_are_drained_once() {
    let calls = codemason_plugins::HostCalls::new();
    calls.push_message("info", "hello".to_string());
    calls.push_log("warn", "careful".to_string());

    assert_eq!(calls.take_messages()[0].text, "hello");
    assert_eq!(calls.take_logs()[0].text, "careful");
    assert_eq!(calls.take_messages().len(), 0);
    assert_eq!(calls.take_logs().len(), 0);
}

/// FR-017: a tool call is bounded by `max_execution_ms`, not by the longer
/// `max_entry_ms` its plugin was loaded under.
#[test]
fn session_tool_call_uses_the_execution_limit() {
    let tree = TempTree::new("execution-limit");
    write_plugin(
        &tree,
        "slow",
        r#"codemason.register_tool({ name: "spin", description: "d", handler: function(){ while(true){} } });"#,
    );
    set_ledger_enabled(&tree, "slow", true);
    let config = codemason_config::PluginsConfig {
        max_execution_ms: 100,
        max_entry_ms: 6_000,
        ..codemason_config::PluginsConfig::default()
    };
    let mut surface = TestSurface::default();
    let mut session = PluginSession::start(tree.dirs(), config, &mut surface);

    let started = std::time::Instant::now();
    session
        .execute_tool("plugin_slow_spin", serde_json::json!({}), &mut surface)
        .0
        .expect_err("the call must time out");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(3),
        "stopped after {:?}",
        started.elapsed()
    );
}

/// The ledger is shared by every session that runs a plugin; the failures of one
/// must not unload the healthy copy of another.
#[test]
fn session_failures_elsewhere_do_not_unload_this_copy() {
    let tree = TempTree::new("separate-failures");
    write_plugin(
        &tree,
        "flaky",
        r#"codemason.register_tool({ name: "fail", description: "d", handler: function(){ throw new Error("no"); } });"#,
    );
    set_ledger_enabled(&tree, "flaky", true);
    let start = |surface: &mut TestSurface| {
        PluginSession::start(
            tree.dirs(),
            codemason_config::PluginsConfig::default(),
            surface,
        )
    };
    let (mut one, mut two) = (TestSurface::default(), TestSurface::default());
    let mut first = start(&mut one);
    let mut second = start(&mut two);
    let call = |session: &mut PluginSession, surface: &mut TestSurface| {
        session
            .execute_tool("plugin_flaky_fail", serde_json::json!({}), surface)
            .1
    };

    let unloaded: Vec<bool> = (0..3).map(|_| call(&mut first, &mut one)).collect();
    assert_eq!(unloaded, [false, false, true]);
    assert!(!call(&mut second, &mut two), "its first failure");
}
