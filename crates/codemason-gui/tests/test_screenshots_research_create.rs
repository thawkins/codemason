//! Pictures of the Create research dialog, for a person to review. See
//! `screenshots.rs` for how they are made and where they go.

use codemason_app_core::app::research_menu::CreateContext;
use codemason_gui::dialogs::research_create::{
    ALTERNATIVES_LABEL, CUSTOM_SPAN_LABEL, DETAILS_LABEL, NAME_LABEL, PROJECT_FILES_LABEL,
    PROPERTIES_LABEL, PUBLISHED_LABEL, TOPIC_LABEL, open, show_at,
};
use egui::accesskit::Role;
use egui::{Key, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use crate::screenshots::{NORMAL, SMALLEST, Theme, picture};

/// Picture the dialog as `state` after `steps`, in every theme at the normal
/// size and in the dark one at the smallest.
fn pictures(state: &str, steps: impl Fn(&mut Harness<'static>)) {
    for theme in Theme::ALL {
        shoot(&format!("create-{state}"), NORMAL, theme, &steps);
    }
    shoot(
        &format!("create-{state}-small"),
        SMALLEST,
        Theme::Dark,
        &steps,
    );
}

/// Picture the dialog once.
fn shoot(name: &str, size: Vec2, theme: Theme, steps: &impl Fn(&mut Harness<'static>)) {
    let now = "2026-12-22T12:00:00Z".parse().expect("a time");
    let mut opened = false;
    let draw = move |ui: &mut egui::Ui, palette: &codemason_gui::palette::Palette| {
        if !opened {
            opened = true;
            open(ui.ctx(), CreateContext::default());
        }
        let _ = show_at(ui.ctx(), palette, now);
    };
    let path = picture(14, name, size, theme, draw, steps);
    assert!(path.is_file(), "{}", path.display());
}

/// Click the widget labelled `label`, scrolling to it first.
fn click(harness: &mut Harness<'static>, label: &str) {
    harness.get_by_label(label).scroll_to_me();
    harness.run();
    harness.get_by_label(label).click();
    harness.run();
}

/// Type `text` into the field labelled `label`.
fn type_into(harness: &mut Harness<'static>, label: &str, text: &str) {
    click(harness, label);
    harness.get_by_label(label).type_text(text);
    harness.run();
}

/// Type `names` into the chip field labelled `label`.
fn add(harness: &mut Harness<'static>, label: &str, names: &str) {
    type_into(harness, label, names);
    harness.key_press(Key::Enter);
    harness.run();
}

/// Pick `span` from the Published dropdown.
fn publish(harness: &mut Harness<'static>, span: &str) {
    click(harness, PUBLISHED_LABEL);
    // The menu scrolls, and the last entry begins out of view.
    harness
        .get_by_role_and_label(Role::MenuItem, span)
        .scroll_to_me();
    harness.run();
    harness.get_by_role_and_label(Role::MenuItem, span).click();
    harness.run();
}

#[test]
fn test_picture_create_empty() {
    pictures("empty", |_| {});
}

#[test]
fn test_picture_create_report() {
    pictures("report", |harness| {
        type_into(
            harness,
            TOPIC_LABEL,
            "How heat pumps perform in cold climates",
        );
        publish(harness, "Last 6 months");
        click(harness, PROJECT_FILES_LABEL);
    });
}

/// A comparison before anything is typed, which must fit without scrolling.
#[test]
fn test_picture_create_comparison_empty() {
    for theme in [Theme::Dark, Theme::Light] {
        shoot("create-comparison-empty", NORMAL, theme, &|harness| {
            click(harness, "Comparison");
        });
    }
}

#[test]
fn test_picture_create_comparison() {
    pictures("comparison", |harness| {
        click(harness, "Comparison");
        type_into(
            harness,
            TOPIC_LABEL,
            "compare the top 5 small SUVs in the UK",
        );
        click(harness, "Deep");
        add(
            harness,
            ALTERNATIVES_LABEL,
            "Ford Puma, Nissan Juke, Kia Stonic",
        );
        add(harness, PROPERTIES_LABEL, "price, boot size, running cost");
        harness.get_by_label("Comparison").scroll_to_me();
        harness.run();
    });
}

#[test]
fn test_picture_create_comparison_options() {
    pictures("comparison-options", |harness| {
        click(harness, "Comparison");
        type_into(
            harness,
            TOPIC_LABEL,
            "compare the top 5 small SUVs in the UK",
        );
        add(
            harness,
            ALTERNATIVES_LABEL,
            "Ford Puma, Nissan Juke, Kia Stonic",
        );
        add(harness, PROPERTIES_LABEL, "price, boot size, running cost");
        harness.get_by_label(NAME_LABEL).scroll_to_me();
        harness.run();
    });
}

#[test]
fn test_picture_create_tracker() {
    pictures("tracker", |harness| {
        click(harness, "Tracker");
        type_into(
            harness,
            TOPIC_LABEL,
            "New electric kettles on sale in the UK",
        );
        publish(harness, "Last 30 days");
        add(harness, DETAILS_LABEL, "price, capacity");
    });
}

#[test]
fn test_picture_create_hint() {
    pictures("hint", |harness| {
        type_into(
            harness,
            TOPIC_LABEL,
            "compare the top 5 small SUVs in the UK",
        );
    });
}

#[test]
fn test_picture_create_custom_span() {
    pictures("custom-span", |harness| {
        type_into(
            harness,
            TOPIC_LABEL,
            "How heat pumps perform in cold climates",
        );
        publish(harness, "Custom");
        type_into(harness, CUSTOM_SPAN_LABEL, "45d");
    });
}

#[test]
fn test_picture_create_bad_span() {
    pictures("bad-span", |harness| {
        type_into(
            harness,
            TOPIC_LABEL,
            "How heat pumps perform in cold climates",
        );
        publish(harness, "Custom");
        type_into(harness, CUSTOM_SPAN_LABEL, "45x");
    });
}

#[test]
fn test_picture_create_too_many() {
    pictures("too-many", |harness| {
        click(harness, "Comparison");
        type_into(harness, TOPIC_LABEL, "electric kettles for a small kitchen");
        let names: Vec<String> = (1..=14).map(|n| format!("Kettle {n}")).collect();
        add(harness, ALTERNATIVES_LABEL, &names.join(", "));
    });
}
