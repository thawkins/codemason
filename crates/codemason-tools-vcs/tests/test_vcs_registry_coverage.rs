//! Coverage tests for the extracted VCS tool list and the `Tool` trait
//! surface (`crate::lib.rs`, `crate::registry`).
//!
//! `create_vcs_registry()` builds every VCS tool, and these tests invoke
//! `name()`, `description()`, and `parameters_schema()` on each one.
//! Exercising the list therefore drives the per-tool metadata methods that
//! are otherwise only reachable through a live agent session, and pins the
//! tool set's naming contract.

use std::sync::Arc;

use codemason_tools_vcs::Tool;
use codemason_tools_vcs::registry::create_vcs_registry;
use serde_json::Value;

/// Look up a tool in the VCS tool list by name.
fn find_tool(tools: &[Arc<dyn Tool>], name: &str) -> Option<Arc<dyn Tool>> {
    tools.iter().find(|tool| tool.name() == name).cloned()
}

#[test]
fn test_create_vcs_registry_definitions_covers_every_tool() {
    let tools = create_vcs_registry();

    // The list holds the full GitHub + GitLab + local-git surface.
    assert!(
        tools.len() >= 40,
        "expected the full VCS tool surface, got {}",
        tools.len()
    );

    // Tool names are unique and each tool carries its real name, a non-empty
    // description, and an object parameters schema.
    let mut names: Vec<&str> = tools.iter().map(|tool| tool.name()).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), tools.len(), "tool names must be unique");

    for tool in &tools {
        assert!(!tool.name().is_empty(), "tool name must not be empty");
        assert!(
            !tool.description().is_empty(),
            "tool {} must have a description",
            tool.name()
        );
        assert_eq!(
            tool.parameters_schema().get("type").and_then(Value::as_str),
            Some("object"),
            "tool {} must expose an object schema",
            tool.name()
        );
    }
}

#[test]
fn test_registry_get_list_and_permission_categories() {
    let tools = create_vcs_registry();
    let names: Vec<String> = tools.iter().map(|tool| tool.name().to_string()).collect();
    assert_eq!(names.len(), tools.len());

    // Every listed tool is fetchable and reports a permission category
    // drawn from the shared `git:`/`github:`/`gitlab:` families.
    for name in &names {
        let tool =
            find_tool(&tools, name).unwrap_or_else(|| panic!("tool {name} must be retrievable"));
        assert_eq!(tool.name(), name, "lookup must round-trip the name");
        let category = tool.permission_category();
        assert!(
            category.starts_with("git:")
                || category.starts_with("github:")
                || category.starts_with("gitlab:"),
            "tool {name} has unexpected permission category {category}"
        );
    }

    assert!(find_tool(&tools, "git_status").is_some());
    assert!(find_tool(&tools, "github_list_issues").is_some());
    assert!(find_tool(&tools, "gitlab_list_pipelines").is_some());
    assert!(find_tool(&tools, "nonexistent_tool_xyz").is_none());
}
