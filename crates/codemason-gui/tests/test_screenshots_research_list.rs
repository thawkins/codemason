//! Pictures of the research list with its types, for a person to review. See
//! `screenshots.rs` for how they are made and where they go. Every name and number is
//! made up.

mod support;

use std::path::Path;

use codemason_app_core::app::App;
use codemason_app_core::research_progress::ResearchProgress;
use codemason_app_core::theme_tokens::ThemeSelection;
use codemason_gui::dialogs::research_list::{
    self, MORE_LABEL, SCHEDULE_LABEL, SEARCH_LABEL, TRACK_LABEL,
};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use crate::screenshots::{NORMAL, SMALLEST, Theme, picture};

const TASK: u8 = 18;

/// Write item `name` of `day` with `lines` more in its frontmatter, and the counts of
/// a tracker's last edition.
fn item(project: &Path, name: &str, title: &str, day: &str, lines: &str, counts: Option<&str>) {
    let dir = project.join("research").join(name);
    std::fs::create_dir_all(&dir).expect("item dir");
    let report = format!(
        "---\nname: {name}\ntitle: {title}\ntopic: what to know about {title}\n{lines}\
         created: {day}T09:00:00Z\nmodified: {day}T09:00:00Z\n---\n\n# {title}\n"
    );
    std::fs::write(dir.join(format!("RESEARCH-{day}.md")), report).expect("report");
    if let Some(counts) = counts {
        let news = format!("---\nedition: {day}\ncounts: {counts}\n---\n\n# News\n");
        std::fs::write(dir.join(format!("UPDATE-{day}.md")), news).expect("newsletter");
        std::fs::write(dir.join(format!("SNAPSHOT-{day}.json")), "{}").expect("snapshot");
    }
}

/// A project with items of every type and status.
fn write_items(project: &Path) {
    let done = "status: complete\n";
    let compare = "status: complete\ntype: compare\n";
    let track = "status: complete\ntype: track\n\
                 invocation: \"/research create ai-models AI models --type track --age 7d\"\n";
    let recorded = "status: complete\n\
                    invocation: \"/research create rust-async async runtimes in Rust\"\n";
    let counts = "4 added, 2 changed, 1 removed, 3 not confirmed";
    let quiet = "0 added, 0 changed, 0 removed, 2 not confirmed";
    let many = "128 added, 1024 changed, 256 removed, 0 not confirmed";
    let title = "AI models released by the large laboratories";
    item(
        project,
        "ai-models",
        title,
        "2026-12-22",
        track,
        Some(counts),
    );
    item(
        project,
        "small-suvs",
        "Small SUVs on the market",
        "2026-12-21",
        compare,
        None,
    );
    item(
        project,
        "rust-async",
        "Async runtimes in Rust",
        "2026-12-20",
        recorded,
        None,
    );
    item(
        project,
        "gpu-prices",
        "Prices of graphics cards",
        "2026-12-19",
        track,
        Some(quiet),
    );
    item(
        project,
        "new-tracker",
        "Releases of web browsers",
        "2026-12-18",
        track,
        None,
    );
    item(
        project,
        "browser-bugs",
        "Browser bugs",
        "2026-12-17",
        track,
        Some(many),
    );
    let hostile = "**Bold** <b>html</b> [link](http://x.example) `code`";
    item(project, "odd-title", hostile, "2026-12-16", done, None);
    let long = "a-name-as-long-as-a-research-item-may-have-in-its-folder";
    item(
        project,
        long,
        "Notes",
        "2026-12-15",
        "status: draft\n",
        None,
    );
    let old = "status: archived\n";
    item(project, "old-notes", "Old notes", "2026-12-14", old, None);
}

/// Picture the list after `steps`: in both themes at the normal size, and in the dark
/// one at the smallest.
fn pictures(state: &str, steps: impl Fn(&mut Harness<'static>)) {
    let scratch = support::Scratch::new();
    write_items(scratch.dir());
    pictures_of(&scratch, state, steps);
}

/// [`pictures`] of the items that `scratch` has.
fn pictures_of(scratch: &support::Scratch, state: &str, steps: impl Fn(&mut Harness<'static>)) {
    for (size, theme, suffix) in [
        (NORMAL, Theme::Dark, ""),
        (NORMAL, Theme::Light, ""),
        (SMALLEST, Theme::Dark, "-small"),
    ] {
        let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
        let mut app: App = {
            let _enter = runtime.enter();
            support::make_app()
        };
        app.session.session_id = Some("s".to_string());
        app.cwd_path = scratch.dir().to_path_buf();
        app.theme = ThemeSelection::Named(match theme {
            Theme::Light => "document-light".to_string(),
            Theme::Dark => "document-dark".to_string(),
        });
        app.begin_research_progress(ResearchProgress::new("small-suvs", "small SUVs"));
        let mut opened = false;
        let draw = move |ui: &mut egui::Ui, _: &codemason_gui::palette::Palette| {
            if !opened {
                opened = true;
                let _enter = runtime.enter();
                research_list::open(ui.ctx(), &mut app);
                while !app.poll_research_list() {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
            }
            assert_eq!(research_list::show(ui.ctx(), &app), None);
        };
        let path = picture(TASK, &format!("{state}{suffix}"), size, theme, draw, &steps);
        assert!(path.is_file(), "{}", path.display());
    }
}

/// Click what is labelled `label`.
fn press(harness: &mut Harness<'static>, label: &str) {
    harness.get_by_label(label).click();
    harness.run();
}

#[test]
fn test_picture_list_of_all_types() {
    pictures("list-all", |_| {});
}

#[test]
fn test_picture_list_of_one_type() {
    pictures("list-reports", |harness| press(harness, "Reports"));
}

#[test]
fn test_picture_list_of_trackers() {
    pictures("list-trackers", |harness| press(harness, "Trackers"));
}

#[test]
fn test_picture_list_with_nothing_left() {
    pictures("list-empty", |harness| {
        press(harness, "Comparisons");
        press(harness, "Trackers");
        harness.get_by_label(SEARCH_LABEL).click();
        harness.run();
        harness.get_by_label(SEARCH_LABEL).type_text("old-notes");
        harness.run();
    });
}

/// Show the menu of the finished report with its entry Track changes.
fn menu(harness: &mut Harness<'static>) {
    press(harness, "Reports");
    press(harness, &format!("{MORE_LABEL} rust-async"));
    harness.get_by_label(TRACK_LABEL).scroll_to_me();
    harness.run();
}

#[test]
fn test_picture_list_row_menu() {
    pictures("list-menu", menu);
}

#[test]
fn test_picture_list_track_changes() {
    pictures("list-track-changes", |harness| {
        menu(harness);
        press(harness, TRACK_LABEL);
    });
}

#[test]
fn test_picture_list_schedule_warning() {
    pictures("list-schedule-warning", |harness| {
        press(harness, "Trackers");
        press(harness, &format!("{MORE_LABEL} ai-models"));
        harness.get_by_label(SCHEDULE_LABEL).scroll_to_me();
        harness.run();
        press(harness, SCHEDULE_LABEL);
        press(harness, "Monthly");
    });
}

#[test]
fn test_picture_list_with_many_tags() {
    let scratch = support::Scratch::new();
    write_items(scratch.dir());
    let long = "a-tag-that-is-longer-than-a-chip-may-be-wide";
    let tags = "async, browsers, cars, graphics, hardware, prices, releases, runtimes, weekly";
    let lines = format!("status: complete\ntags: \"{long}, {tags}\"\n");
    let title = "Everything with a tag";
    item(scratch.dir(), "all-tags", title, "2026-12-23", &lines, None);
    pictures_of(&scratch, "list-tags", |_| {});
    pictures_of(&scratch, "list-tags-last", |harness| {
        harness.get_by_label("weekly").scroll_to_me();
        harness.run();
        press(harness, "weekly");
    });
}

/// Press Tab until what is labelled `label` has the focus.
fn tab_to(harness: &mut Harness<'static>, label: &str) {
    for _ in 0..90 {
        harness.key_press(egui::Key::Tab);
        harness.run();
        if (harness.query_all_by_label(label)).any(|node| node.is_focused()) {
            return;
        }
    }
    panic!("Tab did not reach {label}");
}

#[test]
fn test_picture_list_with_many_collections() {
    use codemason_research::collection::{Collection, save};
    let scratch = support::Scratch::new();
    write_items(scratch.dir());
    let long = "a-collection-with-a-name-longer-than-a-chip";
    let names = "browsers cars energy games graphics hardware languages models music photos";
    for name in std::iter::once(long).chain(names.split(' ')) {
        let collection = Collection {
            name: name.to_string(),
            ..Collection::default()
        };
        save(&scratch.dir().join("research"), &collection).expect("collection");
    }
    let of_one = "status: complete\ncollection: energy\n";
    item(
        scratch.dir(),
        "heat-pumps",
        "Heat pumps",
        "2026-12-23",
        of_one,
        None,
    );
    item(
        scratch.dir(),
        "solar",
        "Solar panels",
        "2026-12-12",
        of_one,
        None,
    );
    pictures_of(&scratch, "list-collections", |_| {});
    pictures_of(&scratch, "list-collections-chosen", |harness| {
        press(harness, "energy (2)");
    });
}

#[test]
fn test_picture_list_row_reached_by_tab() {
    pictures("list-tab-row", |harness| {
        tab_to(harness, &format!("{MORE_LABEL} browser-bugs"));
    });
}
