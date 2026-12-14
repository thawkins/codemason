//! Tests for `/spec analyze` (SPECKITGAP Phase 3): the read-only
//! cross-artifact check over SPEC.md, PLAN.md and TASKS.md, its report, the
//! command parse, and the prompt for the optional agent review.

use codemason_specs::analyze::{FindingSeverity, analyze_spec, format_analysis};
use codemason_specs::commands::SpecCommand;
use codemason_specs::constitution::{Constitution, parse_constitution};
use codemason_specs::spec::{Spec, SpecId};
use codemason_specs::templates::ConstitutionTemplate;

const SPEC_MD: &str = "\
# Specification: Test

## Functional Requirements

### FR-001 - Login

`When a user logs in, the system shall respond within 200 ms.`

### FR-002 - Logout

`When a user logs out, the system shall end the session.`
";

fn plan(rows: &str) -> String {
    format!(
        "# Plan\n\n## Tasks\n\n\
         | ID | Title | Requirement | Effort | Priority | Status | Dependencies |\n\
         |----|-------|-------------|--------|----------|--------|--------------|\n{rows}"
    )
}

fn spec(spec_md: &str, plan_md: &str) -> Spec {
    let mut s = Spec::new(SpecId::new("auth").unwrap(), "Auth");
    s.spec_md = spec_md.to_string();
    s.plan_md = plan_md.to_string();
    s
}

fn tasks_md(ids: &[&str]) -> String {
    let rows: String = ids
        .iter()
        .map(|id| format!("| {id} | x | FR-001 | S | High | Pending | - |\n"))
        .collect();
    format!(
        "# Tasks\n\n## Task Table\n\n\
         | ID | Title | Requirement | Effort | Priority | Status | Dependencies |\n\
         |---|---|---|---|---|---|---|\n{rows}"
    )
}

const BOTH_COVERED: &str = "\
| T-001 | Login | FR-001 | S | High | Pending | - |
| T-002 | Logout | FR-002 | S | High | Pending | T-001 |
";

fn messages(findings: &[codemason_specs::analyze::AnalysisFinding]) -> Vec<String> {
    findings
        .iter()
        .map(|f| format!("{}: {}", f.severity, f.message))
        .collect()
}

#[test]
fn test_spec_analyze_clean_spec_has_no_findings() {
    let s = spec(SPEC_MD, &plan(BOTH_COVERED));
    let tasks = tasks_md(&["T-001", "T-002"]);
    let findings = analyze_spec(&s, Some(&tasks), &Constitution::empty());
    assert_eq!(messages(&findings), Vec::<String>::new());
    assert!(format_analysis("auth", &findings).contains("No issues found"));
}

#[test]
fn test_spec_analyze_requirement_without_task_is_high() {
    let s = spec(
        SPEC_MD,
        &plan("| T-001 | Login | FR-001 | S | High | Pending | - |\n"),
    );
    let findings = analyze_spec(&s, None, &Constitution::empty());
    assert_eq!(findings.len(), 1, "{:?}", messages(&findings));
    assert_eq!(findings[0].severity, FindingSeverity::High);
    assert!(findings[0].message.contains("FR-002"));
}

#[test]
fn test_spec_analyze_task_with_unknown_requirement_is_critical() {
    let rows = format!("{BOTH_COVERED}| T-003 | Audit | FR-009 | S | Low | Pending | - |\n");
    let s = spec(SPEC_MD, &plan(&rows));
    let findings = analyze_spec(&s, None, &Constitution::empty());
    assert_eq!(findings.len(), 1, "{:?}", messages(&findings));
    assert_eq!(findings[0].severity, FindingSeverity::Critical);
    assert!(findings[0].message.contains("T-003"));
    assert!(findings[0].message.contains("FR-009"));
}

#[test]
fn test_spec_analyze_task_without_requirement_is_low() {
    let rows = format!("{BOTH_COVERED}| T-003 | Tidy |  | S | Low | Pending | - |\n");
    let s = spec(SPEC_MD, &plan(&rows));
    let findings = analyze_spec(&s, None, &Constitution::empty());
    assert_eq!(findings.len(), 1, "{:?}", messages(&findings));
    assert_eq!(findings[0].severity, FindingSeverity::Low);
    assert!(findings[0].message.contains("T-003"));
}

#[test]
fn test_spec_analyze_tasks_md_drift_both_ways_is_medium() {
    let s = spec(SPEC_MD, &plan(BOTH_COVERED));
    let tasks = tasks_md(&["T-001", "T-007"]);
    let findings = analyze_spec(&s, Some(&tasks), &Constitution::empty());
    let msgs = messages(&findings);
    assert_eq!(findings.len(), 2, "{msgs:?}");
    assert!(
        findings
            .iter()
            .all(|f| f.severity == FindingSeverity::Medium)
    );
    assert!(msgs.iter().any(|m| m.contains("T-002")), "{msgs:?}");
    assert!(msgs.iter().any(|m| m.contains("T-007")), "{msgs:?}");
}

#[test]
fn test_spec_analyze_unresolved_marker_is_high() {
    let spec_md = format!("{SPEC_MD}\nSessions last [NEEDS CLARIFICATION: how long?].\n");
    let s = spec(&spec_md, &plan(BOTH_COVERED));
    let findings = analyze_spec(&s, None, &Constitution::empty());
    assert_eq!(findings.len(), 1, "{:?}", messages(&findings));
    assert_eq!(findings[0].severity, FindingSeverity::High);
    assert!(findings[0].message.contains("how long?"));
}

#[test]
fn test_spec_analyze_constitution_violation_is_critical_and_first() {
    let plan_md = format!(
        "{}\n## Phase -1 Gates\n\n- [ ] **Simplicity:** no\n\
         - [x] **Anti-Abstraction:** ok\n- [x] **Integration-First:** ok\n",
        plan("| T-001 | Login | FR-001 | S | High | Pending | - |\n")
    );
    let s = spec(SPEC_MD, &plan_md);
    let constitution = parse_constitution(&ConstitutionTemplate::generate());
    let findings = analyze_spec(&s, None, &constitution);
    let msgs = messages(&findings);
    assert_eq!(findings.len(), 2, "{msgs:?}");
    assert_eq!(findings[0].severity, FindingSeverity::Critical);
    assert!(findings[0].message.contains("Simplicity"), "{msgs:?}");
    assert_eq!(findings[1].severity, FindingSeverity::High);
}

#[test]
fn test_spec_analyze_missing_plan_is_one_high_finding() {
    let s = spec(SPEC_MD, "");
    let findings = analyze_spec(&s, None, &Constitution::empty());
    assert_eq!(findings.len(), 1, "{:?}", messages(&findings));
    assert_eq!(findings[0].severity, FindingSeverity::High);
    assert!(findings[0].message.contains("/spec plan"));
}

#[test]
fn test_spec_analyze_report_lists_counts_and_findings() {
    let s = spec(
        SPEC_MD,
        &plan("| T-001 | Login | FR-001 | S | High | Pending | - |\n"),
    );
    let report = format_analysis("auth", &analyze_spec(&s, None, &Constitution::empty()));
    assert!(
        report.contains("0 critical, 1 high, 0 medium, 0 low"),
        "{report}"
    );
    assert!(report.contains("FR-002"), "{report}");
}

#[test]
fn test_spec_analyze_parse_forms() {
    assert_eq!(
        SpecCommand::parse("analyze auth"),
        SpecCommand::Analyze {
            spec_id: "auth".to_string(),
            deep: false,
        }
    );
    assert_eq!(
        SpecCommand::parse("analyze auth --deep"),
        SpecCommand::Analyze {
            spec_id: "auth".to_string(),
            deep: true,
        }
    );
    assert!(SpecCommand::parse("analyze").is_usage_error());
    assert!(SpecCommand::parse("analyze auth --bogus").is_usage_error());
    assert!(SpecCommand::parse("analyze ../x").is_usage_error());
}

#[test]
fn test_spec_analyze_deep_prompt_is_read_only() {
    let prompt = SpecCommand::build_analyze_prompt("auth", SPEC_MD, "plan", "tasks", "REPORT-TEXT");
    assert!(prompt.contains("Do NOT modify"), "{prompt}");
    assert!(prompt.contains("REPORT-TEXT"), "{prompt}");
    assert!(prompt.contains("specs/auth/"), "{prompt}");
    assert!(prompt.contains("critical"), "{prompt}");
}

// -- Review fixes (PR #266) ---------------------------------------------------

#[test]
fn test_spec_analyze_colon_headings_define_requirements() {
    // `### FR-001: Title` is the form specs/exasearch/SPEC.md uses.
    let spec_md = SPEC_MD
        .replace("### FR-001 - Login", "### FR-001: Login (Event-Driven)")
        .replace("### FR-002 - Logout", "### FR-002: Logout");
    let s = spec(&spec_md, &plan(BOTH_COVERED));
    let findings = analyze_spec(&s, None, &Constitution::empty());
    assert_eq!(messages(&findings), Vec::<String>::new());
}

#[test]
fn test_spec_analyze_requirement_range_covers_every_id() {
    // `FR-005–FR-009` is the form specs/prompts/PLAN.md uses.
    let rows = "| T-001 | Both | FR-001\u{2013}FR-002 | S | High | Pending | - |\n";
    let s = spec(SPEC_MD, &plan(rows));
    let findings = analyze_spec(&s, None, &Constitution::empty());
    assert_eq!(messages(&findings), Vec::<String>::new());
}

#[test]
fn test_spec_analyze_range_reports_unknown_ids_inside_it() {
    let rows = "| T-001 | All | FR-001..FR-003 | S | High | Pending | - |\n";
    let s = spec(SPEC_MD, &plan(rows));
    let findings = analyze_spec(&s, None, &Constitution::empty());
    let msgs = messages(&findings);
    assert_eq!(findings.len(), 1, "{msgs:?}");
    assert_eq!(findings[0].severity, FindingSeverity::Critical);
    assert!(msgs[0].contains("FR-003"), "{msgs:?}");
}

#[test]
fn test_spec_analyze_huge_range_keeps_endpoints_only() {
    let rows = "| T-001 | All | FR-001 through FR-9999 | S | High | Pending | - |\n";
    let s = spec(SPEC_MD, &plan(rows));
    let findings = analyze_spec(&s, None, &Constitution::empty());
    let msgs = messages(&findings);
    // FR-9999 is unknown; FR-002 is uncovered because the range was not
    // expanded; nothing in between is reported.
    assert_eq!(findings.len(), 2, "{msgs:?}");
    assert!(msgs.iter().any(|m| m.contains("FR-9999")), "{msgs:?}");
    assert!(
        msgs.iter().any(|m| m.contains("FR-002 has no task")),
        "{msgs:?}"
    );
}

#[test]
fn test_spec_analyze_plan_without_gates_is_high_not_critical() {
    let s = spec(SPEC_MD, &plan(BOTH_COVERED));
    let constitution = parse_constitution(&ConstitutionTemplate::generate());
    let findings = analyze_spec(&s, None, &constitution);
    let msgs = messages(&findings);
    assert_eq!(findings.len(), 1, "{msgs:?}");
    assert_eq!(findings[0].severity, FindingSeverity::High);
    assert!(msgs[0].contains("/spec plan"), "{msgs:?}");
}
