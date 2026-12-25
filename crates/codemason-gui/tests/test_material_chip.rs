//! Tests for `codemason_gui::material::chip`: size, and a filter chip's
//! state and clicks.

#[path = "support_material.rs"]
mod support_material;

use codemason_gui::icons::Icon;
use codemason_gui::material::chip::{
    ChipKind, DENSE_HEIGHT, HEIGHT, chip, chip_dense, chip_dense_capped, chip_dense_tinted,
    chip_dense_width, filter_chip_capped,
};
use egui_kittest::kittest::{NodeT, Queryable};

#[test]
fn test_material_chip_filter_toggles_and_reports_state() {
    let palette = support_material::palette();
    let mut harness = support_material::builder().build_ui_state(
        move |ui, selected: &mut bool| {
            let kind = ChipKind::Filter {
                selected: *selected,
            };
            if chip(ui, &palette, kind, None, "Errors only").clicked() {
                *selected = !*selected;
            }
            chip(ui, &palette, ChipKind::Assist, None, "Search");
        },
        false,
    );
    for label in ["Errors only", "Search"] {
        let rect = harness.get_by_label(label).rect();
        assert!((rect.height() - HEIGHT).abs() < 0.5, "{label}");
    }
    harness.get_by_label("Errors only").click();
    harness.run();
    assert!(*harness.state());
    assert_eq!(
        harness
            .get_by_label("Errors only")
            .accesskit_node()
            .toggled(),
        Some(egui::accesskit::Toggled::True)
    );
}

#[test]
fn test_material_chip_dense_status_is_short_and_reports_state() {
    let palette = support_material::palette();
    let mut harness = support_material::builder().build_ui_state(
        move |ui, selected: &mut bool| {
            let kind = ChipKind::Status {
                on: *selected,
                caution: true,
            };
            if chip_dense(ui, &palette, kind, None, "YOLO").clicked() {
                *selected = !*selected;
            }
        },
        true,
    );
    let rect = harness.get_by_label("YOLO").rect();
    assert!((rect.height() - DENSE_HEIGHT).abs() < 0.5);
    assert_eq!(
        harness.get_by_label("YOLO").accesskit_node().toggled(),
        Some(egui::accesskit::Toggled::True)
    );
    harness.get_by_label("YOLO").click();
    harness.run();
    assert!(!*harness.state());
}

#[test]
fn test_material_chip_status_keeps_its_width_on_and_off() {
    let palette = support_material::palette();
    let mut harness = support_material::builder().build_ui_state(
        move |ui, on: &mut bool| {
            let kind = ChipKind::Status {
                on: *on,
                caution: false,
            };
            if chip_dense(ui, &palette, kind, None, "GCF").clicked() {
                *on = !*on;
            }
        },
        false,
    );
    // The cross (off) and the check (on) take the same room.
    let off = harness.get_by_label("GCF").rect().width();
    harness.get_by_label("GCF").click();
    harness.run();
    assert!(*harness.state());
    let on = harness.get_by_label("GCF").rect().width();
    assert!((on - off).abs() < 0.5, "off {off} on {on}");
}

#[test]
fn test_material_chip_dense_never_takes_the_keyboard_focus() {
    // A focused status-bar control would share Enter with the prompt.
    let palette = support_material::palette();
    let mut harness = support_material::builder().build_ui_state(
        move |ui, clicks: &mut u32| {
            let kind = ChipKind::Status {
                on: false,
                caution: false,
            };
            if chip_dense(ui, &palette, kind, None, "GCF").clicked() {
                *clicks += 1;
            }
        },
        0,
    );
    harness.get_by_label("GCF").click();
    harness.run();
    assert_eq!(*harness.state(), 1, "the click still lands");
    assert!(harness.ctx.memory(|m| m.focused()).is_none());
}

#[test]
fn test_material_chip_capped_dense_chip_fits_the_room_it_is_given() {
    // A row that must not reflow sizes a chip's slot with `chip_dense_width`
    // and draws it with `chip_dense_capped`, so the two must agree: a chip
    // measured wider than it draws leaves a gap, and one that draws wider than
    // it was capped overflows the row it was cut for.
    let palette = support_material::palette();
    let sample = "Auto-fix: 12 watched, 4 paused";
    let long = "Auto-fix: CI failed on the review-thread check of pull request 12345 \
                after three attempts";
    let measured = std::sync::Arc::new(std::sync::Mutex::new(0.0));
    let room = std::sync::Arc::clone(&measured);
    let harness = support_material::builder()
        .with_size(egui::vec2(800.0, 120.0))
        .build_ui(move |ui| {
            let width = chip_dense_width(ui, ChipKind::Assist, Some(Icon::Autofix), sample);
            *room.lock().expect("recording") = width;
            // The widest line the slot was measured for fits it exactly.
            let chip = chip_dense_capped(
                ui,
                &palette,
                ChipKind::Assist,
                Some(Icon::Autofix),
                sample,
                width,
            );
            assert!(
                (chip.rect.width() - width).abs() < 0.5,
                "the measured width {width} is the width it draws: {:?}",
                chip.rect
            );
            // A line longer than the slot is cut to it, and keeps its whole
            // text as its accessible name.
            let cut = chip_dense_capped(
                ui,
                &palette,
                ChipKind::Assist,
                Some(Icon::Autofix),
                long,
                width,
            );
            assert!(
                cut.rect.width() <= width + 0.5,
                "a longer line is cut to the slot {width}: {:?}",
                cut.rect
            );
            assert!(
                (cut.rect.height() - DENSE_HEIGHT).abs() < 0.5,
                "a capped chip is still a dense chip: {:?}",
                cut.rect
            );
        });
    let width = *measured.lock().expect("recorded");
    assert!(width > 0.0, "the sample was measured");
    // The whole label is what a screen reader hears, however much of it fits.
    harness.get_by_label(long);
}

#[test]
fn test_material_chip_dense_tinted_keeps_the_dense_height_and_its_label() {
    let palette = support_material::palette();
    let tint = egui::Color32::from_rgb(200, 30, 40);
    let harness = support_material::builder().build_ui(move |ui| {
        chip_dense_tinted(ui, &palette, ChipKind::Assist, None, "deferred", tint);
    });
    let rect = harness.get_by_label("deferred").rect();
    assert!((rect.height() - DENSE_HEIGHT).abs() < 0.5);
}

/// A filter chip is as wide as its label until it meets its cap. One that is cut keeps
/// its whole name, and shows it to the pointer.
#[test]
fn test_material_chip_capped_filter_chip_shows_its_whole_label_on_hover() {
    let palette = support_material::palette();
    let long = "a label that is much longer than the chip may be wide";
    let mut harness = support_material::builder()
        .with_size(egui::vec2(800.0, 200.0))
        .build_ui(move |ui| {
            chip(
                ui,
                &palette,
                ChipKind::Filter { selected: true },
                None,
                "plain",
            );
            filter_chip_capped(ui, &palette, true, "short", 160.0);
            filter_chip_capped(ui, &palette, false, long, 160.0);
        });
    let chips = |harness: &egui_kittest::Harness<'_>, label: &str| {
        harness.query_all_by_label(label).count()
    };
    let plain = harness.get_by_label("plain").rect();
    let short = harness.get_by_label("short").rect();
    assert!(short.width() < 160.0 && (short.height() - plain.height()).abs() < 0.1);
    let cut = harness.get_by_label(long).rect();
    // The cut is after a whole letter.
    assert!((140.0..=160.0).contains(&cut.width()), "{cut:?}");
    for (label, shown) in [("short", 1), (long, 2)] {
        harness.get_by_label(label).hover();
        harness.run();
        harness.run_steps(60);
        assert_eq!(chips(&harness, label), shown, "{label}");
    }
}
