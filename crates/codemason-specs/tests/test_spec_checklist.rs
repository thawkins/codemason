//! Tests for requirement-quality checklists (SPECKITGAP Phase 4): reading
//! unticked items from `specs/<id>/checklists/*.md`, the `/spec checklist`
//! command and prompt, the `--ignore-checklists` flag on `/spec impl`, the
//! seeded default checklist, and the rule that implementation never ticks
//! items.

use codemason_specs::checklist::{
    checklist_file_name, default_requirements_checklist, load_unchecked, unchecked_items,
};
use codemason_specs::commands::SpecCommand;
use codemason_specs::impl_runner::SpecImplRunner;
use codemason_specs::plan_parser::PlanParser;

const CHECKLIST: &str = "\
# Security checklist

- [x] CHK001 Are auth failure responses specified? [Spec FR-001]
- [ ] CHK002 Is session lifetime quantified? [Gap]
* [ ] CHK003 Are lockout thresholds defined?
- [X] CHK004 Is the token format specified?

```
- [ ] not an item: inside a code fence
```
";

#[test]
fn test_spec_checklist_unchecked_items_skip_ticked_and_fenced() {
    let items = unchecked_items("security.md", CHECKLIST);
    let lines: Vec<(usize, &str)> = items.iter().map(|i| (i.line, i.text.as_str())).collect();
    assert_eq!(
        lines,
        vec![
            (4, "CHK002 Is session lifetime quantified? [Gap]"),
            (5, "CHK003 Are lockout thresholds defined?"),
        ]
    );
    assert!(items.iter().all(|i| i.file == "security.md"));
}

#[test]
fn test_spec_checklist_load_reads_markdown_files_in_name_order() {
    let dir = crate::test_temp_dir().unwrap();
    assert_eq!(load_unchecked(dir.path()).unwrap(), Vec::new());

    let lists = dir.path().join("checklists");
    std::fs::create_dir_all(&lists).unwrap();
    std::fs::write(lists.join("ux.md"), "- [ ] UX item\n").unwrap();
    std::fs::write(lists.join("api.md"), "- [ ] API item\n- [x] done\n").unwrap();
    std::fs::write(lists.join("notes.txt"), "- [ ] ignored\n").unwrap();

    let items = load_unchecked(dir.path()).unwrap();
    let names: Vec<(&str, &str)> = items
        .iter()
        .map(|i| (i.file.as_str(), i.text.as_str()))
        .collect();
    assert_eq!(names, vec![("api.md", "API item"), ("ux.md", "UX item")]);
}

#[test]
fn test_spec_checklist_file_name_from_focus() {
    assert_eq!(
        checklist_file_name(None).as_deref(),
        Some("requirements.md")
    );
    assert_eq!(
        checklist_file_name(Some("Security & Auth")).as_deref(),
        Some("security-auth.md")
    );
    assert_eq!(
        checklist_file_name(Some("../../etc")).as_deref(),
        Some("etc.md")
    );
    assert_eq!(checklist_file_name(Some("!!!")), None);
}

#[test]
fn test_spec_checklist_parse_forms() {
    assert_eq!(
        SpecCommand::parse("checklist auth"),
        SpecCommand::Checklist {
            spec_id: "auth".to_string(),
            focus: None,
        }
    );
    assert_eq!(
        SpecCommand::parse("checklist auth  api security "),
        SpecCommand::Checklist {
            spec_id: "auth".to_string(),
            focus: Some("api security".to_string()),
        }
    );
    assert!(SpecCommand::parse("checklist").is_usage_error());
    assert!(SpecCommand::parse("checklist ../x").is_usage_error());
}

#[test]
fn test_spec_checklist_impl_ignore_flag_parses() {
    assert_eq!(
        SpecCommand::parse("impl auth --ignore-checklists --dry-run"),
        SpecCommand::Impl {
            spec_id: "auth".to_string(),
            task_id: None,
            dry_run: true,
            ignore_checklists: true,
            parallel: false,
        }
    );
}

#[test]
fn test_spec_checklist_prompt_tests_requirements_not_code() {
    let prompt = SpecCommand::build_checklist_prompt(
        "auth",
        "SPEC-TEXT",
        "PLAN-TEXT",
        "security.md",
        Some("security"),
        None,
    );
    assert!(
        prompt.contains("specs/auth/checklists/security.md"),
        "{prompt}"
    );
    assert!(prompt.contains("SPEC-TEXT") && prompt.contains("PLAN-TEXT"));
    assert!(prompt.contains("security"), "{prompt}");
    assert!(prompt.contains("- [ ]"), "{prompt}");
    assert!(prompt.contains("not whether the code"), "{prompt}");
    assert!(prompt.contains("Do NOT tick"), "{prompt}");
}

#[test]
fn test_spec_checklist_prompt_keeps_existing_items() {
    let prompt = SpecCommand::build_checklist_prompt(
        "auth",
        "",
        "",
        "requirements.md",
        None,
        Some("- [x] CHK001 old item\n"),
    );
    assert!(prompt.contains("CHK001 old item"), "{prompt}");
    assert!(prompt.contains("Keep every existing item"), "{prompt}");
}

#[test]
fn test_spec_checklist_default_requirements_checklist_is_all_unticked() {
    let md = default_requirements_checklist("Auth");
    let items = unchecked_items("requirements.md", &md);
    assert_eq!(items.len(), 5, "{md}");
    assert!(md.contains("Auth"));
}

#[test]
fn test_spec_checklist_task_prompt_forbids_ticking_checklists() {
    let plan = "## Tasks\n\n\
                | ID | Title | Requirement | Effort | Priority | Status | Dependencies |\n\
                |---|---|---|---|---|---|---|\n\
                | T-001 | Do it | FR-001 | S | High | Pending | - |\n";
    let task = &PlanParser::parse(plan).unwrap()[0];
    let prompt = SpecImplRunner::build_single_task_prompt(task, "auth", 1, 1);
    assert!(prompt.contains("specs/auth/checklists/"), "{prompt}");
}
