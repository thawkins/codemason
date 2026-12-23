//! HTTP endpoint tests for the research API (RESEARCHPLAN.md Phase 4).
//!
//! Tests the Axum routes for the research system using in-process `oneshot`
//! requests. The vault root comes from `AppState::research_root`, which here
//! is the git-ignored `target/temp/codemason-server-research/research` sandbox
//! (see [`crate::research_sandbox`]) - never `cwd/research` - so a test run
//! cannot write a `research/` tree into the repository.
//! Items still get unique `test-` prefixed names and are removed after each
//! test, and filesystem-touching tests stay serialized so concurrent
//! INDEX.md writes cannot race.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use codemason_research::ResearchManager;
use codemason_server::routes::{AppState, router};
use tower::ServiceExt;

/// Global mutex to serialize tests that touch the shared research sandbox.
static FS_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Build a test state whose research vault root is `research_root`.
///
/// Built on top of the shared [`crate::support::test_state`] fixture so this
/// file does not carry its own copy of the `AppState`/`SessionProcessor`
/// constructor.
fn research_state(token: &str, research_root: &std::path::Path) -> AppState {
    let mut state = crate::support::test_state(token);
    state.research_root = std::sync::Arc::new(research_root.to_path_buf());
    state
}

/// Helper to build an authenticated GET request.
fn auth_get(token: &str, uri: &str) -> Request<Body> {
    Request::builder()
        .uri(uri)
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap()
}

/// Helper to build an authenticated DELETE request.
fn auth_delete(token: &str, uri: &str) -> Request<Body> {
    Request::builder()
        .method("DELETE")
        .uri(uri)
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap()
}

/// Helper to build an authenticated POST request with a JSON body.
fn auth_post(token: &str, uri: &str, body: &str) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(uri)
        .header("Authorization", format!("Bearer {token}"))
        .header("Content-Type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

/// Read the response body as a UTF-8 string.
async fn body_string(resp: axum::http::Response<Body>) -> String {
    use http_body_util::BodyExt;
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8(bytes.to_vec()).unwrap()
}

/// Unique test item name to avoid conflicts with real research items.
fn test_name() -> String {
    format!(
        "test-research-routes-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )
}

/// Create a research item in `root` and wait until it is visible there.
///
/// Each test owns its vault root: `ResearchManager::refresh_index` republishes
/// `INDEX.md` from the whole vault, so two tests sharing a root overwrite each
/// other's index.
async fn create_test_item(root: &std::path::Path, name: &str, topic: &str) {
    let mgr = ResearchManager::new(root);
    // A write can fail when another test's `POST /research` background run
    // deletes the whole sandbox while this one is publishing (see
    // `crate::research_sandbox::isolated_research_root`, which is what makes the
    // sandbox safe to wipe at all). Retrying a failed create keeps the
    // helper's promise - an empty vault at this test's root, and this item in
    // it - instead of failing on another test's cleanup.
    let mut last_err = None;
    for _ in 0..20 {
        match mgr.create(name, &format!("Test: {topic}"), topic).await {
            Ok(_) => {
                last_err = None;
                break;
            }
            Err(e) => {
                last_err = Some(e);
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        }
    }
    if let Some(e) = last_err {
        panic!("could not create research item '{name}': {e}");
    }
    // Publishing an item is a directory create followed by two file renames
    // (the dated report, then its companion), so a reader arriving in between
    // sees a directory with only part of the pair. Wait for the files this
    // helper promises rather than handing a half-published item to the request.
    let Ok(research_name) = codemason_research::ResearchName::try_new(name) else {
        return;
    };
    let item_dir = codemason_research::ResearchIo::item_dir(root, &research_name);
    for _ in 0..100 {
        // A missing directory means the item was deleted while this waited;
        // that is a finished state, not a half-created one.
        if !item_dir.is_dir() {
            return;
        }
        if codemason_research::ResearchIo::find_research_md(root, &research_name)
            .await
            .is_ok()
            && codemason_research::ResearchIo::find_corpa_md(root, &research_name)
                .await
                .is_ok()
        {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let entries: Vec<String> = std::fs::read_dir(&item_dir)
        .map(|dir| {
            dir.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    panic!("research item '{name}' was created but its files never appeared: {entries:?}");
}

/// Delete a research item from `root`.
async fn delete_test_item(root: &std::path::Path, name: &str) {
    let mgr = ResearchManager::new(root);
    let _ = mgr.delete(name).await;
}

/// Helper to build an authenticated PUT request.
fn auth_put(token: &str, uri: &str) -> Request<Body> {
    Request::builder()
        .method("PUT")
        .uri(uri)
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap()
}

/// Create a research item on disk and stamp a recorded invocation line into
/// its report frontmatter, as a real invocation-aware front-end would.
async fn create_test_item_with_invocation(root: &std::path::Path, name: &str, invocation: &str) {
    create_test_item(root, name, "replay topic").await;
    // The report carries a dated name; resolve the file `create` just wrote.
    let research_name = codemason_research::ResearchName::try_new(name)
        .unwrap_or_else(|e| panic!("invalid research name '{name}': {e}"));
    let path = codemason_research::ResearchIo::find_research_md(root, &research_name)
        .await
        .unwrap_or_else(|e| panic!("locating the report for '{name}' after create: {e}"));
    let content = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("reading {} after create: {e}", path.display()));
    let stamped = content.replacen(
        "\n---\n",
        &format!("\ninvocation: \"{invocation}\"\n---\n"),
        1,
    );
    codemason_research::ResearchIo::atomic_write(&path, &stamped)
        .await
        .unwrap();
}

// -- Auth tests -----------------------------------------------------------

#[tokio::test]
async fn test_research_list_requires_auth() {
    let root = crate::research_sandbox::isolated_research_root();
    let app = router(research_state("secret", &root));
    let req = Request::builder()
        .uri("/research")
        .body(Body::empty())
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn test_research_list_returns_empty_or_items() {
    let root = crate::research_sandbox::isolated_research_root();
    let app = router(research_state("tok", &root));
    let resp = app.oneshot(auth_get("tok", "/research")).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_string(resp).await;
    // The response should be valid JSON with an "items" array and "count".
    assert!(body.contains("\"items\""));
    assert!(body.contains("\"count\""));
}

// -- Show (GET /research/{name}) tests -----------------------------------

#[tokio::test]
async fn test_research_show_not_found() {
    let root = crate::research_sandbox::isolated_research_root();
    let _guard = FS_LOCK.lock().await;
    let app = router(research_state("tok", &root));
    let resp = app
        .oneshot(auth_get("tok", "/research/nonexistent-item-xyz"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    let body = body_string(resp).await;
    assert!(body.contains("not found"));
}

#[tokio::test]
async fn test_research_show_returns_item_fields() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    create_test_item(&root, &name, "test topic for show").await;

    let app = router(research_state("tok", &root));
    let resp = app
        .oneshot(auth_get("tok", &format!("/research/{name}")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_string(resp).await;
    let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(parsed["item"]["name"], name);
    assert!(
        parsed["item"]["title"]
            .as_str()
            .unwrap()
            .contains("test topic")
    );
    assert_eq!(parsed["item"]["status"], "draft");
    assert_eq!(parsed["item"]["sources"], 0);
    // Without ?full=true, extended fields should be absent (skip_serialized)
    assert!(parsed["item"].get("topic").is_none() || parsed["item"]["topic"].is_null());
    assert!(parsed["item"].get("queries").is_none() || parsed["item"]["queries"].is_null());

    delete_test_item(&root, &name).await;
}

#[tokio::test]
async fn test_research_show_full_includes_extended_fields() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    create_test_item(&root, &name, "test topic for full show").await;

    let app = router(research_state("tok", &root));
    let resp = app
        .oneshot(auth_get("tok", &format!("/research/{name}?full=true")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_string(resp).await;
    let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
    // With ?full=true, the topic field should be present
    assert_eq!(parsed["item"]["topic"], "test topic for full show");
    // queries should be an empty array (skip_serializing_if empty, but present)
    // Actually skip_serializing_if = "Vec::is_empty" means it's omitted when empty.
    // So we just verify topic is present.

    delete_test_item(&root, &name).await;
}

// -- Delete tests ---------------------------------------------------------

#[tokio::test]
async fn test_research_delete_requires_confirmation() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    create_test_item(&root, &name, "topic").await;

    let app = router(research_state("tok", &root));
    // Without ?confirm=delete-{name}
    let resp = app
        .oneshot(auth_delete("tok", &format!("/research/{name}")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::PRECONDITION_FAILED);
    let body = body_string(resp).await;
    assert!(body.contains("confirm"));

    delete_test_item(&root, &name).await;
}

#[tokio::test]
async fn test_research_delete_with_confirmation() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    create_test_item(&root, &name, "topic").await;

    let app = router(research_state("tok", &root));
    let confirm = format!("delete-{name}");
    let resp = app
        .oneshot(auth_delete(
            "tok",
            &format!("/research/{name}?confirm={confirm}"),
        ))
        .await
        .unwrap();
    // F-L3: the body-carrying success is 200 OK, not 204 (RFC 9110 forbids a
    // body on 204).
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_string(resp).await;
    assert!(body.contains("\"deleted\""));

    // Verify it's actually gone
    let mgr = ResearchManager::new(&root);
    assert!(mgr.show(&name).await.is_err());
}

/// R-09: an item whose run is still writing into its directory must not be
/// deleted; the request is refused with 409 Conflict and the item stays.
#[tokio::test]
async fn test_research_delete_refuses_a_live_run() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    create_test_item(&root, &name, "topic").await;

    let state = research_state("tok", &root);
    state.research_runs.lock().await.insert(
        name.clone(),
        codemason_server::routes::research::ResearchRunEntry::new(),
    );
    let app = router(state);
    let resp = app
        .oneshot(auth_delete(
            "tok",
            &format!("/research/{name}?confirm=delete-{name}"),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let mgr = ResearchManager::new(&root);
    assert!(mgr.show(&name).await.is_ok(), "the item must survive");

    delete_test_item(&root, &name).await;
}

#[tokio::test]
async fn test_research_delete_not_found() {
    let root = crate::research_sandbox::isolated_research_root();
    let _guard = FS_LOCK.lock().await;
    let app = router(research_state("tok", &root));
    let resp = app
        .oneshot(auth_delete(
            "tok",
            "/research/nonexistent-xyz?confirm=delete-nonexistent-xyz",
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

// -- POST /research tests ------------------------------------------------

#[tokio::test]
async fn test_research_post_invalid_name() {
    let root = crate::research_sandbox::isolated_research_root();
    let _guard = FS_LOCK.lock().await;
    let app = router(research_state("tok", &root));
    let body = r#"{"name":"INVALID NAME!","topic":"test"}"#;
    let resp = app
        .oneshot(auth_post("tok", "/research", body))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

/// Such a run would otherwise start as a report, which is not what was asked.
#[tokio::test]
async fn test_research_post_refuses_a_type_it_cannot_run() {
    let root = crate::research_sandbox::isolated_research_root();
    let _guard = FS_LOCK.lock().await;
    for kind in ["track", "compare", "versus"] {
        let app = router(research_state("tok", &root));
        let name = format!("typed-{kind}");
        let body = serde_json::json!({"name": name, "topic": "AI models", "type": kind});
        let resp = app
            .oneshot(auth_post("tok", "/research", &body.to_string()))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{kind}");
        let text = body_string(resp).await;
        assert!(text.contains("--type track"), "{text}");
        assert!(!root.join("research").join(&name).exists());
    }
}

/// `sources_dir` is read file by file by the local gatherer, so a directory
/// outside the project root is refused at the boundary, like `from_files`
/// (AUD-B-1).
#[tokio::test]
async fn test_research_post_refuses_sources_dir_outside_the_project_root() {
    let root = crate::research_sandbox::isolated_research_root();
    let _guard = FS_LOCK.lock().await;
    let app = router(research_state("tok", &root));
    // The system temp directory exists and is outside the sandboxed root.
    let outside = std::env::temp_dir();
    let body = serde_json::json!({
        "name": "outside-sources",
        "topic": "token",
        "sources_dir": outside.display().to_string(),
    })
    .to_string();
    let resp = app
        .oneshot(auth_post("tok", "/research", &body))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let text = body_string(resp).await;
    assert!(text.contains("sources_dir"), "{text}");
}

#[tokio::test]
async fn test_research_post_returns_202_with_location() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    let body = format!(r#"{{"name":"{name}","topic":"test topic for post"}}"#);
    let app = router(research_state("tok", &root));
    let resp = app
        .oneshot(auth_post("tok", "/research", &body))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::ACCEPTED);

    // Location header should point to the SSE stream
    let location = resp
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert_eq!(location, format!("/research/{name}/events"));

    // Body should contain the name and "accepted" status
    let body = body_string(resp).await;
    let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(parsed["name"], name);
    assert_eq!(parsed["status"], "accepted");

    // Clean up - the background task may fail (no LLM), but the item
    // was created on disk. Wait a moment for the spawn to start, then
    // delete the item.
    tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
    delete_test_item(&root, &name).await;
}

#[tokio::test]
async fn test_research_post_accepts_output_limit_fields() {
    // researchmax FR-012: the new `max_concepts` / `max_findings` JSON fields
    let root = crate::research_sandbox::isolated_research_root();
    // must be accepted (not rejected as unknown) so a POST carrying them starts
    // a run.
    let _guard = FS_LOCK.lock().await;
    let name = test_name();
    let body =
        format!(r#"{{"name":"{name}","topic":"test topic","max_concepts":2,"max_findings":3}}"#);
    let app = router(research_state("tok", &root));
    let resp = app
        .oneshot(auth_post("tok", "/research", &body))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::ACCEPTED);

    let body = body_string(resp).await;
    let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(parsed["name"], name);
    assert_eq!(parsed["status"], "accepted");

    // Clean up - the background run may fail (no LLM), but the item exists.
    tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
    delete_test_item(&root, &name).await;
}

/// R-10b: a create with no topic, URL or file has nothing to research and
/// is rejected with 400 rather than started.
#[tokio::test]
async fn test_research_post_without_topic_or_seed_returns_bad_request() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    let app = router(research_state("tok", &root));
    let resp = app
        .oneshot(auth_post(
            "tok",
            "/research",
            &format!(r#"{{"name":"{name}","topic":"  "}}"#),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let body = body_string(resp).await;
    assert!(body.contains("topic"), "{body}");
}

#[tokio::test]
async fn test_research_post_duplicate_returns_conflict() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    create_test_item(&root, &name, "topic").await;

    let app = router(research_state("tok", &root));
    let body = format!(r#"{{"name":"{name}","topic":"duplicate"}}"#);
    let resp = app
        .oneshot(auth_post("tok", "/research", &body))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let body = body_string(resp).await;
    assert!(body.contains("already exists"));

    delete_test_item(&root, &name).await;
}

// -- SSE events endpoint -------------------------------------------------

// -- Update (PUT /research/{name}) tests ---------------------------------

#[tokio::test]
async fn test_research_update_not_found() {
    let root = crate::research_sandbox::isolated_research_root();
    let _guard = FS_LOCK.lock().await;
    let app = router(research_state("tok", &root));
    let resp = app
        .oneshot(auth_put("tok", "/research/nonexistent-item-xyz"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    let body = body_string(resp).await;
    assert!(body.contains("not found"));
}

#[tokio::test]
async fn test_research_update_without_invocation_returns_bad_request() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    create_test_item(&root, &name, "topic").await;

    let app = router(research_state("tok", &root));
    let resp = app
        .oneshot(auth_put("tok", &format!("/research/{name}")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let body = body_string(resp).await;
    assert!(body.contains("no invocation recorded"));

    delete_test_item(&root, &name).await;
}

#[tokio::test]
async fn test_research_update_with_unparseable_invocation_returns_bad_request() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    create_test_item_with_invocation(&root, &name, "codemason research list --all").await;

    let app = router(research_state("tok", &root));
    let resp = app
        .oneshot(auth_put("tok", &format!("/research/{name}")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let body = body_string(resp).await;
    assert!(body.contains("cannot replay"));

    delete_test_item(&root, &name).await;
}

#[tokio::test]
async fn test_research_update_accepts_recorded_invocation() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    // The recorded invocation names the same item; the frontmatter name is
    // authoritative for the replay either way.
    create_test_item_with_invocation(
        &root,
        &name,
        &format!("codemason research create {name} \"replay topic\" --tier full"),
    )
    .await;

    let app = router(research_state("tok", &root));
    let resp = app
        .oneshot(auth_put("tok", &format!("/research/{name}")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::ACCEPTED);

    // Location header should point to the SSE stream.
    let location = resp
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert_eq!(location, format!("/research/{name}/events"));

    let body = body_string(resp).await;
    let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(parsed["name"], name);
    assert_eq!(parsed["status"], "accepted");
    assert!(
        parsed["replayed_invocation"]
            .as_str()
            .unwrap()
            .starts_with("codemason research create")
    );

    // Clean up - the background replay may fail (no LLM), but the item
    // exists on disk and the run registry must drain.
    tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
    delete_test_item(&root, &name).await;
}

#[tokio::test]
async fn test_research_update_replays_recorded_output_limits() {
    // researchmax FR-013: a recorded HTTP summary carrying the output-limit
    let root = crate::research_sandbox::isolated_research_root();
    // flags must replay through `from_invocation` (the run is accepted rather
    // than rejected as unparseable).
    let _guard = FS_LOCK.lock().await;
    let name = test_name();
    create_test_item_with_invocation(
        &root,
        &name,
        &format!("POST /research {name} \"replay topic\" --max-concepts 2 --max-findings 3"),
    )
    .await;

    let app = router(research_state("tok", &root));
    let resp = app
        .oneshot(auth_put("tok", &format!("/research/{name}")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::ACCEPTED);

    let body = body_string(resp).await;
    let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(parsed["status"], "accepted");

    tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
    delete_test_item(&root, &name).await;
}

#[tokio::test]
async fn test_research_update_conflicts_with_in_flight_run() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    create_test_item_with_invocation(
        &root,
        &name,
        &format!("codemason research create {name} \"replay topic\""),
    )
    .await;

    let state = research_state("tok", &root);
    // Simulate an in-flight run by pre-registering the name.
    {
        let mut runs = state.research_runs.lock().await;
        runs.insert(
            name.clone(),
            codemason_server::routes::research::ResearchRunEntry::new(),
        );
    }
    let app = router(state);
    let resp = app
        .oneshot(auth_put("tok", &format!("/research/{name}")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let body = body_string(resp).await;
    assert!(body.contains("already in progress"));

    delete_test_item(&root, &name).await;
}

// -- SSE events endpoint (continued) -------------------------------------

#[tokio::test]
async fn test_research_events_no_active_run_returns_status() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    create_test_item(&root, &name, "topic").await;

    let app = router(research_state("tok", &root));
    let resp = app
        .oneshot(auth_get("tok", &format!("/research/{name}/events")))
        .await
        .unwrap();
    // When there's no active run but the item exists, it returns 200 with
    // a JSON status blob.
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_string(resp).await;
    assert!(body.contains("No active research run"));

    delete_test_item(&root, &name).await;
}

#[tokio::test]
async fn test_research_events_not_found() {
    let root = crate::research_sandbox::isolated_research_root();
    let _guard = FS_LOCK.lock().await;
    let app = router(research_state("tok", &root));
    let resp = app
        .oneshot(auth_get("tok", "/research/nonexistent-xyz/events"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

/// R-20: `POST /research/{name}/cancel` stops the live run through its handle
/// and answers 404 when no run of that name is in progress.
#[tokio::test]
async fn test_research_cancel_route_stops_a_live_run() {
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    let state = research_state("tok", &root);
    let entry = codemason_server::routes::research::ResearchRunEntry::new();
    let cancel = entry.cancel.clone();
    state.research_runs.lock().await.insert(name.clone(), entry);

    let resp = router(state.clone())
        .oneshot(auth_post("tok", &format!("/research/{name}/cancel"), ""))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::ACCEPTED);
    assert!(cancel.is_cancelled(), "the run's handle was cancelled");

    let resp = router(state)
        .oneshot(auth_post("tok", "/research/no-such-run/cancel", ""))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

/// R-22: a client that subscribes after a run's first events still receives
/// every one, numbered, and the terminal event; a reconnect with
/// `Last-Event-ID` receives only what followed it.
#[tokio::test]
async fn test_research_events_replay_to_a_late_subscriber() {
    use codemason_server::routes::research::{DONE_EVENT, RESEARCH_EVENT, ResearchRunEntry};
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    let state = research_state("tok", &root);
    let entry = ResearchRunEntry::new();
    for n in 1..=10 {
        entry.publish(RESEARCH_EVENT, format!("{{\"n\":{n}}}"));
    }
    entry.publish(DONE_EVENT, "{\"outcome\":\"complete\"}".to_string());
    state.research_runs.lock().await.insert(name.clone(), entry);

    let resp = router(state.clone())
        .oneshot(auth_get("tok", &format!("/research/{name}/events")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_string(resp).await;
    for n in 1..=10 {
        assert!(
            body.contains(&format!("id: {n}\n")),
            "event {n} missing: {body}"
        );
        assert!(body.contains(&format!("data: {{\"n\":{n}}}")), "{body}");
    }
    assert!(
        body.contains("id: 11\nevent: done\n"),
        "terminal event: {body}"
    );
    assert_eq!(body.matches("event: research").count(), 10, "{body}");

    let mut request = auth_get("tok", &format!("/research/{name}/events"));
    request
        .headers_mut()
        .insert("last-event-id", "7".parse().unwrap());
    let body = body_string(router(state).oneshot(request).await.unwrap()).await;
    assert!(!body.contains("id: 7\n"), "{body}");
    assert_eq!(body.matches("event: research").count(), 3, "{body}");
    assert!(body.contains("event: done"), "{body}");
}

/// R-22: an item with no live run still gets a stream that ends with `done`.
#[tokio::test]
async fn test_research_events_finished_run_ends_with_done() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    create_test_item(&root, &name, "topic").await;
    let resp = router(research_state("tok", &root))
        .oneshot(auth_get("tok", &format!("/research/{name}/events")))
        .await
        .unwrap();
    let content_type = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    assert!(content_type.contains("text/event-stream"), "{content_type}");
    let body = body_string(resp).await;
    assert!(body.contains("event: done"), "{body}");
    delete_test_item(&root, &name).await;
}

/// R-22 review: a run that has ended still answers its events route with
/// what it published, ending with its terminal event, after its live entry
/// is gone; a client already past that event gets an empty stream.
#[tokio::test]
async fn test_research_events_replay_a_finished_run() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    let state = research_state("tok", &root);
    let body = format!(r#"{{"name":"{name}","topic":"test topic for a finished run"}}"#);
    let resp = router(state.clone())
        .oneshot(auth_post("tok", "/research", &body))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::ACCEPTED);
    for _ in 0..200 {
        if !state.research_runs.lock().await.contains_key(&name) {
            break;
        }
        tokio::time::sleep(tokio::time::Duration::from_millis(25)).await;
    }
    assert!(
        !state.research_runs.lock().await.contains_key(&name),
        "the run ended"
    );

    let resp = router(state.clone())
        .oneshot(auth_get("tok", &format!("/research/{name}/events")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let events = body_string(resp).await;
    assert!(
        events.contains("event: research"),
        "the run's own events are replayed: {events}"
    );
    let terminal = events
        .lines()
        .filter(|l| *l == "event: done" || *l == "event: failed")
        .count();
    assert_eq!(terminal, 1, "{events}");
    let last_id = events
        .lines()
        .filter_map(|l| l.strip_prefix("id: "))
        .next_back()
        .unwrap()
        .to_string();

    let mut request = auth_get("tok", &format!("/research/{name}/events"));
    request
        .headers_mut()
        .insert("last-event-id", last_id.parse().unwrap());
    let resp = router(state).oneshot(request).await.unwrap();
    let rest = tokio::time::timeout(std::time::Duration::from_secs(5), body_string(resp))
        .await
        .expect("a client past the end gets a stream that ends");
    assert!(!rest.contains("event:"), "{rest}");
    delete_test_item(&root, &name).await;
}

/// R-22 review: the finished-run cache keeps the newest runs, one per name.
#[test]
fn test_research_finished_runs_are_bounded() {
    use codemason_server::routes::research::{
        FINISHED_RUNS_CAPACITY, FinishedRuns, ResearchRunEntry,
    };
    let mut finished = FinishedRuns::new();
    for i in 0..FINISHED_RUNS_CAPACITY + 5 {
        finished.insert(&format!("run-{i}"), ResearchRunEntry::new());
    }
    finished.insert("run-10", ResearchRunEntry::new());
    assert_eq!(finished.len(), FINISHED_RUNS_CAPACITY);
    assert!(finished.get("run-0").is_none(), "the oldest went first");
    assert!(finished.get("run-10").is_some());
    assert!(
        finished
            .get(&format!("run-{}", FINISHED_RUNS_CAPACITY + 4))
            .is_some()
    );
}

/// R-48: `GET /research` hides archived items unless `?all=true`, and `?q=`
/// keeps the items whose name, title, topic or status contains the text.
#[tokio::test]
async fn test_research_list_filters_by_all_and_query() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let kept = format!("{}-kept", test_name());
    let old = format!("{}-old", test_name());
    create_test_item(&root, &kept, "rust async runtimes").await;
    create_test_item(&root, &old, "garden irrigation").await;
    ResearchManager::new(&root).archive(&old).await.unwrap();
    let state = research_state("tok", &root);

    let body = body_string(
        router(state.clone())
            .oneshot(auth_get("tok", "/research"))
            .await
            .unwrap(),
    )
    .await;
    assert!(body.contains(&kept) && !body.contains(&old), "{body}");

    let body = body_string(
        router(state.clone())
            .oneshot(auth_get("tok", "/research?all=true"))
            .await
            .unwrap(),
    )
    .await;
    assert!(body.contains(&kept) && body.contains(&old), "{body}");

    let body = body_string(
        router(state)
            .oneshot(auth_get("tok", "/research?all=true&q=IRRIGATION"))
            .await
            .unwrap(),
    )
    .await;
    assert!(!body.contains(&kept) && body.contains(&old), "{body}");

    delete_test_item(&root, &kept).await;
    delete_test_item(&root, &old).await;
}

/// R-48: `POST /research/{name}/archive` and `/unarchive` move an item out of
/// and back into the default list; an unknown item is `404`.
#[tokio::test]
async fn test_research_archive_and_unarchive_routes() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    create_test_item(&root, &name, "topic").await;
    let state = research_state("tok", &root);

    let resp = router(state.clone())
        .oneshot(auth_post("tok", &format!("/research/{name}/archive"), ""))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let listed = ResearchManager::new(&root).list(false).await.unwrap();
    assert!(
        listed.iter().all(|i| i.name.to_string() != name),
        "archived"
    );

    let resp = router(state.clone())
        .oneshot(auth_post("tok", &format!("/research/{name}/unarchive"), ""))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let listed = ResearchManager::new(&root).list(false).await.unwrap();
    assert!(
        listed.iter().any(|i| i.name.to_string() == name),
        "unarchived"
    );

    let resp = router(state)
        .oneshot(auth_post("tok", "/research/no-such-item-xyz/archive", ""))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    delete_test_item(&root, &name).await;
}

/// R-48: `POST /research/{name}/continue` resumes an item in the background
/// (`202` with the events `Location`), refuses an item with a live run
/// (`409`) and an unknown one (`404`).
#[tokio::test]
async fn test_research_continue_route() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    create_test_item(&root, &name, "topic").await;
    let state = research_state("tok", &root);

    let resp = router(state.clone())
        .oneshot(auth_post("tok", "/research/no-such-item-xyz/continue", ""))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    assert!(
        state
            .research_runs
            .lock()
            .await
            .get("no-such-item-xyz")
            .is_none(),
        "a refused continue frees its claim"
    );

    let resp = router(state.clone())
        .oneshot(auth_post(
            "tok",
            &format!("/research/{name}/continue"),
            r#"{"message":"cover tokio too"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::ACCEPTED);
    assert_eq!(
        resp.headers().get("location").and_then(|v| v.to_str().ok()),
        Some(format!("/research/{name}/events").as_str())
    );

    // A run of the item is now claimed, so a second continue is refused.
    let busy = format!("{name}-busy");
    state.research_runs.lock().await.insert(
        busy.clone(),
        codemason_server::routes::research::ResearchRunEntry::new(),
    );
    let resp = router(state.clone())
        .oneshot(auth_post("tok", &format!("/research/{busy}/continue"), ""))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CONFLICT);

    // Stop the background run before removing its item.
    if let Some(entry) = state.research_runs.lock().await.get(&name) {
        entry.cancel.cancel();
    }
    delete_test_item(&root, &name).await;
}

/// PR 244 review: `POST /research/{name}/continue` replays the recorded
/// `sources_dir`, so it applies the same project-root boundary as
/// `POST /research`, before the item is touched.
#[tokio::test]
async fn test_research_continue_refuses_recorded_sources_dir_outside_the_project_root() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    let outside = std::env::temp_dir();
    create_test_item_with_invocation(
        &root,
        &name,
        &format!(
            "/research create {name} replay topic --use-local --sources-dir {}",
            outside.display()
        ),
    )
    .await;
    let app = router(research_state("tok", &root));
    let resp = app
        .oneshot(auth_post(
            "tok",
            &format!("/research/{name}/continue"),
            "{}",
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let text = body_string(resp).await;
    assert!(text.contains("sources_dir"), "{text}");
    delete_test_item(&root, &name).await;
}

/// PR 244 review: `all` also accepts the common flag spellings (`?all`,
/// `?all=1`), which the strict bool parse answered with 400; a value that is
/// not a flag is still refused.
#[tokio::test]
async fn test_research_list_accepts_flag_spellings_of_all() {
    let root = crate::research_sandbox::isolated_research_root();
    for uri in [
        "/research?all",
        "/research?all=1",
        "/research?all=0",
        "/research?all=true",
    ] {
        let app = router(research_state("tok", &root));
        let resp = app.oneshot(auth_get("tok", uri)).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "{uri}");
    }
    let app = router(research_state("tok", &root));
    let resp = app
        .oneshot(auth_get("tok", "/research?all=maybe"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

/// PR 244 review: archive and unarchive refuse an item whose run is live, as
/// delete does; the run's final write would otherwise reset the status.
#[tokio::test]
async fn test_research_archive_refuses_a_live_run() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    create_test_item(&root, &name, "topic").await;
    let state = research_state("tok", &root);
    state.research_runs.lock().await.insert(
        name.clone(),
        codemason_server::routes::research::ResearchRunEntry::new(),
    );
    for verb in ["archive", "unarchive"] {
        let app = router(state.clone());
        let resp = app
            .oneshot(auth_post("tok", &format!("/research/{name}/{verb}"), ""))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT, "{verb}");
    }
    delete_test_item(&root, &name).await;
}

/// PR 244 review: unarchive of an item that is not archived says so (409)
/// instead of answering `unarchived` for an item it left unchanged.
#[tokio::test]
async fn test_research_unarchive_refuses_an_item_not_archived() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    create_test_item(&root, &name, "topic").await;
    let app = router(research_state("tok", &root));
    let resp = app
        .oneshot(auth_post("tok", &format!("/research/{name}/unarchive"), ""))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let text = body_string(resp).await;
    assert!(text.contains("not archived"), "{text}");
    delete_test_item(&root, &name).await;
}

/// `PUT /research/{name}` replays the recorded `sources_dir` too, so it gets
/// the same project-root boundary as `POST /research` (pre-existing gap found
/// in the PR 244 review).
#[tokio::test]
async fn test_research_update_refuses_recorded_sources_dir_outside_the_project_root() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    let outside = std::env::temp_dir();
    create_test_item_with_invocation(
        &root,
        &name,
        &format!(
            "/research create {name} replay topic --use-local --sources-dir {}",
            outside.display()
        ),
    )
    .await;
    let app = router(research_state("tok", &root));
    let resp = app
        .oneshot(auth_put("tok", &format!("/research/{name}")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let text = body_string(resp).await;
    assert!(text.contains("sources_dir"), "{text}");
    delete_test_item(&root, &name).await;
}

/// `GET /research/{name}/export` returns the exported file with its content
/// type, refuses an unknown format (`400`) and an unknown item (`404`).
#[tokio::test]
async fn test_research_export_route() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    create_test_item(&root, &name, "export topic").await;
    let state = research_state("tok", &root);

    let resp = router(state.clone())
        .oneshot(auth_get(
            "tok",
            &format!("/research/{name}/export?format=html"),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()["content-type"], "text/html; charset=utf-8");
    assert!(
        resp.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .contains("attachment")
    );
    let html = body_string(resp).await;
    assert!(html.starts_with("<!DOCTYPE html>"), "{html}");
    assert!(
        root.join(&name).join("export").is_dir(),
        "the export is written under the item"
    );

    let resp = router(state.clone())
        .oneshot(auth_get(
            "tok",
            &format!("/research/{name}/export?format=odt"),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    let resp = router(state)
        .oneshot(auth_get("tok", "/research/no-such-item-xyz/export"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    delete_test_item(&root, &name).await;
}

/// Gap G4: `POST /research/{name}/ask` refuses an unknown item and an empty
/// question before any model is called.
#[tokio::test]
async fn test_research_ask_route_refuses_bad_requests() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    create_test_item(&root, &name, "ask topic").await;
    let state = research_state("tok", &root);

    let resp = router(state.clone())
        .oneshot(auth_post(
            "tok",
            "/research/no-such-item-xyz/ask",
            r#"{"question":"why?"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    let resp = router(state)
        .oneshot(auth_post(
            "tok",
            &format!("/research/{name}/ask"),
            r#"{"question":"   "}"#,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    delete_test_item(&root, &name).await;
}

// -- Collections and extraction tables (gaps G6, G7) ----------------------

/// Helper to build an authenticated PUT request with a JSON body.
fn auth_put_json(token: &str, uri: &str, body: &str) -> Request<Body> {
    Request::builder()
        .method("PUT")
        .uri(uri)
        .header("Authorization", format!("Bearer {token}"))
        .header("Content-Type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

/// Gap G6: a collection saved with `PUT` is listed, deleted with `DELETE`,
/// and a second delete is a `404`.
#[tokio::test]
async fn test_research_collection_routes_save_list_delete() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let state = research_state("tok", &root);

    let resp = router(state.clone())
        .oneshot(auth_put_json(
            "tok",
            "/research/_collections/science",
            r#"{"instructions":"Prefer peer review","pinned_sources":["https://a.example"]}"#,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let resp = router(state.clone())
        .oneshot(auth_get("tok", "/research/_collections"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let text = body_string(resp).await;
    assert!(
        text.contains("\"science\"") && text.contains("Prefer peer review"),
        "{text}"
    );

    let resp = router(state.clone())
        .oneshot(auth_delete("tok", "/research/_collections/science"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let resp = router(state)
        .oneshot(auth_delete("tok", "/research/_collections/science"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

/// Gap G6: a collection may not pin a local file outside the project root,
/// because every run in it would read that file.
#[tokio::test]
async fn test_research_collection_put_refuses_pinned_file_outside_root() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let outside = std::env::temp_dir()
        .join("outside.md")
        .display()
        .to_string();
    let body = serde_json::json!({ "pinned_sources": [outside] }).to_string();
    let resp = router(research_state("tok", &root))
        .oneshot(auth_put_json("tok", "/research/_collections/leaky", &body))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert!(codemason_research::collection::load(&root, "leaky").is_err());
}

/// Gap G6: `POST /research` with a collection merges its pinned sources
/// before the project-root check, so a collection written on disk with an
/// outside file cannot smuggle it into a run; an unknown collection is `404`.
#[tokio::test]
async fn test_research_post_checks_collection_pins_and_existence() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let outside = std::env::temp_dir()
        .join("outside.md")
        .display()
        .to_string();
    codemason_research::collection::save(
        &root,
        &codemason_research::collection::Collection {
            name: "leaky".to_string(),
            pinned_sources: vec![outside],
            ..Default::default()
        },
    )
    .unwrap();
    let state = research_state("tok", &root);

    let body = serde_json::json!({
        "name": "pinned-outside", "topic": "t", "collection": "leaky"
    })
    .to_string();
    let resp = router(state.clone())
        .oneshot(auth_post("tok", "/research", &body))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    let body = serde_json::json!({
        "name": "no-such-collection", "topic": "t", "collection": "missing"
    })
    .to_string();
    let resp = router(state)
        .oneshot(auth_post("tok", "/research", &body))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

/// Gap G6: `POST /research/{name}/move` files an item under an existing
/// collection, refuses an unknown one, and `null` takes it out again.
#[tokio::test]
async fn test_research_move_route_sets_and_clears_collection() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    create_test_item(&root, &name, "move topic").await;
    codemason_research::collection::save(
        &root,
        &codemason_research::collection::Collection {
            name: "science".to_string(),
            ..Default::default()
        },
    )
    .unwrap();
    let state = research_state("tok", &root);
    let uri = format!("/research/{name}/move");

    let resp = router(state.clone())
        .oneshot(auth_post("tok", &uri, r#"{"collection":"missing"}"#))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    let resp = router(state.clone())
        .oneshot(auth_post("tok", &uri, r#"{"collection":"science"}"#))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let mgr = ResearchManager::new(&root);
    assert_eq!(
        mgr.show(&name).await.unwrap().collection.as_deref(),
        Some("science")
    );

    let resp = router(state)
        .oneshot(auth_post("tok", &uri, r#"{"collection":null}"#))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(mgr.show(&name).await.unwrap().collection, None);
    delete_test_item(&root, &name).await;
}

/// Gap G7: `GET /research/{name}/table` is `404` before an extract, then
/// returns the saved table as JSON and, with `?format=csv`, as CSV; a
/// `POST` with no columns and no saved table is `400` before any model call.
#[tokio::test]
async fn test_research_table_routes() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    create_test_item(&root, &name, "table topic").await;
    let state = research_state("tok", &root);
    let uri = format!("/research/{name}/table");

    let resp = router(state.clone())
        .oneshot(auth_get("tok", &uri))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    let resp = router(state.clone())
        .oneshot(auth_post("tok", &uri, r#"{"columns":[]}"#))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    let table = codemason_research::extract::ExtractTable {
        columns: vec![codemason_research::extract::ExtractColumn::parse("Dose").unwrap()],
        rows: vec![codemason_research::extract::TableRow {
            source: 1,
            title: "Trial".to_string(),
            url: "https://a.example".to_string(),
            cells: vec![codemason_research::extract::TableCell {
                value: "10 mg".to_string(),
                quote: "10 mg daily".to_string(),
                verified: true,
            }],
            error: None,
        }],
        extracted_at: None,
    };
    let valid = codemason_research::ResearchName::try_new(&name).unwrap();
    std::fs::write(
        codemason_research::extract::table_path(&root, &valid),
        serde_json::to_string(&table).unwrap(),
    )
    .unwrap();

    let resp = router(state.clone())
        .oneshot(auth_get("tok", &uri))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(body_string(resp).await.contains("10 mg daily"));

    let resp = router(state.clone())
        .oneshot(auth_get("tok", &format!("{uri}?format=csv")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(
        resp.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/csv")
    );
    assert!(body_string(resp).await.contains("10 mg"));

    let resp = router(state)
        .oneshot(auth_get("tok", &format!("{uri}?format=xml")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    delete_test_item(&root, &name).await;
}

/// A comparison cannot be continued: 400, naming `update`, and nothing on disk
/// changes.
#[tokio::test]
async fn test_research_continue_on_a_compare_item_is_refused() {
    let _guard = FS_LOCK.lock().await;
    let root = crate::research_sandbox::isolated_research_root();
    let name = test_name();
    create_test_item(&root, &name, "topic").await;
    let research_name = codemason_research::ResearchName::try_new(&name).unwrap();
    let report = codemason_research::ResearchIo::find_research_md(&root, &research_name)
        .await
        .unwrap();
    let typed =
        std::fs::read_to_string(&report)
            .unwrap()
            .replacen("\n---\n", "\ntype: compare\n---\n", 1);
    codemason_research::ResearchIo::atomic_write(&report, &typed)
        .await
        .unwrap();
    let files = || {
        let item_dir = codemason_research::ResearchIo::item_dir(&root, &research_name);
        let mut files: Vec<(std::path::PathBuf, Option<Vec<u8>>)> = std::fs::read_dir(item_dir)
            .unwrap()
            .map(|entry| {
                let path = entry.unwrap().path();
                let body = std::fs::read(&path).ok();
                (path, body)
            })
            .collect();
        files.sort();
        files
    };
    let before = files();

    let app = router(research_state("tok", &root));
    let resp = app
        .oneshot(auth_post(
            "tok",
            &format!("/research/{name}/continue"),
            "{}",
        ))
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let body = body_string(resp).await;
    assert!(body.contains(&format!("/research update {name}")), "{body}");
    assert_eq!(files(), before);

    delete_test_item(&root, &name).await;
}
