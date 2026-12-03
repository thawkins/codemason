//! Tests for `codemason_gui::material::text_field`: the field's height,
//! typing into it, its accessible name, when the label floats, and where a
//! click on a value the caller edits lands.

#[path = "support_material.rs"]
mod support_material;

use codemason_gui::material::text_field::{
    HEIGHT, label_floats, outlined_editable_value, outlined_text_field, outlined_value,
};
use egui::accesskit::Role;
use egui_kittest::kittest::{NodeT, Queryable};

#[test]
fn test_material_text_field_label_floats_when_focused_or_filled() {
    assert!(!label_floats(false, true));
    assert!(label_floats(true, true));
    assert!(label_floats(false, false));
    assert!(label_floats(true, false));
}

#[test]
fn test_material_text_field_takes_typed_text_and_keeps_its_height() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(400.0, 160.0))
        .build_ui_state(
            move |ui, text: &mut String| {
                let top = ui.cursor().top();
                outlined_text_field(ui, &palette, "Session name", text, Some("Help"), false);
                // The field and its supporting text sit one under the other.
                assert!(ui.cursor().top() - top > HEIGHT);
            },
            String::new(),
        );
    let field = harness.get_by_label("Session name");
    field.focus();
    field.type_text("notes");
    harness.run();
    assert_eq!(harness.state(), "notes");
}

#[test]
fn test_material_text_field_padding_click_focuses_the_editor() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(400.0, 160.0))
        .build_ui_state(
            move |ui, text: &mut String| {
                outlined_text_field(ui, &palette, "Session name", text, None, false);
            },
            String::new(),
        );
    let editor = harness.get_by_label("Session name").rect();
    // Inside the outline, left of and above the editor itself.
    let pos = editor.min - egui::vec2(8.0, 8.0);
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        });
        harness.run();
    }
    assert!(harness.get_by_label("Session name").is_focused());
}

#[test]
fn test_material_text_field_secret_variant_masks_its_text() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(400.0, 160.0))
        .build_ui_state(
            move |ui, text: &mut String| {
                codemason_gui::material::text_field::outlined_secret_field(
                    ui, &palette, "Answer", text, None, false,
                );
            },
            String::new(),
        );
    // The password editor reports its role and never its text.
    let field = harness.get_by_role_and_label(Role::PasswordInput, "Answer");
    field.focus();
    field.type_text("s3cret");
    harness.run();
    assert_eq!(harness.state(), "s3cret");
    let node = harness
        .get_by_role_and_label(Role::PasswordInput, "Answer")
        .accesskit_node()
        .value()
        .unwrap_or_default();
    assert!(
        !node.contains("s3cret"),
        "the field never reports the secret: {node}"
    );
}

#[test]
fn test_material_text_field_outlined_value_shows_its_value_read_only() {
    let palette = support_material::palette();
    let harness = support_material::builder()
        .with_size(egui::vec2(400.0, 120.0))
        .build_ui(move |ui| {
            let field = codemason_gui::material::text_field::outlined_value(
                ui,
                &palette,
                "API key",
                "sk-1****cdef",
                true,
                None,
                false,
                None,
            );
            assert!((field.rect.height() - HEIGHT).abs() < 0.5);
        });
    let field = harness.get_by_label("API key");
    assert_eq!(field.value().as_deref(), Some("sk-1****cdef"));
}

#[test]
fn test_material_text_field_value_caret_follows_text_and_stays_inside() {
    use codemason_gui::material::text_field::{CARET_WIDTH, value_caret};
    let input = egui::Rect::from_min_size(egui::pos2(16.0, 20.0), egui::vec2(200.0, 24.0));
    let empty = value_caret(input, 0.0);
    assert!(
        (empty.left() - 17.0).abs() < 0.01,
        "an empty field's caret starts the text"
    );
    assert!((empty.width() - CARET_WIDTH).abs() < 0.01);
    assert!(input.y_range().contains(empty.center().y));
    let after = value_caret(input, 80.0);
    assert!(
        (after.left() - 97.0).abs() < 0.01,
        "the caret follows the text"
    );
    let overflow = value_caret(input, 900.0);
    assert!(
        overflow.right() <= input.right() + 0.01,
        "the caret stays in the field"
    );
}

/// The `RectShape`s of the last frame, in paint order.
fn painted_rects(output: &egui::FullOutput) -> Vec<egui::epaint::RectShape> {
    output
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Rect(rect) => Some(rect.clone()),
            _ => None,
        })
        .collect()
}

/// A value the caller has selected must draw its selection, and the caret must
/// sit at the caller's position rather than after all the text.
///
/// Without [`ValueCursor`] the field drew its caret at the end of the value and
/// no selection, so a title selected for replacement looked ready to append:
/// the caller could not tell that typing would overwrite it.
#[test]
fn test_material_text_field_outlined_value_draws_the_callers_selection_and_caret() {
    use codemason_gui::material::text_field::ValueCursor;
    let palette = support_material::palette();
    let selected = ValueCursor {
        cursor: 5,
        selection: Some((0, 5)),
    };
    let harness = support_material::builder()
        .with_size(egui::vec2(400.0, 120.0))
        .build_ui(move |ui| {
            outlined_value(
                ui,
                &palette,
                "Session name",
                "alpha",
                true,
                None,
                false,
                Some(selected),
            );
        });

    let rects = painted_rects(harness.output());
    let selection_fill = codemason_gui::palette::rgb(palette.m3.secondary_container);
    let caret_fill = codemason_gui::palette::rgb(palette.m3.primary);
    let selected = rects
        .iter()
        .find(|r| r.fill == selection_fill)
        .expect("the selected run is drawn behind the text");
    assert!(
        selected.rect.width() > 1.0,
        "the selection spans the selected characters, not an empty point: {:?}",
        selected.rect
    );
    let caret = rects
        .iter()
        .find(|r| r.fill == caret_fill)
        .expect("an active field draws its caret");
    assert!(
        (caret.rect.width() - codemason_gui::material::text_field::CARET_WIDTH).abs() < 0.01,
        "the caret is one bar wide"
    );
    // Selecting the whole value puts the caret at the end of the text, which
    // is also where the old always-at-the-end caret sat, so the selection is
    // the assertion that this test can fail on.
}

/// A caret moved left of the end must be drawn left of where the text ends.
#[test]
fn test_material_text_field_outlined_value_draws_a_caret_short_of_the_end() {
    use codemason_gui::material::text_field::ValueCursor;
    let palette = support_material::palette();
    let caret_colour = codemason_gui::palette::rgb(palette.m3.primary);
    let caret_left = |cursor: usize| {
        let harness = support_material::builder()
            .with_size(egui::vec2(400.0, 120.0))
            .build_ui(move |ui| {
                outlined_value(
                    ui,
                    &palette,
                    "Session name",
                    "alphabet",
                    true,
                    None,
                    false,
                    Some(ValueCursor {
                        cursor,
                        selection: None,
                    }),
                );
            });
        painted_rects(harness.output())
            .iter()
            .find(|r| r.fill == caret_colour)
            .expect("the caret is drawn")
            .rect
            .left()
    };

    let at_home = caret_left(0);
    let at_end = caret_left(8);
    assert!(
        at_home < at_end,
        "Home puts the caret before the end of the text: {at_home} vs {at_end}"
    );
}

/// A click on an editable value puts the caret on the character it hit.
///
/// The field draws text another component edits, so it holds no caret of its
/// own: it reports the character a press landed on and the caller moves its
/// caret there. Before [`outlined_editable_value`] the field took no clicks at
/// all (`Sense::hover`), so clicking a name in the `New session` dialog left
/// the caret where it was and only the arrow keys could move it.
#[test]
fn test_material_text_field_editable_value_reports_the_clicked_character() {
    use codemason_gui::material::text_field::ValuePress;

    /// What one harness records: the field's rect, and the last hit.
    #[derive(Default)]
    struct Drawn {
        rect: Option<egui::Rect>,
        press: Option<ValuePress>,
    }

    let palette = support_material::palette();
    // The value is drawn from the field's left padding; the hits below are
    // positions across the field, from its left edge (0) to just inside its
    // right (1).
    let press = |across: Option<f32>| -> Option<ValuePress> {
        let mut harness = support_material::builder()
            .with_size(egui::vec2(400.0, 120.0))
            .build_ui_state(
                move |ui, drawn: &mut Drawn| {
                    let (response, hit) = outlined_editable_value(
                        ui,
                        &palette,
                        "Session name",
                        "abcdef",
                        true,
                        None,
                        false,
                        None,
                    );
                    drawn.rect = Some(response.rect);
                    // The press frame reports the hit; the release frame after
                    // it reports nothing, so keep the last frame that did.
                    if hit.is_some() {
                        drawn.press = hit;
                    }
                },
                Drawn::default(),
            );
        harness.run();
        let rect = harness.state().rect.expect("the field is drawn");
        if let Some(across) = across {
            let pos = egui::pos2(rect.width().mul_add(across, rect.left()), rect.center().y);
            // The press, then the release: a click, as a pointer sends it.
            for pressed in [true, false] {
                harness.event(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::default(),
                });
                harness.step();
            }
        }
        harness.state().press
    };

    // The field's own left padding, before the first glyph.
    let left = press(Some(0.02)).expect("a press on the field reports where it landed");
    assert_eq!(left.index, 0, "a press in the left padding starts the text");

    // Past the last glyph: the value's character count, never past it.
    let right = press(Some(0.98)).expect("a press on the field reports where it landed");
    assert_eq!(right.index, 6, "a press past the text ends it");

    // Inside the text the hit is strictly between the two ends, and moves
    // right with the pointer.
    let first = press(Some(0.10)).expect("a press on the text reports where it landed");
    let second = press(Some(0.20)).expect("a press on the text reports where it landed");
    assert!(
        first.index < second.index,
        "a click further right lands further in: {} vs {}",
        first.index,
        second.index
    );
    assert!(
        (1..6).contains(&first.index),
        "a click in the middle of the text lands inside it: {}",
        first.index
    );

    // A press that missed the field reports nothing, so the caller leaves the
    // caret it owns alone.
    assert!(
        press(None).is_none(),
        "a press with no pointer on the field moves no caret"
    );
}
