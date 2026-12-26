//! Tests for `codemason_gui::material::list`: an item's height for one and
//! two lines, its accessible name and selected state, and its clicks.

// Layout values are compared exactly on purpose: the drawing is
// deterministic, and a tolerance would hide an off-by-a-fraction drift.
#![allow(clippy::float_cmp)]

#[path = "support_material.rs"]
mod support_material;

use codemason_gui::material::list::{
    DENSE_HEIGHT, ListColors, ONE_LINE_HEIGHT, ROOMY_HEIGHT, TABLE_INDENT, TWO_LINE_HEIGHT,
    TableOption, dense_detail_item, dense_group_heading, dense_item_option, dense_table_option,
    list_item, list_item_inked, table_lead_width,
};
use egui::accesskit::Role;
use egui_kittest::kittest::{NodeT, Queryable};

/// The painted text shapes of the last frame, as `(text, colour)`.
fn painted_texts(output: &egui::FullOutput) -> Vec<(String, egui::Color32)> {
    output
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) => Some((text.galley.job.text.clone(), text.fallback_color)),
            _ => None,
        })
        .collect()
}

/// The colour the last frame painted `text` in.
fn painted_colour(output: &egui::FullOutput, text: &str) -> egui::Color32 {
    painted_texts(output)
        .into_iter()
        .find(|(painted, _)| painted == text)
        .unwrap_or_else(|| panic!("{text} was not painted"))
        .1
}

/// The x the last frame painted `text` at.
fn painted_x(output: &egui::FullOutput, text: &str) -> f32 {
    output
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(shape) if shape.galley.job.text == text => Some(shape.pos.x),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{text} was not painted"))
}

#[test]
fn test_material_list_item_selected_row_takes_the_on_secondary_container_ink() {
    // A selected row sits on `secondary_container`, so both its lines take
    // `on_secondary_container`: `on_surface` and `on_surface_variant` are only
    // checked against the `surface` roles and fall below AA on that fill in
    // several themes. The ordinary row keeps them.
    let palette = support_material::palette();
    let harness = support_material::builder()
        .with_size(egui::vec2(400.0, 200.0))
        .build_ui(move |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            list_item(ui, &palette, "glm-5.2", Some("plain"), Some("1M"), false);
            list_item(ui, &palette, "GPT-4o", Some("picked"), Some("2M"), true);
        });
    let selected_ink = codemason_gui::palette::rgb(palette.m3.on_secondary_container);
    let plain_ink = codemason_gui::palette::rgb(palette.m3.on_surface);
    let plain_variant = codemason_gui::palette::rgb(palette.m3.on_surface_variant);
    // The selected row's headline, second line and trailing text.
    for text in ["GPT-4o", "picked", "2M"] {
        assert_eq!(
            painted_colour(harness.output(), text),
            selected_ink,
            "a selected row's {text} takes on_secondary_container"
        );
    }
    // The ordinary row keeps the roles an item on the surface takes.
    assert_eq!(painted_colour(harness.output(), "glm-5.2"), plain_ink);
    for text in ["plain", "1M"] {
        assert_eq!(painted_colour(harness.output(), text), plain_variant);
    }
}

#[test]
fn test_material_list_colors_for_state_follows_the_selection() {
    let palette = support_material::palette();
    let plain = ListColors::for_state(&palette, false);
    assert_eq!(
        plain.content,
        codemason_gui::palette::rgb(palette.m3.on_surface)
    );
    assert_eq!(
        plain.variant,
        codemason_gui::palette::rgb(palette.m3.on_surface_variant)
    );
    let picked = ListColors::for_state(&palette, true);
    let expected = codemason_gui::palette::rgb(palette.m3.on_secondary_container);
    assert_eq!(picked.content, expected);
    assert_eq!(
        picked.variant, expected,
        "the second line takes the same ink as the headline on a selected row"
    );
    assert_eq!(
        picked.selected_fill,
        Some(codemason_gui::palette::rgb(palette.m3.secondary_container))
    );
}

#[test]
fn test_material_list_inked_item_paints_the_ink_it_is_given() {
    // A list item on a surface whose fill is not one of the `surface` roles - a
    // tooltip card's `inverse_surface` - is drawn in the caller's ink instead.
    let palette = support_material::palette();
    let ink = ListColors {
        content: egui::Color32::from_rgb(10, 20, 30),
        variant: egui::Color32::from_rgb(40, 50, 60),
        selected_fill: None,
    };
    let harness = support_material::builder()
        .with_size(egui::vec2(400.0, 200.0))
        .build_ui(move |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            list_item_inked(
                ui,
                &palette,
                "request 1",
                Some("merged"),
                Some("30 added"),
                false,
                ink,
                |_| (),
            );
        });
    assert_eq!(painted_colour(harness.output(), "request 1"), ink.content);
    for text in ["merged", "30 added"] {
        assert_eq!(painted_colour(harness.output(), text), ink.variant);
    }
}

#[test]
fn test_material_list_item_heights_and_selected_state() {
    let palette = support_material::palette();
    let harness = support_material::builder()
        .with_size(egui::vec2(400.0, 200.0))
        .build_ui(move |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let one = list_item(ui, &palette, "glm-5.2", None, Some("1M  Free"), false);
            let two = list_item(ui, &palette, "GPT-4o", Some("gpt-4o"), None, true);
            assert!((one.rect.height() - ONE_LINE_HEIGHT).abs() < 0.5);
            assert!((two.rect.height() - TWO_LINE_HEIGHT).abs() < 0.5);
        });
    let selected = harness.get_by_role_and_label(Role::ListItem, "GPT-4o");
    assert_eq!(selected.accesskit_node().is_selected(), Some(true));
    // The painted second line and trailing text reach screen readers.
    assert_eq!(
        selected.accesskit_node().description().as_deref(),
        Some("gpt-4o")
    );
    let plain_item = harness.get_by_role_and_label(Role::ListItem, "glm-5.2");
    assert_eq!(
        plain_item.accesskit_node().description().as_deref(),
        Some("1M  Free")
    );
    let plain = harness.get_by_role_and_label(Role::ListItem, "glm-5.2");
    assert_ne!(plain.accesskit_node().is_selected(), Some(true));
}

#[test]
fn test_material_list_item_reports_a_click() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(400.0, 100.0))
        .build_ui_state(
            move |ui, clicks: &mut u32| {
                if list_item(ui, &palette, "Kimi K2", None, None, false).clicked() {
                    *clicks += 1;
                }
            },
            0,
        );
    harness.get_by_label("Kimi K2").click();
    harness.run();
    assert_eq!(*harness.state(), 1);
}

#[test]
fn test_material_dense_item_option_is_the_list_boxes_selected_row() {
    let palette = support_material::palette();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(320.0, 240.0))
        .build_ui_state(
            move |ui, chosen: &mut Option<usize>| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let rows = ["src/main.rs", "src/panel.rs", "src/prompt.rs"];
                let list = ui.vertical(|ui| {
                    for (i, row) in rows.iter().enumerate() {
                        if dense_item_option(ui, &palette, 0.0, row, i == 1).clicked() {
                            *chosen = Some(i);
                        }
                    }
                });
                list.response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::ListBox, true, "Mention completions")
                });
            },
            None,
        );
    // The rows are the list box's options, one row high each.
    harness.get_by_role_and_label(Role::ListBox, "Mention completions");
    for row in ["src/main.rs", "src/panel.rs", "src/prompt.rs"] {
        let option = harness.get_by_role_and_label(Role::ListBoxOption, row);
        assert!((option.rect().height() - DENSE_HEIGHT).abs() < 0.5);
    }
    // The highlighted row is the selected option; the others are not.
    let selected = harness.get_by_role_and_label(Role::ListBoxOption, "src/panel.rs");
    assert_eq!(selected.accesskit_node().is_selected(), Some(true));
    let plain = harness.get_by_role_and_label(Role::ListBoxOption, "src/main.rs");
    assert_eq!(plain.accesskit_node().is_selected(), Some(false));
    // A click reports which option was chosen.
    harness
        .get_by_role_and_label(Role::ListBoxOption, "src/prompt.rs")
        .click();
    harness.run();
    assert_eq!(*harness.state(), Some(2));
}

#[test]
fn test_material_dense_table_option_lines_its_columns_up() {
    // A table's rows are list-box options of one height, each with a lead
    // column of the width the table was given, so the second column starts at
    // the same x down the table however long a lead value is. The row's
    // accessible name carries both columns, and its clicks reach the caller.
    let palette = support_material::palette();
    let rows = [("/help", "Show available slash commands"), ("/x", "Short")];
    // The state is the chosen row and the column width the frame measured.
    let mut harness = support_material::builder()
        .with_size(egui::vec2(320.0, 160.0))
        .build_ui_state(
            move |ui, state: &mut (Option<usize>, f32)| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let lead_width = table_lead_width(
                    ui,
                    &rows.iter().map(|(lead, _)| *lead).collect::<Vec<_>>(),
                    100.0,
                );
                state.1 = lead_width;
                let list = ui.vertical(|ui| {
                    for (i, (lead, detail)) in rows.iter().enumerate() {
                        let option = TableOption {
                            lead,
                            detail,
                            lead_width,
                            selected: i == 0,
                            height: ROOMY_HEIGHT,
                        };
                        if dense_table_option(ui, &palette, TABLE_INDENT, &option).clicked() {
                            state.0 = Some(i);
                        }
                    }
                });
                list.response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::ListBox, true, "Slash commands")
                });
            },
            (None, 0.0),
        );
    // The first column is as wide as its widest value, and no wider than the
    // cap it was given.
    let lead_width = harness.state().1;
    assert!(
        lead_width > 0.0 && lead_width <= 100.0,
        "the column measures its widest trigger within the cap ({lead_width})"
    );
    let list = harness.get_by_role_and_label(Role::ListBox, "Slash commands");
    let long =
        list.get_by_role_and_label(Role::ListBoxOption, "/help  Show available slash commands");
    let short = list.get_by_role_and_label(Role::ListBoxOption, "/x  Short");
    for row in [&long, &short] {
        assert!(
            (row.rect().height() - ROOMY_HEIGHT).abs() < 0.5,
            "a table row is a roomy row"
        );
    }
    assert_eq!(long.accesskit_node().is_selected(), Some(true));
    assert_eq!(short.accesskit_node().is_selected(), Some(false));
    // Both rows paint their detail column at the same x: the table's rows are
    // laid out on one grid, not one after another's text.
    assert_eq!(
        painted_x(harness.output(), "Short"),
        painted_x(harness.output(), "Show available slash commands"),
        "the detail column starts at one x for every row"
    );
    short.click();
    harness.run();
    assert_eq!(harness.state().0, Some(1));
}

#[test]
fn test_material_dense_group_heading_is_one_row_high_with_its_label_and_ink() {
    let palette = support_material::palette();
    let heading = "git - 19 tools";
    let harness = support_material::builder()
        .with_size(egui::vec2(400.0, 200.0))
        .build_ui(move |ui| {
            dense_group_heading(ui, &palette, 16.0, heading);
        });
    let node = harness.get_by_role_and_label(Role::Label, heading);
    assert!(
        (node.rect().height() - DENSE_HEIGHT).abs() < 0.5,
        "the heading takes one dense row"
    );
    assert_eq!(
        painted_colour(harness.output(), heading),
        palette.text,
        "the heading uses the strong text colour"
    );
    assert!(
        (painted_x(harness.output(), heading) - node.rect().left() - 16.0).abs() < 0.5,
        "the heading is indented by the requested amount"
    );
}

#[test]
fn test_material_dense_detail_item_keeps_its_detail_beside_a_long_headline() {
    let palette = support_material::palette();
    let long = "a headline that is much too long for the row ".repeat(3);
    let long = long.trim().to_string();
    let headline = long.clone();
    let harness = support_material::builder()
        .with_size(egui::vec2(300.0, 200.0))
        .build_ui(move |ui| {
            dense_detail_item(ui, &palette, 8.0, &headline, "paused");
            dense_detail_item(ui, &palette, 8.0, "plain", "");
        });
    let name = format!("{long}  paused");
    let row = harness.get_by_role_and_label(Role::ListItem, &name);
    assert_eq!(row.rect().height(), DENSE_HEIGHT);
    harness.get_by_role_and_label(Role::ListItem, "plain");
    let ends = |text: &str| {
        let shapes = &harness.output().shapes;
        let found = shapes.iter().find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(shape) if shape.galley.job.text == text => {
                Some((shape.pos.x, shape.pos.x + shape.galley.size().x))
            }
            _ => None,
        });
        found.unwrap_or_else(|| panic!("{text} was not painted"))
    };
    let (headline, detail) = (ends(&long), ends("paused"));
    assert!(headline.1 <= detail.0, "{headline:?} runs into {detail:?}");
    assert!(detail.1 <= row.rect().right());
}
