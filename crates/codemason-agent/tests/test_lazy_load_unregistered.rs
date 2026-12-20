//! Tests for the unregistered-tool-mid-epoch policy and the FR-021 guard's
//! permitted-removal path (spec `metatoolspec` FR-015, FR-021, task T-014).
//!
//! Policy: a tool that disappears from the registry mid-epoch (an MCP server
//! disconnecting) keeps its position in the adopted set but is dropped from the
//! next request, warned once per epoch. The FR-021 prefix guard treats that
//! removal as permitted instead of refusing it; every other removal, reorder or
//! re-encoding is still refused.

use std::sync::Arc;

use codemason_agent::llm::ToolDefinition;
use codemason_agent::tool::lazy_load::{
    AdoptedSet, AdoptedSetStore, AdoptedStatus, EpochReason, PrefixChange, PrefixViolation,
    ToolCatalogue, prefix_violation_with,
};
use codemason_agent::tool::{Tool, ToolContext, ToolOutput, ToolRegistry, create_default_registry};
use serde_json::{Value, json};

/// A definition with the given name and description.
fn definition(name: &str, description: &str) -> ToolDefinition {
    ToolDefinition {
        name: name.to_string(),
        description: description.to_string(),
        parameters: json!({"type": "object", "properties": {}}),
    }
}

/// The names of an adopted set, as owned strings.
fn names_of(set: &AdoptedSet) -> Vec<String> {
    set.names().iter().map(|name| (*name).to_string()).collect()
}

/// The names of a resolved definition array, in order.
fn resolved_names(defs: &[ToolDefinition]) -> Vec<String> {
    defs.iter().map(|d| d.name.clone()).collect()
}

/// A set over `registry` with the git bundle loaded.
fn set_with_git(registry: &ToolRegistry) -> AdoptedSet {
    let mut set = AdoptedSet::new(
        1,
        EpochReason::SessionStart,
        registry.definitions(),
        Arc::new(ToolCatalogue::build(registry)),
        &[],
        &[],
    );
    let git = set
        .catalogue()
        .get("git")
        .expect("git bundle")
        .tools
        .clone();
    assert_eq!(set.append("git", git).len(), 19);
    set
}

/// A stand-in tool named `git_status`, for re-registration.
struct GitStatusStub;

#[async_trait::async_trait]
impl Tool for GitStatusStub {
    fn name(&self) -> &'static str {
        "git_status"
    }

    fn description(&self) -> &'static str {
        "git status stub"
    }

    fn parameters_schema(&self) -> Value {
        json!({"type": "object", "properties": {}})
    }

    fn permission_category(&self) -> &'static str {
        "git:read"
    }

    async fn execute(&self, _input: Value, _ctx: &ToolContext) -> anyhow::Result<ToolOutput> {
        Ok(ToolOutput {
            content: String::new(),
            metadata: None,
        })
    }
}

// ---------------------------------------------------------------------------
// FR-021's permitted-removal path: prefix_violation_with
// ---------------------------------------------------------------------------

#[test]
fn test_prefix_violation_with_permits_dropping_an_unregistered_entry() {
    let previous = vec![
        definition("a", "first"),
        definition("b", "second"),
        definition("c", "third"),
    ];
    let next = vec![definition("a", "first"), definition("c", "third")];
    let gone = |name: &str| name != "b";

    assert_eq!(
        prefix_violation_with(&previous, &next, &gone),
        None,
        "dropping an entry whose tool has left the registry is permitted"
    );
    assert_eq!(
        prefix_violation_with(&previous, &next, &|_| true),
        Some(PrefixViolation {
            entry: "b".to_string(),
            change: PrefixChange::Removed,
        }),
        "the same removal is refused while the tool is still registered"
    );
}

#[test]
fn test_prefix_violation_with_permits_only_unregistered_tail_entries_to_go() {
    let previous = vec![definition("a", "first"), definition("b", "second")];

    assert_eq!(
        prefix_violation_with(&previous, &[definition("a", "first")], &|name| name != "b"),
        None,
        "an unregistered tail entry may drop out"
    );
    assert_eq!(
        prefix_violation_with(&previous, &[definition("a", "first")], &|_| true),
        Some(PrefixViolation {
            entry: "b".to_string(),
            change: PrefixChange::Removed,
        }),
        "a registered tail entry may not"
    );
    assert_eq!(
        prefix_violation_with(&previous, &[definition("b", "second")], &|_| true),
        Some(PrefixViolation {
            entry: "a".to_string(),
            change: PrefixChange::Removed,
        }),
        "dropping a registered head entry is still a removal"
    );
}

#[test]
fn test_prefix_violation_with_still_refuses_reorder_and_reencode() {
    let previous = vec![definition("a", "first"), definition("b", "second")];
    let swapped = vec![definition("b", "second"), definition("a", "first")];
    assert_eq!(
        prefix_violation_with(&previous, &swapped, &|_| true),
        Some(PrefixViolation {
            entry: "a".to_string(),
            change: PrefixChange::Reordered,
        }),
        "a reorder of registered entries is refused"
    );

    let reencoded = vec![definition("a", "changed text"), definition("b", "second")];
    assert_eq!(
        prefix_violation_with(&previous, &reencoded, &|_| true),
        Some(PrefixViolation {
            entry: "a".to_string(),
            change: PrefixChange::Reencoded,
        }),
        "a re-encoding of a registered entry is refused"
    );
    assert_eq!(
        prefix_violation_with(&previous, &reencoded, &|name| name != "a"),
        Some(PrefixViolation {
            entry: "a".to_string(),
            change: PrefixChange::Reencoded,
        }),
        "a present entry whose bytes changed is a re-encoding even if its tool is gone"
    );
}

// ---------------------------------------------------------------------------
// The adopted set: keep the position, drop the definition from the request
// ---------------------------------------------------------------------------

#[test]
fn test_resolved_live_drops_only_the_unregistered_tool_and_keeps_the_order() {
    let registry = create_default_registry();
    let set = set_with_git(&registry);
    let before = names_of(&set);

    registry.remove_all(&["git_status".to_string()]);
    let live = set.resolved_live(&registry);

    let expected: Vec<String> = before
        .iter()
        .filter(|name| name.as_str() != "git_status")
        .cloned()
        .collect();
    assert_eq!(
        resolved_names(&live),
        expected,
        "only the unregistered tool is omitted; every other entry keeps its position"
    );
    assert_eq!(
        names_of(&set),
        before,
        "the adopted set itself keeps the tool's position so a reconnect restores its slot"
    );
    assert_eq!(
        set.status_of("git_status"),
        Some(AdoptedStatus::Loaded),
        "the adopted status is unchanged while the tool is gone"
    );
    assert_eq!(
        set.loaded()[0].tools.len(),
        19,
        "the loaded block keeps its full name list"
    );
}

#[test]
fn test_resolved_live_is_the_cached_arc_when_everything_is_registered() {
    let registry = create_default_registry();
    let set = set_with_git(&registry);

    let live = set.resolved_live(&registry);
    assert!(
        Arc::ptr_eq(&live, &set.resolved()),
        "with every adopted tool registered the cached Arc is returned unchanged (NFR-002)"
    );
}

#[test]
fn test_a_re_registered_tool_returns_to_its_slot_in_the_same_epoch() {
    let registry = create_default_registry();
    let set = set_with_git(&registry);
    let before = names_of(&set);

    registry.remove_all(&["git_status".to_string()]);
    let while_gone = resolved_names(&set.resolved_live(&registry));
    assert!(!while_gone.contains(&"git_status".to_string()));

    registry.register(Arc::new(GitStatusStub));
    assert_eq!(
        resolved_names(&set.resolved_live(&registry)),
        before,
        "the tool is back in the slot it held before it disappeared"
    );
}

#[test]
fn test_resolved_live_is_stable_across_repeated_calls_while_gone() {
    let registry = create_default_registry();
    let set = set_with_git(&registry);
    registry.remove_all(&["git_status".to_string()]);

    let first = resolved_names(&set.resolved_live(&registry));
    let second = resolved_names(&set.resolved_live(&registry));
    assert_eq!(
        first, second,
        "the policy is idempotent: the same array on every call, warned once per epoch"
    );
}

// ---------------------------------------------------------------------------
// The guard at the store: install_with permits a registry removal
// ---------------------------------------------------------------------------

/// The registry's definitions minus `withheld`.
fn definitions_without(withheld: &[&str]) -> Arc<Vec<ToolDefinition>> {
    let mut defs: Vec<ToolDefinition> = create_default_registry()
        .definitions()
        .iter()
        .filter(|definition| !withheld.contains(&definition.name.as_str()))
        .cloned()
        .collect();
    defs.sort_by(|a, b| a.name.cmp(&b.name));
    Arc::new(defs)
}

/// Set epoch 1 with the git tools whose names survive `withheld` loaded.
fn set_with_git_without(registry: &ToolRegistry, withheld: &[&str]) -> AdoptedSet {
    let mut set = AdoptedSet::new(
        1,
        EpochReason::SessionStart,
        definitions_without(withheld),
        Arc::new(ToolCatalogue::build(registry)),
        &[],
        &[],
    );
    let git = set
        .catalogue()
        .get("git")
        .expect("git bundle")
        .tools
        .clone();
    set.append("git", git);
    set
}

#[test]
fn test_install_with_permits_a_removal_of_an_unregistered_entry() {
    let registry = create_default_registry();
    let store = AdoptedSetStore::new();
    assert!(store.install("s1", set_with_git(&registry)));

    // The replacement drops `git_status` - which has left the registry.
    let replacement = set_with_git_without(&registry, &["git_status"]);
    assert!(
        store.install_with("s1", replacement.clone(), &|name| name != "git_status"),
        "dropping an entry whose tool is no longer registered is permitted (FR-021)"
    );
    let installed = store.get("s1").expect("the replacement is installed");
    assert!(
        !installed.names().contains(&"git_status"),
        "the replacement is the installed set"
    );
    assert_eq!(installed.loaded().len(), 1);
    assert_eq!(
        installed.status_of("git_log"),
        Some(AdoptedStatus::Loaded),
        "the remaining entries keep their status and order"
    );
}

#[test]
fn test_install_still_refuses_the_same_removal_while_the_tool_is_registered() {
    let registry = create_default_registry();
    let store = AdoptedSetStore::new();
    assert!(store.install("s1", set_with_git(&registry)));
    let before = names_of(&store.get("s1").expect("set"));

    let replacement = set_with_git_without(&registry, &["git_status"]);
    assert!(
        !store.install("s1", replacement.clone()),
        "with every tool treated as registered the removal is refused"
    );
    assert_eq!(
        names_of(&store.get("s1").expect("set")),
        before,
        "the previous array is kept when the guard refuses"
    );
    assert!(
        !store.install_with("s1", replacement, &|_| true),
        "install_with with no tool gone refuses the same replacement"
    );
}
