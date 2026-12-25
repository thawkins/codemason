//! R-25 review: the report viewer's section layout keeps the report's height
//! whether a section is drawn or skipped, and re-measures after a resize.

// Only `builder` is used here; the shared helper also has `palette`.
#[allow(dead_code)]
#[path = "support_material.rs"]
mod support_material;

use std::sync::{Arc, Mutex};

use codemason_gui::dialogs::research_view::{SectionLayout, draw_sections};
use codemason_gui::panels::messages::{PreparedDocument, prepare_document};

/// What a test frame draws with, and the height it measured.
struct Rig {
    cache: egui_commonmark::CommonMarkCache,
    layout: SectionLayout,
    document: PreparedDocument,
    viewport_height: f32,
    measured: f32,
}

/// A report of `count` sections, each a heading and a paragraph that wraps.
fn report(count: usize) -> PreparedDocument {
    let markdown: String = (1..=count)
        .map(|n| {
            format!(
                "## Section {n}\n\n{}\n\n",
                "A sentence long enough to wrap at a narrow width. ".repeat(6)
            )
        })
        .collect();
    prepare_document(&markdown)
}

/// Draw `rig`'s report `frames` times at `width`, recording its height.
fn draw(rig: &Arc<Mutex<Rig>>, width: f32, frames: usize) -> f32 {
    let shared = rig.clone();
    let mut harness = support_material::builder()
        .with_size(egui::vec2(width, 600.0))
        .build_ui(move |ui| {
            let mut guard = shared.lock().unwrap();
            let rig = &mut *guard;
            let viewport = egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(width, rig.viewport_height),
            );
            let top = ui.cursor().top();
            draw_sections(
                ui,
                &mut rig.cache,
                &rig.document,
                &mut rig.layout,
                viewport,
                std::path::Path::new("."),
            );
            rig.measured = ui.cursor().top() - top;
        });
    for _ in 0..frames {
        harness.run();
    }
    rig.lock().unwrap().measured
}

fn rig(viewport_height: f32) -> Arc<Mutex<Rig>> {
    Arc::new(Mutex::new(Rig {
        cache: egui_commonmark::CommonMarkCache::default(),
        layout: SectionLayout::default(),
        document: report(30),
        viewport_height,
        measured: 0.0,
    }))
}

#[test]
fn test_research_view_skipped_sections_keep_their_height() {
    // Every section drawn.
    let full = draw(&rig(100_000.0), 500.0, 3);
    // Measured on the first frame, then mostly skipped.
    let skipping = draw(&rig(10.0), 500.0, 3);
    assert!(
        (full - skipping).abs() < 1.0,
        "a skipped section keeps its drawn height: drawn {full}, skipped {skipping}"
    );
}

#[test]
fn test_research_view_resize_remeasures_sections() {
    let shared = rig(10.0);
    let wide = draw(&shared, 900.0, 3);
    let narrowed = draw(&shared, 350.0, 3);
    let fresh = draw(&rig(10.0), 350.0, 3);
    assert!(narrowed > wide, "narrow text wraps onto more lines");
    assert!(
        (narrowed - fresh).abs() < 1.0,
        "a resize re-measures: {narrowed} after narrowing, {fresh} measured fresh"
    );
}

/// A `##` line inside a longer fence is code, and a `[docs][d]` link resolves
/// to a definition in another section.
#[test]
fn test_research_view_sections_follow_markdown_structure() {
    let document = prepare_document(
        "# Report\n\nSee [docs][d].\n\n````text\n```\n## not a heading\n````\n\n\
         ## Sources\n\n[d]: https://example.com/docs\n",
    );
    assert_eq!(document.sections.len(), 2, "{:#?}", document.sections);
    assert!(document.sections[0].contains("## not a heading"));
    assert!(
        document.sections[0].contains("[d]: https://example.com/docs"),
        "the first section carries the definition: {}",
        document.sections[0]
    );
}

/// R-40: the outline lists each section's H1 or H2 heading, and find names
/// the sections that hold the text, ignoring case.
#[test]
fn test_research_view_outline_and_find() {
    use codemason_gui::dialogs::research_view::{find_sections, outline};
    let document = prepare_document(
        "Preamble.\n\n# Title\n\nIntro.\n\n## First ##\n\nAlpha beta.\n\n### Deep\n\n## Second\n\nBETA gamma.\n",
    );
    let rows = outline(&document.sections);
    let titles: Vec<_> = rows
        .iter()
        .map(|(_, level, title)| (*level, title.as_str()))
        .collect();
    assert_eq!(titles, vec![(1, "Title"), (2, "First"), (2, "Second")]);
    let first = rows[1].0;
    let second = rows[2].0;
    assert_eq!(
        find_sections(&document.sections, "beta"),
        vec![first, second]
    );
    assert_eq!(find_sections(&document.sections, "gamma"), vec![second]);
    assert_eq!(find_sections(&document.sections, "  "), Vec::<usize>::new());
}

/// Words of a page are escaped in a report. The outline and find have them as they
/// are shown.
#[test]
fn test_research_view_outline_and_find_read_escaped_text() {
    use codemason_gui::dialogs::research_view::{find_sections, outline};
    let document = prepare_document("# \\[PDF\\] foo\\_bar\n\nText.\n\n## Other\n\nMore.\n");
    let rows = outline(&document.sections);
    assert_eq!(rows[0].2, "[PDF] foo_bar");
    assert_eq!(find_sections(&document.sections, "[pdf] foo_bar"), vec![0]);
}

/// A backslash in code escapes nothing.
#[test]
fn test_research_view_outline_and_find_keep_the_backslashes_of_code() {
    use codemason_gui::dialogs::research_view::{find_sections, outline};
    let document = prepare_document(
        "# Regex `\\.` foo\\_bar\n\nUse `\\d+\\.\\d+`.\n\n## Block\n\n```text\n\\d+\\.\\d+\n\\\\server\\share\n```\n",
    );
    assert_eq!(outline(&document.sections)[0].2, r"Regex `\.` foo_bar");
    let find = |query| find_sections(&document.sections, query);
    assert_eq!(find(r"\d+\.\d+"), vec![0, 1]);
    assert_eq!(find(r"\\server\share"), vec![1]);
}

/// Two tables in different sections keep their own columns. When they shared one
/// place for them, each frame changed it and asked for another frame, for ever.
#[test]
fn test_a_report_with_two_tables_comes_to_rest() {
    let document = prepare_document(
        "# Tables\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n## More\n\n\
         | A much longer heading | C | D |\n|---|---|---|\n| 1 | 2 | 3 |\n",
    );
    assert_eq!(document.sections.len(), 2);
    let rig = Arc::new(Mutex::new(Rig {
        cache: egui_commonmark::CommonMarkCache::default(),
        layout: SectionLayout::default(),
        document,
        viewport_height: 600.0,
        measured: 0.0,
    }));
    // `Harness::run` fails when the window does not come to rest.
    assert!(draw(&rig, 600.0, 2) > 0.0);
}
