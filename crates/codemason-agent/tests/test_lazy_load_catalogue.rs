//! Tests for the lazy-load bundle catalogue (spec `metatoolspec` FR-015).
//!
//! The catalogue is the coarse grouping of every registered tool: `core` first,
//! then the permission families alphabetically, then `mcp:*`, then `plugin:*`,
//! with every tool in exactly one non-empty, alphabetically sorted bundle.
//! Bundle membership comes from the live `Tool` (`permission_category`,
//! `mcp_wrapper_info`) - never from the tool's name - and the catalogue is a
//! snapshot frozen at build time.

use std::sync::Arc;

use codemason_agent::tool::lazy_load::{CORE_TOOLS, OTHER_BUNDLE_NAME, ToolBundle, ToolCatalogue};
use codemason_agent::tool::{Tool, ToolContext, ToolOutput, ToolRegistry, create_default_registry};
use codemason_config::CORE_BUNDLE_NAME;
use serde_json::Value;

/// A registered tool with a chosen name, permission category and optional MCP
/// wrapper metadata, so bundle assignment can be tested without a real server
/// or plugin.
struct StubTool {
    name: &'static str,
    category: &'static str,
    mcp: Option<(&'static str, &'static str)>,
}

impl StubTool {
    fn plain(name: &'static str, category: &'static str) -> Self {
        Self {
            name,
            category,
            mcp: None,
        }
    }
}

#[async_trait::async_trait]
impl Tool for StubTool {
    fn name(&self) -> &str {
        self.name
    }

    fn description(&self) -> &'static str {
        "stub tool"
    }

    fn parameters_schema(&self) -> Value {
        serde_json::json!({"type": "object", "properties": {}})
    }

    fn permission_category(&self) -> &str {
        self.category
    }

    fn mcp_wrapper_info(&self) -> Option<(&str, &str)> {
        self.mcp
    }

    async fn execute(&self, _input: Value, _ctx: &ToolContext) -> anyhow::Result<ToolOutput> {
        anyhow::bail!("stub tool is not executable")
    }
}

/// A registry holding `tools`, for the synthetic-catalogue cases.
fn registry_with(tools: Vec<StubTool>) -> ToolRegistry {
    let registry = ToolRegistry::new();
    for tool in tools {
        registry.register(Arc::new(tool));
    }
    registry
}

/// Every tool name in the catalogue, in section order.
fn all_names(catalogue: &ToolCatalogue) -> Vec<String> {
    catalogue
        .bundles()
        .iter()
        .flat_map(|bundle| bundle.tools.iter().cloned())
        .collect()
}

#[test]
fn test_catalogue_places_every_registered_tool_in_exactly_one_bundle() {
    let registry = create_default_registry();
    let catalogue = ToolCatalogue::build(&registry);

    let registered = registry.list();
    let names = all_names(&catalogue);

    assert_eq!(
        catalogue.tool_count(),
        registered.len(),
        "every registered tool is in the catalogue"
    );
    assert_eq!(
        names.len(),
        registered.len(),
        "no tool is listed twice across the bundles"
    );

    let mut sorted = names.clone();
    sorted.sort();
    let mut expected = registered.clone();
    expected.sort();
    assert_eq!(
        sorted, expected,
        "the catalogue covers exactly the registry, no more and no fewer"
    );

    for name in &registered {
        let bundle_name = catalogue
            .bundle_of(name)
            .unwrap_or_else(|| panic!("{name} has no bundle"));
        let bundle = catalogue
            .get(bundle_name)
            .unwrap_or_else(|| panic!("bundle {bundle_name} is missing"));
        assert!(bundle.contains(name), "{name} is not in its own bundle");
    }
}

#[test]
fn test_every_bundle_is_non_empty_and_sorted_by_name() {
    let catalogue = ToolCatalogue::build(&create_default_registry());
    assert!(!catalogue.is_empty());
    assert!(
        !catalogue.bundles().is_empty(),
        "a non-empty registry yields at least one bundle"
    );

    for bundle in catalogue.bundles() {
        assert!(!bundle.tools.is_empty(), "bundle {} is empty", bundle.name);
        let mut sorted = bundle.tools.clone();
        sorted.sort();
        assert_eq!(
            bundle.tools, sorted,
            "bundle {} is not sorted by tool name",
            bundle.name
        );
        assert_eq!(
            bundle
                .tools
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            bundle.tools.len(),
            "bundle {} lists a tool twice",
            bundle.name
        );
    }
}

/// Every sub-agent must end its run with `agent_complete`, and the agent that
/// started it follows it with `wait_agents` and `list_agents`, so lazy mode
/// sends them from the first request instead of making the model load them.
#[test]
fn test_agent_run_tools_are_always_sent() {
    let catalogue = ToolCatalogue::build(&create_default_registry());
    for tool in ["agent_complete", "list_agents", "wait_agents"] {
        assert_eq!(catalogue.bundle_of(tool), Some(CORE_BUNDLE_NAME), "{tool}");
    }
}

#[test]
fn test_core_bundle_is_pinned_to_the_core_tools() {
    let registry = create_default_registry();
    let catalogue = ToolCatalogue::build(&registry);
    let core = catalogue
        .get(CORE_BUNDLE_NAME)
        .expect("the default registry has a core bundle");

    let mut expected: Vec<String> = CORE_TOOLS.iter().map(|name| (*name).to_string()).collect();
    expected.sort();
    assert_eq!(
        core.tools, expected,
        "the core bundle holds exactly CORE_TOOLS, each of which must be registered"
    );
    for name in CORE_TOOLS {
        let tool = registry.get(name);
        assert!(
            tool.is_some(),
            "CORE_TOOLS names `{name}`, which is not a registered tool"
        );
    }
    assert_eq!(
        catalogue.bundle_of("Bash").map(str::to_string),
        Some(CORE_BUNDLE_NAME.to_string()),
        "a core tool is not in a permission family even though it has one"
    );
}

#[test]
fn test_sections_run_core_then_families_then_mcp_then_plugin() {
    let registry = registry_with(vec![
        StubTool::plain("Bash", "bash:execute"),
        StubTool::plain("read", "file:read"),
        StubTool::plain("git_status", "git:read"),
        StubTool::plain("websearch", "web"),
        StubTool {
            name: "mcp_files_read",
            category: "mcp",
            mcp: Some(("files", "read")),
        },
        StubTool {
            name: "plugin_demo_hello",
            category: "none",
            mcp: None,
        },
    ]);
    let catalogue = ToolCatalogue::build(&registry);

    let order: Vec<&str> = catalogue
        .bundles()
        .iter()
        .map(|bundle| bundle.name.as_str())
        .collect();
    assert_eq!(
        order,
        vec!["core", "git", "web", "mcp:files", "plugin:demo"],
        "sections are core, families alphabetically, mcp:*, plugin:*"
    );
    assert_eq!(
        catalogue.get("core").map(|bundle| bundle.tools.clone()),
        Some(vec!["Bash".to_string(), "read".to_string()]),
        "core rows are sorted by name"
    );
}

#[test]
fn test_families_come_from_the_permission_category_leading_segment() {
    let catalogue = ToolCatalogue::build(&create_default_registry());
    for (tool, family) in [
        ("rm", "file"),
        ("git_status", "git"),
        ("github_list_issues", "github"),
        ("gitlab_list_issues", "gitlab"),
        ("codeindex_search", "codeindex"),
        ("team_create", "team"),
        ("EnterPlanMode", "plan"),
        ("calculator", "none"),
        ("webfetch", "web"),
    ] {
        assert_eq!(
            catalogue.bundle_of(tool),
            Some(family),
            "{tool} should be in the `{family}` family"
        );
    }
    // `team_wait` is the documented trap: its name says team_* but its
    // permission category is `agent:spawn`, so the family is `agent`.
    assert_eq!(
        catalogue.bundle_of("team_wait"),
        Some("agent"),
        "the family is read from permission_category, not from the tool name"
    );
    assert!(
        !catalogue
            .get(CORE_BUNDLE_NAME)
            .is_some_and(|core| core.contains("rm")),
        "a file-family tool outside CORE_TOOLS is not in core"
    );
}

#[test]
fn test_mcp_tool_lands_in_its_server_bundle() {
    let registry = registry_with(vec![StubTool {
        name: "mcp_docs_search_pages",
        category: "mcp",
        mcp: Some(("docs_server", "search_pages")),
    }]);
    let catalogue = ToolCatalogue::build(&registry);

    assert_eq!(
        catalogue.bundle_of("mcp_docs_search_pages"),
        Some("mcp:docs_server"),
        "an MCP tool is grouped by its server id, underscores and all"
    );
    assert_eq!(
        catalogue.get("mcp:docs_server").map(|b| &b.tools[..]),
        Some(&["mcp_docs_search_pages".to_string()][..])
    );
}

#[test]
fn test_plugin_tool_lands_in_its_plugin_bundle() {
    let registry = registry_with(vec![
        StubTool::plain("plugin_demo_hello", "none"),
        StubTool::plain("plugin_other_bye", "web:search"),
    ]);
    let catalogue = ToolCatalogue::build(&registry);

    assert_eq!(
        catalogue.bundle_of("plugin_demo_hello"),
        Some("plugin:demo"),
        "a plugin tool joins its plugin's bundle whatever its category"
    );
    assert_eq!(
        catalogue.bundle_of("plugin_other_bye"),
        Some("plugin:other")
    );
}

#[test]
fn test_tool_with_no_family_falls_back_to_the_other_bundle() {
    let registry = registry_with(vec![
        StubTool::plain("bare", ""),
        StubTool::plain("whitespace", "   "),
    ]);
    let catalogue = ToolCatalogue::build(&registry);

    assert_eq!(catalogue.bundle_of("bare"), Some(OTHER_BUNDLE_NAME));
    assert_eq!(catalogue.bundle_of("whitespace"), Some(OTHER_BUNDLE_NAME));
}

#[test]
fn test_catalogue_is_a_frozen_snapshot_of_the_registry_at_build_time() {
    let registry = registry_with(vec![StubTool::plain("early", "file:read")]);
    let catalogue = ToolCatalogue::build(&registry);

    registry.register(Arc::new(StubTool::plain("late", "file:read")));

    assert!(
        !catalogue.contains("late"),
        "a tool registered after the build is not in the held catalogue (FR-015 freeze)"
    );
    assert_eq!(catalogue.bundle_of("late"), None);
    assert_eq!(catalogue.tool_count(), 1);
    assert_eq!(
        catalogue.get("file").map(|b| b.tools.clone()),
        Some(vec!["early".to_string()])
    );

    let rebuilt = ToolCatalogue::build(&registry);
    assert_eq!(
        rebuilt.get("file"),
        Some(&ToolBundle {
            name: "file".to_string(),
            tools: vec!["early".to_string(), "late".to_string()],
        }),
        "a fresh catalogue built after the registry change picks the tool up"
    );
}

#[test]
fn test_empty_registry_yields_an_empty_catalogue() {
    let catalogue = ToolCatalogue::build(&ToolRegistry::new());
    assert!(catalogue.is_empty());
    assert!(
        catalogue.bundles().is_empty(),
        "an empty registry yields no bundle"
    );
    assert_eq!(catalogue.tool_count(), 0);
    assert_eq!(catalogue.bundle_of("anything"), None);
    assert_eq!(catalogue, ToolCatalogue::default());
}
