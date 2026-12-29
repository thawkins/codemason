//! Tests for the scheduled job tools (`scheduled_add`, `scheduled_remove`, `scheduled_list`,
//! `scheduled_enable`, `scheduled_disable`).
//!
//! These tools are the counterparts of `/scheduled` and give the LLM
//! direct access to the scheduled jobs via `codemason_storage::Storage`.

use chrono::Utc;
use codemason_agent::event::EventBus;
use codemason_agent::storage::Storage;
use codemason_agent::tool::{Tool, ToolContext, scheduled::*};
use codemason_storage::RunOwner;
use codemason_types::{JobSource, RunTrigger, ScheduledRun};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;

const WD: &str = "/test/project-scheduled";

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
fn test_scheduled_add_identity() {
    let tool = ScheduledAddTool;
    assert_eq!(tool.name(), "scheduled_add");
    assert!(tool.description().contains("schedule"));
    assert_eq!(tool.permission_category(), "scheduled:write");
}

#[test]
fn test_scheduled_remove_identity() {
    let tool = ScheduledRemoveTool;
    assert_eq!(tool.name(), "scheduled_remove");
    assert_eq!(tool.permission_category(), "scheduled:write");
}

#[test]
fn test_scheduled_list_identity() {
    let tool = ScheduledListTool;
    assert_eq!(tool.name(), "scheduled_list");
    assert_eq!(tool.permission_category(), "scheduled:read");
}

#[test]
fn test_scheduled_enable_identity() {
    let tool = ScheduledEnableTool;
    assert_eq!(tool.name(), "scheduled_enable");
    assert_eq!(tool.permission_category(), "scheduled:write");
}

#[test]
fn test_scheduled_disable_identity() {
    let tool = ScheduledDisableTool;
    assert_eq!(tool.name(), "scheduled_disable");
    assert_eq!(tool.permission_category(), "scheduled:write");
}

#[test]
fn test_scheduled_add_schema_requires_all_fields() {
    let schema = ScheduledAddTool.parameters_schema();
    let required = schema["required"].as_array().expect("required array");
    for field in ["id", "agent", "schedule", "prompt"] {
        assert!(
            required.iter().any(|v| v.as_str() == Some(field)),
            "field '{field}' must be required"
        );
    }
}

// -- scheduled_add -------------------------------------------------------------

#[tokio::test]
async fn test_scheduled_add_creates_job() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");

    let out = ScheduledAddTool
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
        .expect("job should exist");
    assert_eq!(agent_and_prompt(&row).0, "general");
    assert_eq!(agent_and_prompt(&row).1, "Run tests");
    assert!(row.enabled, "new jobs should be enabled by default");
}

#[tokio::test]
async fn test_scheduled_add_duplicate_fails() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");

    ScheduledAddTool
        .execute(
            json!({"id": "dup", "agent": "general", "schedule": "every 1h", "prompt": "A"}),
            &ctx,
        )
        .await
        .expect("first add");

    let result = ScheduledAddTool
        .execute(
            json!({"id": "dup", "agent": "coder", "schedule": "every 2h", "prompt": "B"}),
            &ctx,
        )
        .await;
    assert!(result.is_err(), "duplicate id should fail");
}

#[tokio::test]
async fn test_scheduled_add_invalid_schedule() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");

    let result = ScheduledAddTool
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
async fn test_scheduled_add_missing_param() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");

    let result = ScheduledAddTool
        .execute(
            json!({"id": "x", "agent": "general", "schedule": "every 1h"}),
            &ctx,
        )
        .await;
    assert!(result.is_err(), "missing prompt should fail");
}

// -- scheduled_list -------------------------------------------------------------

#[tokio::test]
async fn test_scheduled_list_empty() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");

    let out = ScheduledListTool
        .execute(json!({}), &ctx)
        .await
        .expect("list");
    assert!(out.content.contains("No scheduled jobs"));
    assert_eq!(out.metadata.unwrap()["count"].as_u64(), Some(0));
}

#[tokio::test]
async fn test_scheduled_list_shows_jobs() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");

    ScheduledAddTool
        .execute(
            json!({"id": "a", "agent": "general", "schedule": "every 1h", "prompt": "A"}),
            &ctx,
        )
        .await
        .expect("add a");
    ScheduledAddTool
        .execute(
            json!({"id": "b", "agent": "coder", "schedule": "every 2h", "prompt": "B"}),
            &ctx,
        )
        .await
        .expect("add b");

    let out = ScheduledListTool
        .execute(json!({}), &ctx)
        .await
        .expect("list");
    assert!(out.content.contains("`a`"));
    assert!(out.content.contains("`b`"));
    assert!(out.content.contains("general"));
    assert!(out.content.contains("coder"));
    assert_eq!(out.metadata.unwrap()["count"].as_u64(), Some(2));
}

// -- scheduled_remove ----------------------------------------------------

#[tokio::test]
async fn test_scheduled_remove_existing() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");

    ScheduledAddTool
        .execute(
            json!({"id": "rm", "agent": "general", "schedule": "every 1h", "prompt": "x"}),
            &ctx,
        )
        .await
        .expect("add");

    let out = ScheduledRemoveTool
        .execute(json!({"id": "rm"}), &ctx)
        .await
        .expect("remove");
    assert!(out.content.contains("removed"));

    // Verify it's gone.
    assert!(storage.app_job("rm").expect("query").is_none());
}

#[tokio::test]
async fn test_scheduled_remove_not_found() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");

    let out = ScheduledRemoveTool
        .execute(json!({"id": "nope"}), &ctx)
        .await
        .expect("remove");
    assert!(out.content.contains("not found"));
}

// -- scheduled_enable / scheduled_disable --------------------------------

#[tokio::test]
async fn test_scheduled_disable_then_enable() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");

    ScheduledAddTool
        .execute(
            json!({"id": "toggle", "agent": "general", "schedule": "every 1h", "prompt": "x"}),
            &ctx,
        )
        .await
        .expect("add");

    // Should start enabled.
    let row = storage.app_job("toggle").expect("q").expect("job");
    assert!(row.enabled);

    // Disable.
    let out = ScheduledDisableTool
        .execute(json!({"id": "toggle"}), &ctx)
        .await
        .expect("disable");
    assert!(out.content.contains("disabled"));
    let row = storage.app_job("toggle").expect("q").expect("job");
    assert!(!row.enabled);

    // Re-enable.
    let out = ScheduledEnableTool
        .execute(json!({"id": "toggle"}), &ctx)
        .await
        .expect("enable");
    assert!(out.content.contains("enabled"));
    let row = storage.app_job("toggle").expect("q").expect("job");
    assert!(row.enabled);
}

#[tokio::test]
async fn test_scheduled_enable_not_found() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");

    let out = ScheduledEnableTool
        .execute(json!({"id": "ghost"}), &ctx)
        .await
        .expect("enable");
    assert!(out.content.contains("not found"));
}

#[tokio::test]
async fn test_scheduled_disable_not_found() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");

    let out = ScheduledDisableTool
        .execute(json!({"id": "ghost"}), &ctx)
        .await
        .expect("disable");
    assert!(out.content.contains("not found"));
}

// -- registry registration ------------------------------------------------

#[test]
fn the_tools_have_the_new_names_and_permissions() {
    let registry = codemason_agent::tool::create_default_registry();
    for (name, category) in [
        ("scheduled_add", "scheduled:write"),
        ("scheduled_remove", "scheduled:write"),
        ("scheduled_list", "scheduled:read"),
        ("scheduled_enable", "scheduled:write"),
        ("scheduled_disable", "scheduled:write"),
    ] {
        let tool = registry.get(name);
        let tool = tool.unwrap_or_else(|| panic!("tool '{name}' should be registered"));
        assert_eq!(tool.permission_category(), category, "{name}");
    }
    let mut old = registry.list();
    old.retain(|name| name.starts_with("cron_")); // old-name-ok: proves that the tools are gone
    assert!(old.is_empty(), "{old:?}");
}

// -- the session option ---------------------------------------------------

/// `reset_session` is optional and defaults to restarting the run's session.
///
/// The Scheduled dialog and `/scheduled add` set the same flag, so the tool has to write
/// it too: an agent that schedules a job meant to build on its own earlier
/// findings would otherwise get a session wiped before every run.
#[tokio::test]
async fn test_scheduled_add_reset_session_defaults_on_and_can_be_turned_off() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");

    // Omitted: the behaviour every job had before the option existed.
    ScheduledAddTool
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
        .expect("job should exist");
    assert!(
        plain.reset_session,
        "an omitted reset_session restarts the session each run"
    );

    // Named explicitly: each run continues the session its last run left.
    let out = ScheduledAddTool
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
        .expect("job should exist");
    assert!(
        !digest.reset_session,
        "reset_session: false is stored as given"
    );
    assert!(
        out.content.contains("continues its session each run"),
        "the created job says what its runs start from: {}",
        out.content
    );

    // The list reports it, so a run's setting is not only visible at creation.
    let listed = ScheduledListTool
        .execute(json!({}), &ctx)
        .await
        .expect("list");
    assert!(
        listed.content.contains("restarts its session each run")
            && listed.content.contains("continues its session each run"),
        "the list names each run's session option: {}",
        listed.content
    );

    // And the schema advertises it, or a model cannot know to set it.
    let schema = ScheduledAddTool.parameters_schema();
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
async fn add_refuses_a_field_only_config_jobs_have() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");
    assert_eq!(
        ScheduledAddTool.parameters_schema()["additionalProperties"],
        json!(false)
    );

    for (field, value) in [
        ("webhook", json!("https://example.com/hook")),
        ("webhook_secret_env", json!("HOOK_SECRET")),
        ("notify", json!([])),
        ("dispatch", json!("steer")),
        ("backend", json!("local")),
    ] {
        let mut input =
            json!({"id": "a", "agent": "general", "schedule": "every 1h", "prompt": "A"});
        input[field] = value;
        let refused = ScheduledAddTool.execute(input, &ctx).await;
        let error = refused.expect_err("an unknown field").to_string();
        assert!(error.contains(&format!("`{field}`")), "{error}");
        assert_eq!(storage.list_app_jobs().expect("read"), [], "{field}");
    }
}

#[tokio::test]
async fn a_tool_job_runs_in_the_folder_of_its_session() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let folder = crate::test_temp_dir().expect("temp dir");
    std::fs::create_dir(folder.path().join("sub")).expect("sub");
    let mut ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");
    ctx.working_dir = folder.path().join("sub").join("..");

    ScheduledAddTool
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
    ScheduledAddTool
        .execute(
            json!({"id": "a", "agent": "general", "schedule": "every 1h", "prompt": "A"}),
            &ctx,
        )
        .await
        .expect("add");

    let out = ScheduledListTool
        .execute(json!({}), &ctx)
        .await
        .expect("list");

    assert!(out.content.contains("`a`"), "{}", out.content);
    assert!(!out.content.contains("config-job"), "{}", out.content);
    assert_eq!(out.metadata.expect("metadata")["count"], json!(1));

    // The other tools answer as for an id that nothing has.
    let tools: [&dyn Tool; 3] = [
        &ScheduledRemoveTool,
        &ScheduledEnableTool,
        &ScheduledDisableTool,
    ];
    for tool in tools {
        let mut answers = Vec::new();
        for id in ["no-such-job", "config-job", "config:config-job"] {
            let out = tool.execute(json!({ "id": id }), &ctx).await;
            let out = out.expect("an answer");
            assert!(out.content.contains("not found"), "{}", out.content);
            let metadata = out.metadata.expect("metadata").to_string();
            answers.push((out.content.replace(id, "ID"), metadata.replace(id, "ID")));
        }
        for answer in &answers[1..] {
            assert_eq!(*answer, answers[0], "{}", tool.name());
        }
    }
    let timer = storage.scheduled_timer("config-job", "").expect("read");
    assert!(timer.is_some_and(|timer| !timer.done));
    let run = storage.get_scheduled_run("run-1").expect("read");
    assert!(run.is_some_and(|run| !run.is_terminal()));
}

#[tokio::test]
async fn a_job_whose_time_has_passed_is_not_enabled() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");
    let input = json!({
        "id": "once", "agent": "general", "schedule": "at 2020-01-01T00:00:00Z", "prompt": "A"
    });
    ScheduledAddTool.execute(input, &ctx).await.expect("add");
    let id = json!({"id": "once"});
    ScheduledDisableTool
        .execute(id.clone(), &ctx)
        .await
        .expect("disable");

    let refused = ScheduledEnableTool.execute(id, &ctx).await;

    let error = refused.expect_err("its time has passed").to_string();
    assert!(error.contains("has passed"), "{error}");
    assert!(!storage.app_job("once").expect("read").expect("it").enabled);
}

#[tokio::test]
async fn the_list_tells_of_a_damaged_job() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");
    for id in ["broken", "tides"] {
        let input = json!({"id": id, "agent": "general", "schedule": "every 1h", "prompt": "A"});
        ScheduledAddTool.execute(input, &ctx).await.expect("add");
    }
    storage
        .conn_lock_for_test()
        .expect("connection")
        .execute_batch("UPDATE scheduled_jobs SET next_due = 'never' WHERE id = 'broken'")
        .expect("damage the row");

    let listed = ScheduledListTool.execute(json!({}), &ctx).await;
    let text = listed.expect("list").content;

    assert!(text.contains("| `tides` |"), "{text}");
    assert!(text.contains("`broken` cannot be read"), "{text}");
}

#[tokio::test]
async fn scheduled_list_names_the_workflow_of_a_job() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");
    let folder = crate::test_temp_dir().expect("tempdir");
    let new = codemason_agent::scheduled::NewAppWorkflow {
        id: "tides",
        schedule: "every 1h",
        folder: folder.path(),
        workflow: codemason_types::JobWorkflow {
            name: "nightly".to_string(),
            inputs: std::collections::BTreeMap::new(),
        },
    };
    codemason_agent::scheduled::add_app_workflow(&storage, &new, chrono::Utc::now())
        .expect("add the job");

    let out = ScheduledListTool
        .execute(json!({}), &ctx)
        .await
        .expect("list");

    assert!(out.content.contains("Workflow: nightly"), "{}", out.content);
    assert!(!out.content.contains("workflow:nightly"), "{}", out.content);
    assert!(
        !out.content.contains("\"\""),
        "no empty prompt: {}",
        out.content
    );
}

/// Stores the job `id` that runs the workflow `nightly`, as a person does.
fn add_workflow_job(storage: &Storage, id: &str) {
    let folder = crate::test_temp_dir().expect("tempdir");
    let new = codemason_agent::scheduled::NewAppWorkflow {
        id,
        schedule: "every 1h",
        folder: folder.path(),
        workflow: codemason_types::JobWorkflow {
            name: "nightly".to_string(),
            inputs: std::collections::BTreeMap::new(),
        },
    };
    let added = codemason_agent::scheduled::add_app_workflow(storage, &new, Utc::now());
    added.expect("add the job");
}

/// Only a person agrees to the commands of a workflow.
#[tokio::test]
async fn an_agent_cannot_make_or_enable_one() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");
    let given = [
        json!({ "workflow": "nightly" }),
        json!({ "workflow": "nightly", "inputs": { "issue": "7" } }),
        json!({ "workflow_inputs": "{}" }),
    ];
    for extra in given {
        let mut input = json!({
            "id": "tides", "agent": "general", "schedule": "every 1h", "prompt": "p",
        });
        for (name, value) in extra.as_object().expect("fields") {
            input[name] = value.clone();
        }
        let refused = ScheduledAddTool.execute(input, &ctx).await;
        assert!(refused.is_err(), "{extra}");
        assert_eq!(storage.list_app_jobs().expect("jobs"), []);
    }
    // The name that an older version reads for a workflow job is only an agent.
    let input = json!({
        "id": "faked", "agent": "workflow:nightly", "schedule": "every 1h", "prompt": "p",
    });
    ScheduledAddTool.execute(input, &ctx).await.expect("add");
    let faked = storage.app_job("faked").expect("read").expect("the job");
    assert_eq!(agent_and_prompt(&faked), ("workflow:nightly", "p"));

    add_workflow_job(&storage, "tides");
    let paused = storage.set_app_job_enabled("tides", false, None);
    assert!(paused.expect("pause"));
    for id in ["tides", " tides "] {
        let refused = ScheduledEnableTool
            .execute(json!({ "id": id }), &ctx)
            .await
            .expect_err("refused")
            .to_string();
        assert!(refused.contains("runs a workflow"), "{refused}");
        assert!(refused.contains("/scheduled enable tides"), "{refused}");
        let job = storage.app_job("tides").expect("read").expect("the job");
        assert!(!job.enabled);
    }
}

#[tokio::test]
async fn an_agent_can_list_pause_and_remove_one() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(Arc::clone(&storage), "sess-1");
    add_workflow_job(&storage, "tides");

    let list = ScheduledListTool.execute(json!({}), &ctx).await;
    let list = list.expect("list").content;
    assert!(list.contains("`tides` | `Workflow: nightly`"), "{list}");

    let id = json!({ "id": "tides" });
    let paused = ScheduledDisableTool.execute(id.clone(), &ctx).await;
    paused.expect("pause");
    let job = storage.app_job("tides").expect("read").expect("the job");
    assert!(!job.enabled);

    let removed = ScheduledRemoveTool.execute(id, &ctx).await;
    removed.expect("remove");
    assert_eq!(storage.list_app_jobs().expect("jobs"), []);
}

/// The agent and prompt of the stored agent job `job`.
fn agent_and_prompt(job: &codemason_types::AppJob) -> (&str, &str) {
    match &job.work {
        codemason_types::JobWork::Agent { agent, prompt } => (agent, prompt),
        codemason_types::JobWork::Workflow(_) => panic!("a workflow job"),
    }
}
