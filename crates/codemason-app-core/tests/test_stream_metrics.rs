//! Regression tests for stream byte metrics.

use codemason_agent::event::Event;
use codemason_app_core::status_text;

#[path = "support/mod.rs"]
mod support;

#[tokio::test]
async fn test_request_started_accumulates_outbound_bytes_across_turn() {
    let mut app = support::make_app();
    app.session.session_id = Some("session-1".to_string());
    app.session.stream_in_bytes = 321;

    app.handle_event(Event::RequestStarted {
        session_id: "session-1".to_string(),
        outbound_bytes: 4096,
    })
    .await;
    app.handle_event(Event::TextDelta {
        session_id: "session-1".to_string(),
        text: "hello".to_string(),
    })
    .await;
    // A second request in the same turn (after a tool call) must
    // accumulate, not reset the running totals.
    app.handle_event(Event::RequestStarted {
        session_id: "session-1".to_string(),
        outbound_bytes: 1024,
    })
    .await;
    app.handle_event(Event::TextDelta {
        session_id: "session-1".to_string(),
        text: "world".to_string(),
    })
    .await;

    // 4096 + 1024: per-request payloads accumulate across the turn.
    assert_eq!(app.session.stream_out_bytes, 4096 + 1024);
    // Inbound bytes are never reset mid-turn: seeded 321 + both deltas.
    assert_eq!(
        app.session.stream_in_bytes,
        321 + "hello".len() as u64 + "world".len() as u64
    );
}

#[tokio::test]
async fn test_compression_finished_updates_last_input_tokens_and_status() {
    let mut app = support::make_app();
    app.session.session_id = Some("session-1".to_string());
    app.session.last_input_tokens = 90_000;

    app.handle_event(Event::CompressionStarted {
        session_id: "session-1".to_string(),
        reason: "test".to_string(),
    })
    .await;
    assert!(app.session.compress_in_progress);
    assert_eq!(app.status, status_text::COMPRESSING_CONTEXT);

    app.handle_event(Event::CompressionFinished {
        session_id: "session-1".to_string(),
        original_tokens: 90_000,
        compressed_tokens: 45_000,
        compression_ratio: 2.0,
        did_compress: true,
        reason: "test".to_string(),
    })
    .await;
    assert!(!app.session.compress_in_progress);
    assert_eq!(app.session.last_input_tokens, 45_000);
    assert_eq!(app.status, status_text::compress_saved(45_000, 50.0));
}

#[tokio::test]
async fn test_compression_finished_no_change_updates_status() {
    let mut app = support::make_app();
    app.session.session_id = Some("session-1".to_string());
    app.session.last_input_tokens = 1_000;

    app.handle_event(Event::CompressionFinished {
        session_id: "session-1".to_string(),
        original_tokens: 1_000,
        compressed_tokens: 1_000,
        compression_ratio: 1.0,
        did_compress: false,
        reason: "test".to_string(),
    })
    .await;
    assert!(!app.session.compress_in_progress);
    assert_eq!(app.session.last_input_tokens, 1_000);
    assert_eq!(app.status, status_text::compress_unchanged(1_000));
}

#[tokio::test]
async fn test_compression_events_ignored_for_other_session() {
    let mut app = support::make_app();
    app.session.session_id = Some("session-1".to_string());

    app.handle_event(Event::CompressionStarted {
        session_id: "session-2".to_string(),
        reason: "test".to_string(),
    })
    .await;
    assert!(!app.session.compress_in_progress);
}
