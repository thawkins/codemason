//! Tests for `/spec clarify` (SPECKITGAP Phase 2): command parsing, the
//! deterministic list of open questions, and the agent prompt that turns them
//! into a short question-and-answer session written back into SPEC.md.

use codemason_specs::commands::SpecCommand;
use codemason_specs::validate::clarify_findings;

const SPEC_WITH_QUESTIONS: &str = "\
# Specification: Test

## Functional Requirements

### FR-001 - Login

`When a user logs in, the system shall respond fast.`

The system shall store sessions [NEEDS CLARIFICATION: for how long?].
";

#[test]
fn test_spec_clarify_parse_id_only() {
    assert_eq!(
        SpecCommand::parse("clarify auth"),
        SpecCommand::Clarify {
            spec_id: "auth".to_string(),
            focus: None,
        }
    );
}

#[test]
fn test_spec_clarify_parse_with_focus() {
    assert_eq!(
        SpecCommand::parse("clarify auth  session expiry and security "),
        SpecCommand::Clarify {
            spec_id: "auth".to_string(),
            focus: Some("session expiry and security".to_string()),
        }
    );
}

#[test]
fn test_spec_clarify_missing_or_invalid_id_is_usage_error() {
    assert!(SpecCommand::parse("clarify").is_usage_error());
    assert!(SpecCommand::parse("clarify ../etc").is_usage_error());
}

#[test]
fn test_spec_clarify_findings_lists_markers_before_ambiguity() {
    let findings = clarify_findings(SPEC_WITH_QUESTIONS);
    assert_eq!(findings.len(), 2, "{findings:?}");
    assert!(findings[0].contains("line 9"), "{}", findings[0]);
    assert!(findings[0].contains("for how long?"), "{}", findings[0]);
    assert!(findings[1].contains("line 7"), "{}", findings[1]);
    assert!(findings[1].contains("FR-001"), "{}", findings[1]);
    assert!(findings[1].contains("\"fast\""), "{}", findings[1]);
}

#[test]
fn test_spec_clarify_findings_empty_for_clear_spec() {
    let spec = "# Specification: Test\n\n## Functional Requirements\n\n\
                ### FR-001 - Login\n\n\
                `When a user logs in, the system shall respond within 200 ms.`\n";
    assert_eq!(clarify_findings(spec), Vec::<String>::new());
}

#[test]
fn test_spec_clarify_prompt_bounds_questions_and_records_answers() {
    let findings = clarify_findings(SPEC_WITH_QUESTIONS);
    let prompt = SpecCommand::build_clarify_prompt(
        "auth",
        SPEC_WITH_QUESTIONS,
        &findings,
        Some("security"),
        "2026-12-14",
    );
    assert!(prompt.contains("specs/auth/SPEC.md"), "{prompt}");
    assert!(prompt.contains("AskUserQuestion"), "{prompt}");
    assert!(prompt.contains("at most 5"), "{prompt}");
    assert!(prompt.contains("## Clarifications"), "{prompt}");
    assert!(prompt.contains("### Session 2026-12-14"), "{prompt}");
    assert!(prompt.contains("security"), "{prompt}");
    assert!(prompt.contains("for how long?"), "{prompt}");
}

#[test]
fn test_spec_clarify_prompt_without_focus_has_no_focus_line() {
    let prompt = SpecCommand::build_clarify_prompt("auth", "", &[], None, "2026-12-14");
    assert!(!prompt.contains("**Focus:**"), "{prompt}");
}
