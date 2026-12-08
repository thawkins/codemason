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

use codemason_app_core::app::research_menu::{CREATE_OPTIONS, GROUPS, Kind, ResearchCreate};
use codemason_gui::Shell;
use codemason_gui::dialogs::research_create::{
    CANCEL_CREATE, NAME_LABEL, OK_CREATE, RESEARCH_CREATE_TITLE, TOPIC_LABEL,
    is_open as create_open,
};
use codemason_gui::keys::default_keymap;
use codemason_gui::platform::menu::MenuAction;
use codemason_gui::ribbon::{RibbonAction, TABS};
use codemason_types::event::Event;
use craft_keymap::Platform;
use egui::accesskit::Role;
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
fn wait_for_text(bus: &mut tokio::sync::broadcast::Receiver<Event>) -> String {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        match bus.try_recv() {
            Ok(Event::ReportBlock { text, .. }) => return text,
            Ok(Event::TextDelta { .. }) => {
                panic!("a query result must be published as a report block, not a text delta");
            }
            Ok(_) => continue,
            Err(tokio::sync::broadcast::error::TryRecvError::Empty) => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(error) => panic!("the event bus closed: {error}"),
        }
    }
    panic!("no report was published within 30s");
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
fn test_research_create_offers_every_choice_as_a_dropdown_on_its_default() {
    let scratch = Scratch::new("create-choices");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Create");
    // Every enumerated option is a dropdown over the option's own values, so a
    // value the command would refuse cannot be entered at all, and its
    // preselected entry names the value the option resolves to when it is left
    // out. The loop covers the option list, so a choice added there without a
    // dialog change is caught here.
    let mut checked = 0;
    for group in GROUPS {
        open_tab(&mut harness, group);
        for spec in CREATE_OPTIONS.iter().filter(|spec| spec.group == *group) {
            let Kind::Choice(choice) = spec.kind else {
                continue;
            };
            let field = harness.get_by_role_and_label(Role::ComboBox, spec.label);
            let default = format!(
                "Default ({})",
                ResearchCreate::default().resolved_default(choice)
            );
            assert_eq!(
                field.value().as_deref(),
                Some(default.as_str()),
                "{} ({}) does not start on its default",
                spec.label,
                spec.flag
            );
            // The entries are the option's documented values, and choosing one
            // is what fills the option in.
            field.click();
            harness.run();
            for value in choice.values() {
                harness.get_by_role_and_label(Role::MenuItem, value);
            }
            harness
                .get_by_role_and_label(Role::MenuItem, choice.default_value())
                .click();
            harness.run();
            assert_eq!(
                harness
                    .get_by_role_and_label(Role::ComboBox, spec.label)
                    .value()
                    .as_deref(),
                Some(choice.default_value()),
                "{} shows the entry chosen",
                spec.label
            );
            checked += 1;
        }
    }
    assert_eq!(checked, 4, "every enumerated option was checked");
}

#[test]
fn test_research_create_names_the_format_competitive_mode_implies() {
    let scratch = Scratch::new("create-format-default");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    open_entry(&mut harness, "Create");
    let format = CREATE_OPTIONS
        .iter()
        .find(|spec| spec.flag == "--format")
        .expect("the format option");
    let mode = CREATE_OPTIONS
        .iter()
        .find(|spec| spec.flag == "--mode")
        .expect("the mode option");
    // With no mode chosen, an unset format is the plain report.
    open_tab(&mut harness, format.group);
    assert_eq!(
        harness
            .get_by_role_and_label(Role::ComboBox, format.label)
            .value()
            .as_deref(),
        Some("Default (report)"),
        "no mode chosen leaves the format at the run's own fallback"
    );
    // `--mode competitive` implies `--format comparison-table` in the backend,
    // so the unset format must say so rather than claim a report is coming.
    open_tab(&mut harness, mode.group);
    harness
        .get_by_role_and_label(Role::ComboBox, mode.label)
        .click();
    harness.run();
    harness
        .get_by_role_and_label(Role::MenuItem, "competitive")
        .click();
    harness.run();
    open_tab(&mut harness, format.group);
    assert_eq!(
        harness
            .get_by_role_and_label(Role::ComboBox, format.label)
            .value()
            .as_deref(),
        Some("Default (comparison-table)"),
        "the unset format names what competitive mode produces"
    );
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
    // A choice is chosen from its dropdown, never typed: the entry that leaves
    // the option out is preselected and names the value the run then uses, so
    // the run's own default applies until another entry is picked.
    let depth = harness.get_by_role_and_label(Role::ComboBox, "Depth");
    assert_eq!(depth.value().as_deref(), Some("Default (standard)"));
    depth.click();
    harness.run();
    harness
        .get_by_role_and_label(Role::MenuItem, "deep")
        .click();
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
fn test_research_list_reports_the_projects_research_items() {
    let scratch = Scratch::new("list");
    scratch.item("topic-a", "Topic A");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    let mut bus = harness.state().app().event_bus.subscribe();
    open_entry(&mut harness, "List");
    // The list is read in the background and reports into the message window,
    // so the published block is what the window shows.
    let text = wait_for_text(&mut bus);
    assert!(text.starts_with("From: /research list"), "{text}");
    assert!(text.contains("topic-a"), "{text}");
    assert!(
        text.contains("Topic A"),
        "the item's title is listed: {text}"
    );
}

#[test]
fn test_research_list_with_no_items_says_so() {
    let scratch = Scratch::new("list-empty");
    let (_runtime, mut harness) = rig(scratch.dir.dir());
    let mut bus = harness.state().app().event_bus.subscribe();
    open_entry(&mut harness, "List");
    let text = wait_for_text(&mut bus);
    assert!(text.contains("(no research items)"), "{text}");
}
