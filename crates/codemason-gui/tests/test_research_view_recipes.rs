//! The research viewer's tabs for a comparison and a tracker: the ranking and the
//! grid, and the editions of the newsletter.

#[path = "support_research_items.rs"]
mod items;
#[path = "support_research_runs.rs"]
mod runs;
mod support;

use std::path::PathBuf;

use codemason_app_core::app::research_menu::ResearchKind;
use codemason_gui::Shell;
use codemason_gui::dialogs::research_comparison_tab as comparison_tab;
use codemason_gui::dialogs::research_updates_tab::{EDITIONS_LABEL, NO_EDITIONS, edition_label};
use codemason_gui::dialogs::research_view::{EXPORT_LABEL, LINK_NOT_OPENED};
use codemason_gui::dialogs::research_view_tabs::{SHOW_REPORT, tab_labels};
use codemason_research::recipe::compare::CellState;
use codemason_types::event::Event;
use egui::Key;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// The window with an item `topic-a` of its project.
struct Window {
    harness: Harness<'static, Shell>,
    runtime: tokio::runtime::Runtime,
    item: PathBuf,
    _scratch: support::Scratch,
}

impl Window {
    fn new() -> Self {
        let scratch = support::Scratch::new();
        let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
        let mut app = {
            let _enter = runtime.enter();
            support::make_app()
        };
        app.session.session_id = Some("s".to_string());
        app.cwd_path = scratch.dir().to_path_buf();
        app.session.directory = scratch.dir().to_path_buf();
        app.sidebar.launch_log = Some(Vec::new());
        let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
        let (_logs_tx, logs) = codemason_app_core::log_channel::tui_log_channel(64);
        let shell = Shell::new(app).with_sources(events, logs, runtime.handle().clone());
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1400.0, 1000.0))
            .allow_missing_glyphs()
            .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
        harness.run();
        let item = scratch.dir().join("research/topic-a");
        std::fs::create_dir_all(&item).expect("item");
        Self {
            harness,
            runtime,
            item,
            _scratch: scratch,
        }
    }

    /// A window with the comparison of three cars open.
    fn with_comparison() -> Self {
        let mut window = Self::new();
        items::write_comparison(&window.item, "2026-12-22", &items::small_suvs());
        window.open("RESEARCH-2026-12-22.md");
        window
    }

    /// Open the item's `file` in the viewer and wait for what it reads.
    fn open(&mut self, file: &str) {
        self.open_of("topic-a", file);
    }

    /// Close the viewer.
    fn close(&mut self) {
        self.harness.state_mut().app_mut().research_view = None;
        self.harness.run_steps(3);
    }

    /// The folder of the project's item `name`.
    fn folder(&self, name: &str) -> PathBuf {
        self.item.with_file_name(name)
    }

    /// [`Self::open`], for the item `name`.
    fn open_of(&mut self, name: &str, file: &str) {
        let path = self.folder(name).join(file);
        let text = std::fs::read_to_string(&path).expect("the file");
        let markdown = codemason_research::ResearchIo::split_frontmatter(&text).1;
        self.deliver(Event::OpenResearchView {
            name: name.to_string(),
            path,
            markdown,
        });
    }

    fn deliver(&mut self, event: Event) {
        let app = self.harness.state_mut().app_mut();
        self.runtime.block_on(app.handle_event(event));
        self.settle();
    }

    /// Draw until every file is read and the window rests.
    fn settle(&mut self) {
        for _ in 0..600 {
            self.harness.run_steps(2);
            if !self.harness.state().app().research_documents.is_waiting() {
                self.harness.run_steps(4);
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the files were not read");
    }

    /// Run `act`, and hand the file that it opens to the window.
    fn opening(&mut self, act: impl FnOnce(&mut Self)) -> PathBuf {
        let mut bus = self.harness.state().app().event_bus.subscribe();
        act(self);
        for _ in 0..600 {
            match bus.try_recv() {
                Ok(event @ Event::OpenResearchView { .. }) => {
                    let Event::OpenResearchView { path, .. } = &event else {
                        unreachable!("it is matched above");
                    };
                    let path = path.clone();
                    self.deliver(event);
                    return path;
                }
                Ok(_) => {}
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(5)),
            }
        }
        panic!("nothing was opened");
    }

    fn says(&self, text: &str) -> bool {
        (self.harness.query_all_by_label_contains(text).next()).is_some()
    }

    fn press(&mut self, label: &str) {
        self.harness.get_by_label(label).click();
        self.settle();
    }

    /// Press the link whose text holds `label`.
    fn follow(&mut self, label: &str) {
        let link = (self.harness.query_all_by_role(Role::Link)).find(|node| {
            node.accesskit_node()
                .label()
                .is_some_and(|l| l.contains(label))
        });
        link.expect(label).click();
        self.harness.run_steps(3);
    }

    fn key(&mut self, key: Key) {
        self.harness.key_press(key);
        self.harness.run_steps(3);
    }

    /// Give the stars of `property` the focus.
    fn focus_stars(&mut self, property: &str) {
        let label = format!("{}: {property}", comparison_tab::IMPORTANCE_LABEL);
        let stars = self.harness.get_by_role_and_label(Role::Slider, &label);
        stars.focus();
        self.harness.run_steps(3);
    }

    fn stars(&self, property: &str) -> String {
        let label = format!("{}: {property}", comparison_tab::IMPORTANCE_LABEL);
        let stars = self.harness.get_by_role_and_label(Role::Slider, &label);
        stars.accesskit_node().value().expect("a value")
    }

    /// Whether the viewer has the tab `label`.
    fn has_tab(&self, label: &str) -> bool {
        let tab = (self.harness).query_by_role_and_label(Role::Tab, label);
        tab.is_some()
    }

    /// Every text that is painted.
    fn painted(&self) -> Vec<String> {
        fn texts(shape: &egui::Shape, into: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(text) => into.push(text.galley.text().to_string()),
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| texts(shape, into)),
                _ => {}
            }
        }
        let mut into = Vec::new();
        for clipped in &self.harness.output().shapes {
            texts(&clipped.shape, &mut into);
        }
        into
    }

    /// Follow each of `links`, and see that it is refused and nothing opens it.
    fn refuses(&mut self, links: &[&str]) {
        for link in links {
            let before = self.launched();
            self.follow(link);
            assert!(self.says(LINK_NOT_OPENED), "{link}");
            let opened = &self.harness.output().platform_output.commands;
            assert!(opened.is_empty(), "{link}: {opened:?}");
            assert_eq!(self.launched(), before, "{link}");
        }
    }

    /// Export the open document as `format`, which is written to `file`.
    fn export(&mut self, format: &str, file: &str) -> Vec<u8> {
        self.press(EXPORT_LABEL);
        self.press(format);
        let path = self.item.join("export").join(file);
        for _ in 0..600 {
            // The file is there before its text is.
            if let Ok(bytes) = std::fs::read(&path)
                && !bytes.is_empty()
            {
                return bytes;
            }
            self.harness.run_steps(1);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("{file} was not written");
    }

    /// The web pages that were opened.
    fn launched(&self) -> String {
        format!("{:?}", self.harness.state().app().sidebar.launch_log)
    }

    /// The item's files and what they hold.
    fn files(&self) -> Vec<(PathBuf, String)> {
        let entries = std::fs::read_dir(&self.item).expect("the item").flatten();
        let files = entries
            .map(|entry| entry.path())
            .filter(|path| path.is_file());
        let mut files: Vec<_> = files
            .map(|path| (path.clone(), std::fs::read_to_string(path).expect("text")))
            .collect();
        files.sort();
        files
    }
}

const PUMA_FIRST: &str = "Ford Puma scores highest, with 8.0 out of 10.";
const NIRO_FIRST: &str = "Kia Niro scores highest, with 9.1 out of 10.";
const PUMA_PRICE: &str = "Ford Puma, Price: 26,000 pounds";

/// The names of the grid's cells.
fn cell_names(window: &Window) -> Vec<String> {
    let cells = window.harness.query_all_by_role(Role::GridCell);
    cells
        .filter_map(|cell| cell.accesskit_node().label())
        .collect()
}

#[test]
fn test_comparison_opens_on_its_tab() {
    let mut window = Window::with_comparison();
    let at_first = window
        .harness
        .query_by_label(comparison_tab::IMPORTANCE_LABEL);
    assert!(at_first.is_some(), "the Comparison tab is open");
    assert!(window.says(PUMA_FIRST), "the winner is stated");
    assert!(
        window.says("It costs the least of the three [1]."),
        "and why"
    );
    assert!(!window.says("Ford Puma: It costs"), "the winner is named");
    for text in ["8.0", "6.9", "6.4", "88%", "100%"] {
        assert!(window.says(text), "the ranking shows {text}");
    }
    // Any other file of the item was asked for itself.
    std::fs::write(window.item.join("RESEARCH-2026-12-01.md"), {
        let text = std::fs::read_to_string(window.item.join("RESEARCH-2026-12-22.md"));
        text.expect("report")
    })
    .expect("an older report");
    window.open("RESEARCH-2026-12-01.md");
    let stars = window
        .harness
        .query_by_label(comparison_tab::IMPORTANCE_LABEL);
    assert!(stars.is_none(), "an older report opens as a report");
}

#[test]
fn test_cell_shows_quote_and_link() {
    let mut window = Window::with_comparison();
    assert!(window.says(comparison_tab::CHOOSE_A_CELL));
    assert!(!window.says("475 litres of room"));
    let cell = window
        .harness
        .get_by_label_contains("Kia Niro, Boot space:");
    cell.click();
    window.settle();
    assert!(window.says("\"475 litres of room\""), "the quote");
    window.follow("Page boots - magazine.example, 2026-12-02");
    assert!(window.launched().contains("https://magazine.example/boots"));

    // An empty cell says so, and has nothing to open.
    let cell = window.harness.get_by_label_contains("Ford Puma, Range:");
    cell.click();
    window.settle();
    assert!(window.says("No page that was read gives this value."));
    assert!(cell_names(&window).contains(&"Ford Puma, Range: Not found".to_string()));
}

#[test]
fn test_cell_and_option_show_source_support() {
    use codemason_app_core::app::research_documents::{cell_support, option_support, support_text};
    let comparison = items::small_suvs();
    let mut window = Window::with_comparison();
    for option in 0..3 {
        let average = option_support(&comparison, option).expect("support");
        assert!(window.says(&format!("{average:.1}/10")), "{average}");
    }
    let price = cell_support(&comparison, 1, 0).expect("support");
    let name = format!(
        "Kia Niro, Price: 31,000 pounds. Source support {}/10",
        price.score
    );
    assert!(cell_names(&window).contains(&name), "{name}");
    window.harness.get_by_label(&name).click();
    window.settle();
    assert!(window.says(&support_text(&price)), "what it comes from");

    // Without a score there is none, not a zero.
    assert_eq!(cell_support(&comparison, 0, 2), None);
    let mut bare = comparison;
    bare.cells = Vec::new();
    items::write_comparison(&window.item, "2026-12-23", &bare);
    window.open("RESEARCH-2026-12-23.md");
    assert!(!window.says("0.0/10") && !window.says("Source support 0"));
    assert_eq!(cell_names(&window).len(), 9);
    assert!(
        cell_names(&window)
            .iter()
            .all(|name| name.ends_with(": Not found"))
    );
}

#[test]
fn test_conflict_cell_shows_every_value() {
    let mut window = Window::with_comparison();
    let conflict = window.harness.get_by_label_contains(PUMA_PRICE);
    let name = conflict.accesskit_node().label().expect("a name");
    assert!(name.contains(comparison_tab::PAGES_DIFFER), "{name}");
    conflict.click();
    window.settle();
    let said = format!("! {}.", comparison_tab::PAGES_DIFFER);
    assert!(window.says(&said), "the sign is explained");
    for text in [
        "\"from 26,000 pounds\"",
        "Page puma - maker.example",
        "24,500 pounds",
        "\"starts at 24,500 pounds\"",
        "Page prices - news.example",
    ] {
        assert!(window.says(text), "{text}");
    }
    window.follow("Page prices");
    assert!(window.launched().contains("https://news.example/prices"));
}

#[test]
fn test_changing_importance_reranks_without_a_model() {
    let mut window = Window::with_comparison();
    let files = window.files();
    assert!(!window.says(comparison_tab::NOT_SAVED));
    window.focus_stars("Price");
    window.key(Key::Num1);
    window.focus_stars("Range");
    window.key(Key::End);
    assert_eq!(
        (window.stars("Price"), window.stars("Range")),
        ("1 of 5".into(), "5 of 5".into())
    );
    // The Puma has no range, so too little is known about it now.
    assert!(window.says(NIRO_FIRST));
    assert!(!window.says(PUMA_FIRST));
    assert!(window.says("44%, too little"));
    assert!(
        window.says(comparison_tab::NOT_SAVED),
        "it says that it is not saved"
    );
    assert!(
        window.says(comparison_tab::REASONS_FOR_SAVED),
        "whose reasons these are"
    );
    assert!(
        window.says("Ford Puma: It costs the least of the three [1]."),
        "and that they are not about the new winner"
    );
    assert_eq!(window.files(), files, "nothing is written");
    let app = window.harness.state().app();
    assert!(
        app.research_progress.is_empty() && !app.session.is_processing,
        "nothing is asked"
    );
}

#[test]
fn test_reset_restores_saved_weights() {
    let mut window = Window::with_comparison();
    assert!(
        !window.says(comparison_tab::RESET_LABEL),
        "there is nothing to reset"
    );
    window.focus_stars("Price");
    window.key(Key::Home);
    window.focus_stars("Range");
    window.key(Key::Num5);
    assert!(window.says(NIRO_FIRST));
    window.press(comparison_tab::RESET_LABEL);
    assert!(window.says(PUMA_FIRST));
    let stars = ["Price", "Boot space", "Range"].map(|property| window.stars(property));
    assert_eq!(stars, ["5 of 5", "3 of 5", "1 of 5"]);
    assert!(!window.says(comparison_tab::NOT_SAVED));
    assert!(!window.says(comparison_tab::REASONS_FOR_SAVED));
}

/// Options with the same score share a place, and none is called the winner.
#[test]
fn test_a_tie_looks_like_a_tie() {
    let mut window = Window::new();
    let mut comparison = items::small_suvs();
    comparison.scores = vec![vec![Some(8); 3], vec![Some(8); 3], vec![Some(6); 3]];
    items::write_comparison(&window.item, "2026-12-22", &comparison);
    window.open("RESEARCH-2026-12-22.md");
    assert!(window.says("Ford Puma and Kia Niro are tied at the top, with 8.0 out of 10 each."));
    assert_eq!(window.harness.query_all_by_label("Rank: 1=").count(), 2);
    // Two lead, so a reason says which of them it is about, as in the report.
    let reason = "Ford Puma: It costs the least of the three [1].";
    assert!(window.says(reason), "whom the reason is about");
    let report = std::fs::read_to_string(window.item.join("RESEARCH-2026-12-22.md"));
    assert!(
        report
            .expect("the report")
            .contains("- Ford Puma: It costs")
    );
    assert!(window.harness.query_by_label("Rank: 3").is_some());
}

/// Without scores there is no ranking to state, and the grid still has the values.
#[test]
fn test_nothing_ranked_recommends_nothing() {
    let mut window = Window::new();
    let mut comparison = items::small_suvs();
    comparison.scores = Vec::new();
    items::write_comparison(&window.item, "2026-12-22", &comparison);
    window.open("RESEARCH-2026-12-22.md");
    assert!(window.says("There is no recommendation"));
    assert!(!window.says("scores highest") && !window.says("tied"));
    assert!(!window.says("0.0"), "no score is not a zero");
    assert_eq!(
        window
            .harness
            .query_all_by_label("Coverage: 0%, too little")
            .count(),
        3
    );
    assert!(window.harness.query_by_label_contains(PUMA_PRICE).is_some());
}

/// The keyboard alone reaches a cell, chooses it and opens its page. The App, which
/// pages a report with the arrows, leaves them to the grid.
#[test]
fn test_the_grid_works_with_the_keyboard() {
    let mut window = Window::with_comparison();
    let focused = |window: &Window| {
        let mut cells = window.harness.query_all_by_role(Role::GridCell);
        let cell = cells.find(|cell| cell.is_focused());
        cell.and_then(|cell| cell.accesskit_node().label())
    };
    window.focus_stars("Range");
    window.key(Key::Tab);
    assert!(focused(&window).is_some_and(|name| name.starts_with("Ford Puma, Price")));
    window.key(Key::ArrowDown);
    window.key(Key::ArrowRight);
    assert!(focused(&window).is_some_and(|name| name.starts_with("Kia Niro, Boot space")));
    window.key(Key::End);
    assert!(focused(&window).is_some_and(|name| name.starts_with("Nissan Juke, Boot space")));
    window.key(Key::Home);
    assert!(focused(&window).is_some_and(|name| name.starts_with("Ford Puma, Boot space")));
    window.key(Key::Enter);
    assert!(window.says("\"456 litres with the seats up\""));
    window.key(Key::Tab);
    window.key(Key::Enter);
    assert!(window.launched().contains("https://maker.example/puma"));
}

/// Names, values and quotes are text of pages. None of them acts, hides or turns
/// the line around.
#[test]
fn test_hostile_text_is_only_text() {
    let mut window = Window::new();
    let mut comparison = items::small_suvs();
    comparison.plan.alternatives[1].name = "Niro\u{202e}evil <script>x</script>".to_string();
    let mut found = items::said("[x](javascript:alert(1))", "a\n# b\u{200b} **c**", "s", "p");
    found.url = "javascript:alert(1)".to_string();
    found.title = "![t](file:///etc/passwd)".to_string();
    comparison.cells[1][0] = items::cell(CellState::Single, vec![found]);
    items::write_comparison(&window.item, "2026-12-22", &comparison);
    window.open("RESEARCH-2026-12-22.md");
    let name = "Niroevil <script>x</script>, Price: [x](javascript:alert(1))";
    window.harness.get_by_label_contains(name).click();
    window.settle();
    assert!(
        window.says("\"a # b **c**\""),
        "the quote is on one line, as text"
    );
    for hidden in ["\u{202e}", "\u{200b}"] {
        assert!(!window.says(hidden));
    }
    window.follow("![t](file:///etc/passwd)");
    assert!(window.says(LINK_NOT_OPENED));
    assert_eq!(window.launched(), "Some([])");
}

#[test]
fn test_editions_are_newest_first() {
    let mut window = Window::new();
    let editions = ["2026-12-09", "2026-12-22", "2026-12-22-2"];
    items::write_tracker(&window.item, &editions);
    window.open("RESEARCH-2026-12-22.md");
    assert!(window.says(EDITIONS_LABEL), "the Updates tab is open");
    assert!(window.says("This is the news of 2026-12-22-2."));
    let tops = ["2026-12-22-2", "2026-12-22", "2026-12-09"].map(|edition| {
        let label = edition_label(&items::edition(edition));
        window.harness.get_by_label(&label).rect().top()
    });
    assert!(tops.is_sorted() && tops[0] < tops[1], "{tops:?}");
    assert!(window.harness.query_by_label("2026-12-22, run 2").is_some());

    window.press("2026-12-09");
    assert!(window.says("This is the news of 2026-12-09."));
    assert!(!window.says("This is the news of 2026-12-22-2."));
    // The same report again: the newest edition opens.
    window.press("Report");
    assert!(!window.says(EDITIONS_LABEL));
}

/// After the first run there is a list and no newsletter. The tab says so, and
/// leads to the list.
#[test]
fn test_a_first_run_leads_to_the_report() {
    let mut window = Window::new();
    items::write_tracker(&window.item, &[]);
    window.open("RESEARCH-2026-12-01.md");
    assert!(window.says(NO_EDITIONS));
    assert!(!window.says("Corvus Mini"));
    window.press(SHOW_REPORT);
    assert!(!window.says(NO_EDITIONS));
    assert!(window.says("Corvus Mini"));
}

#[test]
fn test_export_writes_the_open_document() {
    let mut window = Window::new();
    items::write_tracker(&window.item, &["2026-12-09", "2026-12-22"]);
    window.open("RESEARCH-2026-12-22.md");
    let mut export = |tab: &str, edition: Option<&str>, file: &str| {
        window.press(tab);
        if let Some(edition) = edition {
            window.press(edition);
        }
        window.press(EXPORT_LABEL);
        window.press("HTML page");
        let path = window.item.join("export").join(file);
        for _ in 0..600 {
            if path.is_file() {
                return;
            }
            window.harness.run_steps(1);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("{file} was not written");
    };
    export("Updates", Some("2026-12-09"), "UPDATE-2026-12-09.html");
    export("Report", None, "RESEARCH-2026-12-22.html");
    let newest = window.item.join("export/UPDATE-2026-12-22.html");
    assert!(!newest.exists(), "only what was open is written");
}

#[test]
fn test_report_tabs_are_unchanged() {
    let report = ["Report", "Sources", "Ask", "Table"];
    assert_eq!(tab_labels(ResearchKind::Report), report);
    let with = |first: &'static str| [&[first], report.as_slice()].concat();
    assert_eq!(tab_labels(ResearchKind::Compare), with("Comparison"));
    assert_eq!(tab_labels(ResearchKind::Track), with("Updates"));

    let mut window = Window::new();
    let text = "---\nname: topic-a\ntitle: A\ntopic: A\nstatus: complete\n\
                created: 2026-12-22T09:00:00Z\nmodified: 2026-12-22T09:00:00Z\n---\n\n\
                # A\n\nThe text.\n";
    std::fs::write(window.item.join("RESEARCH-2026-12-22.md"), text).expect("report");
    window.open("RESEARCH-2026-12-22.md");
    let tabs = window.harness.query_all_by_role(Role::Tab);
    let mut tabs: Vec<(i32, String)> = tabs
        .filter_map(|tab| Some((tab.rect().left() as i32, tab.accesskit_node().label()?)))
        .filter(|(_, label)| {
            let ours = with("Comparison");
            ours.contains(&label.as_str()) || label == "Updates"
        })
        .collect();
    tabs.sort();
    let labels: Vec<&str> = tabs.iter().map(|(_, label)| label.as_str()).collect();
    assert_eq!(labels, report);
    assert!(window.says("The text."), "it opens on the report");
}

#[test]
fn test_unreadable_comparison_shows_an_error_and_the_report_tab_works() {
    let newer = r#"{"version":99}"#;
    for (text, why) in [
        ("{ not json", "COMPARISON-2026-12-22.json"),
        (newer, "newer"),
    ] {
        let mut window = Window::new();
        items::write_comparison(&window.item, "2026-12-22", &items::small_suvs());
        std::fs::write(window.item.join("COMPARISON-2026-12-22.json"), text).expect("file");
        window.open("RESEARCH-2026-12-22.md");
        assert!(window.says(why), "{why}");
        assert!(!window.says(comparison_tab::IMPORTANCE_LABEL));
        window.press(SHOW_REPORT);
        assert!(!window.says(why));
        assert!(window.says("References"), "the report is there");
        window.press("Sources");
        assert!(!window.says(why));
    }
}

/// A link of a newsletter opens a web page, or a report in the item's folder.
#[test]
fn test_newsletter_links_stay_in_the_folder() {
    let mut window = Window::new();
    items::write_tracker(&window.item, &["2026-12-22"]);
    let report = std::fs::read_to_string(window.item.join("RESEARCH-2026-12-22.md"));
    let older = window.item.join("RESEARCH-2026-12-09.md");
    std::fs::write(&older, report.expect("report")).expect("an older report");
    let outside = window.item.with_file_name("RESEARCH-2026-12-09.md");
    std::fs::write(&outside, "# Outside\n").expect("a file beside the item");
    let news = "---\nedition: 2026-12-22\n---\n\n# News\n\n\
                [web](https://news.example/a) and [older](RESEARCH-2026-12-09.md) and \
                [outside](../RESEARCH-2026-12-09.md) and [local](file:///etc/passwd)\n";
    std::fs::write(window.item.join("UPDATE-2026-12-22.md"), news).expect("newsletter");
    window.open("RESEARCH-2026-12-22.md");
    for link in ["outside", "local"] {
        window.follow(link);
        assert!(window.says(LINK_NOT_OPENED), "{link}");
        let opened = &window.harness.output().platform_output.commands;
        assert!(opened.is_empty(), "{link}: {opened:?}");
        assert_eq!(window.launched(), "Some([])", "{link}");
    }
    window.follow("web");
    assert!(window.launched().contains("https://news.example/a"));
    assert!(!window.says(LINK_NOT_OPENED));
    let opened = window.opening(|window| window.follow("older"));
    assert_eq!(opened, older);
    assert!(window.says("Corvus Mini"), "it opens on the Report tab");
}

/// Show the finished `run` of `topic-a` as a card.
fn show_card(window: &mut Window, run: codemason_app_core::research_progress::ResearchProgress) {
    use codemason_app_core::research_progress::{SessionPhase, encode_cluster_progress_event};
    let phase = SessionPhase::Setup;
    let message = encode_cluster_progress_event("topic-a", "A", phase, "done", "workspace ready");
    window.deliver(Event::AgentNotice {
        session_id: "s".to_string(),
        message,
    });
    let mut run = run;
    run.name = "topic-a".to_string();
    run.research_root = window.item.parent().map(PathBuf::from);
    let app = window.harness.state_mut().app_mut();
    app.research_progress.clear();
    app.research_progress.push(run);
    window.harness.run_steps(3);
}

/// [`show_card`], press `button` on it, and give the file that opens to the viewer.
fn press_on_card(
    window: &mut Window,
    run: codemason_app_core::research_progress::ResearchProgress,
    button: &str,
) -> PathBuf {
    show_card(window, run);
    window.opening(|window| {
        window.harness.get_by_label(button).click();
        window.harness.run_steps(3);
    })
}

#[test]
fn test_card_opens_the_comparison_on_its_tab() {
    use codemason_gui::panels::research_widget::OPEN_COMPARISON_LABEL;
    let mut window = Window::new();
    items::write_comparison(&window.item, "2026-12-22", &items::small_suvs());
    let mut run = runs::begun(ResearchKind::Compare, "topic-a", "A");
    runs::reach(&mut run, 6);
    let run = runs::finished(run, "Ford Puma is best", None);
    press_on_card(&mut window, run, OPEN_COMPARISON_LABEL);
    assert!(window.says(comparison_tab::IMPORTANCE_LABEL));
}

/// The card names an edition, and a later one can be there by now.
#[test]
fn test_card_opens_the_edition_of_its_run() {
    use codemason_gui::panels::research_widget::OPEN_NEWSLETTER_LABEL;
    let mut window = Window::new();
    items::write_tracker(&window.item, &["2026-12-09", "2026-12-22"]);
    let mut run = runs::begun(ResearchKind::Track, "topic-a", "A");
    runs::reach(&mut run, 5);
    let run = runs::finished(run, "1 added", Some("UPDATE-2026-12-09.md"));
    let opened = press_on_card(&mut window, run, OPEN_NEWSLETTER_LABEL);
    assert_eq!(opened.file_name(), Some("UPDATE-2026-12-09.md".as_ref()));
    assert!(window.says("This is the news of 2026-12-09."));
    assert!(window.says("2026-12-22"), "the later one is in the list");
    // The Report tab has the item's report, not the newsletter.
    window.press("Report");
    assert!(window.says("Corvus Mini"));
    assert!(!window.says("This is the news of"));
    window.press("Updates");
    assert!(
        window.says("This is the news of 2026-12-09."),
        "nothing was reset"
    );
}

/// No text of a tab says "option", which people do not read as "alternative".
#[test]
fn test_people_read_alternative() {
    let mut window = Window::with_comparison();
    window.harness.get_by_label_contains(PUMA_PRICE).click();
    window.settle();
    assert!(window.says("Alternative"));
    assert!(!window.says("option") && !window.says("Option"));
}

/// In a narrow window the pages of a value are below the grid: choosing the value
/// brings them into view.
#[test]
fn test_a_narrow_window_shows_the_pages_of_the_chosen_cell() {
    let mut window = Window::with_comparison();
    window.harness.set_size(egui::vec2(640.0, 420.0));
    window.harness.run_steps(4);
    let cell = "Kia Niro, Price: 31,000 pounds";
    window.harness.get_by_label_contains(cell).scroll_to_me();
    window.harness.run_steps(40);
    let heading = (window.harness).get_by_role_and_label(Role::ColumnHeader, "Kia Niro");
    let (heading, value) = (
        heading.rect(),
        window.harness.get_by_label_contains(cell).rect(),
    );
    assert!(
        heading.top() > 190.0,
        "the headings stay in view: {heading}"
    );
    assert!(
        value.top() >= heading.bottom() && value.bottom() < 340.0,
        "with the cell: {value}"
    );
    window.harness.get_by_label_contains(cell).click();
    window.harness.run_steps(40);
    let heading = window.harness.get_by_label("Kia Niro: Price").rect();
    assert!(heading.top() > 0.0 && heading.bottom() < 380.0, "{heading}");
}

/// Names that begin alike are told apart in the ranking of a narrow window: a name
/// that does not fit in one line gets a second one.
#[test]
fn test_a_narrow_window_shows_long_names_in_two_lines() {
    let row = |window: &Window| {
        let name = "Alternative: Example Motors Family Estate 2 Hybrid Touring";
        window.harness.get_by_label(name).rect().height()
    };
    let mut window = Window::new();
    items::write_comparison(&window.item, "2026-12-22", &items::twelve_by_twelve());
    window.open("RESEARCH-2026-12-22.md");
    let one_line = row(&window);
    window.harness.set_size(egui::vec2(640.0, 420.0));
    window.harness.run_steps(4);
    let two_lines = row(&window);
    assert!(two_lines > one_line * 1.5, "{one_line} then {two_lines}");
}

/// The frontmatter and text of a plain report of `day`. `kind` is its type's line.
fn plain_report(day: &str, kind: &str, text: &str) -> String {
    format!(
        "---\nname: topic-a\ntitle: The first title\ntopic: A\nstatus: complete\n{kind}\
         created: {day}T09:00:00Z\nmodified: {day}T09:00:00Z\n---\n\n{text}\n"
    )
}

/// Links that no document may open, and one that each may.
const LINKS: &str = "[web](https://news.example/a) and [local](file:///etc/passwd) and \
                     [up](../secret.html) and [far](../../secret.html) and \
                     [root](/etc/passwd) and [script](javascript:alert)";

const HOSTILE: [&str; 5] = ["local", "up", "far", "root", "script"];

/// The report on the screen is the one that is exported, in every format, also when
/// a newer one is there.
#[test]
fn test_export_writes_the_open_report() {
    for older in ["RESEARCH-2026-12-01", "REPORT-2026-12-01"] {
        let mut window = Window::new();
        items::write_tracker(&window.item, &["2026-12-22"]);
        let row = "| # | Type | Path/URL | Title |\n|---|---|---|---|\n\
                   | 1 | web | https://first.example/a | First page |\n";
        let text = format!(
            "# The first title\n\nThe first findings [#1].\n\n## References Index\n\n{row}"
        );
        let text = plain_report("2026-12-01", "", &text);
        std::fs::write(window.item.join(format!("{older}.md")), text).expect("older report");
        window.open(&format!("{older}.md"));
        assert!(window.says("The first findings"));
        for (label, ending) in [
            ("PDF", "pdf"),
            ("Word (DOCX)", "docx"),
            ("HTML page", "html"),
            ("BibTeX", "bib"),
            ("RIS", "ris"),
        ] {
            let bytes = window.export(label, &format!("{older}.{ending}"));
            let written = String::from_utf8_lossy(&bytes);
            match ending {
                "html" => assert!(written.contains("The first findings"), "{written}"),
                "bib" | "ris" => assert!(written.contains("https://first.example/a"), "{written}"),
                _ => {}
            }
        }
        let newest = window.item.join("export/RESEARCH-2026-12-22.html");
        assert!(!newest.exists(), "only what was open is written");
        // The newest one is still exported when it is the open one.
        window.open("RESEARCH-2026-12-22.md");
        window.press("Report");
        let html = window.export("HTML page", "RESEARCH-2026-12-22.html");
        assert!(String::from_utf8_lossy(&html).contains("Corvus Mini"));
    }
}

/// A tracker that began from a report keeps that report as it was, with its old type
/// or none. It is still a document of the tracker.
#[test]
fn test_the_first_report_of_a_tracker_keeps_its_tabs() {
    for kind in ["type: report\n", ""] {
        for file in ["REPORT-2026-12-01.md", "RESEARCH-2026-12-01.md"] {
            let mut window = Window::new();
            items::write_tracker(&window.item, &["2026-12-22"]);
            let text = plain_report("2026-12-01", kind, &format!("# Old\n\nFirst text. {LINKS}"));
            std::fs::write(window.item.join(file), text).expect("the first report");
            let news = format!("---\nedition: 2026-12-22\n---\n\n# News\n\n[older]({file})\n");
            std::fs::write(window.item.join("UPDATE-2026-12-22.md"), news).expect("newsletter");
            window.open("RESEARCH-2026-12-22.md");
            window.opening(|window| window.follow("older"));
            assert!(window.says("First text."), "{file} is shown");
            assert!(window.has_tab("Updates"), "{kind:?} {file}");
            window.refuses(&HOSTILE);
            window.follow("web");
            assert!(window.launched().contains("https://news.example/a"));
            window.press("Updates");
            assert!(window.harness.query_by_label("2026-12-22").is_some());
            // It is the open document already, so its tab is all there is to open.
            window.follow("older");
            window.settle();
            assert!(window.says("First text."), "and there again");
        }
    }
}

/// The type is that of the item, also when its newest report says nothing about it.
#[test]
fn test_the_tabs_stay_without_a_readable_report() {
    for newest in [None, Some("no frontmatter"), Some("---\ntype: 7\n---\n")] {
        let mut window = Window::new();
        items::write_tracker(&window.item, &["2026-12-22"]);
        let report = window.item.join("RESEARCH-2026-12-22.md");
        std::fs::remove_file(&report).expect("the report goes");
        if let Some(text) = newest {
            std::fs::write(&report, text).expect("report");
        }
        let news = format!("---\nedition: 2026-12-22\n---\n\n# News\n\nThe news. {LINKS}\n");
        std::fs::write(window.item.join("UPDATE-2026-12-22.md"), news).expect("newsletter");
        let old = plain_report("2026-12-01", "type: report\n", "First text.");
        std::fs::write(window.item.join("REPORT-2026-12-01.md"), old).expect("first report");
        window.open("UPDATE-2026-12-22.md");
        assert!(window.has_tab("Updates"), "{newest:?}");
        assert!(window.says("The news.") && window.says(EDITIONS_LABEL));
        window.refuses(&HOSTILE);
        window.open("REPORT-2026-12-01.md");
        assert!(window.has_tab("Updates"), "{newest:?}");
        assert!(window.says("First text."));

        let mut window = Window::with_comparison();
        let report = window.item.join("RESEARCH-2026-12-22.md");
        std::fs::remove_file(&report).expect("the report goes");
        if let Some(text) = newest {
            std::fs::write(&report, text).expect("report");
        }
        let old = plain_report("2026-12-01", "", "First text.");
        std::fs::write(window.item.join("RESEARCH-2026-12-01.md"), &old).expect("a report");
        if newest.is_some() {
            window.open("RESEARCH-2026-12-01.md");
            assert!(window.has_tab("Comparison"), "{newest:?}");
        }
    }
}

/// Every document is page and model text: none of them opens a local file.
#[test]
fn test_no_document_opens_a_local_file() {
    let text = format!("# Text\n\nThe text. {LINKS}");
    let day = "2026-12-22";
    for kind in ["", "type: report\n", "type: compare\n", "type: track\n"] {
        let mut window = Window::new();
        let file = format!("RESEARCH-{day}.md");
        std::fs::write(window.item.join(&file), plain_report(day, kind, &text)).expect("report");
        window.open(&file);
        window.press("Report");
        assert!(window.says("The text."), "{kind:?}");
        window.refuses(&HOSTILE);
        window.follow("web");
        assert!(window.launched().contains("https://news.example/a"));
        assert!(!window.says(LINK_NOT_OPENED));
        std::fs::write(window.item.join("DECK-2026-12-22.md"), &text).expect("deck");
        window.open("DECK-2026-12-22.md");
        window.refuses(&HOSTILE);
    }
}

/// The tab says of which day its comparison is when that is not the open report's.
#[test]
fn test_a_comparison_of_another_day_says_so() {
    let mut window = Window::with_comparison();
    assert!(!window.says("2026-12-22. There is none"));
    assert!(window.says("[1] is source 1 in the report."));
    let text = std::fs::read_to_string(window.item.join("RESEARCH-2026-12-22.md"));
    let older = window.item.join("RESEARCH-2026-12-15.md");
    std::fs::write(older, text.expect("report")).expect("an older report");
    window.open("RESEARCH-2026-12-15.md");
    window.press("Comparison");
    assert!(window.says(PUMA_FIRST));
    assert!(window.says("This is the comparison of 2026-12-22. There is none of 2026-12-15"));
    assert!(window.says("[1] is source 1 in the report of 2026-12-22."));
    assert!(!window.says("[1] is source 1 in the report."));
}

/// Another item opens at its top, and its grid at its first cell.
#[test]
fn test_another_item_opens_at_its_top() {
    let mut window = Window::new();
    let day = "2026-12-22";
    let long = "A line of the report.\n\n".repeat(200);
    for name in ["topic-a", "topic-b"] {
        items::write_comparison(&window.folder(name), day, &items::twelve_by_twelve());
        let folder = window.folder(name);
        let report = plain_report("2026-12-01", "", &format!("# Top\n\n{long}"));
        std::fs::write(folder.join("RESEARCH-2026-12-01.md"), report).expect("a long report");
    }
    window.harness.set_size(egui::vec2(1000.0, 600.0));
    let top = |window: &Window| {
        let stars = window
            .harness
            .get_by_label(comparison_tab::IMPORTANCE_LABEL);
        stars.rect().top()
    };
    let file = format!("RESEARCH-{day}.md");
    window.open_of("topic-a", &file);
    let at_first = top(&window);
    let cell = "Example Motors Family Estate 2 Hybrid Touring, Boot space";
    window.harness.get_by_label_contains(cell).scroll_to_me();
    window.harness.run_steps(20);
    window.harness.get_by_label_contains(cell).click();
    window.harness.run_steps(20);
    let chosen = "Example Motors Family Estate 2 Hybrid Touring: Boot space";
    assert!(window.says(chosen), "the cell is chosen");
    for _ in 0..3 {
        window.key(Key::PageDown);
    }
    window.harness.run_steps(20);
    assert!(top(&window) < at_first, "the first item is scrolled");
    window.close();
    window.open_of("topic-b", &file);
    assert_eq!(top(&window), at_first, "the other one is at its top");
    window.focus_stars("Service interval");
    window.key(Key::Tab);
    let focused = (window.harness.query_all_by_role(Role::GridCell)).find(|cell| cell.is_focused());
    let focused = focused.and_then(|cell| cell.accesskit_node().label());
    let first = "Example Motors Family Estate 1 Hybrid Touring, Price";
    assert!(
        focused.as_ref().is_some_and(|name| name.starts_with(first)),
        "{focused:?}"
    );

    // The same for the text of a report.
    window.open_of("topic-a", "RESEARCH-2026-12-01.md");
    let title = |window: &Window| {
        let mut titles = window.painted();
        titles.retain(|text| text == "Top");
        titles.len()
    };
    let both = title(&window);
    for _ in 0..5 {
        window.key(Key::PageDown);
    }
    window.harness.run_steps(20);
    assert!(title(&window) < both, "the title is scrolled away");
    window.close();
    window.open_of("topic-b", "RESEARCH-2026-12-01.md");
    assert_eq!(title(&window), both, "the other report is at its top");
}

/// A tab that was asked for with a file that could not be read is forgotten.
#[test]
fn test_a_failed_opening_leaves_no_tab_behind() {
    use codemason_gui::panels::research_widget::OPEN_COMPARISON_LABEL;
    let mut window = Window::new();
    items::write_comparison(&window.item, "2026-12-22", &items::small_suvs());
    let report = window.item.join("RESEARCH-2026-12-22.md");
    let text = std::fs::read_to_string(&report).expect("the report");
    let mut run = runs::begun(ResearchKind::Compare, "topic-a", "A");
    runs::reach(&mut run, 6);
    let run = runs::finished(run, "Ford Puma is best", None);
    show_card(&mut window, run);
    std::fs::remove_file(&report).expect("the report goes");
    let mut bus = window.harness.state().app().event_bus.subscribe();
    window.harness.get_by_label(OPEN_COMPARISON_LABEL).click();
    window.harness.run_steps(3);
    let failed = (0..600).any(|_| match bus.try_recv() {
        Ok(Event::ReportBlock { text, .. }) => text.contains("Error"),
        Ok(_) => false,
        Err(_) => {
            std::thread::sleep(std::time::Duration::from_millis(5));
            false
        }
    });
    assert!(failed, "it is reported");
    std::fs::write(&report, &text).expect("the report is back");
    std::fs::write(window.item.join("RESEARCH-2026-12-01.md"), &text).expect("an older one");
    window.open("RESEARCH-2026-12-01.md");
    assert!(
        !window.says(comparison_tab::IMPORTANCE_LABEL),
        "an older report opens as a report"
    );
}

/// The find bar looks through a document, which the Comparison tab is not.
#[test]
fn test_the_comparison_has_no_find_bar() {
    use codemason_gui::dialogs::research_view::{FIND_LABEL, FOOTER_HINT};
    let mut window = Window::with_comparison();
    let find = |window: &mut Window| {
        window
            .harness
            .key_press_modifiers(egui::Modifiers::CTRL, Key::F);
        window.harness.run_steps(4);
    };
    find(&mut window);
    assert!(window.harness.query_by_label(FIND_LABEL).is_none());
    assert!(!window.says("No matches") && !window.says("Ctrl+F"));
    window.press("Report");
    assert!(window.says(FOOTER_HINT));
    assert!(window.harness.query_by_label(FIND_LABEL).is_none());
    find(&mut window);
    assert!(window.harness.query_by_label(FIND_LABEL).is_some());
    window.press("Comparison");
    assert!(window.harness.query_by_label(FIND_LABEL).is_none());
}

/// A value that only one site gives says so in its cell.
#[test]
fn test_a_cell_says_when_one_source_has_its_value() {
    let window = Window::with_comparison();
    let painted = window.painted();
    let single = painted.iter().filter(|text| text.starts_with("1 source"));
    assert_eq!(single.count(), 6, "{painted:?}");
}

/// The headline says what the item is.
#[test]
fn test_the_headline_names_the_type() {
    let window = Window::with_comparison();
    assert!(window.says("Research comparison: topic-a"));
    let mut window = Window::new();
    items::write_tracker(&window.item, &["2026-12-22"]);
    window.open("UPDATE-2026-12-22.md");
    assert!(window.says("Research tracker: topic-a"));
    let text = plain_report("2026-12-22", "", "Text.");
    std::fs::create_dir_all(window.folder("topic-c")).expect("item");
    std::fs::write(
        window.folder("topic-c").join("RESEARCH-2026-12-22.md"),
        text,
    )
    .expect("report");
    window.open_of("topic-c", "RESEARCH-2026-12-22.md");
    assert!(window.says("Research report: topic-c"));
}

/// The name of a property beside its stars is read in full, in two lines.
#[test]
fn test_a_long_property_name_has_two_lines() {
    let mut window = Window::new();
    items::write_comparison(&window.item, "2026-12-22", &items::twelve_by_twelve());
    window.open("RESEARCH-2026-12-22.md");
    let height = |name: &str| {
        let labels = window
            .harness
            .query_all_by_role_and_label(Role::Label, name);
        labels
            .map(|label| label.rect().height())
            .fold(0.0, f32::max)
    };
    let (long, short) = (
        height("Fuel use in town and on the motorway"),
        height("Price"),
    );
    assert!(long > short * 1.5, "{short} then {long}");
}

/// The first view of a low window shows who leads the ranking, not its headings
/// alone.
#[test]
fn test_a_low_window_opens_on_the_first_rank() {
    let mut window = Window::with_comparison();
    let above = |window: &Window| {
        let row = window.harness.get_by_label("Alternative: Ford Puma").rect();
        let reasons = window.harness.get_by_label(comparison_tab::REASONS_LABEL);
        (row, reasons.rect().top())
    };
    let (row, reasons) = above(&window);
    assert!(reasons < row.top(), "with room the reasons come first");
    window.harness.set_size(egui::vec2(640.0, 420.0));
    window.harness.run_steps(4);
    let (row, reasons) = above(&window);
    let legend = window.harness.get_by_label_contains("PgUp/PgDn").rect();
    assert!(row.bottom() < legend.top(), "{row} above {legend}");
    assert!(reasons > row.bottom(), "the reasons are still there, below");
}

/// Two files that are asked for one after the other each open on the tab that was
/// asked for, whichever is read first.
#[test]
fn test_two_quick_openings_keep_their_tabs() {
    use codemason_gui::dialogs::research_view::open_on;
    use codemason_gui::dialogs::research_view_tabs::ViewerTab;
    const NAMES: [&str; 2] = ["topic-a", "topic-b"];
    for order in [[0, 1], [1, 0]] {
        let mut window = Window::new();
        let files = NAMES.map(|name| {
            let folder = window.folder(name);
            std::fs::create_dir_all(&folder).expect("item");
            items::write_comparison(&folder, "2026-12-22", &items::small_suvs());
            // An item has the name of its folder, or it cannot be opened by name.
            let file = folder.join("RESEARCH-2026-12-22.md");
            let text = std::fs::read_to_string(&file).expect("report");
            let text = text.replace("name: small-suvs", &format!("name: {name}"));
            std::fs::write(&file, text).expect("report");
            file
        });
        let ctx = window.harness.ctx.clone();
        // One names its file, as a card does, and one only the item.
        {
            let _enter = window.runtime.enter();
            let app = window.harness.state_mut().app_mut();
            app.research_open_deck_from_menu(NAMES[0], &files[0]);
            let path = Some(files[0].clone());
            open_on(&ctx, app, NAMES[0], path, ViewerTab::Report);
            app.research_open_from_menu(NAMES[1]);
            open_on(&ctx, app, NAMES[1], None, ViewerTab::Report);
        }
        for at in order {
            window.open_of(NAMES[at], "RESEARCH-2026-12-22.md");
            assert!(
                !window.says(comparison_tab::IMPORTANCE_LABEL),
                "{} in the order {order:?} opens on its Report tab",
                NAMES[at]
            );
        }
        // What was asked for is used once.
        window.close();
        window.open_of(NAMES[order[0]], "RESEARCH-2026-12-22.md");
        assert!(window.says(comparison_tab::IMPORTANCE_LABEL));
    }
}
