//! Tests for the `/scheduled add` slash command positional parameter parsing.
//!
//! Verifies the positional form: `/scheduled add <name> <agent> <schedule> "<prompt>"`.
use std::sync::Arc;

use codemason_agent::{
    agent,
    event::EventBus,
    permission::PermissionChecker,
    provider,
    session::{SessionManager, processor::SessionProcessor},
    storage::Storage,
    tool,
};
use codemason_app_core::app::App;
use codemason_app_core::status_text;

/// Build an [`App`] backed by an in-memory database.
fn make_app() -> App {
    codemason_app_core::app::use_scratch_log_root_for_tests();
    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    make_app_with_storage(storage)
}

#[allow(clippy::type_complexity)]
fn make_app_with_storage(storage: Arc<Storage>) -> App {
    let event_bus = Arc::new(EventBus::default());
    let provider_registry = Arc::new(provider::create_default_registry());
    let tool_registry = Arc::new(tool::create_default_registry());
    let permission_checker = Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![])));
    let session_manager = Arc::new(SessionManager::new(storage.clone(), event_bus.clone()));
    let session_processor = Arc::new(SessionProcessor {
        session_manager,
        provider_registry: provider_registry.clone(),
        tool_registry,
        permission_checker,
        event_bus: event_bus.clone(),
        agent_manager: std::sync::OnceLock::new(),
        bg_service: std::sync::OnceLock::new(),
        team_managers: Default::default(),
        mcp_client: std::sync::OnceLock::new(),
        mcp_launch: Default::default(),
        connector_session: tokio::sync::RwLock::new(None),
        connector_statuses: tokio::sync::RwLock::new(None),
        code_index: std::sync::OnceLock::new(),
        project_code_indexes: Default::default(),
        project_tool_registries: Default::default(),
        plugin_hosts: Default::default(),
        mcp_notifications: Default::default(),
        extraction_engine: std::sync::OnceLock::new(),
        stream_config: codemason_agent::StreamConfig::default(),
        active_spec: tokio::sync::RwLock::new(None),
        spec_manager: std::sync::OnceLock::new(),
        cached_tool_definitions: parking_lot::RwLock::new(None),
        cached_tool_names: parking_lot::RwLock::new(None),
        cached_tool_definition_bytes: parking_lot::RwLock::new(None),
        llm_client_cache: parking_lot::RwLock::new(std::collections::HashMap::new()),
        cached_config: parking_lot::Mutex::new(None),
        team_context_cache: std::sync::Arc::new(parking_lot::RwLock::new(
            std::collections::HashMap::new(),
        )),
        tool_repeat_guard: std::sync::Arc::new(parking_lot::Mutex::new(
            std::collections::HashMap::new(),
        )),
        auto_approve: false,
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
    let agent_info =
        agent::resolve_agent("general", &Default::default()).expect("resolve general agent");

    App::new(
        event_bus,
        storage,
        provider_registry,
        session_processor,
        Arc::unwrap_or_clone(agent_info),
        false,
        std::path::PathBuf::new(),
    )
}

/// Return the text of the last assistant message appended to the app.
fn last_text(app: &App) -> String {
    app.session.messages.last().unwrap().text_content()
}

#[tokio::test]
async fn test_scheduled_add_with_named_id_every_repeat() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.execute_slash_command("/scheduled add nightly general every 30m \"Run tests\"")
        .await;
    assert_eq!(app.status, status_text::SCHEDULED_ADDED);
    let out = last_text(&app);
    assert!(out.contains("`nightly`"), "ID should be nightly: {out}");
    assert!(out.contains("`general`"), "agent should be general: {out}");
    assert!(out.contains("Run tests"), "prompt should be present: {out}");
    // Stored job uses the name as id.
    let row = app
        .storage
        .app_job("nightly")
        .expect("query")
        .expect("job should exist");
    assert_eq!(agent_and_prompt(&row).0, "general");
    assert_eq!(agent_and_prompt(&row).1, "Run tests");
}

#[tokio::test]
async fn test_scheduled_add_with_named_id_from_repeat() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.execute_slash_command(
        "/scheduled add morning general from 2025-01-15T09:00:00Z every 30m \"Run tests\"",
    )
    .await;
    assert_eq!(app.status, status_text::SCHEDULED_ADDED);
    let out = last_text(&app);
    assert!(out.contains("`morning`"), "ID should be morning: {out}");
    assert!(out.contains("2025-01-15T09:00:00Z"), "schedule: {out}");
    let row = app
        .storage
        .app_job("morning")
        .expect("query")
        .expect("job should exist");
    assert_eq!(row.schedule, "from 2025-01-15T09:00:00Z every 30m");
}

#[tokio::test]
async fn test_scheduled_add_missing_name_shows_usage() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    // No name - prompt is quoted, so before_prompt has at most 1 token.
    app.execute_slash_command("/scheduled add general \"Run tests\"")
        .await;
    assert_eq!(app.status, status_text::SCHEDULED_ADD_NO_AGENT);
    let out = last_text(&app);
    assert!(
        out.contains("Missing agent and schedule expression"),
        "msg: {out}"
    );
}

#[tokio::test]
async fn test_scheduled_add_missing_schedule_shows_usage() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.execute_slash_command("/scheduled add nightly general \"Run tests\"")
        .await;
    assert_eq!(app.status, status_text::SCHEDULED_ADD_NO_SCHEDULE);
    let out = last_text(&app);
    assert!(out.contains("Missing schedule expression"), "msg: {out}");
}

#[tokio::test]
async fn test_scheduled_add_missing_prompt_shows_usage() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.execute_slash_command("/scheduled add nightly general every 30m Run tests")
        .await;
    assert_eq!(app.status, status_text::SCHEDULED_ADD_NO_PROMPT);
    let out = last_text(&app);
    assert!(
        out.contains("prompt must be enclosed in double quotes"),
        "msg: {out}"
    );
}

#[tokio::test]
async fn test_scheduled_add_empty_shows_usage() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.execute_slash_command("/scheduled add").await;
    assert_eq!(app.status, status_text::scheduled_usage("add"));
    let out = last_text(&app);
    assert!(
        out.contains("Usage: `/scheduled add <name> <agent> <schedule>"),
        "msg: {out}"
    );
}

#[tokio::test]
async fn test_scheduled_add_uses_the_name_as_id_not_autogenerated() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.execute_slash_command("/scheduled add myid general every 1h \"hello\"")
        .await;
    let out = last_text(&app);
    // The ID must be exactly the supplied name, not one made from the session.
    assert!(out.contains("`myid`"), "ID should be myid: {out}");
    assert!(
        !out.contains("cron-"), // old-name-ok: the prefix of the old made-up ids
        "ID should not be auto-generated: {out}"
    );
}

#[tokio::test]
async fn test_scheduled_help_shows_positional_params() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.execute_slash_command("/scheduled help").await;
    assert_eq!(app.status, status_text::SCHEDULED_HELP);
    let out = last_text(&app);
    assert!(
        out.contains("`add` parameters (positional)"),
        "help table: {out}"
    );
    assert!(
        out.contains("`name` | Sets the id of the job"),
        "help table: {out}"
    );
}

#[tokio::test]
async fn test_scheduled_add_natural_time_5pm() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.execute_slash_command("/scheduled add evening general at 5pm \"Run tests\"")
        .await;
    assert_eq!(app.status, status_text::SCHEDULED_ADDED);
    let out = last_text(&app);
    assert!(out.contains("`evening`"), "ID should be evening: {out}");
    let row = app
        .storage
        .app_job("evening")
        .expect("query")
        .expect("job should exist");
    assert_eq!(row.schedule, "at 5pm");
}

#[tokio::test]
async fn test_scheduled_add_natural_time_5_30pm() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.execute_slash_command("/scheduled add evening general at 5:30pm \"Run tests\"")
        .await;
    assert_eq!(app.status, status_text::SCHEDULED_ADDED);
    let out = last_text(&app);
    assert!(out.contains("`evening`"), "ID should be evening: {out}");
    let row = app
        .storage
        .app_job("evening")
        .expect("query")
        .expect("job should exist");
    assert_eq!(row.schedule, "at 5:30pm");
}

#[tokio::test]
async fn test_scheduled_add_natural_time_24_hour() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.execute_slash_command("/scheduled add evening general at 17:00 \"Run tests\"")
        .await;
    assert_eq!(app.status, status_text::SCHEDULED_ADDED);
    let row = app
        .storage
        .app_job("evening")
        .expect("query")
        .expect("job should exist");
    assert_eq!(row.schedule, "at 17:00");
}

#[tokio::test]
async fn test_scheduled_add_natural_time_from_5pm_every_1h() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.execute_slash_command("/scheduled add evening general from 5pm every 1h \"Run tests\"")
        .await;
    assert_eq!(app.status, status_text::SCHEDULED_ADDED);
    let out = last_text(&app);
    assert!(out.contains("`evening`"), "ID should be evening: {out}");
    let row = app
        .storage
        .app_job("evening")
        .expect("query")
        .expect("job should exist");
    assert_eq!(row.schedule, "from 5pm every 1h");
}

#[tokio::test]
async fn test_scheduled_add_natural_time_5pm_tomorrow() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.execute_slash_command("/scheduled add evening general at 5pm tomorrow \"Run tests\"")
        .await;
    assert_eq!(app.status, status_text::SCHEDULED_ADDED);
    let row = app
        .storage
        .app_job("evening")
        .expect("query")
        .expect("job should exist");
    assert_eq!(row.schedule, "at 5pm tomorrow");
}

#[tokio::test]
async fn test_scheduled_add_natural_time_invalid_time() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.execute_slash_command("/scheduled add evening general at 13pm \"Run tests\"")
        .await;
    assert_eq!(app.status, status_text::SCHEDULED_ADD_PARSE_ERROR);
    let out = last_text(&app);
    assert!(
        out.contains("Failed to parse schedule"),
        "should show parse error: {out}"
    );
}

#[tokio::test]
async fn test_scheduled_help_shows_natural_language_timestamps() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.execute_slash_command("/scheduled help").await;
    assert_eq!(app.status, status_text::SCHEDULED_HELP);
    let out = last_text(&app);
    assert!(
        out.contains("natural-language shortcuts"),
        "help should mention natural-language shortcuts: {out}"
    );
}
#[tokio::test]
async fn test_scheduled_detail_shows_full_prompt() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    let long_prompt =
        "This is a very long prompt that exceeds the 40 character preview limit used by list.";
    app.execute_slash_command(&format!(
        "/scheduled add nightly general every 30m \"{long_prompt}\""
    ))
    .await;
    assert_eq!(app.status, status_text::SCHEDULED_ADDED);

    app.execute_slash_command("/scheduled detail nightly").await;
    assert_eq!(app.status, status_text::SCHEDULED_DETAIL);
    let out = last_text(&app);
    assert!(out.contains("`nightly`"), "should show ID: {out}");
    assert!(out.contains("`general`"), "should show agent: {out}");
    assert!(out.contains("every 30m"), "should show schedule: {out}");
    // The full prompt must appear, not a truncated preview.
    assert!(
        out.contains(long_prompt),
        "should contain the full untruncated prompt: {out}"
    );
    assert!(
        !out.contains("…"),
        "should not contain truncation marker: {out}"
    );
}

#[tokio::test]
async fn test_scheduled_detail_not_found() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.execute_slash_command("/scheduled detail nonexistent")
        .await;
    assert_eq!(app.status, status_text::scheduled_refused("detail"));
    let out = last_text(&app);
    assert!(out.contains("no scheduled job `nonexistent`"), "{out}");
}

#[tokio::test]
async fn test_scheduled_detail_no_id_shows_usage() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.execute_slash_command("/scheduled detail").await;
    assert_eq!(app.status, status_text::scheduled_usage("detail"));
    let out = last_text(&app);
    assert!(
        out.contains("Usage: `/scheduled detail <id>`"),
        "should show usage: {out}"
    );
}

#[tokio::test]
async fn test_scheduled_help_lists_detail_subcommand() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.execute_slash_command("/scheduled help").await;
    let out = last_text(&app);
    assert!(
        out.contains("`detail`"),
        "help should list the detail sub-command: {out}"
    );
    assert!(
        out.contains("/scheduled detail <id>"),
        "help should show detail usage: {out}"
    );
}

#[tokio::test]
async fn test_scheduled_disable_then_enable() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.execute_slash_command("/scheduled add nightly general every 30m \"Run tests\"")
        .await;
    assert_eq!(app.status, status_text::SCHEDULED_ADDED);

    // Should start enabled.
    let row = app
        .storage
        .app_job("nightly")
        .expect("query")
        .expect("job should exist");
    assert!(row.enabled, "new job should be enabled by default");

    // Disable it.
    app.execute_slash_command("/scheduled disable nightly")
        .await;
    assert_eq!(app.status, status_text::SCHEDULED_DISABLED);
    let out = last_text(&app);
    assert!(out.contains("`nightly` paused"), "should say paused: {out}");
    let row = app
        .storage
        .app_job("nightly")
        .expect("query")
        .expect("job should exist");
    assert!(
        !row.enabled,
        "job should be disabled after /scheduled disable"
    );

    // Re-enable it.
    app.execute_slash_command("/scheduled enable nightly").await;
    assert_eq!(app.status, status_text::SCHEDULED_ENABLED);
    let out = last_text(&app);
    assert!(
        out.contains("`nightly` resumed"),
        "should say resumed: {out}"
    );
    let row = app
        .storage
        .app_job("nightly")
        .expect("query")
        .expect("job should exist");
    assert!(row.enabled, "job should be enabled after /scheduled enable");
}

#[tokio::test]
async fn test_scheduled_enable_not_found() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.execute_slash_command("/scheduled enable nonexistent")
        .await;
    assert_eq!(app.status, status_text::scheduled_refused("enable"));
    let out = last_text(&app);
    assert!(out.contains("no scheduled job `nonexistent`"), "{out}");
}

#[tokio::test]
async fn test_scheduled_disable_no_id_shows_usage() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.execute_slash_command("/scheduled disable").await;
    assert_eq!(app.status, status_text::scheduled_usage("disable"));
    let out = last_text(&app);
    assert!(
        out.contains("Usage: `/scheduled disable <id>`"),
        "should show usage: {out}"
    );
}

#[tokio::test]
async fn test_scheduled_enable_no_id_shows_usage() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.execute_slash_command("/scheduled enable").await;
    assert_eq!(app.status, status_text::scheduled_usage("enable"));
    let out = last_text(&app);
    assert!(
        out.contains("Usage: `/scheduled enable <id>`"),
        "should show usage: {out}"
    );
}

#[tokio::test]
async fn test_scheduled_help_lists_enable_disable() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.execute_slash_command("/scheduled help").await;
    let out = last_text(&app);
    assert!(
        out.contains("`enable`"),
        "help should list the enable sub-command: {out}"
    );
    assert!(
        out.contains("/scheduled enable <id>"),
        "help should show enable usage: {out}"
    );
    assert!(
        out.contains("`disable`"),
        "help should list the disable sub-command: {out}"
    );
    assert!(
        out.contains("/scheduled disable <id>"),
        "help should show disable usage: {out}"
    );
}

/// A run created without the flag restarts its session before each run.
///
/// This is what every schedule did before the option existed, so it is the
/// default a typed command and a stored row must both keep.
#[tokio::test]
async fn test_scheduled_add_restarts_its_session_by_default() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.execute_slash_command("/scheduled add nightly general every 30m \"Run tests\"")
        .await;
    assert_eq!(app.status, status_text::SCHEDULED_ADDED);
    let row = app
        .storage
        .app_job("nightly")
        .expect("query")
        .expect("job should exist");
    assert!(
        row.reset_session,
        "a run created without --keep-session restarts its session each run"
    );
    let out = last_text(&app);
    assert!(
        out.contains("restarts its session each run"),
        "the created run says what its runs start from: {out}"
    );
}

/// `--keep-session` stores the other choice: each run continues the history its
/// last run left.
#[tokio::test]
async fn test_scheduled_add_keep_session_flag_keeps_the_history() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.execute_slash_command(
        "/scheduled add --keep-session digest general every 1h \"Summarise\"",
    )
    .await;
    assert_eq!(app.status, status_text::SCHEDULED_ADDED);
    let row = app
        .storage
        .app_job("digest")
        .expect("query")
        .expect("job should exist");
    assert!(
        !row.reset_session,
        "--keep-session stores reset_session = false"
    );
    // The flag is an option, not a position: the name, the agent and the
    // schedule are still read from the words around it, and it is not the name.
    assert_eq!(agent_and_prompt(&row).0, "general");
    assert_eq!(row.schedule, "every 1h");
    assert_eq!(agent_and_prompt(&row).1, "Summarise");
    let out = last_text(&app);
    assert!(
        out.contains("continues its session each run"),
        "the created run says its runs continue the history: {out}"
    );
}

/// The flag may sit anywhere among the words before the prompt.
#[tokio::test]
async fn test_scheduled_add_keep_session_flag_is_read_between_the_positions() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.execute_slash_command(
        "/scheduled add digest general --keep-session every 1h \"Summarise\"",
    )
    .await;
    assert_eq!(
        app.status,
        status_text::SCHEDULED_ADDED,
        "the flag between the agent and the schedule is still a flag: {}",
        last_text(&app)
    );
    let row = app
        .storage
        .app_job("digest")
        .expect("query")
        .expect("job should exist");
    assert!(!row.reset_session, "the flag was read wherever it sat");
    assert_eq!(row.schedule, "every 1h");
}

/// The agent and prompt of the stored agent job `job`.
fn agent_and_prompt(job: &codemason_types::AppJob) -> (&str, &str) {
    match &job.work {
        codemason_types::JobWork::Agent { agent, prompt } => (agent, prompt),
        codemason_types::JobWork::Workflow(_) => panic!("a workflow job"),
    }
}
