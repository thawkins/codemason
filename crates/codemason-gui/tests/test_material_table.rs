//! Tests for `codemason_gui::material::table`: proportional column widths
//! with a floor each, a sortable heading that reports its click, and rows
//! whose cells sit in their columns.

#[path = "support_material.rs"]
mod support_material;

use codemason_gui::material::table::{
    COLUMN_GAP, DENSE_ROW_HEIGHT, ROW_HEIGHT, SORT_BY_LABEL, TableColumn, TableSort, column_widths,
    dense_table_row, noted_table_row, table_header, table_row, table_rows, table_width,
};
use egui_kittest::kittest::Queryable;

/// Two sortable columns sharing 1:3, and an unheaded one of fixed width.
const COLUMNS: [TableColumn<'static>; 3] = [
    TableColumn {
        label: "Name",
        share: 1.0,
        min_width: 60.0,
        sortable: true,
    },
    TableColumn {
        label: "Title",
        share: 3.0,
        min_width: 60.0,
        sortable: true,
    },
    TableColumn {
        label: "",
        share: 0.0,
        min_width: 100.0,
        sortable: false,
    },
];

#[test]
fn test_material_table_widths_share_the_room_above_each_floor() {
    // 2 gaps of 8 and 220 of floors leave 164, shared 1:3.
    let widths = column_widths(&COLUMNS, 400.0);
    assert_eq!(widths, vec![60.0 + 41.0, 60.0 + 123.0, 100.0]);
    assert!((table_width(&widths) - 400.0).abs() < 0.01);
    assert!((COLUMN_GAP - 8.0).abs() < f32::EPSILON);
}

#[test]
fn test_material_table_widths_keep_the_floors_when_the_room_is_too_small() {
    let widths = column_widths(&COLUMNS, 100.0);
    assert_eq!(widths, vec![60.0, 60.0, 100.0]);
    assert!(table_width(&widths) > 100.0, "the caller scrolls the rest");
}

#[test]
fn test_material_table_sortable_heading_reports_its_click() {
    let palette = support_material::palette();
    let mut harness = support_material::builder().build_ui_state(
        move |ui, clicked: &mut Option<usize>| {
            let widths = column_widths(&COLUMNS, 400.0);
            let sort = Some(TableSort {
                column: 0,
                ascending: true,
            });
            if let Some(index) = table_header(ui, &palette, &COLUMNS, &widths, sort) {
                *clicked = Some(index);
            }
        },
        None,
    );
    harness
        .get_by_label(&format!("{SORT_BY_LABEL} Title"))
        .click();
    harness.run();
    assert_eq!(*harness.state(), Some(1));
    // The unheaded column is no button.
    assert!(
        harness
            .query_all_by_label(&format!("{SORT_BY_LABEL} "))
            .next()
            .is_none()
    );
}

#[test]
fn test_material_table_row_cells_sit_in_their_columns() {
    let palette = support_material::palette();
    let harness = support_material::builder().build_ui(move |ui| {
        let widths = column_widths(&COLUMNS, 400.0);
        let left = ui.cursor().left();
        let response = table_row(ui, &palette, &widths, false, |ui, column| {
            ui.label(format!("cell {column}"));
        });
        assert!((response.rect.height() - ROW_HEIGHT).abs() < 0.5);
        assert!((response.rect.left() - left).abs() < 0.5);
    });
    let widths = column_widths(&COLUMNS, 400.0);
    let first = harness.get_by_label("cell 0").rect();
    let second = harness.get_by_label("cell 1").rect();
    let third = harness.get_by_label("cell 2").rect();
    let expected = first.left() + widths[0] + COLUMN_GAP;
    assert!(
        (second.left() - expected).abs() < 0.5,
        "{} vs {expected}",
        second.left()
    );
    let expected = expected + widths[1] + COLUMN_GAP;
    assert!(
        (third.left() - expected).abs() < 0.5,
        "{} vs {expected}",
        third.left()
    );
}

#[test]
fn test_material_table_rows_lay_out_only_those_in_view() {
    let palette = support_material::palette();
    let harness = support_material::builder().build_ui(move |ui| {
        let widths = column_widths(&COLUMNS, 400.0);
        table_rows(ui, "rows", ROW_HEIGHT * 5.0, 200, |ui, index| {
            table_row(ui, &palette, &widths, false, |ui, column| {
                if column == 0 {
                    ui.label(format!("row {index}"));
                }
            });
        });
    });
    let drawn = harness.query_all_by_label_contains("row ").count();
    assert!((5..=7).contains(&drawn), "drawn {drawn}");
}

#[test]
fn test_material_table_dense_row_is_one_line_high() {
    let palette = support_material::palette();
    let harness = support_material::builder().build_ui(move |ui| {
        let widths = column_widths(&COLUMNS, 400.0);
        let response = dense_table_row(ui, &palette, &widths, false, |ui, column| {
            ui.label(format!("cell {column}"));
        });
        assert!(
            (response.rect.height() - DENSE_ROW_HEIGHT).abs() < 0.5,
            "a dense row is one line: {}",
            response.rect.height()
        );
    });
    let cell = harness.get_by_label("cell 0").rect();
    assert!(
        cell.height() <= DENSE_ROW_HEIGHT + 0.5,
        "the cell stays inside the dense row: {cell:?}"
    );
}

#[test]
fn test_material_table_noted_row_keeps_its_height_and_its_note_inside() {
    let palette = support_material::palette();
    let note = "This note is much longer than the row has room for, so it is cut. ".repeat(4);
    let shown = note.clone();
    let harness = support_material::builder()
        .with_size(egui::vec2(480.0, 200.0))
        .build_ui(move |ui| {
            let widths = column_widths(&COLUMNS, 400.0);
            let response = noted_table_row(ui, &palette, &widths, false, &note, |ui, column| {
                ui.label(format!("cell {column}"));
            });
            assert!((response.rect.height() - ROW_HEIGHT).abs() < 0.5);
            ui.label("after");
        });
    let widths = column_widths(&COLUMNS, 400.0);
    let lead = harness.get_by_label("cell 0").rect();
    let cell = harness.get_by_label("cell 1").rect();
    let text = harness.get_by_label(&shown).rect();
    assert!(text.top() >= cell.bottom(), "{text:?} under {cell:?}");
    // It starts at the second column, and the first keeps the whole height.
    assert!((text.left() - cell.left()).abs() < 0.5);
    assert!(lead.center().y > cell.center().y);
    let row = lead.left() + table_width(&widths);
    assert!(text.right() <= row + 0.5, "{text:?} in {row}");
    assert!(text.bottom() <= harness.get_by_label("after").rect().top());
}
