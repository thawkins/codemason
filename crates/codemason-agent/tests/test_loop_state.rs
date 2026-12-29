//! External tests for `session/loop_state.rs` (spec `agentloop`, task
//! T-001): `LoopSpec` restriction predicates, `StopCondition` mapping, and
//! `LoopTracker` budget-gate behaviour (FR-006, FR-013, FR-014).
//!
//! The module is also compiled inline (via `#[path]` include in the source)
//! for private-field access; the tests here run through the public API.

// Pedantic-level warnings on collection-emptiness asserts are accepted in
// this suite (same treatment as the pre-agentloop test files).

use codemason_agent::session::loop_state::{LoopSpec, LoopTracker, StopCondition};

// --- LoopSpec construction -------------------------------------------------

#[test]
fn test_loop_spec_new_defaults_checkpoints_on_and_no_limits() {
    let spec = LoopSpec::new("coder", "all existing tests should pass");
    assert_eq!(spec.agent, "coder");
    assert_eq!(spec.goal, "all existing tests should pass");
    assert!(spec.verify_cmd.is_none());
    assert_eq!(spec.scope, [] as [std::string::String; 0]);
    assert_eq!(spec.read_only, [] as [std::string::String; 0]);
    assert_eq!(spec.tool_set, [] as [std::string::String; 0]);
    assert!(spec.max_steps.is_none());
    assert!(spec.cost_limit.is_none());
    // Checkpoints default on (destructive-action safety, FR-015).
    assert!(spec.checkpoints);
}

#[test]
fn test_loop_spec_has_scope_and_has_tool_set() {
    let mut spec = LoopSpec::new("coder", "goal");
    assert!(!spec.has_scope());
    assert!(!spec.has_tool_set());

    spec.scope = vec!["src/**".to_string()];
    spec.tool_set = vec!["read".to_string()];
    assert!(spec.has_scope());
    assert!(spec.has_tool_set());
}

// --- StopCondition mapping -------------------------------------------------

#[test]
fn test_stop_condition_labels() {
    for (condition, label) in [
        (StopCondition::GoalAchieved, "completed"),
        (StopCondition::UnrecoverableError, "error"),
        (StopCondition::BudgetExhausted, "budget_exhausted"),
        (StopCondition::HumanIntervention, "interrupted"),
    ] {
        assert_eq!(condition.as_str(), label);
    }
}

#[test]
fn test_stop_condition_success_only_goal_achieved() {
    assert!(StopCondition::GoalAchieved.is_success());
    assert!(!StopCondition::UnrecoverableError.is_success());
    assert!(!StopCondition::BudgetExhausted.is_success());
    assert!(!StopCondition::HumanIntervention.is_success());
}

// --- LoopTracker: budget gates (FR-013 / FR-014) ---------------------------

#[test]
fn test_tracker_step_budget_breach_before_request() {
    let mut tracker = LoopTracker::with_budgets(Some(2), None);
    // Two iterations fit within the budget.
    assert!(tracker.begin_step());
    assert!(tracker.begin_step());
    assert_eq!(tracker.steps(), 2);
    // FR-013: the gate fires BEFORE a third request is sent.
    assert_eq!(
        tracker.budget_breach(),
        Some(StopCondition::BudgetExhausted)
    );
    assert!(!tracker.begin_step());
    assert_eq!(tracker.steps(), 2);
}

#[test]
fn test_tracker_token_budget_breach_before_request() {
    let mut tracker = LoopTracker::with_budgets(None, Some(1500));
    assert!(tracker.budget_breach().is_none());
    tracker.record_tokens(700, 300); // 1000 total, under the limit
    assert!(tracker.budget_breach().is_none());
    tracker.record_tokens(600, 0); // 1600 total, breaches 1500
    // FR-014: gate fires before the next request.
    assert_eq!(
        tracker.budget_breach(),
        Some(StopCondition::BudgetExhausted)
    );
    assert!(!tracker.begin_step());
}

#[test]
fn test_tracker_unbounded_budgets_never_breach() {
    let mut tracker = LoopTracker::with_budgets(None, None);
    for _ in 0..100 {
        assert!(tracker.begin_step());
    }
    assert!(tracker.budget_breach().is_none());
    tracker.record_tokens(u64::MAX, 10); // saturating, must not panic
    assert!(tracker.budget_breach().is_none());
}

#[test]
fn test_tracker_stop_is_idempotent_first_condition_wins() {
    let mut tracker = LoopTracker::with_budgets(Some(5), None);
    assert!(tracker.stop_condition().is_none());
    assert!(!tracker.is_stopped());
    let first = tracker.stop(StopCondition::BudgetExhausted);
    assert_eq!(first, StopCondition::BudgetExhausted);
    assert!(tracker.is_stopped());
    // FR-017: once stopped, a later condition cannot override.
    let second = tracker.stop(StopCondition::HumanIntervention);
    assert_eq!(second, StopCondition::BudgetExhausted);
    assert_eq!(
        tracker.stop_condition(),
        Some(StopCondition::BudgetExhausted)
    );
    // No steps may begin after the stop flag is set.
    assert!(!tracker.begin_step());
}

#[test]
fn test_tracker_consecutive_failures_stop_at_allowance() {
    let mut tracker = LoopTracker::with_budgets(None, None);
    // Allowance is 3: three failures in a row are still tolerated.
    assert!(!tracker.record_failure());
    assert!(!tracker.record_failure());
    assert!(!tracker.record_failure());
    assert_eq!(tracker.consecutive_failures(), 3);
    // The fourth consecutive failure exceeds the allowance.
    assert!(tracker.record_failure());
    // A success resets the counter.
    tracker.record_success();
    assert_eq!(tracker.consecutive_failures(), 0);
    assert!(!tracker.record_failure());
}

// --- LoopTracker from LoopSpec ---------------------------------------------

#[test]
fn test_tracker_new_applies_spec_budgets() {
    let spec = LoopSpec {
        max_steps: Some(7),
        cost_limit: Some(20000),
        ..LoopSpec::new("coder", "goal")
    };
    let mut tracker = LoopTracker::new(&spec);
    assert_eq!(tracker.steps(), 0);
    assert!(tracker.budget_breach().is_none());
    for _ in 0..7 {
        assert!(tracker.begin_step());
    }
    assert_eq!(
        tracker.budget_breach(),
        Some(StopCondition::BudgetExhausted)
    );
    tracker.record_tokens(20_000, 0);
    // Step budget fires first but both gates point at the same condition.
    assert_eq!(tracker.stop_condition(), None);
    let breach = tracker.budget_breach().unwrap();
    assert_eq!(breach, StopCondition::BudgetExhausted);
    tracker.stop(breach);
    assert!(tracker.is_stopped());
}

// --- LoopSpec restriction predicates (used by T-009) ------------------------

#[test]
fn test_spec_allows_tool_with_and_without_tool_set() {
    let mut spec = LoopSpec::new("coder", "goal");
    // No tool set: every tool allowed (FR-008 "empty list means all tools").
    assert!(spec.allows_tool("read"));
    assert!(spec.allows_tool("Bash"));

    spec.tool_set = vec!["read".to_string(), "Grep".to_string()];
    assert!(spec.allows_tool("read"));
    assert!(spec.allows_tool("Grep"));
    assert!(!spec.allows_tool("Bash"));
    assert!(!spec.allows_tool("Write"));
}

/// Whether a `read` of `path` passes the loop's scope check (FR-022), with
/// the working directory at `/work`.
fn in_scope(spec: &LoopSpec, path: &str) -> bool {
    spec.deny_reason(
        "read",
        &serde_json::json!({ "path": path }),
        std::path::Path::new("/work"),
    )
    .is_none()
}

/// Whether a write to `path` is refused as read-only (FR-021).
fn is_read_only(spec: &LoopSpec, path: &str) -> bool {
    spec.deny_reason(
        "Write",
        &serde_json::json!({ "file_path": path, "content": "x" }),
        std::path::Path::new("/work"),
    )
    .is_some_and(|reason| reason.contains("read-only"))
}

#[test]
fn test_spec_path_in_scope_globs() {
    let spec = LoopSpec {
        scope: vec!["src/**".to_string(), "*.md".to_string()],
        ..LoopSpec::new("coder", "goal")
    };
    assert!(in_scope(&spec, "src/main.rs"));
    assert!(in_scope(&spec, "src/agent/loop.rs"));
    assert!(in_scope(&spec, "README.md"));
    assert!(!in_scope(&spec, "target/debug/foo"));
    assert!(!in_scope(&spec, "docs/deep/nested/file.txt"));
}

/// No configured scope means the working directory (FR-022): anything inside
/// it, nothing outside it. (Before the default was enforced this test said an
/// empty scope allowed every path, `/etc/passwd` included.)
#[test]
fn test_spec_path_in_scope_empty_means_working_directory() {
    let spec = LoopSpec::new("coder", "goal");
    assert!(in_scope(&spec, "anything/at/all.rs"));
    assert!(!in_scope(&spec, "/etc/passwd"));
}

#[test]
fn test_spec_path_is_read_only_globs() {
    let spec = LoopSpec {
        read_only: vec!["tests/**".to_string()],
        ..LoopSpec::new("coder", "goal")
    };
    // FR-021: protected files such as tests cannot be written.
    assert!(is_read_only(&spec, "tests/test_foo.rs"));
    assert!(is_read_only(&spec, "tests/unit/bar.rs"));
    assert!(!is_read_only(&spec, "src/main.rs"));
    // No constraints configured: nothing is read-only.
    let unrestricted = LoopSpec::new("coder", "goal");
    assert!(!is_read_only(&unrestricted, "tests/test_foo.rs"));
}

#[test]
fn test_spec_invalid_glob_patterns_are_skipped_safely() {
    let spec = LoopSpec {
        scope: vec!["[unclosed".to_string(), "src/**".to_string()],
        ..LoopSpec::new("coder", "goal")
    };
    // The invalid pattern must not panic or match everything; the valid one
    // still applies.
    assert!(in_scope(&spec, "src/lib.rs"));
    assert!(!in_scope(&spec, "other/file.rs"));
}

// --- Serde round trip -------------------------------------------------------

#[test]
fn test_loop_spec_serde_round_trip() {
    let spec = LoopSpec {
        verify_cmd: Some("cargo test".to_string()),
        scope: vec!["src/**".to_string()],
        read_only: vec!["tests/**".to_string()],
        tool_set: vec!["read".to_string(), "Edit".to_string()],
        max_steps: Some(25),
        cost_limit: Some(100_000),
        checkpoints: false,
        checkpoint_timeout_secs: Some(45),
        ..LoopSpec::new("coder", "make the tests pass")
    };
    let json = serde_json::to_string(&spec).expect("serialize");
    let back: LoopSpec = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(back, spec);
}

// --- PERF-035: LoopTracker is Copy ------------------------------------------

/// PERF-035: the tracker must be `Copy` so the per-loop-step save/restore
/// round-trip is a bitwise copy, not a deep clone.
#[test]
fn test_loop_tracker_is_copy() {
    fn assert_copy<T: Copy>() {}
    assert_copy::<LoopTracker>();

    let mut tracker = LoopTracker::new(&LoopSpec::new("coder", "goal"));
    tracker.record_tokens(10, 20);
    // A `Copy` value can be duplicated without a clone call; both copies are
    // independent afterwards.
    let snapshot = tracker;
    tracker.record_tokens(1, 1);
    assert_eq!(snapshot.tokens(), 30);
    assert_eq!(tracker.tokens(), 32);
}

/// The card of a loop that ended before there was a goal check has no word of it.
#[test]
fn test_loop_spec_without_judge_still_reads() {
    let stored = r#"{"agent":"general","goal":"tidy up","max_steps":5,
                     "cost_limit":null,"checkpoints":true}"#;
    let spec: LoopSpec = serde_json::from_str(stored).expect("a stored spec");
    assert_eq!(spec.judge, None);
    let written = serde_json::to_string(&spec).expect("serialisable");
    assert!(!written.contains("judge"), "{written}");
}
