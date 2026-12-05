//! Tests for `codemason_gui::material::strip`: a header's named facts keep one
//! line each, the caption gives way to the value it names, and a line that had
//! to be cut gives its whole text back on hover.

#[path = "support_material.rs"]
mod support_material;

use std::sync::{Arc, Mutex};

use codemason_gui::material::strip::{self, VALUE_MIN_WIDTH, Weight, caption_room};
use egui_kittest::kittest::Queryable;

/// Where the text `needle` was painted, in the last frame, and how many rows it
/// was laid out over.
fn painted(output: &egui::FullOutput, needle: &str) -> Vec<(egui::Rect, usize)> {
    output
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.job.text == needle => Some((
                text.galley.rect.translate(text.pos.to_vec2()),
                text.galley.rows.len(),
            )),
            _ => None,
        })
        .collect()
}

/// The strip the frame drew into, recorded from inside it.
fn strip_rect(
    harness: &egui_kittest::Harness<'static, Arc<Mutex<Option<egui::Rect>>>>,
) -> egui::Rect {
    (*harness.state().lock().expect("recording")).expect("the strip was drawn")
}

#[test]
fn test_material_strip_puts_its_caption_left_and_its_value_right() {
    let palette = support_material::palette();
    let drawn: Arc<Mutex<Option<egui::Rect>>> = Arc::new(Mutex::new(None));
    let harness = support_material::builder()
        .with_size(egui::vec2(400.0, 60.0))
        .build_ui_state(
            move |ui, drawn: &mut Arc<Mutex<Option<egui::Rect>>>| {
                ui.set_max_width(300.0);
                *drawn.lock().expect("recording") = Some(ui.max_rect());
                strip::strip(
                    ui,
                    &palette,
                    "Watcher",
                    "running, every 60s",
                    egui::Color32::from_rgb(0, 0, 0),
                );
            },
            drawn,
        );
    let rect = strip_rect(&harness);
    let caption = harness.get_by_label("Watcher").rect();
    let value = harness.get_by_label("running, every 60s").rect();
    assert!(
        caption.right() <= value.left(),
        "the caption {caption:?} stays clear of the value {value:?}"
    );
    assert!(
        (caption.center().y - value.center().y).abs() < 1.0,
        "the two are one line: {caption:?} {value:?}"
    );
    assert!(
        value.right() >= rect.right() - 0.5,
        "the value ends at the strip's right edge {rect:?}: {value:?}"
    );
    assert!(
        caption.left() <= rect.left() + 0.5,
        "the caption starts at the strip's left edge {rect:?}: {caption:?}"
    );
}

#[test]
fn test_material_strip_keeps_the_value_its_room_in_a_narrow_pane() {
    // The value is the fact; a caption that took the whole line would leave it
    // nothing. At a pane too narrow for both, each gets half.
    let palette = support_material::palette();
    let drawn: Arc<Mutex<Option<egui::Rect>>> = Arc::new(Mutex::new(None));
    let harness = support_material::builder()
        .with_size(egui::vec2(300.0, 60.0))
        .build_ui_state(
            move |ui, drawn: &mut Arc<Mutex<Option<egui::Rect>>>| {
                ui.set_max_width(120.0);
                *drawn.lock().expect("recording") = Some(ui.max_rect());
                strip::strip(
                    ui,
                    &palette,
                    "Last poll",
                    "12s ago - 2 watched, 1 triggered",
                    egui::Color32::from_rgb(0, 0, 0),
                );
            },
            drawn,
        );
    let rect = strip_rect(&harness);
    let value = harness
        .get_by_label("12s ago - 2 watched, 1 triggered")
        .rect();
    // The value's minimum is half the strip here, because a strip this narrow
    // cannot hold two full minima.
    let reserved = VALUE_MIN_WIDTH.min(120.0 / 2.0);
    assert!(
        value.width() >= reserved - 0.5,
        "the value keeps its {reserved} points rather than nothing: {value:?}"
    );
    assert!(
        value.right() <= rect.right() + 0.5,
        "the value is still inside the strip {rect:?}: {value:?}"
    );
    // The arithmetic the layout uses is the component's own.
    assert!((caption_room(120.0, 8.0) - 52.0).abs() < 0.001);
}

#[test]
fn test_material_strip_line_is_one_line_and_gives_its_text_back_on_hover() {
    // A section heading never wraps: a long one is cut at the pane's edge, and
    // the hover is where the rest of it lives.
    let palette = support_material::palette();
    let long = "a project whose name is much wider than the pane it is listed in";
    let mut harness = support_material::builder()
        .with_size(egui::vec2(300.0, 60.0))
        .build_ui(move |ui| {
            ui.set_max_width(180.0);
            strip::line(
                ui,
                &palette,
                long,
                codemason_gui::metrics::text_size::BODY,
                egui::Color32::from_rgb(0, 0, 0),
                Weight::Strong,
            );
        });
    let heading = harness.get_by_label(long).rect();
    assert!(
        heading.width() <= 180.5,
        "the heading is cut to the pane's width: {heading:?}"
    );
    let at_rest = painted(harness.output(), long);
    assert_eq!(
        at_rest.len(),
        1,
        "the heading is painted once, not wrapped into several labels"
    );
    let (cut, rows) = at_rest[0];
    assert_eq!(
        rows, 1,
        "the heading is one line, not wrapped over {rows} rows"
    );
    assert!(
        cut.width() <= 180.5,
        "the line is cut to the pane's width: {cut:?}"
    );
    harness.hover_at(heading.center());
    harness.run();
    assert!(
        painted(harness.output(), long)
            .iter()
            .any(|(rect, _)| rect.width() > cut.width() + 1.0),
        "hovering the cut line gives its whole text back, wider than the \
         {cut:?} it was cut to"
    );
}

#[test]
fn test_material_strip_paragraph_wraps_what_it_is_given() {
    // A pane's own explanation is not a fact on a line: it takes the room it
    // needs over as many lines as it takes.
    let text = "No pull or merge request is watched, so there is nothing to poll \
                and nothing to report until one is opened";
    let harness = support_material::builder()
        .with_size(egui::vec2(300.0, 200.0))
        .build_ui(move |ui| {
            ui.set_max_width(180.0);
            strip::paragraph(
                ui,
                text,
                codemason_gui::metrics::text_size::SMALL,
                egui::Color32::from_rgb(0, 0, 0),
            );
        });
    let paragraph = harness.get_by_label_contains("No pull or merge").rect();
    assert!(
        paragraph.height() > paragraph.width() / 8.0,
        "the paragraph wraps over several lines in a narrow pane: {paragraph:?}"
    );
}
