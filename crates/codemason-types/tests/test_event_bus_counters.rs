//! Tests for the shared [`EventBus`] counters.

use codemason_types::event::EventBus;

#[test]
fn test_event_bus_step_and_tool_call_counters_are_independent() {
    let bus = EventBus::new(64);

    // Loop step counter is set explicitly.
    bus.set_step("sess-a", 3);
    assert_eq!(bus.current_step("sess-a"), 3);
    assert_eq!(bus.current_tool_calls("sess-a"), 0);

    // Tool-call counter is incremented independently.
    bus.increment_tool_calls("sess-a");
    bus.increment_tool_calls("sess-a");
    assert_eq!(bus.current_tool_calls("sess-a"), 2);
    // Step counter is untouched.
    assert_eq!(bus.current_step("sess-a"), 3);
}

#[test]
fn test_set_step_zero_clears_tool_call_counter() {
    let bus = EventBus::new(64);

    bus.set_step("sess-a", 2);
    bus.increment_tool_calls("sess-a");
    bus.increment_tool_calls("sess-a");
    assert_eq!(bus.current_step("sess-a"), 2);
    assert_eq!(bus.current_tool_calls("sess-a"), 2);

    // Resetting the step counter (used at the start of a new run) also resets
    // tool-call count so the UI starts from zero.
    bus.set_step("sess-a", 0);
    assert_eq!(bus.current_step("sess-a"), 0);
    assert_eq!(bus.current_tool_calls("sess-a"), 0);
}

#[test]
fn test_tool_call_counter_per_session() {
    let bus = EventBus::new(64);

    bus.increment_tool_calls("sess-a");
    bus.increment_tool_calls("sess-b");
    bus.increment_tool_calls("sess-b");

    assert_eq!(bus.current_tool_calls("sess-a"), 1);
    assert_eq!(bus.current_tool_calls("sess-b"), 2);
    assert_eq!(bus.current_tool_calls("sess-c"), 0);
}

#[test]
fn test_publish_with_multibyte_session_id_does_not_panic() {
    // SEC-codemason-types-005 (SECTASKS T-035): the dropped-event warning used to
    // slice the session id by byte offset, which panicked for a non-ASCII id.
    // The id is unvalidated caller-supplied data, so publishing with no
    // subscribers must never panic.
    use codemason_types::event::Event;

    let bus = EventBus::new(4);
    let id = "😀aaaaaaa";
    bus.set_step(id, 1);
    // No subscribers: `publish` takes the `trace_no_subscribers` path.
    bus.publish(Event::AgentNotice {
        session_id: id.to_string(),
        message: "dropped".to_string(),
    });
    assert_eq!(bus.current_step(id), 1);
}

#[test]
fn test_publish_with_short_multibyte_session_id_does_not_panic() {
    use codemason_types::event::Event;

    let bus = EventBus::new(4);
    let id = "😀";
    bus.set_step(id, 2);
    bus.publish(Event::AgentNotice {
        session_id: id.to_string(),
        message: "dropped".to_string(),
    });
    assert_eq!(bus.current_step(id), 2);
}

/// A [`tracing_subscriber::fmt::MakeWriter`] that appends every log line to a
/// shared buffer, so a test can read back what was logged.
#[derive(Clone, Default)]
struct CapturedLog(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for CapturedLog {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("log buffer").extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CapturedLog {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

#[test]
fn test_publish_with_no_subscribers_logs_nothing_at_warn() {
    // A headless run (`cdmn workflow run`) publishes events that no UI is
    // listening for. That is normal, so it must not fill the terminal with a
    // WARN line per event.
    use codemason_types::event::Event;

    let log = CapturedLog::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(log.clone())
        .with_max_level(tracing::Level::WARN)
        .with_ansi(false)
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        let bus = EventBus::new(4);
        bus.set_step("sess-quiet", 1);
        bus.publish(Event::SessionCreated {
            session_id: "sess-quiet".to_string(),
        });
        bus.publish(Event::SessionCreated {
            session_id: "sess-other".to_string(),
        });
    });

    let text = String::from_utf8(log.0.lock().expect("log buffer").clone()).expect("utf8");
    assert!(
        !text.contains("Event dropped"),
        "no-subscriber drops were logged at WARN: {text}"
    );
}
