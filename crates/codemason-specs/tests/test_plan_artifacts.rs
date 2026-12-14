//! Plan design artifacts (SPECKITGAP Phase 6, G7): `/spec plan` asks for
//! `research.md` and a model-written `quickstart.md`, and the mechanical
//! quickstart from `/spec tasks` is recognised so it never overwrites a
//! model-written one.

use codemason_specs::commands::SpecCommand;

const SPEC_MD: &str = "### FR-001 - Login\n\n`When a user logs in, the system shall respond.`\n";

fn plan_prompt() -> String {
    SpecCommand::build_plan_prompt("auth", "Rust, axum", SPEC_MD, "", false, false, "")
}

#[test]
fn test_plan_artifacts_prompt_asks_for_research() {
    let prompt = plan_prompt();
    assert!(prompt.contains("specs/auth/research.md"), "{prompt}");
    for heading in ["Decision", "Alternatives considered", "Rationale"] {
        assert!(prompt.contains(heading), "{heading}: {prompt}");
    }
}

#[test]
fn test_plan_artifacts_prompt_asks_for_quickstart() {
    let prompt = plan_prompt();
    assert!(prompt.contains("specs/auth/quickstart.md"), "{prompt}");
    assert!(prompt.contains("runnable"), "{prompt}");
    // The plan still may not touch the spec.
    assert!(prompt.contains("Do NOT modify `SPEC.md`"), "{prompt}");
}

#[test]
fn test_plan_artifacts_mechanical_quickstart_is_recognised() {
    let generated = SpecCommand::build_quickstart_md("auth", "Auth", SPEC_MD).unwrap();
    assert!(SpecCommand::is_generated_quickstart(&generated));
    assert!(!SpecCommand::is_generated_quickstart(
        "# Quickstart\n\n1. Run `cargo run`, log in as alice.\n"
    ));
}
