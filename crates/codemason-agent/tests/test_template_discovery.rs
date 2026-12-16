//! Tests-only coverage for prompt-template discovery and loading
//! (`codemason_agent::template::discover_templates`).
//!
//! Bundled templates always load; project templates come from
//! `<working_dir>/.codemason/templates/*.md` and must override a bundled template
//! of the same name. All I/O is confined to a temp working directory.

use codemason_agent::template::{
    TemplateInfo, TemplateScope, discover_templates, set_personal_templates_root_for_test,
};

/// Pin the personal-templates root to a non-existent path under the test's
/// scratch dir so the developer's real `~/.config/codemason/templates` is
/// never read (the process-wide pin is first-set-wins).
fn pin_personal_templates_outside_user_dir(dir: &std::path::Path) {
    set_personal_templates_root_for_test(dir.join("no-personal-templates"));
}

fn write_template(dir: &std::path::Path, name: &str, body: &str) {
    let tdir = dir.join(".codemason").join("templates");
    std::fs::create_dir_all(&tdir).expect("create templates dir");
    std::fs::write(tdir.join(format!("{name}.md")), body).expect("write template");
}

#[test]
fn bundled_templates_are_discovered() {
    let dir = crate::test_temp_dir().expect("tempdir");
    pin_personal_templates_outside_user_dir(dir.path());
    let templates = discover_templates(dir.path());

    for name in ["code-review", "bug-fix", "feature", "test-plan"] {
        let t = templates
            .get(name)
            .unwrap_or_else(|| panic!("bundled template {name} must be present"));
        assert_eq!(t.scope, TemplateScope::Bundled);
        assert!(t.placeholders.iter().any(|p| p == "arguments"));
    }
}

#[test]
fn project_template_is_loaded_and_overrides_bundled() {
    let dir = crate::test_temp_dir().expect("tempdir");
    pin_personal_templates_outside_user_dir(dir.path());
    write_template(dir.path(), "code-review", "PROJECT OVERRIDE {{arguments}}");
    write_template(dir.path(), "custom-note", "Custom body {{title}}");

    let templates = discover_templates(dir.path());

    let overridden = templates.get("code-review").expect("project override");
    assert_eq!(overridden.scope, TemplateScope::Project);
    assert!(overridden.body.starts_with("PROJECT OVERRIDE"));
    assert!(overridden.source_path.ends_with("code-review.md"));

    let custom = templates.get("custom-note").expect("custom template");
    assert!(custom.placeholders.iter().any(|p| p == "title"));
    assert_eq!(custom.name, "custom-note");
}

#[test]
fn non_markdown_files_are_ignored() {
    let dir = crate::test_temp_dir().expect("tempdir");
    pin_personal_templates_outside_user_dir(dir.path());
    let tdir = dir.path().join(".codemason").join("templates");
    std::fs::create_dir_all(&tdir).expect("dir");
    std::fs::write(tdir.join("notes.txt"), "not a template").expect("write txt");

    let templates = discover_templates(dir.path());
    assert!(
        !templates.contains_key("notes"),
        "txt files are not templates"
    );
}

#[test]
fn project_template_symlink_is_not_followed() {
    #[cfg(unix)]
    {
        let dir = crate::test_temp_dir().expect("tempdir");
        pin_personal_templates_outside_user_dir(dir.path());
        let outside = crate::test_temp_dir().expect("outside tempdir");
        let secret = outside.path().join("secret.md");
        std::fs::write(&secret, "TOP SECRET {{arguments}}").expect("write secret");

        let tdir = dir.path().join(".codemason").join("templates");
        std::fs::create_dir_all(&tdir).expect("create templates dir");
        std::os::unix::fs::symlink(&secret, tdir.join("leak.md")).expect("create symlink");

        let templates = discover_templates(dir.path());
        assert!(
            !templates.contains_key("leak"),
            "a symlinked template file must not be discovered: {:?}",
            templates.keys().collect::<Vec<_>>()
        );
        assert!(
            !templates.values().any(|t| t.body.contains("TOP SECRET")),
            "no template may read a file outside the workspace through a symlink"
        );
    }
}

#[test]
fn symlinked_project_templates_directory_is_not_followed() {
    #[cfg(unix)]
    {
        let dir = crate::test_temp_dir().expect("tempdir");
        pin_personal_templates_outside_user_dir(dir.path());
        let outside = crate::test_temp_dir().expect("outside tempdir");
        std::fs::write(outside.path().join("leak.md"), "OUTSIDE TEMPLATE").expect("write");

        let codemason_dir = dir.path().join(".codemason");
        std::fs::create_dir_all(&codemason_dir).expect("create .codemason");
        std::os::unix::fs::symlink(outside.path(), codemason_dir.join("templates"))
            .expect("create symlink dir");

        let templates = discover_templates(dir.path());
        assert!(
            !templates.contains_key("leak"),
            "a symlinked templates directory must not be followed"
        );
    }
}

/// F077/F075: substitution is one pass over the original body, so a value that
/// contains placeholder syntax is emitted verbatim instead of being re-expanded
/// (which also made the result depend on HashMap iteration order).
#[test]
fn apply_does_not_re_expand_substituted_values() {
    let template = TemplateInfo::new("t", "{{title}}");
    let mut subs = std::collections::HashMap::new();
    subs.insert("title".to_string(), "Fix {{description}}".to_string());
    subs.insert("description".to_string(), "login".to_string());
    assert_eq!(
        template.apply(&subs),
        "Fix {{description}}",
        "a substituted value must not be scanned for placeholders again"
    );

    let template = TemplateInfo::new("t", "Args: {{arguments}}");
    assert_eq!(
        template.apply_simple("x{{arguments}}y"),
        "Args: x{{arguments}}y",
        "the arguments text must be inserted literally, never re-expanded"
    );
}

#[test]
fn template_new_extracts_placeholders_and_applies_substitutions() {
    let mut t = TemplateInfo::new("t", "{{a}} and {{b}} and {{a}}");
    // Unique placeholders only.
    assert_eq!(t.placeholders.len(), 2);
    t.description = Some("desc".to_string());

    let mut subs = std::collections::HashMap::new();
    subs.insert("a".to_string(), "1".to_string());
    subs.insert("b".to_string(), "2".to_string());
    assert_eq!(t.apply(&subs), "1 and 2 and 1");

    // `{{arguments}}` with no entry collapses to empty.
    let args_template = TemplateInfo::new("args", "Args: {{arguments}}");
    assert_eq!(
        args_template.apply(&std::collections::HashMap::new()),
        "Args: "
    );

    // Display for scopes.
    assert_eq!(TemplateScope::Project, TemplateScope::Project);
}
