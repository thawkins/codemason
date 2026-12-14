//! User stories, phased tasks and `[P]` markers (SPECKITGAP Phase 6, G6).

use codemason_specs::commands::SpecCommand;
use codemason_specs::plan_parser::PlanParser;

const PLAN: &str = "\
## Tasks

| ID | Title | Requirement | Effort | Priority | Status | Dependencies |
|---|---|---|---|---|---|---|
| T-001 | Create the crate | - | S | High | Completed | - |
| T-002 | [P] Login form | FR-001 | M | High | Pending | T-001 |
| T-003 | [P] Session store | FR-002 | M | High | Pending | T-001 |
| T-004 | Docs pass | - | S | Low | Pending | T-002, T-003 |
| T-005 | Stray task | FR-003 | S | Low | Pending | - |

## Milestones

### Setup
- T-001

### US1 (P1) - Sign in
- T-002
- T-003

### Polish
- T-004
";

#[test]
fn test_spec_phases_milestone_bullets_match_task_ids() {
    let tasks = PlanParser::parse(PLAN).unwrap();
    let phase = |id: &str| {
        tasks
            .iter()
            .find(|t| t.id == id)
            .and_then(|t| t.milestone.clone())
    };
    assert_eq!(phase("T-001").as_deref(), Some("Setup"));
    assert_eq!(phase("T-003").as_deref(), Some("US1 (P1) - Sign in"));
    assert_eq!(phase("T-004").as_deref(), Some("Polish"));
    assert_eq!(phase("T-005"), None);
}

#[test]
fn test_spec_phases_id_match_needs_a_boundary() {
    let plan = PLAN.replace("### Setup\n- T-001\n", "### Setup\n- T-0010\n");
    let tasks = PlanParser::parse(&plan).unwrap();
    assert_eq!(tasks[0].milestone, None);
}

#[test]
fn test_spec_phases_parallel_marker() {
    let tasks = PlanParser::parse(PLAN).unwrap();
    let parallel: Vec<&str> = tasks
        .iter()
        .filter(|t| t.is_parallel())
        .map(|t| t.id.as_str())
        .collect();
    assert_eq!(parallel, vec!["T-002", "T-003"]);
}

#[test]
fn test_spec_phases_tasks_md_groups_by_phase() {
    let md = SpecCommand::build_tasks_md("auth", "Auth", PLAN)
        .unwrap()
        .unwrap();
    // The flat table stays.
    assert!(md.contains("## Task Table"), "{md}");
    let phases = &md[md.find("## Phases").expect("phases section")..];
    let order: Vec<usize> = [
        "### Setup",
        "- [x] T-001 Create the crate",
        "### US1 (P1) - Sign in",
        "- [ ] T-002 [P] Login form (FR-001)",
        "- [ ] T-003 [P] Session store (FR-002)",
        "### Polish",
        "- [ ] T-004 Docs pass",
        "### Other tasks",
        "- [ ] T-005 Stray task (FR-003)",
    ]
    .iter()
    .map(|needle| {
        phases
            .find(needle)
            .unwrap_or_else(|| panic!("{needle}: {phases}"))
    })
    .collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{phases}");
}

#[test]
fn test_spec_phases_tasks_md_without_milestones_has_no_phases() {
    let flat = &PLAN[..PLAN.find("## Milestones").unwrap()];
    let md = SpecCommand::build_tasks_md("auth", "Auth", flat)
        .unwrap()
        .unwrap();
    assert!(!md.contains("## Phases"), "{md}");
}

#[test]
fn test_spec_phases_spec_prompts_ask_for_user_stories() {
    for prompt in [
        SpecCommand::build_specify_prompt("auth", "Login", None),
        SpecCommand::build_create_prompt("auth", "Login", None),
    ] {
        assert!(prompt.contains("## User Stories"), "{prompt}");
        assert!(prompt.contains("### US1 (P1)"), "{prompt}");
        assert!(prompt.contains("**Independent test:**"), "{prompt}");
    }
}

#[test]
fn test_spec_phases_plan_prompt_asks_for_phases_and_markers() {
    let prompt = SpecCommand::build_plan_prompt("auth", "Rust", "", "", false, false, "");
    for needle in [
        "## Milestones",
        "### Setup",
        "### Foundational",
        "### Polish",
        "[P]",
        "- T-001",
    ] {
        assert!(prompt.contains(needle), "{needle}: {prompt}");
    }
}
