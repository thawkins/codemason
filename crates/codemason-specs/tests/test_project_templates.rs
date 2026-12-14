//! Project-local template overrides (SPECKITGAP Phase 6, G8): a project puts
//! `specs/.templates/<name>.md` next to its specs and the generation prompts
//! follow that structure instead of the built-in layout.

use codemason_specs::commands::SpecCommand;
use codemason_specs::io::SpecIo;
use codemason_specs::templates::{TEMPLATES_DIR, project_template};

fn write_template(root: &std::path::Path, name: &str, body: &str) {
    let dir = root.join(TEMPLATES_DIR);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{name}.md")), body).unwrap();
}

#[test]
fn test_project_templates_absent_is_none() {
    let dir = crate::test_temp_dir().unwrap();
    assert_eq!(project_template(dir.path(), "spec"), None);
}

#[test]
fn test_project_templates_present_is_read() {
    let dir = crate::test_temp_dir().unwrap();
    write_template(dir.path(), "plan", "# Plan\n\n## Risks\n");
    assert_eq!(
        project_template(dir.path(), "plan").as_deref(),
        Some("# Plan\n\n## Risks\n")
    );
}

#[test]
fn test_project_templates_blank_and_unknown_names_are_ignored() {
    let dir = crate::test_temp_dir().unwrap();
    write_template(dir.path(), "spec", "  \n\n");
    write_template(dir.path(), "secrets", "x");
    assert_eq!(project_template(dir.path(), "spec"), None);
    assert_eq!(project_template(dir.path(), "secrets"), None);
    assert_eq!(project_template(dir.path(), "../spec"), None);
}

#[test]
fn test_project_templates_instruction_keeps_required_structure() {
    let text = SpecCommand::build_template_instruction("specs/auth/SPEC.md", "## Risks\n");
    assert!(text.contains("specs/auth/SPEC.md"), "{text}");
    assert!(text.contains("## Risks"), "{text}");
    assert!(text.contains("the rules above win"), "{text}");
}

#[tokio::test]
async fn test_project_templates_directory_is_not_a_spec() {
    let dir = crate::test_temp_dir().unwrap();
    write_template(dir.path(), "spec", "# Spec\n");
    std::fs::create_dir_all(dir.path().join("real")).unwrap();
    std::fs::write(
        dir.path().join("real/SPEC.md"),
        "---\nstatus: draft\n---\n# Real\n",
    )
    .unwrap();
    let specs = SpecIo::discover_specs(dir.path()).await.unwrap();
    let ids: Vec<String> = specs.iter().map(|s| s.id.to_string()).collect();
    assert_eq!(ids, vec!["real".to_string()]);
}
