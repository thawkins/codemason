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
            .create_memory(&content, "fact", "test", 0.7, &project, "", "", &[])
            .expect("create memory");
    }
    storage
}

fn make_config(max_rows: usize, max_tokens: Option<usize>) -> Config {
    let mut config = Config::default();
    config.memory = MemoryConfig {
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
fn test_memory_section_is_injected_whenever_rows_exist() {
    // The store has no on/off switch, so a configured memory section always
    // injects the rows it can see.
    let dir = PathBuf::from("target/temp/test-memory-always");
    let storage = make_storage_with_memories(&dir, 5, 20);

    let config = make_config(50, None);
    let section = build_memory_prompt_section(&dir, Some(&storage), Some(&config.memory));
    assert!(
        section.contains("## Relevant Memories"),
        "a configured memory section must inject rows: {section}"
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

/// The memory-tools instruction is always present.
///
/// `MEMORY_TOOLS_SECTION` tells the model to store and recall, and the
/// `general` agent's own prompt carries a one-line version of the same. The
/// tools are always available, so both are emitted unconditionally.
#[test]
fn test_memory_instructions_are_always_emitted() {
    let dir = crate::test_temp_dir().expect("tempdir");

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

    let prompt = build(&Config::default());
    assert!(
        prompt.contains("## Memory Tools"),
        "the section must be present"
    );
    assert!(
        prompt.contains("Notes written now save a rediscovery later."),
        "the general agent's reminder must be present"
    );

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

/// With no configuration at all, the sections are unchanged.
#[test]
fn test_memory_instructions_survive_an_absent_config() {
    let dir = crate::test_temp_dir().expect("tempdir");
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

/// M6.6: the process-wide memory-entry token memo is capped. Rendering more
/// memory rows than the cap clears the memo (the estimate is recomputed on the
/// next pass) instead of retaining an entry for every row ever rendered.
#[test]
fn test_entry_token_memo_is_cleared_at_its_cap() {
    let dir = crate::test_temp_dir().expect("tempdir");
    let storage = make_storage_with_memories(dir.path(), 4097, 8);
    let config = make_config(5000, None);

    let section = build_memory_prompt_section(dir.path(), Some(&storage), Some(&config.memory));
    assert!(
        section.contains("## Relevant Memories"),
        "section should have header: {section}"
    );
    assert_eq!(
        section
            .lines()
            .filter(|l| l.starts_with("- [fact]"))
            .count(),
        4097,
        "all rows fit without a token budget or row cap"
    );

    let len = codemason_agent::agent::entry_tokens_cache_len_for_test();
    assert!(
        len <= 4096,
        "the memory-entry token memo must not hold more than its 4096-entry cap, got {len}"
    );
}
