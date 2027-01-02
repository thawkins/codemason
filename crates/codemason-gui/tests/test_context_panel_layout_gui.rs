//! Tests for the Context pane's layout: where its rows start, what its child
//! rows sit under, and which of its figures stay in view while it scrolls.
//!
//! The pane is a breakdown of the usage shown at its top, so its rows are a
//! legend: every headline starts at one left edge, a child's is a step in from
//! the row that owns it, and a group heading sits over the items it names.
//! Geometry is read from the frame's painted text, because the pane's rows
//! report one accessible node each - the row, not its headline.

mod support;

use codemason_app_core::app::{ContextItem, ContextItems, ContextPartitionSnapshot};
use codemason_app_core::theme_tokens::{ThemeCatalog, ThemeSelection};
use codemason_gui::palette::Palette;
use codemason_gui::panels::context::context_ui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// Every shape the last frame painted, flattened out of its clip groups.
fn painted_shapes(output: &egui::FullOutput) -> Vec<egui::Shape> {
    let mut shapes = Vec::new();
    for clipped in &output.shapes {
        match &clipped.shape {
            egui::Shape::Vec(inner) => shapes.extend(inner.iter().cloned()),
            shape => shapes.push(shape.clone()),
        }
    }
    shapes
}

/// The left edge and top of the first painted text whose galley reads `text`.
fn painted_at(output: &egui::FullOutput, text: &str) -> Option<egui::Pos2> {
    painted_shapes(output)
        .into_iter()
        .find_map(|shape| match shape {
            egui::Shape::Text(shape) if shape.galley.text() == text => Some(shape.pos),
            _ => None,
        })
}

/// A snapshot whose built-in tools are one sent item and one deferred one.
fn tool_snapshot() -> ContextPartitionSnapshot {
    ContextPartitionSnapshot {
        tool_catalog_tokens: 30,
        tool_advertised_count: 1,
        tool_deferred_count: 1,
        items: ContextItems {
            built_in_tools: vec![
                ContextItem {
                    name: "read".to_string(),
                    tokens: 10,
                    sent: Some(true),
                    group: Some("file".to_string()),
                },
                ContextItem {
                    name: "git_status".to_string(),
                    tokens: 20,
                    sent: Some(false),
                    group: Some("git".to_string()),
                },
            ],
            ..ContextItems::default()
        },
        ..ContextPartitionSnapshot::default()
    }
}

/// A harness drawing the pane, with the built-in tools partition open.
fn open_tools_harness(height: f32) -> Harness<'static, ()> {
    let mut app = support::make_app();
    app.session.context_snapshot_cache = Some(tool_snapshot());
    app.session.selected_model_ctx_window = Some(200_000);
    let palette =
        Palette::from_tokens(&ThemeCatalog::builtin().resolve(&ThemeSelection::System, true));
    let mut harness = Harness::builder()
        .with_size(egui::vec2(600.0, height))
        .build_ui(move |ui| context_ui(ui, &mut app, &palette));
    harness.run();
    harness
        .get_by_label_contains("Built-in tools (1 sent of 2)")
        .click();
    harness.run();
    harness
}

#[test]
fn test_context_panel_rows_share_one_left_edge() {
    // A row with a colour swatch and a row without one started 16 points
    // apart, so the legend's left edge was ragged down the whole pane.
    let harness = open_tools_harness(1200.0);
    let output = harness.output();
    let edges: Vec<(&str, f32)> = ["Sent to model", "System prompt", "Free space", "Skills"]
        .into_iter()
        .filter_map(|text| painted_at(&output, text).map(|pos| (text, pos.x)))
        .collect();
    assert_eq!(edges.len(), 4, "every row is painted; found {edges:?}");
    for (text, x) in &edges {
        assert!(
            (x - edges[0].1).abs() < 0.5,
            "`{text}` starts at {x}, `{}` at {}",
            edges[0].0,
            edges[0].1
        );
    }
}

#[test]
fn test_context_panel_child_rows_indent_past_their_parent() {
    // The items under an open partition started at the same x as the
    // partition's own headline, so nothing showed they were its children.
    let harness = open_tools_harness(1200.0);
    let output = harness.output();
    let parent = painted_at(&output, "Built-in tools (1 sent of 2)").expect("the partition row");
    let child = painted_at(&output, "read").expect("the item row");
    assert!(
        child.x - parent.x >= 16.0,
        "the item starts at {} against the partition's {}",
        child.x,
        parent.x
    );
}

#[test]
fn test_context_panel_group_heading_sits_over_its_items() {
    // The heading was indented less than the items it names, so it outdented
    // past the row that opened them.
    let harness = open_tools_harness(1200.0);
    let output = harness.output();
    let heading = painted_at(&output, "file - 1 tool").expect("the group heading");
    let item = painted_at(&output, "read").expect("the item row");
    assert!(
        (heading.x - item.x).abs() < 0.5,
        "the heading starts at {} and its item at {}",
        heading.x,
        item.x
    );
}

#[test]
fn test_context_panel_free_space_states_unknown_once() {
    // Without a window there is no free space to compute and no share to
    // state. The row used to say `unknown` in both of its value columns, and
    // the word does not fit one of them.
    // The window is unknown only when neither the session's model nor the
    // agent's advertises one - `active_context_window_tokens` reads both.
    let mut app = support::make_app();
    app.session.context_snapshot_cache = Some(tool_snapshot());
    app.session.selected_model = None;
    app.session.selected_model_ctx_window = None;
    app.session.agent_info.model = None;
    let palette =
        Palette::from_tokens(&ThemeCatalog::builtin().resolve(&ThemeSelection::System, true));
    let mut harness = Harness::builder()
        .with_size(egui::vec2(600.0, 1200.0))
        .build_ui(move |ui| context_ui(ui, &mut app, &palette));
    harness.run();
    // The row names what it cannot show, once, in the line's own text.
    harness.get_by_label("Free space (no window)");
    assert!(
        harness.query_by_label("Free space  unknown").is_none(),
        "the word no longer stands in a value column of its own"
    );
    // A row with no share to state leaves the column empty rather than saying
    // `unknown` again.
    harness.get_by_label("System prompt  0");
}

#[test]
fn test_context_panel_deferred_tools_row_carries_its_counts() {
    // The row packed `1 tool  30` into one 52-point column, which overflowed
    // left into the headline; the loaded count was a second such column.
    let harness = open_tools_harness(1200.0);
    // Both counts name the row; the value column is the tokens, as it is on
    // every other row.
    harness.get_by_label_contains("Deferred tools (1, 0 loaded)  0");
}

#[test]
fn test_context_panel_partition_opens_from_the_keyboard() {
    // The disclosure was a pointer-only target: a keyboard reader could focus
    // a partition and nothing happened. `Enter` and `Space` open it as a click
    // does, and the row shows the focus ring while it holds the keyboard.
    let mut app = support::make_app();
    app.session.context_snapshot_cache = Some(tool_snapshot());
    app.session.selected_model_ctx_window = Some(200_000);
    let palette =
        Palette::from_tokens(&ThemeCatalog::builtin().resolve(&ThemeSelection::System, true));
    let mut harness = Harness::builder()
        .with_size(egui::vec2(600.0, 1200.0))
        .build_ui(move |ui| context_ui(ui, &mut app, &palette));
    harness.run();
    let partition = "Built-in tools (1 sent of 2)";
    assert!(
        harness.query_by_label_contains("file - 1 tool").is_none(),
        "precondition: the partition starts closed"
    );

    harness.get_by_label_contains(partition).focus();
    harness.run();
    assert!(
        harness.get_by_label_contains(partition).is_focused(),
        "the keyboard reaches the partition"
    );
    let row = harness.get_by_label_contains(partition).rect();
    let secondary = codemason_gui::palette::rgb(palette.m3.secondary);
    let ring = painted_shapes(&harness.output()).iter().any(|shape| {
        matches!(
            shape,
            egui::Shape::Rect(rect)
                if rect.stroke.color == secondary
                    && rect.stroke.width > 0.0
                    && (rect.rect.center() - row.center()).length() < 1.0
                    && (rect.rect.width() - row.width()).abs() > 1.0
        )
    });
    assert!(ring, "the focused partition draws the focus ring");

    harness.key_press(egui::Key::Enter);
    harness.run();
    harness.get_by_label_contains("file - 1 tool");

    harness.key_press(egui::Key::Space);
    harness.run();
    assert!(
        harness.query_by_label_contains("file - 1 tool").is_none(),
        "Space closes an opened partition again, as a click does"
    );
}

#[test]
fn test_context_panel_usage_figures_stay_in_view_while_the_list_scrolls() {
    // The header is what the rows break down, so it must not scroll away with
    // them: a scrolled list still shows how much of the window is used.
    let mut app = support::make_app();
    app.session.context_snapshot_cache = Some(tool_snapshot());
    app.session.selected_model_ctx_window = Some(200_000);
    app.context_scroll_offset = 40;
    let palette =
        Palette::from_tokens(&ThemeCatalog::builtin().resolve(&ThemeSelection::System, true));
    let mut harness = Harness::builder()
        .with_size(egui::vec2(600.0, 240.0))
        .build_ui(move |ui| context_ui(ui, &mut app, &palette));
    harness.run();
    let output = harness.output();
    let header = painted_at(&output, "Context window").expect("the header caption is still drawn");
    assert!(
        header.y < 120.0,
        "the header stays at the top of the pane; it is at y {}",
        header.y
    );
}
