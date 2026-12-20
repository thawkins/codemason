//! Tests for the lazy-load prefix guard and epoch resets (spec `metatoolspec`
//! FR-016, FR-021).
//!
//! FR-021: a change that would remove, reorder or re-encode an entry already
//! advertised this epoch is refused, the previous array kept, and the refusal
//! names the entry and the change. FR-016: an epoch reset rebuilds the
//! catalogue, the base set and an empty loaded list, bumps the epoch, and is
//! the only operation permitted to replace the array outright.

use std::sync::Arc;

use codemason_agent::event::EventBus;
use codemason_agent::llm::ToolDefinition;
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::ProviderRegistry;
use codemason_agent::session::SessionManager;
use codemason_agent::storage::Storage;
use codemason_agent::tool::create_default_registry;
use codemason_agent::tool::lazy_load::{
    AdoptedSet, AdoptedSetStore, AdoptedStatus, EpochReason, PrefixChange, PrefixViolation,
    ToolCatalogue, prefix_violation,
};
use codemason_config::{Config as CodemasonConfig, LazyLoadMode};
use serde_json::json;

#[path = "support/processor_fixture.rs"]
mod processor_fixture;

/// A definition with the given name and description.
fn definition(name: &str, description: &str) -> ToolDefinition {
    ToolDefinition {
        name: name.to_string(),
        description: description.to_string(),
        parameters: json!({"type": "object", "properties": {}}),
    }
}

/// An adopted set at `epoch` over the default registry, with no pins.
fn set_with_epoch(epoch: u64) -> AdoptedSet {
    let registry = create_default_registry();
    AdoptedSet::new(
        epoch,
        EpochReason::SessionStart,
        registry.definitions(),
        Arc::new(ToolCatalogue::build(&registry)),
        &[],
        &[],
    )
}

/// Appends the git bundle to `set`, returning the newly added names.
fn load_git(set: &mut AdoptedSet) -> Vec<String> {
    let git = set
        .catalogue()
        .get("git")
        .expect("the git bundle exists")
        .tools
        .clone();
    set.append("git", git)
}

/// Puts the process-wide lazy mode where a test wants it, and restores `off`
/// when dropped. The mode is a process global, so the tests that use this run
/// under `#[serial_test::serial]`.
struct LazyMode;

impl LazyMode {
    fn on() -> Self {
        codemason_config::tools_lazy_load::set_mode(LazyLoadMode::On);
        Self
    }

    fn off() -> Self {
        codemason_config::tools_lazy_load::set_mode(LazyLoadMode::Off);
        Self
    }
}

impl Drop for LazyMode {
    fn drop(&mut self) {
        codemason_config::tools_lazy_load::set_mode(LazyLoadMode::Off);
    }
}

/// A `SessionProcessor` over the default registry with `config` pinned.
fn processor_with_config(
    config: CodemasonConfig,
) -> codemason_agent::session::processor::SessionProcessor {
    let event_bus = Arc::new(EventBus::new(16));
    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    let session_manager = Arc::new(SessionManager::new(storage, event_bus.clone()));
    processor_fixture::processor(
        session_manager,
        Arc::new(ProviderRegistry::new()),
        Arc::new(create_default_registry()),
        Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![]))),
        event_bus,
        Some(config),
    )
}

// ---------------------------------------------------------------------------
// FR-021: the prefix guard (pure check)
// ---------------------------------------------------------------------------

#[test]
fn test_prefix_violation_accepts_an_unchanged_prefix_with_appends() {
    let base = vec![definition("a", "first"), definition("b", "second")];
    let mut next = base.clone();
    next.push(definition("c", "third"));

    assert_eq!(
        prefix_violation(&base, &next),
        None,
        "identical leading entries with an appended tail are a valid extension"
    );
    assert_eq!(
        prefix_violation(&base, &base),
        None,
        "an unchanged array is its own prefix"
    );
}

#[test]
fn test_prefix_violation_names_a_removed_entry() {
    let previous = vec![definition("a", "first"), definition("b", "second")];
    let next = vec![definition("a", "first")];

    assert_eq!(
        prefix_violation(&previous, &next),
        Some(PrefixViolation {
            entry: "b".to_string(),
            change: PrefixChange::Removed,
        }),
        "a shorter array removes the entry at the cut"
    );
}

#[test]
fn test_prefix_violation_names_a_reordered_entry() {
    let previous = vec![definition("a", "first"), definition("b", "second")];
    let next = vec![definition("b", "second"), definition("a", "first")];

    assert_eq!(
        prefix_violation(&previous, &next),
        Some(PrefixViolation {
            entry: "a".to_string(),
            change: PrefixChange::Reordered,
        }),
        "the first entry whose position changed is the reordered one"
    );

    let dropped = vec![definition("b", "second"), definition("c", "third")];
    assert_eq!(
        prefix_violation(&previous, &dropped),
        Some(PrefixViolation {
            entry: "a".to_string(),
            change: PrefixChange::Removed,
        }),
        "an entry replaced at the same index is reported as removed"
    );
}

#[test]
fn test_prefix_violation_names_a_re_encoded_entry() {
    let previous = vec![definition("a", "first"), definition("b", "second")];
    let next = vec![definition("a", "changed text"), definition("b", "second")];

    assert_eq!(
        prefix_violation(&previous, &next),
        Some(PrefixViolation {
            entry: "a".to_string(),
            change: PrefixChange::Reencoded,
        }),
        "a changed description at the same position is a re-encoding"
    );

    let mut wider = previous.clone();
    wider[1].parameters = json!({"type": "object", "properties": {"x": {"type": "string"}}});
    assert_eq!(
        prefix_violation(&previous, &wider),
        Some(PrefixViolation {
            entry: "b".to_string(),
            change: PrefixChange::Reencoded,
        }),
        "a changed parameter schema at the same position is a re-encoding"
    );
}

#[test]
fn test_prefix_change_labels() {
    assert_eq!(PrefixChange::Removed.label(), "removed");
    assert_eq!(PrefixChange::Reordered.label(), "reordered");
    assert_eq!(PrefixChange::Reencoded.label(), "re-encoded");
}

// ---------------------------------------------------------------------------
// FR-021: the guard at the store (refuse, keep the previous array)
// ---------------------------------------------------------------------------

#[test]
fn test_install_refuses_a_same_epoch_replacement_that_drops_an_adopted_tool() {
    let store = AdoptedSetStore::new();
    let mut adopted = set_with_epoch(1);
    assert_eq!(load_git(&mut adopted).len(), 19);
    let names_with_git = adopted
        .names()
        .iter()
        .map(|s| (*s).to_string())
        .collect::<Vec<_>>();
    assert!(store.install("s1", adopted), "the first install succeeds");

    // A replacement for the *same* epoch that goes back to the base set only
    // would remove the git bundle's entries the request already carried.
    let replacement = set_with_epoch(1);
    assert!(
        !store.install("s1", replacement),
        "a same-epoch replacement that drops adopted entries must be refused"
    );

    let kept = store.get("s1").expect("the session still has its set");
    assert_eq!(
        kept.names()
            .iter()
            .map(|s| (*s).to_string())
            .collect::<Vec<_>>(),
        names_with_git,
        "the previous tool array is kept"
    );
    assert_eq!(kept.loaded().len(), 1);
    assert_eq!(kept.status_of("git_status"), Some(AdoptedStatus::Loaded));
}

#[test]
fn test_install_accepts_a_superset_in_the_same_epoch() {
    let store = AdoptedSetStore::new();
    assert!(store.install("s1", set_with_epoch(1)));

    let mut extended = set_with_epoch(1);
    load_git(&mut extended);
    assert!(
        store.install("s1", extended),
        "a same-epoch replacement that only appends is allowed"
    );
}

#[test]
fn test_install_accepts_a_new_epoch_once_a_reset_has_happened() {
    let store = AdoptedSetStore::new();
    let mut adopted = set_with_epoch(1);
    load_git(&mut adopted);
    assert!(store.install("s1", adopted));

    // `reset` is the permitted bypass: it starts epoch 2 with no loaded tools.
    let reset = store.reset(
        "s1",
        EpochReason::Refresh,
        create_default_registry().definitions(),
        Arc::new(ToolCatalogue::build(&create_default_registry())),
        &[],
        &[],
    );
    assert_eq!(reset.epoch(), 2);
    assert_eq!(reset.reason(), EpochReason::Refresh);
    assert_eq!(store.get("s1").expect("set").epoch(), 2);
    assert!(
        store.get("s1").expect("set").loaded().is_empty(),
        "a reset starts with an empty loaded list"
    );

    // A replacement in the new epoch, even one that drops entries, is checked
    // against the *new* epoch's array (which has no git entries), so it is a
    // valid same-epoch extension of the reset base.
    assert!(
        store.install("s1", set_with_epoch(2)),
        "after the reset the base set is the same array, so a same-epoch install is allowed"
    );
}

#[test]
fn test_reset_bumps_the_epoch_each_time() {
    let store = AdoptedSetStore::new();
    let defs = create_default_registry().definitions();
    let catalogue = Arc::new(ToolCatalogue::build(&create_default_registry()));

    let first = store.reset(
        "s1",
        EpochReason::SessionStart,
        Arc::clone(&defs),
        Arc::clone(&catalogue),
        &[],
        &[],
    );
    assert_eq!(
        (first.epoch(), first.reason()),
        (1, EpochReason::SessionStart)
    );

    let second = store.reset(
        "s1",
        EpochReason::ModeChanged,
        Arc::clone(&defs),
        Arc::clone(&catalogue),
        &[],
        &[],
    );
    assert_eq!(
        (second.epoch(), second.reason()),
        (2, EpochReason::ModeChanged)
    );

    let third = store.reset("s1", EpochReason::Compaction, defs, catalogue, &[], &[]);
    assert_eq!(
        (third.epoch(), third.reason()),
        (3, EpochReason::Compaction)
    );
}

// ---------------------------------------------------------------------------
// FR-016: SessionProcessor::reset_epoch
// ---------------------------------------------------------------------------

#[test]
#[serial_test::serial]
fn test_reset_epoch_builds_a_session_start_set_when_lazy_mode_is_on() {
    let _mode = LazyMode::on();
    let processor = processor_with_config(CodemasonConfig::default());

    processor.reset_epoch("s1", EpochReason::SessionStart);

    let set = processor
        .adopted_sets()
        .get("s1")
        .expect("the epoch is installed");
    assert_eq!(set.epoch(), 1);
    assert_eq!(set.reason(), EpochReason::SessionStart);
    assert!(set.loaded().is_empty(), "a new epoch starts with no loads");
    assert!(
        set.contains("Bash"),
        "the core tools are in the base set: {:?}",
        set.base()
    );
    assert!(
        set.contains("tool_search"),
        "the meta-tools are in the base set: {:?}",
        set.base()
    );
    assert_eq!(
        set.status_of("git_status"),
        Some(AdoptedStatus::Deferred),
        "a non-core, non-pinned tool starts deferred"
    );
}

#[test]
#[serial_test::serial]
fn test_reset_epoch_bumps_the_epoch_and_clears_loaded_tools() {
    let _mode = LazyMode::on();
    let processor = processor_with_config(CodemasonConfig::default());

    processor.reset_epoch("s1", EpochReason::SessionStart);
    let git = processor
        .adopted_sets()
        .get("s1")
        .expect("set")
        .catalogue()
        .get("git")
        .expect("git bundle")
        .tools
        .clone();
    let added = processor
        .adopted_sets()
        .append("s1", "git", git)
        .expect("the session has a set");
    assert_eq!(added.len(), 19, "the git load appended its tools");
    assert_eq!(
        processor
            .adopted_sets()
            .get("s1")
            .expect("set")
            .status_of("git_status"),
        Some(AdoptedStatus::Loaded)
    );

    processor.reset_epoch("s1", EpochReason::Refresh);

    let set = processor.adopted_sets().get("s1").expect("set");
    assert_eq!(set.epoch(), 2, "a reset bumps the epoch");
    assert_eq!(set.reason(), EpochReason::Refresh);
    assert!(set.loaded().is_empty(), "the reset clears what was loaded");
    assert_eq!(
        set.status_of("git_status"),
        Some(AdoptedStatus::Deferred),
        "a tool loaded in the old epoch is deferred again after the reset"
    );
}

#[test]
#[serial_test::serial]
fn test_reset_epoch_drops_the_set_when_lazy_mode_is_off() {
    let _mode = LazyMode::off();
    let processor = processor_with_config(CodemasonConfig::default());
    processor.adopted_sets().install("s1", set_with_epoch(1));
    assert!(processor.adopted_sets().get("s1").is_some());

    processor.reset_epoch("s1", EpochReason::ModeChanged);

    assert!(
        processor.adopted_sets().get("s1").is_none(),
        "with lazy mode off no adopted set is kept (FR-012)"
    );
}

#[test]
#[serial_test::serial]
fn test_reset_epoch_pins_the_configured_always_load_bundles() {
    let _mode = LazyMode::on();
    let config: CodemasonConfig =
        serde_json::from_str(r#"{"tools":{"lazy_load":{"mode":"on","always_load":["git"]}}}"#)
            .expect("valid config JSON");
    let processor = processor_with_config(config);

    processor.reset_epoch("s1", EpochReason::SessionStart);

    let set = processor.adopted_sets().get("s1").expect("set");
    assert_eq!(
        set.status_of("git_status"),
        Some(AdoptedStatus::Pinned),
        "a bundle named in tools.lazy_load.always_load is advertised from the first request: {:?}",
        set.base()
    );
    assert!(
        set.loaded().is_empty(),
        "a pin is part of the base set, not a load"
    );
}

#[test]
#[serial_test::serial]
fn test_reset_epoch_ignores_an_unknown_always_load_bundle() {
    let _mode = LazyMode::on();
    let config: CodemasonConfig = serde_json::from_str(
        r#"{"tools":{"lazy_load":{"mode":"on","always_load":["git","no_such_bundle"]}}}"#,
    )
    .expect("valid config JSON");
    let processor = processor_with_config(config);

    // An unknown bundle name is ignored: it must not fail the session (FR-011).
    processor.reset_epoch("s1", EpochReason::SessionStart);

    let set = processor.adopted_sets().get("s1").expect("set");
    assert_eq!(
        set.status_of("git_status"),
        Some(AdoptedStatus::Pinned),
        "the known bundle is still pinned beside the unknown one"
    );
    let base = set.base();
    assert!(
        base.windows(2).all(|w| w[0] <= w[1]),
        "the pinned bundle keeps registry-name order in the base set: {base:?}"
    );
    assert!(set.loaded().is_empty(), "an invalid pin adds no load block");
}

#[test]
#[serial_test::serial]
fn test_reset_epoch_sends_the_codeindex_bundle_when_the_code_index_is_enabled() {
    let _mode = LazyMode::on();
    // `code_index.enabled` defaults to true.
    let processor = processor_with_config(CodemasonConfig::default());

    processor.reset_epoch("s1", EpochReason::SessionStart);

    let set = processor.adopted_sets().get("s1").expect("set");
    assert_eq!(
        set.status_of("codeindex_search"),
        Some(AdoptedStatus::Sent),
        "with the code index enabled its tools join the base set: {:?}",
        set.base()
    );
    assert!(
        set.base().contains(&"codeindex_symbols".to_string()),
        "every codeindex tool is sent, not just the first: {:?}",
        set.base()
    );
}

#[test]
#[serial_test::serial]
fn test_reset_epoch_defers_the_codeindex_bundle_when_the_code_index_is_disabled() {
    let _mode = LazyMode::on();
    let config: CodemasonConfig =
        serde_json::from_str(r#"{"code_index":{"enabled":false}}"#).expect("valid config JSON");
    let processor = processor_with_config(config);

    processor.reset_epoch("s1", EpochReason::SessionStart);

    let set = processor.adopted_sets().get("s1").expect("set");
    assert_eq!(
        set.status_of("codeindex_search"),
        Some(AdoptedStatus::Deferred),
        "with the code index disabled its tools stay deferred: {:?}",
        set.base()
    );
    assert!(
        !set.base().contains(&"codeindex_search".to_string()),
        "no codeindex tool is sent while the index is disabled"
    );
}
