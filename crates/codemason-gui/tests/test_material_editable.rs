//! Tests for `codemason_gui::material::editable`: the chip input commits
//! typed values as chips and removes them, and the inline-edit list adds,
//! edits and removes rows.

#[path = "support_material.rs"]
mod support_material;

use codemason_gui::material::editable::{
    chip_input, chip_input_checked, editable_lines, editable_list, remove_label, row_label,
};
use egui::accesskit::Role;
use egui_kittest::kittest::Queryable;

/// A harness over the values of a chip input.
type Chips = egui_kittest::Harness<'static, Vec<String>>;

/// A harness drawing a chip input labelled "Tags" over its state.
fn chip_harness(values: Vec<String>) -> Chips {
    let palette = support_material::palette();
    support_material::builder()
        .with_size(egui::vec2(420.0, 200.0))
        .build_ui_state(
            move |ui, values: &mut Vec<String>| {
                chip_input(ui, &palette, egui::Id::unique("tags"), "Tags", values, None);
            },
            values,
        )
}

#[test]
fn test_material_chip_input_commits_on_comma_and_enter() {
    let mut harness = chip_harness(Vec::new());
    let field = harness.get_by_role_and_label(Role::TextInput, "Tags");
    field.focus();
    field.type_text("rust, gui");
    harness.run();
    assert_eq!(
        harness.state(),
        &vec!["rust".to_string()],
        "a comma commits"
    );
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert_eq!(
        harness.state(),
        &vec!["rust".to_string(), "gui".to_string()],
        "Enter commits the rest"
    );
    // A duplicate is not added twice.
    harness
        .get_by_role_and_label(Role::TextInput, "Tags")
        .type_text("rust,");
    harness.run();
    assert_eq!(harness.state().len(), 2);
}

/// Chips go on to the next row at the end of one, and a name longer than a row
/// is cut, so neither pushes the field or what is around it wider.
#[test]
fn test_material_chip_input_wraps_and_caps_its_chips() {
    let mut values: Vec<String> = (1..=14).map(|n| format!("Kettle {n}")).collect();
    values.push("a very long name ".repeat(20).trim().to_string());
    let mut harness = chip_harness(values.clone());
    harness.set_size(egui::vec2(420.0, 600.0));
    harness.run();
    let field = harness
        .get_by_role_and_label(Role::TextInput, "Tags")
        .rect();
    let mut rows = Vec::new();
    // The harness draws in 420 points with a margin of 8.
    for value in &values {
        let chip = harness.get_by_label(value).rect();
        let remove = harness.get_by_label(&remove_label(value)).rect();
        assert!(chip.left() >= 7.5, "{value}: {chip:?}");
        assert!(remove.right() <= 412.5, "{value}: {remove:?}");
        assert!(chip.right() <= remove.left() + 0.5, "{value}");
        rows.push(chip.top());
    }
    rows.dedup();
    assert!(rows.len() > 3 && rows.is_sorted(), "{rows:?}");
    // Chips of one row are level, so a row's place occurs once.
    assert!(
        rows.windows(2).all(|pair| pair[1] - pair[0] > 30.0),
        "{rows:?}"
    );
    assert!(field.right() <= 412.5, "{field:?}");
}

/// The places of the text `wanted` and of the drawn outlines, in points.
fn painted(harness: &mut Chips, wanted: &str) -> (Option<egui::Rect>, Vec<egui::Rect>) {
    let (mut text, mut outlines) = (None, Vec::new());
    for clipped in &harness.output().shapes {
        match &clipped.shape {
            egui::Shape::Text(shape) if shape.galley.text() == wanted => {
                text = Some(shape.visual_bounding_rect());
            }
            egui::Shape::Rect(shape) if shape.stroke.width > 0.0 => outlines.push(shape.rect),
            _ => {}
        }
    }
    (text, outlines)
}

/// A field that holds chips is one outlined field: the chips and the editor are
/// inside its border and its label sits on it, so it never looks empty.
#[test]
fn test_material_chip_input_holds_its_chips_inside_the_labelled_field() {
    let mut harness = chip_harness(vec!["rust".to_string(), "gui".to_string()]);
    harness.run();
    let editor = harness.get_by_role_and_label(Role::TextInput, "Tags");
    let editor = editor.rect();
    let chips = ["rust", "gui"].map(|name| {
        let chip = harness.get_by_label(name).rect();
        chip.union(harness.get_by_label(&remove_label(name)).rect())
    });
    let (label, outlines) = painted(&mut harness, "Tags");
    let field = outlines
        .iter()
        .copied()
        .max_by(|a, b| a.area().total_cmp(&b.area()))
        .expect("the field's border");
    for inside in [editor, chips[0], chips[1]] {
        assert!(field.contains_rect(inside), "{inside:?} in {field:?}");
    }
    assert!(field.right() > 400.0, "{field:?} fills the row");
    // What is typed next goes on after the chips, on their line.
    assert!(chips[1].right() < editor.left(), "{chips:?} {editor:?}");
    assert!((chips[1].center().y - editor.center().y).abs() < 1.0);
    let label = label.expect("the label is drawn");
    assert!(
        (label.center().y - field.top()).abs() < 4.0,
        "{label:?} floats on the border of {field:?}"
    );

    // Clicking the field's padding edits it.
    let corner = field.right_bottom() - egui::vec2(6.0, 6.0);
    harness.hover_at(corner);
    harness.drag_at(corner);
    harness.drop_at(corner);
    harness.run();
    let editor = harness.get_by_role_and_label(Role::TextInput, "Tags");
    assert!(editor.is_focused());
}

/// The first chips take the room of the empty field: it grows with a second
/// row of them only.
#[test]
fn test_material_chip_input_keeps_its_height_for_one_row_of_chips() {
    let mut heights = Vec::new();
    for count in [0, 2, 14] {
        let values: Vec<String> = (0..count).map(|n| format!("Kettle {n}")).collect();
        let mut harness = chip_harness(values);
        harness.run();
        let (_, outlines) = painted(&mut harness, "Tags");
        heights.push(outlines.iter().map(egui::Rect::height).fold(0.0, f32::max));
    }
    assert!((heights[0] - 56.0).abs() < 0.5, "{heights:?}");
    assert!((heights[1] - 56.0).abs() < 0.5, "{heights:?}");
    assert!(heights[2] > 90.0, "{heights:?}");
}

/// What an empty field means is said only while it is empty.
#[test]
fn test_material_chip_input_says_what_empty_means_only_when_empty() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(420.0, 200.0))
        .build_ui_state(
            move |ui, values: &mut Vec<String>| {
                let id = egui::Id::unique("tags");
                let (hint, empty) = (Some("One word each."), Some("Leave empty for all."));
                chip_input_checked(ui, &palette, id, "Tags", values, hint, empty, false);
            },
            Vec::new(),
        );
    harness.run();
    harness.get_by_label("One word each. Leave empty for all.");
    harness.state_mut().push("rust".to_string());
    harness.run();
    harness.get_by_label("One word each.");
}

#[test]
fn test_material_chip_input_removes_by_button_and_backspace() {
    let mut harness = chip_harness(vec!["a".to_string(), "b".to_string(), "c".to_string()]);
    harness.get_by_label(&remove_label("b")).click();
    harness.run();
    assert_eq!(harness.state(), &vec!["a".to_string(), "c".to_string()]);
    harness
        .get_by_role_and_label(Role::TextInput, "Tags")
        .focus();
    harness.run();
    harness.key_press(egui::Key::Backspace);
    harness.run();
    assert_eq!(
        harness.state(),
        &vec!["a".to_string()],
        "Backspace on empty"
    );
}

#[test]
fn test_material_chip_input_commits_when_focus_leaves() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(420.0, 240.0))
        .build_ui_state(
            move |ui, values: &mut Vec<String>| {
                chip_input(ui, &palette, egui::Id::unique("tags"), "Tags", values, None);
                let _ = ui.button("Create");
            },
            Vec::new(),
        );
    let field = harness.get_by_role_and_label(Role::TextInput, "Tags");
    field.focus();
    field.type_text("pending");
    harness.run();
    assert_eq!(harness.state(), &Vec::<String>::new());
    harness.get_by_label("Create").click();
    harness.run();
    assert_eq!(harness.state(), &vec!["pending".to_string()]);
}

#[test]
fn test_material_editable_list_adds_edits_and_removes_rows() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(420.0, 400.0))
        .build_ui_state(
            move |ui, values: &mut Vec<String>| {
                editable_list(
                    ui,
                    &palette,
                    egui::Id::unique("queries"),
                    "Query",
                    "Add a query",
                    values,
                    300.0,
                );
            },
            vec!["tokio".to_string(), "smol".to_string()],
        );
    let add = harness.get_by_role_and_label(Role::TextInput, "Add a query");
    add.focus();
    add.type_text("glommio");
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert_eq!(harness.state().len(), 3);
    assert_eq!(harness.state()[2], "glommio");

    let first_label = row_label("Query", 0);
    let first = harness.get_by_role_and_label(Role::TextInput, &first_label);
    first.focus();
    first.type_text(" runtime");
    harness.run();
    assert_eq!(harness.state()[0], "tokio runtime");

    harness.get_by_label(&remove_label("smol")).click();
    harness.run();
    assert_eq!(
        harness.state(),
        &vec!["tokio runtime".to_string(), "glommio".to_string()]
    );
}

#[test]
fn test_material_editable_lines_keeps_an_emptied_row_until_it_is_left() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(420.0, 400.0))
        .build_ui_state(
            move |ui, text: &mut String| {
                editable_lines(
                    ui,
                    &palette,
                    egui::Id::unique("pinned"),
                    "Source",
                    "Add a source",
                    text,
                    300.0,
                );
                let _ = ui.button("Save");
            },
            "a\nb".to_string(),
        );
    let first_label = row_label("Source", 0);
    let first = harness.get_by_role_and_label(Role::TextInput, &first_label);
    first.focus();
    harness.run();
    harness.key_press(egui::Key::Backspace);
    harness.run();
    assert_eq!(harness.state(), "b", "the blank line is not written");
    assert!(
        harness
            .query_by_role_and_label(Role::TextInput, &row_label("Source", 1))
            .is_some(),
        "the emptied row stays while it is edited"
    );
    harness.get_by_label("Save").click();
    harness.run();
    assert_eq!(harness.state(), "b");
    assert!(
        harness
            .query_by_role_and_label(Role::TextInput, &row_label("Source", 1))
            .is_none(),
        "leaving the empty row removes it"
    );
}

/// What is being typed is on one line with the texts of the chips before it.
#[test]
fn test_material_chip_input_text_is_level_with_its_chips() {
    let mut harness = chip_harness(vec!["rust".to_string()]);
    harness.run();
    let field = harness.get_by_role_and_label(Role::TextInput, "Tags");
    field.focus();
    field.type_text("gui");
    harness.run();
    let middle = |wanted: &str| {
        harness.output().shapes.iter().find_map(|clipped| {
            let egui::Shape::Text(shape) = &clipped.shape else {
                return None;
            };
            let rect = shape.galley.rect.translate(shape.pos.to_vec2());
            (shape.galley.text() == wanted).then(|| rect.center().y)
        })
    };
    let (chip, typed) = (middle("rust"), middle("gui"));
    let offset = typed.expect("the text") - chip.expect("the chip");
    assert!(offset.abs() <= 0.75, "{offset}");
}
