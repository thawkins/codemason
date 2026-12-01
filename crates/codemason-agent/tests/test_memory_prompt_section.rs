//! Tests for token-budget memory injection into the system prompt.

use std::path::PathBuf;

use codemason_agent::agent::{
    AgentInfo, build_memory_prompt_section, build_system_prompt_with_storage_and_memory_and_config,
};
use codemason_config::{Config, MemoryConfig, config::RetrievalConfig};
use codemason_storage::Storage;

fn make_storage_with_memories(dir: &std::path::Path, count: usize, content_len: usize) -> Storage {
    let storage = Storage::open_in_memory().expect("in-memory storage");
    let project = dir.to_string_lossy().to_string();
    for i in 0..count {
        let content = format!("memory-{i}-{}", "x".repeat(content_len));
        storage
            .create_memory(&content, "fact", "test", 0.7, &project, "", &[])
            .expect("create memory");
    }
    storage
}

fn make_config(max_rows: usize, max_tokens: Option<usize>) -> Config {
    let mut config = Config::default();
    config.memory = MemoryConfig {
        enabled: true,
        structured: Default::default(),
        retrieval: RetrievalConfig {
            max_memories_per_prompt: max_rows,
            max_memory_tokens: max_tokens,
            recency_weight: 0.3,
            relevance_weight: 0.7,
        },
        auto_extract: Default::default(),
        decay: Default::default(),
        cross_project: Default::default(),
    };
    config
}

#[test]
fn test_default_budget_includes_many_memories() {
    let dir = PathBuf::from("target/temp/test-memory-budget");
    let storage = make_storage_with_memories(&dir, 150, 200);
    let config = make_config(200, Some(4_000));

    let section = build_memory_prompt_section(&dir, Some(&storage), Some(&config.memory));

    assert!(
        section.contains("## Relevant Memories"),
        "section should have header: {section}"
    );
    let kept = section
        .lines()
        .filter(|l| l.starts_with("- [fact]"))
        .count();
    assert!(
        kept > 5,
        "default 4000-token budget should include more than the old 5-memory cap; got {kept}\n{section}"
    );
    assert!(
        section.contains("omitted"),
        "when rows exceed the budget a truncation note should be present: {section}"
    );
}

#[test]
fn test_small_budget_caps_injection() {
    let dir = PathBuf::from("target/temp/test-memory-small-budget");
    let storage = make_storage_with_memories(&dir, 10, 200);
    let config = make_config(100, Some(50));

    let section = build_memory_prompt_section(&dir, Some(&storage), Some(&config.memory));
    let kept = section
        .lines()
        .filter(|l| l.starts_with("- [fact]"))
        .count();

    assert_eq!(
        kept, 0,
        "a 50-token budget cannot fit a 200-char memory entry after the header; got {kept}\n{section}"
    );
}

#[test]
fn test_row_cap_limits_fetch_when_budget_disabled() {
    let dir = PathBuf::from("target/temp/test-memory-row-cap");
    let storage = make_storage_with_memories(&dir, 20, 10);
    let config = make_config(3, None);

    let section = build_memory_prompt_section(&dir, Some(&storage), Some(&config.memory));
    let kept = section
        .lines()
        .filter(|l| l.starts_with("- [fact]"))
        .count();

    assert_eq!(
        kept, 3,
        "when max_memory_tokens is None, max_memories_per_prompt should be the hard cap; got {kept}\n{section}"
    );
    assert!(
        !section.contains("omitted"),
        "count-cap path should not emit a token-budget truncation note: {section}"
    );
}

#[test]
fn test_infinite_budget_includes_all_rows() {
    let dir = PathBuf::from("target/temp/test-memory-infinite");
    let storage = make_storage_with_memories(&dir, 7, 20);
    let config = make_config(100, None);

    let section = build_memory_prompt_section(&dir, Some(&storage), Some(&config.memory));
    let kept = section
        .lines()
        .filter(|l| l.starts_with("- [fact]"))
        .count();

    assert_eq!(
        kept, 7,
        "with max_memory_tokens=None and max_memories_per_prompt=100, all 7 rows should be injected; got {kept}\n{section}"
    );
}

#[test]
fn test_disabled_memory_config_suppresses_prompt_section() {
    // `memory.enabled` is the master switch and `memory.structured.enabled`
    // gates this store specifically. Neither was read before, so disabling
    // memory changed only the `/doctor` status line while the prompt kept
    // injecting rows the operator had asked not to collect.
    let dir = PathBuf::from("target/temp/test-memory-disabled");
    let storage = make_storage_with_memories(&dir, 5, 20);

    for disable in ["memory", "structured"] {
        let mut config = make_config(50, None);
        if disable == "memory" {
            config.memory.enabled = false;
        } else {
            config.memory.structured.enabled = false;
        }

        let section = build_memory_prompt_section(&dir, Some(&storage), Some(&config.memory));
        assert!(
            section.is_empty(),
            "{disable} disabled must suppress the section entirely; got {section}"
        );
    }

    // The enabled default still injects.
    let config = make_config(50, None);
    let section = build_memory_prompt_section(&dir, Some(&storage), Some(&config.memory));
    assert!(
        section.contains("## Relevant Memories"),
        "enabled config must still inject: {section}"
    );
}

#[test]
fn test_no_config_keeps_legacy_injection() {
    // A missing config means "nothing was configured", not "memory is off":
    // the config gate in `build_memory_prompt_section` is an operator's explicit
    // opt-out, so a caller that passes no config keeps the pre-gate behaviour
    // and still injects.
    let dir = PathBuf::from("target/temp/test-memory-no-config");
    let storage = make_storage_with_memories(&dir, 3, 20);

    let section = build_memory_prompt_section(&dir, Some(&storage), None);
    assert!(
        section.contains("## Relevant Memories"),
        "without a memory config the legacy injection must be unchanged: {section}"
    );
}

/// The memory-tools instruction follows the same switches as the tools.
///
/// `MEMORY_TOOLS_SECTION` tells the model to store and recall; the `general`
/// agent's own prompt carries a one-line version of the same. Both were emitted
/// unconditionally, so disabling memory left a prompt ordering calls that could
/// only refuse.
#[test]
fn test_memory_instructions_follow_the_memory_switches() {
    let dir = tempfile::tempdir().expect("tempdir");

    let mut agent = AgentInfo::new("general", "g");
    agent.max_steps = Some(5);
    agent.prompt = Some("You are a coding agent.".into());

    let build = |config: &Config| {
        build_system_prompt_with_storage_and_memory_and_config(
            &agent,
            dir.path(),
            "tree",
            None,
            Some(""),
            Some(""),
            None,
            None,
            None,
            None,
            Some(config),
        )
    };

    let enabled = build(&Config::default());
    assert!(
        enabled.contains("## Memory Tools"),
        "the section must be present while memory is on"
    );
    assert!(
        enabled.contains("Notes written now save a rediscovery later."),
        "the general agent's reminder must be present while memory is on"
    );

    for disable in ["memory", "structured"] {
        let mut config = Config::default();
        if disable == "memory" {
            config.memory.enabled = false;
        } else {
            config.memory.structured.enabled = false;
        }

        let prompt = build(&config);
        assert!(
            !prompt.contains("## Memory Tools"),
            "{disable} disabled must drop the memory-tools section"
        );
        assert!(
            !prompt.contains("Notes written now save a rediscovery later."),
            "{disable} disabled must drop the general agent's reminder"
        );
        // The rest of the prompt is untouched.
        assert!(prompt.contains("## Reasoning Tool"), "{disable}");
    }

    // A non-`general` agent never carries the reminder, but keeps the section.
    let mut other = AgentInfo::new("rust-coder", "r");
    other.max_steps = Some(5);
    other.prompt = Some("You are a Rust coder.".into());
    let prompt = build_system_prompt_with_storage_and_memory_and_config(
        &other,
        dir.path(),
        "tree",
        None,
        Some(""),
        Some(""),
        None,
        None,
        None,
        None,
        Some(&Config::default()),
    );
    assert!(prompt.contains("## Memory Tools"));
    assert!(
        !prompt.contains("Notes written now save a rediscovery later."),
        "the reminder belongs to the general agent only"
    );
}

/// With no configuration at all, the sections stay as they were.
///
/// An absent config means "nothing was configured", which the tool gate treats
/// as enabled; the prompt must agree, or a hand-built harness would lose the
/// instruction while the tools still worked.
#[test]
fn test_memory_instructions_survive_an_absent_config() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut agent = AgentInfo::new("general", "g");
    agent.max_steps = Some(5);
    agent.prompt = Some("You are a coding agent.".into());

    let prompt = build_system_prompt_with_storage_and_memory_and_config(
        &agent,
        dir.path(),
        "tree",
        None,
        Some(""),
        Some(""),
        None,
        None,
        None,
        None,
        None,
    );
    assert!(prompt.contains("## Memory Tools"));
    assert!(prompt.contains("Notes written now save a rediscovery later."));
}
