//! Tests for the bundle-level deferred manifest (spec `metatoolspec` FR-009).
//!
//! The manifest names bundles and tool counts only - never an individual tool -
//! is computed once per cache epoch, is capped at 4,096 characters with a
//! `+ N more bundles` overflow line, and does not change when a bundle is
//! loaded into the adopted set.

use std::sync::Arc;

use codemason_agent::session::prompt_builders::{
    DEFERRED_MANIFEST_MAX_CHARS, build_deferred_manifest_section,
};
use codemason_agent::tool::create_default_registry;
use codemason_agent::tool::lazy_load::{AdoptedSet, AdoptedStatus, EpochReason, ToolCatalogue};

/// An adopted set over the default registry, no pins, no loads.
fn new_set(pinned: &[String]) -> AdoptedSet {
    let registry = create_default_registry();
    AdoptedSet::new(
        1,
        EpochReason::SessionStart,
        registry.definitions(),
        Arc::new(ToolCatalogue::build(&registry)),
        pinned,
        &[],
    )
}

#[test]
fn test_manifest_lists_bundles_and_counts_without_any_tool_name() {
    let set = new_set(&[]);
    let manifest = set.manifest();

    assert!(
        manifest.contains("## Deferred Tools"),
        "the manifest has a heading: {manifest}"
    );
    assert!(
        manifest.contains("| Bundle | Tools |"),
        "the manifest is a bundle/count table: {manifest}"
    );
    let git_count = set.catalogue().get("git").expect("git bundle").tools.len();
    assert!(
        manifest.contains(&format!("| `git` | {git_count} |")),
        "the git bundle is listed with its deferred count: {manifest}"
    );
    assert!(
        !manifest.contains("| `core` |"),
        "core is the base set, never deferred: {manifest}"
    );

    // No deferred tool's name appears in the manifest.
    for bundle in set.catalogue().bundles() {
        for tool in &bundle.tools {
            if set.status_of(tool) == Some(AdoptedStatus::Deferred) {
                assert!(
                    !manifest.contains(tool.as_str()),
                    "manifest names deferred tool `{tool}`"
                );
            }
        }
    }
    for name in [
        "git_status",
        "github_list_issues",
        "scheduled_add",
        "TaskList",
    ] {
        assert!(
            !manifest.contains(name),
            "manifest must name bundles only, found tool `{name}`"
        );
    }
}

#[test]
fn test_manifest_is_frozen_when_a_bundle_is_loaded() {
    let mut set = new_set(&[]);
    let before = set.manifest().to_string();
    let git = set
        .catalogue()
        .get("git")
        .expect("git bundle")
        .tools
        .clone();

    assert_eq!(set.append("git", git).len(), 19);
    assert_eq!(
        set.manifest(),
        before,
        "loading a bundle must not change the epoch's manifest (FR-009)"
    );
}

#[test]
fn test_manifest_is_empty_when_nothing_is_deferred() {
    // Pin every bundle: every advertisable tool is then in the base set, so
    // nothing is deferred and there is no manifest section to emit.
    let registry = create_default_registry();
    let catalogue = ToolCatalogue::build(&registry);
    let pinned: Vec<String> = catalogue
        .bundles()
        .iter()
        .map(|bundle| bundle.name.clone())
        .collect();
    let set = new_set(&pinned);
    assert!(
        set.manifest().is_empty(),
        "no deferred tool means no manifest: {}",
        set.manifest()
    );
    assert_eq!(build_deferred_manifest_section(&[]), "");
}

#[test]
fn test_manifest_overflow_lists_the_first_bundles_and_counts_the_rest() {
    let names: Vec<String> = (0..500).map(|i| format!("bundle_{i:03}")).collect();
    let bundles: Vec<(&str, usize)> = names.iter().map(|name| (name.as_str(), 1usize)).collect();

    let manifest = build_deferred_manifest_section(&bundles);

    assert!(
        manifest.len() <= DEFERRED_MANIFEST_MAX_CHARS,
        "the manifest is capped at {DEFERRED_MANIFEST_MAX_CHARS} characters, got {}",
        manifest.len()
    );
    assert!(
        manifest.contains("| `bundle_000` | 1 |"),
        "the first bundle is listed: {manifest}"
    );
    let overflow_line = manifest
        .lines()
        .find(|line| line.starts_with("+ ") && line.ends_with(" more bundles"))
        .unwrap_or_else(|| panic!("an overflow names how many bundles were left out: {manifest}"));
    let remaining: usize = overflow_line
        .trim_start_matches("+ ")
        .trim_end_matches(" more bundles")
        .parse()
        .expect("the overflow count is a number");
    let listed = manifest
        .lines()
        .filter(|line| line.starts_with("| `bundle_"))
        .count();
    assert_eq!(
        listed + remaining,
        bundles.len(),
        "listed plus overflow equals every bundle"
    );
    assert!(remaining > 0, "the overflow line is present: {manifest}");
    assert!(
        !manifest.contains("| `bundle_499` |"),
        "the bundles past the cap are not listed individually"
    );
}
