//! `/spec impl --parallel` (SPECKITGAP Phase 6, G6): consecutive `[P]` tasks
//! of one phase are dispatched as one group that the agent hands to
//! sub-agents.

use codemason_specs::commands::SpecCommand;
use codemason_specs::impl_runner::{ImplOptions, SpecImplRunner};

const PLAN: &str = "\
## Tasks

| ID | Title | Requirement | Effort | Priority | Status | Dependencies |
|---|---|---|---|---|---|---|
| T-001 | Create the crate | - | S | High | Pending | - |
| T-002 | [P] Login form | FR-001 | M | High | Pending | T-001 |
| T-003 | [P] Session store | FR-002 | M | High | Pending | T-001 |
| T-004 | [P] Audit log | FR-003 | M | High | Pending | T-001 |
| T-005 | Docs pass | - | S | Low | Pending | T-002, T-003, T-004 |

## Milestones

### Setup
- T-001

### US1 (P1) - Sign in
- T-002
- T-003

### US2 (P2) - Audit
- T-004

### Polish
- T-005
";

async fn runner(parallel: bool) -> (tempfile::TempDir, SpecImplRunner) {
    let temp = crate::test_temp_dir().unwrap();
    let root = temp.path().to_path_buf();
    let dir = root.join("auth");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("SPEC.md"), "---\nstatus: draft\n---\n# Auth\n").unwrap();
    std::fs::write(dir.join("PLAN.md"), PLAN).unwrap();
    let mut opts = ImplOptions::new();
    if parallel {
        opts = opts.with_parallel();
    }
    (temp, SpecImplRunner::new("auth", root, opts).await.unwrap())
}

#[tokio::test]
async fn test_spec_parallel_groups_p_tasks_within_one_phase() {
    let (_temp, r) = runner(true).await;
    let groups: Vec<usize> = (1..=5).map(|rank| r.group_len(rank)).collect();
    // T-002 and T-003 share US1; T-004 is US2, so it runs on its own.
    assert_eq!(groups, vec![1, 2, 1, 1, 1]);
}

#[tokio::test]
async fn test_spec_parallel_off_runs_one_at_a_time() {
    let (_temp, r) = runner(false).await;
    assert!((1..=5).all(|rank| r.group_len(rank) == 1));
    assert!(!r.task_prompt(2).unwrap().contains("new_agent"));
}

#[tokio::test]
async fn test_spec_parallel_group_prompt_delegates_each_task() {
    let (_temp, r) = runner(true).await;
    let prompt = r.task_prompt(2).unwrap();
    for needle in [
        "new_agent",
        "wait_agents",
        "T-002",
        "T-003",
        "tasks 2-3 of 5",
    ] {
        assert!(prompt.contains(needle), "{needle}: {prompt}");
    }
    assert!(!prompt.contains("T-004"), "{prompt}");
    // Each sub-agent still marks its own task.
    assert!(prompt.matches("spec_task_update").count() >= 2, "{prompt}");
}

#[test]
fn test_spec_parallel_flag_parses() {
    match SpecCommand::parse("impl auth --parallel") {
        SpecCommand::Impl { parallel, .. } => assert!(parallel),
        other => panic!("{other:?}"),
    }
    match SpecCommand::parse("impl auth") {
        SpecCommand::Impl { parallel, .. } => assert!(!parallel),
        other => panic!("{other:?}"),
    }
}
