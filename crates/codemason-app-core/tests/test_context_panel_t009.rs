//! Tests for the Context side panel (spec `contextpanel`).
//!
//! - **T-009**: Aggregate totals and remaining headroom (FR-012).

mod support;

use codemason_app_core::app::ContextPartitionSnapshot;

fn snapshot(
    system: u64,
    catalog: u64,
    metadata: u64,
    history: u64,
    window: Option<usize>,
) -> ContextPartitionSnapshot {
    ContextPartitionSnapshot {
        system_prompt_tokens: system,
        tool_catalog_tokens: catalog,
        tool_metadata_tokens: metadata,
        tool_advertised_count: 0,
        tool_deferred_count: 0,
        tool_loaded_count: 0,
        tool_deferred_tokens: 0,
        history_tokens: history,
        history_message_count: 0,
        memory_message_count: 0,
        skills_tokens: 0,
        memory_tokens: 0,
        agents_md_tokens: 0,
        context_window_tokens: window,
        last_input_tokens: 0,
        items: Default::default(),
    }
}

#[test]
fn test_total_is_sum_of_top_level_partitions() {
    // FR-012: the total is the arithmetic sum of the four top-level
    // partitions; sub-partitions of the system prompt are excluded to avoid
    // double counting.
    let snap = snapshot(1_000, 5_000, 600, 2_400, Some(128_000));
    assert_eq!(snap.total_tokens(), 1_000 + 5_000 + 600 + 2_400);
}

#[test]
fn test_remaining_headroom_is_window_minus_total() {
    // FR-012: headroom = capacity - total.
    let snap = snapshot(10_000, 20_000, 5_000, 15_000, Some(128_000));
    assert_eq!(snap.total_tokens(), 50_000);
    assert_eq!(snap.remaining_tokens(), Some(78_000));
}

#[test]
fn test_remaining_headroom_saturates_at_zero_when_over_capacity() {
    // FR-012: an estimate exceeding the advertised window must clamp at
    // zero rather than underflow.
    let snap = snapshot(200_000, 0, 0, 0, Some(128_000));
    assert_eq!(snap.remaining_tokens(), Some(0));
}

#[test]
fn test_headroom_and_percent_unknown_without_window() {
    // FR-011: with no advertised capacity, headroom and percentages must be
    // "unknown", while absolute counts stay available.
    let snap = snapshot(1_000, 2_000, 0, 3_000, None);
    assert_eq!(snap.remaining_tokens(), None);
    assert_eq!(snap.percent_of_window(1_000), None);
    assert_eq!(snap.total_percent(), None);
    assert_eq!(snap.total_tokens(), 6_000);
}

#[test]
fn test_percent_of_window_arithmetic() {
    // FR-010: percentage math across partitions.
    let snap = snapshot(0, 0, 0, 32_000, Some(128_000));
    let pct = snap.percent_of_window(32_000).expect("window known");
    assert!((pct - 25.0).abs() < 1e-9, "25% expected, got {pct}");
    let total_pct = snapshot(8_000, 16_000, 2_000, 6_000, Some(128_000)).total_percent();
    assert!(
        total_pct.is_some_and(|p| (p - 25.0).abs() < 1e-9),
        "32k of 128k should be 25%"
    );
}

#[test]
fn test_app_snapshot_matches_component_methods() {
    // FR-012: the App-level snapshot must agree with the individual
    // partition methods it aggregates.
    // The prompt's git section is read twice here, once per build, and each
    // git command has a one-second deadline: on a slow runner one build can
    // drop a section the other kept (Windows CI: 7404 against 7383, then 7397
    // against 7423). `target/temp` is still inside the checkout, so a scratch
    // cwd alone does not help. This test compares the two builds, not git
    // output, so turn the git section off for it. The switch is process-wide:
    // hold the shared lock and turn it back on even if the test panics.
    struct RestoreGitContext;
    impl Drop for RestoreGitContext {
        fn drop(&mut self) {
            codemason_agent::agent::enable_prompt_context_for_test();
        }
    }
    let _lock = crate::global_env_lock();
    let _restore = RestoreGitContext;
    codemason_agent::agent::disable_git_prompt_context();
    codemason_agent::agent::clear_prompt_context_cache();

    let mut app = support::make_app();
    // Pin the cwd to an empty folder of this test's own, so the README and
    // instruction-file lookups do not read the changing checkout either.
    let scratch = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/test_context_panel_t009/snapshot")
        .join(std::process::id().to_string());
    std::fs::create_dir_all(&scratch).expect("scratch dir");
    app.cwd_path = scratch;
    let snap = app.context_partition_snapshot();
    assert_eq!(snap.system_prompt_tokens, app.system_prompt_token_count());
    assert_eq!(snap.tool_catalog_tokens, app.tool_catalog_token_count());
    assert_eq!(snap.tool_metadata_tokens, app.tool_metadata_token_count());
    assert_eq!(snap.history_tokens, app.conversation_history_token_count());
    assert_eq!(snap.history_message_count, app.conversation_message_count());
    assert_eq!(
        snap.context_window_tokens,
        app.active_context_window_tokens()
    );
    assert!(
        snap.total_tokens() > 0,
        "default registry must produce a positive aggregate"
    );
}

#[test]
fn test_history_partition_counts_the_stored_history_not_the_transcript() {
    // After a pre-send compaction the agent replaces the stored history with
    // `[summary, ...recent]`, while the frontend keeps the whole transcript
    // in memory. The panel counts what the agent loads: the stored history.
    use codemason_agent::message::{Message, Role};
    let mut app = support::make_app();
    let sid = "ctx-stored-history";
    app.storage
        .create_session(sid, "/tmp/ctx-stored-history")
        .expect("create_session");
    app.session.session_id = Some(sid.to_string());
    let big = "x".repeat(40_000);
    app.session.messages = (0..10)
        .map(|i| Message::user_text(sid, format!("turn {i} {big}")))
        .collect();
    let summary = Message::new(
        sid,
        Role::Compaction,
        Message::user_text(sid, "summary of turns 0-8").parts,
    );
    for msg in [summary, app.session.messages[9].clone()] {
        app.storage.create_message(&msg).expect("create_message");
    }

    let snap = app.context_partition_snapshot();
    assert_eq!(snap.history_message_count, 2, "the stored history");
    assert_eq!(snap.memory_message_count, 10, "the guard's in-memory count");
    assert!(
        snap.history_tokens < 12_000,
        "one 40 KB turn plus a summary, not ten: {}",
        snap.history_tokens
    );
}
