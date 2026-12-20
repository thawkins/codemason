//! Tests for the session adopted tool set (spec `metatoolspec` FR-003, FR-004,
//! FR-008): the ordered base set (core tools, meta-tools, pinned bundles), the
//! append-only loads, the per-session store and the status view.
//!
//! The definitions handed to `AdoptedSet::new` stand in for the array the
//! session's filters allow: every test derives them from the default registry
//! (plus the two meta-tool definitions, which the agent crate does not register
//! until the meta-tool tasks land), so the catalogue and the definitions come
//! from the same registry snapshot.

use std::sync::Arc;

use codemason_agent::llm::ToolDefinition;
use codemason_agent::tool::create_default_registry;
use codemason_agent::tool::lazy_load::{
    AdoptedSet, AdoptedSetStore, AdoptedStatus, CORE_TOOLS, EpochReason, META_TOOLS, ToolCatalogue,
    resolve_pinned_bundles,
};
use codemason_config::CORE_BUNDLE_NAME;
use serde_json::json;

/// The catalogue built from the default registry.
fn catalogue() -> Arc<ToolCatalogue> {
    Arc::new(ToolCatalogue::build(&create_default_registry()))
}

/// The default registry's definitions plus any meta-tool the base set includes
/// that the registry does not carry yet (FR-005, FR-006), sorted by name like
/// `ToolRegistry::definitions`.
fn definitions_with_meta() -> Arc<Vec<ToolDefinition>> {
    let mut defs: Vec<ToolDefinition> = create_default_registry().definitions().as_ref().clone();
    for name in META_TOOLS {
        if defs.iter().any(|definition| definition.name == *name) {
            continue;
        }
        defs.push(ToolDefinition {
            name: (*name).to_string(),
            description: format!("meta-tool {name}"),
            parameters: json!({"type": "object", "properties": {}}),
        });
    }
    defs.sort_by(|a, b| a.name.cmp(&b.name));
    Arc::new(defs)
}

/// An adopted set over the default registry with `pins` as the pinned bundles.
fn new_set(pins: &[&str]) -> AdoptedSet {
    let pins: Vec<String> = pins.iter().map(|name| (*name).to_string()).collect();
    AdoptedSet::new(
        1,
        EpochReason::SessionStart,
        definitions_with_meta(),
        catalogue(),
        &pins,
        &[],
    )
}

/// The tools of the named bundle, or a panic naming it.
fn bundle_tools(catalogue: &ToolCatalogue, name: &str) -> Vec<String> {
    catalogue
        .get(name)
        .unwrap_or_else(|| panic!("no bundle `{name}`"))
        .tools
        .clone()
}

/// The names of a resolved definition array, in order.
fn resolved_names(defs: &Arc<Vec<ToolDefinition>>) -> Vec<String> {
    defs.iter().map(|def| def.name.clone()).collect()
}

/// The names of an adopted set, as owned strings.
fn names_of(set: &AdoptedSet) -> Vec<String> {
    set.names().iter().map(|name| (*name).to_string()).collect()
}

#[test]
fn test_base_set_is_core_and_meta_tools_in_registry_name_order() {
    let set = new_set(&[]);

    let mut expected: Vec<String> = CORE_TOOLS.iter().map(|name| (*name).to_string()).collect();
    expected.extend(META_TOOLS.iter().map(|name| (*name).to_string()));
    expected.sort();

    assert_eq!(
        set.base(),
        expected.as_slice(),
        "the base set is the core tools plus the two meta-tools, sorted"
    );
    assert_eq!(set.names(), names_of(&set));
    assert_eq!(
        resolved_names(&set.resolved()),
        expected,
        "the resolved definitions are the base set, in order"
    );
    assert!(set.loaded().is_empty(), "a new epoch has loaded nothing");
    assert_eq!(set.epoch(), 1);
    assert_eq!(set.reason(), EpochReason::SessionStart);

    assert_eq!(set.status_of("Bash"), Some(AdoptedStatus::Sent));
    assert_eq!(set.status_of("tool_search"), Some(AdoptedStatus::Sent));
    assert_eq!(set.status_of("load_tools"), Some(AdoptedStatus::Sent));
    assert!(set.contains("Bash"));
    assert!(!set.contains("git_status"));

    assert_eq!(
        set.status_of("git_status"),
        Some(AdoptedStatus::Deferred),
        "a deferrable tool reads as deferred, not sent"
    );
    assert!(set.is_deferrable("git_status"));
    assert!(
        !set.names().contains(&"git_status"),
        "a deferred tool is not advertised"
    );
    assert!(!set.names().contains(&"gitlab_list_issues"));
    assert_eq!(set.status_of("no_such_tool"), None);
}

#[test]
fn test_pinned_bundles_join_the_base_set_and_a_core_tool_stays_sent() {
    let set = new_set(&["git", "file"]);

    assert_eq!(set.status_of("git_status"), Some(AdoptedStatus::Pinned));
    assert_eq!(
        set.status_of("rm"),
        Some(AdoptedStatus::Pinned),
        "a non-core tool of a pinned bundle is pinned"
    );
    assert_eq!(
        set.status_of("read"),
        Some(AdoptedStatus::Sent),
        "a core tool that also belongs to a pinned bundle stays sent"
    );

    for tool in bundle_tools(set.catalogue(), "git") {
        assert!(
            set.contains(&tool),
            "pinned `{tool}` is not in the base set"
        );
    }
    let mut sorted = set.base().to_vec();
    sorted.sort();
    assert_eq!(
        set.base(),
        sorted.as_slice(),
        "the base set stays in registry-name order with pins"
    );

    let unpinned = new_set(&[]);
    let unknown_pin = new_set(&["no_such_bundle"]);
    assert_eq!(
        unknown_pin.base(),
        unpinned.base(),
        "an unknown pinned bundle name is ignored"
    );
}

#[test]
fn test_append_adds_a_bundle_sorted_at_the_end() {
    let mut set = new_set(&[]);
    let git = bundle_tools(set.catalogue(), "git");
    let before = resolved_names(&set.resolved());

    let added = set.append("git", git.clone());

    assert_eq!(
        added, git,
        "every git tool is new and the added list is sorted"
    );
    assert_eq!(set.status_of("git_status"), Some(AdoptedStatus::Loaded));
    assert!(!set.is_deferrable("git_status"));
    assert_eq!(set.loaded().len(), 1);
    assert_eq!(set.loaded()[0].bundle, "git");
    assert_eq!(set.loaded()[0].tools, git);

    let after = resolved_names(&set.resolved());
    assert_eq!(after.len(), before.len() + git.len());
    assert_eq!(
        &after[..before.len()],
        before.as_slice(),
        "the base set is unchanged by a load"
    );
    assert_eq!(
        &after[before.len()..],
        git.as_slice(),
        "the bundle is appended contiguously at the end, in name order"
    );
}

#[test]
fn test_appending_the_same_bundle_twice_adds_nothing_and_leaves_the_array_alone() {
    let mut set = new_set(&[]);
    let git = bundle_tools(set.catalogue(), "git");
    let first = set.append("git", git.clone());
    assert_eq!(first, git, "the first append adds the whole git bundle");

    let resolved_before = set.resolved();
    let names_before = names_of(&set);

    let second = set.append("git", git);

    assert!(
        second.is_empty(),
        "re-appending an adopted bundle adds nothing: {second:?}"
    );
    assert!(
        Arc::ptr_eq(&resolved_before, &set.resolved()),
        "a no-op append must not rebuild the resolved array"
    );
    assert_eq!(set.loaded().len(), 1, "no second block is recorded");
    assert_eq!(names_of(&set), names_before);
}

#[test]
fn test_append_skips_adopted_duplicate_and_unknown_names() {
    let mut set = new_set(&[]);

    let added = set.append(
        "mixed",
        ["Bash", "git_status", "read", "no_such_tool", "git_status"]
            .iter()
            .map(|name| (*name).to_string())
            .collect(),
    );

    assert_eq!(
        added,
        vec!["git_status".to_string()],
        "only the registered, not-yet-adopted name is appended, once"
    );
    assert_eq!(set.status_of("Bash"), Some(AdoptedStatus::Sent));
    assert_eq!(set.status_of("git_status"), Some(AdoptedStatus::Loaded));
}

#[test]
fn test_withheld_definitions_are_never_adopted() {
    // Simulate the forge filter: a GitHub checkout is not sent the GitLab tools,
    // so they are absent from the advertisable definitions.
    let defs: Vec<ToolDefinition> = definitions_with_meta()
        .iter()
        .filter(|def| !def.name.starts_with("gitlab_"))
        .cloned()
        .collect();
    let catalogue = catalogue();
    let mut set = AdoptedSet::new(
        2,
        EpochReason::ModeChanged,
        Arc::new(defs),
        Arc::clone(&catalogue),
        &[],
        &[],
    );

    let gitlab = bundle_tools(&catalogue, "gitlab");
    assert!(!gitlab.is_empty(), "the gitlab bundle has tools");

    assert!(
        set.append("gitlab", gitlab).is_empty(),
        "a withheld tool can never be adopted"
    );
    assert_eq!(
        set.status_of("gitlab_list_issues"),
        None,
        "a withheld tool has no adopted status (the caller reports `not sent`)"
    );
    assert!(!set.is_deferrable("gitlab_list_issues"));
    assert!(
        set.is_deferrable("github_list_issues"),
        "a tool this checkout may advertise is still deferrable"
    );
}

#[test]
fn test_each_append_extends_the_previous_array_as_a_prefix() {
    let mut set = new_set(&[]);
    let git = bundle_tools(set.catalogue(), "git");
    let web = bundle_tools(set.catalogue(), "web");

    let before = set.resolved();
    set.append("git", git);
    let after_git = set.resolved();
    assert!(
        after_git.len() > before.len(),
        "the git load appended something"
    );
    assert_eq!(
        resolved_names(&after_git)[..before.len()],
        resolved_names(&before)[..],
        "the first load preserved the base set as its prefix"
    );

    set.append("web", web);
    let after_web = set.resolved();
    assert_eq!(
        resolved_names(&after_web)[..after_git.len()],
        resolved_names(&after_git)[..],
        "the second load preserved the whole previous array as its prefix (FR-008)"
    );
    assert_eq!(set.loaded().len(), 2);
    assert_eq!(set.loaded()[1].bundle, "web");
    assert_eq!(set.epoch(), 1, "loading does not start a new epoch");
}

#[test]
fn test_resolve_pinned_bundles_splits_known_from_unknown_names() {
    let catalogue = catalogue();
    let requested = vec![
        "git".to_string(),
        " no_such_bundle ".to_string(),
        "web".to_string(),
        "core".to_string(),
    ];

    let (known, unknown) = resolve_pinned_bundles(&catalogue, &requested);

    assert_eq!(
        known,
        vec!["git".to_string(), "web".to_string(), "core".to_string()]
    );
    assert_eq!(unknown, vec![" no_such_bundle ".to_string()]);
}

#[test]
fn test_accounting_reports_advertised_deferred_and_loaded_from_one_set() {
    let mut set = new_set(&[]);
    let catalogue_total: usize = set
        .catalogue()
        .bundles()
        .iter()
        .map(|bundle| bundle.tools.len())
        .sum();
    let before = set.accounting();
    assert_eq!(before.advertised, set.names().len());
    assert_eq!(before.loaded, 0);
    assert_eq!(
        before.deferred,
        catalogue_total - before.advertised,
        "deferred + advertised covers the catalogue"
    );
    assert_eq!(
        before.advertised_bytes,
        codemason_agent::session::history::estimate_tool_definition_bytes(&set.resolved())
    );
    assert!(before.deferred_bytes > 0, "deferred tools have a size");

    let git = bundle_tools(&set.catalogue(), "git");
    assert_eq!(set.append("git", git.clone()).len(), 19);
    let after = set.accounting();
    assert_eq!(after.advertised, set.names().len());
    assert_eq!(after.loaded, 19);
    assert_eq!(after.deferred, catalogue_total - after.advertised);
    assert_eq!(
        after.deferred,
        before.deferred - 19,
        "a loaded bundle leaves the deferred set"
    );
    assert_eq!(
        after.advertised_bytes,
        codemason_agent::session::history::estimate_tool_definition_bytes(&set.resolved())
    );
    assert!(after.advertised_bytes > before.advertised_bytes);
    assert!(after.deferred_bytes < before.deferred_bytes);
}

#[test]
fn test_status_and_epoch_labels() {
    assert_eq!(AdoptedStatus::Sent.label(), "sent");
    assert_eq!(AdoptedStatus::Pinned.label(), "pinned");
    assert_eq!(AdoptedStatus::Loaded.label(), "loaded");
    assert_eq!(AdoptedStatus::Deferred.label(), "deferred");

    assert_eq!(EpochReason::SessionStart.label(), "session start");
    assert_eq!(EpochReason::ModeChanged.label(), "mode changed");
    assert_eq!(EpochReason::Refresh.label(), "refresh");
    assert_eq!(EpochReason::Compaction.label(), "compaction");

    let set = new_set(&[]);
    assert!(
        set.catalogue().get(CORE_BUNDLE_NAME).is_some(),
        "the set exposes the catalogue it was built with"
    );
}

#[test]
fn test_store_keeps_sets_per_session_and_appends_through_the_lock() {
    let store = AdoptedSetStore::new();
    assert!(store.is_empty());

    let defs = definitions_with_meta();
    let cat = catalogue();
    store.install(
        "s1",
        AdoptedSet::new(
            1,
            EpochReason::SessionStart,
            Arc::clone(&defs),
            Arc::clone(&cat),
            &[],
            &[],
        ),
    );
    store.install(
        "s2",
        AdoptedSet::new(4, EpochReason::Refresh, defs, cat, &[], &[]),
    );
    assert_eq!(store.len(), 2);

    let git = bundle_tools(store.get("s1").expect("s1 set").catalogue(), "git");
    let added = store.append("s1", "git", git.clone());

    assert_eq!(
        added,
        Some(git),
        "the store appends to the session's own set and returns the new names"
    );
    assert_eq!(
        store.get("s1").expect("s1 set").status_of("git_status"),
        Some(AdoptedStatus::Loaded)
    );
    assert_eq!(
        store.get("s2").expect("s2 set").status_of("git_status"),
        Some(AdoptedStatus::Deferred),
        "another session's set is untouched"
    );
    assert_eq!(store.get("s2").expect("s2 set").epoch(), 4);

    assert_eq!(
        store.append("no-such-session", "git", Vec::new()),
        None,
        "appending to a session with no set is refused"
    );

    assert!(store.remove("s1").is_some());
    assert!(store.get("s1").is_none());
    store.clear();
    assert!(store.is_empty());
}
