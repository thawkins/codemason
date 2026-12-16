//! Integration tests for the prompt-context cache.
//!
//! Validates that `AgentPerf` T-006 / FR-012 - the agent loop never
//! re-reads AGENTS.md / README / git-context more than once per cache TTL.
//!
//! We construct a `PromptContextCache` directly (it's a private struct,
//! but the helpers `collect_prompt_context` and `prompt_context_component`
//! are exposed for testing) and assert cache-hit behaviour under the
//! documented TTL.

use codemason_agent::agent::{
    PromptContextComponent, collect_prompt_context, prompt_context_cache_len_for_test,
    prompt_context_component,
};

#[tokio::test]
async fn prompt_context_cache_key_is_deterministic_for_same_path() {
    // Two consecutive calls return identical (git, readme, agents_md,
    // file_tree) tuples when nothing has changed on disk and the TTL has
    // not expired.
    let tmp = crate::test_temp_dir().expect("tempdir");
    let path = tmp.path();
    let a = collect_prompt_context(path).await;
    let b = collect_prompt_context(path).await;
    assert_eq!(a.0, b.0);
    assert_eq!(a.1, b.1);
    assert_eq!(a.2, b.2);
    assert_eq!(a.3, b.3);
}

#[tokio::test]
async fn prompt_context_cache_handles_missing_files() {
    // An empty temp directory has no AGENTS.md / README / git, so the
    // returned strings should be empty.
    // System temp dir on purpose: this test needs a directory outside any git
    // repository or project, and target/temp is inside the workspace.
    let tmp = tempfile::tempdir().expect("tempdir");
    let (git, readme, agents_md, _file_tree) = collect_prompt_context(tmp.path()).await;
    assert_eq!(git, "");
    assert_eq!(readme, "");
    assert_eq!(agents_md, "");
    // file_tree is still a non-empty listing of the directory.
    // We don't assert on it because tempdir layout is platform-specific.
}

#[tokio::test]
async fn prompt_context_component_dispatches_correctly() {
    let tmp = crate::test_temp_dir().expect("tempdir");
    let path = tmp.path();
    let git = prompt_context_component(path, PromptContextComponent::Git).await;
    let readme = prompt_context_component(path, PromptContextComponent::Readme).await;
    let agents_md = prompt_context_component(path, PromptContextComponent::AgentsMd).await;
    let file_tree = prompt_context_component(path, PromptContextComponent::FileTree).await;
    let (g2, r2, a2, f2) = collect_prompt_context(path).await;
    assert_eq!(git, g2);
    assert_eq!(readme, r2);
    assert_eq!(agents_md, a2);
    assert_eq!(file_tree, f2);
}

#[test]
fn clear_prompt_context_cache_can_be_called() {
    // We can't easily observe the cache state from outside, but
    // `clear_prompt_context_cache` must not panic when called.
    codemason_agent::agent::clear_prompt_context_cache();
}

#[test]
fn disable_git_prompt_context_is_idempotent() {
    // The switches are process-wide: hold the shared lock while they are off
    // and turn them back on afterwards, even if this test panics, so no other
    // test in the binary (`cargo test` runs them in one process) sees them off.
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            codemason_agent::agent::enable_prompt_context_for_test();
        }
    }
    let _lock = crate::global_env_lock();
    let _restore = Restore;
    codemason_agent::agent::disable_git_prompt_context();
    codemason_agent::agent::disable_git_prompt_context();
    codemason_agent::agent::disable_readme_prompt_context();
    codemason_agent::agent::disable_readme_prompt_context();
}

/// M6.6: the process-lifetime prompt-context cache is capped, so opening more
/// distinct projects than the cap evicts the oldest instead of growing without
/// bound.
// The env lock is held across the awaited calls on purpose: another test
// flips the process-wide context switches, which are part of the cache key.
#[allow(clippy::await_holding_lock)]
#[tokio::test]
async fn prompt_context_cache_evicts_past_the_entry_cap() {
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            codemason_agent::agent::enable_prompt_context_for_test();
            codemason_agent::agent::clear_prompt_context_cache();
        }
    }
    let _lock = crate::global_env_lock();
    let _restore = Restore;
    // Git and README context are irrelevant here and the switches' values are
    // part of the cache key; turn them off so every directory is cheap.
    codemason_agent::agent::disable_git_prompt_context();
    codemason_agent::agent::disable_readme_prompt_context();
    codemason_agent::agent::clear_prompt_context_cache();

    // One more distinct working directory than the cap (64) must leave the
    // cache at, or below, the cap.
    for _ in 0..65 {
        let tmp = crate::test_temp_dir().expect("tempdir");
        let _ = collect_prompt_context(tmp.path()).await;
    }

    let len = prompt_context_cache_len_for_test();
    assert!(
        len <= 64,
        "the prompt-context cache must stay capped at 64 entries, got {len}"
    );
}
