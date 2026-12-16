//! F022: the synchronous README fallback (`read_readme`, used when a prompt is
//! built without a cached README section, e.g. the `/context` first frame)
//! discovers the README and caps it exactly as the cached
//! `collect_readme_context` path does.
//!
//! Before the fix `read_readme` opened only `<working_dir>/README.md` and
//! embedded the whole file: a lowercase README was missed and a long one
//! injected unbounded content into the system prompt.

use std::sync::Arc;

use codemason_agent::agent::{AgentInfo, build_system_prompt, collect_prompt_context};

// The env lock is held across the awaited call on purpose: another test flips
// the process-wide README switch, which changes both sections.
#[allow(clippy::await_holding_lock)]
#[tokio::test]
async fn sync_readme_fallback_matches_the_cached_readme_section() {
    let _lock = crate::global_env_lock();
    let dir = crate::test_temp_dir().expect("tempdir");
    // Lowercase name: only the shared discovery finds it. It lives in the
    // working directory, so no parent directory is searched.
    let body: String = (1..=600).map(|i| format!("readme-line-{i}\n")).collect();
    std::fs::write(dir.path().join("readme.md"), &body).expect("write readme");

    let (_git, cached_readme, _agents_md, file_tree) = collect_prompt_context(dir.path()).await;
    assert!(
        cached_readme.contains("readme-line-1"),
        "the cached README section must find the lowercase readme: {cached_readme}"
    );
    assert_eq!(
        cached_readme.matches("readme-line-").count(),
        500,
        "the cached README section is capped at 500 lines"
    );
    assert!(cached_readme.contains("*(truncated to first 500 lines)*"));

    let mut agent = AgentInfo::new("general", "General-purpose agent");
    agent.prompt = Some(Arc::from("You are helpful."));
    let prompt = build_system_prompt(&agent, dir.path(), &file_tree, None);
    assert!(
        prompt.contains(&cached_readme),
        "the sync README fallback must emit the same section as the cached path"
    );
    assert!(
        !prompt.contains("readme-line-501"),
        "the sync fallback must not embed the whole README"
    );
}
