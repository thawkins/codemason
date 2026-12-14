//! Tests for the Context side panel (spec `contextpanel`).
//!
//! - **T-007**: Compute skills, memory and AGENTS.md partition sizes.
//!   Also covers the FR-005 system-prompt estimate used by the partitions.

mod support;

#[test]
fn test_system_prompt_token_count_is_positive() {
    // FR-005: the assembled system prompt is never empty (the builder always
    // appends the reasoning-tool guidance), so the estimate must be positive.
    let app = support::make_app();
    let count = app.system_prompt_token_count();
    assert!(
        count > 0,
        "system prompt token count should be positive; got {count}"
    );
}

#[test]
fn test_prompt_sub_partitions_fit_inside_system_prompt() {
    // FR-009: skills, memory and AGENTS.md are slices of the assembled system
    // prompt, so the snapshot the panel draws never shows one larger than the
    // whole prompt.
    let app = support::make_app();
    let snap = app.context_partition_snapshot();
    let total = snap.system_prompt_tokens;
    assert!(total > 0, "system prompt estimate is positive");
    assert!(
        snap.agents_md_tokens <= total,
        "AGENTS.md partition larger than system prompt: {snap:?}"
    );
    assert!(
        snap.memory_tokens <= total,
        "memory partition larger than system prompt: {snap:?}"
    );
    assert!(
        snap.skills_tokens <= total,
        "skills partition larger than system prompt: {snap:?}"
    );
}
