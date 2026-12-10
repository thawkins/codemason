//! Integration tests for the `websearch` config section's effect on the
//! `mf_search` orchestrator: a switch the reader turned off keeps its engine
//! out of the search, even with its API key stored.
//!
//! No test makes a network request: `build_orchestrator` and `engine_status`
//! only wire the backends up.

use codemason_config::Config;
use codemason_tools_extended::ToolContext;
use codemason_tools_extended::masterfetch::tools::search_tool::{EngineStatus, MfSearchTool};

/// A [`ToolContext`] carrying `config`.
fn ctx_with(config: Config) -> ToolContext {
    ToolContext {
        session_id: "test".to_string(),
        working_dir: crate::test_temp_root(),
        event_bus: std::sync::Arc::new(codemason_types::event::EventBus::new(64)),
        storage: None,
        code_index: None,
        config: Some(std::sync::Arc::new(config)),
        read_timestamps: std::sync::Arc::new(std::sync::RwLock::new(
            std::collections::HashMap::new(),
        )),
        canonical_cache: None,
        allowed_roots: Vec::new(),
    }
}

/// A config with every keyed engine's API key set, so the only thing that can
/// keep an engine out of the orchestrator is a switch.
fn every_key() -> Config {
    let mut config = Config::default();
    config.langsearch_api_key = Some("ls-test-key".to_string());
    config.tavily_api_key = Some("tvly-test-key".to_string());
    config.perplexity_api_key = Some("pplx-test-key".to_string());
    config.exa_api_key = Some("exa-test-key".to_string());
    config.serper_api_key = Some("serper-test-key".to_string());
    config
}

/// The status row of the engine with `name`.
fn status_of(status: &[EngineStatus], name: &str) -> EngineStatus {
    status
        .iter()
        .find(|e| e.name == name)
        .unwrap_or_else(|| panic!("{name} is missing from the status rows"))
        .clone()
}

#[test]
fn test_every_engine_with_a_key_is_wired_when_nothing_is_switched_off() {
    let orchestrator = MfSearchTool::build_orchestrator(&ctx_with(every_key()));
    let names = orchestrator.engine_names();
    for engine in [
        "openalex",
        "wikipedia",
        "langsearch",
        "tavily",
        "perplexity",
        "exa",
        "serper",
    ] {
        assert!(
            names.contains(&engine),
            "{engine} must be wired when nothing is switched off; wired: {names:?}"
        );
    }
}

#[test]
fn test_a_switched_off_engine_keeps_its_key_but_is_not_wired() {
    let mut config = every_key();
    config.websearch.set_enabled("tavily", false);
    let orchestrator = MfSearchTool::build_orchestrator(&ctx_with(config.clone()));
    let names = orchestrator.engine_names();
    assert!(
        !names.contains(&"tavily"),
        "a switched-off engine must not be wired even with its key set; wired: {names:?}"
    );
    assert_eq!(
        config.tavily_api_key.as_deref(),
        Some("tvly-test-key"),
        "the key stays stored so switching back on needs no retyping"
    );
    for engine in [
        "openalex",
        "wikipedia",
        "langsearch",
        "perplexity",
        "exa",
        "serper",
    ] {
        assert!(
            names.contains(&engine),
            "{engine} was not switched off and must still be wired; wired: {names:?}"
        );
    }
}

#[test]
fn test_every_engine_name_can_be_switched_off() {
    for engine in codemason_config::SEARCH_ENGINES {
        let mut config = every_key();
        config.websearch.set_enabled(engine, false);
        let orchestrator = MfSearchTool::build_orchestrator(&ctx_with(config));
        let names = orchestrator.engine_names();
        assert!(
            !names.contains(engine),
            "{engine} is named in SEARCH_ENGINES, so switching it off must keep it out; \
             wired: {names:?}"
        );
    }
}

#[test]
fn test_a_switched_off_engine_reports_as_off_rather_than_failed() {
    let mut config = Config::default();
    config.websearch.set_enabled("langsearch", false);
    let status = MfSearchTool::engine_status(&ctx_with(config));
    let langsearch = status_of(&status, "LangSearch");
    assert!(!langsearch.in_use, "a switched-off engine is not in use");
    assert!(
        !langsearch.failed,
        "a switched-off engine is off on purpose, not failed for a missing key"
    );
}

#[test]
fn test_a_switched_off_keyless_engine_is_not_wired() {
    let mut config = Config::default();
    config.websearch.set_enabled("wikipedia", false);
    let orchestrator = MfSearchTool::build_orchestrator(&ctx_with(config));
    let names = orchestrator.engine_names();
    assert!(
        !names.contains(&"wikipedia"),
        "the keyless engines answer to the switch too; wired: {names:?}"
    );
    assert!(
        names.contains(&"openalex"),
        "the other keyless engine is untouched; wired: {names:?}"
    );
}

#[test]
fn test_a_context_with_no_config_wires_every_engine_it_can() {
    let ctx = ToolContext {
        session_id: "test".to_string(),
        working_dir: crate::test_temp_root(),
        event_bus: std::sync::Arc::new(codemason_types::event::EventBus::new(64)),
        storage: None,
        code_index: None,
        config: None,
        read_timestamps: std::sync::Arc::new(std::sync::RwLock::new(
            std::collections::HashMap::new(),
        )),
        canonical_cache: None,
        allowed_roots: Vec::new(),
    };
    let orchestrator = MfSearchTool::build_orchestrator(&ctx);
    let names = orchestrator.engine_names();
    assert!(
        names.contains(&"openalex") && names.contains(&"wikipedia"),
        "a context with no config has no switches, so the keyless engines run: {names:?}"
    );
}
