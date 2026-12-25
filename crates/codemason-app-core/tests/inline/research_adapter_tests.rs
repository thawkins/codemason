//! Inline tests for `research_adapter.rs` - compiled inside the module tree
//! via the `#[path]` delegation left in the source file
//! (ANTIPAT M2 inline-test migration; no behaviour change).

use super::*;
use codemason_research::ResearchManager;
use std::path::PathBuf;
use std::sync::Arc;

#[test]
fn test_parse_websearch_output() {
    let text = "1. Example Site\n   https://example.com\n   A useful example page.\n2. Another Site\n   https://another.example.com\n";
    let hits = parse_websearch_output(text);
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].title, "Example Site");
    assert_eq!(hits[0].url, "https://example.com");
    assert_eq!(hits[0].snippet, "A useful example page.");
    assert_eq!(hits[1].title, "Another Site");
    assert_eq!(hits[1].url, "https://another.example.com");
}

#[test]
fn test_build_research_session_wires_available_tools() {
    use codemason_agent::{event::EventBus, tool::create_default_registry};
    let registry = Arc::new(create_default_registry());
    let manager = ResearchManager::new("research");
    let session = build_research_session(
        &registry,
        manager,
        "test-session".into(),
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
        Arc::new(EventBus::new(256)),
        None,
        None,
        None,
        None,
        None,
        codemason_research::DEFAULT_MAX_QUERIES,
    );
    let debug = format!("{:?}", session);
    assert!(
        debug.contains("has_web: true"),
        "default registry should provide websearch+webfetch tools: {debug}"
    );
    assert!(
        debug.contains("has_local: true"),
        "default registry should provide glob/grep/read/list tools: {debug}"
    );
}

/// The card is built from the notices, so a change of a stage arrives whole.
#[test]
fn test_recipe_events_publish_the_whole_event() {
    use codemason_research::{RecipeEvent, SessionEvent, SessionObserver, StageState};
    let bus = Arc::new(EventBus::new(16));
    let mut notices = bus.subscribe();
    let observer = TuiResearchObserver {
        app_event_bus: bus,
        session_id: "s".into(),
        name: "n".into(),
        topic: "t".into(),
    };
    let change = RecipeEvent::stage(1, StageState::Running, "");
    observer.on_event(SessionEvent::Recipe(change.clone()));
    let Ok(codemason_types::event::Event::AgentNotice {
        session_id,
        message,
    }) = notices.try_recv()
    else {
        panic!("a notice was published");
    };
    assert_eq!(session_id, "s");
    let decoded = crate::research_progress::decode_progress_event(&message).expect("it decodes");
    assert_eq!((decoded.name.as_str(), decoded.recipe), ("n", Some(change)));
    observer.on_event(SessionEvent::WebQuerySearched { query: "q".into() });
    assert!(notices.try_recv().is_ok(), "other events still are");
}
