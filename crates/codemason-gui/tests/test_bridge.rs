//! Tests for the agent event bridge (`codemason_gui::bridge`): a broadcast
//! lag is counted in the App's shared lag counter, so the Agents panel
//! reconcile poll repairs the dropped subagent events.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use codemason_agent::event::{Event, EventBus};
use codemason_gui::bridge::spawn_event_bridge;

/// A notice event for the given index.
fn notice(i: usize) -> Event {
    Event::AgentNotice {
        session_id: "s".to_string(),
        message: format!("notice {i}"),
    }
}

#[tokio::test(flavor = "current_thread")]
async fn test_bridge_lagged_events_increment_lag_counter() {
    let bus = EventBus::new(4);
    let rx = bus.subscribe();
    // The bridge task cannot run until this test yields, so 9 events on a
    // 4-slot bus overflow it by 5 before the first receive.
    for i in 0..9 {
        bus.publish(notice(i));
    }
    let lag = Arc::new(AtomicU64::new(0));
    let (queue_tx, mut queue_rx) = tokio::sync::mpsc::unbounded_channel();
    let task = spawn_event_bridge(rx, egui::Context::default(), queue_tx, Arc::clone(&lag));

    let first = queue_rx.recv().await.expect("an event after the lag");
    assert!(
        matches!(&first, Event::AgentNotice { message, .. } if message == "notice 5"),
        "got {first:?}"
    );
    assert_eq!(lag.load(Ordering::Relaxed), 5);
    task.abort();
}

#[tokio::test(flavor = "current_thread")]
async fn an_event_wakes_the_main_window_while_another_one_is_drawn() {
    let bus = EventBus::new(4);
    let ctx = egui::Context::default();
    let (queue_tx, mut queue_rx) = tokio::sync::mpsc::unbounded_channel();
    let lag = Arc::new(AtomicU64::new(0));
    let task = spawn_event_bridge(bus.subscribe(), ctx.clone(), queue_tx, lag);
    bus.publish(notice(0));

    // The first frames of a window ask for more by themselves.
    for _ in 0..3 {
        ctx.run_ui(egui::RawInput::default(), |_| ())
            .drop_without_applying_deltas();
    }
    let other = egui::ViewportId::from_hash_of("other");
    ctx.begin_pass(egui::RawInput {
        viewport_id: other,
        viewports: std::iter::once((other, egui::ViewportInfo::default())).collect(),
        ..egui::RawInput::default()
    });
    assert!(!ctx.has_requested_repaint_for(&egui::ViewportId::ROOT));
    queue_rx.recv().await.expect("the event");
    assert!(ctx.has_requested_repaint_for(&egui::ViewportId::ROOT));
    ctx.end_pass().drop_without_applying_deltas();
    task.abort();
}
