//! Tests for the advertised/deferred tool accounting of the Context panel
//! (spec `metatoolspec` FR-018, NFR-001, task T-017).
//!
//! The Context panel counts only the advertised definitions in its tool
//! partition and reports the deferred count and their estimated tokens beside
//! it; the figures come from the session's adopted set, the one source the
//! request is built from.

use std::sync::Arc;

use codemason_agent::session::history::estimate_tool_definition_bytes;
use codemason_agent::tool::lazy_load::{AdoptedSet, EpochReason, ToolAccounting, ToolCatalogue};
use codemason_app_core::app::App;
use codemason_app_core::context_items::bytes_to_tokens;
use codemason_app_core::context_panel::context_view;

mod support;

/// An app whose session holds an adopted set with the `git` bundle loaded.
fn app_with_adopted_set() -> (App, ToolAccounting) {
    let mut app = support::make_app();
    app.session.session_id = Some("lazy-accounting".to_string());
    let registry = Arc::clone(&app.session_processor.tool_registry);
    let catalogue = Arc::new(ToolCatalogue::build(&registry));
    let mut set = AdoptedSet::new(
        1,
        EpochReason::SessionStart,
        registry.definitions(),
        catalogue,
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
    let accounting = set.accounting();
    registry.adopted_sets().install("lazy-accounting", set);
    (app, accounting)
}

/// Pin the app's cwd to a scratch directory so the snapshot does not read the
/// checkout's own README/AGENTS.md.
fn pin_scratch_cwd(app: &mut App) {
    let scratch = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/test_tool_accounting")
        .join(std::process::id().to_string());
    std::fs::create_dir_all(&scratch).expect("scratch dir");
    app.cwd_path = scratch;
}

#[test]
fn test_context_panel_counts_only_the_advertised_definitions_and_reports_deferred() {
    let (mut app, accounting) = app_with_adopted_set();
    pin_scratch_cwd(&mut app);
    let registry = &app.session_processor.tool_registry;

    // The catalog partition counts the advertised definitions only.
    assert_eq!(
        app.tool_catalog_token_count(),
        bytes_to_tokens(accounting.advertised_bytes as usize),
        "the tool partition counts the adopted set's advertised definitions"
    );
    let eager = bytes_to_tokens(estimate_tool_definition_bytes(&registry.definitions()) as usize);
    assert!(
        app.tool_catalog_token_count() < eager,
        "the lazy tool partition is smaller than the eager one"
    );

    let snapshot = app.context_partition_snapshot();
    let set = app
        .session_processor
        .adopted_sets()
        .get("lazy-accounting")
        .expect("adopted set");
    let catalogue_total: usize = set
        .catalogue()
        .bundles()
        .iter()
        .map(|bundle| bundle.tools.len())
        .sum();
    assert_eq!(snapshot.tool_advertised_count, set.names().len());
    assert_eq!(snapshot.tool_advertised_count, accounting.advertised);
    assert_eq!(snapshot.tool_loaded_count, 19);
    assert_eq!(snapshot.tool_deferred_count, accounting.deferred);
    assert_eq!(
        snapshot.tool_deferred_count,
        catalogue_total - snapshot.tool_advertised_count,
        "deferred + advertised covers the catalogue"
    );
    assert_eq!(
        snapshot.tool_deferred_tokens,
        bytes_to_tokens(accounting.deferred_bytes as usize)
    );
    assert!(snapshot.tool_deferred_tokens > 0);
    assert_eq!(
        snapshot.tool_catalog_tokens,
        bytes_to_tokens(accounting.advertised_bytes as usize),
        "the deferred definitions are not part of the tool partition"
    );

    // The view carries the figures and its text rendering names them beside the
    // tool partitions.
    let view = context_view(&snapshot, 0, 0);
    assert_eq!(view.tool_deferred_count, snapshot.tool_deferred_count);
    assert_eq!(view.tool_deferred_tokens, snapshot.tool_deferred_tokens);
    assert_eq!(view.tool_loaded_count, 19);
    assert_eq!(view.tool_advertised_count, snapshot.tool_advertised_count);
    let text = view.text_lines().join("\n");
    assert!(
        text.contains(&format!("Deferred tools  {}", snapshot.tool_deferred_count)),
        "the deferred count is named beside the tool partitions: {text}"
    );
    assert!(text.contains("19 loaded"), "{text}");
    assert!(
        text.contains(&format!("{} advertised", snapshot.tool_advertised_count)),
        "{text}"
    );
}

#[test]
fn test_without_an_adopted_set_every_tool_is_advertised_and_nothing_is_deferred() {
    let mut app = support::make_app();
    app.session.session_id = Some("eager".to_string());
    pin_scratch_cwd(&mut app);
    let registry = &app.session_processor.tool_registry;

    let snapshot = app.context_partition_snapshot();
    assert_eq!(snapshot.tool_advertised_count, registry.list().len());
    assert_eq!(snapshot.tool_deferred_count, 0);
    assert_eq!(snapshot.tool_loaded_count, 0);
    assert_eq!(snapshot.tool_deferred_tokens, 0);
    assert_eq!(
        app.tool_catalog_token_count(),
        bytes_to_tokens(estimate_tool_definition_bytes(&registry.definitions()) as usize),
        "with lazy mode off the tool partition is the eager registry, as before"
    );
    let view = context_view(&snapshot, 0, 0);
    assert!(
        !view.text_lines().join("\n").contains("Deferred tools"),
        "no deferred line when nothing is deferred"
    );
    let items: Vec<&codemason_app_core::app::ContextItem> = snapshot
        .items
        .built_in_tools
        .iter()
        .chain(&snapshot.items.mcp_tools)
        .collect();
    assert!(
        items.iter().all(|item| item.sent == Some(true)),
        "with lazy mode off every listed tool is sent"
    );
}

#[test]
fn test_context_panel_lists_deferred_tools_marked_not_sent_and_counts_the_sent_ones() {
    let mut app = support::make_app();
    app.session.session_id = Some("lazy-listing".to_string());
    pin_scratch_cwd(&mut app);
    let registry = Arc::clone(&app.session_processor.tool_registry);
    let catalogue = Arc::new(ToolCatalogue::build(&registry));
    let set = AdoptedSet::new(
        1,
        EpochReason::SessionStart,
        registry.definitions(),
        catalogue,
        &[],
        &[],
    );
    registry.adopted_sets().install("lazy-listing", set);

    let snapshot = app.context_partition_snapshot();
    let items: Vec<&codemason_app_core::app::ContextItem> = snapshot
        .items
        .built_in_tools
        .iter()
        .chain(&snapshot.items.mcp_tools)
        .collect();
    let status = |name: &str| {
        items
            .iter()
            .find(|item| item.name == name)
            .map(|item| item.sent)
            .unwrap_or_else(|| panic!("{name} is listed in the Context panel"))
    };
    assert_eq!(status("Bash"), Some(true), "a base-set tool is sent");
    assert_eq!(
        status("git_status"),
        Some(false),
        "a deferred tool is listed and marked not sent"
    );

    let sent = items.iter().filter(|item| item.sent == Some(true)).count();
    assert_eq!(
        sent, snapshot.tool_advertised_count,
        "the sent items count what the next request advertises"
    );
    assert_eq!(
        sent + snapshot.tool_deferred_count,
        items.len(),
        "every advertisable tool is listed: advertised plus deferred"
    );
    assert!(
        items.iter().all(|item| item.group.is_some()),
        "every tool item carries its bundle group"
    );
    let rank = |item: &&codemason_app_core::app::ContextItem| {
        codemason_agent::tool::lazy_load::bundle_section_rank(item.group.as_deref().unwrap_or(""))
    };
    for pair in items.windows(2) {
        let (left, right) = (&pair[0], &pair[1]);
        assert!(
            rank(&left) <= rank(&right),
            "groups run in /tools list section order: {:?} then {:?}",
            left.group,
            right.group
        );
        if left.group == right.group {
            assert!(
                left.name <= right.name,
                "tools inside a group are sorted by name: {:?} then {:?}",
                left.name,
                right.name
            );
        }
    }

    let view = context_view(&snapshot, 0, 0);
    let row = view
        .rows
        .iter()
        .find(|row| {
            row.category == codemason_app_core::context_panel::ContextCategory::BuiltInTools
        })
        .expect("built-in tools row");
    assert_eq!(
        row.label(),
        format!("Built-in tools ({sent} sent of {})", items.len()),
        "the row label counts sent against total"
    );
    let text = view.text_lines().join("\n");
    assert!(text.contains("  Bash  "), "a listed tool is named: {text}");
    assert!(
        text.lines()
            .any(|line| line.starts_with("  Bash  ") && line.ends_with("  sent")),
        "a sent tool is marked sent: {text}"
    );
    assert!(
        text.lines()
            .any(|line| line.starts_with("  git_status  ") && line.ends_with("  deferred")),
        "a deferred tool is marked deferred: {text}"
    );
}
