//! Pictures of the research viewer's Comparison and Updates tabs, for a person to
//! review. See `screenshots.rs` for how they are made and where they go. Every name
//! and number is made up.

#[path = "support_research_items.rs"]
mod items;
mod support;

use std::path::{Path, PathBuf};

use codemason_app_core::app::App;
use codemason_app_core::theme_tokens::ThemeSelection;
use codemason_gui::dialogs::research_comparison_tab::IMPORTANCE_LABEL;
use codemason_gui::dialogs::research_view;
use codemason_types::event::Event;
use egui::Key;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use crate::screenshots::{NORMAL, SMALLEST, Theme, picture};

const TASK: u8 = 17;

/// An App of the project `project` with the item's `file` open.
fn app(project: &Path, item: &Path, file: &str, theme: Theme) -> App {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let _enter = runtime.enter();
    let mut app = support::make_app();
    app.session.session_id = Some("s".to_string());
    app.cwd_path = project.to_path_buf();
    app.theme = ThemeSelection::Named(match theme {
        Theme::Light => "document-light".to_string(),
        Theme::Dark => "document-dark".to_string(),
    });
    let path = item.join(file);
    let text = std::fs::read_to_string(&path).expect("the file");
    runtime.block_on(app.handle_event(Event::OpenResearchView {
        name: "small-suvs".to_string(),
        path,
        markdown: codemason_research::ResearchIo::split_frontmatter(&text).1,
    }));
    app
}

/// Picture the viewer with `file` of the item that `write` makes, after `steps`: in
/// both themes at the normal size, and in the dark one at the smallest. The window's
/// project is another one than the item's when `elsewhere`.
fn pictures(
    state: &str,
    file: &str,
    elsewhere: bool,
    write: impl Fn(&Path),
    steps: impl Fn(&mut Harness<'static>),
) {
    let scratch = support::Scratch::new();
    let item = scratch.dir().join("research/small-suvs");
    std::fs::create_dir_all(&item).expect("item");
    write(&item);
    let project: PathBuf = if elsewhere {
        scratch.dir().join("another")
    } else {
        scratch.dir().to_path_buf()
    };
    for (size, theme, suffix) in [
        (NORMAL, Theme::Dark, ""),
        (NORMAL, Theme::Light, ""),
        (SMALLEST, Theme::Dark, "-small"),
    ] {
        let mut app = app(&project, &item, file, theme);
        let draw = move |ui: &mut egui::Ui, _: &codemason_gui::palette::Palette| {
            assert!(research_view::show(ui.ctx(), &mut app));
        };
        let name = format!("{state}{suffix}");
        let path = picture(TASK, &name, size, theme, draw, &steps);
        assert!(path.is_file(), "{}", path.display());
    }
}

/// Picture the comparison of three cars after `steps`.
fn cars(state: &str, steps: impl Fn(&mut Harness<'static>)) {
    let write = |item: &Path| items::write_comparison(item, "2026-12-22", &items::small_suvs());
    pictures(state, "RESEARCH-2026-12-22.md", false, write, steps);
}

/// Choose the cell whose name starts with `name`.
fn choose(harness: &mut Harness<'static>, name: &str) {
    harness.get_by_label_contains(name).scroll_to_me();
    harness.run();
    harness.get_by_label_contains(name).click();
    harness.run();
}

#[test]
fn test_picture_comparison() {
    cars("comparison", |_| {});
}

/// The grid with the focus on its last cell. In the smallest window it is below the
/// ranking.
#[test]
fn test_picture_comparison_grid() {
    cars("comparison-grid", |harness| {
        let last = "Nissan Juke, Range";
        harness.get_by_label_contains(last).scroll_to_me();
        harness.run();
        harness.get_by_label_contains(last).focus();
        harness.run();
    });
}

/// A report of a day that has no comparison of its own.
#[test]
fn test_picture_comparison_of_another_day() {
    let write = |item: &Path| {
        items::write_comparison(item, "2026-12-22", &items::small_suvs());
        let newest = item.join("RESEARCH-2026-12-22.md");
        std::fs::copy(newest, item.join("RESEARCH-2026-12-15.md")).expect("an older report");
    };
    let file = "RESEARCH-2026-12-15.md";
    pictures("comparison-other-day", file, false, write, |harness| {
        harness
            .get_by_role_and_label(Role::Tab, "Comparison")
            .click();
        harness.run();
    });
}

#[test]
fn test_picture_comparison_cell() {
    cars("comparison-cell", |harness| {
        choose(harness, "Kia Niro, Boot space:");
    });
}

#[test]
fn test_picture_comparison_conflict() {
    cars("comparison-conflict", |harness| {
        choose(harness, "Ford Puma, Price:");
    });
}

#[test]
fn test_picture_comparison_importance() {
    cars("comparison-importance", |harness| {
        for (property, key) in [("Price", Key::Home), ("Range", Key::End)] {
            let label = format!("{IMPORTANCE_LABEL}: {property}");
            harness.get_by_role_and_label(Role::Slider, &label).focus();
            harness.run();
            harness.key_press(key);
            harness.run();
        }
    });
}

#[test]
fn test_picture_comparison_twelve() {
    let write = |item: &Path| {
        items::write_comparison(item, "2026-12-22", &items::twelve_by_twelve());
    };
    let file = "RESEARCH-2026-12-22.md";
    pictures("comparison-twelve", file, false, write, |_| {});
    pictures("comparison-twelve-grid", file, false, write, |harness| {
        // With the keyboard, from the first cell to one in the middle.
        harness
            .get_by_label_contains("Estate 1 Hybrid Touring, Price")
            .focus();
        harness.run();
        for key in [
            Key::Home,
            Key::ArrowDown,
            Key::ArrowDown,
            Key::ArrowRight,
            Key::Space,
        ] {
            harness.key_press(key);
            harness.run();
        }
        for _ in 0..5 {
            harness.key_press(Key::ArrowRight);
            harness.run();
            harness.key_press(Key::ArrowDown);
            harness.run();
        }
    });
}

#[test]
fn test_picture_comparison_unreadable() {
    let write = |item: &Path| {
        items::write_comparison(item, "2026-12-22", &items::small_suvs());
        std::fs::write(item.join("COMPARISON-2026-12-22.json"), r#"{"version":99}"#).expect("file");
    };
    let file = "RESEARCH-2026-12-22.md";
    pictures("comparison-unreadable", file, false, write, |_| {});
}

const EDITIONS: [&str; 4] = ["2026-12-08", "2026-12-15", "2026-12-22", "2026-12-22-2"];

#[test]
fn test_picture_updates() {
    let write = |item: &Path| items::write_tracker(item, &EDITIONS);
    let file = "RESEARCH-2026-12-22.md";
    pictures("updates", file, false, write, |_| {});
    pictures("updates-older", file, false, write, |harness| {
        harness.get_by_label("2026-12-08").click();
        harness.run();
    });
}

#[test]
fn test_picture_updates_first_run() {
    let write = |item: &Path| items::write_tracker(item, &[]);
    let file = "RESEARCH-2026-12-01.md";
    pictures("updates-first-run", file, false, write, |_| {});
}

/// The report that a tracker began from, after a press on a link to a local file.
#[test]
fn test_picture_first_report() {
    let write = |item: &Path| {
        items::write_tracker(item, &EDITIONS);
        let report = "---\nname: small-suvs\ntitle: AI models\ntopic: AI models\n\
                      status: complete\ncreated: 2026-12-01T09:00:00Z\n\
                      modified: 2026-12-01T09:00:00Z\n---\n\n# AI models\n\n\
                      The report before it was tracked, with [a page](https://news.example/a) \
                      and [a local file](file:///etc/hosts).\n";
        std::fs::write(item.join("REPORT-2026-12-01.md"), report).expect("report");
    };
    let file = "REPORT-2026-12-01.md";
    pictures("updates-first-report", file, false, write, |harness| {
        harness.get_by_label_contains("a local file").click();
        harness.run();
    });
}

/// An action refused, because the item is of another project.
#[test]
fn test_picture_refused() {
    let write = |item: &Path| items::write_tracker(item, &EDITIONS);
    let file = "RESEARCH-2026-12-22.md";
    pictures("updates-refused", file, true, write, |harness| {
        harness.get_by_label(research_view::EXPORT_LABEL).click();
        harness.run();
        harness.get_by_label("HTML page").click();
        harness.run();
    });
}
