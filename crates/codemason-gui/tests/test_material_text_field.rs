//! Tests for `codemason_gui::material::text_field`: the field's height,
//! typing into it, its accessible name, when the label floats, and where a
//! click on a value the caller edits lands.

#[path = "support_material.rs"]
mod support_material;

use codemason_gui::material::select::select;
use codemason_gui::material::text_field::{
    DENSE_HEIGHT, HEIGHT, ValuePress, label_floats, outlined_bound_field, outlined_dense_field,
    outlined_editable_value, outlined_revealable_secret_field_with_id, outlined_text_area,
    outlined_text_field, outlined_value,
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

/// A long supporting text takes more lines under the field, inside its width. A short
/// one stays where it was: on one line, in from the edge.
#[test]
fn test_material_text_field_supporting_text_wraps() {
    let palette = support_material::palette();
    let long = "Default: ".to_string() + &"a longer value ".repeat(12);
    let shown = long.clone();
    let harness = support_material::builder()
        .with_size(egui::vec2(320.0, 400.0))
        .build_ui(move |ui| {
            ui.set_width(280.0);
            let (mut one, mut two) = (String::new(), String::new());
            outlined_text_field(ui, &palette, "Short", &mut one, Some("Help"), false);
            outlined_text_field(ui, &palette, "Long", &mut two, Some(&shown), false);
            ui.label("after");
        });
    let rect = |label: &str| harness.get_by_label(label).rect();
    let (short, wrapped, after) = (rect("Help"), rect(&long), rect("after"));
    assert!(wrapped.height() > short.height() * 2.5, "{wrapped}");
    assert!((wrapped.left() - short.left()).abs() < 0.5, "{wrapped}");
    assert!(wrapped.width() <= 280.0, "{wrapped}");
    let field = rect("Long");
    assert!(wrapped.top() >= field.bottom(), "{wrapped} under {field}");
    assert!(after.top() >= wrapped.bottom(), "{after} under {wrapped}");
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

/// The revealable masked field shows its value on a press of its eye and masks
/// it again on the next one, and the eye is named after the field it belongs
/// to, so two masked fields on one surface are told apart.
#[test]
fn test_material_text_field_reveal_toggle_unmasks_and_masks_again() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(400.0, 160.0))
        .build_ui_state(
            move |ui, state: &mut (String, bool)| {
                let (text, revealed) = state;
                outlined_revealable_secret_field_with_id(
                    ui,
                    &palette,
                    egui::Id::unique("reveal-test"),
                    "API key",
                    text,
                    None,
                    false,
                    revealed,
                );
            },
            ("tvly-abc".to_string(), false),
        );
    // Masked: it is a password input and never reports what it holds.
    let masked = harness
        .get_by_role_and_label(Role::PasswordInput, "API key")
        .accesskit_node()
        .value()
        .unwrap_or_default();
    assert!(
        !masked.contains("tvly-abc"),
        "the masked field reports the key: {masked}"
    );
    // The eye unmasks it, and the field then reads as the value it holds.
    harness.get_by_label("Show API key").click();
    harness.run();
    assert!(harness.state().1, "the eye flipped the flag");
    let shown = harness
        .get_by_role_and_label(Role::TextInput, "API key")
        .accesskit_node()
        .value()
        .unwrap_or_default();
    assert_eq!(shown, "tvly-abc", "the revealed field shows its value");
    // And masks it again, so a look is not a decision to leave it in clear.
    harness.get_by_label("Hide API key").click();
    harness.run();
    assert!(!harness.state().1, "the eye flipped it back");
    assert!(
        harness
            .query_by_role_and_label(Role::PasswordInput, "API key")
            .is_some(),
        "the field masks its value again"
    );
}

/// The eye is a button of its own, not a painted glyph: `Tab` reaches it from
/// the field's editor and `Space` or `Enter` presses it, so a key can be looked
/// at without a pointer.
#[test]
fn test_material_text_field_reveal_toggle_is_reached_by_tab_and_pressed_by_key() {
    let palette = support_material::palette();
    let field = egui::Id::unique("reveal-keys");
    let mut harness = support_material::builder()
        .with_size(egui::vec2(400.0, 160.0))
        .build_ui_state(
            move |ui, state: &mut (String, bool)| {
                let (text, revealed) = state;
                outlined_revealable_secret_field_with_id(
                    ui, &palette, field, "API key", text, None, false, revealed,
                );
            },
            ("tvly-abc".to_string(), false),
        );
    harness.run();

    // The editor comes first in the field and the eye after it: two Tabs.
    harness.key_press(egui::Key::Tab);
    harness.run();
    assert_eq!(
        harness.ctx.memory(|m| m.focused()),
        Some(field),
        "the first Tab reaches the field's editor"
    );
    harness.key_press(egui::Key::Tab);
    harness.run();
    assert_eq!(
        harness.ctx.memory(|m| m.focused()),
        Some(field.with("reveal")),
        "the second Tab reaches the eye inside the field"
    );

    // Space presses the focused eye, as it does any Material button.
    harness.key_press(egui::Key::Space);
    harness.run();
    assert!(harness.state().1, "Space on the eye revealed the key");
    let shown = harness
        .get_by_role_and_label(Role::TextInput, "API key")
        .accesskit_node()
        .value()
        .unwrap_or_default();
    assert_eq!(shown, "tvly-abc", "the keyboard revealed the value");

    // And Enter presses the same eye again from the focus it kept.
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert!(!harness.state().1, "Enter masked the value again");
    assert!(
        harness
            .query_by_role_and_label(Role::PasswordInput, "API key")
            .is_some(),
        "the field masks its value again"
    );
}

/// A press on the eye while the editor holds the focus reveals the key without
/// moving the caret: the press is the eye's, never the field's, so the caret
/// stays where the reader left it instead of jumping to the eye's end of the
/// field, and it is still there when the reader comes back to the editor.
#[test]
fn test_material_text_field_reveal_toggle_keeps_the_editors_caret() {
    let palette = support_material::palette();
    let field = egui::Id::unique("reveal-caret");
    let mut harness = support_material::builder()
        .with_size(egui::vec2(400.0, 160.0))
        .build_ui_state(
            move |ui, state: &mut (String, bool)| {
                let (text, revealed) = state;
                outlined_revealable_secret_field_with_id(
                    ui, &palette, field, "API key", text, None, false, revealed,
                );
            },
            ("tvly-abc".to_string(), false),
        );
    harness.run();

    // The caret sits after "tvly-", as three `ArrowLeft` presses from the end
    // of the key leave it, with the rest of the key selected.
    harness.get_by_label("API key").focus();
    harness.run();
    for _ in 0..3 {
        harness.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::ArrowLeft);
        harness.run();
    }
    assert_eq!(
        stored_range(&harness.ctx, field),
        Some(5..8),
        "the editor holds the end of the key selected"
    );

    harness.get_by_label("Show API key").click();
    harness.run();
    assert!(harness.state().1, "the press on the eye revealed the key");
    // The selection collapses onto the caret, as it does when any control takes
    // the focus away from an editor; the caret itself has not moved.
    assert_eq!(
        stored_range(&harness.ctx, field),
        Some(5..5),
        "the press on the eye left the caret after \"tvly-\" instead of moving \
         it to the end of the field"
    );

    // And coming back to the editor finds the caret still there, so a look at
    // the key does not lose the reader's place in it.
    harness.get_by_label("API key").focus();
    harness.run();
    assert_eq!(
        stored_range(&harness.ctx, field),
        Some(5..5),
        "back in the editor the caret is where the reader left it"
    );
    assert_eq!(harness.state().0, "tvly-abc", "the key is unchanged");
}

/// The caret and selection stored for editor `id`, as a sorted `start..end`
/// character range.
fn stored_range(ctx: &egui::Context, id: egui::Id) -> Option<std::ops::Range<usize>> {
    let range = egui::TextEdit::load_state(ctx, id)
        .and_then(|state| state.cursor.char_range())?
        .as_sorted_char_range();
    Some(range.start.0..range.end.0)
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

/// A press on an editable value reports the character it hit.
///
/// The field draws text another component edits, so it holds no caret of its
/// own: it records where it was drawn and [`value_presses`] reports the
/// character each press landed on, which the caller uses to move the caret it
/// owns. Before this the field took no clicks at all (`Sense::hover`), so
/// clicking a name in the `New session` dialog left the caret where it was and
/// only the arrow keys could move it.
///
/// The report is read from the frame's events before the keys are routed, so a
/// press and the typing beside it in one frame are resolved in the order they
/// happened rather than the press arriving last.
#[test]
fn test_material_text_field_editable_value_reports_the_clicked_character() {
    use codemason_gui::material::text_field::{begin_value_frame, value_presses};

    /// What one harness records: the field's rect, and the press it resolved.
    #[derive(Default)]
    struct Drawn {
        rect: Option<egui::Rect>,
        press: Option<ValuePress>,
        /// Whether a frame carrying a press has been recorded yet, so "the
        /// press hit no field" is distinguishable from "no press seen".
        saw_press: bool,
    }

    let palette = support_material::palette();
    // The value is drawn from the field's left padding; the hits below are
    // positions across the field, from its left edge (0) to just inside its
    // right (1).
    let press = |across: Option<f32>, same_frame_release: bool| -> Option<ValuePress> {
        let mut harness = support_material::builder()
            .with_size(egui::vec2(400.0, 120.0))
            .build_ui_state(
                move |ui, drawn: &mut Drawn| {
                    // The geometry is read before the field draws, as
                    // `dialogs::prepare` does.
                    let pressed = ui.ctx().input(|input| {
                        input.events.iter().any(|event| {
                            matches!(
                                event,
                                egui::Event::PointerButton {
                                    button: egui::PointerButton::Primary,
                                    pressed: true,
                                    ..
                                }
                            )
                        })
                    });
                    if pressed {
                        // A frame that carries a press records what it resolved
                        // to, including "no field", so a click that missed is
                        // distinguishable from a frame with no click at all.
                        drawn.press = value_presses(ui.ctx()).into_iter().next();
                        drawn.saw_press = true;
                    }
                    // Each frame's draw replaces the record for the next one.
                    begin_value_frame(ui.ctx());
                    let response = outlined_editable_value(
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
                },
                Drawn::default(),
            );
        // The field has to be drawn once before its box is known.
        harness.run();
        let rect = harness.state().rect.expect("the field is drawn");
        assert!(
            !harness.state().saw_press,
            "the settling frame carries no press, so nothing is recorded yet"
        );
        if let Some(across) = across {
            let pos = egui::pos2(rect.width().mul_add(across, rect.left()), rect.center().y);
            if same_frame_release {
                // The press and the release in one frame: egui decides the
                // click only on the release event, but the press is still a
                // press.
                for pressed in [true, false] {
                    harness.event(egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::default(),
                    });
                }
                harness.step();
            } else {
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
            assert!(harness.state().saw_press, "the click frame carried a press");
        }
        harness.state().press.clone()
    };

    // The field's own left padding, before the first glyph.
    let left = press(Some(0.02), false).expect("a press on the field reports where it landed");
    assert_eq!(
        left.label, "Session name",
        "the press names the field it hit"
    );
    assert_eq!(left.index, 0, "a press in the left padding starts the text");

    // Past the last glyph: the value's character count, never past it.
    let right = press(Some(0.98), false).expect("a press on the field reports where it landed");
    assert_eq!(right.index, 6, "a press past the text ends it");

    // Inside the text the hit is strictly between the two ends, and moves
    // right with the pointer.
    let first = press(Some(0.10), false).expect("a press on the text reports where it landed");
    let second = press(Some(0.20), false).expect("a press on the text reports where it landed");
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

    // A press and its release delivered in one frame still report the hit:
    // egui clears its "button down on" flag on the release, so a field that
    // asked only for a held button missed the click entirely.
    let together = press(Some(0.10), true).expect("a press and release in one frame still reports");
    assert_eq!(
        together.index, first.index,
        "the same character is hit whether or not the release shares the frame"
    );

    // A press that missed the field reports nothing, so the caller leaves the
    // caret it owns alone.
    assert!(
        press(None, false).is_none(),
        "a press with no pointer on the field moves no caret"
    );
}

/// A press reports whether it arrived after this frame's typing, so the caller
/// knows when to apply it.
///
/// A frame's keys are routed in one batch, before the dialog draws. A press that
/// arrived *before* that typing has to move the caret first, or the typing lands
/// at the old place; a press that arrived *after* it has to wait, or the typing
/// is edited at the caret the pointer chose afterwards. `ab` with the caret at
/// its end, a typed `X` and a click before the `a` therefore ends as `abX` with
/// the caret at the start - not `Xab`.
#[test]
fn test_material_text_field_press_reports_whether_typing_precedes_it() {
    use codemason_gui::material::text_field::{begin_value_frame, value_presses};

    /// What one harness records: the field's rect and the press it resolved.
    #[derive(Default)]
    struct Drawn {
        rect: Option<egui::Rect>,
        press: Option<ValuePress>,
    }

    let palette = support_material::palette();
    // What the frame carries besides the press: `Some(true)` for typing before
    // it, `Some(false)` for typing after it, `None` for a press on its own.
    let press = |typing: Option<bool>| -> Option<ValuePress> {
        let mut harness = support_material::builder()
            .with_size(egui::vec2(400.0, 120.0))
            .build_ui_state(
                move |ui, drawn: &mut Drawn| {
                    // Only a frame that carries a press records one: the harness
                    // can run the closure more than once per step, and the later
                    // pass sees no events.
                    let pressed = ui.ctx().input(|input| {
                        input.events.iter().any(|event| {
                            matches!(
                                event,
                                egui::Event::PointerButton {
                                    button: egui::PointerButton::Primary,
                                    pressed: true,
                                    ..
                                }
                            )
                        })
                    });
                    if pressed {
                        drawn.press = value_presses(ui.ctx()).into_iter().next();
                    }
                    // Each frame's draw replaces the record for the next one.
                    begin_value_frame(ui.ctx());
                    let response = outlined_editable_value(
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
                },
                Drawn::default(),
            );
        // The field has to be drawn once before its box is known.
        harness.run();
        let rect = harness.state().rect.expect("the field is drawn");
        // Inside the text, past the field's own left padding.
        let pos = egui::pos2(rect.width().mul_add(0.10, rect.left()), rect.center().y);
        let pointer = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        // The press as a real click sends it - down, then up - with the typing
        // before or after it as the case asks.
        let mut events = Vec::new();
        if typing == Some(true) {
            events.push(egui::Event::Text("X".to_string()));
        }
        events.push(pointer(true));
        events.push(pointer(false));
        if typing == Some(false) {
            events.push(egui::Event::Text("X".to_string()));
        }
        for event in events {
            harness.input_mut().events.push(event);
        }
        harness.step();
        harness.state().press.clone()
    };

    let alone = press(None).expect("a press on the field is reported");
    assert!(
        !alone.after_key,
        "a press with no typing before it is applied before the router"
    );

    let typed_first = press(Some(true)).expect("a press on the field is reported");
    assert!(
        typed_first.after_key,
        "a press that follows typing must wait for the router to edit it first"
    );

    let typed_after = press(Some(false)).expect("a press on the field is reported");
    assert!(
        !typed_after.after_key,
        "typing that follows a press is the router's, after the caret has moved"
    );
}

/// A bound field's editor restores the *binding's* caret, not the one its last
/// visit left behind.
///
/// A bound field's editor id is derived from its label, so it outlives the
/// dialog that drew it. Seeding a fresh editor state on the first draw is
/// therefore not enough: a dialog reopened with its text selected - `/rename`
/// selects the whole title - would find the caret the previous visit left at the
/// end of the text and read *that* back into the binding, so the reopened
/// selection was lost and the first typed character appended instead of
/// replacing. The stored caret is synchronised from the binding on every frame
/// the editor does not hold the focus.
#[test]
fn test_material_text_field_bound_editor_takes_the_bindings_caret_back() {
    use codemason_app_core::input_field::InputField;
    use codemason_gui::material::text_field::{field_id, outlined_bound_field};

    let label = "Session name";
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(400.0, 160.0))
        .build_ui_state(
            move |ui, field: &mut InputField| {
                outlined_bound_field(ui, &palette, label, field, None, false, 0);
            },
            InputField::with_text("Old title"),
        );

    // The first visit edits the field, leaving the editor's own caret at the end
    // of the text it typed over.
    harness.run();
    let field = harness.get_by_label(label);
    field.focus();
    field.type_text("x");
    harness.run();
    assert_eq!(
        harness.state().text(),
        "Old titlex",
        "the first visit typed into the field"
    );

    // The second visit opens with the whole title selected, as `/rename` does,
    // and the reader clicks nothing: the editor still exists, with the caret the
    // first visit left at its end.
    harness
        .ctx
        .memory_mut(|m| m.surrender_focus(field_id(label)));
    harness.state_mut().select_all();
    harness.run();

    assert_eq!(
        harness.state().selection_anchor(),
        Some(0),
        "the reopened dialog still holds its whole-title selection"
    );
    let stored = egui::TextEdit::load_state(&harness.ctx, field_id(label))
        .and_then(|state| state.cursor.char_range())
        .map(|range| {
            let r = range.as_sorted_char_range();
            r.start.0..r.end.0
        });
    assert_eq!(
        stored,
        Some(0..10),
        "the editor draws the binding's selection, not the caret the last visit \
         left behind"
    );

    // And the selection the reopened dialog holds still replaces the title.
    harness.get_by_label(label).focus();
    harness.get_by_label(label).type_text("y");
    harness.run();
    assert_eq!(
        harness.state().text(),
        "y",
        "the reopened selection replaced the title instead of appending to it"
    );
}

/// Whether a stroked rect in the `error` colour was drawn this frame.
fn error_outline_drawn(
    output: &egui::FullOutput,
    palette: &codemason_gui::palette::Palette,
) -> bool {
    let error = codemason_gui::palette::rgb(palette.m3.error);
    output.shapes.iter().any(
        |clipped| matches!(&clipped.shape, egui::Shape::Rect(rect) if rect.stroke.color == error),
    )
}

#[test]
fn test_material_text_field_dense_field_is_compact_and_edits() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(300.0, 120.0))
        .build_ui_state(
            move |ui, text: &mut String| {
                let top = ui.cursor().top();
                outlined_dense_field(
                    ui,
                    &palette,
                    egui::Id::unique("hex"),
                    "Hex",
                    text,
                    80.0,
                    false,
                );
                let height = ui.cursor().top() - top - ui.spacing().item_spacing.y;
                assert!((height - DENSE_HEIGHT).abs() < 0.5, "height {height}");
            },
            String::new(),
        );
    harness.run();
    harness.get_by_label("Hex").click();
    harness.run();
    harness.get_by_label("Hex").type_text("#112233");
    harness.run();
    assert_eq!(harness.state(), "#112233");
    assert!(!error_outline_drawn(harness.output(), &palette));
}

#[test]
fn test_material_text_field_dense_field_outlines_an_error_in_the_error_role() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(300.0, 120.0))
        .build_ui_state(
            move |ui, text: &mut String| {
                outlined_dense_field(
                    ui,
                    &palette,
                    egui::Id::unique("hex"),
                    "Hex",
                    text,
                    80.0,
                    true,
                );
            },
            "zz".to_string(),
        );
    harness.run();
    assert!(error_outline_drawn(harness.output(), &palette));
}

/// The position the last frame painted the galley `text` at, if it did.
fn painted_at(output: &egui::FullOutput, text: &str) -> Option<egui::Pos2> {
    output
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(shape) if shape.galley.job.text == text => Some(shape.pos),
            _ => None,
        })
}

#[test]
fn test_material_text_area_takes_multiline_text_and_keeps_its_height() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(400.0, 260.0))
        .build_ui_state(
            move |ui, text: &mut String| {
                let top = ui.cursor().top();
                outlined_text_area(
                    ui,
                    &palette,
                    egui::Id::unique("memory content"),
                    "Content",
                    text,
                    160.0,
                    None,
                    false,
                );
                let height = ui.cursor().top() - top - ui.spacing().item_spacing.y;
                assert!((height - 160.0).abs() < 0.5, "height {height}");
            },
            String::new(),
        );
    harness.run();
    // An empty area that nobody has focused still floats its label in the top
    // border, where the first line of text will start, rather than resting
    // centred in the box: a multi-line field's label never sits on the text.
    let label = painted_at(harness.output(), "Content").expect("the label is painted");
    assert!(
        label.y < harness.get_by_label("Content").rect().top(),
        "the label does not float above the text: label at {label:?}"
    );
    // And it edits: the text is the editor's, not a picture of it.
    harness.get_by_label("Content").focus();
    harness.get_by_label("Content").type_text("first line");
    harness.run();
    assert_eq!(harness.state(), "first line");
}

#[test]
fn test_material_text_area_padding_click_focuses_the_editor() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(400.0, 260.0))
        .build_ui_state(
            move |ui, text: &mut String| {
                outlined_text_area(
                    ui,
                    &palette,
                    egui::Id::unique("memory content"),
                    "Content",
                    text,
                    160.0,
                    None,
                    false,
                );
            },
            String::new(),
        );
    harness.run();
    let editor = harness.get_by_label("Content").rect();
    // Inside the outline, left of the editor itself.
    let pos = egui::pos2(editor.left() - 8.0, editor.center().y);
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run();
    }
    harness.get_by_label("Content").type_text("typed");
    harness.run();
    assert_eq!(
        harness.state(),
        "typed",
        "a click on the area's padding puts the caret in it"
    );
}

/// R-36: a placeholder field shows its placeholder while it is focused and
/// empty, and not while it holds text.
#[test]
fn test_material_text_field_placeholder_shows_while_focused_and_empty() {
    let palette = support_material::palette();
    let id = egui::Id::unique("placeholder-field");
    let mut text = String::new();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(300.0, 120.0))
        .build_ui(move |ui| {
            codemason_gui::material::text_field::outlined_text_field_placeholder(
                ui, &palette, id, "Max", &mut text, "20", None, false,
            );
        });
    harness.get_by_label("Max").click();
    harness.run();
    assert_eq!(
        harness.get_by_label("Max").accesskit_node().placeholder(),
        Some("20")
    );
}

/// The copied text of the harness's last frame.
fn copied_of<S>(harness: &egui_kittest::Harness<'_, S>) -> Vec<String> {
    harness
        .output()
        .platform_output
        .commands
        .iter()
        .filter_map(|command| match command {
            egui::OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn test_material_text_area_menu_copies_the_selection() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(400.0, 260.0))
        .build_ui_state(
            move |ui, text: &mut String| {
                outlined_text_area(
                    ui,
                    &palette,
                    egui::Id::unique("memory content"),
                    "Content",
                    text,
                    160.0,
                    None,
                    false,
                );
            },
            String::new(),
        );
    harness.run();
    harness.get_by_label("Content").focus();
    harness.get_by_label("Content").type_text("one two");
    harness.run();
    for _ in 0..3 {
        harness.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::ArrowLeft);
    }
    harness.run();
    harness.get_by_label("Content").click_secondary();
    harness.run();
    harness
        .get_by_role_and_label(Role::MenuItem, "Copy")
        .click();
    harness.step();
    assert_eq!(copied_of(&harness), ["two"]);
}

#[test]
fn test_material_secret_field_menu_refuses_cut_and_copy() {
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
    harness.run();
    harness.get_by_label("Answer").focus();
    harness.get_by_label("Answer").type_text("secret");
    harness.run();
    harness.key_press_modifiers(
        egui::Modifiers::CTRL | egui::Modifiers::COMMAND,
        egui::Key::A,
    );
    harness.run();
    harness.get_by_label("Answer").click_secondary();
    harness.run();
    for item in ["Cut", "Copy"] {
        assert!(
            harness
                .get_by_role_and_label(Role::MenuItem, item)
                .accesskit_node()
                .is_disabled(),
            "{item} is refused in a masked field"
        );
    }
    assert!(
        !harness
            .get_by_role_and_label(Role::MenuItem, "Paste")
            .accesskit_node()
            .is_disabled(),
        "Paste stays available in a masked field"
    );
}

/// Draw `field` with the text "level" in it and say how far the middle of its
/// line is below the middle of its outline, in points.
fn text_offset(field: impl FnMut(&mut egui::Ui, &mut String) + 'static) -> f32 {
    let mut harness = support_material::builder()
        .with_size(egui::vec2(400.0, 160.0))
        .build_ui_state(field, "level".to_string());
    harness.run();
    let (mut text, mut outline) = (None, egui::Rect::NOTHING);
    for clipped in &harness.output().shapes {
        match &clipped.shape {
            egui::Shape::Text(shape) if shape.galley.text() == "level" => {
                text = Some(shape.galley.rect.translate(shape.pos.to_vec2()));
            }
            egui::Shape::Rect(shape) if shape.stroke.width > 0.0 => outline = shape.rect,
            _ => {}
        }
    }
    text.expect("the text is drawn").center().y - outline.center().y
}

/// The text of every kind of outlined field sits in the middle of its box, and
/// so on one line with the text of a field or a dropdown beside it.
#[test]
fn test_material_text_field_text_is_level_with_its_box() {
    let palette = support_material::palette();
    let id = || egui::Id::unique("field");
    let offsets = [
        (
            "plain",
            text_offset(move |ui, text| {
                outlined_text_field(ui, &palette, "Name", text, None, false);
            }),
        ),
        (
            "area of one line",
            text_offset(move |ui, text| {
                outlined_text_area(ui, &palette, id(), "Name", text, HEIGHT, None, false);
            }),
        ),
        (
            "value",
            text_offset(move |ui, text| {
                outlined_value(ui, &palette, "Name", text, false, None, false, None);
            }),
        ),
        (
            "bound",
            text_offset(move |ui, text| {
                let mut field = codemason_app_core::input_field::InputField::default();
                field.set_text(text.as_str(), 0);
                outlined_bound_field(ui, &palette, "Name", &mut field, None, false, 0);
            }),
        ),
        (
            "dense",
            text_offset(move |ui, text| {
                outlined_dense_field(ui, &palette, id(), "Name", text, 120.0, false);
            }),
        ),
    ];
    for (kind, offset) in offsets {
        assert!(offset.abs() <= 0.75, "{kind}: {offsets:?}");
    }
}

/// How opaque `shape` is drawn at `at`, from 0 to 255, on a screen with `scale`
/// pixels to a point. The shape is made into triangles as the window does it.
fn opacity_at(ctx: &egui::Context, shape: &egui::Shape, at: egui::Pos2, scale: f32) -> f32 {
    let clipped = egui::epaint::ClippedShape::new(egui::Rect::EVERYTHING, shape.clone());
    let mut most = 0.0_f32;
    for primitive in ctx.tessellate(vec![clipped], scale) {
        let egui::epaint::Primitive::Mesh(mesh) = primitive.primitive else {
            continue;
        };
        for corners in mesh.indices.chunks(3) {
            let [a, b, c] = [0, 1, 2].map(|i| mesh.vertices[corners[i] as usize]);
            let area = (b.pos - a.pos).rot90().dot(c.pos - a.pos);
            let of_b = (at - a.pos).rot90().dot(c.pos - a.pos) / area;
            let of_c = (b.pos - a.pos).rot90().dot(at - a.pos) / area;
            let of_a = 1.0 - of_b - of_c;
            if of_a >= 0.0 && of_b >= 0.0 && of_c >= 0.0 {
                let alpha = |corner: egui::epaint::Vertex| f32::from(corner.color.a());
                let parts = [of_a * alpha(a), of_b * alpha(b), of_c * alpha(c)];
                most = most.max(parts.iter().sum());
            }
        }
    }
    most
}

/// The label sits in a gap of the outline. At a zoom such as 150 % the outline
/// covers part of one more row of pixels, which must not run through the label.
#[test]
fn test_material_text_field_outline_never_crosses_the_label() {
    let palette = support_material::palette();
    for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 2.5] {
        for offset in [0.0, 0.3, 0.5, 0.8] {
            let mut harness = support_material::builder()
                .with_size(egui::vec2(400.0, 200.0))
                .with_pixels_per_point(scale)
                .build_ui(move |ui| {
                    ui.add_space(20.0 + offset);
                    let mut text = "notes".to_string();
                    outlined_text_field(ui, &palette, "Session name", &mut text, None, false);
                    ui.add_space(20.0);
                    let id = egui::Id::unique("fruit");
                    select(ui, &palette, id, "Fruit", &["Apple"], &mut 0);
                });
            harness.run();
            let background = harness.ctx.global_style().visuals.panel_fill;
            let shapes = harness.output().shapes.iter().map(|it| &it.shape);
            let rects = shapes.filter_map(|shape| match shape {
                egui::Shape::Rect(rect) => Some((shape, rect)),
                _ => None,
            });
            let (outlines, others): (Vec<_>, Vec<_>) =
                rects.partition(|(_, it)| it.stroke.width > 0.0 && it.rect.height() > 40.0);
            let is_gap = |it: &egui::epaint::RectShape| {
                it.fill == background && it.rect.height() < 10.0 && it.rect.width() < 200.0
            };
            let gaps: Vec<_> = others.into_iter().filter(|(_, it)| is_gap(it)).collect();
            assert_eq!(
                (outlines.len(), gaps.len()),
                (2, 2),
                "one of each per field"
            );
            for ((outline, field), (gap, strip)) in outlines.into_iter().zip(gaps) {
                let first = ((field.rect.top() - 5.0) * scale).floor();
                for row in 0..20_u8 {
                    let y = (first + f32::from(row) + 0.5) / scale;
                    let at = egui::pos2(strip.rect.center().x, y);
                    let is_drawn = opacity_at(&harness.ctx, outline, at, scale) >= 1.0;
                    let hidden = opacity_at(&harness.ctx, gap, at, scale);
                    assert!(
                        !is_drawn || hidden > 254.0,
                        "scale {scale}, offset {offset}: the outline shows at {y}, hidden {hidden}"
                    );
                }
            }
        }
    }
}
