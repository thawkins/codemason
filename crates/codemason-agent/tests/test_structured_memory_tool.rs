//! Tests for the `memory_store` structured-memory tool.
//!
//! These tests verify that the tool correctly persists memories to SQLite,
//! including tags, and that the returned metadata clearly indicates success.

use codemason_agent::event::EventBus;
use codemason_agent::storage::Storage;
use codemason_agent::tool::structured_memory::{
    MemoryForgetTool, MemoryRecallTool, MemoryStoreTool,
};
use codemason_agent::tool::{Tool, ToolContext};
use codemason_config::Config;
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;

fn ctx_with_storage(storage: Arc<Storage>, session_id: &str) -> ToolContext {
    ToolContext {
        session_id: session_id.to_string(),
        working_dir: PathBuf::from("target/temp"),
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

/// A context pinned to `working_dir` and carrying an explicit config.
///
/// `working_dir` is always set explicitly in these tests: it is the memory
/// project key, and inheriting the process cwd would make the assertions
/// depend on where the test binary happens to run.
fn ctx_in_project(
    storage: Arc<Storage>,
    session_id: &str,
    working_dir: &str,
    config: Config,
) -> ToolContext {
    ToolContext {
        working_dir: PathBuf::from(working_dir),
        config: Some(Arc::new(config)),
        ..ctx_with_storage(storage, session_id)
    }
}

fn seed(storage: &Storage, content: &str, project: &str) {
    storage
        .create_memory(content, "fact", "test", 0.9, project, "", "s0", &[])
        .expect("seed memory");
}

#[tokio::test]
async fn test_memory_store_persists_content_and_tags() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let tool = MemoryStoreTool;
    let ctx = ctx_with_storage(storage.clone(), "sess-1");

    let out = tool
        .execute(
            json!({
                "content": "Use anyhow for application error handling",
                "category": "pattern",
                "confidence": 0.95,
                "tags": ["rust", "error-handling"],
                "source": "manual"
            }),
            &ctx,
        )
        .await
        .expect("execute should succeed");

    assert!(
        out.content.contains("Memory stored"),
        "output should report success: {}",
        out.content
    );

    let meta = out.metadata.expect("metadata");
    assert_eq!(meta["stored"], true, "metadata should mark stored=true");
    let id = meta["id"].as_i64().expect("id");
    assert_eq!(meta["category"], "pattern");
    assert_eq!(meta["confidence"], 0.95);
    assert_eq!(meta["tags"], json!(["rust", "error-handling"]));

    let row = storage
        .get_memory(id)
        .expect("get_memory")
        .expect("memory should exist");
    assert_eq!(row.content, "Use anyhow for application error handling");
    assert_eq!(row.category, "pattern");
    assert!((row.confidence - 0.95).abs() < f64::EPSILON);

    let tags = storage.get_memory_tags(id).expect("tags");
    assert_eq!(tags, vec!["error-handling", "rust"]);

    // Regression guard (TUI memory panel uses the full working directory as
    // the project key). Storing only the directory basename would make the
    // memory invisible in the panel and `/memory show`.
    assert_eq!(
        row.project, "target/temp",
        "project should be the full working directory path"
    );
    let listed = storage.list_memories("target/temp", 10).expect("list");
    assert!(
        listed.iter().any(|r| r.id == id),
        "memory should be listable by full project path"
    );
}

#[tokio::test]
async fn test_memory_store_rejects_invalid_category() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let tool = MemoryStoreTool;
    let ctx = ctx_with_storage(storage, "sess-1");

    let err = tool
        .execute(
            json!({
                "content": "bad category",
                "category": "opinion"
            }),
            &ctx,
        )
        .await
        .expect_err("should fail");

    assert!(
        err.to_string().contains("Invalid category"),
        "error should mention invalid category: {err}"
    );
}

#[tokio::test]
async fn test_memory_store_rejects_invalid_confidence() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let tool = MemoryStoreTool;
    let ctx = ctx_with_storage(storage, "sess-1");

    let err = tool
        .execute(
            json!({
                "content": "bad confidence",
                "category": "fact",
                "confidence": 1.5
            }),
            &ctx,
        )
        .await
        .expect_err("should fail");

    assert!(
        err.to_string().contains("Confidence must be between"),
        "error should mention confidence range: {err}"
    );
}

#[tokio::test]
async fn test_memory_store_rejects_invalid_tags() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let tool = MemoryStoreTool;
    let ctx = ctx_with_storage(storage, "sess-1");

    let err = tool
        .execute(
            json!({
                "content": "bad tags",
                "category": "fact",
                "tags": ["UpperCase"]
            }),
            &ctx,
        )
        .await
        .expect_err("should fail");

    assert!(
        err.to_string().contains("Invalid tags"),
        "error should mention invalid tags: {err}"
    );
}

// -- recall scoping and the configuration gate --------------------------------

#[tokio::test]
async fn test_memory_recall_is_scoped_to_the_current_project() {
    // `memory_recall` searched every project's rows: a session in one checkout
    // could read and quote notes recorded in an unrelated one, even though
    // `memory.cross_project.enabled` is documented as defaulting to false.
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    seed(&storage, "kafka retry budget alpha", "/work/alpha");
    seed(&storage, "kafka retry budget beta", "/work/beta");

    let ctx = ctx_in_project(storage.clone(), "sess-1", "/work/alpha", Config::default());
    let out = MemoryRecallTool
        .execute(json!({ "query": "kafka", "min_confidence": 0.0 }), &ctx)
        .await
        .expect("recall should succeed");

    let meta = out.metadata.expect("metadata");
    assert_eq!(
        meta["result_count"], 1,
        "only this project's row may be returned: {}",
        out.content
    );
    assert!(
        out.content.contains("alpha") && !out.content.contains("beta"),
        "the other checkout's note must not be quoted: {}",
        out.content
    );
}

#[tokio::test]
async fn test_memory_recall_cross_project_opt_in_returns_every_project() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    seed(&storage, "kafka retry budget", "/work/alpha");
    seed(&storage, "kafka retry budget", "/work/beta");

    let mut config = Config::default();
    config.memory.cross_project.enabled = true;

    let ctx = ctx_in_project(storage.clone(), "sess-1", "/work/alpha", config);
    let out = MemoryRecallTool
        .execute(json!({ "query": "kafka", "min_confidence": 0.0 }), &ctx)
        .await
        .expect("recall should succeed");

    let meta = out.metadata.expect("metadata");
    assert_eq!(
        meta["result_count"], 2,
        "opting in must restore the old across-everything behaviour: {}",
        out.content
    );
}

#[tokio::test]
async fn test_memory_recall_sees_legacy_rows_with_no_project_key() {
    // Rows an earlier release wrote carry their session's directory and no
    // project id. Scoping must not orphan them silently.
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    seed(&storage, "legacy extracted note", "/work/alpha");

    let ctx = ctx_in_project(storage.clone(), "sess-1", "/work/alpha", Config::default());
    let out = MemoryRecallTool
        .execute(json!({ "query": "legacy", "min_confidence": 0.0 }), &ctx)
        .await
        .expect("recall should succeed");

    let meta = out.metadata.expect("metadata");
    assert_eq!(meta["result_count"], 1, "content: {}", out.content);
}

#[tokio::test]
async fn test_memory_recall_does_not_claim_a_row_with_no_key() {
    // A row with neither a project id nor a directory belongs to nobody.
    // Showing it in every project let one checkout's `memory_forget` delete
    // another's notes, so no project's recall returns it; the unscoped API is
    // what reaches one.
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    seed(&storage, "legacy extracted note", "");

    let ctx = ctx_in_project(storage.clone(), "sess-1", "/work/alpha", Config::default());
    let out = MemoryRecallTool
        .execute(json!({ "query": "legacy", "min_confidence": 0.0 }), &ctx)
        .await
        .expect("recall should succeed");

    let meta = out.metadata.expect("metadata");
    assert_eq!(meta["result_count"], 0, "content: {}", out.content);
}

#[tokio::test]
async fn test_memory_tools_work_without_an_explicit_config() {
    // There is no gate on the store any more: a hand-built `ToolContext` with no
    // config and one built from a config both work.
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    let ctx = ctx_with_storage(storage.clone(), "sess-1");

    MemoryStoreTool
        .execute(
            json!({ "content": "unconfigured store still writes", "category": "fact" }),
            &ctx,
        )
        .await
        .expect("store should succeed without a config");
    assert_eq!(storage.count_memories().expect("count"), 1);
}

// -- memory_forget project scoping -------------------------------------------
//
// `memory_forget` is auto-approved (no interactive prompt), and
// `delete_memory` / `delete_memories_by_filter` carry no project predicate, so
// before this the tool erased matching notes from every checkout - the user's
// entire memory store - on a model's guess. Deletion is now confined to the
// session's project unless `memory.cross_project.enabled` is set.

#[tokio::test]
async fn test_memory_forget_by_id_is_scoped_to_the_project() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    seed(&storage, "alpha note", "/work/alpha");
    let beta = storage
        .create_memory(
            "beta note",
            "fact",
            "test",
            0.9,
            "/work/beta",
            "",
            "s0",
            &[],
        )
        .expect("seed beta");

    let ctx = ctx_in_project(storage.clone(), "sess-1", "/work/alpha", Config::default());

    let err = MemoryForgetTool
        .execute(json!({ "id": beta }), &ctx)
        .await
        .expect_err("another project's memory must not be deletable");
    assert!(
        err.to_string().contains("not found in this project"),
        "the refusal must name the scope: {err}"
    );
    assert!(
        storage.get_memory(beta).expect("get").is_some(),
        "the other project's row survives"
    );
    assert_eq!(storage.count_memories().expect("count"), 2);
}

#[tokio::test]
async fn test_memory_forget_by_filter_is_scoped_to_the_project() {
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    storage
        .create_memory(
            "alpha fact",
            "fact",
            "test",
            0.9,
            "/work/alpha",
            "",
            "s0",
            &[],
        )
        .expect("seed alpha");
    storage
        .create_memory(
            "beta fact",
            "fact",
            "test",
            0.9,
            "/work/beta",
            "",
            "s0",
            &[],
        )
        .expect("seed beta");

    let ctx = ctx_in_project(storage.clone(), "sess-1", "/work/alpha", Config::default());

    let out = MemoryForgetTool
        .execute(json!({ "category": "fact" }), &ctx)
        .await
        .expect("scoped filter delete");

    let meta = out.metadata.expect("metadata");
    assert_eq!(
        meta["count"], 1,
        "only this project's matching row may be deleted: {}",
        out.content
    );
    let left = storage.list_all_memories(10).expect("list");
    assert_eq!(left.len(), 1);
    assert_eq!(
        left[0].project, "/work/beta",
        "the other project's note is untouched"
    );
}

#[tokio::test]
async fn test_memory_forget_cross_project_opt_in_and_flag_deletes_everywhere() {
    // The documented escape hatch, and both halves of it: the operator enables
    // `memory.cross_project.enabled` *and* the call says `cross_project: true`.
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    storage
        .create_memory(
            "alpha fact",
            "fact",
            "test",
            0.9,
            "/work/alpha",
            "",
            "s0",
            &[],
        )
        .expect("seed alpha");
    storage
        .create_memory(
            "beta fact",
            "fact",
            "test",
            0.9,
            "/work/beta",
            "",
            "s0",
            &[],
        )
        .expect("seed beta");

    let mut config = Config::default();
    config.memory.cross_project.enabled = true;
    let ctx = ctx_in_project(storage.clone(), "sess-1", "/work/alpha", config);

    MemoryForgetTool
        .execute(json!({ "category": "fact", "cross_project": true }), &ctx)
        .await
        .expect("cross-project delete");

    assert_eq!(
        storage.count_memories().expect("count"),
        0,
        "the opt-in plus an explicit flag restores the unscoped delete"
    );
}

#[tokio::test]
async fn test_memory_forget_opt_in_without_the_flag_stays_scoped() {
    // The switch says the store *may* be shared; it is not authorization for a
    // given call. A tool that is hardwired auto-approved (no prompt) must not
    // inherit a widened scope from config the model never mentions, so an
    // omitted flag keeps deletion inside the session's project even with
    // sharing enabled.
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    storage
        .create_memory(
            "alpha fact",
            "fact",
            "test",
            0.9,
            "/work/alpha",
            "",
            "s0",
            &[],
        )
        .expect("seed alpha");
    storage
        .create_memory(
            "beta fact",
            "fact",
            "test",
            0.9,
            "/work/beta",
            "",
            "s0",
            &[],
        )
        .expect("seed beta");

    let mut config = Config::default();
    config.memory.cross_project.enabled = true;
    let ctx = ctx_in_project(storage.clone(), "sess-1", "/work/alpha", config);

    MemoryForgetTool
        .execute(json!({ "category": "fact" }), &ctx)
        .await
        .expect("scoped delete");

    let left = storage.list_all_memories(10).expect("list");
    assert_eq!(left.len(), 1, "only this project's row is deleted");
    assert_eq!(left[0].project, "/work/beta");
}

#[tokio::test]
async fn test_memory_forget_cross_project_flag_without_the_switch_is_refused() {
    // The other half: a `true` flag with sharing off is refused with the reason
    // rather than silently narrowed, so the model cannot believe it ran an
    // unscoped delete, and nothing is deleted.
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    seed(&storage, "alpha fact", "/work/alpha");
    seed(&storage, "beta fact", "/work/beta");

    let ctx = ctx_in_project(storage.clone(), "sess-1", "/work/alpha", Config::default());

    let err = MemoryForgetTool
        .execute(json!({ "category": "fact", "cross_project": true }), &ctx)
        .await
        .expect_err("an unscoped delete must need the operator switch too");
    assert!(
        err.to_string()
            .contains("memory.cross_project.enabled is not set"),
        "the refusal must name the missing switch: {err}"
    );
    assert_eq!(
        storage.count_memories().expect("count"),
        2,
        "a refused call deletes nothing at all"
    );
}

#[tokio::test]
async fn test_memory_forget_reaches_legacy_empty_project_rows() {
    // A row a scoped `memory_recall` can show must be deletable through the same
    // scope, or a corrected memory could never be replaced. A row an earlier
    // release wrote carries its directory and no project id.
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    seed(&storage, "legacy note", "/work/alpha");

    let ctx = ctx_in_project(storage.clone(), "sess-1", "/work/alpha", Config::default());

    MemoryForgetTool
        .execute(json!({ "category": "fact" }), &ctx)
        .await
        .expect("legacy row delete");

    assert_eq!(
        storage.count_memories().expect("count"),
        0,
        "the directory-keyed row is visible to a scoped recall, so the scope covers it"
    );
}

#[tokio::test]
async fn test_memory_forget_leaves_a_row_with_no_key() {
    // A row with neither a project id nor a directory is nobody's. It used to
    // be visible to every scope, so `memory_forget` in one checkout deleted
    // another project's notes; no scope covers it now.
    let storage = Arc::new(Storage::open_in_memory().expect("storage"));
    seed(&storage, "legacy note", "");

    let ctx = ctx_in_project(storage.clone(), "sess-1", "/work/alpha", Config::default());

    MemoryForgetTool
        .execute(json!({ "category": "fact" }), &ctx)
        .await
        .expect("forget succeeds and deletes nothing");

    assert_eq!(
        storage.count_memories().expect("count"),
        1,
        "an unidentifiable row is out of every project's scope"
    );
}
