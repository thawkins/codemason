//! Tests for the Context side panel (spec `contextpanel`).
//!
//! - **T-013**: Non-blocking refresh scheduling (FR-015).

mod support;

use codemason_agent::message::{Message, MessagePart, Role};

#[tokio::test]
async fn test_schedule_refresh_is_idempotent_while_inflight() {
    // FR-015: scheduling a refresh must not stack concurrent blocking tasks;
    // a second call while one is in flight is a no-op.
    let mut app = support::make_app();
    app.show_context_panel = true;
    app.schedule_context_snapshot_refresh();
    let inflight_before = app.session.context_refresh_inflight;
    app.schedule_context_snapshot_refresh();
    assert_eq!(
        app.session.context_refresh_inflight, inflight_before,
        "refresh scheduling must not stack while a task is in flight"
    );
    // Give the blocking task a real chance to deposit its snapshot instead
    // of racing a single poll: poll with tiny yields until the latch clears
    // (blocking tasks run on the shared blocking pool).
    for _ in 0..100 {
        app.poll_context_snapshot_refresh();
        if !app.session.context_refresh_inflight && app.session.context_snapshot_cache.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(
        app.session.context_snapshot_cache.is_some(),
        "blocking task must deposit a snapshot"
    );
}

#[test]
fn test_poll_adopts_refresh_result_and_clears_inflight() {
    // FR-015: the background task deposits its snapshot in the result
    // channel; the UI-thread poll adopts it, clears the in-flight latch and
    // flags the panel for redraw.
    let mut app = support::make_app();
    app.session.context_refresh_inflight = true;

    let snapshot = app.context_partition_snapshot();
    {
        let mut guard = app
            .session
            .context_snapshot_result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = Some(snapshot.clone());
    }

    app.poll_context_snapshot_refresh();

    assert!(
        !app.session.context_refresh_inflight,
        "in-flight latch must clear after adoption"
    );
    assert_eq!(
        app.session.context_snapshot_cache,
        Some(snapshot),
        "poll must adopt the deposited snapshot"
    );
}

#[test]
fn test_cache_refreshes_after_history_change() {
    // FR-015 + FR-013: after the history changes and a refresh completes,
    // the cached snapshot reflects the new history size (not the stale
    // value) without blocking the UI thread.
    let mut app = support::make_app();
    app.show_context_panel = true;

    // Seed the cache with a stale snapshot (empty history).
    let stale = app.context_partition_snapshot();
    app.session.context_snapshot_cache = Some(stale.clone());

    app.session.messages.push(Message::new(
        "session-1",
        Role::User,
        vec![MessagePart::Text {
            text: "fresh content that must appear in a refreshed snapshot".into(),
        }],
    ));

    // Deliver a fresh snapshot the way the blocking task would.
    let fresh = app.context_partition_snapshot();
    assert!(fresh.history_tokens > stale.history_tokens);
    {
        let mut guard = app
            .session
            .context_snapshot_result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = Some(fresh.clone());
    }
    app.session.context_refresh_inflight = true;
    app.poll_context_snapshot_refresh();

    assert_eq!(app.session.context_snapshot_cache, Some(fresh));
    assert_ne!(app.session.context_snapshot_cache, Some(stale));
}

#[test]
fn test_effective_snapshot_prefers_cache() {
    // FR-015: renders read the cached snapshot rather than recomputing
    // disk-backed values per frame. The first frame before any refresh
    // completes falls back to the synchronous computation.
    //
    // Both computations read the project's git status, so the project is
    // pinned to an empty repository of the test's own: the process cwd is the
    // checkout, which other test processes write into while this one runs, and
    // two reads of it could differ (a CI run counted 20 more system-prompt
    // tokens on the second).
    let project = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/test_context_panel_t013")
        .join(format!("prefers-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&project);
    std::fs::create_dir_all(&project).expect("project dir");
    let status = std::process::Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(&project)
        .status()
        .expect("git");
    assert!(status.success(), "git init");
    let mut app = support::make_app();
    app.cwd_path = project.clone();
    app.session.directory = project;
    let fallback = app.context_effective_snapshot();
    let direct = app.context_partition_snapshot();
    assert_eq!(fallback, direct, "first-frame fallback must be accurate");

    let mut cached_value = direct.clone();
    cached_value.system_prompt_tokens += 1;
    app.session.context_snapshot_cache = Some(cached_value.clone());
    assert_eq!(
        app.context_effective_snapshot(),
        cached_value,
        "effective snapshot must prefer the cache over recompute"
    );
}
