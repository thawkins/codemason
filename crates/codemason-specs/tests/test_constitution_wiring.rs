//! Tests for wiring `CONSTITUTION.md` into the spec workflow (SPECKITGAP
//! Phase 1): the `/spec constitution` command parse, loading the file from
//! the specs root, the `/spec plan` prompt instruction, and the validation
//! check that turns an unjustified Phase -1 gate failure into an error when
//! the constitution carries the matching article.

use codemason_specs::commands::SpecCommand;
use codemason_specs::constitution::{Constitution, parse_constitution};
use codemason_specs::spec::{Spec, SpecId};
use codemason_specs::templates::ConstitutionTemplate;
use codemason_specs::validate::{
    Category, SddFlags, Severity, validate_with_constitution, validate_with_flags,
};

const GATES_SIMPLICITY_UNCHECKED: &str = "\
## Tasks

| ID | Title | Requirement | Effort | Priority | Status | Dependencies |
|----|-------|-------------|--------|----------|--------|--------------|
| T-001 | Do it | FR-001 | S | High | Pending | - |

## Phase -1 Gates

- [ ] **Simplicity:** uses four projects
- [x] **Anti-Abstraction:** ok
- [x] **Integration-First:** ok
";

fn spec_with_plan(plan_md: &str) -> Spec {
    let id = SpecId::new("testspec").unwrap();
    let mut spec = Spec::new(id, "Test Spec");
    spec.plan_md = plan_md.to_string();
    spec
}

fn constitution_issues(spec: &Spec, constitution: &Constitution, flags: &SddFlags) -> Vec<String> {
    validate_with_constitution(spec, flags, constitution)
        .issues
        .into_iter()
        .filter(|i| i.category == Category::Constitution)
        .map(|i| {
            assert_eq!(i.severity, Severity::Error);
            i.message
        })
        .collect()
}

#[test]
fn test_constitution_unjustified_gate_is_error_naming_article() {
    let constitution = parse_constitution(&ConstitutionTemplate::generate());
    let spec = spec_with_plan(GATES_SIMPLICITY_UNCHECKED);
    let issues = constitution_issues(&spec, &constitution, &SddFlags::all_enabled());
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert!(issues[0].contains("Simplicity"), "{}", issues[0]);
    assert!(issues[0].contains("Article 2"), "{}", issues[0]);
    assert!(issues[0].contains("Complexity Tracking"), "{}", issues[0]);
}

#[test]
fn test_constitution_complexity_tracking_justifies_gate() {
    let constitution = parse_constitution(&ConstitutionTemplate::generate());
    let plan = format!(
        "{GATES_SIMPLICITY_UNCHECKED}\n## Complexity Tracking\n\n\
         | Gate | Why |\n|---|---|\n| Simplicity | needs a plugin host |\n"
    );
    let spec = spec_with_plan(&plan);
    let issues = constitution_issues(&spec, &constitution, &SddFlags::all_enabled());
    assert!(issues.is_empty(), "{issues:?}");
}

#[test]
fn test_constitution_gate_without_article_is_not_enforced() {
    let constitution =
        parse_constitution("# Constitution\n\n## Article 1: Library-First\n\nUse libraries.\n");
    let spec = spec_with_plan(GATES_SIMPLICITY_UNCHECKED);
    let issues = constitution_issues(&spec, &constitution, &SddFlags::all_enabled());
    assert!(issues.is_empty(), "{issues:?}");
}

#[test]
fn test_constitution_check_off_when_flag_disabled() {
    let constitution = parse_constitution(&ConstitutionTemplate::generate());
    let spec = spec_with_plan(GATES_SIMPLICITY_UNCHECKED);
    let mut flags = SddFlags::all_enabled();
    flags.constitution = false;
    assert_eq!(
        constitution_issues(&spec, &constitution, &flags),
        Vec::<String>::new()
    );
}

#[test]
fn test_constitution_absent_keeps_validate_with_flags_behaviour() {
    let spec = spec_with_plan(GATES_SIMPLICITY_UNCHECKED);
    let flags = SddFlags::all_enabled();
    let with_empty = validate_with_constitution(&spec, &flags, &Constitution::empty());
    assert_eq!(with_empty.issues, validate_with_flags(&spec, &flags).issues);
}

#[test]
fn test_constitution_amendment_missing_rationale_is_reported() {
    let constitution = parse_constitution(
        "# Constitution\n\n## Article 1: Simplicity\n\nKeep it small.\n\n\
         ## Amendment Log\n\n| Date | Article | Rationale | Compatibility |\n\
         |---|---|---|---|\n| 2026-12-01 | Article 1 |  | none |\n",
    );
    let spec = spec_with_plan("");
    let issues = constitution_issues(&spec, &constitution, &SddFlags::all_enabled());
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert!(issues[0].contains("rationale"), "{}", issues[0]);
}

#[test]
fn test_constitution_load_missing_file_is_empty() {
    let dir = crate::test_temp_dir().unwrap();
    let loaded = Constitution::load(dir.path()).unwrap();
    assert!(loaded.is_empty());
}

#[test]
fn test_constitution_load_reads_specs_root_file() {
    let dir = crate::test_temp_dir().unwrap();
    std::fs::write(
        Constitution::path(dir.path()),
        ConstitutionTemplate::generate(),
    )
    .unwrap();
    let loaded = Constitution::load(dir.path()).unwrap();
    assert_eq!(loaded.articles.len(), 5);
}

#[test]
fn test_constitution_plan_instruction_lists_articles_and_gates() {
    let constitution = parse_constitution(&ConstitutionTemplate::generate());
    let text = SpecCommand::build_constitution_instruction(&constitution);
    assert!(text.contains("Article 2: Simplicity"), "{text}");
    assert!(text.contains("## Phase -1 Gates"), "{text}");
    assert!(text.contains("## Complexity Tracking"), "{text}");
    assert_eq!(
        SpecCommand::build_constitution_instruction(&Constitution::empty()),
        ""
    );
}

#[test]
fn test_constitution_parse_bare_and_with_request() {
    assert_eq!(
        SpecCommand::parse("constitution"),
        SpecCommand::Constitution { request: None }
    );
    assert_eq!(
        SpecCommand::parse("constitution  allow up to 4 projects "),
        SpecCommand::Constitution {
            request: Some("allow up to 4 projects".to_string())
        }
    );
}

#[test]
fn test_constitution_amend_prompt_requires_log_entry() {
    let prompt = SpecCommand::build_constitution_amend_prompt(
        "allow up to 4 projects",
        "# Constitution\n",
        "2026-12-14",
    );
    assert!(prompt.contains("allow up to 4 projects"));
    assert!(prompt.contains("specs/CONSTITUTION.md"));
    assert!(prompt.contains("## Amendment Log"));
    assert!(prompt.contains("2026-12-14"));
}

#[test]
fn test_constitution_short_amendment_row_reports_missing_compatibility() {
    let constitution = parse_constitution(
        "# Constitution\n\n## Article 1: Simplicity\n\nKeep it small.\n\n\
         ## Amendment Log\n\n| Date | Article | Rationale | Compatibility |\n\
         |---|---|---|---|\n| 2026-12-14 | Article 2 | Needed for plugins |\n",
    );
    let spec = spec_with_plan("");
    let issues = constitution_issues(&spec, &constitution, &SddFlags::all_enabled());
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert!(issues[0].contains("compatibility"), "{}", issues[0]);
}

#[test]
fn test_constitution_plan_without_gates_section_is_one_legacy_warning() {
    // 62 of the repository's 63 plans predate Phase -1 gates.
    let constitution = parse_constitution(&ConstitutionTemplate::generate());
    let plan = "## Tasks\n\n\
                | ID | Title | Requirement | Effort | Priority | Status | Dependencies |\n\
                |----|-------|-------------|--------|----------|--------|--------------|\n\
                | T-001 | Do it | FR-001 | S | High | Pending | - |\n";
    let spec = spec_with_plan(plan);
    let report = validate_with_constitution(&spec, &SddFlags::all_enabled(), &constitution);
    let issues: Vec<_> = report
        .issues
        .iter()
        .filter(|i| i.category == Category::Constitution)
        .collect();
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!(issues[0].severity, Severity::Warning);
    assert!(
        issues[0].message.contains("/spec plan"),
        "{}",
        issues[0].message
    );
}
