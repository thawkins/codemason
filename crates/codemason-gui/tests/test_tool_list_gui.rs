//! GUI colouring of the `/tools list` statuses (spec `metatoolspec` FR-017).
//!
//! The report's block carries the grouped table with each row's status; the
//! GUI maps a status through its `theme_color` and the palette - `not sent` in
//! the error colour, `deferred` in the warning colour (distinct from the error
//! colour), `pinned`/`loaded` muted and `sent` in the default text colour -
//! and names the status word as well as the colour (NFR-006).

use std::collections::HashMap;

use codemason_agent::message::{Message, MessagePart, Role};
use codemason_app_core::message_blocks::{TranscriptBlock, message_to_blocks};
use codemason_app_core::styled::ThemeColor;
use codemason_app_core::theme_tokens::{ThemeCatalog, ThemeSelection};
use codemason_app_core::tool_list_view::ToolStatus;
use codemason_gui::palette::Palette;

const REPORT: &str = "From: /tools\n\nTools (5 total):\n\n\
    | Tool | Model | Source | Description |\n\
    | --- | --- | --- | --- |\n\
    | read | sent | internal | Read a file |\n\
    | git_status | pinned | internal | Git status |\n\
    | webfetch | loaded | internal | Fetch a URL |\n\
    | scheduled_add | deferred | internal | Schedule a run |\n\
    | gitlab_list_issues | not sent | internal | List issues |\n";

#[test]
fn test_gui_draws_tool_list_statuses_in_their_status_colours() {
    let palette =
        Palette::from_tokens(&ThemeCatalog::builtin().resolve(&ThemeSelection::System, true));
    let message = Message::new(
        "s",
        Role::Assistant,
        vec![MessagePart::Text {
            text: REPORT.to_string(),
        }],
    );
    let blocks = message_to_blocks(
        &message,
        &HashMap::<String, (String, u32, u32)>::new(),
        "/proj",
    );
    let [TranscriptBlock::ToolList(view)] = blocks.as_slice() else {
        panic!("the report is not a tool-list block: {blocks:?}");
    };

    let status_of = |name: &str| -> ToolStatus {
        view.sections
            .iter()
            .flat_map(|section| section.rows.iter())
            .find(|row| row.name == name)
            .unwrap_or_else(|| panic!("no row for {name}"))
            .status
    };
    let colour_of = |name: &str| -> egui::Color32 {
        palette.color(status_of(name).theme_color().unwrap_or(ThemeColor::Text))
    };

    let error = palette.color(ThemeColor::Error);
    let warning = palette.color(ThemeColor::Warning);
    let muted = palette.color(ThemeColor::Muted);
    let text = palette.color(ThemeColor::Text);

    assert_eq!(
        colour_of("gitlab_list_issues"),
        error,
        "a withheld tool is drawn in the error colour"
    );
    assert_ne!(warning, error, "deferred is a distinct, non-error colour");
    assert_eq!(
        colour_of("scheduled_add"),
        warning,
        "a deferred tool is drawn in the warning colour"
    );
    assert_eq!(colour_of("git_status"), muted, "a pinned status is muted");
    assert_eq!(colour_of("webfetch"), muted, "a loaded status is muted");
    assert_eq!(
        colour_of("read"),
        text,
        "a sent tool keeps the default colour"
    );

    // Every status carries its word as well as its colour (NFR-006).
    let plain = view.plain_text();
    for word in ["sent", "pinned", "loaded", "deferred", "not sent"] {
        assert!(
            plain.contains(word),
            "the table names the status `{word}`: {plain}"
        );
    }
}

// ---------------------------------------------------------------------------
// FR-037: the report drawn as a Material table
// ---------------------------------------------------------------------------

#[path = "support/mod.rs"]
mod support;

use codemason_agent::tool::create_default_registry;
use codemason_agent::tool::lazy_load::ToolCatalogue;
use codemason_app_core::app::App;
use codemason_app_core::message_blocks::{ToolListRow, ToolModelStatus};
use codemason_app_core::tool_list_view::ToolTableView;
use codemason_gui::palette::palette_for;
use codemason_gui::panels::messages::MessagesView;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// The app plus the transcript under test, as one kittest state.
struct State {
    app: App,
    view: MessagesView,
}

/// A harness that draws only the transcript, as `test_messages` does.
fn harness(app: App) -> Harness<'static, State> {
    harness_sized(app, egui::vec2(900.0, 700.0))
}

/// A harness of `size` points that draws only the transcript.
fn harness_sized(app: App, size: egui::Vec2) -> Harness<'static, State> {
    Harness::builder()
        .with_size(size)
        .with_max_steps(64)
        .build_ui_state(
            |ui, state: &mut State| {
                let palette = palette_for(&state.app, ui.ctx());
                state.view.show(ui, &mut state.app, &palette);
            },
            State {
                app,
                view: MessagesView::default(),
            },
        )
}

/// Every tool of the default registry as a report row, with the bundle from
/// the catalogue and a status spread across the five words.
fn registry_rows() -> Vec<ToolListRow> {
    let registry = create_default_registry();
    let catalogue = ToolCatalogue::build(&registry);
    registry
        .definitions()
        .iter()
        .map(|definition| {
            let status = match definition.name.as_str() {
                "read" | "Bash" => ToolModelStatus::Sent,
                "git_status" => ToolModelStatus::Pinned,
                "webfetch" => ToolModelStatus::Loaded,
                name if name.starts_with("gitlab_") => ToolModelStatus::NotSent,
                _ => ToolModelStatus::Deferred,
            };
            ToolListRow {
                name: definition.name.clone(),
                status,
                sent_to_model: status.sent_to_model(),
                bundle: catalogue.bundle_of(&definition.name).map(str::to_string),
                source: "internal".to_string(),
                description: definition.description.clone(),
            }
        })
        .collect()
}

/// The flat FR-040 record for `rows`, as `/tools list` writes it.
fn record(rows: &[ToolListRow]) -> String {
    let body: Vec<Vec<String>> = rows
        .iter()
        .map(|row| {
            vec![
                codemason_types::mdtable::cell(&row.name),
                row.status.label().to_string(),
                codemason_types::mdtable::cell(&row.source),
                codemason_types::mdtable::cell(&row.description),
            ]
        })
        .collect();
    format!(
        "From: /tools\n\nTools ({} total):\n\n{}",
        rows.len(),
        codemason_types::mdtable::table(&["Tool", "Model", "Source", "Description"], body)
    )
}

#[test]
fn test_gui_draws_the_tool_list_as_a_material_table() {
    use codemason_gui::material::table::DENSE_ROW_HEIGHT;

    let rows = registry_rows();
    let view = ToolTableView::build(&rows);
    let mut app = support::make_app();
    let message = Message::new(
        "s1",
        Role::Assistant,
        vec![MessagePart::Text {
            text: record(&rows),
        }],
    );
    // `/tools list` stores the view beside the message (NFR-005).
    app.session
        .tool_list_views
        .insert(message.id.clone(), view.clone());
    app.session.messages.push(message);
    // A tall window so the whole table is in view: only the rows in view are
    // laid out (NFR-005), and this test reads every row.
    let mut harness = harness_sized(app, egui::vec2(900.0, 5000.0));
    harness.run();

    // The FR-035 summary line opens the block.
    harness.get_by_label(&view.summary_line());
    // Every section heading names its bundle and its row count.
    for section in &view.sections {
        harness.get_by_label(&section.heading());
    }
    // One row per registered tool, each named `<tool>: <status>`.
    assert_eq!(
        view.sections.iter().map(|s| s.rows.len()).sum::<usize>(),
        rows.len()
    );
    let mut heights = Vec::new();
    for row in view.sections.iter().flat_map(|section| section.rows.iter()) {
        let name = format!("{}: {}", row.name, row.status.label());
        let height = harness.get_by_label(&name).rect().height();
        heights.push(height);
    }
    assert_eq!(heights.len(), rows.len(), "one row per registered tool");
    // No row grows past its one line (FR-038).
    assert!(
        heights
            .iter()
            .all(|height| (*height - DENSE_ROW_HEIGHT).abs() < 0.5),
        "every row is one dense line: {:?}",
        heights.iter().copied().fold(0.0_f32, f32::max)
    );

    // The Status cell is a chip carrying the status word (NFR-006), one per
    // row that carries that status.
    for (word, count) in [
        ("sent", view.counts.sent),
        ("pinned", view.counts.pinned),
        ("loaded", view.counts.loaded),
        ("deferred", view.counts.deferred),
        ("not sent", view.counts.not_sent),
    ] {
        assert_eq!(
            harness.query_all_by_label(word).count(),
            count,
            "chips carrying `{word}`"
        );
    }

    // A row's full description is reachable without leaving the transcript:
    // a click on the row opens it in place. The transcript opens at the
    // bottom, so the row under test is the last one, which is in view.
    let last = view
        .sections
        .last()
        .and_then(|section| section.rows.last())
        .expect("a last row");
    assert!(
        harness.query_by_label(&last.description).is_none(),
        "a collapsed row does not show the full description"
    );
    let last_label = format!("{}: {}", last.name, last.status.label());
    harness.get_by_label(&last_label).click();
    harness.run();
    assert!(
        harness
            .query_all_by_label(&last.description)
            .next()
            .is_some(),
        "the row opens its full description in place (and the hover tooltip gives it too)"
    );
}

// ---------------------------------------------------------------------------
// NFR-005: only the rows in view are laid out each frame
// ---------------------------------------------------------------------------

#[test]
fn test_gui_lays_out_only_the_visible_tool_list_rows() {
    use codemason_gui::material::table::{DENSE_ROW_HEIGHT, rows_laid_out};

    let rows = registry_rows();
    let view = ToolTableView::build(&rows);
    let mut app = support::make_app();
    let message = Message::new(
        "s1",
        Role::Assistant,
        vec![MessagePart::Text {
            text: record(&rows),
        }],
    );
    app.session
        .tool_list_views
        .insert(message.id.clone(), view.clone());
    app.session.messages.push(message);
    // The normal transcript window: the 159-row table is much taller than it.
    let mut harness = harness(app);
    harness.run();

    // The transcript viewport is at most the harness's 700 points, so at most
    // 700 / 22 = 32 rows are in view, plus the one at each edge.
    let visible_cap = (700.0 / DENSE_ROW_HEIGHT).ceil() as usize + 2;
    let first = rows_laid_out();
    harness.step();
    let per_frame = rows_laid_out() - first;
    assert!(
        per_frame > 0,
        "the rows in view are laid out (a 159-row table is {:.0} rows tall)",
        rows.len()
    );
    assert!(
        per_frame <= visible_cap,
        "one frame lays out only the rows in view: {per_frame} laid out, cap {visible_cap}"
    );
    assert!(per_frame < rows.len(), "the table is virtualised");

    // Every frame lays out the same rows while the view does not move.
    let start = rows_laid_out();
    for _ in 0..10 {
        harness.step();
    }
    assert_eq!(
        rows_laid_out() - start,
        10 * per_frame,
        "every frame lays out the same rows"
    );
}
