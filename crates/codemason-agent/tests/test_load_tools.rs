//! Tests for the `load_tools` meta-tool (spec `metatoolspec` FR-006, FR-010,
//! FR-019).
//!
//! Covers the closed parameter set, the bundle expansion appended in
//! registry-name order, loading a single tool, the `already loaded` no-op, and
//! the refusals: unknown tool or bundle, a tool withheld by the checkout's forge
//! filter or the session's own filters, and an alias spelling resolving onto a
//! withheld tool - each leaving the adopted set untouched.

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use codemason_agent::event::EventBus;
use codemason_agent::llm::ToolDefinition;
use codemason_agent::tool::lazy_load::{AdoptedSet, AdoptedStatus, EpochReason, ToolCatalogue};
use codemason_agent::tool::load_tools::{
    LoadToolsTool, REASON_INVALID_ARGUMENTS, REASON_LAZY_LOAD_INACTIVE, REASON_UNKNOWN_BUNDLE,
    REASON_UNKNOWN_TOOL, REASON_WITHHELD,
};
use codemason_agent::tool::{Tool, ToolContext, ToolRegistry, create_default_registry};
use codemason_config::Config;
use serde_json::{Value, json};

/// The session id the tests install their adopted set under.
const SESSION: &str = "load-tools-session";

/// The registry's definitions, optionally without the names `withheld` drops,
/// standing in for the array the session's filters allow.
fn definitions_without(withheld: &[&str]) -> Arc<Vec<ToolDefinition>> {
    let mut defs: Vec<ToolDefinition> = create_default_registry()
        .definitions()
        .iter()
        .filter(|definition| !withheld.contains(&definition.name.as_str()))
        .cloned()
        .collect();
    defs.sort_by(|a, b| a.name.cmp(&b.name));
    Arc::new(defs)
}

/// An adopted set over the default registry whose advertisable definitions are
/// the registry's minus `withheld`.
fn adopted_set(withheld: &[&str]) -> AdoptedSet {
    let registry = create_default_registry();
    AdoptedSet::new(
        1,
        EpochReason::SessionStart,
        definitions_without(withheld),
        Arc::new(ToolCatalogue::build(&registry)),
        &[],
        &[],
    )
}

/// A `ToolContext` over `registry` for [`SESSION`].
fn ctx_for_registry(
    registry: Arc<ToolRegistry>,
    working_dir: PathBuf,
    config: Option<Config>,
) -> ToolContext {
    ToolContext {
        session_id: SESSION.to_string(),
        working_dir,
        event_bus: Arc::new(EventBus::new(16)),
        storage: None,
        agent_manager: None,
        active_model: None,
        provider_registry: None,
        team_context: None,
        team_manager: None,
        code_index: None,
        bg_service: None,
        spec_manager: None,
        active_spec_id: None,
        config: config.map(Arc::new),
        allowed_roots: Vec::new(),
        read_timestamps: Arc::new(std::sync::RwLock::new(std::collections::HashMap::new())),
        cached_team_dir: Arc::new(std::sync::Mutex::new(None)),
        agent_role: codemason_agent::agent::AgentRole::Standard,
        user_input_pending: None,
        permission_checker: None,
        canonical_cache: Arc::new(codemason_tools_core::CanonicalPathCache::new()),
        tool_registry: registry,
    }
}

/// A temp directory that is not a git checkout (no forge).
fn plain_dir() -> PathBuf {
    crate::test_temp_dir().expect("tempdir").keep()
}

/// A git checkout whose `origin` remote is on `host` (a GitLab or GitHub URL),
/// so the forge filter resolves to that hosting system.
fn checkout_on(url: &str) -> PathBuf {
    let dir = crate::test_temp_dir().expect("tempdir").keep();
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .current_dir(&dir)
            .args(args)
            .status()
            .expect("spawn git");
        assert!(status.success(), "git {args:?} failed");
    };
    git(&["init", "-q"]);
    git(&["remote", "add", "origin", url]);
    dir
}

/// Run `load_tools` over a fresh adopted set in `working_dir`.
async fn run(
    input: Value,
    working_dir: PathBuf,
) -> (
    anyhow::Result<codemason_agent::tool::ToolOutput>,
    AdoptedSet,
) {
    let registry = Arc::new(create_default_registry());
    let set = adopted_set(&[]);
    registry.adopted_sets().install(SESSION, set.clone());
    let ctx = ctx_for_registry(registry, working_dir, None);
    let result = LoadToolsTool.execute(input, &ctx).await;
    (result, set)
}

/// The names of the catalogue's git bundle, sorted.
fn git_bundle() -> Vec<String> {
    let registry = create_default_registry();
    let catalogue = ToolCatalogue::build(&registry);
    catalogue.get("git").expect("git bundle").tools.clone()
}

// ---------------------------------------------------------------------------
// Schema and parameters
// ---------------------------------------------------------------------------

#[test]
fn test_load_tools_schema_is_a_closed_parameter_set() {
    let tool = LoadToolsTool;
    assert_eq!(tool.name(), "load_tools");
    assert_eq!(tool.permission_category(), "none");

    let schema = tool.parameters_schema();
    assert_eq!(schema["additionalProperties"], json!(false));
    assert_eq!(schema["properties"]["tools"]["type"], json!("array"));
    assert_eq!(schema["properties"]["bundles"]["type"], json!("array"));
    assert!(schema.get("required").is_none(), "both arrays are optional");
    assert!(
        tool.description().contains("tools") && tool.description().contains("bundles"),
        "the description names every property"
    );
}

#[test]
fn test_load_tools_is_registered_in_the_default_registry() {
    let registry = create_default_registry();
    assert!(
        registry.get("load_tools").is_some(),
        "load_tools must be registered so it can be dispatched"
    );
}

#[tokio::test]
async fn test_load_tools_refuses_an_undeclared_parameter() {
    let (result, set) = run(json!({"bundles": ["git"], "bogus": true}), plain_dir()).await;
    let error = result.expect_err("an undeclared parameter must be refused");
    assert!(error.to_string().contains("bogus"), "{error}");
    assert_eq!(
        set.loaded().len(),
        0,
        "a refused call leaves the set untouched"
    );
}

#[tokio::test]
async fn test_load_tools_requires_at_least_one_entry() {
    for input in [
        json!({}),
        json!({"tools": []}),
        json!({"bundles": []}),
        json!({"tools": [], "bundles": []}),
    ] {
        let (result, _) = run(input.clone(), plain_dir()).await;
        let error = result.expect_err("an empty call is refused");
        assert!(
            error.to_string().contains(REASON_INVALID_ARGUMENTS),
            "{input}: {error}"
        );
    }
    let (result, _) = run(json!({"tools": "git_status"}), plain_dir()).await;
    let error = result.expect_err("a non-array tools value is refused");
    assert!(
        error.to_string().contains(REASON_INVALID_ARGUMENTS),
        "{error}"
    );
}

#[tokio::test]
async fn test_load_tools_without_an_adopted_set_is_lazy_inactive() {
    let registry = Arc::new(create_default_registry());
    let ctx = ctx_for_registry(registry, plain_dir(), None);
    let error = LoadToolsTool
        .execute(json!({"bundles": ["git"]}), &ctx)
        .await
        .expect_err("a session with no adopted set is refused");
    assert!(
        error.to_string().contains(REASON_LAZY_LOAD_INACTIVE),
        "{error}"
    );
}

// ---------------------------------------------------------------------------
// FR-006: bundle expansion and single-tool loads
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_load_tools_bundles_appends_the_whole_bundle_in_name_order() {
    let dir = plain_dir();
    let registry = Arc::new(create_default_registry());
    let set = adopted_set(&[]);
    let resolved_before = set.resolved();
    let base_len = set.names().len();
    registry.adopted_sets().install(SESSION, set);
    let ctx = ctx_for_registry(Arc::clone(&registry), dir, None);

    let output = LoadToolsTool
        .execute(json!({"bundles": ["git"]}), &ctx)
        .await
        .expect("loading the git bundle succeeds");

    let expected = git_bundle();
    let metadata = output.metadata.expect("metadata");
    assert_eq!(metadata["appended"], json!(expected.len()));
    let loaded = metadata["loaded"].as_array().expect("loaded array");
    assert_eq!(loaded.len(), expected.len());
    for (row, name) in loaded.iter().zip(&expected) {
        assert_eq!(row["name"], json!(name), "tools are appended in name order");
        assert_eq!(row["bundle"], json!("git"));
    }

    let after = registry
        .adopted_sets()
        .get(SESSION)
        .expect("the set survives");
    assert_eq!(
        after.status_of("git_status"),
        Some(AdoptedStatus::Loaded),
        "the loaded tools are adopted"
    );
    let names: Vec<String> = after.names().iter().map(|s| (*s).to_string()).collect();
    assert_eq!(
        &names[..base_len],
        resolved_before
            .iter()
            .map(|d| d.name.clone())
            .collect::<Vec<_>>()
            .as_slice(),
        "the base set stays the prefix"
    );
    assert_eq!(
        &names[base_len..],
        expected.as_slice(),
        "the bundle is appended as one contiguous, name-sorted block"
    );
}

#[tokio::test]
async fn test_load_tools_tools_appends_only_the_named_tool() {
    let dir = plain_dir();
    let registry = Arc::new(create_default_registry());
    registry.adopted_sets().install(SESSION, adopted_set(&[]));
    let ctx = ctx_for_registry(Arc::clone(&registry), dir, None);

    let output = LoadToolsTool
        .execute(json!({"tools": ["git_status"]}), &ctx)
        .await
        .expect("loading one tool succeeds");

    let metadata = output.metadata.expect("metadata");
    assert_eq!(metadata["appended"], json!(1));
    assert_eq!(
        metadata["loaded"],
        json!([{"name": "git_status", "bundle": "git"}])
    );
    let after = registry.adopted_sets().get(SESSION).expect("set");
    assert_eq!(after.status_of("git_status"), Some(AdoptedStatus::Loaded));
    assert_eq!(
        after.status_of("git_log"),
        Some(AdoptedStatus::Deferred),
        "the rest of the bundle is not loaded by naming one tool"
    );
}

#[tokio::test]
async fn test_load_tools_mixed_tools_and_bundles_appends_both() {
    let dir = plain_dir();
    let registry = Arc::new(create_default_registry());
    registry.adopted_sets().install(SESSION, adopted_set(&[]));
    let ctx = ctx_for_registry(Arc::clone(&registry), dir, None);

    let output = LoadToolsTool
        .execute(json!({"tools": ["git_status"], "bundles": ["web"]}), &ctx)
        .await
        .expect("mixed load succeeds");

    let metadata = output.metadata.expect("metadata");
    let loaded = metadata["loaded"].as_array().expect("loaded");
    let names: Vec<&str> = loaded
        .iter()
        .filter_map(|row| row["name"].as_str())
        .collect();
    assert!(names.contains(&"git_status"), "{names:?}");
    assert!(names.contains(&"webfetch"), "{names:?}");
    assert_eq!(
        metadata["appended"].as_u64().map(|n| n as usize),
        Some(names.len())
    );
}

// ---------------------------------------------------------------------------
// FR-019: already loaded is a no-op
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_load_tools_reloading_a_bundle_is_a_no_op() {
    let dir = plain_dir();
    let registry = Arc::new(create_default_registry());
    registry.adopted_sets().install(SESSION, adopted_set(&[]));
    let ctx = ctx_for_registry(Arc::clone(&registry), dir.clone(), None);

    let first = LoadToolsTool
        .execute(json!({"bundles": ["git"]}), &ctx)
        .await
        .expect("first load");
    let first_names: Vec<String> = first.metadata.expect("metadata")["loaded"]
        .as_array()
        .expect("loaded")
        .iter()
        .filter_map(|row| row["name"].as_str().map(str::to_string))
        .collect();
    let resolved_after_first = registry
        .adopted_sets()
        .get(SESSION)
        .expect("set")
        .resolved();

    let second = LoadToolsTool
        .execute(json!({"bundles": ["git"]}), &ctx)
        .await
        .expect("reloading an adopted bundle succeeds");
    let metadata = second.metadata.expect("metadata");
    assert_eq!(metadata["appended"], json!(0), "nothing is appended again");
    assert_eq!(
        metadata["loaded"],
        json!([]),
        "no tool is reported as newly loaded"
    );
    assert_eq!(
        metadata["already_loaded"],
        json!(first_names),
        "every tool is reported as already loaded"
    );
    let resolved_after_second = registry
        .adopted_sets()
        .get(SESSION)
        .expect("set")
        .resolved();
    assert!(
        Arc::ptr_eq(&resolved_after_first, &resolved_after_second),
        "a no-op load must not rebuild the advertised array (FR-019)"
    );
}

#[tokio::test]
async fn test_load_tools_reports_a_base_set_tool_as_already_loaded() {
    let (result, _) = run(json!({"tools": ["Bash"]}), plain_dir()).await;
    let output = result.expect("Bash is already advertised, so the call succeeds");
    let metadata = output.metadata.expect("metadata");
    assert_eq!(metadata["appended"], json!(0));
    assert_eq!(metadata["already_loaded"], json!(["Bash"]));
    assert!(
        output.content.contains("Already loaded"),
        "{}",
        output.content
    );
}

// ---------------------------------------------------------------------------
// FR-010: refusals leave the adopted set unchanged
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_load_tools_unknown_tool_is_refused_and_changes_nothing() {
    let dir = plain_dir();
    let registry = Arc::new(create_default_registry());
    let set = adopted_set(&[]);
    let resolved_before = set.resolved();
    registry.adopted_sets().install(SESSION, set);
    let ctx = ctx_for_registry(Arc::clone(&registry), dir, None);

    let error = LoadToolsTool
        .execute(json!({"tools": ["no_such_tool"]}), &ctx)
        .await
        .expect_err("an unknown tool is refused");
    let message = error.to_string();
    assert!(message.contains(REASON_UNKNOWN_TOOL), "{message}");
    assert!(message.contains("no_such_tool"), "{message}");

    let after = registry.adopted_sets().get(SESSION).expect("set");
    assert!(after.loaded().is_empty(), "nothing was loaded");
    assert!(
        Arc::ptr_eq(&after.resolved(), &resolved_before),
        "the advertised array is unchanged"
    );
}

#[tokio::test]
async fn test_load_tools_unknown_bundle_is_refused_and_names_it() {
    let dir = plain_dir();
    let registry = Arc::new(create_default_registry());
    registry.adopted_sets().install(SESSION, adopted_set(&[]));
    let ctx = ctx_for_registry(Arc::clone(&registry), dir, None);

    let error = LoadToolsTool
        .execute(json!({"bundles": ["no_such_bundle"]}), &ctx)
        .await
        .expect_err("an unknown bundle is refused");
    let message = error.to_string();
    assert!(message.contains(REASON_UNKNOWN_BUNDLE), "{message}");
    assert!(message.contains("no_such_bundle"), "{message}");
    assert!(
        registry
            .adopted_sets()
            .get(SESSION)
            .expect("set")
            .loaded()
            .is_empty(),
        "nothing was loaded"
    );
}

#[tokio::test]
async fn test_load_tools_refuses_a_github_tool_on_a_gitlab_checkout() {
    let dir = checkout_on("https://gitlab.com/acme/demo.git");
    let registry = Arc::new(create_default_registry());
    let set = adopted_set(&[]);
    let resolved_before = set.resolved();
    registry.adopted_sets().install(SESSION, set);
    let ctx = ctx_for_registry(Arc::clone(&registry), dir, None);

    let error = LoadToolsTool
        .execute(json!({"tools": ["github_list_issues"]}), &ctx)
        .await
        .expect_err("a GitHub tool on a GitLab checkout is refused");
    let message = error.to_string();
    assert!(message.contains(REASON_WITHHELD), "{message}");
    assert!(message.contains("github_list_issues"), "{message}");
    assert!(
        message.contains("GitHub") && message.contains("GitLab"),
        "the refusal names the forge: {message}"
    );

    let after = registry.adopted_sets().get(SESSION).expect("set");
    assert!(after.loaded().is_empty(), "nothing was loaded");
    assert!(
        Arc::ptr_eq(&after.resolved(), &resolved_before),
        "the advertised array is unchanged"
    );
}

#[tokio::test]
async fn test_load_tools_refuses_a_tool_the_session_filters_withhold() {
    let dir = plain_dir();
    let registry = Arc::new(create_default_registry());
    let set = adopted_set(&["TaskList"]);
    let resolved_before = set.resolved();
    registry.adopted_sets().install(SESSION, set);
    let ctx = ctx_for_registry(Arc::clone(&registry), dir, None);

    let error = LoadToolsTool
        .execute(json!({"tools": ["TaskList"]}), &ctx)
        .await
        .expect_err("a filter-withheld tool is refused");
    let message = error.to_string();
    assert!(message.contains(REASON_WITHHELD), "{message}");
    assert!(message.contains("TaskList"), "{message}");

    let after = registry.adopted_sets().get(SESSION).expect("set");
    assert!(after.loaded().is_empty(), "a withheld tool loads nothing");
    assert!(Arc::ptr_eq(&after.resolved(), &resolved_before));
}

#[tokio::test]
async fn test_load_tools_refuses_a_bundle_whose_tools_are_all_withheld() {
    let dir = plain_dir();
    let registry = Arc::new(create_default_registry());
    registry
        .adopted_sets()
        .install(SESSION, adopted_set(&["EnterPlanMode", "ExitPlanMode"]));
    let ctx = ctx_for_registry(Arc::clone(&registry), dir, None);

    let error = LoadToolsTool
        .execute(json!({"bundles": ["plan"]}), &ctx)
        .await
        .expect_err("a bundle with no advertisable tool is refused");
    let message = error.to_string();
    assert!(message.contains(REASON_WITHHELD), "{message}");
    assert!(message.contains("plan"), "{message}");
}

#[tokio::test]
async fn test_load_tools_refuses_an_alias_spelling_onto_a_withheld_tool() {
    let dir = checkout_on("https://gitlab.com/acme/demo.git");
    let config: Config =
        serde_json::from_str(r#"{"tools":{"aliases":{"gh_issues":"github_list_issues"}}}"#)
            .expect("valid alias config");
    let registry = Arc::new(create_default_registry());
    let set = adopted_set(&[]);
    let resolved_before = set.resolved();
    registry.adopted_sets().install(SESSION, set);
    let ctx = ctx_for_registry(Arc::clone(&registry), dir, Some(config));

    let error = LoadToolsTool
        .execute(json!({"tools": ["gh_issues"]}), &ctx)
        .await
        .expect_err("an alias of a withheld tool is refused");
    let message = error.to_string();
    assert!(message.contains(REASON_WITHHELD), "{message}");
    assert!(message.contains("gh_issues"), "{message}");
    assert!(message.contains("github_list_issues"), "{message}");
    assert!(message.contains("GitHub"), "{message}");

    let after = registry.adopted_sets().get(SESSION).expect("set");
    assert!(
        after.loaded().is_empty(),
        "an alias of a withheld tool loads nothing"
    );
    assert!(Arc::ptr_eq(&after.resolved(), &resolved_before));
}
