//! Tests for the cron scheduler tools (`cron_add`, `cron_remove`, `cron_list`,
//! `cron_enable`, `cron_disable`).
//!
//! These tools mirror the `/cron` slash commands and provide the LLM with
//! direct access to the cron scheduler via `codemason_storage::Storage`.

use chrono::Utc;
use codemason_agent::event::EventBus;
use codemason_agent::storage::Storage;
use codemason_agent::tool::{Tool, ToolContext, cron::*};
use codemason_storage::RunOwner;
use codemason_types::{JobSource, RunTrigger, ScheduledRun};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;

const WD: &str = "/test/project-cron";

fn ctx_with_storage(storage: Arc<Storage>, session_id: &str) -> ToolContext {
    ToolContext {
        session_id: session_id.to_string(),
        working_dir: PathBuf::from(WD),
        event_bus: Arc::new(EventBus::new(16)),
        storage: Some(storage),
        agent_manager: None,
        active_model: None,
        provider_registry: None,
        team_context: None,
        team_manager: None,
        code_index: None,
        bg_service: None,
        spec_manager: None,
        active_spec_id: None,
        config: None,
        allowed_roots: Vec::new(),
        cached_team_dir: Arc::new(std::sync::Mutex::new(None)),
        agent_role: codemason_agent::agent::AgentRole::Standard,
        user_input_pending: None,
        permission_checker: None,
        tool_registry: ToolContext::default_tool_registry(),
        read_timestamps: Arc::new(std::sync::RwLock::new(std::collections::HashMap::new())),
        canonical_cache: std::sync::Arc::new(codemason_tools_core::CanonicalPathCache::new()),
    }
}

// -- Tool identity --------------------------------------------------------

#[test]
fn test_cron_add_identity() {
    let tool = CronAddTool;
    assert_eq!(tool.name(), "cron_add");
    assert!(tool.description().contains("schedule"));
    assert_eq!(tool.permission_category(), "cron:write");
}

#[test]
fn test_cron_remove_identity() {
    let tool = CronRemoveTool;
    assert_eq!(tool.name(), "cron_remove");
    assert_eq!(tool.permission_category(), "cron:write");
}

#[test]
fn test_cron_list_identity() {
    let tool = CronListTool;
    assert_eq!(tool.name(), "cron_list");
    assert_eq!(tool.permission_category(), "cron:read");
}

#[test]
fn test_cron_enable_identity() {
    let tool = CronEnableTool;
    assert_eq!(tool.name(), "cron_enable");
    assert_eq!(tool.permission_category(), "cron:write");
}

#[test]
fn test_cron_disable_identity() {
    let tool = CronDisableTool;
    assert_eq!(tool.name(), "cron_disable");
    assert_eq!(tool.permission_category(), "cron:write");
}

#[test]
fn test_cron_add_schema_requires_all_fields() {
    let schema = CronAddTool.parameters_schema();
    let required = schema["required"].as_array().expect("required array");
    for field in ["id", "agent", "schedule", "prompt"] {
        assert!(
            required.iter().any(|v| v.as_str() == Some(field)),
            "field '{field}' must be required"
        );
    }
}

// -- cron_add -------------------------------------------------------------

#[tokio::test]
async fn test_cron_add_creates_event() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");

    let out = CronAddTool
        .execute(
            json!({
                "id": "nightly",
                "agent": "general",
                "schedule": "every 30m",
                "prompt": "Run tests"
            }),
            &ctx,
        )
        .await
        .expect("add should succeed");

    assert!(out.content.contains("[ok]"));
    assert!(out.content.contains("nightly"));
    assert!(out.content.contains("every 30m"));

    // Verify it was stored.
    let row = storage
        .app_job("nightly")
        .expect("query")
        .expect("event should exist");
    assert_eq!(row.agent, "general");
    assert_eq!(row.prompt, "Run tests");
    assert!(row.enabled, "new events should be enabled by default");
}

#[tokio::test]
async fn test_cron_add_duplicate_fails() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");

    CronAddTool
        .execute(
            json!({"id": "dup", "agent": "general", "schedule": "every 1h", "prompt": "A"}),
            &ctx,
        )
        .await
        .expect("first add");

    let result = CronAddTool
        .execute(
            json!({"id": "dup", "agent": "coder", "schedule": "every 2h", "prompt": "B"}),
            &ctx,
        )
        .await;
    assert!(result.is_err(), "duplicate id should fail");
}

#[tokio::test]
async fn test_cron_add_invalid_schedule() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");

    let result = CronAddTool
        .execute(
            json!({"id": "bad", "agent": "general", "schedule": "nonsense", "prompt": "x"}),
            &ctx,
        )
        .await;
    assert!(result.is_err(), "invalid schedule should fail");
    let error = result.expect_err("refused").to_string();
    let reason = error.strip_prefix("Failed to parse schedule 'nonsense': ");
    assert!(reason.is_some_and(|reason| !reason.is_empty()), "{error}");
}

#[tokio::test]
async fn test_cron_add_missing_param() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");

    let result = CronAddTool
        .execute(
            json!({"id": "x", "agent": "general", "schedule": "every 1h"}),
            &ctx,
        )
        .await;
    assert!(result.is_err(), "missing prompt should fail");
}

// -- cron_list -------------------------------------------------------------

#[tokio::test]
async fn test_cron_list_empty() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");

    let out = CronListTool.execute(json!({}), &ctx).await.expect("list");
    assert!(out.content.contains("No scheduled events"));
    assert_eq!(out.metadata.unwrap()["count"].as_u64(), Some(0));
}

#[tokio::test]
async fn test_cron_list_shows_events() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");

    CronAddTool
        .execute(
            json!({"id": "a", "agent": "general", "schedule": "every 1h", "prompt": "A"}),
            &ctx,
        )
        .await
        .expect("add a");
    CronAddTool
        .execute(
            json!({"id": "b", "agent": "coder", "schedule": "every 2h", "prompt": "B"}),
            &ctx,
        )
        .await
        .expect("add b");

    let out = CronListTool.execute(json!({}), &ctx).await.expect("list");
    assert!(out.content.contains("`a`"));
    assert!(out.content.contains("`b`"));
    assert!(out.content.contains("general"));
    assert!(out.content.contains("coder"));
    assert_eq!(out.metadata.unwrap()["count"].as_u64(), Some(2));
}

// -- cron_remove ------------------���----------------------------------------

#[tokio::test]
async fn test_cron_remove_existing() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");

    CronAddTool
        .execute(
            json!({"id": "rm", "agent": "general", "schedule": "every 1h", "prompt": "x"}),
            &ctx,
        )
        .await
        .expect("add");

    let out = CronRemoveTool
        .execute(json!({"id": "rm"}), &ctx)
        .await
        .expect("remove");
    assert!(out.content.contains("removed"));

    // Verify it's gone.
    assert!(storage.app_job("rm").expect("query").is_none());
}

#[tokio::test]
async fn test_cron_remove_not_found() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");

    let out = CronRemoveTool
        .execute(json!({"id": "nope"}), &ctx)
        .await
        .expect("remove");
    assert!(out.content.contains("not found"));
}

// -- cron_enable / cron_disable ----------------------------------���--------

#[tokio::test]
async fn test_cron_disable_then_enable() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");

    CronAddTool
        .execute(
            json!({"id": "toggle", "agent": "general", "schedule": "every 1h", "prompt": "x"}),
            &ctx,
        )
        .await
        .expect("add");

    // Should start enabled.
    let row = storage.app_job("toggle").expect("q").expect("event");
    assert!(row.enabled);

    // Disable.
    let out = CronDisableTool
        .execute(json!({"id": "toggle"}), &ctx)
        .await
        .expect("disable");
    assert!(out.content.contains("disabled"));
    let row = storage.app_job("toggle").expect("q").expect("event");
    assert!(!row.enabled);

    // Re-enable.
    let out = CronEnableTool
        .execute(json!({"id": "toggle"}), &ctx)
        .await
        .expect("enable");
    assert!(out.content.contains("enabled"));
    let row = storage.app_job("toggle").expect("q").expect("event");
    assert!(row.enabled);
}

#[tokio::test]
async fn test_cron_enable_not_found() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");

    let out = CronEnableTool
        .execute(json!({"id": "ghost"}), &ctx)
        .await
        .expect("enable");
    assert!(out.content.contains("not found"));
}

#[tokio::test]
async fn test_cron_disable_not_found() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");

    let out = CronDisableTool
        .execute(json!({"id": "ghost"}), &ctx)
        .await
        .expect("disable");
    assert!(out.content.contains("not found"));
}

// -- registry registration ------------------------------------------------

#[test]
fn test_cron_tools_registered() {
    let registry = codemason_agent::tool::create_default_registry();
    for name in [
        "cron_add",
        "cron_remove",
        "cron_list",
        "cron_enable",
        "cron_disable",
    ] {
        assert!(
            registry.get(name).is_some(),
            "tool '{name}' should be registered"
        );
    }
}

// -- the session option ---------------------------------------------------

/// `reset_session` is optional and defaults to restarting the run's session.
///
/// The cron dialog and `/cron add` set the same flag, so the tool has to write
/// it too: an agent that schedules a job meant to build on its own earlier
/// findings would otherwise get a session wiped before every run.
#[tokio::test]
async fn test_cron_add_reset_session_defaults_on_and_can_be_turned_off() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");

    // Omitted: the behaviour every event had before the option existed.
    CronAddTool
        .execute(
            json!({
                "id": "plain",
                "agent": "general",
                "schedule": "every 30m",
                "prompt": "Run tests"
            }),
            &ctx,
        )
        .await
        .expect("add should succeed");
    let plain = storage
        .app_job("plain")
        .expect("query")
        .expect("event should exist");
    assert!(
        plain.reset_session,
        "an omitted reset_session restarts the session each run"
    );

    // Named explicitly: each run continues the session its last run left.
    let out = CronAddTool
        .execute(
            json!({
                "id": "digest",
                "agent": "general",
                "schedule": "every 1h",
                "prompt": "Add to the digest",
                "reset_session": false
            }),
            &ctx,
        )
        .await
        .expect("add should succeed");
    let digest = storage
        .app_job("digest")
        .expect("query")
        .expect("event should exist");
    assert!(
        !digest.reset_session,
        "reset_session: false is stored as given"
    );
    assert!(
        out.content.contains("continues its session each run"),
        "the created event says what its runs start from: {}",
        out.content
    );

    // The list reports it, so a run's setting is not only visible at creation.
    let listed = CronListTool.execute(json!({}), &ctx).await.expect("list");
    assert!(
        listed.content.contains("restarts its session each run")
            && listed.content.contains("continues its session each run"),
        "the list names each run's session option: {}",
        listed.content
    );

    // And the schema advertises it, or a model cannot know to set it.
    let schema = CronAddTool.parameters_schema();
    assert_eq!(
        schema["properties"]["reset_session"]["type"].as_str(),
        Some("boolean"),
        "reset_session is declared as a boolean"
    );
    assert!(
        !schema["required"]
            .as_array()
            .expect("required array")
            .iter()
            .any(|v| v.as_str() == Some("reset_session")),
        "reset_session is optional"
    );
}

// -- where a job belongs, and what is refused ------------------------------

#[tokio::test]
async fn a_webhook_or_notification_field_is_refused() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");
    assert_eq!(
        CronAddTool.parameters_schema()["additionalProperties"],
        json!(false)
    );

    for field in ["webhook", "notify"] {
        let mut input =
            json!({"id": "a", "agent": "general", "schedule": "every 1h", "prompt": "A"});
        input[field] = json!("https://example.com/hook");
        let refused = CronAddTool.execute(input, &ctx).await;
        let error = refused.expect_err("an unknown field").to_string();
        assert!(error.contains(&format!("`{field}`")), "{error}");
    }
    assert_eq!(storage.list_app_jobs().expect("read"), []);
}

#[tokio::test]
async fn a_tool_job_runs_in_the_folder_of_its_session() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let folder = crate::test_temp_dir().expect("temp dir");
    std::fs::create_dir(folder.path().join("sub")).expect("sub");
    let mut ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");
    ctx.working_dir = folder.path().join("sub").join("..");

    CronAddTool
        .execute(
            json!({"id": "a", "agent": "general", "schedule": "every 1h", "prompt": "A"}),
            &ctx,
        )
        .await
        .expect("add");

    let job = storage.app_job("a").expect("read").expect("stored");
    let folder = dunce::canonicalize(folder.path()).expect("canonical");
    assert_eq!(job.directory, folder.display().to_string());
}

#[tokio::test]
async fn the_list_shows_no_config_job() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");
    let due = Utc::now();
    storage
        .set_scheduled_timer("config-job", "", "every 1h", due)
        .expect("timer of a config job");
    let run = ScheduledRun::start(
        "run-1".to_string(),
        JobSource::Config,
        "config-job".to_string(),
        WD.to_string(),
        RunTrigger::Schedule,
        "local".to_string(),
    );
    let now_ms = due.timestamp_millis();
    let owner = RunOwner {
        token: "engine",
        now_ms,
        stale_before_ms: now_ms,
    };
    let started = storage.start_scheduled_run(&run, owner);
    assert!(started.expect("run of a config job"));
    CronAddTool
        .execute(
            json!({"id": "a", "agent": "general", "schedule": "every 1h", "prompt": "A"}),
            &ctx,
        )
        .await
        .expect("add");

    let out = CronListTool.execute(json!({}), &ctx).await.expect("list");

    assert!(out.content.contains("`a`"), "{}", out.content);
    assert!(!out.content.contains("config-job"), "{}", out.content);
    assert_eq!(out.metadata.expect("metadata")["count"], json!(1));

    // The other tools answer as for an id that nothing has.
    let tools: [&dyn Tool; 3] = [&CronRemoveTool, &CronEnableTool, &CronDisableTool];
    for tool in tools {
        let mut answers = Vec::new();
        for id in ["config-job", "no-such-job"] {
            let out = tool.execute(json!({ "id": id }), &ctx).await;
            let out = out.expect("an answer");
            assert!(out.content.contains("not found"), "{}", out.content);
            let metadata = out.metadata.expect("metadata").to_string();
            answers.push((out.content.replace(id, "ID"), metadata.replace(id, "ID")));
        }
        assert_eq!(answers[0], answers[1], "{}", tool.name());
    }
    let timer = storage.scheduled_timer("config-job", "").expect("read");
    assert!(timer.is_some_and(|timer| !timer.done));
    let run = storage.get_scheduled_run("run-1").expect("read");
    assert!(run.is_some_and(|run| !run.is_terminal()));
}

#[tokio::test]
async fn an_event_whose_time_has_passed_is_not_enabled() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");
    let input = json!({
        "id": "once", "agent": "general", "schedule": "at 2020-01-01T00:00:00Z", "prompt": "A"
    });
    CronAddTool.execute(input, &ctx).await.expect("add");
    let id = json!({"id": "once"});
    CronDisableTool
        .execute(id.clone(), &ctx)
        .await
        .expect("disable");

    let refused = CronEnableTool.execute(id, &ctx).await;

    let error = refused.expect_err("its time has passed").to_string();
    assert!(error.contains("has passed"), "{error}");
    assert!(!storage.app_job("once").expect("read").expect("it").enabled);
}
