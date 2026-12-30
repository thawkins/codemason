//! Tests for `codemason_gui::material::literal`: untrusted text is drawn whole, with
//! hidden characters written out, in a box as wide as its place.

#[path = "support_material.rs"]
mod support_material;

use codemason_gui::material::literal::{literal, literal_box};
use egui_kittest::kittest::Queryable;

#[test]
fn test_material_literal_draws_all_of_the_text_as_it_is() {
    let palette = support_material::palette();
    let text = format!("**x** [a](b)\u{202e} {}", "long-".repeat(60));
    let written = text.replace('\u{202e}', r"\u{202e}");
    let harness = support_material::builder()
        .with_size(egui::vec2(320.0, 600.0))
        .build_ui(move |ui| {
            ui.set_width(280.0);
            let first = literal(ui, &palette, &text);
            assert!((first.rect.width() - 280.0).abs() < 0.5, "{first:?}");
            let second = literal_box(ui, &palette, "written");
            assert!(second.rect.top() >= first.rect.bottom());
        });
    let shown = harness.get_by_label(&written).rect();
    assert!(shown.height() > 40.0 && shown.width() < 280.0, "{shown}");
    harness.get_by_label("written");
}
