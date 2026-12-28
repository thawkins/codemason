//! What a forge reports about why a pull/merge request cannot land
//! ([`RequestProblem`]), read from the request object the binding path
//! already fetches.
//!
//! The sessions sidebar draws a session row's pull-request badge red on
//! either problem, and the Auto-fix watcher wakes a session for the same two
//! conditions, so these tests pin the parse both rely on: a conflict from
//! `mergeable`/`mergeable_state` on GitHub and `has_conflicts` /
//! `detailed_merge_status` on GitLab, and failed CI from a merge request's
//! head pipeline.

use codemason_agent::project::requests::{RequestInfo, RequestState};
use serde_json::json;

/// The problems GitHub reports for pull request object `pull`.
fn github_problem(pull: serde_json::Value) -> codemason_storage::RequestProblem {
    RequestInfo::from_github(&pull)
        .expect("a pull request")
        .problem
}

/// The problems GitLab reports for merge request object `mr`.
fn gitlab_problem(mr: serde_json::Value) -> codemason_storage::RequestProblem {
    RequestInfo::from_gitlab(&mr)
        .expect("a merge request")
        .problem
}

/// A GitHub pull request object with the fields the parse reads.
fn github_pull(extra: serde_json::Value) -> serde_json::Value {
    let mut pull = json!({
        "number": 7,
        "title": "Fix it",
        "html_url": "https://github.com/o/r/pull/7",
        "state": "open",
        "head": {"ref": "fix", "sha": "abc123"},
    });
    pull.as_object_mut()
        .expect("an object")
        .extend(extra.as_object().cloned().unwrap_or_default());
    pull
}

/// A GitLab merge request object with the fields the parse reads.
fn gitlab_mr(extra: serde_json::Value) -> serde_json::Value {
    let mut mr = json!({
        "iid": 7,
        "title": "Fix it",
        "web_url": "https://gitlab.example.com/o/r/-/merge_requests/7",
        "state": "opened",
        "source_branch": "fix",
        "sha": "abc123",
    });
    mr.as_object_mut()
        .expect("an object")
        .extend(extra.as_object().cloned().unwrap_or_default());
    mr
}

#[test]
fn test_github_pull_request_that_cannot_merge_reports_a_conflict() {
    // `mergeable: false` is the forge saying it cannot land.
    assert!(
        github_problem(github_pull(json!({"mergeable": false}))).conflict,
        "mergeable false is a conflict"
    );
    // `dirty` names the same condition; GitHub sets either depending on how
    // far it has got in computing mergeability.
    assert!(github_problem(github_pull(json!({"mergeable_state": "dirty"}))).conflict);
}

#[test]
fn test_github_pull_request_being_computed_is_not_a_conflict() {
    // `mergeable` is `null` until GitHub has computed it, and the other
    // states are not conflicts, so a badge must not turn red on a guess.
    for extra in [
        json!({"mergeable": null, "mergeable_state": "unknown"}),
        json!({"mergeable": true, "mergeable_state": "clean"}),
        json!({"mergeable": true, "mergeable_state": "blocked"}),
        json!({"mergeable": true, "mergeable_state": "unstable"}),
        json!({"mergeable": true, "mergeable_state": "behind"}),
    ] {
        let problem = github_problem(github_pull(extra.clone()));
        assert!(
            problem.is_clean(),
            "{extra} is not a problem the badge reports"
        );
    }
}

#[test]
fn test_github_pull_request_conflict_names_a_merge_conflict() {
    let problem = github_problem(github_pull(json!({"mergeable": false})));
    assert_eq!(problem.labels(), ["merge conflict"]);
}

#[test]
fn test_gitlab_merge_request_that_cannot_merge_reports_a_conflict() {
    assert!(gitlab_problem(gitlab_mr(json!({"has_conflicts": true}))).conflict);
    // GitLab renamed `merge_status` to `detailed_merge_status`; both spellings
    // are still served, so both are read.
    assert!(gitlab_problem(gitlab_mr(json!({"detailed_merge_status": "conflict"}))).conflict);
    assert!(gitlab_problem(gitlab_mr(json!({"merge_status": "cannot_be_merged"}))).conflict);
}

#[test]
fn test_gitlab_merge_request_that_can_merge_is_clean() {
    let mr = gitlab_mr(json!({
        "has_conflicts": false,
        "detailed_merge_status": "mergeable",
        "merge_status": "can_be_merged",
        "head_pipeline": {"id": 1, "status": "success", "sha": "abc123"},
    }));
    let problem = gitlab_problem(mr);
    assert!(problem.is_clean(), "{problem:?}");
}

#[test]
fn test_gitlab_merge_request_with_a_failed_head_pipeline_reports_failed_ci() {
    let mr = gitlab_mr(json!({
        "head_pipeline": {"id": 1, "status": "failed", "sha": "abc123"},
    }));
    let problem = gitlab_problem(mr);
    assert!(problem.ci_failed, "a failed head pipeline is failed CI");
    assert!(!problem.conflict);
    assert_eq!(problem.labels(), ["CI failed"]);
}

#[test]
fn test_gitlab_merge_request_ignores_a_pipeline_for_another_commit() {
    // A pipeline for a previous head is a stale result: the current commit
    // has not been built yet, so nothing is known to have failed.
    let mr = gitlab_mr(json!({
        "sha": "def456",
        "head_pipeline": {"id": 1, "status": "failed", "sha": "abc123"},
    }));
    assert!(gitlab_problem(mr).is_clean());

    // A pipeline still running has not failed.
    let running = gitlab_mr(json!({
        "head_pipeline": {"id": 1, "status": "running", "sha": "abc123"},
    }));
    assert!(gitlab_problem(running).is_clean());
}

#[test]
fn test_gitlab_merge_request_with_both_problems_names_both() {
    let mr = gitlab_mr(json!({
        "has_conflicts": true,
        "head_pipeline": {"id": 1, "status": "failed", "sha": "abc123"},
    }));
    let problem = gitlab_problem(mr);
    assert!(problem.conflict && problem.ci_failed);
    assert_eq!(problem.labels(), ["CI failed", "merge conflict"]);
}

#[test]
fn test_an_unreadable_request_state_is_not_open() {
    // A state neither parse recognises must not read as open: an open request
    // is what the Auto-fix watcher keeps polling and what a session row counts,
    // so defaulting to open would keep a finished request alive for ever.
    // GitHub checks `state == "open"` (fail closed); GitLab must agree.
    let github = RequestInfo::from_github(&github_pull(json!({"state": "mystery"})))
        .expect("a pull request");
    assert_eq!(
        github.state,
        RequestState::Closed,
        "GitHub: unknown is closed"
    );

    let gitlab =
        RequestInfo::from_gitlab(&gitlab_mr(json!({"state": "mystery"}))).expect("a merge request");
    assert_eq!(
        gitlab.state,
        RequestState::Closed,
        "GitLab: unknown is closed"
    );

    // The states each forge does send still parse.
    for (state, expected) in [
        ("open", RequestState::Open),
        ("closed", RequestState::Closed),
    ] {
        let pull = RequestInfo::from_github(&github_pull(json!({"state": state})))
            .expect("a pull request");
        assert_eq!(pull.state, expected, "GitHub {state}");
    }
    for (state, expected) in [
        ("opened", RequestState::Open),
        ("locked", RequestState::Open),
        ("closed", RequestState::Closed),
        ("merged", RequestState::Merged),
    ] {
        let mr =
            RequestInfo::from_gitlab(&gitlab_mr(json!({"state": state}))).expect("a merge request");
        assert_eq!(mr.state, expected, "GitLab {state}");
    }
}

#[test]
fn test_a_list_read_of_a_pull_request_reports_no_problems() {
    // The list reads do not carry health, so they must not claim a request is
    // clean-and-healthy by accident: they report nothing either way, which
    // leaves a badge as it was.
    let pull = github_pull(json!({"mergeable": true, "mergeable_state": "clean"}));
    let info = RequestInfo::from_github(&pull).expect("a pull request");
    assert!(info.problem.is_clean());
    assert!(
        info.head_sha.is_none(),
        "only the single-request read keeps the head commit"
    );
}

#[test]
fn test_the_target_branch_is_read_from_both_forges() {
    let pull = github_pull(json!({"base": {"ref": "main"}}));
    let github = RequestInfo::from_github(&pull).expect("a pull request");
    assert_eq!(github.target_branch, "main");
    let mr = gitlab_mr(json!({"target_branch": "release"}));
    let gitlab = RequestInfo::from_gitlab(&mr).expect("a merge request");
    assert_eq!(gitlab.target_branch, "release");

    let silent = RequestInfo::from_github(&github_pull(json!({}))).expect("a pull request");
    assert_eq!(silent.target_branch, "");
}
