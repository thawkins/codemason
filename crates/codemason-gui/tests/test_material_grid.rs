//! Tests for `codemason_gui::material::grid`: the names stay in view, the grid is
//! one Tab stop, and a cell is chosen by the pointer and by the keyboard.

#[path = "support_material.rs"]
mod support_material;

use codemason_gui::material::grid::{GridCell, Place, choice_grid};
use egui::Key;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// A grid of 12 by 12 cells in a small window, between two buttons.
fn harness() -> Harness<'static, Option<Place>> {
    let palette = support_material::palette();
    let names = |what: &str| (1..=12).map(|n| format!("{what} {n}")).collect::<Vec<_>>();
    let (columns, rows) = (names("Column"), names("Row"));
    let mut harness = support_material::builder()
        .with_size(egui::vec2(600.0, 360.0))
        .build_ui_state(
            move |ui, chosen: &mut Option<Place>| {
                let _ = ui.button("before");
                let id = egui::Id::unique("grid");
                choice_grid(ui, &palette, id, &columns, &rows, 260.0, chosen, |place| {
                    let name = format!("cell {} {}", place.0 + 1, place.1 + 1);
                    GridCell {
                        text: name.clone(),
                        name,
                        ..GridCell::default()
                    }
                });
                let _ = ui.button("after");
            },
            None,
        );
    harness.run();
    harness
}

fn press(harness: &mut Harness<'static, Option<Place>>, key: Key, times: usize) {
    for _ in 0..times {
        harness.key_press(key);
        harness.run();
    }
}

/// Focus the grid with the keyboard alone.
fn enter(harness: &mut Harness<'static, Option<Place>>) {
    harness.get_by_label("before").focus();
    harness.run();
    press(harness, Key::Tab, 1);
}

#[test]
fn test_material_grid_is_one_tab_stop_that_the_arrows_move_in() {
    let mut harness = harness();
    enter(&mut harness);
    assert!(harness.get_by_label("cell 1 1").is_focused());
    for (key, times, at) in [
        (Key::ArrowDown, 2, "cell 3 1"),
        (Key::ArrowRight, 3, "cell 3 4"),
        (Key::ArrowUp, 1, "cell 2 4"),
        (Key::ArrowLeft, 1, "cell 2 3"),
        (Key::End, 1, "cell 2 12"),
        (Key::ArrowRight, 1, "cell 2 12"),
        (Key::Home, 1, "cell 2 1"),
        (Key::ArrowUp, 3, "cell 1 1"),
    ] {
        press(&mut harness, key, times);
        assert!(harness.get_by_label(at).is_focused(), "{key:?}: {at}");
    }
    assert_eq!(*harness.state(), None, "moving chooses nothing");
    press(&mut harness, Key::ArrowDown, 1);
    press(&mut harness, Key::Enter, 1);
    assert_eq!(*harness.state(), Some((1, 0)));
    press(&mut harness, Key::ArrowRight, 1);
    press(&mut harness, Key::Space, 1);
    assert_eq!(*harness.state(), Some((1, 1)));
    press(&mut harness, Key::Tab, 1);
    assert!(harness.get_by_label("after").is_focused());
    // Back to the cell that was left.
    harness.key_press_modifiers(egui::Modifiers::SHIFT, Key::Tab);
    harness.run();
    assert!(harness.get_by_label("cell 2 2").is_focused());
}

/// The cell with the focus is scrolled into view, and its row name and heading
/// are beside it.
#[test]
fn test_material_grid_keeps_the_names_in_view() {
    let mut harness = harness();
    enter(&mut harness);
    press(&mut harness, Key::ArrowDown, 11);
    press(&mut harness, Key::End, 1);
    harness.run_steps(30);
    let cell = harness.get_by_label("cell 12 12").rect();
    let row = harness
        .get_by_role_and_label(Role::RowHeader, "Row 12")
        .rect();
    let column = harness.get_by_role_and_label(Role::ColumnHeader, "Column 12");
    let column = column.rect();
    assert!(
        (cell.center().y - row.center().y).abs() < 2.0,
        "{cell} {row}"
    );
    assert!(
        (cell.center().x - column.center().x).abs() < 14.0,
        "{cell} {column}"
    );
    assert!(row.right() <= cell.left() + 1.0, "the name is not covered");
    assert!(column.bottom() <= cell.top() + 1.0);
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 360.0));
    for rect in [cell, row, column] {
        assert!(window.contains_rect(rect), "{rect}");
    }
    assert!(
        harness
            .query_by_role_and_label(Role::RowHeader, "Row 1")
            .is_none()
    );
}

#[test]
fn test_material_grid_chooses_the_clicked_cell() {
    let mut harness = harness();
    harness.get_by_label("cell 2 2").click();
    harness.run();
    assert_eq!(*harness.state(), Some((1, 1)));
    let node = harness.get_by_role_and_label(Role::GridCell, "cell 2 2");
    assert_eq!(node.accesskit_node().is_selected(), Some(true));
    assert!(node.is_focused(), "the arrows go on from here");
}

/// A screen reader can go to any cell, not only to the one that `Tab` reaches, and
/// bring one into view.
#[test]
fn test_material_grid_takes_the_focus_on_any_cell() {
    let mut harness = harness();
    harness.get_by_label("cell 3 3").focus();
    harness.run();
    assert!(harness.get_by_label("cell 3 3").is_focused());
    press(&mut harness, Key::ArrowDown, 1);
    assert!(harness.get_by_label("cell 4 3").is_focused());
}

/// In an area that scrolls, a cell is brought into view with its grid.
#[test]
fn test_material_grid_is_scrolled_to_from_outside() {
    let palette = support_material::palette();
    let names = vec!["One".to_string(), "Two".to_string()];
    let mut harness = support_material::builder()
        .with_size(egui::vec2(500.0, 200.0))
        .build_ui(move |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add_space(900.0);
                let id = egui::Id::unique("low grid");
                let cell = |(row, column)| GridCell {
                    name: format!("cell {row} {column}"),
                    ..GridCell::default()
                };
                choice_grid(ui, &palette, id, &names, &names, 180.0, &mut None, cell);
            });
        });
    harness.run();
    harness.get_by_label("cell 1 1").scroll_to_me();
    harness.run_steps(40);
    let rect = harness.get_by_label("cell 1 1").rect();
    assert!(rect.bottom() <= 201.0 && rect.top() >= 0.0, "{rect}");
}
