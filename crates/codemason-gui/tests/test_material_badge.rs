//! Tests for `codemason_gui::material::badge`: size, accessible label and
//! the contrast of every tone in every built-in theme.

#[path = "support_material.rs"]
mod support_material;

use codemason_app_core::theme_tokens::ThemeCatalog;
use codemason_gui::material::badge::{
    BadgeTone, HEIGHT, badge, badge_at, badge_colours, badge_size,
};
use codemason_gui::palette::Palette;
use codemason_gui::theme::{AA_CONTRAST, contrast_ratio};
use egui_kittest::kittest::Queryable;

const TONES: [BadgeTone; 8] = [
    BadgeTone::Success,
    BadgeTone::Progress,
    BadgeTone::Primary,
    BadgeTone::Secondary,
    BadgeTone::Tertiary,
    BadgeTone::TertiarySolid,
    BadgeTone::Error,
    BadgeTone::Neutral,
];

#[test]
fn test_material_badge_has_label_and_height() {
    let palette = support_material::palette();
    let harness = support_material::builder().build_ui(move |ui| {
        badge(ui, &palette, BadgeTone::Success, "Installed");
    });
    let rect = harness.get_by_label("Installed").rect();
    assert!((rect.height() - HEIGHT).abs() < 0.5, "{rect:?}");
}

#[test]
fn test_material_badge_has_label_and_contrast() {
    let catalog = ThemeCatalog::builtin();
    for name in catalog.names() {
        let palette = Palette::from_tokens(&catalog.get(name).expect("listed theme"));
        for tone in TONES {
            let (fill, text) = badge_colours(&palette, tone);
            let ratio = contrast_ratio(text, fill);
            assert!(ratio >= AA_CONTRAST, "{name} {tone:?} {ratio:.2}");
        }
    }
}

#[test]
fn test_material_badge_at_paints_a_badge_of_the_size_it_reports() {
    // A card that lays its own row out measures a badge with `badge_size` and
    // paints it with `badge_at`, so the two must agree, and the painted badge
    // must be the badge a framed ui would have drawn.
    let palette = support_material::palette();
    let painted = std::sync::Arc::new(std::sync::Mutex::new(None));
    let recorded = std::sync::Arc::clone(&painted);
    let harness = support_material::builder().build_ui(move |ui| {
        let right = 200.0;
        let centre_y = 40.0;
        let rect = badge_at(
            ui,
            &palette,
            BadgeTone::Success,
            "Installed",
            right,
            centre_y,
        );
        *recorded.lock().expect("recording") = Some((rect, badge_size(ui, "Installed")));
    });
    let (rect, size) = painted.lock().expect("recorded").expect("drawn");
    assert!((rect.width() - size.x).abs() < 0.5, "{rect:?} {size:?}");
    assert!((rect.height() - HEIGHT).abs() < 0.5, "{rect:?}");
    assert!((rect.right() - 200.0).abs() < 0.5, "{rect:?}");
    assert!(
        (rect.center().y - 40.0).abs() < 0.5,
        "vertically centred on the caller's line: {rect:?}"
    );
    let galley = harness
        .output()
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) => Some(text.galley.job.text.clone()),
            _ => None,
        })
        .any(|text| text == "Installed");
    assert!(galley, "the badge's label is painted");
}

/// How far `colour` is towards green: its green over the higher of the others.
fn greener(colour: egui::Color32) -> i32 {
    i32::from(colour.g()) - i32::from(colour.r().max(colour.b()))
}

/// "Complete" in the pink of a light theme's tertiary role looked like an error.
#[test]
fn test_a_success_badge_is_green_in_the_light_and_the_dark_theme() {
    let catalog = ThemeCatalog::builtin();
    for name in ["document-light", "document-dark"] {
        let palette = Palette::from_tokens(&catalog.get(name).expect("built-in"));
        let (success, _) = badge_colours(&palette, BadgeTone::Success);
        assert!(greener(success) > 0, "{name}: {success:?}");
        for tone in TONES.into_iter().filter(|tone| *tone != BadgeTone::Success) {
            let (other, _) = badge_colours(&palette, tone);
            assert_ne!(success, other, "{name}: {tone:?}");
        }
    }
}
