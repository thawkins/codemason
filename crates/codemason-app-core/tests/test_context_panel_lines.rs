//! Tests for the Context panel's frontend-neutral view model
//! (`codemason_app_core::context_panel`), which the GUI Context pane draws.

use codemason_app_core::app::{ContextItem, ContextItems, ContextPartitionSnapshot};
use codemason_app_core::context_panel::{
    ContextCategory, context_view, format_percent, format_tokens, whole_percent,
};

/// A snapshot with the given partitions and window.
fn snapshot(window: Option<usize>) -> ContextPartitionSnapshot {
    ContextPartitionSnapshot {
        system_prompt_tokens: 12_000,
        tool_catalog_tokens: 5_000,
        tool_metadata_tokens: 600,
        tool_advertised_count: 0,
        tool_deferred_count: 0,
        tool_loaded_count: 0,
        tool_deferred_tokens: 0,
        history_tokens: 2_400,
        history_message_count: 3,
        memory_message_count: 3,
        skills_tokens: 100,
        memory_tokens: 50,
        agents_md_tokens: 0,
        context_window_tokens: window,
        last_input_tokens: 0,
        items: ContextItems {
            mcp_tools: vec![ContextItem {
                name: "github: create_issue".to_string(),
                tokens: 1_000,
                sent: Some(true),
                group: None,
            }],
            ..ContextItems::default()
        },
    }
}

/// Every line of the view's text, joined.
fn text(snapshot: &ContextPartitionSnapshot, out: u64, inn: u64) -> String {
    context_view(snapshot, out, inn).text_lines().join("\n")
}

#[test]
fn test_format_tokens_compacts_like_the_tui() {
    assert_eq!(format_tokens(123), "123");
    assert_eq!(format_tokens(12_300), "12.3k");
    assert_eq!(format_tokens(1_200_000), "1.2M");
}

#[test]
fn test_format_percent_reads_unknown_without_a_window() {
    assert_eq!(format_percent(Some(6.14)), "6.1%");
    assert_eq!(format_percent(None), "unknown");
}

#[test]
fn test_view_rows_do_not_overlap_and_sum_to_the_total() {
    let snap = snapshot(Some(128_000));
    let view = context_view(&snap, 0, 0);
    let sum: u64 = view.rows.iter().map(|row| row.tokens).sum();
    assert_eq!(sum, snap.total_tokens());
    assert_eq!(view.used_tokens, snap.total_tokens());
    let tokens = |category| {
        view.rows
            .iter()
            .find(|row| row.category == category)
            .map(|row| row.tokens)
    };
    assert_eq!(tokens(ContextCategory::SystemPrompt), Some(12_000 - 150));
    assert_eq!(tokens(ContextCategory::McpTools), Some(1_000));
    assert_eq!(tokens(ContextCategory::BuiltInTools), Some(4_000));
    assert_eq!(view.rows.len(), ContextCategory::ALL.len());
}

#[test]
fn test_view_reports_usage_and_free_space_of_a_known_window() {
    let view = context_view(&snapshot(Some(100_000)), 0, 0);
    assert_eq!(view.window_tokens, Some(100_000));
    assert_eq!(view.free_tokens, Some(100_000 - 20_000));
    assert_eq!(view.usage_text(), "20% used  20.0k / 100.0k");
    let free = view.free_percent.unwrap_or_default();
    assert!((free - 80.0).abs() < 1e-9, "{free}");
}

#[test]
fn test_view_estimates_the_partitions_until_the_provider_reports() {
    let view = context_view(&snapshot(Some(100_000)), 0, 0);
    assert_eq!(view.used_tokens, 20_000, "no report yet, so the estimate");
    assert!(
        !view
            .rows
            .iter()
            .any(|row| row.category == ContextCategory::Unattributed),
        "nothing reported, so nothing is unattributed"
    );
}

#[test]
fn test_reported_count_wins_and_leaves_an_unattributed_row() {
    // The partitions estimate 20.0k; the provider counted 22.0k on the wire.
    // The header (and the tab and status bar that share its figure) must show
    // the reported 22%, and the 2.0k the estimate cannot attribute gets a row
    // of its own, so the rows still add up to the reported total.
    let mut reported = snapshot(Some(100_000));
    reported.last_input_tokens = 22_000;
    let view = context_view(&reported, 0, 0);
    assert_eq!(view.used_tokens, 22_000);
    assert_eq!(view.usage_text(), "22% used  22.0k / 100.0k");
    assert_eq!(view.free_tokens, Some(78_000));
    let sum: u64 = view.rows.iter().map(|row| row.tokens).sum();
    assert_eq!(sum, 22_000, "the rows add up to the reported total");
    let last = view.rows.last().expect("rows");
    assert_eq!(last.category, ContextCategory::Unattributed);
    assert_eq!(last.tokens, 2_000);
    assert!(
        view.text_lines()
            .iter()
            .any(|line| line.starts_with("Unattributed  2.0k")),
        "{:?}",
        view.text_lines()
    );
}

#[test]
fn test_usage_text_rounds_the_whole_percent() {
    // 30.7% reads 31%, not the 30% a truncating division gives: the dock tab
    // and the status bar go through the same rounding.
    let mut reported = snapshot(Some(100_000));
    reported.last_input_tokens = 30_700;
    assert_eq!(
        context_view(&reported, 0, 0).usage_text(),
        "31% used  30.7k / 100.0k"
    );
}

#[test]
fn test_whole_percent_rounds_half_away_from_zero() {
    // 28,500 of 100,000 is exactly 28.5%, which rounds to 29. In `f64` the
    // quotient evaluates to 28.499999999999996 and rounds down, so the integer
    // form is what makes the rule in the doc comment true at the boundary.
    assert_eq!(whole_percent(28_500, Some(100_000)), Some(29));
    assert_eq!(whole_percent(28_499, Some(100_000)), Some(28));
    assert_eq!(whole_percent(1, Some(2)), Some(50));
    assert_eq!(whole_percent(1, Some(3)), Some(33));
    assert_eq!(
        whole_percent(200_000, Some(100_000)),
        Some(100),
        "capped at the whole window"
    );
    assert_eq!(
        whole_percent(0, Some(100_000)),
        None,
        "nothing sent yet, so there is no figure to show"
    );
    assert_eq!(whole_percent(1_000, None), None, "no window");
}

#[test]
fn test_usage_text_states_zero_over_a_known_window() {
    // A known window is a capacity even when nothing has been spent from it:
    // the header says how much of it is used rather than calling the window
    // unknown, which would be a different claim.
    let empty = ContextPartitionSnapshot {
        context_window_tokens: Some(100_000),
        ..ContextPartitionSnapshot::default()
    };
    let view = context_view(&empty, 0, 0);
    assert_eq!(view.used_whole_percent(), Some(0));
    assert_eq!(view.usage_text(), "0% used  0 / 100.0k");

    // With no window advertised there is no capacity to state.
    let unknown = context_view(&ContextPartitionSnapshot::default(), 0, 0);
    assert_eq!(unknown.used_whole_percent(), None);
    assert_eq!(unknown.usage_text(), "0 used  window unknown");
}

#[test]
fn test_shortfall_is_apportioned_so_the_bar_matches_the_header() {
    // The partitions estimate 20.0k; the provider counted 18.0k on the wire.
    // The rows are scaled to the reported total, so the bar cannot plot 20%
    // under a header that reads 18%, and no row keeps a share the window does
    // not have.
    let mut reported = snapshot(Some(100_000));
    reported.last_input_tokens = 18_000;
    let view = context_view(&reported, 0, 0);
    assert_eq!(view.usage_text(), "18% used  18.0k / 100.0k");
    assert_eq!(view.free_tokens, Some(82_000));
    let sum: u64 = view.rows.iter().map(|row| row.tokens).sum();
    assert_eq!(sum, 18_000, "the rows add up to the reported total");
    assert!(
        !view
            .rows
            .iter()
            .any(|row| row.category == ContextCategory::Unattributed),
        "a shortfall is a reduction, not an unattributed remainder"
    );
    let tokens = |category| {
        view.rows
            .iter()
            .find(|row| row.category == category)
            .map(|row| row.tokens)
    };
    assert_eq!(
        tokens(ContextCategory::SystemPrompt),
        Some(10_665),
        "scaled to the reported total, not the 11.85k estimate"
    );
    assert_eq!(tokens(ContextCategory::History), Some(2_160));
    // Each row's printed percentage is its scaled share of the window, so the
    // segment widths and the percentages beside them agree.
    for row in &view.rows {
        let percent = row.percent.expect("window advertised");
        let expected = row.tokens as f64 / 1_000.0;
        assert!(
            (percent - expected).abs() < 1e-9,
            "{:?}: {percent} against {expected}",
            row.category
        );
    }
}

#[test]
fn test_text_lists_every_partition_with_percentages() {
    let all = text(&snapshot(Some(128_000)), 0, 0);
    for expected in [
        "Context window",
        "128.0k",
        "Sent to model",
        "System prompt",
        "Skills",
        "Memory",
        "Instruction files",
        "Built-in tools",
        "MCP tools",
        "  github: create_issue  1.0k",
        "Tool metadata",
        "History",
        "3 messages",
        "Free space",
        "0.0 KB up  0.0 KB down",
    ] {
        assert!(all.contains(expected), "missing {expected:?} in:\n{all}");
    }
    assert!(all.contains('%'), "percentages with a known window:\n{all}");
    assert!(!all.contains("unknown"), "no unknown ratios:\n{all}");
}

#[test]
fn test_text_reads_unknown_without_a_window() {
    let all = text(&snapshot(None), 2048, 1024);
    assert!(all.contains("window unknown"), "{all}");
    assert!(
        all.lines()
            .any(|l| l.starts_with("Free space") && l.trim_end().ends_with("unknown")),
        "{all}"
    );
    assert!(
        all.lines()
            .any(|l| l.starts_with("System prompt") && l.chars().any(|c| c.is_ascii_digit())),
        "absolute counts remain: {all}"
    );
    assert!(all.contains("2.0 KB up  1.0 KB down"), "{all}");
}

/// The two tool rows carry how many of their tools the next request sends
/// against how many the list holds; every other row keeps its bare label.
#[test]
fn test_tool_rows_carry_the_tool_count() {
    let mut snap = snapshot(Some(128_000));
    snap.items.built_in_tools = vec![
        ContextItem {
            name: "Bash".to_string(),
            tokens: 10,
            sent: Some(true),
            group: Some("core".to_string()),
        },
        ContextItem {
            name: "git_add".to_string(),
            tokens: 15,
            sent: Some(false),
            group: Some("git".to_string()),
        },
        ContextItem {
            name: "git_status".to_string(),
            tokens: 20,
            sent: Some(false),
            group: Some("git".to_string()),
        },
        ContextItem {
            name: "read".to_string(),
            tokens: 10,
            sent: Some(true),
            group: Some("file".to_string()),
        },
    ];
    let view = context_view(&snap, 0, 0);
    let label = |category| {
        view.rows
            .iter()
            .find(|row| row.category == category)
            .map(codemason_app_core::context_panel::ContextRow::label)
            .expect("row present")
    };
    assert_eq!(
        label(ContextCategory::BuiltInTools),
        "Built-in tools (2 sent of 4)"
    );
    assert_eq!(label(ContextCategory::McpTools), "MCP tools (1 sent of 1)");
    assert_eq!(
        label(ContextCategory::History),
        "History",
        "rows without a tool catalog keep the bare label"
    );
    let text = view.text_lines().join("\n");
    assert!(text.contains("Built-in tools (2 sent of 4)"), "{text}");
    assert!(text.contains("MCP tools (1 sent of 1)"), "{text}");
    assert!(
        text.contains("  read  10  sent"),
        "a sent tool is marked sent: {text}"
    );
    assert!(
        text.contains("  git_status  20  deferred"),
        "a deferred tool is marked deferred: {text}"
    );
    assert!(
        text.lines().any(|line| line == "  core - 1 tool"),
        "a tool group is headed with its bundle and count: {text}"
    );
    assert!(
        text.lines().any(|line| line == "  git - 2 tools"),
        "a multi-tool group is headed with its count: {text}"
    );
}

/// A deferred MCP tool is listed but its tokens stay out of the MCP row and are
/// not subtracted from the Built-in row: the two tool rows still sum to the
/// advertised tool catalog (FR-018).
#[test]
fn test_deferred_mcp_tool_tokens_do_not_leak_into_the_tool_row_totals() {
    let mut snap = snapshot(Some(128_000));
    snap.items.built_in_tools = vec![
        ContextItem {
            name: "read".to_string(),
            tokens: 400,
            sent: Some(true),
            group: Some("core".to_string()),
        },
        ContextItem {
            name: "git_status".to_string(),
            tokens: 7_000,
            sent: Some(false),
            group: Some("git".to_string()),
        },
    ];
    snap.items.mcp_tools = vec![
        ContextItem {
            name: "github: create_issue".to_string(),
            tokens: 1_000,
            sent: Some(true),
            group: Some("mcp:github".to_string()),
        },
        ContextItem {
            name: "github: list_prs".to_string(),
            tokens: 5_000,
            sent: Some(false),
            group: Some("mcp:github".to_string()),
        },
    ];
    // The catalog holds the advertised definitions only: 4_000 built-in (not
    // itemised fully here) + 1_000 MCP.
    snap.tool_catalog_tokens = 5_000;
    let view = context_view(&snap, 0, 0);
    let tokens = |category| {
        view.rows
            .iter()
            .find(|row| row.category == category)
            .map(|row| row.tokens)
            .expect("row present")
    };
    assert_eq!(
        tokens(ContextCategory::McpTools),
        1_000,
        "only the sent MCP tool counts toward the MCP row"
    );
    assert_eq!(
        tokens(ContextCategory::BuiltInTools),
        4_000,
        "the deferred MCP estimate is not subtracted from the Built-in row"
    );
    assert_eq!(
        tokens(ContextCategory::BuiltInTools) + tokens(ContextCategory::McpTools),
        snap.tool_catalog_tokens,
        "the tool rows still add up to the advertised catalog"
    );
    // The deferred items themselves are still listed.
    let mcp = view
        .rows
        .iter()
        .find(|row| row.category == ContextCategory::McpTools)
        .expect("mcp row");
    assert_eq!(mcp.items.len(), 2);
    assert_eq!(mcp.items[1].sent, Some(false));
}
