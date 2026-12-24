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
        let path = self.item.join(file);
        let text = std::fs::read_to_string(&path).expect("the file");
        let markdown = codemason_research::ResearchIo::split_frontmatter(&text).1;
        self.deliver(Event::OpenResearchView {
            name: "topic-a".to_string(),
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

/// Show the finished `run` of `topic-a`, press `button` on its card, and give the
/// file that opens to the viewer.
fn press_on_card(
    window: &mut Window,
    run: codemason_app_core::research_progress::ResearchProgress,
    button: &str,
) -> PathBuf {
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
