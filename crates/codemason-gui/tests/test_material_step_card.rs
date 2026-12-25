//! Tests for `codemason_gui::material::step_card`: its accessible name and
//! state, the colours of every tone in every built-in theme, text that stays
//! inside the card, and pressing it by pointer and keyboard.

#[path = "support_material.rs"]
mod support_material;

use codemason_app_core::theme_tokens::ThemeCatalog;
use codemason_gui::icons::Icon;
use codemason_gui::material::step_card::{
    ROW_HEIGHT, SIZE, StepCard, StepTone, exit_port, exit_port_size, step_card, step_row,
    tone_colours,
};
use codemason_gui::palette::Palette;
use codemason_gui::theme::{AA_CONTRAST, contrast_ratio};
use egui::accesskit::Role;
use egui_kittest::kittest::{NodeT, Queryable};

const TONES: [StepTone; 6] = [
    StepTone::Idle,
    StepTone::Active,
    StepTone::Attention,
    StepTone::Good,
    StepTone::Bad,
    StepTone::Muted,
];

fn card(title: &str, selected: bool) -> StepCard<'_> {
    StepCard {
        title,
        kind: "check",
        state: "waiting",
        icon: Icon::Warning,
        tone: StepTone::Attention,
        selected,
    }
}

/// Where the tests put a card: away from the origin, so an offset taken from
/// the layout rather than from the rect shows.
fn place() -> egui::Rect {
    egui::Rect::from_min_size(egui::pos2(40.0, 30.0), SIZE)
}

/// Every painted text of a frame, with the rect its galley covers.
fn texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, egui::Rect, egui::Rect, usize)> {
    shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) => Some((
                text.galley.text().to_owned(),
                text.galley.rect.translate(text.pos.to_vec2()),
                clipped.clip_rect,
                text.galley.rows.len(),
            )),
            _ => None,
        })
        .collect()
}

#[test]
fn test_material_step_card_card_is_a_named_button() {
    for selected in [false, true] {
        let palette = support_material::palette();
        let harness = support_material::builder().build_ui(move |ui| {
            step_card(ui, &palette, place(), &card("review", selected));
        });
        let node = harness.get_by_label("review, check, waiting");
        assert_eq!(node.accesskit_node().role(), Role::Button);
        assert_eq!(node.accesskit_node().is_selected(), Some(selected));
        assert_eq!(node.rect(), place());
    }
}

#[test]
fn test_material_step_card_allocates_exactly_its_rect() {
    let palette = support_material::palette();
    let used = std::sync::Arc::new(std::sync::Mutex::new(None));
    let recorded = std::sync::Arc::clone(&used);
    let _harness = support_material::builder().build_ui(move |ui| {
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(place()));
        let response = step_card(&mut child, &palette, place(), &card("review", false));
        *recorded.lock().expect("recording") = Some((response.rect, child.min_rect()));
    });
    let (response, used) = used.lock().expect("recorded").expect("drawn");
    assert_eq!(response, place());
    assert_eq!(used, place());
}

#[test]
fn test_material_step_card_draws_the_state_and_icon_and_marks_selection() {
    let painted = |selected: bool| {
        let palette = support_material::palette();
        let harness = support_material::builder().build_ui(move |ui| {
            step_card(ui, &palette, place(), &card("review", selected));
        });
        let shapes = &harness.output().shapes;
        let strings: Vec<String> = texts(shapes).into_iter().map(|t| t.0).collect();
        for wanted in ["review", "check", "waiting", Icon::Warning.glyph()] {
            assert!(strings.iter().any(|s| s == wanted), "{wanted}: {strings:?}");
        }
        shapes
            .iter()
            .filter(|c| matches!(&c.shape, egui::Shape::Rect(r) if r.stroke.width >= 2.0))
            .count()
    };
    assert_eq!(painted(false), 0);
    assert_eq!(painted(true), 1, "a selected card has an outline");
}

#[test]
fn test_material_step_card_tones_differ_in_every_theme() {
    let catalog = ThemeCatalog::builtin();
    for name in catalog.names() {
        let palette = Palette::from_tokens(&catalog.get(name).expect("listed theme"));
        for tone in TONES {
            let (fill, text) = tone_colours(&palette, tone);
            let ratio = contrast_ratio(text, fill);
            assert!(ratio >= AA_CONTRAST, "{name} {tone:?} {ratio:.2}");
        }
        let apart = [
            StepTone::Idle,
            StepTone::Attention,
            StepTone::Good,
            StepTone::Bad,
        ];
        for (i, a) in apart.into_iter().enumerate() {
            for b in apart.into_iter().skip(i + 1) {
                assert_ne!(
                    tone_colours(&palette, a).0,
                    tone_colours(&palette, b).0,
                    "{name}: {a:?} and {b:?}"
                );
            }
        }
    }
}

#[test]
fn test_material_step_card_long_title_is_cut_inside_the_card() {
    let long = "review every file in the workspace ".repeat(200);
    for title in [long.as_str(), "first line\nsecond\r\nthird", ""] {
        let palette = support_material::palette();
        let owned = title.to_owned();
        let harness = support_material::builder().build_ui(move |ui| {
            step_card(ui, &palette, place(), &card(&owned, false));
        });
        for (text, rect, clip, rows) in texts(&harness.output().shapes) {
            assert!(place().contains_rect(rect), "{text:?} {rect:?}");
            assert!(place().contains_rect(clip), "{text:?} {clip:?}");
            assert_eq!(rows, 1, "{text:?}");
        }
        let name = format!("{title}, check, waiting");
        harness.get_by_label(&name);
    }
}

#[test]
fn test_material_step_card_click_and_enter_both_press_it() {
    let palette = support_material::palette();
    let mut harness = support_material::builder().build_ui_state(
        move |ui, presses: &mut u32| {
            if step_card(ui, &palette, place(), &card("review", false)).clicked() {
                *presses += 1;
            }
        },
        0,
    );
    let name = "review, check, waiting";
    harness.get_by_label(name).click();
    harness.run();
    assert_eq!(*harness.state(), 1, "a click presses the card");
    harness.get_by_label(name).focus();
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert_eq!(*harness.state(), 2, "Enter presses the focused card");
}

#[test]
fn test_material_step_card_row_is_a_named_option_that_takes_no_focus() {
    for selected in [false, true] {
        let palette = support_material::palette();
        let mut harness = support_material::builder().build_ui(move |ui| {
            step_row(ui, &palette, &card("review", selected));
        });
        let node = harness.get_by_label("review, check, waiting");
        assert_eq!(node.accesskit_node().role(), Role::ListBoxOption);
        assert_eq!(node.accesskit_node().is_selected(), Some(selected));
        assert_eq!(node.rect().height(), ROW_HEIGHT);
        // Its list box is the Tab stop.
        harness.key_press(egui::Key::Tab);
        harness.run_steps(2);
        assert_eq!(harness.ctx.memory(|m| m.focused()), None);
    }
}

#[test]
fn test_material_step_card_row_cuts_a_long_title_before_the_state() {
    let palette = support_material::palette();
    let long = "a very long step name\n".repeat(40);
    let harness = support_material::builder().build_ui(move |ui| {
        ui.set_max_width(220.0);
        step_row(ui, &palette, &card(&long, false));
    });
    let texts = texts(&harness.output().shapes);
    let find = |start: &str| {
        let found = texts.iter().find(|(text, ..)| text.starts_with(start));
        found.unwrap_or_else(|| panic!("{start} in {texts:?}"))
    };
    let (_, title, _, rows) = find("a very long");
    let (_, state, _, _) = find("waiting");
    assert_eq!(*rows, 1);
    assert!(title.right() < state.left(), "{title} runs into {state}");
}

#[test]
fn test_material_step_card_good_is_the_theme_success_colour() {
    let catalog = ThemeCatalog::builtin();
    for name in catalog.names() {
        let palette = Palette::from_tokens(&catalog.get(name).expect("listed theme"));
        let (fill, _) = tone_colours(&palette, StepTone::Good);
        assert_eq!(fill, palette.success_container, "{name}");
    }
}

#[test]
fn test_material_step_card_exit_port_shows_its_name() {
    let catalog = ThemeCatalog::builtin();
    for theme in ["document-light", "document-dark"] {
        let palette = Palette::from_tokens(&catalog.get(theme).expect("listed theme"));
        for exit in ["done", "contradicted"] {
            let mut harness = support_material::builder().build_ui(move |ui| {
                let size = exit_port_size(ui, exit);
                let rect = egui::Rect::from_min_size(place().min, size);
                let response = exit_port(ui, &palette, rect, exit);
                assert!(response.sense.senses_drag());
            });
            let name = format!("{exit}, exit");
            let port = harness.get_by_label(&name).rect();
            let texts = texts(&harness.output().shapes);
            let (_, text, ..) = texts.iter().find(|t| t.0 == exit).expect("its name");
            assert!(port.contains_rect(*text), "{exit}: {port} {text}");
            // It does nothing by keyboard, so it is no Tab stop.
            harness.key_press(egui::Key::Tab);
            harness.run_steps(2);
            assert_eq!(harness.ctx.memory(|m| m.focused()), None);
        }
    }
}
