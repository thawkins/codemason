//! The synchronous git context (the `/context` view's first frame, and any
//! prompt built without a cached git section) says what the agent loop's
//! asynchronous one says (deep-refactor audit 2026-12-05, AG3-04). The two
//! were separate copies: the sync one had no top-authors or origin-HEAD
//! section and no timeout, so `/context` counted a section the model never
//! received.

use std::path::Path;
use std::process::Command;

use codemason_agent::agent::{AgentInfo, build_system_prompt};

/// Runs git in `dir` with no user or system config, asserting success.
fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Context Author")
        .env("GIT_AUTHOR_EMAIL", "author@example.invalid")
        .env("GIT_COMMITTER_NAME", "Context Author")
        .env("GIT_COMMITTER_EMAIL", "author@example.invalid")
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

#[test]
fn test_git_context_sync_matches_the_agent_loops_sections() {
    // Git context is a process-wide switch another test turns off (and back
    // on) under this lock.
    let _lock = crate::global_env_lock();
    let scratch = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/temp");
    std::fs::create_dir_all(&scratch).expect("scratch root");
    let repo = tempfile::Builder::new()
        .prefix("git_context_sync")
        .tempdir_in(&scratch)
        .expect("repo dir");
    let dir = repo.path();
    git(dir, &["init", "--quiet", "--initial-branch=trunk"]);
    std::fs::write(dir.join("README.md"), "fixture\n").expect("write");
    git(dir, &["add", "README.md"]);
    git(dir, &["commit", "--quiet", "-m", "first commit"]);

    let prompt = build_system_prompt(&AgentInfo::new("general", "General"), dir, "", None);
    assert!(prompt.contains("**Branch:** trunk"), "{prompt}");
    assert!(prompt.contains("first commit"), "{prompt}");
    assert!(
        prompt.contains("**Top Authors:**") && prompt.contains("Context Author"),
        "the sync context lacks the authors section the agent loop sends: {prompt}"
    );
}
