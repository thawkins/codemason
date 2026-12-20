//! Tests for the `tool_search` meta-tool (spec `metatoolspec` FR-005).
//!
//! Covers the closed parameter set, the BM25 ranking over the deferred
//! catalogue (name, bundle and one-line summary - never a schema), the
//! `loaded` flag read from the session's adopted set, the result cap and
//! clamping, the error when lazy loading has not started, and that the call
//! never changes the advertised set.

use std::sync::Arc;

use codemason_agent::llm::ToolDefinition;
use codemason_agent::tool::lazy_load::{
    AdoptedSet, AdoptedStatus, EpochReason, META_TOOLS, ToolCatalogue, summary,
};
use codemason_agent::tool::tool_search::{
    REASON_INVALID_LIMIT, REASON_INVALID_QUERY, REASON_LAZY_LOAD_INACTIVE, REASON_NO_MATCHES,
    ToolSearchTool,
};
use codemason_agent::tool::{Tool, ToolContext, ToolRegistry, create_default_registry};
use codemason_config::Config;
use serde_json::{Value, json};

/// The session id the tests install their adopted set under.
const SESSION: &str = "tool-search-session";

/// A registry plus a `ToolContext` whose adopted store holds `set` for
/// [`SESSION`].
///
/// Returns the context; the registry inside it is the one `tool_search` reads
/// the session's set from.
fn ctx_with_set(set: AdoptedSet) -> ToolContext {
    let registry = Arc::new(create_default_registry());
    registry.adopted_sets().install(SESSION, set);
    ctx_for_registry(registry)
}

/// A `ToolContext` over `registry` for [`SESSION`], with no config override.
fn ctx_for_registry(registry: Arc<ToolRegistry>) -> ToolContext {
    ToolContext {
        session_id: SESSION.to_string(),
        working_dir: std::env::current_dir().expect("cwd"),
        event_bus: Arc::new(codemason_agent::event::EventBus::new(16)),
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
        config: None,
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

/// The default registry's definitions plus a stand-in `load_tools` definition
/// (its task, T-007, has not landed yet), so the base set can be exercised.
fn definitions() -> Arc<Vec<ToolDefinition>> {
    let mut defs: Vec<ToolDefinition> = create_default_registry().definitions().as_ref().clone();
    if !defs
        .iter()
        .any(|definition| definition.name == "load_tools")
    {
        defs.push(ToolDefinition {
            name: "load_tools".to_string(),
            description: "Load tools and bundles into the advertised set.".to_string(),
            parameters: json!({"type": "object", "properties": {}}),
        });
    }
    defs.sort_by(|a, b| a.name.cmp(&b.name));
    Arc::new(defs)
}

/// An adopted set over the default registry: the base set only (no pins, no
/// loads), unless the caller appends to it.
fn adopted_set() -> AdoptedSet {
    let registry = create_default_registry();
    AdoptedSet::new(
        1,
        EpochReason::SessionStart,
        definitions(),
        Arc::new(ToolCatalogue::build(&registry)),
        &[],
        &[],
    )
}

/// Run `tool_search` with `input`, returning the result.
async fn run(input: Value) -> anyhow::Result<codemason_agent::tool::ToolOutput> {
    let ctx = ctx_with_set(adopted_set());
    ToolSearchTool.execute(input, &ctx).await
}

/// The candidate names of a successful result, in order.
fn candidate_names(output: &codemason_agent::tool::ToolOutput) -> Vec<String> {
    output
        .metadata
        .as_ref()
        .and_then(|meta| meta.get("candidates"))
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row.get("name").and_then(Value::as_str).map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Schema and parameters
// ---------------------------------------------------------------------------

#[test]
fn test_tool_search_schema_is_a_closed_parameter_set() {
    let tool = ToolSearchTool;
    assert_eq!(tool.name(), "tool_search");
    assert_eq!(tool.permission_category(), "none");

    let schema = tool.parameters_schema();
    assert_eq!(schema["additionalProperties"], json!(false));
    assert_eq!(schema["required"], json!(["query"]));
    assert_eq!(schema["properties"]["query"]["type"], json!("string"));
    assert_eq!(schema["properties"]["limit"]["type"], json!("integer"));
}

#[test]
fn test_tool_search_is_registered_in_the_default_registry() {
    let registry = create_default_registry();
    assert!(
        registry.get("tool_search").is_some(),
        "tool_search must be registered so it can be dispatched"
    );
    assert!(
        META_TOOLS.contains(&"tool_search"),
        "tool_search is one of the meta-tools the base set carries"
    );
}

#[tokio::test]
async fn test_tool_search_refuses_an_undeclared_parameter() {
    let error = run(json!({"query": "pdf", "bogus": true}))
        .await
        .expect_err("an undeclared parameter must be refused");
    let message = error.to_string();
    assert!(message.contains("bogus"), "names the offender: {message}");
}

#[tokio::test]
async fn test_tool_search_requires_a_query() {
    let error = run(json!({}))
        .await
        .expect_err("a missing query is refused");
    assert!(error.to_string().contains(REASON_INVALID_QUERY), "{error}");

    let error = run(json!({"query": "   "}))
        .await
        .expect_err("a blank query is refused");
    assert!(error.to_string().contains(REASON_INVALID_QUERY), "{error}");
}

#[tokio::test]
async fn test_tool_search_refuses_a_non_integer_limit() {
    let error = run(json!({"query": "pdf", "limit": "many"}))
        .await
        .expect_err("a non-integer limit is refused");
    assert!(error.to_string().contains(REASON_INVALID_LIMIT), "{error}");
}

// ---------------------------------------------------------------------------
// Ranking (FR-005)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_merge_requests_ranks_the_forge_list_tools_first() {
    let output = run(json!({"query": "merge requests"}))
        .await
        .expect("search");
    let names = candidate_names(&output);

    assert!(
        names.iter().any(|name| name == "gitlab_list_mrs"),
        "gitlab_list_mrs should be a top match: {names:?}"
    );
    assert!(
        names.iter().any(|name| name == "github_list_prs"),
        "github_list_prs should be a top match: {names:?}"
    );
    // The two forge list tools lead; `task_list` (which never mentions a merge
    // request) is either absent or ranked after both.
    let first_two = &names[..2.min(names.len())];
    assert!(
        first_two.contains(&"gitlab_list_mrs".to_string())
            || first_two.contains(&"github_list_prs".to_string()),
        "a forge list tool leads the results: {names:?}"
    );
    if let Some(position) = names.iter().position(|name| name == "task_list") {
        let forge_positions: Vec<usize> = names
            .iter()
            .enumerate()
            .filter(|(_, name)| {
                name.as_str() == "gitlab_list_mrs" || name.as_str() == "github_list_prs"
            })
            .map(|(index, _)| index)
            .collect();
        assert!(
            forge_positions.iter().all(|forge| *forge < position),
            "task_list must not outrank the merge-request tools: {names:?}"
        );
    }
}

#[tokio::test]
async fn test_matches_on_a_tool_name_and_on_a_bundle_name() {
    let by_name = run(json!({"query": "codeindex_search"}))
        .await
        .expect("search");
    assert_eq!(
        candidate_names(&by_name).first().map(String::as_str),
        Some("codeindex_search"),
        "an exact tool-name query ranks that tool first"
    );

    let by_bundle = run(json!({"query": "gitlab", "limit": 20}))
        .await
        .expect("search");
    let names = candidate_names(&by_bundle);
    assert!(
        names.iter().all(|name| name.starts_with("gitlab_")),
        "a bundle-name query returns that bundle's tools: {names:?}"
    );
    assert!(
        names.iter().any(|name| name == "gitlab_list_issues"),
        "a bundle-name query finds that bundle's tools: {names:?}"
    );
}

#[tokio::test]
async fn test_a_query_matching_nothing_reports_no_matches() {
    let output = run(json!({"query": "zzzznotatoolzzzz"}))
        .await
        .expect("a no-match search is a result, not an error");
    assert!(
        candidate_names(&output).is_empty(),
        "a query matching nothing returns no candidates"
    );
    let metadata = output.metadata.expect("metadata");
    assert_eq!(metadata["count"], json!(0));
    assert_eq!(metadata["reason"], json!(REASON_NO_MATCHES));
}

// ---------------------------------------------------------------------------
// Result shape (FR-005: no schema, bundle, summary, loaded)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_candidates_carry_name_bundle_summary_and_loaded_and_no_schema() {
    let output = run(json!({"query": "merge requests"}))
        .await
        .expect("search");

    let metadata = output.metadata.expect("metadata");
    let candidates = metadata["candidates"].as_array().expect("candidates array");
    assert!(!candidates.is_empty(), "the forge query returns candidates");
    for candidate in candidates {
        let object = candidate.as_object().expect("candidate object");
        assert!(
            object.contains_key("name"),
            "candidate has a name: {candidate}"
        );
        assert!(
            object.contains_key("bundle"),
            "candidate has a bundle: {candidate}"
        );
        assert!(
            object.contains_key("summary"),
            "candidate has a summary: {candidate}"
        );
        assert!(
            object.get("loaded").is_some_and(Value::is_boolean),
            "candidate says whether it is loaded: {candidate}"
        );
        assert!(
            !object.contains_key("parameters"),
            "a candidate must never carry a parameter schema: {candidate}"
        );
        assert!(
            !object.contains_key("input_schema"),
            "a candidate must never carry a parameter schema: {candidate}"
        );
        let summary = object["summary"].as_str().expect("summary string");
        assert!(
            summary.chars().count() <= 81,
            "the summary is one capped line: {summary:?}"
        );
        assert!(
            !summary.contains('\n'),
            "the summary is one line: {summary:?}"
        );
    }
    // The whole result (content + metadata) carries no schema for any tool.
    let content = &output.content;
    assert!(
        !content.contains("\"properties\"") && !content.contains("additionalProperties"),
        "the rendered result must not carry a schema: {content}"
    );
}

#[tokio::test]
async fn test_a_deferred_tool_reads_not_loaded_and_an_adopted_one_reads_loaded() {
    let mut set = adopted_set();
    let git = set
        .catalogue()
        .get("git")
        .expect("git bundle")
        .tools
        .clone();
    set.append("git", git);
    assert_eq!(set.status_of("git_status"), Some(AdoptedStatus::Loaded));

    let ctx = ctx_with_set(set);
    let output = ToolSearchTool
        .execute(json!({"query": "git status"}), &ctx)
        .await
        .expect("search");
    let candidates = output.metadata.expect("metadata")["candidates"]
        .as_array()
        .expect("candidates")
        .clone();
    let row = candidates
        .iter()
        .find(|row| row["name"] == json!("git_status"))
        .unwrap_or_else(|| panic!("git_status is a candidate: {candidates:?}"));
    assert_eq!(row["loaded"], json!(true), "the adopted tool reads loaded");

    let deferred = candidates
        .iter()
        .find(|row| row["name"] != json!("git_status"));
    if let Some(row) = deferred {
        // Any other candidate from this query is a non-adopted tool.
        assert_eq!(row["loaded"], json!(false), "{row}");
    }
}

// ---------------------------------------------------------------------------
// Limit and config cap
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_limit_caps_the_candidates_and_is_clamped() {
    let two = run(json!({"query": "git", "limit": 2}))
        .await
        .expect("search");
    assert_eq!(candidate_names(&two).len(), 2, "limit 2 returns two rows");

    let huge = run(json!({"query": "git", "limit": 1000}))
        .await
        .expect("search");
    let names = candidate_names(&huge);
    assert!(
        names.len() <= 20,
        "an oversized limit is clamped to the 20 maximum: {}",
        names.len()
    );
}

#[tokio::test]
async fn test_config_search_results_sets_the_default_cap() {
    let mut config = Config::default();
    config.tools.lazy_load.search_results = 3;
    let registry = Arc::new(create_default_registry());
    registry.adopted_sets().install(SESSION, adopted_set());
    let mut ctx = ctx_for_registry(registry);
    ctx.config = Some(Arc::new(config));

    let output = ToolSearchTool
        .execute(json!({"query": "git"}), &ctx)
        .await
        .expect("search");
    assert_eq!(
        candidate_names(&output).len(),
        3,
        "the default cap comes from tools.lazy_load.search_results"
    );
}

// ---------------------------------------------------------------------------
// Session state and read-only behaviour
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_no_adopted_set_for_the_session_is_refused_as_lazy_inactive() {
    // A registry with no adopted set installed for this session: lazy mode off.
    let ctx = ctx_for_registry(Arc::new(create_default_registry()));
    let error = ToolSearchTool
        .execute(json!({"query": "git"}), &ctx)
        .await
        .expect_err("a session with no adopted set is refused");
    assert!(
        error.to_string().contains(REASON_LAZY_LOAD_INACTIVE),
        "{error}"
    );
}

#[tokio::test]
async fn test_search_does_not_change_the_advertised_set() {
    let registry = Arc::new(create_default_registry());
    let set = adopted_set();
    let names_before = set
        .names()
        .iter()
        .map(|s| (*s).to_string())
        .collect::<Vec<_>>();
    let resolved_before = set.resolved();
    registry.adopted_sets().install(SESSION, set);
    let ctx = ctx_for_registry(Arc::clone(&registry));

    let _ = ToolSearchTool
        .execute(json!({"query": "merge requests"}), &ctx)
        .await
        .expect("search");

    let after = registry
        .adopted_sets()
        .get(SESSION)
        .expect("the set is still there");
    assert_eq!(
        after
            .names()
            .iter()
            .map(|s| (*s).to_string())
            .collect::<Vec<_>>(),
        names_before,
        "searching must not adopt or remove anything"
    );
    assert!(
        Arc::ptr_eq(&after.resolved(), &resolved_before),
        "searching must not rebuild the advertised definitions"
    );
}

// ---------------------------------------------------------------------------
// The summary helper shared with /tools list (FR-038)
// ---------------------------------------------------------------------------

#[test]
fn test_summary_takes_the_first_sentence_and_caps_the_length() {
    assert_eq!(
        summary("List merge requests in the project."),
        "List merge requests in the project."
    );
    assert_eq!(
        summary("First sentence. Second sentence that is much longer."),
        "First sentence."
    );
    // `e.g.` does not end the sentence (the word after it is lowercase).
    assert_eq!(
        summary("Fetch a URL (e.g. https://example.com) and return its text."),
        "Fetch a URL (e.g. https://example.com) and return its text."
    );
    let long = "word ".repeat(100);
    let capped = summary(&long);
    assert!(capped.ends_with('…'), "a long description is ellipsised");
    assert!(
        capped.chars().count() <= 81,
        "a capped summary is at most 80 characters plus the ellipsis: {capped:?}"
    );

    assert_eq!(summary(""), "(no description)");
    assert_eq!(summary("  \n\t "), "(no description)");
    assert_eq!(
        summary("line one\nline two\twith|bar"),
        "line one line two with bar"
    );
}
