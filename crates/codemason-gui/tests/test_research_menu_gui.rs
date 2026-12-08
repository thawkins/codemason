//! Tests for the Research menu: the ribbon's Research tab after Spec and
//! before Help, its two entries (Create, List), and the dialog Create opens.
//!
//! Create's dialog is the `/research create` option list: the two positionals
//! (Name, Topic) and one Material tab per option group, each holding that
//! group's fields, so every flag the command takes is offered somewhere in the
//! dialog. Ok hands the values to `App::research_create_from_menu`, which
//! starts the run. List reports the research items in the message window.
//!
//! Research items are written into a `target/temp` scratch tree (never the
//! repository), and the App's working directory points at it, so each test owns
//! every item it asserts on.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::research_menu::{CREATE_OPTIONS, GROUPS};
use codemason_gui::Shell;
use codemason_gui::dialogs::research_create::{
    CANCEL_CREATE, NAME_LABEL, OK_CREATE, RESEARCH_CREATE_TITLE, TOPIC_LABEL,
    is_open as create_open,
};
use codemason_gui::dialogs::research_list::{
    CLOSE_LIST, NOTHING_TO_SHOW, RESEARCH_LIST_TITLE, UPDATE_LABEL, VIEW_LABEL,
    is_open as list_open,
};
use codemason_gui::dialogs::research_view::RESEARCH_VIEW_TITLE;
use codemason_gui::keys::default_keymap;
use codemason_gui::platform::menu::MenuAction;
use codemason_gui::ribbon::{RibbonAction, TABS};
use codemason_types::event::Event;
use craft_keymap::Platform;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// A scratch project directory holding the research items a test writes.
///
/// The directory and its removal on drop are [`support::Scratch`]'s; only the
/// research layout is this test's own.
struct Scratch {
    dir: support::Scratch,
}

impl Scratch {
    /// An empty project directory, with a `research/` root only when a test
    /// writes one.
    ///
    /// # Arguments
    ///
    /// * `name` - a label for the caller's readability. Each instance gets its
    ///   own directory, so two tests never share one whatever it is called.
    fn new(name: &str) -> Self {
        let _ = name;
        Self {
            dir: support::Scratch::new(),
        }
    }

    /// Write `research/<name>/RESEARCH-<stamp>.md` with the frontmatter an item
    /// needs and a body, so `/research list` finds it.
    ///
    /// # Arguments
    ///
    /// * `name` - the research item name (its directory name).
    /// * `title` - the report's H1, which the list shows as the item's title.
    fn item(&self, name: &str, title: &str) -> &Self {
        let dir = self.dir.dir().join("research").join(name);
        std::fs::create_dir_all(&dir).expect("research item dir");
        std::fs::write(
            dir.join("RESEARCH-2025-02-14.md"),
            format!(
                "---\nname: {name}\ntitle: {title}\ntopic: {title}\nstatus: completed\n\
                 created: 2025-02-14T09:00:00Z\nmodified: 2025-02-14T09:00:00Z\n---\n\n\
                 # {title}\n\n## Executive Summary\n\nA fixture report.\n"
            ),
        )
        .expect("RESEARCH-2025-02-14.md");
        self
    }
}

/// A running window whose App works in `dir`, on the Research tab.
fn rig(dir: &std::path::Path) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    // A session id makes the App record its reports in the transcript, as it
    // does for a real session.
    app.session.session_id = Some("s".to_string());
    app.cwd_path = dir.to_path_buf();
    app.session.directory = dir.to_path_buf();
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = codemason_app_core::log_channel::tui_log_channel(64);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    harness.run();
    harness.get_by_label("Research").click();
    harness.run();
    (runtime, harness)
}

/// Open the Research tab's entry labelled `entry`.
fn open_entry(harness: &mut Harness<'static, Shell>, entry: &str) {
    harness.get_by_label("Research").click();
    harness.run();
    harness.get_by_label(entry).click();
    harness.run();
}

/// Show the dialog's option-group tab labelled `group`.
fn open_tab(harness: &mut Harness<'static, Shell>, group: &str) {
    harness.get_by_label(group).click();
    harness.run();
}

/// Every label on the ribbon's Research tab, in order.
fn research_tab_labels() -> Vec<&'static str> {
    let tab = TABS
        .iter()
        .find(|t| t.label == "Research")
        .expect("Research tab");
    tab.groups
        .iter()
        .flat_map(|g| g.items.iter().map(|i| i.label))
        .collect()
}

/// What the App's transcript now holds, as one string.
fn transcript_text(app: &codemason_app_core::app::App) -> String {
    app.session
        .messages
        .iter()
        .map(|m| m.text_content())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Wait for the next report a background `/research` query publishes, which is
/// what the window's event bridge puts in the transcript.
///
/// The result must arrive as an [`Event::ReportBlock`] and not as a plain text
/// delta: a delta would be appended to whichever message is current, so the
/// table would merge into a running turn's streamed text - or into the previous
/// table when two activations are close together.
///
/// # Arguments
///
/// * `bus` - the App's event bus subscription, taken before the click.
fn wait_for(
    bus: &mut tokio::sync::broadcast::Receiver<Event>,
    want: impl Fn(&Event) -> bool,
) -> Event {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        match bus.try_recv() {
            Ok(event) if want(&event) => return event,
            Ok(_) => continue,
            Err(tokio::sync::broadcast::error::TryRecvError::Empty) => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(error) => panic!("the event bus closed: {error}"),
        }
    }
    panic!("no matching event was published within 30s");
}

/// Wait for the next text the App publishes - a finished query's report block,
/// or a run's own delta - and return it.
fn wait_for_text(bus: &mut tokio::sync::broadcast::Receiver<Event>) -> String {
    let event = wait_for(bus, |event| {
        matches!(event, Event::ReportBlock { .. } | Event::TextDelta { .. })
    });
    match event {
        Event::ReportBlock { text, .. } | Event::TextDelta { text, .. } => text,
        other => unreachable!("the waiter matched a text event, not {other:?}"),
    }
}

#[test]
fn test_research_tab_sits_after_spec_and_before_help_with_create_and_list() {
    let labels: Vec<&str> = TABS.iter().map(|t| t.label).collect();
    let spec = labels.iter().position(|l| *l == "Spec").expect("Spec tab");
    let research = labels
        .iter()
        .position(|l| *l == "Research")
        .expect("Research tab");
    let help = labels.iter().position(|l| *l == "Help").expect("Help tab");
    assert_eq!(
        research,
        spec + 1,
        "Research sits immediately after Spec: {labels:?}"
    );
    assert_eq!(
        research + 1,
        help,
        "Research sits immediately before Help: {labels:?}"
    );
    assert_eq!(research_tab_labels(), ["Create", "List"]);
}

#[test]
fn test_research_tab_entries_are_the_research_menus_own_actions() {
    let tab = TABS
        .iter()
        .find(|t| t.label == "Research")
        .expect("Research tab");
    let actions: Vec<RibbonAction> = tab
        .groups
        .iter()
        .flat_map(|g| g.items.iter().map(|i| i.action))
        .collect();
    assert_eq!(
        actions,
        [
            RibbonAction::Menu(MenuAction::ResearchCreate),
            RibbonAction::Menu(MenuAction::ResearchList),
        ]
    );
    assert_eq!(tab.groups.len(), 1, "one Research group");
    assert_eq!(tab.groups[0].label, "Research");
}

#[test]
fn test_research_create_opens_with_name_then_topic_and_a_tab_per_group() {
    let scratch = Scratch::new("create-opens");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Create");
    assert!(create_open(&harness.ctx));
    assert!(
        harness
            .query_all_by_label(RESEARCH_CREATE_TITLE)
            .next()
            .is_some()
    );
    assert!(harness.get_by_label(NAME_LABEL).is_focused());
    assert!(
        harness.query_all_by_label(TOPIC_LABEL).next().is_some(),
        "the topic is offered"
    );
}

#[test]
fn test_research_create_offers_every_create_option_on_its_group_tab() {
    let scratch = Scratch::new("create-options");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Create");
    // Every option `/research create` documents is reachable: the tab of its
    // group holds its field. The loop covers the option list, so an option
    // added there without a dialog change is caught here.
    for group in GROUPS {
        open_tab(&mut harness, group);
        for spec in CREATE_OPTIONS.iter().filter(|spec| spec.group == *group) {
            if spec.flag == "--oa-enable" {
                // The open-access option is a three-way choice, so its own
                // label is a heading over the segments rather than a field.
                assert!(
                    harness.query_all_by_label(spec.label).next().is_some(),
                    "{} is missing",
                    spec.label
                );
                continue;
            }
            assert!(
                harness.query_all_by_label(spec.label).next().is_some(),
                "{} ({}) is missing from the {group} tab",
                spec.label,
                spec.flag
            );
        }
    }
}

#[test]
fn test_research_create_ok_stays_disabled_until_the_name_is_a_research_name() {
    let scratch = Scratch::new("create-ready");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Create");
    // A blank dialog cannot start anything.
    assert!(
        harness
            .get_by_label(OK_CREATE)
            .accesskit_node()
            .is_disabled(),
        "Start research begins disabled"
    );
    harness.get_by_label(NAME_LABEL).type_text("Has Space");
    harness.run();
    // A research name is lowercase letters, digits and hyphens from a letter,
    // so this is not one and Start stays disabled.
    assert!(
        harness
            .get_by_label(OK_CREATE)
            .accesskit_node()
            .is_disabled(),
        "an invalid research name keeps Start disabled"
    );
}

#[test]
fn test_research_create_marks_an_option_the_command_would_refuse() {
    let scratch = Scratch::new("create-option-error");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Create");
    harness.get_by_label(NAME_LABEL).type_text("rust-async");
    harness.run();
    // `--iterations` takes an integer, so the command refuses "3x" and the
    // dialog says so before anything is started.
    harness.get_by_label("Iterations").click();
    harness.run();
    harness.get_by_label("Iterations").type_text("3x");
    harness.run();
    assert!(
        harness
            .get_by_label(OK_CREATE)
            .accesskit_node()
            .is_disabled(),
        "an unusable option keeps Start disabled"
    );
    // The message names the option and why it is refused, as a typed command's
    // refusal does.
    assert!(
        harness
            .query_all_by_label("invalid value for `--iterations 3x`: expected an integer")
            .next()
            .is_some(),
        "the dialog names the option it refuses"
    );
}

#[test]
fn test_research_create_starts_the_run_with_the_typed_values() {
    let scratch = Scratch::new("create-ok");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Create");
    // Each field is clicked before it is typed into: typing goes to whichever
    // field holds the keyboard, which is the one last clicked.
    harness.get_by_label(NAME_LABEL).type_text("rust-async");
    harness.run();
    harness.get_by_label(TOPIC_LABEL).click();
    harness.run();
    harness
        .get_by_label(TOPIC_LABEL)
        .type_text("Rust async patterns --not-a-flag");
    harness.run();
    harness.get_by_label("Depth").click();
    harness.run();
    harness.get_by_label("Depth").type_text("deep");
    harness.run();
    harness.get_by_label(OK_CREATE).click();
    harness.run();
    assert!(!create_open(&harness.ctx));
    let app = harness.state().app();
    // The dialog's values reached the backend as values: the report echoes the
    // command line the run records, which names the run, the topic and the one
    // option that was filled in - and no other, so the run's configured
    // defaults still apply to everything the dialog left blank.
    let text = transcript_text(app);
    assert!(text.contains("/research create rust-async"), "{text}");
    assert!(text.contains("Rust async patterns --not-a-flag"), "{text}");
    assert!(text.contains("--depth deep"), "{text}");
    assert!(
        !text.contains("--tier"),
        "an untouched option is left out: {text}"
    );
    assert!(
        text.contains("Gathering sources for"),
        "the run was started: {text}"
    );
    // Nothing was typed into the prompt: the click is not a command line.
    assert!(app.session.input.is_empty(), "{:?}", app.session.input);
}

#[test]
fn test_research_create_cancel_closes_running_nothing() {
    let scratch = Scratch::new("create-cancel");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Create");
    harness.get_by_label(NAME_LABEL).type_text("rust-async");
    harness.run();
    harness.get_by_label(CANCEL_CREATE).click();
    harness.run();
    assert!(!create_open(&harness.ctx));
    let app = harness.state().app();
    assert!(transcript_text(app).is_empty(), "nothing ran");
}

#[test]
fn test_research_create_esc_closes_running_nothing() {
    let scratch = Scratch::new("create-esc");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Create");
    harness.get_by_label(NAME_LABEL).type_text("rust-async");
    harness.run();
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(!create_open(&harness.ctx));
    let app = harness.state().app();
    assert!(transcript_text(app).is_empty(), "nothing ran");
}

#[test]
fn test_research_list_opens_a_table_of_the_projects_items() {
    let scratch = Scratch::new("list");
    scratch.item("topic-a", "Topic A");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "List");
    assert!(list_open(&harness.ctx), "the List entry opens the table");
    // The dialog is titled, and the row carries the item's name, title and
    // status.
    assert!(
        harness
            .query_all_by_label(RESEARCH_LIST_TITLE)
            .next()
            .is_some(),
        "the dialog is the research list"
    );
    assert!(harness.query_all_by_label("topic-a").next().is_some());
    assert!(
        harness.query_all_by_label("Topic A").next().is_some(),
        "the item's title is a column"
    );
    assert!(
        harness.query_all_by_label("complete").next().is_some(),
        "the item's status is a column"
    );
    // Each row carries its two actions, named for the item they act on so a
    // screen reader hears which row a button belongs to.
    assert!(
        harness
            .query_all_by_label(&format!("{UPDATE_LABEL} topic-a"))
            .next()
            .is_some(),
        "the row can be updated"
    );
    assert!(
        harness
            .query_all_by_label(&format!("{VIEW_LABEL} topic-a"))
            .next()
            .is_some(),
        "the row can be viewed"
    );
    // The list is the dialog: nothing is reported into the transcript.
    assert!(
        transcript_text(harness.state().app()).is_empty(),
        "the list is not typed into the message window"
    );
}

#[test]
fn test_research_list_columns_line_up_and_actions_sit_beside_them() {
    let scratch = Scratch::new("list-columns");
    scratch.item(
        "topic-a",
        "A title long enough to need the whole title column",
    );
    scratch.item("topic-b", "Topic B");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "List");
    let dialog = harness
        .get_by_role_and_label(egui::accesskit::Role::Dialog, RESEARCH_LIST_TITLE)
        .rect();
    let update_a = harness.get_by_label("Update topic-a").rect();
    let view_a = harness.get_by_label("View topic-a").rect();
    let update_b = harness.get_by_label("Update topic-b").rect();
    // The two rows' columns line up: the same button in each row starts at the
    // same x.
    assert!(
        (update_a.left() - update_b.left()).abs() < 0.5,
        "the rows' action columns line up: {} vs {}",
        update_a.left(),
        update_b.left()
    );
    // Update sits left of View, both at the row's right edge and inside the
    // dialog, so neither is pushed out by a long title.
    assert!(
        update_a.right() < view_a.left(),
        "Update sits left of View: {} vs {}",
        update_a.right(),
        view_a.left()
    );
    assert!(
        view_a.right() <= dialog.right(),
        "the actions stay inside the dialog: {} vs {}",
        view_a.right(),
        dialog.right()
    );
    // The title column ends before the actions begin: a title that is too long
    // is cut at the column's edge rather than running under the buttons.
    let title = harness
        .get_by_label("A title long enough to need the whole title column")
        .rect();
    assert!(
        title.right() <= update_a.left() + 0.5,
        "the title column ends where the actions begin: {} vs {}",
        title.right(),
        update_a.left()
    );
}

#[test]
fn test_research_list_with_no_items_says_so() {
    let scratch = Scratch::new("list-empty");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "List");
    assert!(list_open(&harness.ctx));
    assert!(
        harness.query_all_by_label(NOTHING_TO_SHOW).next().is_some(),
        "an empty project is told there is nothing to list"
    );
}

#[test]
fn test_research_list_close_leaves_the_work_alone() {
    let scratch = Scratch::new("list-close");
    scratch.item("topic-a", "Topic A");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    let mut bus = harness.state().app().event_bus.subscribe();
    open_entry(&mut harness, "List");
    harness.get_by_label(CLOSE_LIST).click();
    harness.run();
    assert!(!list_open(&harness.ctx), "Close closes the dialog");
    assert!(
        bus.try_recv().is_err(),
        "closing runs nothing, so nothing is reported"
    );
}

#[test]
fn test_research_list_esc_closes_running_nothing() {
    let scratch = Scratch::new("list-esc");
    scratch.item("topic-a", "Topic A");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    let mut bus = harness.state().app().event_bus.subscribe();
    open_entry(&mut harness, "List");
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(!list_open(&harness.ctx), "Esc closes the table");
    assert!(
        bus.try_recv().is_err(),
        "Esc runs nothing, so nothing is reported"
    );
}

#[test]
fn test_research_list_update_runs_the_update_command() {
    let scratch = Scratch::new("list-update");
    scratch.item("topic-a", "Topic A");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    let mut bus = harness.state().app().event_bus.subscribe();
    open_entry(&mut harness, "List");
    harness
        .get_by_label(&format!("{UPDATE_LABEL} topic-a"))
        .click();
    harness.run();
    assert!(
        !list_open(&harness.ctx),
        "the dialog closes so the run's report is not behind a table"
    );
    // The row ran `/research update <name>`: the fixture records no invocation
    // to replay, so the command refuses it by name - which is exactly the
    // report a typed `/research update topic-a` gives.
    let text = wait_for_text(&mut bus);
    assert!(text.starts_with("From: /research update"), "{text}");
    assert!(text.contains("topic-a"), "{text}");
    assert!(text.contains("no invocation recorded"), "{text}");
}

#[test]
fn test_research_list_view_opens_the_items_report_in_the_viewer() {
    let scratch = Scratch::new("list-view");
    scratch.item("topic-a", "Topic A");
    let (runtime, mut harness) = rig(scratch.dir.dir());
    let mut bus = harness.state().app().event_bus.subscribe();
    open_entry(&mut harness, "List");
    harness
        .get_by_label(&format!("{VIEW_LABEL} topic-a"))
        .click();
    harness.run();
    assert!(!list_open(&harness.ctx), "the dialog closes on View");
    // The row ran `/research open <name>`, which reads the item's report and
    // publishes it for the viewer.
    let event = wait_for(&mut bus, |event| {
        matches!(event, Event::OpenResearchView { .. })
    });
    let Event::OpenResearchView { name, markdown, .. } = event else {
        unreachable!("the waiter matched an open-research-view event");
    };
    assert_eq!(name, "topic-a");
    assert!(
        markdown.contains("Executive Summary"),
        "the report body is what it opened: {markdown}"
    );
    // Handing it to the App as the shell's event drain does draws the viewer
    // over that report.
    runtime.block_on(
        harness
            .state_mut()
            .app_mut()
            .handle_event(Event::OpenResearchView {
                name: name.clone(),
                path: std::path::PathBuf::from("RESEARCH-2025-02-14.md"),
                markdown: markdown.clone(),
            }),
    );
    harness.run();
    assert!(
        harness
            .query_all_by_label(&format!("{RESEARCH_VIEW_TITLE}: {name}"))
            .next()
            .is_some(),
        "the report is shown in the markdown viewer"
    );
    assert!(
        harness
            .query_all_by_label_contains("Executive Summary")
            .next()
            .is_some(),
        "the viewer renders the report's markdown"
    );
}
