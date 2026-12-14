//! Tests for `/spec converge` (SPECKITGAP Phase 5): the convergence log and
//! its verdict, the next task ID, the implementation start time, the verify
//! warning, the command parser and the prompt.

use codemason_specs::commands::SpecCommand;
use codemason_specs::converge::{
    Verdict, implementation_start, last_verdict, next_task_id, verify_warning,
};
use codemason_specs::plan_parser::PlanParser;
use codemason_specs::spec::{Spec, SpecId};

const LOG: &str = "\
# Convergence log

| Date | Result | Unmet requirements |
|------|--------|--------------------|
| 2026-12-10 | Not converged | FR-003, NFR-001 |
| 2026-12-14 | Converged | - |
";

#[test]
fn test_spec_converge_last_row_wins() {
    assert_eq!(last_verdict(LOG), Some(Verdict::Converged));
    let older = LOG.replace("| 2026-12-14 | Converged | - |\n", "");
    assert_eq!(
        last_verdict(&older),
        Some(Verdict::NotConverged(vec![
            "FR-003".to_string(),
            "NFR-001".to_string()
        ]))
    );
}

#[test]
fn test_spec_converge_no_rows_is_no_verdict() {
    assert_eq!(last_verdict(""), None);
    assert_eq!(
        last_verdict("| Date | Result | Unmet requirements |\n|---|---|---|\n"),
        None
    );
}

#[test]
fn test_spec_converge_result_is_case_insensitive() {
    assert_eq!(
        last_verdict("| 2026-12-14 | converged | - |\n"),
        Some(Verdict::Converged)
    );
}

#[test]
fn test_spec_converge_next_task_id_follows_highest() {
    let plan =
        "## Tasks\n\n| ID | Title |\n|---|---|\n| T-002 | a |\n| T-010 | b |\n| T-007 | c |\n";
    assert_eq!(next_task_id(plan), "T-011");
    assert_eq!(next_task_id("no tasks"), "T-001");
}

#[test]
fn test_spec_converge_implementation_start_is_last_in_progress() {
    let mut spec = Spec::new(SpecId::new("auth").unwrap(), "Auth");
    assert_eq!(implementation_start(&spec), None);
    spec.audit_trail = vec![
        (100, "none".into(), "draft".into(), "system".into()),
        (200, "approved".into(), "in_progress".into(), "user".into()),
        (
            300,
            "implemented".into(),
            "in_progress".into(),
            "user".into(),
        ),
        (
            400,
            "in_progress".into(),
            "implemented".into(),
            "agent".into(),
        ),
    ];
    assert_eq!(implementation_start(&spec), Some(300));
}

#[test]
fn test_spec_converge_verify_warning() {
    assert_eq!(verify_warning("auth", Some(LOG)), None);
    let never = verify_warning("auth", None).unwrap();
    assert!(never.contains("/spec converge auth"), "{never}");
    assert!(never.contains("never"), "{never}");
    let older = LOG.replace("| 2026-12-14 | Converged | - |\n", "");
    let unmet = verify_warning("auth", Some(&older)).unwrap();
    assert!(unmet.contains("FR-003, NFR-001"), "{unmet}");
}

#[test]
fn test_spec_converge_parse_forms() {
    assert_eq!(
        SpecCommand::parse("converge auth"),
        SpecCommand::Converge {
            spec_id: "auth".to_string()
        }
    );
    assert!(SpecCommand::parse("converge").is_usage_error());
    assert!(SpecCommand::parse("converge ../x").is_usage_error());
}

#[test]
fn test_spec_converge_prompt_rules() {
    let prompt = SpecCommand::build_converge_prompt(
        "auth",
        "SPEC-TEXT",
        "PLAN-TEXT",
        "src/login.rs | 12 +++",
        "T-011",
        "2026-12-14",
    );
    assert!(prompt.contains("SPEC-TEXT") && prompt.contains("PLAN-TEXT"));
    assert!(prompt.contains("src/login.rs | 12 +++"), "{prompt}");
    assert!(prompt.contains("T-011"), "{prompt}");
    assert!(prompt.contains("specs/auth/CONVERGENCE.md"), "{prompt}");
    assert!(
        prompt.contains("| 2026-12-14 | Converged | - |"),
        "{prompt}"
    );
    assert!(prompt.contains("Converge: "), "{prompt}");
    assert!(
        prompt.contains("leave PLAN.md byte for byte unchanged"),
        "{prompt}"
    );
}

#[test]
fn test_spec_converge_appended_rows_are_runnable_tasks() {
    // The prompt appends rows to the end of the existing task table, so the
    // plan parser (and so /spec impl) sees them.
    let plan = "## Tasks\n\n\
                | ID | Title | Requirement | Effort | Priority | Status | Dependencies |\n\
                |---|---|---|---|---|---|---|\n\
                | T-001 | Build | FR-001 | S | High | Completed | - |\n\
                | T-002 | Converge: implement FR-002 retry | FR-002 | S | High | Pending | - |\n\
                \n## Phase -1 Gates\n";
    let tasks = PlanParser::parse(plan).unwrap();
    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks[1].requirement, "FR-002");
}

/// Run git in `dir` with a fixed identity and commit date (passed per command,
/// so no process-global state changes).
fn git(dir: &std::path::Path, args: &[&str]) {
    let ok = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .env("GIT_AUTHOR_DATE", "2020-01-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2020-01-01T00:00:00Z")
        .current_dir(dir)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

#[test]
fn test_spec_converge_changes_since_lists_edited_and_new_files() {
    use codemason_specs::git::changes_since;
    let dir = crate::test_temp_dir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    std::fs::write(root.join("a.rs"), "fn a() {}\n").unwrap();
    git(root, &["add", "a.rs"]);
    git(root, &["commit", "-q", "-m", "base"]);
    std::fs::write(root.join("a.rs"), "fn a() { b(); }\n").unwrap();
    std::fs::write(root.join("new.rs"), "fn b() {}\n").unwrap();

    // 2021-01-01: implementation started after the base commit.
    let out = changes_since(root, Some(1_609_459_200));
    assert!(out.contains("a.rs"), "{out}");
    assert!(out.contains("new.rs (new, untracked)"), "{out}");

    // Started before any commit: nothing to diff against.
    let early = changes_since(root, Some(1_000_000_000)); // 2001-09-09
    assert!(early.contains("no commit"), "{early}");

    // Never in progress.
    assert!(changes_since(root, None).contains("never been in_progress"));
}
